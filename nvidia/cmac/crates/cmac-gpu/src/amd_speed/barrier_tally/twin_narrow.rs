//! sc-gpu-18 (F0128), `CMAC_AMD_TWIN_GLOBAL_NARROW` (AMD cards only, off by default): the global
//! barrier the layer passes beside a title texture entry of a depth texture with a colour twin
//! (`crate::barriers` `Read::texture`, "the entry's sync and access are also passed as a global
//! barrier, which orders the twin's writes and reads") narrowed to the accesses a twin can have.
//!
//! Today, when D3D12 takes no global barrier of the entry's access pair (DEPTH_STENCIL_WRITE on a
//! side, say), `Read::host_access` gives the global any access (COMMON both sides): every access
//! the syncs allow, so the card flushes and invalidates more than the twin needs. The same call
//! already carries the depth texture's own barrier, which flushes the depth block [read in code:
//! `Read::texture` records it from the same entry]. The twin is a colour texture that only shaders
//! (unordered access, shader reads) and the layer's copies (copy source, copy dest) touch, so with
//! the switch on the global keeps the title's syncs plus SYNC_COPY and names just those accesses:
//! UNORDERED_ACCESS | SHADER_RESOURCE where the side's sync names a shader stage (or ALL), and
//! COPY_SOURCE | COPY_DEST on every side. Each such pair is one the COMMON layout allows, so D3D12
//! takes it as a global barrier. A side split or of SYNC_NONE is left as it was (COMMON).
//!
//! Every 5 s with the layer's `barriers ours over` line, while on:
//! `twin globals: COMMON rewrites R, narrowed N`, a frame, and the black box's
//! `twin_global_narrow` (795). Off (unset, or any card but AMD's) nothing runs: the globals are
//! the ones of before, no count is kept, no line logged, no event recorded.

use crate::amd_speed::{self, Switch};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_TWIN_GLOBAL_NARROW";

/// `twin_global_narrow`: p0 the window's twin globals still given COMMON access, a frame ×10 (low
/// 32) | narrowed, a frame ×10 (high 32); p1 the window's frames; p2, p3 0. aux 0.
pub const BB_TWIN_GLOBAL_NARROW: u16 = 795;

static NARROW: Switch = Switch::new(SWITCH);

/// Whether the switch is on (asked and an AMD card): one atomic load once the host is made.
#[inline]
pub(crate) fn on() -> bool {
    NARROW.on()
}

const SYNC_NONE: u32 = 0;
const SYNC_ALL: u32 = 0x1;
const SYNC_COPY: u32 = 0x200;
const SYNC_SPLIT: u32 = 0x8000_0000;
/// DRAW, VERTEX_SHADING, PIXEL_SHADING, COMPUTE_SHADING, RAYTRACING, ALL_SHADING,
/// NON_PIXEL_SHADING: the syncs a shader's unordered access and reads are compatible with.
const SYNC_SHADING: u32 = 0x2 | 0x8 | 0x10 | 0x80 | 0x100 | 0x1000 | 0x2000;
const ACCESS_UNORDERED_ACCESS: u32 = 0x10;
const ACCESS_SHADER_RESOURCE: u32 = 0x80;
const ACCESS_COPY_DEST: u32 = 0x400;
const ACCESS_COPY_SOURCE: u32 = 0x800;
const ACCESS_COPIES: u32 = ACCESS_COPY_SOURCE | ACCESS_COPY_DEST;
const ACCESS_SHADERS: u32 = ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE;

/// One side's narrowed (sync, access), or `None` where it stays as it was.
const fn side(sync: u32) -> Option<(u32, u32)> {
    if sync == SYNC_NONE || sync & SYNC_SPLIT != 0 {
        return None;
    }
    if sync & SYNC_ALL != 0 {
        return Some((sync, ACCESS_SHADERS | ACCESS_COPIES));
    }
    let shaders = if sync & SYNC_SHADING != 0 { ACCESS_SHADERS } else { 0 };
    Some((sync | SYNC_COPY, shaders | ACCESS_COPIES))
}

/// A twin global's narrowed `(sync, access)` from the title's syncs, or `None` where it keeps any
/// access (a side split or of SYNC_NONE). Pure.
pub(crate) const fn narrow(sync: [u32; 2]) -> Option<([u32; 2], [u32; 2])> {
    match (side(sync[0]), side(sync[1])) {
        (Some((s0, a0)), Some((s1, a1))) => Some(([s0, s1], [a0, a1])),
        _ => None,
    }
}

static COMMON: AtomicU64 = AtomicU64::new(0);
static NARROWED: AtomicU64 = AtomicU64::new(0);

/// One title call's twin globals: `common` still given any access, `narrowed` narrowed. Only
/// while on (`on`: the caller's reading of [`on`]).
#[inline]
pub(crate) fn note(on: bool, common: u32, narrowed: u32) {
    note_into(on, common, narrowed, [&COMMON, &NARROWED]);
}

fn note_into(on: bool, common: u32, narrowed: u32, into: [&AtomicU64; 2]) {
    if on && (common | narrowed) != 0 {
        into[0].fetch_add(u64::from(common), Relaxed);
        into[1].fetch_add(u64::from(narrowed), Relaxed);
    }
}

fn x10(n: u64, frames: u64) -> u64 {
    let f = frames.max(1);
    (n * 10 + f / 2) / f
}

/// The log line for one window's counts, a frame.
pub(crate) fn line(common: u64, narrowed: u64, frames: u64) -> String {
    let a = |n: u64| x10(n, frames) as f64 / 10.0;
    format!(
        "twin globals: COMMON rewrites {:.1}, narrowed {:.1}, a frame over {frames} frames (the global beside a depth \
         entry with a colour twin: UAV|SRV|COPY_SOURCE|COPY_DEST with the title's syncs + SYNC_COPY; {SWITCH})",
        a(common),
        a(narrowed),
    )
}

/// `twin_global_narrow` (795)'s four words.
pub(crate) fn words(common: u64, narrowed: u64, frames: u64) -> [u64; 4] {
    use mudskipper_blackbox::payload::pack_u32x2;
    [pack_u32x2(x10(common, frames), x10(narrowed, frames)), frames, 0, 0]
}

/// The 5 s window (`frames`, not 0): the line and the event, while on.
pub(crate) fn window(frames: u64) {
    if !on() {
        return;
    }
    let (common, narrowed) = (COMMON.swap(0, Relaxed), NARROWED.swap(0, Relaxed));
    tracing::info!("{}", line(common, narrowed, frames));
    if mudskipper_blackbox::running() {
        amd_speed::event(BB_TWIN_GLOBAL_NARROW, 0, words(common, narrowed, frames));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::*;

    #[test]
    fn constants_are_d3d12s() {
        assert_eq!(SYNC_ALL, D3D12_BARRIER_SYNC_ALL.0 as u32);
        assert_eq!(SYNC_COPY, D3D12_BARRIER_SYNC_COPY.0 as u32);
        assert_eq!(SYNC_SPLIT, D3D12_BARRIER_SYNC_SPLIT.0 as u32);
        let shading = D3D12_BARRIER_SYNC_DRAW.0
            | D3D12_BARRIER_SYNC_VERTEX_SHADING.0
            | D3D12_BARRIER_SYNC_PIXEL_SHADING.0
            | D3D12_BARRIER_SYNC_COMPUTE_SHADING.0
            | D3D12_BARRIER_SYNC_RAYTRACING.0
            | D3D12_BARRIER_SYNC_ALL_SHADING.0
            | D3D12_BARRIER_SYNC_NON_PIXEL_SHADING.0;
        assert_eq!(SYNC_SHADING, shading as u32);
        assert_eq!(ACCESS_UNORDERED_ACCESS, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS.0 as u32);
        assert_eq!(ACCESS_SHADER_RESOURCE, D3D12_BARRIER_ACCESS_SHADER_RESOURCE.0 as u32);
        assert_eq!(ACCESS_COPY_DEST, D3D12_BARRIER_ACCESS_COPY_DEST.0 as u32);
        assert_eq!(ACCESS_COPY_SOURCE, D3D12_BARRIER_ACCESS_COPY_SOURCE.0 as u32);
    }

    #[test]
    fn narrows_to_the_twins_accesses_with_copy_added() {
        let depth = D3D12_BARRIER_SYNC_DEPTH_STENCIL.0 as u32;
        let compute = D3D12_BARRIER_SYNC_COMPUTE_SHADING.0 as u32;
        // Depth writes into compute's unordered access: copies only before, shaders and copies after.
        assert_eq!(
            narrow([depth, compute]),
            Some(([depth | SYNC_COPY, compute | SYNC_COPY], [ACCESS_COPIES, ACCESS_SHADERS | ACCESS_COPIES]))
        );
        // SYNC_ALL stays as it is (it covers COPY) and names every access the twin can have.
        assert_eq!(
            narrow([SYNC_ALL, depth]),
            Some(([SYNC_ALL, depth | SYNC_COPY], [ACCESS_SHADERS | ACCESS_COPIES, ACCESS_COPIES]))
        );
        // A split or SYNC_NONE side: left as it was.
        assert_eq!(narrow([SYNC_NONE, compute]), None);
        assert_eq!(narrow([compute, SYNC_SPLIT]), None);
        // Every narrowed access is one the COMMON layout allows (so a global barrier takes it).
        let common_layout = ACCESS_SHADERS | ACCESS_COPIES;
        for s in [0x1u32, 0x2, 0x4, 0x8, 0x10, 0x20, 0x40, 0x80, 0x200, 0x400, 0x800, 0x1000] {
            let (_, access) = narrow([s, s]).expect("narrowed");
            assert!(access.iter().all(|&a| a != 0 && a & !common_layout == 0), "{s:#x}");
        }
    }

    /// Off another card (or unset), the switch is off whatever is asked, and nothing is counted.
    #[test]
    fn off_amd_it_is_off_and_counts_nothing() {
        assert!(!amd_speed::on_for(true, false));
        amd_speed::test_card(false, || {
            assert!(!on());
            // (Own counts: another test's on-path calls add to the statics at the same time.)
            let counts = [AtomicU64::new(0), AtomicU64::new(0)];
            note_into(on(), 3, 4, [&counts[0], &counts[1]]);
            assert_eq!([counts[0].load(Relaxed), counts[1].load(Relaxed)], [0, 0]);
            note_into(true, 3, 4, [&counts[0], &counts[1]]);
            assert_eq!([counts[0].load(Relaxed), counts[1].load(Relaxed)], [3, 4]);
        });
    }

    #[test]
    fn a_window_line_and_words() {
        assert!(amd_speed::plan_code(BB_TWIN_GLOBAL_NARROW));
        assert_eq!(words(250, 50, 100), [25 | 5 << 32, 100, 0, 0]);
        let l = line(250, 50, 100);
        assert!(l.starts_with("twin globals: COMMON rewrites 2.5, narrowed 0.5, a frame over 100 frames"), "{l}");
    }
}
