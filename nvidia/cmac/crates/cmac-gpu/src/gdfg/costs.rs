//! GDFG's card time (ported from Mudskipper's AMD engine, its `host::costs` ring as frame generation used it): a
//! pair of timestamps around each request's in-between frames ([`FRAMEGEN_OURS`]) and, with `MUD_FG_PASS_TIMES`
//! around each pass, read back once the list has surely run ([`ring_read`], eight
//! requests on). Timed while the black box records or `CMAC_GDFG_TIMES` is set ([`on`]).
//!
//! The sums go to the black box as the AMD engine's `card_part` event (305) of the part `ours_framegen`, a window
//! about every two seconds (`us` a frame, `commands_x10` the timed pairs ×10 a frame, `programs` the kinds of work
//! timed, `frames` the window's requests), and to the log once a window with `CMAC_GDFG_TIMES`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// The whole of a request's in-between frames, as the AMD engine names it.
pub(crate) const FRAMEGEN_OURS: &str = "frame generation: our in-between frames";

/// Pairs in the ring (a request takes one, or one a pass with the pass times).
const RING_PAIRS: u32 = 2048;

/// The black box's window, as the AMD engine's costs window.
const WINDOW_SECS: f32 = 2.0;

/// `ours_framegen`'s place in the black box's card parts (`card_parts::NAMES`).
fn part_index() -> u16 {
    mudskipper_blackbox::schema::card_parts::NAMES.iter().position(|n| *n == "ours_framegen").unwrap_or(11) as u16
}

/// A pair of the ring's timestamps around work of ours (`what` it is).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RingStamp {
    at: u32,
    what: &'static str,
}

struct Ring {
    heap: ID3D12QueryHeap,
    back: ID3D12Resource,
    next: AtomicU32,
    /// Ticks a second of the graphics queue, which runs frame generation's lists.
    frequency: u64,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Ring {}
unsafe impl Sync for Ring {}

static RING: OnceLock<Option<Ring>> = OnceLock::new();

/// Requests recorded now are not timed: on GDFG's compute lane (`CMAC_GDFG_ASYNC`, lane gdfg2) where its queue's
/// timestamps tick at another rate than the graphics queue's, which the ring's sums are read in ([`untimed`]).
static UNTIMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Requests recorded from now on are timed (`false`) or not ([`UNTIMED`]).
pub(crate) fn untimed(on: bool) {
    UNTIMED.store(on, Relaxed);
}

/// The graphics queue's timestamp rate, which the ring is read in (none: no host).
pub(crate) fn graphics_frequency() -> Option<u64> {
    crate::host::host()?.graphics_timestamp_frequency()
}

/// Whether the card's time is taken: the black box records, or `CMAC_GDFG_TIMES` is set.
pub(crate) fn on() -> bool {
    mudskipper_blackbox::running() || said_on()
}

fn said_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| super::shim::switch_on("CMAC_GDFG_TIMES"))
}

fn ring() -> Option<&'static Ring> {
    RING.get_or_init(|| {
        let host = crate::host::host()?;
        let frequency = host.graphics_timestamp_frequency()?;
        let mut heap: Option<ID3D12QueryHeap> = None;
        let heap_props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: u64::from(RING_PAIRS) * 16,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut back: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a query heap and a read-back buffer of ours.
        unsafe {
            host.device
                .CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2 * RING_PAIRS, NodeMask: 0 }, &mut heap)
                .ok()?;
            host.device
                .CreateCommittedResource(&heap_props, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back)
                .ok()?;
        }
        Some(Ring { heap: heap?, back: back?, next: AtomicU32::new(0), frequency })
    })
    .as_ref()
}

/// A timestamp ahead of work of ours in `list` (open; when timing, [`on`]); [`ring_end`] after it, and
/// [`ring_read`] once the list has run.
pub(crate) fn ring_begin(list: &ID3D12GraphicsCommandList, what: &'static str) -> Option<RingStamp> {
    if !on() || UNTIMED.load(Relaxed) {
        return None;
    }
    let ring = ring()?;
    let at = ring.next.fetch_add(1, Relaxed) % RING_PAIRS;
    // SAFETY: an open list and our query heap.
    unsafe { list.EndQuery(&ring.heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * at) };
    Some(RingStamp { at, what })
}

/// The timestamp behind the work [`ring_begin`] began, and both to the ring's read-back buffer.
pub(crate) fn ring_end(list: &ID3D12GraphicsCommandList, stamp: &RingStamp) {
    let Some(ring) = RING.get().and_then(Option::as_ref) else {
        return;
    };
    // SAFETY: an open list, our heap and read-back buffer (always a copy's destination), the pair's own place.
    unsafe {
        list.EndQuery(&ring.heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * stamp.at + 1);
        list.ResolveQueryData(&ring.heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * stamp.at, 2, &ring.back, u64::from(stamp.at) * 16);
    }
}

/// The window's sums: µs and pairs by what was timed, and the requests.
struct Window {
    start: Instant,
    by_what: HashMap<&'static str, (f64, u64)>,
    requests: u64,
}

static WINDOW: Mutex<Option<Window>> = Mutex::new(None);

/// `stamps`' lists have run: their times are read and summed; a window's sums go out every two seconds.
pub(crate) fn ring_read(stamps: &[RingStamp]) {
    let Some(ring) = RING.get().and_then(Option::as_ref) else {
        return;
    };
    let mut window = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
    let w = window.get_or_insert_with(|| Window { start: Instant::now(), by_what: HashMap::new(), requests: 0 });
    if !stamps.is_empty() {
        let mut data = std::ptr::null_mut();
        let all = RING_PAIRS as usize * 16;
        // SAFETY: the ring's read-back buffer, mapped for the pairs read; each pair's words are cleared after, so
        // one read again (its list reset without running) is not counted.
        unsafe {
            if ring.back.Map(0, Some(&D3D12_RANGE { Begin: 0, End: all }), Some(&mut data)).is_err() {
                return;
            }
            let words = std::slice::from_raw_parts_mut(data.cast::<u64>(), all / 8);
            for s in stamps {
                let at = 2 * s.at as usize;
                let (a, b) = (words[at], words[at + 1]);
                words[at..at + 2].fill(0);
                if a == 0 || b <= a {
                    continue;
                }
                let us = (b - a) as f64 * 1e6 / ring.frequency as f64;
                let e = w.by_what.entry(s.what).or_insert((0.0, 0));
                e.0 += us;
                e.1 += 1;
                if s.what == FRAMEGEN_OURS {
                    w.requests += 1;
                }
            }
            ring.back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: all }));
        }
    }
    if w.start.elapsed().as_secs_f32() < WINDOW_SECS || w.requests == 0 {
        return;
    }
    let done = std::mem::replace(w, Window { start: Instant::now(), by_what: HashMap::new(), requests: 0 });
    drop(window);
    let frames = done.requests.max(1);
    let (ours_us, _) = done.by_what.get(FRAMEGEN_OURS).copied().unwrap_or((0.0, 0));
    let pairs: u64 = done.by_what.values().map(|v| v.1).sum();
    let us_a_frame = ours_us / frames as f64;
    if mudskipper_blackbox::running() {
        mudskipper_blackbox::event_with(
            mudskipper_blackbox::EventKind::CardPart,
            part_index(),
            mudskipper_blackbox::intern("GDFG"),
            [us_a_frame.round() as u64, pairs * 10 / frames, done.by_what.len() as u64, frames],
        );
    }
    if said_on() {
        let mut passes: Vec<_> = done.by_what.iter().filter(|(w, _)| **w != FRAMEGEN_OURS).collect();
        passes.sort_by(|a, b| b.1.0.total_cmp(&a.1.0));
        let passes: Vec<String> = passes.iter().map(|(w, (us, _))| format!("{w} {:.0} us", us / frames as f64)).collect();
        tracing::info!(
            us_a_frame = format_args!("{us_a_frame:.0}"),
            requests = frames,
            "GDFG frame generation: card time of our in-between frames ({})",
            if passes.is_empty() { "MUD_FG_PASS_TIMES=1 for each pass".to_owned() } else { passes.join(", ") }
        );
    }
}

