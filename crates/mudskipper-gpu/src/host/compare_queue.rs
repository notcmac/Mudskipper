//! The compare after a submission's lists on a compute queue of its own
//! (`MUD_COMPARE_QUEUE`; off by default; `MUD_AB` can pick it in every
//! build).
//!
//! With the card's costs measured (`MUD_SHADER_COSTS`), the compare after
//! the lists costs about 0.25 ms on the drawing queue each time (3-4 a
//! frame), and the probes (`MUD_CARD_PROBES=3`, recording 092151) put all
//! of it on the change into the first list of ours after the title's last
//! one: an empty list there took the whole gap (0.10-0.25 ms each), the
//! compare behind it started 2 µs after it, and the compare's own barrier
//! took nothing.
//!
//! With the switch the compare is a compute list, and the drawing queue
//! does not change into it: behind the submission's lists it signals a
//! fence of ours, the compute queue waits for that, runs the compare and
//! signals the host fence with the submission's value (so whatever waits
//! for the submission, its landing first, waits for its compare too), and
//! the drawing queue waits for that before anything sent later (the next
//! submission's lists change the copies the compare reads and writes).
//! Not with `cq` stage 2 (that one has its own compute queue and its own
//! way), nor with `MUD_GPU_TIMING` (lists sent in groups).
//!
//! **Verdict (2026-12-11): kept off, it is slower.** In the native A/B
//! with the card's costs (play-1796993752, recording 125554), the compares
//! did go to their own queue (4.4-4.9 a frame). But the gap before them
//! grew from 0.81 to 1.05 ms a frame (the two hand-offs between the
//! queues), the gaps between lists from 3.32 to 3.81 ms, and the card's
//! time from 21.81 to 22.66 ms. The frame was 24.33 ms mean against 22.56
//! (p90 28.9 against 26.2). The hand-offs cost more than the drain they
//! replace.

use super::*;
use std::sync::Mutex;
use std::sync::OnceLock;

/// The compare's queue and the fence the drawing queue signals for it.
struct Queue {
    queue: ID3D12CommandQueue,
    behind: ID3D12Fence,
}

static QUEUE: OnceLock<Option<Queue>> = OnceLock::new();

/// Compares waiting for their submission's signal, by its value.
static WAITING: Mutex<Vec<(u64, ID3D12CommandList)>> = Mutex::new(Vec::new());

/// Since the start: compares sent on the compare's queue, and the signals
/// that took them there (more compares than signals: submissions the send
/// stage sent as one).
pub(super) static SENT: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// `MUD_COMPARE_QUEUE` as set: on for `1`.
fn on_of(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

/// Whether the compare of a submission recorded now goes to its own queue.
pub(super) fn on(device: &ID3D12Device) -> bool {
    static BIT: OnceLock<Result<bool, u32>> = OnceLock::new();
    let wanted = match BIT.get_or_init(|| match crate::ab::bit("MUD_COMPARE_QUEUE") {
        Some(bit) => Err(bit),
        None => Ok(on_of(std::env::var("MUD_COMPARE_QUEUE").ok().as_deref())),
    }) {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    };
    wanted && cq::stage() < 2 && !grouped() && made(device).is_some()
}

/// Lists sent in groups, each with its own value (`MUD_GPU_TIMING`).
fn grouped() -> bool {
    #[cfg(feature = "diagnostics")]
    {
        timing()
    }
    #[cfg(not(feature = "diagnostics"))]
    {
        false
    }
}

/// The queue, made on first use (none if it could not be).
fn made(device: &ID3D12Device) -> Option<&'static Queue> {
    QUEUE
        .get_or_init(|| {
            // SAFETY: plain object creation.
            let made = unsafe {
                (|| -> windows::core::Result<Queue> {
                    Ok(Queue {
                        queue: device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                            Type: D3D12_COMMAND_LIST_TYPE_COMPUTE,
                            Priority: D3D12_COMMAND_QUEUE_PRIORITY_NORMAL.0,
                            ..Default::default()
                        })?,
                        behind: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                    })
                })()
            };
            match made {
                Ok(q) => {
                    tracing::info!("the compare after a submission's lists may go to a compute queue of its own (MUD_COMPARE_QUEUE)");
                    Some(q)
                }
                Err(e) => {
                    tracing::warn!(error = %e, "no queue for the compare: it stays on the drawing queue (MUD_COMPARE_QUEUE)");
                    None
                }
            }
        })
        .as_ref()
}

/// The compare `check` goes with the signal of submission `value`
/// ([`signal`]), which every way of sending a submission gives once its
/// lists are on the drawing queue.
pub(super) fn hold(value: u64, check: ID3D12CommandList) {
    WAITING.lock().unwrap_or_else(|e| e.into_inner()).push((value, check));
}

/// With a compare held for submission `value`: the drawing queue signals
/// our fence, the compare's queue waits for it, runs the compare and
/// signals `fence` with `value`, and the drawing queue waits for that.
/// `None` if no compare is held for it (the caller signals as before).
///
/// # Safety
/// As `Signal`'s; `fence` is the host fence.
pub(super) unsafe fn signal(queue: &ID3D12CommandQueue, fence: &ID3D12Fence, value: u64) -> Option<windows::core::Result<()>> {
    // (Those of earlier values too: two submissions sent as one by the send
    // stage signal only the later's value.)
    let lists: Vec<Option<ID3D12CommandList>> = {
        let mut waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner());
        if !waiting.iter().any(|(v, _)| *v <= value) {
            return None;
        }
        waiting.sort_by_key(|(v, _)| *v);
        let upto = waiting.partition_point(|(v, _)| *v <= value);
        waiting.drain(..upto).map(|(_, check)| Some(check)).collect()
    };
    let Some(Some(q)) = QUEUE.get() else {
        // (Held only with the queue made.)
        return Some(Err(windows::core::Error::from(windows::Win32::Foundation::E_UNEXPECTED)));
    };
    SENT[1].fetch_add(1, Ordering::Relaxed);
    // SAFETY: the caller's; our queue and fence, each value waited for is
    // signalled right before (values grow with the submissions').
    Some(unsafe {
        (|| -> windows::core::Result<()> {
            queue.Signal(&q.behind, value)?;
            q.queue.Wait(&q.behind, value)?;
            costs::called(&q.queue, &lists);
            q.queue.ExecuteCommandLists(&lists);
            SENT[0].fetch_add(lists.len() as u64, Ordering::Relaxed);
            q.queue.Signal(fence, value)?;
            queue.Wait(fence, value)
        })()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `MUD_COMPARE_QUEUE`: off unless `1`.
    #[test]
    fn the_compare_queue_is_off_unless_told() {
        assert!(!on_of(None) && !on_of(Some("0")) && !on_of(Some("")) && on_of(Some("1")) && on_of(Some(" 1 ")));
    }
}
