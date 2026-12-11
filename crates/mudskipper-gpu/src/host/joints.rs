//! Parts of a submission sent in one call (`MUD_JOIN_SEND=1`; off by
//! default; needs `MUD_JOIN_PARTS`): between two parts, a list of ours
//! with one full wait (everything before done, and seen) stands for the end
//! of an `ExecuteCommandLists` call.
//!
//! The parts the line's thread prepares together ([`super::joins`]) went to
//! the queue in calls of their own, one after the other: each call is a
//! submission of the kernel's, and the card stands idle between two of them.
//! In the run of 2026-11-27 (`-Fast`) 21.8 of a frame's 38 submissions were
//! parts prepared with the one before. Replayed, capture-2's 50 submissions
//! in one call left the card 1.96 ms less idle between them (0.33 ms instead
//! of 2.29, docs/card-time.md); the full waits between them stayed.
//!
//! What a call's end gave and the wait gives too: the part after it starts
//! once all of the part before has run, its writes seen (the title's waits
//! for memory values that cut the parts are met by then, `super::joinable`).
//! What it did not need to give: the fence's signal is behind the last part
//! as before, so what waits for the submission (copies back, the relay) sees
//! the same; every host list ends with its resources in the state it began
//! with (common, or the state the host keeps for it), so no part relies on
//! what states decay to at a call's end.
//!
//! A joint's list is closed once and sent again; one is taken again only
//! once the fence has passed the submission it was last sent with.
//!
//! With the title's compute on a compute queue (`super::cq`) a joint is of
//! the type of the list before it: behind a compute list it is a compute
//! list, on the compute queue behind it, and the wait is that queue's.

use std::sync::Mutex;
use std::sync::atomic::AtomicU64;

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::Host;

/// Since the last frame line: parts sent behind a joint in one call.
pub(super) static STATS: [AtomicU64; 1] = [const { AtomicU64::new(0) }; 1];

struct Joint {
    _allocator: ID3D12CommandAllocator,
    list: ID3D12CommandList,
    /// The fence value of the submission it was last sent with.
    sent: u64,
}

// SAFETY: closed lists and their allocators, which nothing records into
// again; free-threaded D3D12 objects.
unsafe impl Send for Joint {}

static JOINTS: Mutex<Vec<Joint>> = Mutex::new(Vec::new());

/// The most joints kept: some submissions in the air of a few parts each.
const MOST: usize = 256;

/// Joints' lists of `kinds` (one for each) for a submission signalled
/// with `value`, each free (the fence has passed what it was last sent
/// with); new ones are made as needed. `None` if they cannot be made (the
/// parts then go in calls of their own).
/// How many parts of submissions, and lists, the line's thread may take
/// together ([`super::joins`]): `MUD_JOIN_PARTS` (1: none joined) and
/// `MUD_JOIN_LISTS` (48), F1 switches read at each part
/// (`crate::live::JOIN_PARTS`, `crate::live::JOIN_LISTS`). A submission of
/// parts taken while more were allowed still has them brought up to date in
/// front (`super::refresh_front`).
pub(super) fn asked() -> (usize, usize) {
    let lists = crate::live::JOIN_LISTS.get().max(1.0) as usize;
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("MUD_JOIN_PARTS") {
        return (if on { 8 } else { 1 }, lists);
    }
    let parts = crate::live::JOIN_PARTS.get().max(1.0) as usize;
    // (`MUD_JOIN_WIDE`: at least so many, whatever the live switches say.)
    if wide() && parts >= 2 {
        return (parts.max(WIDE.0), lists.max(WIDE.1));
    }
    (parts, lists)
}

/// Parts and lists the line's thread may take together with
/// [`MUD_JOIN_WIDE`](wide) on, at least.
const WIDE: (usize, usize) = (16, 128);

// (Under the 256 lists in the air at which the flights are settled
// (`super::late_most`'s default), and the joints a few such calls need.)
const _: () = assert!(WIDE.1 < 256 && WIDE.0 * 8 <= MOST);

/// Whether the parts taken together may be many more: at least [`WIDE`]'s
/// 16 parts and 128 lists in place of `MUD_JOIN_PARTS`' and
/// `MUD_JOIN_LISTS`' 8 and 48, where parts are joined at all (on by default
/// since 2026-12-10, `MUD_JOIN_WIDE=0`: as before; with `MUD_AB` naming it,
/// on and off phase by phase in any build).
///
/// Made the default on a same-launch A/B (release, ray tracing on, the
/// scripted walk with card costs, `MUD_AB=10`, world seconds only, recording
/// 2026-12-10-040521): off 40.3 fps median / 37.3 mean, the longest frame
/// 41 ms in the median second; on 42.0 / 40.2, the longest 33 ms; the card's
/// time the same (23.6 ms).
///
/// Each `ExecuteCommandLists` call is a submission of the kernel's, and the
/// card stood idle at the start of each: 200-600 µs, 2.2-3.0 ms a frame over
/// 4-5 calls with host ray tracing on, the card otherwise busy (release run
/// of 2026-12-10 01:52, `MUD_SHADER_COSTS=1`, BETWEEN "before our changed
/// bytes sent up"). In that run 3.3-4.0 joins a frame ended at 48 lists, the
/// rest at the end of what the line held, a present, or lists not
/// translated yet. A joint between two parts (a full wait, `joints`) costs
/// the card far less than a call's start. What stays as it was: the lists in
/// the air before the flights are settled (`MUD_LATE_WAIT_LISTS`, 256), and
/// everything that ends a join for its order (a wait not met, a step on the
/// CPU, a read of what the parts before write).
pub(crate) fn wide() -> bool {
    crate::toggled!("MUD_JOIN_WIDE")
}

pub(super) fn take(host: &Host, kinds: &[D3D12_COMMAND_LIST_TYPE], value: u64) -> Option<Vec<ID3D12CommandList>> {
    // SAFETY: a plain query of our fence.
    let done = unsafe { host.fence.GetCompletedValue() };
    let mut joints = JOINTS.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::with_capacity(kinds.len());
    // (Each joint once in a call.)
    let mut taken: Vec<usize> = Vec::with_capacity(kinds.len());
    for &kind in kinds {
        // SAFETY: a plain query of a live list.
        let free = joints.iter().enumerate().position(|(i, j)| !taken.contains(&i) && j.sent <= done && unsafe { j.list.GetType() } == kind);
        if let Some(i) = free {
            taken.push(i);
            joints[i].sent = value;
            out.push(joints[i].list.clone());
            continue;
        }
        if joints.len() >= MOST {
            // Taken ones go back: free again once this value is reached,
            // which it is if they are not sent (the parts then go in calls
            // of their own, and the signal still follows).
            return None;
        }
        let joint = make(host, kind, value)?;
        out.push(joint.list.clone());
        taken.push(joints.len());
        joints.push(joint);
    }
    Some(out)
}

fn make(host: &Host, kind: D3D12_COMMAND_LIST_TYPE, value: u64) -> Option<Joint> {
    // SAFETY: plain creation; the list is recorded and closed here.
    unsafe {
        let allocator: ID3D12CommandAllocator = host.device.CreateCommandAllocator(kind).ok()?;
        let list: ID3D12GraphicsCommandList = host.device.CreateCommandList(0, kind, &allocator, None).ok()?;
        super::name(&list, || "mudskipper: joint of parts (a full wait)".to_owned());
        super::place::wait_for_all(host, &list);
        list.Close().ok()?;
        Some(Joint { _allocator: allocator, list: list.cast().ok()?, sent: value })
    }
}

/// For the frame line.
pub(super) fn line(frames: f64) {
    let joined = STATS[0].swap(0, std::sync::atomic::Ordering::Relaxed) as f64 / frames;
    if super::join_send() {
        tracing::info!("parts of submissions sent in the call of the part before, behind a full wait (MUD_JOIN_SEND): {joined:.1} per frame");
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::core::Interface;

    use crate::host::transition;

    /// Three parts in one call behind two joints run in order, each after
    /// the whole of the one before: the second copies what the first
    /// copied, the third what the second did. The debug layer finds nothing
    /// to say of the joints.
    #[test]
    fn parts_in_one_call_run_in_order() {
        let Some(host) = crate::host::host() else {
            return;
        };
        let _ = host.log_messages();
        let (Some((src, src_ptr)), Some(a), Some(b), Some((back, back_ptr))) =
            (host.shared_buffer(256), host.uav_buffer(64 << 10), host.uav_buffer(64 << 10), host.shared_buffer(256))
        else {
            return;
        };
        // SAFETY: mappings of 256 bytes; nothing runs.
        unsafe {
            src_ptr.cast::<u32>().write_volatile(0x5eed);
            back_ptr.cast::<u32>().write_volatile(0);
        }
        let copy = |to: &ID3D12Resource, from: &ID3D12Resource, moves: &[&ID3D12Resource]| -> (ID3D12CommandAllocator, ID3D12CommandList) {
            // SAFETY: plain creation; an open list and live buffers.
            unsafe {
                let allocator: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
                let list: ID3D12GraphicsCommandList = host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
                let there: Vec<D3D12_RESOURCE_BARRIER> = moves
                    .iter()
                    .map(|r| {
                        let state = if std::ptr::eq(*r, to) { D3D12_RESOURCE_STATE_COPY_DEST } else { D3D12_RESOURCE_STATE_COPY_SOURCE };
                        transition(r, D3D12_RESOURCE_STATE_COMMON, state)
                    })
                    .collect();
                let back: Vec<D3D12_RESOURCE_BARRIER> = moves
                    .iter()
                    .map(|r| {
                        let state = if std::ptr::eq(*r, to) { D3D12_RESOURCE_STATE_COPY_DEST } else { D3D12_RESOURCE_STATE_COPY_SOURCE };
                        transition(r, state, D3D12_RESOURCE_STATE_COMMON)
                    })
                    .collect();
                if !there.is_empty() {
                    list.ResourceBarrier(&there);
                }
                list.CopyBufferRegion(to, 0, from, 0, 4);
                if !back.is_empty() {
                    list.ResourceBarrier(&back);
                }
                list.Close().unwrap();
                (allocator, list.cast().unwrap())
            }
        };
        let parts = [copy(&a, &src, &[&a]), copy(&b, &a, &[&a, &b]), copy(&back, &b, &[&b])];
        let lists: Vec<Option<ID3D12CommandList>> = parts.iter().map(|p| Some(p.1.clone())).collect();
        let joined = super::STATS[0].load(std::sync::atomic::Ordering::Relaxed);
        // SAFETY: closed lists; a fence of the test's own, waited for.
        unsafe {
            let done = host.fence.GetCompletedValue();
            host.send_parts_as(&lists, vec![1, 2], done, true);
            let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            host.queue.Signal(&fence, 1).unwrap();
            while fence.GetCompletedValue() < 1 {
                std::thread::yield_now();
            }
        }
        assert!(super::STATS[0].load(std::sync::atomic::Ordering::Relaxed) >= joined + 2, "two joints");
        // SAFETY: the lists have run; a mapping.
        assert_eq!(unsafe { back_ptr.cast::<u32>().read_volatile() }, 0x5eed);
        assert_eq!(host.log_messages(), None, "the debug layer found an error");
        drop(src);
        drop(back);
    }
}