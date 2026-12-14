//! Texture uploads brought up on a copy queue of their own
//! (`MUD_UP_COPY_QUEUE`; on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good); `0` or `off` turns it off; A/B-able in
//! every build with `MUD_AB=<s>,MUD_UP_COPY_QUEUE`; 2026-12-14).
//!
//! Without it a list's state list ahead of it (its prelude) copies each
//! texture the submission refreshed from its staging buffer in the PC's
//! memory into the texture: 4.5-5.9 MB a frame in heavy traffic (p90
//! 11-12.5), all read over PCIe by the drawing queue while it does nothing
//! else. With it the prelude copies from a buffer of ours in the card's
//! memory instead ([`record_uploads`]): each upload's staging bytes are
//! placed there as the prelude is recorded ([`place`]), and once the
//! submission's lists are all prepared (every staging buffer of it filled)
//! the copy queue brings them up in one list ([`send`]), while the drawing
//! queue still runs earlier submissions. The drawing queue waits for that
//! copy (a fence) before anything after it, so the preludes find the bytes;
//! the texture is still written only by the drawing queue, at the same
//! place in its order as before, from the same bytes. The picture is the
//! same.
//!
//! The copy queue reads a staging buffer earlier than the drawing queue
//! would have (before the submission's lists run), never before it was
//! filled (it is sent after that): what keeps a staging buffer unchanged
//! until its submission has run covers it. Our buffer is one a submission,
//! from a few kept, given back when the submission has finished (the host
//! fence), so it is never written while a prelude may read it. An upload
//! that does not fit (the buffer is as big as the most a recent submission
//! asked, 8-64 MB, and all of them at most `MUD_UP_COPY_QUEUE_KEEP_MB`, 128)
//! is copied from its staging buffer, as before.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::HostList;

/// Whether it is on now (`MUD_UP_COPY_QUEUE`, on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good);
/// `0` or `off` turns it off; or its phase of `MUD_AB`).
pub(crate) fn on() -> bool {
    if let Some(on) = crate::ab::pick("MUD_UP_COPY_QUEUE") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| wanted(std::env::var("MUD_UP_COPY_QUEUE").ok().as_deref()))
}

/// `MUD_UP_COPY_QUEUE`'s text: on unset, off for `0` or `off`
/// ([`crate::switch::on_unless_off`]; on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good)). Pure.
fn wanted(value: Option<&str>) -> bool {
    crate::switch::on_unless_off(value)
}

/// A footprint's placement in a buffer (`D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT`).
const ALIGN: u64 = 512;
/// Our buffers' sizes: at least, at most.
const LEAST: u64 = 8 << 20;
const MOST: u64 = 64 << 20;

/// The bytes all our buffers hold at most (`MUD_UP_COPY_QUEUE_KEEP_MB`, 128).
fn keep() -> u64 {
    static KEEP: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *KEEP.get_or_init(|| {
        std::env::var("MUD_UP_COPY_QUEUE_KEEP_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(128).max(8) << 20
    })
}

/// Where `bytes` go in a buffer of `size` with `used` taken: the offset, or
/// `None` if they do not fit. Pure.
fn fit(used: u64, bytes: u64, size: u64) -> Option<u64> {
    let at = used.checked_next_multiple_of(ALIGN)?;
    (bytes > 0 && at.checked_add(bytes)? <= size).then_some(at)
}

/// The size of a buffer for a submission that asked `wanted` bytes last.
/// Pure.
fn size_for(wanted: u64) -> u64 {
    wanted.next_power_of_two().clamp(LEAST, MOST)
}

/// Of `idle` buffers' sizes, the one to take for `size`: the smallest that
/// holds it. Pure.
fn pick(idle: &[u64], size: u64) -> Option<usize> {
    idle.iter().enumerate().filter(|(_, s)| **s >= size).min_by_key(|(_, s)| **s).map(|(i, _)| i)
}

struct Buffer {
    resource: ID3D12Resource,
    size: u64,
}

/// The submission's buffer being filled: what goes into it (staging
/// buffer, its offset, bytes, our offset).
struct Current {
    submission: u64,
    buffer: Buffer,
    used: u64,
    asked: u64,
    ranges: Vec<(ID3D12Resource, u64, u64, u64)>,
}

/// A copy list and when the copy queue is done with it.
struct Copier {
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    done_at: u64,
}

struct Queue {
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    sent: u64,
    copiers: VecDeque<Copier>,
}

#[derive(Default)]
struct State {
    /// `None` inside: none could be made (nothing goes this way).
    queue: Option<Option<Queue>>,
    current: Option<Current>,
    /// Buffers of submissions sent, with their number.
    flying: VecDeque<(u64, Buffer)>,
    idle: Vec<Buffer>,
    held: u64,
    /// What the last submission asked (for the next one's buffer).
    last_asked: u64,
}

// SAFETY: free-threaded D3D12 objects, used under the lock.
unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Since the last line: uploads placed, their bytes, uploads that did not
/// fit, submissions sent this way, buffers made.
static STATS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
static HELD: AtomicU64 = AtomicU64::new(0);

fn make_queue(device: &ID3D12Device) -> Option<Queue> {
    // SAFETY: plain object creation.
    let made = unsafe {
        (|| -> windows::core::Result<Queue> {
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_COPY,
                Priority: D3D12_COMMAND_QUEUE_PRIORITY_HIGH.0,
                ..Default::default()
            })?;
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
            Ok(Queue { queue, fence, sent: 0, copiers: VecDeque::new() })
        })()
    };
    match made {
        Ok(q) => {
            super::name(&q.queue, || "texture uploads: copy queue".into());
            super::loss::watch("the texture uploads' copy queue (MUD_UP_COPY_QUEUE)", &q.fence);
            Some(q)
        }
        Err(e) => {
            tracing::warn!(error = %e, "no copy queue for texture uploads: they go from their staging buffers (MUD_UP_COPY_QUEUE)");
            None
        }
    }
}

/// Places `bytes` of `staging` from `base` in submission `submission`'s
/// buffer: our buffer and the offset to copy from, or `None` (copied from
/// the staging buffer, as before).
fn place(host: &super::Host, submission: u64, staging: &ID3D12Resource, base: u64, bytes: u64) -> Option<(ID3D12Resource, u64)> {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let st = guard.get_or_insert_with(State::default);
    if st.queue.get_or_insert_with(|| make_queue(&host.device)).is_none() {
        return None;
    }
    // (A buffer left by a submission not sent: nothing of it was asked to
    // go, so its preludes never ran with it; kept until it may have.)
    if st.current.as_ref().is_some_and(|c| c.submission != submission)
        && let Some(old) = st.current.take()
    {
        st.flying.push_back((old.submission, old.buffer));
    }
    if st.current.is_none() {
        let finished = super::FINISHED.load(std::sync::atomic::Ordering::Acquire);
        while st.flying.front().is_some_and(|(n, _)| *n <= finished) {
            if let Some((_, b)) = st.flying.pop_front() {
                st.idle.push(b);
            }
        }
        let size = size_for(st.last_asked.max(bytes));
        let sizes: Vec<u64> = st.idle.iter().map(|b| b.size).collect();
        let buffer = match pick(&sizes, size) {
            Some(i) => st.idle.swap_remove(i),
            None => {
                // Room for a new one: idle ones let go, biggest first.
                st.idle.sort_by_key(|b| b.size);
                while st.held + size > keep() {
                    let Some(gone) = st.idle.pop() else { break };
                    st.held -= gone.size;
                }
                if st.held + size > keep() {
                    STATS[2].fetch_add(1, Relaxed);
                    return None;
                }
                let resource = host.uav_buffer(size)?;
                super::name(&resource, || format!("texture uploads in the card's memory, {} MB", size >> 20));
                st.held += size;
                HELD.store(st.held, Relaxed);
                STATS[4].fetch_add(1, Relaxed);
                Buffer { resource, size }
            }
        };
        st.current = Some(Current { submission, buffer, used: 0, asked: 0, ranges: Vec::new() });
    }
    let current = st.current.as_mut()?;
    current.asked += bytes.next_multiple_of(ALIGN);
    let Some(at) = fit(current.used, bytes, current.buffer.size) else {
        STATS[2].fetch_add(1, Relaxed);
        return None;
    };
    current.used = at + bytes;
    current.ranges.push((staging.clone(), base, bytes, at));
    STATS[0].fetch_add(1, Relaxed);
    STATS[1].fetch_add(bytes, Relaxed);
    Some((current.buffer.resource.clone(), at))
}

/// Records a prelude's texture uploads onto `list` (in place of each
/// `upload.record`), from our buffer where it is on and they fit; counts
/// their bytes for the recording's lines by queue.
pub(super) fn record_uploads<'a>(
    host_list: &HostList,
    list: &ID3D12GraphicsCommandList,
    uploads: impl IntoIterator<Item = (&'a crate::texture::PreludeUpload, Option<&'a crate::texture::CardCopy>)>,
    submission: u64,
) {
    let host = on().then(super::host).flatten();
    for (upload, card) in uploads {
        let from = host.and_then(|host| {
            let (staging, base, bytes) = upload.staging_span();
            place(host, submission, staging, base, bytes)
        });
        crate::draw::note_upload_bytes(from.is_none(), upload.memory().1 as u64);
        upload.record_from(host_list, list, card, from.as_ref().map(|(b, at)| (b, *at)));
    }
}

/// After a submission's lists are prepared (every staging buffer of it
/// filled) and before any of them goes to `drawing`: what [`place`] put in
/// its buffer goes up on the copy queue, and the drawing queue waits for it.
pub(super) fn send(host: &super::Host, drawing: &ID3D12CommandQueue, submission: u64) {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(st) = guard.as_mut() else { return };
    let Some(current) = st.current.take_if(|c| c.submission == submission) else { return };
    st.last_asked = current.asked;
    if current.ranges.is_empty() {
        st.idle.push(current.buffer);
        return;
    }
    let Some(Some(q)) = st.queue.as_mut() else { return };
    // SAFETY: plain reads of our fence.
    let done = unsafe { q.fence.GetCompletedValue() };
    let reused = q.copiers.front().is_some_and(|c| c.done_at <= done).then(|| q.copiers.pop_front()).flatten();
    // SAFETY: a copier taken again only once the copy queue is past it; the
    // buffers live (the staging buffers are held by the lists that read
    // them, ours by `flying` until the submission has finished).
    let sent = unsafe {
        (|| -> windows::core::Result<Copier> {
            let copier = match reused {
                Some(c) => {
                    c.allocator.Reset()?;
                    c.list.Reset(&c.allocator, None)?;
                    c
                }
                None => {
                    let allocator: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY)?;
                    let list: ID3D12GraphicsCommandList = host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &allocator, None)?;
                    Copier { allocator, list, done_at: 0 }
                }
            };
            for (staging, base, bytes, at) in &current.ranges {
                copier.list.CopyBufferRegion(&current.buffer.resource, *at, staging, *base, *bytes);
            }
            copier.list.Close()?;
            q.queue.ExecuteCommandLists(&[Some(copier.list.cast()?)]);
            Ok(copier)
        })()
    };
    match sent {
        Ok(mut copier) => {
            q.sent += 1;
            copier.done_at = q.sent;
            // SAFETY: our fence and queues.
            let waited = unsafe { q.queue.Signal(&q.fence, q.sent).and_then(|()| drawing.Wait(&q.fence, q.sent)) };
            if let Err(e) = waited {
                // The drawing queue cannot be made to wait: wait here.
                tracing::warn!(error = %e, "the drawing queue could not wait for the texture uploads' copy queue: waited on the CPU");
                // SAFETY: as above; a null event waits until the value is reached.
                let _ = unsafe { q.fence.SetEventOnCompletion(q.sent, windows::Win32::Foundation::HANDLE::default()) };
            }
            q.copiers.push_back(copier);
            STATS[3].fetch_add(1, Relaxed);
        }
        Err(e) => {
            // Not sent: the preludes would read what is not there. Copied on
            // the drawing queue ahead of the submission's lists instead.
            tracing::warn!(error = %e, "texture uploads could not go on their copy queue: copied on the drawing queue");
            ahead_on_drawing(host, drawing, &current);
        }
    }
    st.flying.push_back((submission, current.buffer));
}

/// [`send`]'s copies on the drawing queue itself, in a list of their own
/// that is kept until the host has finished with it (a lost list is a
/// lost device: `super::fail`).
fn ahead_on_drawing(host: &super::Host, drawing: &ID3D12CommandQueue, current: &Current) {
    // SAFETY: plain object creation and recording; the list is leaked to
    // stay alive while the queue may run it (a rare failure path).
    let made = unsafe {
        (|| -> windows::core::Result<()> {
            let allocator: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let list: ID3D12GraphicsCommandList = host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
            for (staging, base, bytes, at) in &current.ranges {
                list.CopyBufferRegion(&current.buffer.resource, *at, staging, *base, *bytes);
            }
            list.Close()?;
            drawing.ExecuteCommandLists(&[Some(list.cast()?)]);
            std::mem::forget((allocator, list));
            Ok(())
        })()
    };
    if let Err(e) = made {
        super::fail(format_args!("texture uploads could not be copied on either queue ({e})"));
    }
}

/// For the frame-rate line.
pub(super) fn line(frames: f64) {
    let [placed, bytes, refused, sent, made] = STATS.each_ref().map(|a| a.swap(0, Relaxed) as f64 / frames);
    if placed + refused + sent > 0.0 {
        tracing::info!(
            "texture uploads through the copy queue per frame (MUD_UP_COPY_QUEUE): {placed:.0} uploads, {:.1} MB, {sent:.1} submissions; \
             {refused:.1} copied from their staging buffers (no room); {made:.2} buffers made, {} MB held (at most {} MB, MUD_UP_COPY_QUEUE_KEEP_MB)",
            bytes / 1048576.0,
            HELD.load(Relaxed) >> 20,
            keep() >> 20
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `MUD_UP_COPY_QUEUE` on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good).
    #[test]
    fn uploads_go_through_the_copy_queue_by_default() {
        assert!(wanted(None), "unset: on");
        assert!(wanted(Some("")) && wanted(Some("1")) && wanted(Some(" on ")));
        assert!(!wanted(Some("0")) && !wanted(Some(" off ")));
    }

    const MB: u64 = 1 << 20;

    #[test]
    fn placements_are_aligned_and_bounded() {
        assert_eq!(fit(0, 100, MB), Some(0));
        assert_eq!(fit(100, 100, MB), Some(512));
        assert_eq!(fit(512, 1, MB), Some(512));
        assert_eq!(fit(MB - 512, 512, MB), Some(MB - 512));
        assert_eq!(fit(MB - 511, 1, MB), None);
        assert_eq!(fit(0, 0, MB), None, "nothing to place");
        assert_eq!(fit(u64::MAX - 10, 1, u64::MAX), None);
    }

    #[test]
    fn buffers_follow_what_was_asked() {
        assert_eq!(size_for(0), LEAST);
        assert_eq!(size_for(5 * MB), LEAST);
        assert_eq!(size_for(9 * MB), 16 * MB);
        assert_eq!(size_for(40 * MB), MOST);
        assert_eq!(size_for(500 * MB), MOST);
    }

    #[test]
    fn the_smallest_idle_buffer_that_holds_it_is_taken() {
        assert_eq!(pick(&[64 * MB, 8 * MB, 16 * MB], 9 * MB), Some(2));
        assert_eq!(pick(&[64 * MB, 8 * MB], 8 * MB), Some(1));
        assert_eq!(pick(&[8 * MB], 16 * MB), None);
        assert_eq!(pick(&[], MB), None);
    }
}
