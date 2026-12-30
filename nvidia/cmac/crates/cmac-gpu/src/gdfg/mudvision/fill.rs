//! M3 revealed fill (interfaces §1.17, L25; `PLAN.md` M3 "Revealed fill"). Behind `CMAC_AMD_MUDVISION_FILL`
//! (off by default) under the master; AMD only through [`super::switches`].
//!
//! - [`surfaces_of_next`]: for the slides after shown frame N, frame N+1's G-buffer albedo and normal (copied at
//!   N+1's phase-82 cut by `inputs::record_copy`, L10, in the same list as N+1's motion and depth, so
//!   `inputs::NextMotion::ready` covers them), for the slide's t11/t12. None with FILL off, so the slide never sets
//!   its FILL flag. [`surfaces_of_next`] takes N+1's id itself, as `inputs::next_motion` does.
//! - `fill.hlsl` (`mv_fill`): the colour of a revealed point from those surfaces, lit by the light ratio of the
//!   nearest N surfaces around it [estimate method].
//! - Counting for event 1014 (`mudvision_fill`): the shader adds, for one point in 8 x 8, "revealed" and
//!   "filled" into a 2 x 1 R32_UINT counter of ours (u1, [`write_count_uav`]). After each slide the counter is
//!   copied into a mapped read-back buffer ([`after_slide`]); the counts only grow, so each read takes the
//!   difference from the last one (a read up to a few frames old is fine for a 5 s window). Every 5 s:
//!   1014 (revealed_px_permille of the sampled points, filled_permille of the revealed ones, slides filled, 0).
//!
//! With FILL off nothing here makes a resource, records a command or emits an event.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R32_UINT, DXGI_SAMPLE_DESC};

use super::frame::FrameId;

/// One point in `SAMPLE` x `SAMPLE` is counted (`fill.hlsl`'s `p & 7`).
const SAMPLE: u32 = 8;
/// The 1014 window.
const WINDOW: Duration = Duration::from_secs(5);
/// The read-back row (a copy's row pitch is 256-byte aligned).
const ROW: u64 = D3D12_TEXTURE_DATA_PITCH_ALIGNMENT as u64;

/// FILL asked, under the master (both read off on a non-AMD card).
pub(crate) fn wanted() -> bool {
    super::config().fill && super::on() && super::memory::fill_allowed(super::memory::current())
}

/// The frame whose surfaces the slides after shown frame `n` read: N+1 (the same frame as
/// `inputs::next_motion(FrameId(n.0 + 1))`).
#[cfg(test)] // (present.rs names N+1 itself and calls `surfaces_of_next`.)
pub(crate) fn next_of(n: FrameId) -> FrameId {
    FrameId(n.0 + 1)
}

/// For the slides after shown frame `n` (N): N+1's albedo and normal, as copied by inputs::record_copy, once that
/// copy's group signalled. None with FILL off, or where N+1's copy did not take the surfaces.
#[cfg(test)] // (present.rs names N+1 itself and calls `surfaces_of_next`.)
pub(crate) fn surfaces_for(n: FrameId) -> Option<[ID3D12Resource; 2]> {
    surfaces_of_next(next_of(n))
}

/// For the slides after shown frame N: the albedo and normal of N+1 (`next`, as for `inputs::next_motion`), once
/// the copy's group signalled. None with FILL off, or where N+1's copy did not take the surfaces.
pub(crate) fn surfaces_of_next(next: FrameId) -> Option<[ID3D12Resource; 2]> {
    if !wanted() {
        return None;
    }
    copied(next)
}

/// L10's copies (`inputs::surfaces`), made by `inputs::record_copy` with FILL on.
fn copied(n: FrameId) -> Option<[ID3D12Resource; 2]> {
    super::inputs::surfaces(n)
}

/// Points of an output of `out` pixels that the shader counts (one in 8 x 8, from 0).
pub(crate) fn sampled_of(out: [u32; 2]) -> u64 {
    u64::from(out[0].div_ceil(SAMPLE)) * u64::from(out[1].div_ceil(SAMPLE))
}

/// `part` of `whole` in thousandths, at most 1000; 0 of nothing.
fn permille(part: u64, whole: u64) -> u64 {
    if whole == 0 { 0 } else { (part.saturating_mul(1000) / whole).min(1000) }
}

/// The 1014 window (pure; the counter's reads feed it).
#[derive(Default, Debug)]
struct Window {
    /// The counter's last read (revealed, filled); the first read is only a base (the texture starts undefined).
    base: Option<[u32; 2]>,
    revealed: u64,
    filled: u64,
    sampled: u64,
    slides: u64,
    began: Option<Instant>,
}

impl Window {
    /// A slide drawn with FILL over `out` pixels.
    fn slide(&mut self, out: [u32; 2]) {
        self.sampled += sampled_of(out);
        self.slides += 1;
    }

    /// A read of the counter (it only grows; wraps are taken as such).
    fn read(&mut self, now: [u32; 2]) {
        if let Some(b) = self.base.replace(now) {
            self.revealed += u64::from(now[0].wrapping_sub(b[0]));
            self.filled += u64::from(now[1].wrapping_sub(b[1]));
        }
    }

    /// 1014's fields, the window emptied (the base kept). None: no slide with FILL in it.
    fn take(&mut self) -> Option<[u64; 4]> {
        if self.slides == 0 {
            return None;
        }
        // (The read lags the slides by a few frames, so a share is capped at the whole.)
        let p = [permille(self.revealed, self.sampled), permille(self.filled, self.revealed), self.slides, 0];
        *self = Window { base: self.base, ..Window::default() };
        Some(p)
    }
}

/// Our counter (2 x 1 R32_UINT, resting in UNORDERED_ACCESS) and its mapped read-back row.
struct Counter {
    texture: ID3D12Resource,
    back: ID3D12Resource,
    /// The read-back's mapping (stays mapped), as an address.
    mapped: usize,
}

struct State {
    counter: Option<Counter>,
    /// Making the counter failed once: not tried again.
    failed: bool,
    window: Window,
}

static STATE: Mutex<State> = Mutex::new(State { counter: None, failed: false, window: Window {
    base: None,
    revealed: 0,
    filled: 0,
    sampled: 0,
    slides: 0,
    began: None,
} });

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn make_counter(device: &ID3D12Device) -> Option<Counter> {
    let tex_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 2,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R32_UINT,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let buf_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: ROW,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let heap = |t| D3D12_HEAP_PROPERTIES { Type: t, CreationNodeMask: 1, VisibleNodeMask: 1, ..Default::default() };
    // SAFETY: plain committed resources of ours; the mapping of a read-back buffer lives as long as it.
    unsafe {
        let mut texture: Option<ID3D12Resource> = None;
        device
            .CreateCommittedResource(
                &heap(D3D12_HEAP_TYPE_DEFAULT),
                D3D12_HEAP_FLAG_NONE,
                &tex_desc,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                None,
                &mut texture,
            )
            .ok()?;
        let mut back: Option<ID3D12Resource> = None;
        device
            .CreateCommittedResource(
                &heap(D3D12_HEAP_TYPE_READBACK),
                D3D12_HEAP_FLAG_NONE,
                &buf_desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut back,
            )
            .ok()?;
        let (texture, back) = (texture?, back?);
        let mut mapped = std::ptr::null_mut();
        back.Map(0, None, Some(&mut mapped)).ok()?;
        if mapped.is_null() {
            return None;
        }
        // (A 2 x 1 texture still takes a 64 KiB placement.)
        super::memory::made(64 * 1024 + ROW);
        Some(Counter { texture, back, mapped: mapped as usize })
    }
}

/// The slide's u1 (L12's descriptor table, beside u0): our counter's UAV at `at`, made the first time.
/// False (nothing written; the slide keeps its null u1): FILL off, or the counter could not be made.
pub(crate) fn write_count_uav(device: &ID3D12Device, at: D3D12_CPU_DESCRIPTOR_HANDLE) -> bool {
    if !wanted() {
        return false;
    }
    let mut s = state();
    if s.counter.is_none() && !s.failed {
        s.counter = make_counter(device);
        s.failed = s.counter.is_none();
    }
    let Some(c) = s.counter.as_ref() else {
        return false;
    };
    let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R32_UINT,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 } },
    };
    // SAFETY: a live texture of ours with UAV allowed; `at` is the caller's descriptor.
    unsafe { device.CreateUnorderedAccessView(&c.texture, None, Some(&desc), at) };
    true
}

/// After a slide drawn with FILL (its flag set, [`write_count_uav`] true) over `out` pixels, in the same list:
/// the counter copied into the read-back row; every 5 s the window is read and 1014 emitted.
pub(crate) fn after_slide(list: &ID3D12GraphicsCommandList, out: [u32; 2]) {
    if !wanted() {
        return;
    }
    let mut s = state();
    let Some(c) = s.counter.as_ref() else {
        return;
    };
    let ua = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let src_state = D3D12_RESOURCE_STATE_COPY_SOURCE;
    // SAFETY: an open list; our resources live as long as the process (never released while in flight).
    unsafe {
        list.ResourceBarrier(&[crate::host::transition(&c.texture, ua, src_state)]);
        let dst = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&c.back),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT_R32_UINT,
                        Width: 2,
                        Height: 1,
                        Depth: 1,
                        RowPitch: ROW as u32,
                    },
                },
            },
        };
        let src = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&c.texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
        list.ResourceBarrier(&[crate::host::transition(&c.texture, src_state, ua)]);
    }
    let mapped = c.mapped;
    let now = Instant::now();
    s.window.slide(out);
    let began = *s.window.began.get_or_insert(now);
    if now.duration_since(began) < WINDOW {
        return;
    }
    // SAFETY: the mapped read-back row of ours (two u32); a copy may be landing, so read each word volatile.
    let read = unsafe {
        let p = mapped as *const u32;
        [p.read_volatile(), p.add(1).read_volatile()]
    };
    s.window.read(read);
    let fields = s.window.take();
    s.window.began = Some(now);
    drop(s);
    if let Some(p) = fields {
        super::events::emit(super::events::FILL, 0, p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_gives_no_surfaces() {
        // No switch set in tests (and not an AMD card through the switches' gate): FILL reads off.
        assert!(!wanted());
        assert!(surfaces_for(FrameId(7)).is_none());
    }

    #[test]
    fn the_slides_after_n_read_n_plus_1() {
        assert_eq!(next_of(FrameId(7)), FrameId(8));
        assert!(surfaces_of_next(FrameId(8)).is_none(), "off: nothing either way");
    }

    /// The tap's source position as `fill.hlsl` computes it (`src`): N+1's backward motion times `motion_scale`
    /// (already shares of the picture), clamped as the warp's `mv_next_motion`.
    fn tap_source(quv: [f32; 2], motion: [f32; 2], motion_scale: [f32; 2]) -> [f32; 2] {
        let m = [motion[0] * motion_scale[0], motion[1] * motion_scale[1]].map(|v| if v.is_finite() { v } else { 0.0 });
        [quv[0] + m[0].clamp(-0.5, 0.5), quv[1] + m[1].clamp(-0.5, 0.5)]
    }

    #[test]
    fn the_tap_moves_by_the_motion_once() {
        // 40 render pixels to the left at 2560 wide (scale 1 over 2560): 40/2560 of the picture, not that over
        // 2560 again.
        let scale = [1.0 / 2560.0, 1.0 / 1440.0];
        let s = tap_source([0.5, 0.5], [-40.0, 0.0], scale);
        assert!((s[0] - (0.5 - 40.0 / 2560.0)).abs() < 1e-6);
        assert!((s[1] - 0.5).abs() < 1e-6);
        let s = tap_source([0.5, 0.5], [f32::NAN, f32::INFINITY], scale);
        assert_eq!(s, [0.5, 0.5]);
    }

    /// fill.hlsl's tap reads motion as the warp does: `* motion_scale`, never divided by `render_size`.
    #[test]
    fn fill_hlsl_does_not_scale_motion_twice() {
        let src = include_str!("fill.hlsl");
        assert!(src.contains("MvNextMotion.Load(int3(tq, 0)).xy * motion_scale;"));
        assert!(!src.contains("motion_scale / max(render_size"));
    }

    #[test]
    fn sampled_points_one_in_eight_by_eight() {
        assert_eq!(sampled_of([0, 0]), 0);
        assert_eq!(sampled_of([1, 1]), 1);
        assert_eq!(sampled_of([8, 8]), 1);
        assert_eq!(sampled_of([9, 8]), 2);
        assert_eq!(sampled_of([3840, 2160]), 480 * 270);
        assert_eq!(sampled_of([2560, 1441]), 320 * 181);
    }

    #[test]
    fn permille_edges() {
        assert_eq!(permille(0, 0), 0);
        assert_eq!(permille(5, 0), 0);
        assert_eq!(permille(1, 1000), 1);
        assert_eq!(permille(500, 1000), 500);
        assert_eq!(permille(2000, 1000), 1000, "capped at the whole");
    }

    #[test]
    fn first_read_is_only_a_base() {
        let mut w = Window::default();
        w.slide([80, 80]);
        w.read([123_456, 7]); // undefined start content
        assert_eq!((w.revealed, w.filled), (0, 0));
        w.read([123_456 + 10, 7 + 4]);
        assert_eq!((w.revealed, w.filled), (10, 4));
    }

    #[test]
    fn revealed_counting_over_a_window() {
        let mut w = Window::default();
        w.read([0, 0]);
        // Two 4K slides: 2 x 129 600 sampled points.
        w.slide([3840, 2160]);
        w.slide([3840, 2160]);
        // 2 592 revealed (1 %), 1 944 of them filled (75 %).
        w.read([2592, 1944]);
        assert_eq!(w.take(), Some([10, 750, 2, 0]));
        // Emptied, base kept: the next window counts from the last read.
        assert_eq!(w.take(), None);
        w.slide([3840, 2160]);
        w.read([2592 + 1296, 1944]);
        assert_eq!(w.take(), Some([10, 0, 1, 0]));
    }

    #[test]
    fn counter_wrap_is_a_difference() {
        let mut w = Window::default();
        w.read([u32::MAX - 4, u32::MAX]);
        w.read([5, 2]);
        assert_eq!((w.revealed, w.filled), (10, 3));
    }

    #[test]
    fn no_slides_no_event() {
        let mut w = Window::default();
        w.read([0, 0]);
        w.read([50, 50]);
        assert_eq!(w.take(), None);
    }

    /// `fill.hlsl` compiles beside the bindings, called the way the warp calls it.
    #[test]
    fn fill_fragment_compiles() {
        const TEST: &str = concat!(
            include_str!("common.hlsl"),
            include_str!("fill.hlsl"),
            "[RootSignature(RS)] [numthreads(8, 8, 1)] void fill_test(uint3 id : SV_DispatchThreadID) {\n",
            "  if (any(float2(id.xy) >= out_size)) return;\n",
            "  float3 c; int2 p = int2(id.xy);\n",
            "  MvOut[p] = mv_fill(p, c) ? float4(c, 1.0) : MvN[p];\n",
            "}\n"
        );
        let code = crate::host::compile(TEST, windows::core::s!("fill_test"), windows::core::s!("cs_5_1")).expect("fill fragment");
        assert!(!code.is_empty());
    }

    /// The joined slide source (all fragments) still compiles with this fragment in it.
    #[test]
    fn joined_source_compiles() {
        let code =
            crate::host::compile(super::super::slide::SOURCE, windows::core::s!("slide"), windows::core::s!("cs_5_1"))
                .expect("slide shader");
        assert!(!code.is_empty());
    }
}
