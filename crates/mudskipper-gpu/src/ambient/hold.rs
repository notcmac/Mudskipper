//! With ray tracing on: the frames the structure builder rests keep the
//! diffuse light of the last traced frame (`MUD_AMBIENT_RT_HOLD`).
//!
//! The builder's stages run all or none: when one is dropped, none runs
//! for the rest of that frame and the next (`crate::pipeline::builder_rests`).
//! On those frames the game's rays do not find what the frames around them
//! found, and its resolve of the screen probes' diffuse light leaves black
//! patches. The stand-in used to light them, from its cells and points as
//! they were the last time it ran (it does not run while the builder does),
//! so a frame now and then was lit otherwise than the ones around it: with
//! the stand-in a shimmer on the floor, without it ("Indirect light" at 0)
//! black patches and flicker (the user's test of the 07:10 exe, 2026-12-04).
//!
//! So while the builder runs, after each resolve its output is kept here
//! with the depth (8 bytes a texel), and on a frame it rests, after the
//! stand-in as before, each texel takes the light kept for the texel near it
//! (within 8, the view has moved a frame or two) whose depth is nearest its
//! own; where none is within 8% (what came into view), the stand-in's light
//! stays. Only a copy kept at most [`MOST_AGE`] frames before is used; the
//! stand-in alone lights the rest frames after that (a builder that stays
//! off). `MUD_AMBIENT_RT_HOLD=0`: the stand-in alone on those frames, as
//! before. Costs the copy each traced frame (a read of the light and depth,
//! a write of 8 bytes a texel), and the search on a rest frame.

use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

use super::{Role, Views, pipelines_from, uav_barrier, uav_barriers};
use crate::host::{HostList, host};

/// How many frames old the copy may be on a rest frame: the builder rests
/// for the frame it stops in and the next.
const MOST_AGE: u64 = 3;

/// Whether the rest frames keep the last traced light: asked (on by
/// default) and the run lets the builder run (`MUD_BVH_BUILDER=1`, host ray
/// tracing off).
pub(crate) fn asked() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| {
        // (Host ray tracing takes the builder's calls: it never runs, so
        // there is no traced light to keep, `MUD_RT_PARTS`.)
        std::env::var_os("MUD_AMBIENT_RT_HOLD").is_none_or(|v| v != "0")
            && std::env::var_os("MUD_BVH_BUILDER").is_some_and(|v| v == "1")
            && !crate::rt::host()
    })
}

/// What a resolve's light gets, by whether the builder ran for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// Traced: kept, nothing else (the stand-in does not run).
    Keep,
    /// Not traced: the stand-in as before, then the light kept, if any.
    StandIn { restore: bool },
}

pub(crate) fn step(asked: bool, traced: bool) -> Step {
    match (asked, traced) {
        (true, true) => Step::Keep,
        (asked, _) => Step::StandIn { restore: asked },
    }
}

/// Whether a copy kept at frame `kept` of `size` serves frame `now` of
/// `size_now`.
fn serves(kept: Option<(u64, [u32; 2])>, now: u64, size_now: [u32; 2]) -> bool {
    kept.is_some_and(|(at, size)| size == size_now && now >= at && now - at <= MOST_AGE)
}

struct Passes {
    root: ID3D12RootSignature,
    store: ID3D12PipelineState,
    restore: ID3D12PipelineState,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Passes {}
// SAFETY: as above.
unsafe impl Sync for Passes {}

fn passes() -> Option<&'static Passes> {
    static PASSES: OnceLock<Option<Passes>> = OnceLock::new();
    PASSES
        .get_or_init(|| {
            let host = host()?;
            pipelines_from(&host.device, SOURCE, [("HOLD", s!("hold_store")), ("HOLD", s!("hold_restore"))])
                .map(|(root, [store, restore])| Passes { root, store, restore })
                .inspect_err(|e| tracing::warn!(error = %e, "no keeping of the traced light for the builder's rest frames"))
                .ok()
        })
        .as_ref()
}

/// A copy of a resolve's light: the buffer, its size and the frame kept.
struct Held {
    buffer: ID3D12Resource,
    size: [u32; 2],
    frame: Option<u64>,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Held {}

/// One a resolve (its program with constants and without): each keeps its
/// own image.
static HELD: Mutex<[Option<Held>; 2]> = Mutex::new([None, None]);

fn slot(role: Role) -> Option<usize> {
    match role {
        Role::Resolve { cb } => Some(usize::from(cb)),
        _ => None,
    }
}

fn record(list: &HostList, p: &Passes, pso: &ID3D12PipelineState, buffer: &ID3D12Resource, views: &Views) {
    let [w, h] = views.size;
    let words = [w, h, 0, 0];
    let l = &list.list;
    // SAFETY: an open list with the heap of the views set; the buffer is kept
    // until the list has run.
    unsafe {
        let s = l.quiet();
        s.SetComputeRootSignature(&p.root);
        s.SetComputeRoot32BitConstants(0, 4, words.as_ptr().cast(), 0);
        s.SetComputeRootDescriptorTable(1, views.depth);
        s.SetComputeRootDescriptorTable(2, views.image);
        s.SetComputeRootUnorderedAccessView(3, buffer.GetGPUVirtualAddress());
        s.SetPipelineState(pso);
        l.Dispatch(w.div_ceil(8), h.div_ceil(8), 1);
    }
    list.keep(buffer);
}

/// After the title's resolve on a frame the builder ran: its light and the
/// depth kept. Replaces the list's compute root signature and pipeline;
/// false if it recorded nothing.
pub(crate) fn keep(list: &HostList, role: Role, views: &Views) -> bool {
    let (Some(at), Some(p)) = (slot(role), passes()) else {
        return false;
    };
    let [w, h] = views.size;
    if w == 0 || h == 0 {
        return false;
    }
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if held[at].as_ref().is_none_or(|k| k.size != views.size) {
        // (A list in flight keeps the one before alive.)
        held[at] = host()
            .and_then(|host| host.later_uav_buffer(u64::from(w) * u64::from(h) * 8))
            .map(|buffer| Held { buffer, size: views.size, frame: None });
    }
    let Some(k) = held[at].as_mut() else {
        return false;
    };
    let l = &list.list;
    uav_barrier(l);
    record(list, p, &p.store, &k.buffer, views);
    uav_barriers(l, &[&k.buffer]);
    k.frame = Some(crate::frame::current());
    true
}

/// After the stand-in on a frame the builder rests: the light kept put back
/// where the depth matches. False if it recorded nothing (no copy recent
/// enough, or of another size).
pub(crate) fn restore(list: &HostList, role: Role, views: &Views) -> bool {
    let (Some(at), Some(p)) = (slot(role), passes()) else {
        return false;
    };
    let held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    let Some(k) = held[at].as_ref() else {
        return false;
    };
    if !serves(k.frame.map(|f| (f, k.size)), crate::frame::current(), views.size) {
        return false;
    }
    let l = &list.list;
    uav_barrier(l);
    record(list, p, &p.restore, &k.buffer, views);
    uav_barrier(l);
    true
}

const SOURCE: &str = r#"
#define HOLD_RS "RootConstants(num32BitConstants=4, b0), DescriptorTable(SRV(t0)), DescriptorTable(UAV(u0)), UAV(u1)"
cbuffer Hold : register(b0) { uint width; uint height; uint unused0; uint unused1; };
// The scene's depth (reversed: 0 at the far plane, near / z).
Texture2D<float> depth : register(t0);
// The resolve's diffuse light (R9G9B9E5 in a uint).
RWTexture2D<uint> light : register(u0);
// The light and the depth's bits a texel, as the last traced frame left them.
RWStructuredBuffer<uint2> held : register(u1);

#ifdef HOLD
[RootSignature(HOLD_RS)]
[numthreads(8, 8, 1)]
void hold_store(uint3 at : SV_DispatchThreadID) {
    if (at.x >= width || at.y >= height) return;
    held[at.y * width + at.x] = uint2(light[at.xy], asuint(depth.Load(int3(at.xy, 0))));
}

// Where the light kept is looked for: around the texel (5x5), then at 4
// and 8 texels in eight directions.
static const uint TAPS = 41;
static const int2 AROUND[16] = {
    int2(4, 0), int2(-4, 0), int2(0, 4), int2(0, -4), int2(3, 3), int2(-3, 3), int2(3, -3), int2(-3, -3),
    int2(8, 0), int2(-8, 0), int2(0, 8), int2(0, -8), int2(6, 6), int2(-6, 6), int2(6, -6), int2(-6, -6)
};
// The most a depth may differ from the texel's, as a share of it (the
// distance differs by the same share): 8%, a frame or two of walking at a
// metre.
static const float MATCH = 0.08;

// The light kept at `p + o` if its depth is nearer `d` than `best`.
void look(int2 p, int2 o, int2 last, float d, inout float best, inout uint found, inout bool any) {
    int2 q = clamp(p + o, int2(0, 0), last);
    uint2 h = held[q.y * width + q.x];
    float hd = asfloat(h.y);
    // The nearer in depth; of equals, the nearer on the screen.
    float e = abs(hd - d) / max(max(hd, d), 1e-7) + 0.0005 * length(float2(o));
    if (e < best) {
        best = e;
        found = h.x;
        any = true;
    }
}

[RootSignature(HOLD_RS)]
[numthreads(8, 8, 1)]
void hold_restore(uint3 at : SV_DispatchThreadID) {
    if (at.x >= width || at.y >= height) return;
    int2 p = int2(at.xy);
    int2 last = int2(width, height) - 1;
    float d = depth.Load(int3(p, 0));
    float best = MATCH;
    uint found = 0;
    bool any = false;
    [loop]
    for (uint i = 0; i < TAPS; i++) {
        int2 o = int2(i % 5u, i / 5u) - 2;
        if (i >= 25u) o = AROUND[min(i - 25u, 15u)];
        look(p, o, last, d, best, found, any);
    }
    if (any) light[p] = found;
}
#endif
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traced_frames_keep_and_rest_frames_restore() {
        assert_eq!(step(true, true), Step::Keep);
        assert_eq!(step(true, false), Step::StandIn { restore: true });
        // Off (`MUD_AMBIENT_RT_HOLD=0`, or no builder): the stand-in alone,
        // as before.
        assert_eq!(step(false, false), Step::StandIn { restore: false });
        assert_eq!(step(false, true), Step::StandIn { restore: false });
    }

    #[test]
    fn only_a_recent_copy_of_the_same_size_serves() {
        let size = [1920, 1080];
        assert!(!serves(None, 10, size));
        assert!(serves(Some((10, size)), 10, size));
        assert!(serves(Some((10, size)), 10 + MOST_AGE, size));
        assert!(!serves(Some((10, size)), 11 + MOST_AGE, size));
        assert!(!serves(Some((10, size)), 11, [1280, 720]));
        // (A frame counter behind the copy's: not used.)
        assert!(!serves(Some((10, size)), 9, size));
    }

    #[test]
    fn the_passes_compile() {
        for entry in [s!("hold_store"), s!("hold_restore")] {
            crate::host::compile(&format!("#define HOLD\n{SOURCE}"), entry, s!("cs_5_1")).unwrap();
        }
    }
}
