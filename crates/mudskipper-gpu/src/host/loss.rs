//! Guards for a lost host device (2026-12-12, the device-removed crash of
//! play-1797080240: a page fault at an address nothing of ours held, the
//! report saying "nothing of ours was running" with 9 submissions in the
//! air, and the ray tracing's 1.3 GB rebuild two seconds before told
//! nowhere in the trail). Kept always, said only when the device is lost
//! ([`super::removal_context`], [`super::Host::removal_data`]):
//!
//! - **the submissions in the air**: started and not seen finished, which
//!   are on the card or queued whatever the submitting thread is doing
//!   ([`flights_text`]);
//! - **the queues' fences** ([`watch`]): each fence's last completed value
//!   seen before the loss and when it last moved (a lost device's fences
//!   read `u64::MAX`, so the values are sampled at each submission,
//!   [`sample`]), and the host fence's last value signalled;
//! - **the ray tracing's last events** ([`rt_event`]): builds, rehydrations,
//!   copies and compactions, and the structure memory's chunk mappings, in
//!   a ring of their own that the pipeline library's loads cannot push out
//!   (they filled all 96 entries of the trail in that run);
//! - **the faulting address as a title address** ([`as_title_address`]):
//!   the title's reservations, the process's own map, title buffers and
//!   windows, and the structure walks' page copies there. A shader that
//!   took a title address for one of the card's would fault at it.
//!
//! The cost while nothing is lost: one `GetCompletedValue` a watched fence
//! a submission, an atomic a host-fence signal, and a short text a ray
//! tracing event (a few dozen a frame at most, under `MUD_TRAIL`'s switch).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, RwLock};

use windows::Win32::Graphics::Direct3D12::ID3D12Fence;
use windows::core::Interface;

/// A fence of one of our queues, watched for the loss report.
struct Watched {
    name: &'static str,
    fence: ID3D12Fence,
    /// The last completed value read that was not a lost device's.
    seen: AtomicU64,
    /// When `seen` last grew ([`super::now_us`]; 0: never read).
    moved_at: AtomicU64,
    /// The last value we signalled it with, where told ([`signalled`]).
    signalled: AtomicU64,
}

// SAFETY: D3D12 fences are free-threaded; the rest is atomics.
unsafe impl Send for Watched {}
// SAFETY: as above.
unsafe impl Sync for Watched {}

static FENCES: RwLock<Vec<Watched>> = RwLock::new(Vec::new());

/// The fences watched at most: a queue made again and again (a test's)
/// does not grow the list for good.
const FENCES_MOST: usize = 16;

/// Watches `fence` of the queue named `name` for the loss report. Once a
/// fence; the oldest goes past [`FENCES_MOST`].
pub(crate) fn watch(name: &'static str, fence: &ID3D12Fence) {
    let mut all = FENCES.write().unwrap_or_else(|e| e.into_inner());
    if all.iter().any(|w| w.fence.as_raw() == fence.as_raw()) {
        return;
    }
    if all.len() >= FENCES_MOST {
        all.remove(0);
    }
    all.push(Watched {
        name,
        fence: fence.clone(),
        seen: AtomicU64::new(0),
        moved_at: AtomicU64::new(0),
        signalled: AtomicU64::new(0),
    });
}

/// `fence` was signalled with `value` on its queue (the host fence's
/// signals, `super::cq::signal`).
pub(crate) fn signalled(fence: &ID3D12Fence, value: u64) {
    let all = FENCES.read().unwrap_or_else(|e| e.into_inner());
    if let Some(w) = all.iter().find(|w| w.fence.as_raw() == fence.as_raw()) {
        w.signalled.fetch_max(value, Relaxed);
    }
}

/// Reads every watched fence's completed value (at each submission's
/// start): a lost device's `u64::MAX` is not taken.
pub(crate) fn sample() {
    let now = super::now_us();
    let all = FENCES.read().unwrap_or_else(|e| e.into_inner());
    for w in all.iter() {
        // SAFETY: a plain query of a live fence.
        let value = unsafe { w.fence.GetCompletedValue() };
        if value != u64::MAX && w.seen.fetch_max(value, Relaxed) < value {
            w.moved_at.store(now, Relaxed);
        }
    }
}

/// One fence's line ([`fences_text`]): what was signalled and seen
/// completed, when it last moved, and what it reads now.
fn fence_text(name: &str, signalled: u64, seen: u64, moved_ms: Option<f64>, now: u64) -> String {
    let mut text = format!("{name}: ");
    if signalled != 0 {
        text.push_str(&format!("signalled {signalled}, "));
    }
    text.push_str(&format!("completed {seen} as last seen"));
    if signalled > seen {
        text.push_str(&format!(" ({} behind)", signalled - seen));
    }
    match moved_ms {
        Some(ms) => text.push_str(&format!(", last moved {ms:.1} ms before")),
        None => text.push_str(", never seen moving"),
    }
    if now == u64::MAX {
        text.push_str(", reads u64::MAX now (the device is lost)");
    } else if now != seen {
        text.push_str(&format!(", reads {now} now"));
    }
    text
}

/// The watched fences, for the loss report.
pub(crate) fn fences_text() -> String {
    let now_us = super::now_us();
    let all = FENCES.read().unwrap_or_else(|e| e.into_inner());
    if all.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = all
        .iter()
        .map(|w| {
            // SAFETY: a plain query of a live fence.
            let now = unsafe { w.fence.GetCompletedValue() };
            let moved = w.moved_at.load(Relaxed);
            let moved_ms = (moved != 0).then(|| now_us.saturating_sub(moved) as f64 / 1000.0);
            fence_text(w.name, w.signalled.load(Relaxed), w.seen.load(Relaxed), moved_ms, now)
        })
        .collect();
    format!("; the queues' fences: {}", lines.join("; "))
}

/// What the submitting thread was doing (`phase`, as `super::SUBMITTING`),
/// and what of ours was on the card: submissions `started` and not seen
/// `finished` are on the card or queued, whatever the thread does; the one
/// being prepared (`preparing`, its number: 0 none) is counted in `started`
/// and is not on a queue yet.
pub(crate) fn flights_text(phase: u64, started: u64, finished: u64, preparing: u64) -> String {
    let doing = match phase {
        0 => "between submissions",
        1 => "preparing a submission",
        2 => "waiting for the card to run a submission",
        _ => "copying back what a submission wrote",
    };
    let unqueued = u64::from(phase == 1 && preparing != 0 && preparing > finished && preparing <= started);
    let air = started.saturating_sub(finished).saturating_sub(unqueued);
    let of_ours = match air {
        0 => "nothing of ours on the card or queued".to_owned(),
        1 => "1 submission of ours on the card or queued (started, not seen finished)".to_owned(),
        n => format!("{n} submissions of ours on the card or queued (started, not seen finished)"),
    };
    let prepared = if unqueued == 1 { format!("; number {preparing} being prepared, not queued yet") } else { String::new() };
    format!("{doing} ({of_ours}; started {started}, finished {finished}{prepared})")
}

/// The number of the submission being prepared (0: none), for
/// [`flights_text`].
pub(crate) static PREPARING: AtomicU64 = AtomicU64::new(0);

/// The ray tracing's events kept.
const RT_MOST: usize = 64;

/// The ray tracing's last events: when ([`super::now_us`]), the thread, what.
static RT_TRAIL: Mutex<VecDeque<(u64, u32, String)>> = Mutex::new(VecDeque::new());

/// `item` at the back of `queue`, the oldest let go past `most`.
fn push_capped<T>(queue: &mut VecDeque<T>, item: T, most: usize) {
    while queue.len() >= most.max(1) {
        queue.pop_front();
    }
    queue.push_back(item);
}

/// Notes a ray tracing event for the loss report (with the trail,
/// `MUD_TRAIL`); `what` is only run then.
pub(crate) fn rt_event(what: impl FnOnce() -> String) {
    if !super::trail_on() {
        return;
    }
    let entry = (super::now_us(), super::thread_id(), what());
    push_capped(&mut RT_TRAIL.lock().unwrap_or_else(|e| e.into_inner()), entry, RT_MOST);
}

/// The ray tracing's last events, newest last, for the loss report.
pub(crate) fn rt_text() -> String {
    let now = super::now_us();
    let trail = RT_TRAIL.lock().unwrap_or_else(|e| e.into_inner());
    if trail.is_empty() {
        return "; the ray tracing's last events: none".to_owned();
    }
    let mut text = format!("; the ray tracing's last {} events, newest last:", trail.len());
    for (at, thread, what) in trail.iter() {
        text.push_str(&format!("\n  {:.1} ms before, thread {thread}: {what}", now.saturating_sub(*at) as f64 / 1000.0));
    }
    text
}

/// Where a 40-bit address that may be the title's lies, if `va` is one:
/// the title's reservations (`crate::reservations`), the process's own map
/// there, the title buffer or window holding it (`crate::shadow`) and the
/// structure walks' copy of its page (`crate::memory`). For the loss
/// report: a shader that took a title address for the card's faults there.
pub(crate) fn as_title_address(va: u64) -> String {
    let mut text = String::from("; as a title address:");
    text.push_str(&crate::reservations::at_loss(va as usize));
    text.push_str(&process_map(va as usize));
    match crate::shadow::in_buffer(va, 1) {
        Some((start, len)) => text.push_str(&format!(" in title buffer {start:#x}+{len:#x} (offset {:#x})", va - start)),
        None => text.push_str(" in no title buffer"),
    }
    if let Some((start, len, _)) = crate::shadow::spans().into_iter().filter(|s| s.2 && s.0 <= va && va - s.0 < s.1).min_by_key(|s| s.1) {
        text.push_str(&format!(", in a window with a copy {start:#x}+{len:#x}"));
    }
    text.push_str(&crate::memory::page_at_loss(va));
    text
}

/// What the process has at `at` (`VirtualQuery`).
fn process_map(at: usize) -> String {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_FREE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, VirtualQuery};
    // SAFETY: plain data filled in by the query.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer of the right size.
    let n = unsafe { VirtualQuery(at as *const _, &mut info, size_of_val(&info)) };
    if n == 0 {
        return " the process: no answer".to_owned();
    }
    let state = match info.State {
        MEM_COMMIT => "committed",
        MEM_RESERVE => "reserved, not committed",
        MEM_FREE => "free",
        _ => "of an unknown state",
    };
    format!(
        " the process: {state} (protection {:#x}, type {:#x}) in a region {:#x}+{:#x} of the allocation at {:#x};",
        info.Protect, info.Type, info.BaseAddress as usize, info.RegionSize, info.AllocationBase as usize
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The case of the crash: 9 started and not finished while the next was
    /// being prepared is 8 in the air, not "nothing of ours".
    #[test]
    fn submissions_in_the_air_are_told_whatever_the_thread_does() {
        let text = flights_text(1, 58488, 58479, 58488);
        assert!(text.starts_with("preparing a submission (8 submissions of ours on the card or queued"), "{text}");
        assert!(text.contains("number 58488 being prepared, not queued yet"), "{text}");
        assert!(!text.contains("nothing of ours"));
        // Before its number is taken, every started one is in the air.
        assert!(flights_text(1, 58488, 58479, 58400).contains("9 submissions"));
        // Waiting for the card: the one waited for is in the air.
        assert!(flights_text(2, 10, 9, 0).contains("1 submission of ours on the card"));
        // All finished: nothing.
        let quiet = flights_text(0, 10, 10, 0);
        assert!(quiet.starts_with("between submissions (nothing of ours on the card or queued"), "{quiet}");
        // The one being prepared alone: nothing on the card.
        assert!(flights_text(1, 11, 10, 11).contains("nothing of ours"));
        assert!(flights_text(3, 5, 4, 0).starts_with("copying back"));
    }

    #[test]
    fn a_fence_line_says_how_far_behind_and_the_lost_value() {
        let text = fence_text("host", 120, 111, Some(2.5), u64::MAX);
        assert_eq!(text, "host: signalled 120, completed 111 as last seen (9 behind), last moved 2.5 ms before, reads u64::MAX now (the device is lost)");
        let text = fence_text("upload", 0, 7, None, 7);
        assert_eq!(text, "upload: completed 7 as last seen, never seen moving");
    }

    #[test]
    fn the_ring_keeps_the_newest() {
        let mut q = VecDeque::new();
        for n in 0..10 {
            push_capped(&mut q, n, 4);
        }
        assert_eq!(q.into_iter().collect::<Vec<_>>(), vec![6, 7, 8, 9]);
    }

    /// The ray tracing's events are said, newest last, and kept apart from
    /// the trail's (which the pipeline library's loads fill).
    #[test]
    fn ray_tracing_events_survive_a_full_trail() {
        rt_event(|| "built 3 bottoms into 0x100+0x200".into());
        for n in 0..super::super::TRAIL_MOST + 5 {
            super::super::trail(|| format!("pipeline library: loaded {n}"));
        }
        let text = super::super::removal_context();
        assert!(text.contains("built 3 bottoms into 0x100+0x200"), "{text}");
        assert!(text.contains("the ray tracing's last"), "{text}");
    }

    /// An address of the test's own memory is found committed in the
    /// process's map; one in no reservation says so.
    #[test]
    fn a_title_address_is_looked_up_in_the_process_map() {
        let here = [0u8; 64];
        let text = process_map(here.as_ptr() as usize);
        assert!(text.contains("committed"), "{text}");
        let text = as_title_address(0xa_9928_e000);
        assert!(text.starts_with("; as a title address:"), "{text}");
        assert!(text.contains("in no title buffer"), "{text}");
    }
}
