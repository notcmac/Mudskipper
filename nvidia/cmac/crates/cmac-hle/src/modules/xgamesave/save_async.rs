//! sc-barriers-18 (AMD speed plan, cache-async lane): a game save's update is written on a save
//! worker of ours, not inside the title's `XGameSaveSubmitUpdateAsync` call. Only on an AMD card
//! (0x1002) with `CMAC_AMD_SAVE_ASYNC` set (`cmac_gpu::amd_speed::cache_async::save_async`); off
//! by default, and on every other card the save is written inside the call as before.
//!
//! On:
//! - the title's call copies the update (the title may close it right after) and queues the copy
//!   on one worker thread, in the order of the calls, so two saves are written in the order the
//!   title made them. The call stays pending (`xasync::pending_with`) until the copy is written,
//!   and completes with the write's HRESULT, as the call made in place did.
//! - every other save operation the title makes (reads, deletes, quota, lists, a provider's
//!   opening) first waits for the queued saves ([`wait_idle`], in `saves_lock`), so it sees what
//!   the title submitted before it, as it did when the save was written inside the call.
//! - the title's ending (`drain`) waits for the queued saves, within the same grace, then for the
//!   save lock as before.
//!
//! Off, nothing is ever queued: [`wait_idle`] is one atomic load that finds nothing queued, and
//! [`idle_within`] gives the whole grace back at once.
//!
//! Black box: 746 `game.save_submit` (each save, `cache_async::GameSave`), 747 `game.save_wait`
//! (the title waited for queued saves: aux 0 another save operation, 1 the ending; words µs
//! waited, saves queued when it began, 0, 0).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use cmac_gpu::amd_speed::cache_async::{self as lane, GameSave};

use super::{HRESULT, Update};

/// `game.save_wait` (sc-barriers-18).
pub(super) const SAVE_WAIT_CODE: u16 = 747;

/// Saves queued and not written yet. Only ever above 0 with the switch on.
static QUEUED: AtomicUsize = AtomicUsize::new(0);
/// Woken when [`QUEUED`] falls.
static IDLE: (Mutex<()>, Condvar) = (Mutex::new(()), Condvar::new());

thread_local! {
    /// The save worker: its own writes take the save lock without waiting for the queue.
    static WORKER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether this save is written on the worker (sc-barriers-18's switch).
pub(super) fn on() -> bool {
    lane::save_async()
}

/// Whether today's in-call save is timed and recorded (the W0 counters on an AMD card).
pub(super) fn timed_in_call() -> bool {
    lane::save_timed(false)
}

/// The calling thread's Windows id.
pub(super) fn thread_id() -> u32 {
    // SAFETY: no preconditions.
    unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
}

/// Bytes of blob data an update brings.
pub(super) fn bytes(update: &Update) -> u64 {
    update.changes.iter().map(|(_, d)| d.as_ref().map_or(0, |d| d.len() as u64)).sum()
}

/// One queued save: the update's copy, and where its result goes.
struct Job {
    update: Update,
    done: Arc<Done>,
}

/// A queued save's result, and its figures until both halves are in.
pub(super) struct Done {
    result: Mutex<Option<HRESULT>>,
    ready: Condvar,
    note: Mutex<Note>,
}

/// The save's figures: the title's half (its call's time) and the worker's (the write), recorded
/// by the second of the two to arrive.
struct Note {
    save: GameSave,
    caller: Option<Duration>,
    written: bool,
}

impl Done {
    fn new(save: GameSave) -> Arc<Done> {
        let note = Note { save, caller: None, written: false };
        Arc::new(Done { result: Mutex::new(None), ready: Condvar::new(), note: Mutex::new(note) })
    }

    /// Waits for the write's HRESULT.
    pub(super) fn wait(&self) -> HRESULT {
        let mut r = self.result.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(hr) = *r {
                return hr;
            }
            r = self.ready.wait(r).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn set(&self, hr: HRESULT) {
        *self.result.lock().unwrap_or_else(|e| e.into_inner()) = Some(hr);
        self.ready.notify_all();
    }

    /// The title's call returned after `caller`.
    pub(super) fn caller_done(&self, caller: Duration) {
        let mut n = self.note.lock().unwrap_or_else(|e| e.into_inner());
        n.caller = Some(caller);
        Self::record(&n);
    }

    fn written(&self, failed: bool, write: Duration) {
        let mut n = self.note.lock().unwrap_or_else(|e| e.into_inner());
        n.save.failed = failed;
        n.save.write = write;
        n.save.writer_thread = thread_id();
        n.written = true;
        Self::record(&n);
    }

    fn record(n: &Note) {
        if let (Some(caller), true) = (n.caller, n.written) {
            lane::note_game_save(&GameSave { caller, ..n.save });
        }
    }
}

/// The worker's queue (made on the first queued save); `None` where its thread could not start.
fn worker() -> Option<&'static Mutex<Sender<Job>>> {
    static SEND: OnceLock<Option<Mutex<Sender<Job>>>> = OnceLock::new();
    SEND.get_or_init(|| {
        let (send, take) = channel::<Job>();
        let spawned = std::thread::Builder::new().name("game save: writer".into()).spawn(move || {
            cmac_tracy::thread_name("game save: writer");
            WORKER.set(true);
            for job in take {
                write(job);
            }
        });
        match spawned {
            Ok(_) => Some(Mutex::new(send)),
            Err(e) => {
                tracing::warn!(%e, "game save: no writer thread; saves are written in the title's call");
                None
            }
        }
    })
    .as_ref()
}

fn write(job: Job) {
    let start = Instant::now();
    let hr = job.update.submit();
    let write = start.elapsed();
    drop(job.update);
    // Written: the title's other operations may go on before its call completes.
    fell();
    job.done.written(hr < 0, write);
    job.done.set(hr);
}

fn fell() {
    QUEUED.fetch_sub(1, Ordering::AcqRel);
    let _l = IDLE.0.lock().unwrap_or_else(|e| e.into_inner());
    IDLE.1.notify_all();
}

/// Queues `update` (the title's copy) on the save worker; `None` where there is no worker (the
/// caller then writes it in place).
pub(super) fn queue(update: Update, caller_thread: u32) -> Option<Arc<Done>> {
    let send = worker()?;
    let ahead = u32::try_from(QUEUED.fetch_add(1, Ordering::AcqRel)).unwrap_or(u32::MAX);
    let done = Done::new(GameSave {
        asynchronous: true,
        failed: false,
        caller: Duration::ZERO,
        write: Duration::ZERO,
        bytes: bytes(&update),
        caller_thread,
        writer_thread: 0,
        ahead,
    });
    let job = Job { update, done: done.clone() };
    if send.lock().unwrap_or_else(|e| e.into_inner()).send(job).is_err() {
        // The worker is gone: the caller writes it in place.
        fell();
        return None;
    }
    Some(done)
}

/// Before any save operation of the title's (`saves_lock`): waits until every queued save is
/// written. Nothing is ever queued with the switch off, so this is one atomic load then.
pub(super) fn wait_idle() {
    if QUEUED.load(Ordering::Acquire) == 0 || WORKER.get() {
        return;
    }
    let start = Instant::now();
    let queued = QUEUED.load(Ordering::Acquire);
    let mut l = IDLE.0.lock().unwrap_or_else(|e| e.into_inner());
    while QUEUED.load(Ordering::Acquire) > 0 {
        l = IDLE.1.wait(l).unwrap_or_else(|e| e.into_inner());
    }
    drop(l);
    note_wait(0, start.elapsed(), queued);
}

/// For the title's ending: waits for the queued saves at most `grace`, and returns what is left
/// of it, or `None` where some are still queued. Off: `Some(grace)` at once.
pub(super) fn idle_within(grace: Duration) -> Option<Duration> {
    if QUEUED.load(Ordering::Acquire) == 0 || WORKER.get() {
        return Some(grace);
    }
    let start = Instant::now();
    let queued = QUEUED.load(Ordering::Acquire);
    let mut l = IDLE.0.lock().unwrap_or_else(|e| e.into_inner());
    while QUEUED.load(Ordering::Acquire) > 0 {
        let Some(left) = grace.checked_sub(start.elapsed()).filter(|d| !d.is_zero()) else {
            drop(l);
            note_wait(1, start.elapsed(), queued);
            return None;
        };
        l = IDLE.1.wait_timeout(l, left).unwrap_or_else(|e| e.into_inner()).0;
    }
    drop(l);
    let waited = start.elapsed();
    note_wait(1, waited, queued);
    Some(grace.saturating_sub(waited))
}

fn note_wait(aux: u16, waited: Duration, queued: usize) {
    let us = u64::try_from(waited.as_micros()).unwrap_or(u64::MAX);
    cmac_gpu::amd_speed::event(SAVE_WAIT_CODE, aux, [us, queued as u64, 0, 0]);
    let what = if aux == 0 { "another save operation" } else { "the ending" };
    tracing::info!("game save: {what} waited {:.2} ms for {queued} queued save(s)", waited.as_secs_f64() * 1000.0);
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::super::xasync::{AsyncBlock, Queue, XAsyncGetResult, XAsyncGetStatus, XTaskQueueCloseHandle, XTaskQueueCreate};
    use super::super::*;
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("cmac-save-async-{name}-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn slot(root: &Path, display: &str, changes: &[(&str, Option<&str>)]) -> Update {
        Update {
            name: "Slot".into(),
            dir: container_dir(root, "Slot"),
            display: Some(display.into()),
            changes: changes.iter().map(|(n, d)| (n.to_string(), d.map(|d| d.as_bytes().to_vec()))).collect(),
        }
    }

    /// The container `Slot`: display name and blobs.
    fn state(root: &Path) -> Option<(String, Vec<(String, Vec<u8>)>)> {
        let c = Provider { root: root.into() }.container("Slot");
        // `read` first: the title's own path, which waits for the queued saves (`saves_lock`).
        let blobs = read(&c, None).ok()?;
        let display = current_named(&c.dir, "Slot").unwrap()?.display;
        Some((display, blobs))
    }

    fn manual_queue() -> *const Queue {
        let mut q = std::ptr::null();
        assert_eq!(XTaskQueueCreate(0, 0, &mut q), S_OK);
        q
    }

    fn block(q: *const Queue) -> Box<AsyncBlock> {
        Box::new(AsyncBlock { queue: q, context: std::ptr::null_mut(), callback: None, internal: [0; 4] })
    }

    /// The call's result as the title reads it (`submit_result`).
    fn result(b: &mut AsyncBlock) -> HRESULT {
        let status = XAsyncGetStatus(b, true);
        let none = std::ptr::null_mut();
        let got = XAsyncGetResult(b, (&raw const SUBMIT).cast(), 0, none, none.cast());
        assert_eq!(status, got);
        got
    }

    #[test]
    fn off_the_save_is_written_inside_the_call_as_today() {
        // The tests never set the switch: off on every card (the switch's own test in cmac-gpu
        // covers other cards with it set).
        if std::env::var_os(lane::SAVE_ASYNC).is_some() {
            return;
        }
        assert!(!on());
        let root = scratch("off");
        let q = manual_queue();
        let h = give(slot(&root, "one", &[("a", Some("A"))]));
        let mut b = block(q);
        assert_eq!(submit_async(std::ptr::null(), h, &mut *b), S_OK);
        // Complete before the call returned, and on disk already: no worker, no pending call.
        assert_eq!(XAsyncGetStatus(&mut *b, false), S_OK);
        assert_eq!(state(&root).unwrap().1, vec![("a".to_string(), b"A".to_vec())]);
        close_update(std::ptr::null(), h);
        assert_eq!(result(&mut b), S_OK);
        XTaskQueueCloseHandle(q);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn async_gives_the_sync_result_and_survives_an_early_close() {
        let (sync_root, async_root) = (scratch("sync"), scratch("async"));
        let q = manual_queue();
        let saves: [&[(&str, Option<&str>)]; 3] =
            [&[("a", Some("A1")), ("b", Some("B1"))], &[("a", Some("A2")), ("b", None)], &[("c", Some("C3"))]];
        for (i, changes) in saves.iter().enumerate() {
            let display = format!("v{i}");
            assert_eq!(slot(&sync_root, &display, changes).submit(), S_OK);
            let h = give(slot(&async_root, &display, changes));
            let mut b = block(q);
            let hr = submit_queued(get(h).unwrap(), &mut *b);
            // The title closes the update at once: the worker writes its own copy.
            close_update(std::ptr::null(), h);
            assert_eq!(hr, S_OK);
            assert_eq!(result(&mut b), S_OK);
        }
        assert_eq!(state(&async_root), state(&sync_root));
        assert_eq!(state(&async_root).unwrap().0, "v2");
        // A failing save fails the same way: the container's folder is under a file.
        let file = async_root.join("not a folder");
        std::fs::write(&file, b"x").unwrap();
        let bad = Update { dir: file.join("Slot"), ..slot(&async_root, "bad", &[("a", Some("A"))]) };
        let sync_hr = bad.clone().submit();
        assert!(sync_hr < 0);
        let mut b = block(q);
        assert_eq!(submit_queued(&bad, &mut *b), S_OK);
        assert_eq!(result(&mut b), sync_hr);
        XTaskQueueCloseHandle(q);
        let _ = std::fs::remove_dir_all(sync_root);
        let _ = std::fs::remove_dir_all(async_root);
    }

    #[test]
    fn queued_saves_keep_the_title_order_and_a_read_waits_for_them() {
        let root = scratch("order");
        let q = manual_queue();
        // Big enough that the writes take a while; queued back to back without waiting.
        let big = "x".repeat(1 << 20);
        let mut blocks = Vec::new();
        for i in 0..8 {
            let value = format!("{i}{big}");
            let h = give(slot(&root, &format!("v{i}"), &[("a", Some(value.as_str()))]));
            let mut b = block(q);
            assert_eq!(submit_queued(get(h).unwrap(), &mut *b), S_OK);
            close_update(std::ptr::null(), h);
            blocks.push(b);
        }
        // Read at once, before waiting for any call: sees the last save, as in-call writes did.
        let (display, blobs) = state(&root).unwrap();
        assert_eq!(display, "v7");
        assert_eq!(blobs[0].1[0], b'7');
        for b in &mut blocks {
            assert_eq!(result(b), S_OK);
        }
        // The ending finds nothing left to wait for.
        assert!(idle_within(Duration::from_secs(3)).is_some());
        XTaskQueueCloseHandle(q);
        let _ = std::fs::remove_dir_all(root);
    }
}
