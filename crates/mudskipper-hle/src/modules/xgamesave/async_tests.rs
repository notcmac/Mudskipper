//! The save worker (`MUD_SAVE_WORKER`), through `submit_with(.., true)`:
//! ordering, success only after the commit, failures reaching their call,
//! reads behind pending saves, cancellation, and routines that wait for
//! a later save. Adapted 2026-12-13 from vodka (GPL-3.0),
//! crates/larp-hle/src/modules/xgamesave/async_tests.rs.

use std::ptr::{null, null_mut};
use std::sync::mpsc;
use std::time::Duration;

use super::*;
use xasync::{
    E_ABORT, E_PENDING, XAsyncCancel, XAsyncGetStatus, XTaskQueueCloseHandle, XTaskQueueCreate,
    XTaskQueueDispatch,
};

const TIMEOUT: Duration = Duration::from_secs(10);

fn block() -> AsyncBlock {
    AsyncBlock {
        queue: null(),
        context: null_mut(),
        callback: None,
        internal: [0; 4],
    }
}

/// An update handle as the title gets one, writing `value` to blob `value`.
fn update(slot: &Container, value: &[u8]) -> *mut Arc<Update> {
    let mut handle = null_mut();
    assert_eq!(
        create_update(null(), slot, c"Slot".as_ptr(), &mut handle),
        S_OK
    );
    let written = write_blob(
        null(),
        handle,
        c"value".as_ptr(),
        value.as_ptr(),
        value.len(),
    );
    assert_eq!(written, S_OK);
    handle
}

/// Submits on the worker, as with `MUD_SAVE_WORKER=1`.
fn submit(update: *const Arc<Update>, block: *mut AsyncBlock) -> HRESULT {
    submit_with(update, block, true)
}

/// An earlier operation holds its turn until released, so the saves
/// submitted meanwhile stay pending. The timeout only bounds a regression.
fn block_commits() -> mpsc::Sender<()> {
    let (entered, ready) = mpsc::channel();
    let (release, wait) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        let _turn = saves_lock();
        if entered.send(()).is_ok() {
            let _ = wait.recv_timeout(TIMEOUT);
        }
    });
    ready.recv_timeout(TIMEOUT).unwrap();
    release
}

/// Two submits stay pending while an earlier operation holds the turn (the
/// title's thread is not held up); the handle changed after a submit does
/// not change what it writes; a read issued later waits and sees both; each
/// call reports success only once its version is on disk; a manual
/// completion port gets the routine.
#[test]
fn pending_saves_commit_in_order_before_a_read_and_a_manual_completion() {
    extern "system" fn completed(block: *mut AsyncBlock) {
        let hr = submit_result(null(), block);
        // SAFETY: the test dispatches this routine with a live result slot.
        unsafe { (*block).context.cast::<HRESULT>().write(hr) };
    }

    let fixture = tempfile::tempdir().unwrap();
    let slot = Provider {
        root: fixture.path().into(),
    }
    .container("slot");
    let mut first = block();
    let mut second = block();
    let mut observed = E_PENDING;
    assert_eq!(XTaskQueueCreate(0, 0, &mut first.queue), S_OK);
    first.callback = Some(completed);
    first.context = (&raw mut observed).cast();
    let release = block_commits();
    let a = update(&slot, b"old");
    assert_eq!(
        write_blob(null(), a, c"kept".as_ptr(), b"abc".as_ptr(), 3),
        S_OK
    );
    assert_eq!(submit(a, &mut first), S_OK);
    // After the submit: not part of it.
    assert_eq!(delete_blob(null(), a, c"kept".as_ptr()), S_OK);
    close_update(null(), a);
    let b = update(&slot, b"new");
    // The block is still in flight.
    assert_eq!(submit(b, &mut first), E_INVALIDARG);
    assert_eq!(submit(b, &mut second), S_OK);
    close_update(null(), b);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(submit_result(null(), &mut first), E_PENDING);
    assert_eq!(XAsyncGetStatus(&mut second, false), E_PENDING);
    assert!(!slot.dir.exists());
    release.send(()).unwrap();

    // No status wait or dispatch before this read: it waits its turn.
    assert_eq!(
        read(&slot, None).unwrap(),
        [
            ("kept".into(), b"abc".to_vec()),
            ("value".into(), b"new".to_vec())
        ]
    );
    assert_eq!(XAsyncGetStatus(&mut second, true), S_OK);
    assert_eq!(XAsyncGetStatus(&mut first, true), S_OK);
    // Both versions were committed in order: the second replaced the first.
    assert!(slot.dir.join("v2").is_dir());
    assert!(!slot.dir.join("v1").exists());
    assert_eq!(observed, E_PENDING);
    assert!(XTaskQueueDispatch(first.queue, 1, 10_000));
    assert_eq!(observed, S_OK);
    assert!(!XTaskQueueDispatch(first.queue, 1, 0));
    // The routine is the title's again once it ran.
    assert!(first.callback.is_some());
    XTaskQueueCloseHandle(first.queue);
}

/// Success is published only after the version is committed: whenever the
/// call reads done, the files are there.
#[test]
fn success_is_reported_only_after_the_commit() {
    let fixture = tempfile::tempdir().unwrap();
    let slot = Provider {
        root: fixture.path().into(),
    }
    .container("slot");
    for round in 0..32_u32 {
        let mut b = block();
        let value = round.to_le_bytes();
        let u = update(&slot, &value);
        assert_eq!(submit(u, &mut b), S_OK);
        close_update(null(), u);
        let hr = loop {
            let hr = XAsyncGetStatus(&mut b, false);
            if hr != E_PENDING {
                break hr;
            }
            std::thread::yield_now();
        };
        assert_eq!(hr, S_OK);
        // Straight from the disk, outside the FIFO.
        let version = current_named(&slot.dir, "slot").unwrap().unwrap();
        assert_eq!(version.dir, slot.dir.join(format!("v{}", round + 1)));
        assert_eq!(std::fs::read(version.blob(0)).unwrap(), value);
    }
}

/// Each call gets its own result, failures included, and the routines run
/// in submit order; a failed update changes nothing on disk.
#[test]
fn results_reach_each_call_in_submit_order() {
    const COUNT: usize = 12;
    type Context = (usize, mpsc::Sender<(usize, HRESULT)>);
    extern "system" fn completed(block: *mut AsyncBlock) {
        // SAFETY: each routine owns its boxed context.
        let (i, send) = *unsafe { Box::from_raw((*block).context.cast::<Context>()) };
        let _ = send.send((i, submit_result(null(), block)));
    }

    let fixture = tempfile::tempdir().unwrap();
    let slot = Provider {
        root: fixture.path().into(),
    }
    .container("slot");
    let mut queue = null();
    assert_eq!(XTaskQueueCreate(0, 0, &mut queue), S_OK);
    let (send, received) = mpsc::channel::<(usize, HRESULT)>();
    let mut blocks: Vec<Box<AsyncBlock>> = (0..COUNT).map(|_| Box::new(block())).collect();
    let release = block_commits();
    for (i, b) in blocks.iter_mut().enumerate() {
        b.queue = queue;
        b.callback = Some(completed);
        b.context = Box::into_raw(Box::new((i, send.clone()))).cast();
        // Every third one is too big, as only the commit finds out.
        let data = if i % 3 == 2 {
            vec![0; MAX_UPDATE + 1]
        } else {
            (i as u32).to_le_bytes().to_vec()
        };
        let u = give(Arc::new(Update {
            name: slot.name.clone(),
            dir: slot.dir.clone(),
            display: None,
            changes: vec![("value".into(), Some(data))],
        }));
        assert_eq!(submit(u, &mut **b), S_OK);
        close_update(null(), u);
    }
    release.send(()).unwrap();
    for i in 0..COUNT {
        assert!(XTaskQueueDispatch(queue, 1, 10_000), "routine {i}");
        let expected = if i % 3 == 2 { UPDATE_TOO_BIG } else { S_OK };
        assert_eq!(received.recv_timeout(TIMEOUT).unwrap(), (i, expected));
    }
    let last = (COUNT - 1 - usize::from((COUNT - 1) % 3 == 2)) as u32;
    assert_eq!(read(&slot, None).unwrap()[0].1, last.to_le_bytes());
    XTaskQueueCloseHandle(queue);
}

/// A cancellation ends the title's wait, not the accepted commit, and the
/// worker leaves the block alone once the title has begun another call on it.
#[test]
fn a_cancellation_ends_the_wait_not_the_accepted_save() {
    let fixture = tempfile::tempdir().unwrap();
    let slot = Provider {
        root: fixture.path().into(),
    }
    .container("slot");
    let mut b = block();
    let release = block_commits();
    let first = update(&slot, b"accepted");
    assert_eq!(submit(first, &mut b), S_OK);
    close_update(null(), first);
    XAsyncCancel(&mut b);
    assert_eq!(submit_result(null(), &mut b), E_ABORT);
    // The block again, for another save.
    let mut handle = null_mut();
    assert_eq!(create_update(null(), &slot, null(), &mut handle), S_OK);
    assert_eq!(
        write_blob(null(), handle, c"other".as_ptr(), b"x".as_ptr(), 1),
        S_OK
    );
    assert_eq!(submit(handle, &mut b), S_OK);
    close_update(null(), handle);
    release.send(()).unwrap();
    assert_eq!(XAsyncGetStatus(&mut b, true), S_OK);
    assert_eq!(submit_result(null(), &mut b), S_OK);
    assert_eq!(
        read(&slot, None).unwrap(),
        [
            ("other".into(), b"x".to_vec()),
            ("value".into(), b"accepted".to_vec())
        ]
    );
}

/// A commit that fails reports its code through the call and keeps the
/// previous version.
#[cfg(windows)]
#[test]
fn a_failed_commit_reports_its_hresult_and_keeps_the_previous_version() {
    use std::os::windows::fs::OpenOptionsExt;

    let fixture = tempfile::tempdir().unwrap();
    let slot = Provider {
        root: fixture.path().into(),
    }
    .container("slot");
    commit(&slot.dir, 1, "slot", "", &[("value", Source::Data(b"old"))]).unwrap();
    // A leftover that cannot be removed: the commit fails before writing.
    let staged = slot.dir.join("v2.new");
    std::fs::create_dir(&staged).unwrap();
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(staged.join("busy"))
        .unwrap();
    let mut b = block();
    let u = update(&slot, b"new");
    assert_eq!(submit(u, &mut b), S_OK);
    close_update(null(), u);
    assert_eq!(XAsyncGetStatus(&mut b, true), NO_ACCESS);
    assert_eq!(submit_result(null(), &mut b), NO_ACCESS);
    drop(lock);
    assert_eq!(read(&slot, None).unwrap()[0].1, b"old");
}

/// A routine on an immediate port runs off the worker: it can submit again,
/// delete the container behind that save, and wait for the save's status.
#[test]
fn an_immediate_routine_can_wait_for_another_submit_and_a_delete() {
    type Context = (Container, mpsc::Sender<(HRESULT, HRESULT, HRESULT)>);
    extern "system" fn completed(outer: *mut AsyncBlock) {
        // SAFETY: the single routine owns the context and the outer block.
        let (slot, send) = *unsafe { Box::from_raw((*outer).context.cast::<Context>()) };
        let first = submit_result(null(), outer);
        let mut inner = block();
        let next = Arc::new(Update {
            name: slot.name.clone(),
            dir: slot.dir.clone(),
            display: None,
            changes: vec![("value".into(), Some(b"again".to_vec()))],
        });
        let start = submit(&next, &mut inner);
        // Behind the nested save even before its status is read, or that
        // save would bring the deleted container back.
        let removed = delete(slot.dir.parent().unwrap(), &slot.name);
        let second = if start < 0 {
            start
        } else {
            XAsyncGetStatus(&mut inner, true)
        };
        // SAFETY: the test handed this Box to the routine.
        drop(unsafe { Box::from_raw(outer) });
        let _ = send.send((first, second, removed));
    }

    let fixture = tempfile::tempdir().unwrap();
    let slot = Provider {
        root: fixture.path().into(),
    }
    .container("slot");
    let a = update(&slot, b"start");
    let (send, received) = mpsc::channel();
    let mut queue = null();
    assert_eq!(XTaskQueueCreate(3, 3, &mut queue), S_OK);
    let dir = slot.dir.clone();
    let context: Box<Context> = Box::new((slot, send));
    let outer = Box::into_raw(Box::new(AsyncBlock {
        queue,
        context: Box::into_raw(context).cast(),
        callback: Some(completed),
        internal: [0; 4],
    }));
    assert_eq!(submit(a, outer), S_OK);
    close_update(null(), a);
    assert_eq!(received.recv_timeout(TIMEOUT).unwrap(), (S_OK, S_OK, S_OK));
    assert!(!dir.exists());
    XTaskQueueCloseHandle(queue);
}

/// Without the worker a submit is written before it returns, as before.
#[test]
fn without_the_worker_a_submit_is_done_when_it_returns() {
    let fixture = tempfile::tempdir().unwrap();
    let slot = Provider {
        root: fixture.path().into(),
    }
    .container("slot");
    let mut b = block();
    let u = update(&slot, b"now");
    assert_eq!(submit_with(u, &mut b, false), S_OK);
    close_update(null(), u);
    assert_eq!(XAsyncGetStatus(&mut b, false), S_OK);
    assert!(slot.dir.join("v1").is_dir());
}
