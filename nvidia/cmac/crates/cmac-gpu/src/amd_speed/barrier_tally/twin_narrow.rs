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
//! 2026-12-27 (np-narrow, the likely fix of the Close failure, E_INVALIDARG on the first world
//! frame with the switch on, 8/8 tries [measured, c2tg-result.md]): a global is narrowed only
//! when every sync bit on both sides is one the narrowed accesses pair with ([`SYNC_PAIRED`]:
//! the shader stages with UNORDERED_ACCESS and SHADER_RESOURCE, COPY with COPY_SOURCE and
//! COPY_DEST, ALL with any). A side with any other bit (DEPTH_STENCIL, RENDER_TARGET, RESOLVE,
//! INDEX_INPUT, EXECUTE_INDIRECT, ..., and DRAW, the aggregate that covers INDEX_INPUT,
//! DEPTH_STENCIL and RENDER_TARGET too, as `crate::barriers` `expand_sync` has it: np-narrow
//! review, 2026-12-27) keeps today's COMMON access, so no sync bit is ever
//! dropped and the ordering stays the title's. Before, such a side got copy-only access beside a
//! sync naming depth or target stages (candidate A of the round 2 brief, item 2; which field
//! D3D12 refused is not known yet [estimate]). `crate::barriers` also carries a twin mark on each
//! kept global, so a narrowed twin global is never merged with a global of another origin
//! (candidate C).
//!
//! Every 5 s with the layer's `barriers ours over` line, while on:
//! `twin globals: COMMON rewrites R, narrowed N, skipped S`, a frame, and the black box's
//! `twin_global_narrow` (795; S, of the COMMON ones those left so for a sync outside
//! [`SYNC_PAIRED`], is its third word). Off (unset, or any card but AMD's) nothing runs: the
//! globals are the ones of before, no count is kept, no line logged, no event recorded.

use crate::amd_speed::{self, Switch};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_TWIN_GLOBAL_NARROW";

/// `twin_global_narrow`: p0 the window's twin globals still given COMMON access, a frame ×10 (low
/// 32) | narrowed, a frame ×10 (high 32); p1 the window's frames; p2 of the COMMON ones, those
/// left so for a sync outside [`SYNC_PAIRED`], a frame ×10; p3 0. aux 0.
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
/// VERTEX_SHADING, PIXEL_SHADING, COMPUTE_SHADING, RAYTRACING, ALL_SHADING, NON_PIXEL_SHADING:
/// the syncs a shader's unordered access and reads are compatible with. Not DRAW (0x2): it also
/// stands for INDEX_INPUT, DEPTH_STENCIL and RENDER_TARGET (the review of np-narrow, 2026-12-27),
/// the depth and target stages a narrowed side must not name.
const SYNC_SHADING: u32 = 0x8 | 0x10 | 0x80 | 0x100 | 0x1000 | 0x2000;
const ACCESS_UNORDERED_ACCESS: u32 = 0x10;
const ACCESS_SHADER_RESOURCE: u32 = 0x80;
const ACCESS_COPY_DEST: u32 = 0x400;
const ACCESS_COPY_SOURCE: u32 = 0x800;
const ACCESS_COPIES: u32 = ACCESS_COPY_SOURCE | ACCESS_COPY_DEST;
const ACCESS_SHADERS: u32 = ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE;

/// The syncs the narrowed accesses pair with: the shader stages ([`SYNC_SHADING`], with
/// UNORDERED_ACCESS and SHADER_RESOURCE), COPY (with COPY_SOURCE and COPY_DEST) and ALL (with
/// any). A side naming any other bit is not narrowed.
pub(crate) const SYNC_PAIRED: u32 = SYNC_ALL | SYNC_SHADING | SYNC_COPY;

/// Whether one side's sync is neither SYNC_NONE nor split.
const fn plain(sync: u32) -> bool {
    sync != SYNC_NONE && sync & SYNC_SPLIT == 0
}

/// One side's narrowed (sync, access), or `None` where it stays as it was: split, SYNC_NONE, or a
/// sync bit outside [`SYNC_PAIRED`]. Every sync bit of the title's is kept.
const fn side(sync: u32) -> Option<(u32, u32)> {
    if !plain(sync) || sync & !SYNC_PAIRED != 0 {
        return None;
    }
    if sync & SYNC_ALL != 0 {
        return Some((sync, ACCESS_SHADERS | ACCESS_COPIES));
    }
    let shaders = if sync & SYNC_SHADING != 0 { ACCESS_SHADERS } else { 0 };
    Some((sync | SYNC_COPY, shaders | ACCESS_COPIES))
}

/// A twin global's narrowed `(sync, access)` from the title's syncs, or `None` where it keeps any
/// access (a side split, of SYNC_NONE or with a sync bit outside [`SYNC_PAIRED`]). Pure.
pub(crate) const fn narrow(sync: [u32; 2]) -> Option<([u32; 2], [u32; 2])> {
    match (side(sync[0]), side(sync[1])) {
        (Some((s0, a0)), Some((s1, a1))) => Some(([s0, s1], [a0, a1])),
        _ => None,
    }
}

/// Whether [`narrow`] leaves `sync` as it was only for a sync bit outside [`SYNC_PAIRED`]: both
/// sides plain (neither SYNC_NONE nor split) and one names such a bit. Pure.
pub(crate) const fn outside(sync: [u32; 2]) -> bool {
    plain(sync[0]) && plain(sync[1]) && (sync[0] | sync[1]) & !SYNC_PAIRED != 0
}

static COMMON: AtomicU64 = AtomicU64::new(0);
static NARROWED: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);

/// One title call's twin globals: `common` still given any access, `narrowed` narrowed, and of the
/// `common` ones `skipped` for a sync bit outside [`SYNC_PAIRED`]. Only while on (`on`: the
/// caller's reading of [`on`]).
#[inline]
pub(crate) fn note(on: bool, common: u32, narrowed: u32, skipped: u32) {
    note_into(on, [common, narrowed, skipped], [&COMMON, &NARROWED, &SKIPPED]);
}

fn note_into(on: bool, n: [u32; 3], into: [&AtomicU64; 3]) {
    if on && (n[0] | n[1] | n[2]) != 0 {
        for (n, into) in n.into_iter().zip(into) {
            into.fetch_add(u64::from(n), Relaxed);
        }
    }
}

fn x10(n: u64, frames: u64) -> u64 {
    let f = frames.max(1);
    (n * 10 + f / 2) / f
}

/// The log line for one window's counts, a frame.
pub(crate) fn line(common: u64, narrowed: u64, skipped: u64, frames: u64) -> String {
    let a = |n: u64| x10(n, frames) as f64 / 10.0;
    format!(
        "twin globals: COMMON rewrites {:.1}, narrowed {:.1}, skipped {:.1} (sync outside the allow list), a frame \
         over {frames} frames (the global beside a depth entry with a colour twin: UAV|SRV|COPY_SOURCE|COPY_DEST \
         with the title's syncs + SYNC_COPY, only where every sync bit is a shader stage, COPY or ALL; {SWITCH})",
        a(common),
        a(narrowed),
        a(skipped),
    )
}

/// `twin_global_narrow` (795)'s four words.
pub(crate) fn words(common: u64, narrowed: u64, skipped: u64, frames: u64) -> [u64; 4] {
    use mudskipper_blackbox::payload::pack_u32x2;
    [pack_u32x2(x10(common, frames), x10(narrowed, frames)), frames, x10(skipped, frames), 0]
}

/// The 5 s window (`frames`, not 0): the line and the event, while on.
pub(crate) fn window(frames: u64) {
    if !on() {
        return;
    }
    let (common, narrowed, skipped) = (COMMON.swap(0, Relaxed), NARROWED.swap(0, Relaxed), SKIPPED.swap(0, Relaxed));
    tracing::info!("{}", line(common, narrowed, skipped, frames));
    if mudskipper_blackbox::running() {
        amd_speed::event(BB_TWIN_GLOBAL_NARROW, 0, words(common, narrowed, skipped, frames));
    }
    // (np-n1risk: which sync bits blocked the skips, by pattern; `super::twin_blocked`.)
    super::twin_blocked::window(frames);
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
        let shading = D3D12_BARRIER_SYNC_VERTEX_SHADING.0
            | D3D12_BARRIER_SYNC_PIXEL_SHADING.0
            | D3D12_BARRIER_SYNC_COMPUTE_SHADING.0
            | D3D12_BARRIER_SYNC_RAYTRACING.0
            | D3D12_BARRIER_SYNC_ALL_SHADING.0
            | D3D12_BARRIER_SYNC_NON_PIXEL_SHADING.0;
        assert_eq!(SYNC_SHADING, shading as u32);
        // DRAW (the aggregate with the depth and target stages) is not a shading sync here.
        assert_eq!(SYNC_PAIRED & D3D12_BARRIER_SYNC_DRAW.0 as u32, 0);
        assert_eq!(ACCESS_UNORDERED_ACCESS, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS.0 as u32);
        assert_eq!(ACCESS_SHADER_RESOURCE, D3D12_BARRIER_ACCESS_SHADER_RESOURCE.0 as u32);
        assert_eq!(ACCESS_COPY_DEST, D3D12_BARRIER_ACCESS_COPY_DEST.0 as u32);
        assert_eq!(ACCESS_COPY_SOURCE, D3D12_BARRIER_ACCESS_COPY_SOURCE.0 as u32);
    }

    /// D3D12's pairing of one sync bit with the accesses `narrow` names: ALL with any, a shader
    /// stage with UNORDERED_ACCESS or SHADER_RESOURCE, COPY with COPY_SOURCE or COPY_DEST; any other
    /// bit with none of them (DRAW among them: it stands for INDEX_INPUT, DEPTH_STENCIL and
    /// RENDER_TARGET too, which pair with none). Written from D3D12's values, not from
    /// [`SYNC_SHADING`], so it checks that constant (np-narrow review, 2026-12-27).
    fn pairs_with(sync_bit: u32) -> u32 {
        let shader_stages = [
            D3D12_BARRIER_SYNC_VERTEX_SHADING,
            D3D12_BARRIER_SYNC_PIXEL_SHADING,
            D3D12_BARRIER_SYNC_COMPUTE_SHADING,
            D3D12_BARRIER_SYNC_RAYTRACING,
            D3D12_BARRIER_SYNC_ALL_SHADING,
            D3D12_BARRIER_SYNC_NON_PIXEL_SHADING,
        ];
        if sync_bit == D3D12_BARRIER_SYNC_ALL.0 as u32 {
            u32::MAX
        } else if shader_stages.iter().any(|s| s.0 as u32 == sync_bit) {
            (D3D12_BARRIER_ACCESS_UNORDERED_ACCESS.0 | D3D12_BARRIER_ACCESS_SHADER_RESOURCE.0) as u32
        } else if sync_bit == D3D12_BARRIER_SYNC_COPY.0 as u32 {
            (D3D12_BARRIER_ACCESS_COPY_SOURCE.0 | D3D12_BARRIER_ACCESS_COPY_DEST.0) as u32
        } else {
            0
        }
    }

    /// The pairing rule: every sync bit pairs with an access of the side, and every access bit with
    /// a sync bit of it (no sync without an access it orders, no access without a sync that covers it).
    fn pair_ok(sync: u32, access: u32) -> bool {
        let bits = |m: u32| (0..32).map(|i| 1u32 << i).filter(move |b| m & b != 0);
        sync != 0
            && access != 0
            && bits(sync).all(|b| pairs_with(b) & access != 0)
            && bits(access).all(|a| bits(sync).any(|b| pairs_with(b) & a != 0))
    }

    #[test]
    fn narrows_to_the_twins_accesses_with_copy_added() {
        let pixel = D3D12_BARRIER_SYNC_PIXEL_SHADING.0 as u32;
        let compute = D3D12_BARRIER_SYNC_COMPUTE_SHADING.0 as u32;
        // Pixel reads into compute's unordered access: shaders and copies on both sides.
        assert_eq!(
            narrow([pixel, compute]),
            Some(([pixel | SYNC_COPY, compute | SYNC_COPY], [ACCESS_SHADERS | ACCESS_COPIES, ACCESS_SHADERS | ACCESS_COPIES]))
        );
        // SYNC_ALL stays as it is (it covers COPY) and names every access the twin can have.
        assert_eq!(
            narrow([SYNC_ALL, SYNC_COPY]),
            Some(([SYNC_ALL, SYNC_COPY], [ACCESS_SHADERS | ACCESS_COPIES, ACCESS_COPIES]))
        );
        // A split or SYNC_NONE side: left as it was, and not counted as outside the list.
        assert_eq!(narrow([SYNC_NONE, compute]), None);
        assert_eq!(narrow([compute, SYNC_SPLIT]), None);
        assert!(!outside([SYNC_NONE, compute]) && !outside([compute, SYNC_SPLIT]));
        assert!(!outside([pixel, compute]));
    }

    /// Candidate A: each sync bit the narrowed accesses do not pair with keeps the global as it was
    /// (COMMON), on either side, even beside ALL; and it is counted as outside the list.
    #[test]
    fn a_sync_bit_outside_the_pairs_is_not_narrowed() {
        let compute = D3D12_BARRIER_SYNC_COMPUTE_SHADING.0 as u32;
        // Review finding 2: DRAW covers the depth and target stages, so it is outside too.
        let draw = D3D12_BARRIER_SYNC_DRAW.0 as u32;
        assert_eq!(narrow([draw, compute]), None);
        assert_eq!(narrow([compute, draw]), None);
        assert_eq!(narrow([draw | D3D12_BARRIER_SYNC_PIXEL_SHADING.0 as u32, SYNC_COPY]), None);
        assert!(outside([draw, compute]) && outside([compute, draw]));
        let named = [
            D3D12_BARRIER_SYNC_DRAW.0,
            D3D12_BARRIER_SYNC_INDEX_INPUT.0,
            D3D12_BARRIER_SYNC_DEPTH_STENCIL.0,
            D3D12_BARRIER_SYNC_RENDER_TARGET.0,
            D3D12_BARRIER_SYNC_RESOLVE.0,
            D3D12_BARRIER_SYNC_EXECUTE_INDIRECT.0,
            D3D12_BARRIER_SYNC_EMIT_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO.0,
            D3D12_BARRIER_SYNC_CLEAR_UNORDERED_ACCESS_VIEW.0,
            D3D12_BARRIER_SYNC_BUILD_RAYTRACING_ACCELERATION_STRUCTURE.0,
            D3D12_BARRIER_SYNC_COPY_RAYTRACING_ACCELERATION_STRUCTURE.0,
        ];
        for bit in named.map(|b| b as u32).into_iter().chain((0..31).map(|i| 1u32 << i).filter(|b| b & SYNC_PAIRED == 0)) {
            assert_eq!(SYNC_PAIRED & bit, 0, "{bit:#x}");
            for sync in [[bit, compute], [compute, bit], [bit | SYNC_ALL, compute], [compute, bit | compute]] {
                assert_eq!(narrow(sync), None, "{sync:x?}");
                assert!(outside(sync), "{sync:x?}");
            }
        }
    }

    /// The pairing rule over every 16-bit sync on one side (the other a plain shader stage, COPY or
    /// ALL): what `narrow` gives pairs on both sides, keeps every title sync bit, and names only
    /// accesses the COMMON layout allows; where it gives nothing for a plain side, a bit was outside.
    #[test]
    fn every_narrowed_side_pairs_and_keeps_its_syncs() {
        let common_layout = ACCESS_SHADERS | ACCESS_COPIES;
        let mut narrowed = 0;
        for s in 0..=0xFFFFu32 {
            for other in [D3D12_BARRIER_SYNC_COMPUTE_SHADING.0 as u32, SYNC_COPY, SYNC_ALL] {
                for sync in [[s, other], [other, s]] {
                    match narrow(sync) {
                        Some((to, access)) => {
                            narrowed += 1;
                            for i in 0..2 {
                                assert!(pair_ok(to[i], access[i]), "{sync:x?} -> {to:x?} {access:x?}");
                                assert_eq!(to[i] & sync[i], sync[i], "a sync bit dropped: {sync:x?}");
                                assert_eq!(to[i] & !(sync[i] | SYNC_COPY), 0, "{sync:x?}");
                                assert_eq!(access[i] & !common_layout, 0, "{sync:x?}");
                            }
                        }
                        None => assert!(s == SYNC_NONE || outside(sync), "{sync:x?}"),
                    }
                }
            }
        }
        assert!(narrowed > 0);
    }

    /// Off another card (or unset), the switch is off whatever is asked, and nothing is counted.
    #[test]
    fn off_amd_it_is_off_and_counts_nothing() {
        assert!(!amd_speed::on_for(true, false));
        amd_speed::test_card(false, || {
            assert!(!on());
            // (Own counts: another test's on-path calls add to the statics at the same time.)
            let counts = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
            let load = || counts.each_ref().map(|c| c.load(Relaxed));
            note_into(on(), [3, 4, 1], [&counts[0], &counts[1], &counts[2]]);
            assert_eq!(load(), [0, 0, 0]);
            note_into(true, [3, 4, 1], [&counts[0], &counts[1], &counts[2]]);
            assert_eq!(load(), [3, 4, 1]);
        });
    }

    #[test]
    fn a_window_line_and_words() {
        assert!(amd_speed::plan_code(BB_TWIN_GLOBAL_NARROW));
        assert_eq!(words(250, 50, 20, 100), [25 | 5 << 32, 100, 2, 0]);
        let l = line(250, 50, 20, 100);
        assert!(l.starts_with("twin globals: COMMON rewrites 2.5, narrowed 0.5, skipped 0.2"), "{l}");
    }
}
