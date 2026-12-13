//! `MUD_FG_RECORD_THREAD=1` (FG8 of the speed list's frame generation cost,
//! off by default): on the lane ([`super::async_on`]), our in-between frames
//! are recorded on a thread of their own, not on the line's at the game's
//! present. The line takes the lane fence's next value and hands the request
//! over; this thread records it on a lane list as [`super::on_lane`] does,
//! sends it, and signals that value, in the order handed over. What the
//! passes record is the same (`crate::interp::generate_later`, with the
//! HUD-less picture's verdict as it was at the present); only the thread and
//! the time it is recorded differ. A request the passes cannot make (rare:
//! no textures, a format the card cannot write) shows the game's picture as
//! its in-between frames, copied there, and the value is signalled whatever
//! happens, so the thread showing them never waits on it past its bounds.
//! Nothing gained while the card is the limit; the line's thread spared some
//! 0.2-0.4 ms a frame of recording.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::super::{Host, transition};

/// Whether in-between frames on the lane are recorded on [`run`]'s thread.
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("MUD_FG_RECORD_THREAD");
        if on {
            tracing::info!("frame generation: in-between frames on the lane recorded on a thread of their own (MUD_FG_RECORD_THREAD)");
        }
        on
    })
}

/// One real frame's in-between frames to record on the lane: what
/// `super::record` would have recorded there, with the lane fence's value
/// taken for them.
pub(super) struct Work {
    /// The host fence's value the lane waits for (the copy of the game's
    /// picture; 0: none).
    pub after: u64,
    pub value: u64,
    /// Held by the lane list until it has run.
    pub held: Vec<ID3D12Resource>,
    pub picture: ID3D12Resource,
    pub between: Vec<ID3D12Resource>,
    pub hudless: Option<ID3D12Resource>,
    pub ui: Option<ID3D12Resource>,
    pub reset: bool,
    pub game: u64,
    /// `crate::framegen::hudless_missed` at the present.
    pub missed: bool,
}

// SAFETY: D3D12 objects are free-threaded; a work is used by one thread at a time.
unsafe impl Send for Work {}

/// Works handed over and not yet sent.
static WAITING: AtomicU64 = AtomicU64::new(0);

/// The thread's queue, made at the first use (none: no thread).
fn sender() -> Option<&'static Mutex<Sender<Work>>> {
    static SENDER: OnceLock<Option<Mutex<Sender<Work>>>> = OnceLock::new();
    SENDER
        .get_or_init(|| {
            let (tx, rx) = channel::<Work>();
            let spawned = std::thread::Builder::new().name("mudskipper fg recording".into()).spawn(move || {
                let Some(host) = super::super::host() else {
                    return;
                };
                for work in rx {
                    run(host, work);
                    WAITING.fetch_sub(1, Relaxed);
                }
            });
            match spawned {
                Ok(_) => Some(Mutex::new(tx)),
                Err(e) => {
                    tracing::warn!(error = %e, "frame generation: no thread to record on; on the line's (MUD_FG_RECORD_THREAD)");
                    None
                }
            }
        })
        .as_ref()
}

/// Hands `work` (its `value` set here) to the thread: the lane's fence and
/// the value it signals once the in-between frames are made. `None`: no lane
/// or no thread (recorded on the line's then, as before).
pub(super) fn send(mut work: Work) -> Option<(ID3D12Fence, u64)> {
    let tx = sender()?;
    // (The value taken and the work queued under the lane's lock: in order.)
    let mut guard = super::LANE.lock().unwrap_or_else(|e| e.into_inner());
    let lane = guard.as_mut()?;
    work.value = lane.signalled + 1;
    let value = work.value;
    WAITING.fetch_add(1, Relaxed);
    if tx.lock().unwrap_or_else(|e| e.into_inner()).send(work).is_err() {
        WAITING.fetch_sub(1, Relaxed);
        return None;
    }
    lane.signalled = value;
    Some((lane.fence.clone(), value))
}

/// Waits (at most `most`) until every work handed over is sent.
pub(super) fn drained(most: Duration) {
    let until = Instant::now() + most;
    while WAITING.load(Relaxed) > 0 && Instant::now() < until {
        super::precise_sleep(Duration::from_micros(200));
    }
}

/// Records `work` on a lane list, sends it and signals its value.
fn run(host: &Host, work: Work) {
    let mut guard = super::LANE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(lane) = guard.as_mut() else {
        return;
    };
    let taken = lane.take(host).map(|at| (at, lane.lists[at].list.clone()));
    if let Some((at, list)) = taken {
        let made = crate::interp::generate_later(
            &crate::interp::Request {
                list: &list,
                frame: &work.picture,
                frame_state: D3D12_RESOURCE_STATE_COMMON,
                outputs: work.between.iter().map(|b| (b, D3D12_RESOURCE_STATE_COMMON)).collect(),
                reset: work.reset,
                game: Some(work.game),
                rect: None,
                hudless: work.hudless.as_ref().map(|h| (h, D3D12_RESOURCE_STATE_COMMON)),
                ui: work.ui.as_ref().map(|u| (u, D3D12_RESOURCE_STATE_COMMON)),
            },
            work.missed,
        );
        if made && work.between.len() == 1 {
            crate::fgshadow::lane_blend(&list, work.game, &work.between[0], &work.picture);
        }
        if !made {
            as_it_is(&list, &work.picture, &work.between);
        }
        // SAFETY: an open list of ours, then our queue, the host's fence and
        // a closed list of ours.
        unsafe {
            if list.Close().is_ok()
                && let Ok(sent) = list.cast::<ID3D12CommandList>()
            {
                if work.after == 0 || lane.queue.Wait(&host.fence, work.after).is_ok() {
                    lane.queue.ExecuteCommandLists(&[Some(sent)]);
                }
                let l = &mut lane.lists[at];
                l.done_at = work.value;
                l.held = work.held;
            }
        }
        super::LANE_JOBS.fetch_add(1, Relaxed);
    }
    // (Whatever happened: the thread showing the frames waits for it.)
    // SAFETY: our queue and fence.
    if let Err(e) = unsafe { lane.queue.Signal(&lane.fence, work.value) } {
        tracing::warn!(error = %e, "frame generation: the lane's fence not signalled (MUD_FG_RECORD_THREAD)");
    }
}

/// The game's picture copied into each in-between frame (all in the common
/// state, left so): a request the passes could not make shows the frame as
/// it is.
fn as_it_is(list: &ID3D12GraphicsCommandList, picture: &ID3D12Resource, between: &[ID3D12Resource]) {
    let (common, source, dest) = (D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST);
    let mut pre = vec![transition(picture, common, source)];
    let mut post = vec![transition(picture, source, common)];
    for b in between {
        pre.push(transition(b, common, dest));
        post.push(transition(b, dest, common));
    }
    // SAFETY: an open list of ours; the resources held by the work until it
    // has run.
    unsafe {
        list.ResourceBarrier(&pre);
        for b in between {
            list.CopyResource(b, picture);
        }
        list.ResourceBarrier(&post);
    }
}

/// The lane is the process's: its tests one at a time.
#[cfg(test)]
pub(super) static LANE_TESTS: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    /// On the card: works handed over in turn take the lane fence's values in
    /// order, each reached once its list ran, the lane's one list taken again;
    /// one the passes cannot make (in-between frames without unordered
    /// access) still signals its value, with the picture copied there.
    #[test]
    fn works_are_sent_in_order_and_signal_their_values() {
        let Some(host) = super::super::super::host() else {
            return;
        };
        let _one = LANE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        // (The passes compiled first, as in a run long before: the system's
        // compiler takes a while at the first.)
        crate::interp::compile(&host.device).expect("the passes");
        *super::super::LANE.lock().unwrap() = super::super::Lane::make(host);
        assert!(super::super::LANE.lock().unwrap().is_some(), "a compute queue");
        let format = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;
        let picture = super::super::texture(host, (64, 32), format, false).expect("a texture");
        let between = super::super::texture(host, (64, 32), format, false).expect("a texture");
        let work = || Work {
            after: 0,
            value: 0,
            held: vec![picture.clone(), between.clone()],
            picture: picture.clone(),
            between: vec![between.clone()],
            hudless: None,
            ui: None,
            reset: true,
            game: 0,
            missed: false,
        };
        let mut last = 0;
        for round in 1..=3u64 {
            let (fence, value) = send(work()).expect("handed over");
            assert_eq!(value, round, "the values in turn");
            last = value;
            assert!(
                super::super::ready_at(&fence, value, Instant::now() + Duration::from_secs(5)).is_some(),
                "round {round} signalled"
            );
        }
        drained(Duration::from_secs(5));
        assert_eq!(WAITING.load(Relaxed), 0);
        let lane = super::super::LANE.lock().unwrap().take().unwrap();
        assert_eq!(lane.signalled, last);
        assert_eq!(lane.lists.len(), 1, "the one list was taken again each time");
    }
}
