//! `LARP_ASYNC_COMPUTE=report`: counts what in the title's compute lists a
//! true compute queue (`D3D12_COMMAND_LIST_TYPE_COMPUTE`) could not run.
//! Nothing is changed: host queue `crate::queues::COMPUTE` stays a direct
//! queue, and the counts are said with the periodic lines.
//!
//! Why only a count (2026-12-10). vodka (skuza-oss/vodka, GPL-3.0-or-later,
//! fb9c548, on by default since 6d08b4d) makes that queue a compute queue
//! and rewrites every barrier recorded on a compute list by value. That is
//! not legal D3D12, so it is not ported as it is:
//!
//! - It rewrites layouts whatever layout the texture is in. D3D12 wants
//!   `LayoutBefore` to be the texture's layout. A graphics-only layout
//!   (target, depth, resolve) becomes `COMMON` there. NVIDIA's driver does
//!   little at a layout change, which is why it runs on those cards; larp
//!   also runs on AMD cards, which do real work at such a change.
//! - Its table is off by two: it takes 16 to 21 for the direct queue's
//!   layouts and adds 8. They are 18 to 23, and the compute queue's are 24 to
//!   29, 6 above ([`layout`]'s test reads them from the `windows` crate).
//! - Its valid access bits name 0x10_0000 and 0x20_0000 as the acceleration
//!   structure's; those are 0x4000 and 0x8000.
//!
//! What a correct port needs first is to know whether the title's compute
//! lists hold anything a compute queue cannot take. That is what is counted
//! here, in one run of the title: the barriers the layer is about to record
//! for a title barrier call on a list of the title's compute kind
//! (`crate::barriers::title_groups`), by what a compute list may not name,
//! and the layout pairs that were seen. If all stay at zero, the queue can be
//! made a compute queue with the sync and access bits narrowed and no layout
//! touched. If not, such a barrier has to run on the graphics queue, with the
//! list cut there (see `nvidia/larp-port-notes.md`).
//!
//! Not counted: what the layer records of its own on such a list at
//! submission (copies back, fills, the compare), and draws or clears, which
//! a list of the compute kind has none of on the console either.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// The title's list kind for a compute list (`D3D12_COMMAND_LIST_TYPE_COMPUTE`).
const COMPUTE_KIND: u32 = 2;

/// What `LARP_ASYNC_COMPUTE` asks for: `(report, asked for more)`. Only
/// `report` does anything in this build; `1`, `on` and `true` (vodka's
/// values for the queue itself) are said once and left off.
fn asked(value: Option<&str>) -> (bool, bool) {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("report") => (true, false),
        Some("1" | "on" | "true" | "yes") => (false, true),
        _ => (false, false),
    }
}

/// Whether the count is on (`LARP_ASYNC_COMPUTE=report`).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let (report, more) = asked(std::env::var("LARP_ASYNC_COMPUTE").ok().as_deref());
        if report {
            tracing::info!(
                "async compute check: counting what the title's compute lists hold that a compute queue could not run \
                 (LARP_ASYNC_COMPUTE=report); nothing is changed"
            );
        }
        if more {
            tracing::warn!(
                "LARP_ASYNC_COMPUTE: a true compute queue is not in this build (only `report`, which counts what it \
                 could not run); the title's compute lists stay on a direct queue"
            );
        }
        report
    })
}

thread_local! {
    /// This thread is inside a barrier call of a title list of the compute
    /// kind ([`scope`]).
    static IN_COMPUTE: Cell<bool> = const { Cell::new(false) };
}

/// While it lives, the barriers this thread records count ([`scope`]).
pub(crate) struct Scope(());

impl Drop for Scope {
    fn drop(&mut self) {
        IN_COMPUTE.set(false);
    }
}

/// Around a title barrier call on a list of kind `kind` (`crate::list`):
/// with the count on and the compute kind, what is recorded for the call on
/// this thread is counted until the scope is dropped.
pub(crate) fn scope(kind: u32) -> Option<Scope> {
    if kind != COMPUTE_KIND || !on() {
        return None;
    }
    IN_COMPUTE.set(true);
    Some(Scope(()))
}

/// What a texture layout is to a compute queue.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Layout {
    /// One a compute list may name: undefined, common, generic read,
    /// unordered access, shader resource, copy source and destination, and
    /// the compute queue's own (24 to 29).
    Fits,
    /// One of the direct queue's (18 to 23): a compute list may neither name
    /// it nor use a texture left in it.
    Direct,
    /// A graphics-only one (target, depth, resolve, shading rate, video).
    Graphics,
}

/// [`Layout`] of a `D3D12_BARRIER_LAYOUT` value.
pub(crate) fn layout(layout: u32) -> Layout {
    match layout {
        u32::MAX | 0 | 1 | 3 | 6 | 7 | 8 | 24..=29 => Layout::Fits,
        18..=23 => Layout::Direct,
        _ => Layout::Graphics,
    }
}

/// The `D3D12_BARRIER_ACCESS` bits a compute list may name: constant buffer,
/// unordered access, shader resource, indirect argument, copy destination
/// and source, acceleration structure read and write, and no access.
const ACCESS_FITS: u32 = 0x2 | 0x10 | 0x80 | 0x200 | 0x400 | 0x800 | 0x4000 | 0x8000 | 0x8000_0000;

/// The `D3D12_BARRIER_SYNC` bits of the graphics stages and of video, which
/// a compute list may not name: draw, index input, vertex and pixel shading,
/// depth stencil, render target, resolve, video decode, process and encode.
const SYNC_GRAPHICS: u32 = 0x2 | 0x4 | 0x8 | 0x10 | 0x20 | 0x40 | 0x400 | 0x10_0000 | 0x20_0000 | 0x40_0000;

/// Whether access bits `access` hold one a compute list may not name.
pub(crate) fn access_graphics(access: u32) -> bool {
    access & !ACCESS_FITS != 0
}

/// Whether sync bits `sync` hold a graphics or video stage.
pub(crate) fn sync_graphics(sync: u32) -> bool {
    sync & SYNC_GRAPHICS != 0
}

/// The counts' places.
mod n {
    pub(super) const CALLS: usize = 0;
    pub(super) const TEXTURES: usize = 1;
    pub(super) const TEXTURE_GRAPHICS_LAYOUT: usize = 2;
    pub(super) const TEXTURE_DIRECT_LAYOUT: usize = 3;
    pub(super) const TEXTURE_GRAPHICS_ACCESS: usize = 4;
    pub(super) const GLOBALS: usize = 5;
    pub(super) const GLOBAL_GRAPHICS_ACCESS: usize = 6;
    pub(super) const GRAPHICS_SYNC: usize = 7;
    pub(super) const TWINS: usize = 8;
    pub(super) const COUNT: usize = 9;
}

static COUNTS: [AtomicU64; n::COUNT] = [const { AtomicU64::new(0) }; n::COUNT];

/// The layout pairs (before, after) seen that a compute list could not
/// name, each with its count: at most [`PAIRS_MOST`] different ones.
static PAIRS: Mutex<Vec<([u32; 2], u64)>> = Mutex::new(Vec::new());
const PAIRS_MOST: usize = 32;

fn counting() -> bool {
    IN_COMPUTE.get()
}

/// A title barrier call on a compute list is about to be recorded, with
/// `twins` copies between depth textures and their twins beside it.
pub(crate) fn call(twins: usize) {
    if !counting() {
        return;
    }
    COUNTS[n::CALLS].fetch_add(1, Relaxed);
    COUNTS[n::TWINS].fetch_add(twins as u64, Relaxed);
}

/// A texture barrier of that call, as the host is given it.
pub(crate) fn texture(sync: [u32; 2], access: [u32; 2], layouts: [u32; 2]) {
    if !counting() {
        return;
    }
    COUNTS[n::TEXTURES].fetch_add(1, Relaxed);
    let kinds = layouts.map(layout);
    if kinds.contains(&Layout::Graphics) {
        COUNTS[n::TEXTURE_GRAPHICS_LAYOUT].fetch_add(1, Relaxed);
    }
    if kinds.contains(&Layout::Direct) {
        COUNTS[n::TEXTURE_DIRECT_LAYOUT].fetch_add(1, Relaxed);
    }
    if kinds.iter().any(|&k| k != Layout::Fits) {
        note_pair(&mut PAIRS.lock().unwrap_or_else(|e| e.into_inner()), layouts);
    }
    if access.iter().any(|&a| access_graphics(a)) {
        COUNTS[n::TEXTURE_GRAPHICS_ACCESS].fetch_add(1, Relaxed);
    }
    if sync.iter().any(|&s| sync_graphics(s)) {
        COUNTS[n::GRAPHICS_SYNC].fetch_add(1, Relaxed);
    }
}

/// A global barrier of that call (a buffer entry of the title's), as the
/// host is given it.
pub(crate) fn global(sync: [u32; 2], access: [u32; 2]) {
    if !counting() {
        return;
    }
    COUNTS[n::GLOBALS].fetch_add(1, Relaxed);
    if access.iter().any(|&a| access_graphics(a)) {
        COUNTS[n::GLOBAL_GRAPHICS_ACCESS].fetch_add(1, Relaxed);
    }
    if sync.iter().any(|&s| sync_graphics(s)) {
        COUNTS[n::GRAPHICS_SYNC].fetch_add(1, Relaxed);
    }
}

/// Counts the pair `layouts` in `pairs` (a new one only while there is room).
fn note_pair(pairs: &mut Vec<([u32; 2], u64)>, layouts: [u32; 2]) {
    match pairs.iter().position(|(p, _)| *p == layouts) {
        Some(at) => pairs[at].1 += 1,
        None if pairs.len() < PAIRS_MOST => pairs.push((layouts, 1)),
        None => {}
    }
}

/// A layout's name for the line.
fn layout_name(layout: u32) -> String {
    match layout {
        u32::MAX => "undefined".to_owned(),
        2 => "render target".to_owned(),
        4 => "depth write".to_owned(),
        5 => "depth read".to_owned(),
        9 => "resolve source".to_owned(),
        10 => "resolve destination".to_owned(),
        11 => "shading rate source".to_owned(),
        18..=23 => format!("direct queue's {layout}"),
        other => other.to_string(),
    }
}

/// The counts since the start, with the periodic lines (`crate::host`).
pub(crate) fn report() {
    if !on() {
        return;
    }
    let c: [u64; n::COUNT] = std::array::from_fn(|i| COUNTS[i].load(Relaxed));
    let pairs = PAIRS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let seen: Vec<String> =
        pairs.iter().map(|(p, count)| format!("{} to {} x{count}", layout_name(p[0]), layout_name(p[1]))).collect();
    let nothing = c[n::TEXTURE_GRAPHICS_LAYOUT]
        + c[n::TEXTURE_DIRECT_LAYOUT]
        + c[n::TEXTURE_GRAPHICS_ACCESS]
        + c[n::GLOBAL_GRAPHICS_ACCESS]
        + c[n::GRAPHICS_SYNC]
        + c[n::TWINS]
        == 0;
    tracing::info!(
        "async compute check (LARP_ASYNC_COMPUTE=report), since the start: {} barrier calls on the title's compute \
         lists; texture barriers {}, of them with a graphics-only layout {}, a direct queue's layout {}, a \
         graphics-only access {}; global barriers {}, of them with a graphics-only access {}; barriers naming a \
         graphics stage to wait for {}; copies to or from depth twins {}; {}",
        c[n::CALLS],
        c[n::TEXTURES],
        c[n::TEXTURE_GRAPHICS_LAYOUT],
        c[n::TEXTURE_DIRECT_LAYOUT],
        c[n::TEXTURE_GRAPHICS_ACCESS],
        c[n::GLOBALS],
        c[n::GLOBAL_GRAPHICS_ACCESS],
        c[n::GRAPHICS_SYNC],
        c[n::TWINS],
        if nothing {
            "nothing so far that a compute queue could not take".to_owned()
        } else if seen.is_empty() {
            "no layout a compute queue could not name".to_owned()
        } else {
            format!("layouts a compute queue could not name: {}", seen.join(", "))
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12 as d3d;

    #[test]
    fn only_report_turns_the_count_on() {
        for off in [None, Some(""), Some("0"), Some("off"), Some("no")] {
            assert_eq!(asked(off), (false, false), "{off:?}");
        }
        assert_eq!(asked(Some(" Report ")), (true, false));
        // vodka's values for the queue itself: said, and left off.
        for more in ["1", "on", "true", "yes"] {
            assert_eq!(asked(Some(more)), (false, true), "{more:?}");
        }
    }

    /// The layouts by D3D12's own numbers: the direct queue's are 18 to 23
    /// and the compute queue's 24 to 29 (vodka fb9c548 took 16 to 21 and
    /// added 8).
    #[test]
    fn layouts_are_sorted_by_the_runtimes_numbers() {
        let fits = [
            d3d::D3D12_BARRIER_LAYOUT_UNDEFINED,
            d3d::D3D12_BARRIER_LAYOUT_COMMON,
            d3d::D3D12_BARRIER_LAYOUT_GENERIC_READ,
            d3d::D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS,
            d3d::D3D12_BARRIER_LAYOUT_SHADER_RESOURCE,
            d3d::D3D12_BARRIER_LAYOUT_COPY_SOURCE,
            d3d::D3D12_BARRIER_LAYOUT_COPY_DEST,
            d3d::D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_COMMON,
            d3d::D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_GENERIC_READ,
            d3d::D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_UNORDERED_ACCESS,
            d3d::D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_SHADER_RESOURCE,
            d3d::D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_COPY_SOURCE,
            d3d::D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_COPY_DEST,
        ];
        for l in fits {
            assert_eq!(layout(l.0 as u32), Layout::Fits, "{l:?}");
        }
        let direct = [
            d3d::D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_COMMON,
            d3d::D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_GENERIC_READ,
            d3d::D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_UNORDERED_ACCESS,
            d3d::D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_SHADER_RESOURCE,
            d3d::D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_COPY_SOURCE,
            d3d::D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_COPY_DEST,
        ];
        for l in direct {
            assert_eq!(layout(l.0 as u32), Layout::Direct, "{l:?}");
            // Each compute queue's layout is 6 above the direct queue's.
            assert_eq!(layout(l.0 as u32 + 6), Layout::Fits, "{l:?}");
        }
        let graphics = [
            d3d::D3D12_BARRIER_LAYOUT_RENDER_TARGET,
            d3d::D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_WRITE,
            d3d::D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_READ,
            d3d::D3D12_BARRIER_LAYOUT_RESOLVE_SOURCE,
            d3d::D3D12_BARRIER_LAYOUT_RESOLVE_DEST,
            d3d::D3D12_BARRIER_LAYOUT_SHADING_RATE_SOURCE,
            d3d::D3D12_BARRIER_LAYOUT_VIDEO_ENCODE_READ,
            d3d::D3D12_BARRIER_LAYOUT_VIDEO_ENCODE_WRITE,
            d3d::D3D12_BARRIER_LAYOUT_VIDEO_QUEUE_COMMON,
        ];
        for l in graphics {
            assert_eq!(layout(l.0 as u32), Layout::Graphics, "{l:?}");
        }
        // The console's layout of a back buffer handed to the display (31).
        assert_eq!(layout(31), Layout::Graphics);
    }

    #[test]
    fn accesses_and_stages_are_sorted_by_the_runtimes_bits() {
        let fits = [
            d3d::D3D12_BARRIER_ACCESS_COMMON,
            d3d::D3D12_BARRIER_ACCESS_CONSTANT_BUFFER,
            d3d::D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
            d3d::D3D12_BARRIER_ACCESS_SHADER_RESOURCE,
            d3d::D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT,
            d3d::D3D12_BARRIER_ACCESS_COPY_DEST,
            d3d::D3D12_BARRIER_ACCESS_COPY_SOURCE,
            d3d::D3D12_BARRIER_ACCESS_RAYTRACING_ACCELERATION_STRUCTURE_READ,
            d3d::D3D12_BARRIER_ACCESS_RAYTRACING_ACCELERATION_STRUCTURE_WRITE,
            d3d::D3D12_BARRIER_ACCESS_NO_ACCESS,
        ];
        for a in fits {
            assert!(!access_graphics(a.0 as u32), "{a:?}");
        }
        let graphics = [
            d3d::D3D12_BARRIER_ACCESS_VERTEX_BUFFER,
            d3d::D3D12_BARRIER_ACCESS_INDEX_BUFFER,
            d3d::D3D12_BARRIER_ACCESS_RENDER_TARGET,
            d3d::D3D12_BARRIER_ACCESS_DEPTH_STENCIL_WRITE,
            d3d::D3D12_BARRIER_ACCESS_DEPTH_STENCIL_READ,
            d3d::D3D12_BARRIER_ACCESS_STREAM_OUTPUT,
            d3d::D3D12_BARRIER_ACCESS_RESOLVE_DEST,
            d3d::D3D12_BARRIER_ACCESS_RESOLVE_SOURCE,
            d3d::D3D12_BARRIER_ACCESS_SHADING_RATE_SOURCE,
        ];
        for a in graphics {
            assert!(access_graphics(a.0 as u32), "{a:?}");
            // With one that fits beside it, still one a compute list may not name.
            assert!(access_graphics(a.0 as u32 | 0x80), "{a:?}");
        }
        let stages = [
            d3d::D3D12_BARRIER_SYNC_DRAW,
            d3d::D3D12_BARRIER_SYNC_INDEX_INPUT,
            d3d::D3D12_BARRIER_SYNC_VERTEX_SHADING,
            d3d::D3D12_BARRIER_SYNC_PIXEL_SHADING,
            d3d::D3D12_BARRIER_SYNC_DEPTH_STENCIL,
            d3d::D3D12_BARRIER_SYNC_RENDER_TARGET,
            d3d::D3D12_BARRIER_SYNC_RESOLVE,
        ];
        for s in stages {
            assert!(sync_graphics(s.0 as u32), "{s:?}");
        }
        let fine = [
            d3d::D3D12_BARRIER_SYNC_NONE,
            d3d::D3D12_BARRIER_SYNC_ALL,
            d3d::D3D12_BARRIER_SYNC_COMPUTE_SHADING,
            d3d::D3D12_BARRIER_SYNC_RAYTRACING,
            d3d::D3D12_BARRIER_SYNC_COPY,
            d3d::D3D12_BARRIER_SYNC_EXECUTE_INDIRECT,
            d3d::D3D12_BARRIER_SYNC_ALL_SHADING,
            d3d::D3D12_BARRIER_SYNC_NON_PIXEL_SHADING,
            d3d::D3D12_BARRIER_SYNC_BUILD_RAYTRACING_ACCELERATION_STRUCTURE,
            d3d::D3D12_BARRIER_SYNC_COPY_RAYTRACING_ACCELERATION_STRUCTURE,
            d3d::D3D12_BARRIER_SYNC_EMIT_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO,
            d3d::D3D12_BARRIER_SYNC_CLEAR_UNORDERED_ACCESS_VIEW,
            d3d::D3D12_BARRIER_SYNC_SPLIT,
        ];
        for s in fine {
            assert!(!sync_graphics(s.0 as u32), "{s:?}");
        }
    }

    #[test]
    fn nothing_counts_outside_a_compute_lists_barrier_call() {
        // (Another kind, or the switch off: no scope. The counts are the
        // process's, so only the scope is looked at here.)
        assert!(scope(0).is_none());
        assert!(!counting());
        IN_COMPUTE.set(true);
        assert!(counting());
        drop(Scope(()));
        assert!(!counting());
    }

    #[test]
    fn a_pair_is_counted_and_new_ones_only_while_there_is_room() {
        let mut pairs = Vec::new();
        note_pair(&mut pairs, [2, 1]);
        note_pair(&mut pairs, [2, 1]);
        note_pair(&mut pairs, [19, 7]);
        assert_eq!(pairs, vec![([2, 1], 2), ([19, 7], 1)]);
        for k in 0..100 {
            note_pair(&mut pairs, [4, 100 + k]);
        }
        assert_eq!(pairs.len(), PAIRS_MOST);
        // One already there is still counted when there is no room.
        note_pair(&mut pairs, [2, 1]);
        assert_eq!(pairs[0], ([2, 1], 3));
    }
}
