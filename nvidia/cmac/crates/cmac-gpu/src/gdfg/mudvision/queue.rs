//! The HIGH-priority COMPUTE queue that runs only Mud-Vision work and its fence (interfaces §1.5, L04).
//!
//! Made once, at the first ask, and only when `CMAC_AMD_MUDVISION_QUEUE=compute` (under the master) or
//! `CMAC_AMD_MUDVISION_PROBE=compute` asks for it ([`wanted`]); `config()` reads every switch off on a
//! card that is not AMD's, so nothing is made there. A queue that could not be made is not tried again.
//!
//! The slides' queue (`CMAC_AMD_MUDVISION_QUEUE`, under the master; [`slide_queue`]): `present` (the default)
//! records each slide in the present queue's own list that shows it. `compute` runs it on this queue and
//! `graphics` on the title's graphics queue (a ring of our own DIRECT lists, [`GraphicsSlides`]), each with a
//! signal behind it ([`run_slide`]); the present queue then waits on the GPU for that value inside the
//! present's turn (`present_queue::Present::wait_other`) and shows the picture. Every 5 s event 1007
//! (aux 2 compute, 3 graphics; p 0, 0, 0, slides sent; a note with the slides not made and the runs that fell
//! back to the present queue). With the master off nothing of it is made or called.
//!
//! The order rule of `crate::present_queue` holds here too: a value of a fence is waited for only once its
//! `Signal` call has returned. The queue only `Wait`s on [`Sent`] values (which name exactly those), and a
//! [`Sent`] of its own is handed out only once its `Signal` call returned. A list that ran with no signal
//! behind it is kept, never reset, until a proven [`ComputeQueue::idle`].

use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE, D3D12_COMMAND_LIST_TYPE_COMPUTE, D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC,
    D3D12_COMMAND_QUEUE_PRIORITY_HIGH, D3D12_FENCE_FLAG_NONE, ID3D12CommandAllocator, ID3D12CommandList,
    ID3D12CommandQueue, ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

use super::frame::Sent;
use super::switches::{Config, ProbeOn, SlideQueue};

/// [`Sent::queue`] of a value of this queue's fence (the host queues are `crate::queues::GRAPHICS` and
/// `COMPUTE`, 0 and 1; this is none of them).
pub(crate) const MV_COMPUTE: usize = 0x4d56;
#[allow(dead_code)] // (Called by `dlssfg`'s slide show once the integration patch lands (lane mv2/phases).)
/// [`Sent::queue`] of a value of [`GraphicsSlides`]' fence (sent on the title's graphics queue).
pub(crate) const MV_GRAPHICS: usize = 0x4d57;

/// Lists kept in the ring; with all of them still on the card, [`ComputeQueue::run`] sends nothing.
const MOST_LISTS: usize = 8;

/// The HIGH-priority COMPUTE queue that runs only Mud-Vision work (QUEUE=compute or PROBE=compute). Made once.
pub(crate) struct ComputeQueue {
    pub queue: ID3D12CommandQueue,
    pub fence: ID3D12Fence,
    device: ID3D12Device,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    /// The last value whose `Signal` call returned.
    sent: u64,
    /// The allocators ring: each list with the value signalled behind its last run.
    lists: Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList, u64)>,
    /// Lists that ran with no signal behind them: never reset before a proven [`ComputeQueue::idle`].
    lost: Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList)>,
    /// How many lists ran unsignalled (the guard's `lists_unsent`).
    unsent: u64,
    /// How many runs found every list still on the card.
    busy: u64,
}

// SAFETY: D3D12 queues, fences, devices are free-threaded; the lists and allocators are used only under
// `inner`'s lock.
unsafe impl Send for ComputeQueue {}
// SAFETY: as above.
unsafe impl Sync for ComputeQueue {}

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the switches ask for the queue: QUEUE=compute under the master, or PROBE=compute (which also runs
/// beside plain GDFG). Pure.
pub(crate) fn wanted(cfg: &Config) -> bool {
    (cfg.master && cfg.queue == SlideQueue::Compute) || cfg.probe == ProbeOn::Compute
}

#[allow(dead_code)] // (Called by `dlssfg`'s slide show once the integration patch lands (lane mv2/phases).)
/// The queue the slides run on for `cfg`: QUEUE under the master, the present queue otherwise. Pure.
pub(crate) fn slide_queue(cfg: &Config) -> SlideQueue {
    if cfg.master { cfg.queue } else { SlideQueue::Present }
}

/// The first list of `done_at` (each list's value) the card is past (`reached`). Pure.
fn free_list(done_at: impl IntoIterator<Item = u64>, reached: u64) -> Option<usize> {
    done_at.into_iter().position(|at| at <= reached)
}

pub(crate) fn compute_queue(device: &ID3D12Device) -> Option<&'static ComputeQueue> {
    static MADE: OnceLock<Option<ComputeQueue>> = OnceLock::new();
    if !wanted(super::config()) {
        return None;
    }
    MADE.get_or_init(|| match make(device) {
        Ok(q) => {
            tracing::info!(
                "Mud-Vision: a HIGH-priority compute queue of its own made (CMAC_AMD_MUDVISION_QUEUE / _PROBE=compute)"
            );
            if mudskipper_blackbox::running() {
                mudskipper_blackbox::setting("mudvision.compute_queue", "made");
            }
            Some(q)
        }
        Err(e) => {
            tracing::warn!(error = %e, "Mud-Vision: no compute queue of its own could be made (not tried again)");
            if mudskipper_blackbox::running() {
                mudskipper_blackbox::setting("mudvision.compute_queue", "refused");
            }
            None
        }
    })
    .as_ref()
}

fn make(device: &ID3D12Device) -> windows::core::Result<ComputeQueue> {
    let desc = D3D12_COMMAND_QUEUE_DESC {
        Type: D3D12_COMMAND_LIST_TYPE_COMPUTE,
        Priority: D3D12_COMMAND_QUEUE_PRIORITY_HIGH.0,
        ..Default::default()
    };
    // SAFETY: plain creations of objects of ours.
    unsafe {
        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&desc)?;
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        Ok(ComputeQueue { queue, fence, device: device.clone(), inner: Mutex::new(Inner::default()) })
    }
}

/// What [`Inner::run`] did.
enum Ran {
    /// Sent, with this value signalled behind it.
    Sent(u64),
    /// `record` said no: nothing sent (the list is reset at its next use).
    NotMade,
    /// Nothing could be had or sent, or it ran with no signal behind it.
    Failed,
}

impl Inner {
    /// The ring's run: a free list of type `kind` (made where fewer than [`MOST_LISTS`]), recorded by
    /// `record`, closed, then `send` (the waits, `ExecuteCommandLists`, the `Signal` of the value given).
    /// `reached`: the fence's completed value.
    fn run(
        &mut self,
        device: &ID3D12Device,
        kind: D3D12_COMMAND_LIST_TYPE,
        reached: u64,
        record: impl FnOnce(&ID3D12GraphicsCommandList) -> bool,
        send: impl FnOnce(&ID3D12CommandList, u64) -> Result<(), Unsent>,
    ) -> Ran {
        if reached == u64::MAX {
            return Ran::Failed;
        }
        let at = match free_list(self.lists.iter().map(|l| l.2), reached) {
            Some(at) => at,
            None if self.lists.len() < MOST_LISTS => {
                // SAFETY: plain creations of objects of ours; the list is made closed.
                let made = unsafe {
                    device.CreateCommandAllocator::<ID3D12CommandAllocator>(kind).and_then(|allocator| {
                        let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, kind, &allocator, None)?;
                        list.Close()?;
                        Ok((allocator, list))
                    })
                };
                let Ok((allocator, list)) = made else { return Ran::Failed };
                self.lists.push((allocator, list, 0));
                self.lists.len() - 1
            }
            None => {
                self.busy += 1;
                return Ran::Failed;
            }
        };
        let (allocator, list) = (self.lists[at].0.clone(), self.lists[at].1.clone());
        // SAFETY: the list and its allocator are past their last run on the card (`free_list`).
        if unsafe { allocator.Reset().and_then(|()| list.Reset(&allocator, None)) }.is_err() {
            self.lists.swap_remove(at);
            return Ran::Failed;
        }
        let made = record(&list);
        // SAFETY: our list, recorded above.
        if unsafe { list.Close() }.is_err() {
            // Half recorded: not sent; reset at its next use.
            return Ran::Failed;
        }
        if !made {
            return Ran::NotMade;
        }
        let Ok(as_list) = list.cast::<ID3D12CommandList>() else { return Ran::Failed };
        let value = self.sent + 1;
        match send(&as_list, value) {
            Ok(()) => {
                self.sent = value;
                self.lists[at].2 = value;
                Ran::Sent(value)
            }
            Err(Unsent::Before) => Ran::Failed,
            Err(Unsent::Unsignalled(e)) => {
                let (allocator, list, _) = self.lists.swap_remove(at);
                self.lost.push((allocator, list));
                self.unsent += 1;
                tracing::warn!(error = %e, "Mud-Vision: a list of ours ran with no signal behind it; kept until its queue is idle");
                Ran::Failed
            }
        }
    }
}

/// Why a ring's `send` did not end with a signal.
enum Unsent {
    /// Nothing was sent (a wait refused): the list may be reset.
    Before,
    /// The list was sent but its `Signal` failed: it is kept until a proven idle.
    Unsignalled(windows::core::Error),
}

impl ComputeQueue {
    /// Waits (on the GPU) for `after` (a `Sent`), runs `record`, signals; returns the sent value.
    /// None: nothing could be had or sent (every list still on the card, a removed device, a failed call),
    /// or the list ran with no signal behind it (kept until a proven [`ComputeQueue::idle`]).
    pub fn run(&self, after: &[(&ID3D12Fence, Sent)], record: impl FnOnce(&ID3D12GraphicsCommandList)) -> Option<Sent> {
        match self.run_made(after, |list| {
            record(list);
            true
        }) {
            Ran::Sent(value) => Some(Sent { queue: MV_COMPUTE, value }),
            Ran::NotMade | Ran::Failed => None,
        }
    }

    /// [`ComputeQueue::run`] where `record` may say no (nothing is sent then).
    fn run_made(&self, after: &[(&ID3D12Fence, Sent)], record: impl FnOnce(&ID3D12GraphicsCommandList) -> bool) -> Ran {
        let mut inner = held(&self.inner);
        // SAFETY: our fence.
        let reached = unsafe { self.fence.GetCompletedValue() };
        inner.run(&self.device, D3D12_COMMAND_LIST_TYPE_COMPUTE, reached, record, |list, value| {
            for (fence, sent) in after {
                // SAFETY: a live fence and a value whose signal was sent (`Sent`).
                if unsafe { self.queue.Wait(*fence, sent.value) }.is_err() {
                    return Err(Unsent::Before);
                }
            }
            // SAFETY: our queue, a closed list, our fence.
            unsafe {
                self.queue.ExecuteCommandLists(&[Some(list.clone())]);
                self.queue.Signal(&self.fence, value).map_err(Unsent::Unsignalled)
            }
        })
    }

    /// Whether the queue ran everything sent to it, waiting at most `most`: a new signal is sent and waited
    /// for. On true, the lists that ran unsignalled are let go.
    #[allow(dead_code)] // (The guard's lists_unsent (1019) and QUEUE=compute slides are not wired yet: L16 note 5.)
    pub fn idle(&self, most: std::time::Duration) -> bool {
        let mut inner = held(&self.inner);
        let value = inner.sent + 1;
        // SAFETY: our queue and fence.
        if unsafe { self.queue.Signal(&self.fence, value) }.is_err() {
            return false;
        }
        inner.sent = value;
        drop(inner);
        if !self.reached(value, most) {
            return false;
        }
        held(&self.inner).lost.clear();
        true
    }

    #[allow(dead_code)] // (The guard's lists_unsent (1019) and QUEUE=compute slides are not wired yet: L16 note 5.)
    fn reached(&self, value: u64, most: Duration) -> bool {
        let done = |v: u64| v != u64::MAX && v >= value;
        // SAFETY: our fence.
        if done(unsafe { self.fence.GetCompletedValue() }) {
            return true;
        }
        // SAFETY: a fresh auto-reset event of ours, closed below; the wait has an end.
        unsafe {
            let Ok(event) = CreateEventW(None, false, false, None) else { return false };
            let ms = u32::try_from(most.as_millis()).unwrap_or(u32::MAX - 1);
            let waited = self.fence.SetEventOnCompletion(value, event).is_ok() && WaitForSingleObject(event, ms) == WAIT_OBJECT_0;
            let _ = CloseHandle(event);
            waited && done(self.fence.GetCompletedValue())
        }
    }

    /// Lists that ran with no signal behind them, and runs refused because every list was on the card.
    #[allow(dead_code)] // (The guard's lists_unsent (1019) and QUEUE=compute slides are not wired yet: L16 note 5.)
    pub fn troubles(&self) -> (u64, u64) {
        let inner = held(&self.inner);
        (inner.unsent, inner.busy)
    }
}

/// The slides' lists of ours on the title's graphics queue (`QUEUE=graphics`): a ring of DIRECT lists and a
/// fence of our own, sent through the host (`Host::run_own` / `run_own_after`, under the queue's lock). Made
/// once, at the first slide.
#[allow(dead_code)] // (Called by `dlssfg`'s slide show once the integration patch lands (lane mv2/phases).)
pub(crate) struct GraphicsSlides {
    pub fence: ID3D12Fence,
    inner: Mutex<Inner>,
}

// SAFETY: as [`ComputeQueue`]: the fence is free-threaded, the lists are used only under `inner`'s lock.
unsafe impl Send for GraphicsSlides {}
// SAFETY: as above.
unsafe impl Sync for GraphicsSlides {}

#[allow(dead_code)] // (Called by `dlssfg`'s slide show once the integration patch lands (lane mv2/phases).)
fn graphics_slides(device: &ID3D12Device) -> Option<&'static GraphicsSlides> {
    static MADE: OnceLock<Option<GraphicsSlides>> = OnceLock::new();
    MADE.get_or_init(|| {
        // SAFETY: a plain fence of ours.
        match unsafe { device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) } {
            Ok(fence) => Some(GraphicsSlides { fence, inner: Mutex::new(Inner::default()) }),
            Err(e) => {
                tracing::warn!(error = %e, "Mud-Vision: no fence for the slides on the graphics queue (not tried again)");
                None
            }
        }
    })
    .as_ref()
}

impl GraphicsSlides {
    #[allow(dead_code)] // (Called by `dlssfg`'s slide show once the integration patch lands (lane mv2/phases).)
    fn run(&self, host: &crate::host::Host, after: &[(&ID3D12Fence, Sent)], record: impl FnOnce(&ID3D12GraphicsCommandList) -> bool) -> Ran {
        let mut inner = held(&self.inner);
        // SAFETY: our fence.
        let reached = unsafe { self.fence.GetCompletedValue() };
        inner.run(&host.device, D3D12_COMMAND_LIST_TYPE_DIRECT, reached, record, |list, value| {
            let Ok(list) = list.cast::<ID3D12GraphicsCommandList>() else { return Err(Unsent::Before) };
            let (last, earlier) = match after.split_last() {
                Some((last, earlier)) => (Some(last), earlier),
                None => (None, after),
            };
            for (fence, sent) in earlier {
                if host.graphics_waits_for(fence, sent.value).is_err() {
                    return Err(Unsent::Before);
                }
            }
            // (`run_own*` sends the list and the signal together; an error there is counted as unsignalled,
            // the safe side: the list is kept until a proven idle.)
            let sent = match last {
                Some((fence, s)) => host.run_own_after(&list, &self.fence, value, (fence, s.value)),
                None => host.run_own(&list, &self.fence, value),
            };
            sent.map_err(Unsent::Unsignalled)
        })
    }
}

/// What [`run_slide`] did with a slide.
#[allow(dead_code)] // (Called by `dlssfg`'s slide show once the integration patch lands (lane mv2/phases).)
pub(crate) enum SlideRun {
    /// The present queue records it in the list that shows it (QUEUE=present, or another queue could not
    /// take it: no queue, every list busy, a refused wait).
    Inline,
    /// Sent on another queue: the present queue waits for `value` of `fence` before it shows the picture.
    Sent { fence: ID3D12Fence, value: Sent },
    /// `record` said the slide is not made: N's own picture is shown in its place.
    NotMade,
}

/// A slide on the queue QUEUE names (under the master): `record` writes it into its list of that queue's
/// type (told which, as a compute list may only use the compute-legal states: no PIXEL_SHADER_RESOURCE, no
/// render targets), behind GPU waits for `after`, with a signal behind it. [`SlideRun::Inline`] for the
/// present queue and wherever the other queue could not take it (counted, event 1007's note).
///
/// `compute_ok`: the caller's slide can be recorded on a compute list. Where not (today: N's kept picture
/// rests in COPY_SOURCE | PIXEL_SHADER_RESOURCE, which a compute list may not name in a barrier), QUEUE=compute
/// falls back to the present queue (said once, counted).
#[allow(dead_code)] // (Called by `dlssfg`'s slide show once the integration patch lands (lane mv2/phases).)
pub(crate) fn run_slide(
    host: &crate::host::Host,
    after: &[(&ID3D12Fence, Sent)],
    compute_ok: bool,
    record: impl FnOnce(&ID3D12GraphicsCommandList, SlideQueue) -> bool,
) -> SlideRun {
    let kind = slide_queue(super::config());
    let (ran, fence, queue) = match kind {
        SlideQueue::Present => return SlideRun::Inline,
        SlideQueue::Compute if !compute_ok => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!("Mud-Vision: QUEUE=compute, but the slide's states are not compute-legal yet; slides stay on the present queue");
            });
            slides(kind, Outcome::Inline);
            return SlideRun::Inline;
        }
        SlideQueue::Compute => {
            let Some(q) = compute_queue(&host.device) else {
                slides(kind, Outcome::Inline);
                return SlideRun::Inline;
            };
            (q.run_made(after, |l| record(l, kind)), &q.fence, MV_COMPUTE)
        }
        SlideQueue::Graphics => {
            let Some(g) = graphics_slides(&host.device) else {
                slides(kind, Outcome::Inline);
                return SlideRun::Inline;
            };
            (g.run(host, after, |l| record(l, kind)), &g.fence, MV_GRAPHICS)
        }
    };
    match ran {
        Ran::Sent(value) => {
            slides(kind, Outcome::Sent);
            SlideRun::Sent { fence: fence.clone(), value: Sent { queue, value } }
        }
        Ran::NotMade => {
            slides(kind, Outcome::NotMade);
            SlideRun::NotMade
        }
        Ran::Failed => {
            slides(kind, Outcome::Inline);
            SlideRun::Inline
        }
    }
}

#[allow(dead_code)] // (Called by `dlssfg`'s slide show once the integration patch lands (lane mv2/phases).)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Sent,
    NotMade,
    Inline,
}

/// A window of the slides run off the present queue (pure, tested): per outcome.
#[allow(dead_code)] // (Called by `dlssfg`'s slide show once the integration patch lands (lane mv2/phases).)
#[derive(Default, Debug)]
struct SlideWindow {
    counts: [u64; 3],
}

#[allow(dead_code)] // (Called by `dlssfg`'s slide show once the integration patch lands (lane mv2/phases).)
impl SlideWindow {
    fn add(&mut self, o: Outcome) {
        self.counts[o as usize] += 1;
    }

    /// Event 1007's p and note, and a fresh window; None when nothing ran.
    fn take(&mut self) -> Option<([u64; 4], String)> {
        let [sent, not_made, inline] = std::mem::take(&mut self.counts);
        (sent + not_made + inline > 0).then(|| {
            ([0, 0, 0, sent], format!("not made {not_made}, fell back to the present queue {inline}; card times not measured here"))
        })
    }
}

#[allow(dead_code)] // (Called by `dlssfg`'s slide show once the integration patch lands (lane mv2/phases).)
/// 1007's aux for a slide queue: 1 present (`present.rs`), 2 compute, 3 graphics. Pure.
fn queue_aux(kind: SlideQueue) -> u16 {
    match kind {
        SlideQueue::Present => 1,
        SlideQueue::Compute => 2,
        SlideQueue::Graphics => 3,
    }
}

#[allow(dead_code)] // (Called by `dlssfg`'s slide show once the integration patch lands (lane mv2/phases).)
/// Counts one slide's outcome; every 5 s event 1007 for the queue.
fn slides(kind: SlideQueue, o: Outcome) {
    static WINDOW: Mutex<Option<(SlideWindow, std::time::Instant)>> = Mutex::new(None);
    let mut w = held(&WINDOW);
    let (window, since) = w.get_or_insert_with(|| (SlideWindow::default(), std::time::Instant::now()));
    window.add(o);
    if o == Outcome::Inline && window.counts[Outcome::Inline as usize] == 1 {
        tracing::debug!(?kind, "Mud-Vision: a slide fell back to the present queue (no queue, every list busy, or a refused wait)");
    }
    if since.elapsed() >= Duration::from_secs(5) {
        *since = std::time::Instant::now();
        if let Some((p, note)) = window.take() {
            super::events::emit_note(super::events::QUEUE, queue_aux(kind), p, &note);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gdfg::mudvision::switches::config_for;

    fn cfg(master: bool, queue: SlideQueue, probe: ProbeOn) -> Config {
        let mut c = config_for(|_| None, true);
        c.master = master;
        c.queue = queue;
        c.probe = probe;
        c
    }

    #[test]
    fn wanted_only_for_compute() {
        assert!(!wanted(&cfg(false, SlideQueue::Present, ProbeOn::Off)));
        assert!(!wanted(&cfg(true, SlideQueue::Present, ProbeOn::Off)));
        assert!(!wanted(&cfg(true, SlideQueue::Graphics, ProbeOn::Present)));
        assert!(wanted(&cfg(true, SlideQueue::Compute, ProbeOn::Off)));
        assert!(wanted(&cfg(false, SlideQueue::Present, ProbeOn::Compute)));
        // QUEUE counts only under the master.
        assert!(!wanted(&cfg(false, SlideQueue::Compute, ProbeOn::Off)));
    }

    #[test]
    fn all_off_wants_nothing() {
        assert!(!wanted(&config_for(|_| None, true)));
        assert!(!wanted(&config_for(|_| None, false)));
    }

    #[test]
    fn free_list_is_the_first_the_card_is_past() {
        assert_eq!(free_list([], 5), None);
        assert_eq!(free_list([7, 3, 2], 5), Some(1));
        assert_eq!(free_list([0], 0), Some(0));
        assert_eq!(free_list([6, 7], 5), None);
    }

    #[test]
    fn own_values_name_no_host_queue() {
        for own in [MV_COMPUTE, MV_GRAPHICS] {
            assert_ne!(own, crate::queues::GRAPHICS);
            assert_ne!(own, crate::queues::COMPUTE);
        }
        assert_ne!(MV_COMPUTE, MV_GRAPHICS);
    }

    #[test]
    fn slides_on_the_asked_queue_only_under_the_master() {
        for q in [SlideQueue::Present, SlideQueue::Compute, SlideQueue::Graphics] {
            assert_eq!(slide_queue(&cfg(true, q, ProbeOn::Off)), q);
            assert_eq!(slide_queue(&cfg(false, q, ProbeOn::Off)), SlideQueue::Present);
        }
        // The default: the present queue.
        assert_eq!(slide_queue(&config_for(|_| None, true)), SlideQueue::Present);
        // QUEUE=graphics makes no compute queue.
        assert!(!wanted(&cfg(true, SlideQueue::Graphics, ProbeOn::Off)));
    }

    #[test]
    fn slide_window_counts_and_says() {
        let mut w = SlideWindow::default();
        assert!(w.take().is_none());
        for _ in 0..5 {
            w.add(Outcome::Sent);
        }
        w.add(Outcome::NotMade);
        w.add(Outcome::Inline);
        w.add(Outcome::Inline);
        let (p, note) = w.take().unwrap();
        assert_eq!(p, [0, 0, 0, 5]);
        assert!(note.contains("not made 1") && note.contains("present queue 2"), "{note}");
        assert!(w.take().is_none(), "a fresh window");
        assert_eq!((queue_aux(SlideQueue::Present), queue_aux(SlideQueue::Compute), queue_aux(SlideQueue::Graphics)), (1, 2, 3));
    }
}
