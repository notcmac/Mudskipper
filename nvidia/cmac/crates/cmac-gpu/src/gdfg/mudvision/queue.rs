//! The HIGH-priority COMPUTE queue that runs only Mud-Vision work and its fence (interfaces §1.5, L04).
//!
//! Made once, at the first ask, and only when `CMAC_AMD_MUDVISION_QUEUE=compute` (under the master) or
//! `CMAC_AMD_MUDVISION_PROBE=compute` asks for it ([`wanted`]); `config()` reads every switch off on a
//! card that is not AMD's, so nothing is made there. A queue that could not be made is not tried again.
//!
//! The order rule of `crate::present_queue` holds here too: a value of a fence is waited for only once its
//! `Signal` call has returned. The queue only `Wait`s on [`Sent`] values (which name exactly those), and a
//! [`Sent`] of its own is handed out only once its `Signal` call returned. A list that ran with no signal
//! behind it is kept, never reset, until a proven [`ComputeQueue::idle`].

use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_COMPUTE, D3D12_COMMAND_QUEUE_DESC, D3D12_COMMAND_QUEUE_PRIORITY_HIGH, D3D12_FENCE_FLAG_NONE,
    ID3D12CommandAllocator, ID3D12CommandQueue, ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

use super::frame::Sent;
use super::switches::{Config, ProbeOn, SlideQueue};

/// [`Sent::queue`] of a value of this queue's fence (the host queues are `crate::queues::GRAPHICS` and
/// `COMPUTE`, 0 and 1; this is none of them).
pub(crate) const MV_COMPUTE: usize = 0x4d56;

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

impl ComputeQueue {
    /// Waits (on the GPU) for `after` (a `Sent`), runs `record`, signals; returns the sent value.
    /// None: nothing could be had or sent (every list still on the card, a removed device, a failed call),
    /// or the list ran with no signal behind it (kept until a proven [`ComputeQueue::idle`]).
    pub fn run(&self, after: &[(&ID3D12Fence, Sent)], record: impl FnOnce(&ID3D12GraphicsCommandList)) -> Option<Sent> {
        let mut inner = held(&self.inner);
        // SAFETY: our fence.
        let reached = unsafe { self.fence.GetCompletedValue() };
        if reached == u64::MAX {
            return None;
        }
        let at = match free_list(inner.lists.iter().map(|l| l.2), reached) {
            Some(at) => at,
            None if inner.lists.len() < MOST_LISTS => {
                // SAFETY: plain creations of objects of ours; the list is made closed.
                let made = unsafe {
                    self.device.CreateCommandAllocator::<ID3D12CommandAllocator>(D3D12_COMMAND_LIST_TYPE_COMPUTE).and_then(
                        |allocator| {
                            let list: ID3D12GraphicsCommandList =
                                self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COMPUTE, &allocator, None)?;
                            list.Close()?;
                            Ok((allocator, list))
                        },
                    )
                };
                let (allocator, list) = made.ok()?;
                inner.lists.push((allocator, list, 0));
                inner.lists.len() - 1
            }
            None => {
                inner.busy += 1;
                return None;
            }
        };
        let (allocator, list) = (inner.lists[at].0.clone(), inner.lists[at].1.clone());
        // SAFETY: the list and its allocator are past their last run on the card (`free_list`).
        if unsafe { allocator.Reset().and_then(|()| list.Reset(&allocator, None)) }.is_err() {
            inner.lists.swap_remove(at);
            return None;
        }
        record(&list);
        // SAFETY: our list, recorded above.
        if unsafe { list.Close() }.is_err() {
            // Half recorded: not sent; reset at its next use.
            return None;
        }
        for (fence, sent) in after {
            // SAFETY: a live fence and a value whose signal was sent (`Sent`).
            if unsafe { self.queue.Wait(*fence, sent.value) }.is_err() {
                return None;
            }
        }
        let value = inner.sent + 1;
        // SAFETY: our queue, a closed list, our fence.
        let signalled = unsafe {
            let as_list = list.cast().ok();
            if as_list.is_none() {
                return None;
            }
            self.queue.ExecuteCommandLists(&[as_list]);
            self.queue.Signal(&self.fence, value)
        };
        match signalled {
            Ok(()) => {
                inner.sent = value;
                inner.lists[at].2 = value;
                Some(Sent { queue: MV_COMPUTE, value })
            }
            Err(e) => {
                let (allocator, list, _) = inner.lists.swap_remove(at);
                inner.lost.push((allocator, list));
                inner.unsent += 1;
                tracing::warn!(error = %e, "Mud-Vision: a compute list ran with no signal behind it; kept until the queue is idle");
                None
            }
        }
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
        assert_ne!(MV_COMPUTE, crate::queues::GRAPHICS);
        assert_ne!(MV_COMPUTE, crate::queues::COMPUTE);
    }
}
