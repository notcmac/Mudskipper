//! The slide pass: pipelines, descriptors, record (interfaces §1.10, L12).
//!
//! One compute pass of our own (`slide` in [`SOURCE`]) on the caller's open list, into the caller's texture
//! (`generated[k]`): N's HUD-less picture warped to time `a` along N+1's backward motion (mode 0), or along N's
//! own motion from GDFG's stash (mode 1, slide 1 gap) with the camera override for the world (mode 2, slide 1
//! camera). The maths are in `slide.hlsl`'s header; the bindings and constants in `common.hlsl`.
//!
//! Nothing here runs unless a caller asks for a slide (`mudvision::on()` decides that, never this file): the
//! passes are built the first time [`record`] is called, so with Mud-Vision off nothing is compiled or made.
//!
//! Card time: each slide is bracketed by a pair of timestamps of our own ring (not GDFG's `costs` ring, whose
//! window sums are GDFG's own part); pairs are read back sixteen slides on, when their lists have surely run,
//! and [`cost_window`] gives the p50/p99 of the last [`KEEP`] slides (for 1007 and `clock::lead`).

use std::collections::VecDeque;
use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{Interface, s};

/// The slide shader: one fragment per lane, joined (there is no `#include` handler). Compiled with
/// `crate::host::compile(SOURCE, s!("slide"), s!("cs_5_1"))` the first time `on()` asks for a slide.
pub(crate) const SOURCE: &str = concat!(
    include_str!("common.hlsl"),
    include_str!("shadow.hlsl"),
    include_str!("reflect.hlsl"),
    include_str!("fill.hlsl"),
    include_str!("inputcam.hlsl"),
    include_str!("follow.hlsl"),
    include_str!("steady.hlsl"),
    include_str!("twosided.hlsl"),
    include_str!("cuts.hlsl"),
    include_str!("edgemotion.hlsl"),
    include_str!("slide.hlsl"),
    include_str!("tiles.hlsl")
);

/// The cut pass (`mv_cuts` in `cuts.hlsl`, STEADY2's CUTS): the same root signature, its own small source.
pub(crate) const CUTS_SOURCE: &str = concat!(include_str!("common.hlsl"), include_str!("cuts.hlsl"));

pub(crate) struct SlideInputs<'a> {
    pub list: &'a ID3D12GraphicsCommandList,
    pub n_hudless: (&'a ID3D12Resource, D3D12_RESOURCE_STATES),
    pub n_final: (&'a ID3D12Resource, D3D12_RESOURCE_STATES),
    /// Via `gdfg::with_stash(list, game, ..)`.
    pub n_stash: Option<crate::gdfg::StashRead>,
    /// None: mode 1/2.
    pub next: Option<&'a crate::gdfg::mudvision::inputs::NextMotion>,
    /// generated[k], left in its state.
    pub out: (&'a ID3D12Resource, D3D12_RESOURCE_STATES),
    /// 0 < a ≤ 1 + MOST_AHEAD cap.
    pub a: f32,
    pub mode: u32,
    pub cam_override: Option<[[f32; 4]; 4]>,
    /// M3/M4 inputs, all Option.
    pub extra: Extra<'a>,
}

pub(crate) struct Extra<'a> {
    pub shadow: Option<crate::gdfg::mudvision::shadow::Maps<'a>>,
    pub surfaces: Option<[&'a ID3D12Resource; 2]>,
    /// A reflection layer the caller has already checked (tests, the offline harness). Mud-Vision's own slides
    /// leave it None: the slide pass asks for N+1's layer itself ([`reflect_layer`], M3 `CMAC_AMD_MUDVISION_REFLECT`).
    pub reflect: Option<&'a ID3D12Resource>,
    pub rot: Option<[f32; 2]>,
    /// N's follow field (shadows follow their caster, `CMAC_AMD_MUDVISION_SHADOW_FOLLOW`; `follow.hlsl`), in a
    /// shader's read; used only with N's stash.
    pub follow: Option<&'a ID3D12Resource>,
    /// N's own phase-82 depth (STEADY's GLASS, t5), in a shader's read, addressed as N+1's (`render`); mode 0 only.
    /// Also read by HALO and GAPS. None: GLASS, HALO and GAPS are dropped for this slide (the stash's covered test
    /// and the reveal search, as before).
    pub n_depth: Option<&'a ID3D12Resource>,
    /// STEADY's STEP: the camera step N -> N+1 over N-1 -> N (`steady::step_of`), mode 0 only; sent in cam_override's
    /// first word (unused in mode 0). None: STEP dropped for this slide (the stash motion as it is).
    pub step: Option<f32>,
    /// STEADY's NEXT: N+1's stash (`gdfg::with_stash_pair`, made at its copy: `inputs::record_copy`), in a compute
    /// shader's read; mode 0 only, bound at t15. Dropped (NEXT off for this slide) without N's stash, where its used
    /// part is not N+1's `render`, where its depth form is not N's stash's, or where the shadow mask takes t15.
    pub next_stash: Option<crate::gdfg::StashRead>,
    /// BACK's mask of N (`super::back::mask_for`, t16), in a shader's read; used only with N's stash. None: the
    /// steady2 word's BACK bit unset, the slide as before.
    pub back: Option<&'a ID3D12Resource>,
    /// `CMAC_AMD_MUDVISION_TILES` (`switches::Config::tiles`): N+1's tiles made by this pass's own tiles pass
    /// (`tiles.hlsl`) ahead of the slide on the same list, bound at t17, the steady2 word's [`S2_TILES`] set; mode 0
    /// with N+1's motion only. False: nothing made or bound, mode 0 as before.
    pub tiles: bool,
    /// STEADY2's switch bits (`steady::flag2`: CUTS, EDGEMOTION), mode 0 only. None: the switches'
    /// (`steady::flags2`); tests give their own.
    pub steady2: Option<u32>,
    /// TWOSIDED's cameras: N+1 -> N's matrix (`twosided::camera_of`), mode 0 only. None: the two-sided test's
    /// 12 % depth rule everywhere (or TWOSIDED off).
    pub two_cam: Option<[[f32; 4]; 4]>,
}

/// Whether N+1's stash (its used `share` of a `tex` sized texture, its depth `form`: larger near, log) may stand for N+1's
/// raw copies in mode 0 (pure): N's stash bound in the same form (`n_form`; mode 0 reads both with `mv_near_stash`), its
/// used part N+1's `render` (the texels the raw copies are read at), and t15 free (the shadow mask's N plane goes there).
fn next_stash_fits(share: [f32; 2], tex: [u32; 2], form: (bool, bool), n_form: Option<(bool, bool)>, render: [u32; 2], t15_free: bool) -> bool {
    let used = [(share[0] * tex[0] as f32).round() as u32, (share[1] * tex[1] as f32).round() as u32];
    t15_free && n_form == Some(form) && used == render
}

/// The steady2 word's TILES bit (`slide.hlsl`'s `MV_S2_TILES`), in `MvConst.stencil_mask`'s upper half (the stencil
/// classes are 8 bits; the root signature has no word left: 62 constants and 2 tables are its 64).
pub(crate) const S2_TILES: u32 = 1 << 17;
/// `slide.hlsl`'s `MV_TILE_PX`: the tiles' side in output pixels (GDFG's and the gap frames' 32).
pub(crate) const TILE_PX: u32 = 32;
/// The tiles' texture (one texel a tile: the largest motion, the farthest surface's).
const TILE_FORMAT: DXGI_FORMAT = DXGI_FORMAT_R32G32B32A32_FLOAT;
/// Slides recorded after a tiles' texture is let go (a new picture size) before it is released: the lists that read it
/// have surely run by then (the timer reads its pairs `LAG` slides on).
const TILE_RETIRE: u32 = 64;

/// A tiles' texture's bytes (16 a texel).
fn tile_bytes_of(t: &ID3D12Resource) -> u64 {
    let (size, _) = size_of_tex(t);
    u64::from(size[0]) * u64::from(size[1]) * 16
}

/// The tiles across and down for a picture of `out` (pure).
pub(crate) fn tile_grid(out: [u32; 2]) -> [u32; 2] {
    [out[0].div_ceil(TILE_PX).max(1), out[1].div_ceil(TILE_PX).max(1)]
}

/// Flag bits of `MvConst.flags` (`common.hlsl`'s `MV_FLAG_*`).
mod flag {
    pub const SHADOW: u32 = 1;
    pub const SHADOW_MASK: u32 = 2;
    pub const REFLECT: u32 = 4;
    pub const FILL: u32 = 8;
    pub const INPUT_CAM: u32 = 16;
    pub const INVERTED: u32 = 32;
    pub const HUDLESS: u32 = 64;
    pub const STASH: u32 = 128;
    pub const STASH_LOG: u32 = 256;
    pub const STASH_NEAR: u32 = 512;
    pub const FOLLOW: u32 = 1024;
}

/// Modes (`MvConst.mode`).
pub(crate) const MODE_NEXT: u32 = 0;
pub(crate) const MODE_GAP: u32 = 1;
pub(crate) const MODE_CAMERA: u32 = 2;

/// GDFG's `UI_TOLERANCE` (private to `gdfg.rs`; the same value).
const UI_TOL: f32 = 0.02;
/// Every stencil class pulls toward N's own point (GDFG's stash keeps only the classes it was told).
const STENCIL_ALL: u32 = 0xFF;
/// Root constants (`common.hlsl`, see "L00 changes" 2).
const CONSTANTS: usize = 62;
/// Descriptors a set takes: 19 shader resources (t16 BACK's mask, t17 TILES' tiles, t18 the cut verdict), then 2
/// unordered-access views.
const SRVS: u32 = 19;
/// The cut verdict's slot (`cuts.hlsl`'s `MvCut`).
const CUT_SLOT: usize = 18;
/// Verdict texels in the ring, used in turn (a list recorded before may not have run yet).
const CUT_RING: usize = 4;
/// Read-back slots of the verdicts (the black box's counts), read `LAG` slides on as the timestamps; a texel copy
/// into a buffer is placed at a 512-byte step.
const CUT_BACK: u32 = PAIRS;
const CUT_BACK_STEP: u64 = 512;
const PER: u32 = SRVS + 2;
/// Sets of descriptors in our heap, used in turn (lists recorded before may not have run yet). Slide 2 takes up to
/// three (the slide, TILES' pass, the cut pass): 128 keeps the 64 slides of headroom at three sets for slide 2 of
/// every three.
const SETS: u32 = 128;
/// Timestamp pairs in the ring, how many slides on a pair is read, and the samples kept.
const PAIRS: u32 = 64;
const LAG: u32 = 16;
const KEEP: usize = 240;
const UNIT: [[f32; 4]; 4] = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

/// A format a shader can read (or store) a texture of `format` as: typeless, sRGB and depth forms as their plain
/// ones (the gap frames' rule, plus the depth formats N+1's copies may come in).
fn readable(format: DXGI_FORMAT) -> DXGI_FORMAT {
    match format {
        DXGI_FORMAT_R8G8B8A8_TYPELESS | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_B8G8R8A8_TYPELESS | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => DXGI_FORMAT_B8G8R8A8_UNORM,
        DXGI_FORMAT_R10G10B10A2_TYPELESS => DXGI_FORMAT_R10G10B10A2_UNORM,
        DXGI_FORMAT_R16G16B16A16_TYPELESS => DXGI_FORMAT_R16G16B16A16_FLOAT,
        DXGI_FORMAT_R16G16_TYPELESS => DXGI_FORMAT_R16G16_FLOAT,
        DXGI_FORMAT_R32G32_TYPELESS => DXGI_FORMAT_R32G32_FLOAT,
        DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_D32_FLOAT => DXGI_FORMAT_R32_FLOAT,
        DXGI_FORMAT_R16_TYPELESS | DXGI_FORMAT_D16_UNORM => DXGI_FORMAT_R16_UNORM,
        DXGI_FORMAT_R24G8_TYPELESS | DXGI_FORMAT_D24_UNORM_S8_UINT => DXGI_FORMAT_R24_UNORM_X8_TYPELESS,
        DXGI_FORMAT_R32G8X24_TYPELESS | DXGI_FORMAT_D32_FLOAT_S8X24_UINT => DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS,
        f => f,
    }
}

/// The stash's used share as two unorm16 in one word (x low, y high): `MvConst.pad`.
fn pack_share(share: [f32; 2]) -> u32 {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 65535.0).round() as u32;
    q(share[0]) | (q(share[1]) << 16)
}

/// What `MvConst` holds, before packing.
#[derive(Clone, Copy, Debug)]
struct Consts {
    cam_override: [[f32; 4]; 4],
    shadow_n1: [[f32; 4]; 4],
    shadow_n: [[f32; 4]; 4],
    a: f32,
    mode: u32,
    flags: u32,
    ui_tol: f32,
    out_size: [f32; 2],
    render_size: [f32; 2],
    motion_scale: [f32; 2],
    input_rot: [f32; 2],
    stencil_mask: u32,
    /// STEADY2 (`steady::flag2`, `twosided::bit`, `back::S2_BACK`, [`S2_TILES`]), sent in `stencil_mask`'s high 24 bits.
    steady2: u32,
    stash_share: [f32; 2],
}

impl Consts {
    /// The 62 words in `common.hlsl`'s order (matrices as their rows; the shader reads them transposed, so
    /// `mul(v, M)` there is M·v).
    fn pack(&self) -> [u32; CONSTANTS] {
        let mut w = [0u32; CONSTANTS];
        let mut at = 0;
        let mut put = |v: u32| {
            w[at] = v;
            at += 1;
        };
        for m in [&self.cam_override, &self.shadow_n1, &self.shadow_n] {
            for row in m {
                for v in row {
                    put(v.to_bits());
                }
            }
        }
        put(self.a.to_bits());
        put(self.mode);
        put(self.flags);
        put(self.ui_tol.to_bits());
        for pair in [self.out_size, self.render_size, self.motion_scale, self.input_rot] {
            put(pair[0].to_bits());
            put(pair[1].to_bits());
        }
        put((self.stencil_mask & super::steady::flag2::STENCIL) | (self.steady2 & !super::steady::flag2::STENCIL));
        put(pack_share(self.stash_share));
        w
    }
}

/// Why a slide is not made (pure checks before anything is recorded).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refused {
    Sizes,
    NotUav,
    Mode,
    NoNext,
    NoStash,
    NoCamera,
    BadA,
}

/// The checks of [`record`] on plain values: the out, HUD-less and final pictures the same size (not 0), the
/// out storable, the mode's inputs given, and `a` finite. Ok: `a` clamped to `0..=1 + MOST_AHEAD`.
#[allow(clippy::too_many_arguments)]
fn admit(out: [u32; 2], hudless: [u32; 2], fin: [u32; 2], out_uav: bool, mode: u32, next: bool, stash: bool, camera: bool, a: f32) -> Result<f32, Refused> {
    if out.contains(&0) || hudless != out || fin != out {
        return Err(Refused::Sizes);
    }
    if !out_uav {
        return Err(Refused::NotUav);
    }
    match mode {
        MODE_NEXT if !next => return Err(Refused::NoNext),
        MODE_GAP | MODE_CAMERA if !stash => return Err(Refused::NoStash),
        MODE_CAMERA if !camera => return Err(Refused::NoCamera),
        MODE_NEXT | MODE_GAP | MODE_CAMERA => {}
        _ => return Err(Refused::Mode),
    }
    if !a.is_finite() {
        return Err(Refused::BadA);
    }
    Ok(a.clamp(0.0, 1.0 + crate::gdfg::gapframe::MOST_AHEAD))
}

/// Card µs between two timestamps at `frequency` ticks a second; None for an unwritten or backward pair.
fn ticks_us(begin: u64, end: u64, frequency: u64) -> Option<u32> {
    if begin == 0 || end <= begin || frequency == 0 {
        return None;
    }
    Some(((end - begin) as u128 * 1_000_000 / u128::from(frequency)).min(u128::from(u32::MAX)) as u32)
}

/// p50 and p99 of the kept samples; None without any.
fn window_of(samples: &VecDeque<u32>) -> Option<[u32; 2]> {
    if samples.is_empty() {
        return None;
    }
    let mut v: Vec<u32> = samples.iter().copied().collect();
    let p = super::events::percentiles(&mut v);
    Some([p[1], p[3]])
}

/// The slides' timestamp ring.
struct Timer {
    heap: ID3D12QueryHeap,
    back: ID3D12Resource,
    /// Ticks a second of the graphics queue (see the L12 interface note: the queues of one card share it on AMD).
    frequency: u64,
    next: u32,
    written: [bool; PAIRS as usize],
    samples: VecDeque<u32>,
}

impl Timer {
    fn new(device: &ID3D12Device) -> Option<Timer> {
        let frequency = crate::host::host()?.graphics_timestamp_frequency()?;
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: u64::from(PAIRS) * 16,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut heap: Option<ID3D12QueryHeap> = None;
        let mut back: Option<ID3D12Resource> = None;
        // SAFETY: plain creations of a query heap and a read-back buffer of ours.
        unsafe {
            device
                .CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2 * PAIRS, NodeMask: 0 }, &mut heap)
                .ok()?;
            device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut back,
                )
                .ok()?;
        }
        super::memory::made(u64::from(PAIRS) * 16);
        Some(Timer { heap: heap?, back: back?, frequency, next: 0, written: [false; PAIRS as usize], samples: VecDeque::new() })
    }

    /// The pair `LAG` slides back is read (its list has surely run), then a timestamp ahead of this slide.
    fn begin(&mut self, list: &ID3D12GraphicsCommandList) -> u32 {
        let at = self.next;
        self.next = (at + 1) % PAIRS;
        let old = (at + PAIRS - LAG) % PAIRS;
        if self.written[old as usize] {
            self.read(old);
        }
        // SAFETY: an open list and our query heap.
        unsafe { list.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * at) };
        at
    }

    /// The timestamp behind the slide, and both to the read-back buffer.
    fn end(&mut self, list: &ID3D12GraphicsCommandList, at: u32) {
        // SAFETY: an open list, our heap and read-back buffer (always a copy's destination), the pair's place.
        unsafe {
            list.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * at + 1);
            list.ResolveQueryData(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * at, 2, &self.back, u64::from(at) * 16);
        }
        self.written[at as usize] = true;
    }

    fn read(&mut self, at: u32) {
        self.written[at as usize] = false;
        let range = D3D12_RANGE { Begin: at as usize * 16, End: at as usize * 16 + 16 };
        let mut data = std::ptr::null_mut();
        // SAFETY: our read-back buffer, mapped for the pair; its words are cleared so a pair whose list never ran
        // is not read twice.
        let (b, e) = unsafe {
            if self.back.Map(0, Some(&range), Some(&mut data)).is_err() {
                return;
            }
            let words = data.cast::<u64>().add(at as usize * 2);
            let pair = (words.read(), words.add(1).read());
            words.write(0);
            words.add(1).write(0);
            self.back.Unmap(0, Some(&range));
            pair
        };
        if let Some(us) = ticks_us(b, e, self.frequency) {
            if self.samples.len() == KEEP {
                self.samples.pop_front();
            }
            self.samples.push_back(us);
        }
    }
}

struct Passes {
    device: ID3D12Device,
    root: ID3D12RootSignature,
    pipe: ID3D12PipelineState,
    heap: ID3D12DescriptorHeap,
    step: u32,
    next: u32,
    /// Formats asked whether a shader can store to them.
    stores: Vec<(i32, bool)>,
    timer: Option<Timer>,
    /// TILES' pass (`mv_tiles` in [`SOURCE`], the slide's root signature): built with the passes when the switch is on
    /// ([`warm`]), else the first time a slide asks for it; Err once it failed (no tiles, the slides as before).
    tiles_pipe: Option<Result<ID3D12PipelineState, ()>>,
    /// The tiles' texture and its grid (at rest in a compute shader's read).
    tile_tex: Option<(ID3D12Resource, [u32; 2])>,
    /// Tiles' textures let go at a new picture size, with the slide count they were let go at.
    retired: Vec<(ID3D12Resource, u64)>,
    /// Slides recorded (for [`TILE_RETIRE`]).
    slides: u64,
    /// The cut pass (STEADY2's CUTS), built with the passes when the switch is on ([`warm`]), else the first time a
    /// slide asks for it (tests); Err: it did not build (no cut pass).
    cuts: Option<Result<Cuts, ()>>,
}

/// The cut pass (`cuts.hlsl`): its pipeline, a ring of verdict texels (R32G32B32A32_FLOAT, at rest in unordered
/// access) and their read-back for the black box's counts (never waited for: a slot is read `LAG` slides on, and
/// only once its own list has been seen run, [`SlotRan`]).
struct Cuts {
    pipe: ID3D12PipelineState,
    tex: Vec<ID3D12Resource>,
    next: usize,
    back: Option<ID3D12Resource>,
    slot: u32,
    /// Each read-back slot's copy in flight: set once the list that copies into it has run (or will never run).
    ran: [Option<std::sync::Arc<std::sync::atomic::AtomicBool>>; CUT_BACK as usize],
}

/// A read-back slot's lease, held with the slide's list (`inputs::hold_until_run`): let go behind the list's own
/// signal on its own queue's fence (`dlssfg`'s retiring), by the present queue once it ran unsignalled, or at once
/// where the list was never sent. Its drop says the slot's copy has landed or never will: reading it then is safe.
struct SlotRan(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Drop for SlotRan {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Release);
    }
}

/// What the read of a slot `LAG` slides back does (pure): nothing written there, read it (its list has run), or skip
/// it (its list not seen run yet: the queue is more than `LAG` slides behind; counted, never waited for).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SlotRead {
    Empty,
    Read,
    Skip,
}

fn slot_read(ran: Option<bool>) -> SlotRead {
    match ran {
        None => SlotRead::Empty,
        Some(true) => SlotRead::Read,
        Some(false) => SlotRead::Skip,
    }
}

/// The black box's counts since the start (1016 aux 1): verdicts read back, of them cuts, mode-0 slides recorded
/// with EDGEMOTION.
static CUTS_JUDGED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static CUTS_FOUND: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static EDGE_SLIDES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Verdict slots skipped because their list was not yet seen run when they came up (1016 aux 1's note).
static CUTS_UNREAD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// [verdicts read back, cuts among them, slides with EDGEMOTION] since the start.
pub(crate) fn cut_counts() -> [u64; 3] {
    use std::sync::atomic::Ordering::Relaxed;
    [CUTS_JUDGED.load(Relaxed), CUTS_FOUND.load(Relaxed), EDGE_SLIDES.load(Relaxed)]
}

/// Verdict slots skipped since the start, their list not yet seen run ([`SlotRan`]).
pub(crate) fn cut_unread() -> u64 {
    CUTS_UNREAD.load(std::sync::atomic::Ordering::Relaxed)
}

/// Counts one read-back verdict texel (x 1 a cut, w 1 + the points judged; all 0: its list never ran). Pure.
fn count_verdict(v: [f32; 4]) -> Option<bool> {
    (v[3] >= 1.0).then_some(v[0] > 0.5)
}

impl Cuts {
    fn new(device: &ID3D12Device, root: &ID3D12RootSignature) -> windows::core::Result<Cuts> {
        let code = crate::host::compile(CUTS_SOURCE, s!("mv_cuts"), s!("cs_5_1"))?;
        let texel = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 1,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let buffer = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: u64::from(CUT_BACK) * CUT_BACK_STEP,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        // SAFETY: plain creations of our own pipeline, texels and read-back buffer.
        unsafe {
            let pipe = device.CreateComputePipelineState::<ID3D12PipelineState>(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            })?;
            let mut tex = Vec::with_capacity(CUT_RING);
            for _ in 0..CUT_RING {
                let mut made: Option<ID3D12Resource> = None;
                device.CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &texel,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    None,
                    &mut made,
                )?;
                tex.push(made.ok_or_else(windows::core::Error::empty)?);
            }
            // (No read-back: the counts stay 0; the verdicts are made and used as ever.)
            let mut back: Option<ID3D12Resource> = None;
            let _ = device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &buffer,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut back,
            );
            super::memory::made(u64::from(CUT_BACK) * CUT_BACK_STEP + CUT_RING as u64 * 65536);
            Ok(Cuts { pipe, tex, next: 0, back, slot: 0, ran: [const { None }; CUT_BACK as usize] })
        }
    }

    /// The next verdict texel of the ring.
    fn texel(&mut self) -> ID3D12Resource {
        let t = self.tex[self.next].clone();
        self.next = (self.next + 1) % CUT_RING;
        t
    }

    /// The read-back slot for this slide (its lease held with the list being recorded), after the one `LAG` slides
    /// back is read where its list has been seen run; where not, it is skipped and counted ([`cut_unread`]).
    fn back_slot(&mut self) -> Option<u32> {
        use std::sync::atomic::Ordering::{Acquire, Relaxed};
        let back = self.back.clone()?;
        let at = self.slot;
        self.slot = (at + 1) % CUT_BACK;
        let old = (at + CUT_BACK - LAG) % CUT_BACK;
        let read = slot_read(self.ran[old as usize].take().map(|r| r.load(Acquire)));
        if read == SlotRead::Skip {
            CUTS_UNREAD.fetch_add(1, Relaxed);
        }
        if read == SlotRead::Read {
            let (b, e) = (old as usize * CUT_BACK_STEP as usize, old as usize * CUT_BACK_STEP as usize + 16);
            let range = D3D12_RANGE { Begin: b, End: e };
            let mut data = std::ptr::null_mut();
            // SAFETY: our read-back buffer, mapped for the slot; its words are cleared so a slot whose list never ran
            // is not counted twice.
            unsafe {
                if back.Map(0, Some(&range), Some(&mut data)).is_ok() {
                    let words = data.cast::<u8>().add(b).cast::<f32>();
                    let v = [words.read(), words.add(1).read(), words.add(2).read(), words.add(3).read()];
                    for k in 0..4 {
                        words.add(k).write(0.0);
                    }
                    back.Unmap(0, Some(&range));
                    if let Some(cut) = count_verdict(v) {
                        use std::sync::atomic::Ordering::Relaxed;
                        CUTS_JUDGED.fetch_add(1, Relaxed);
                        if cut {
                            CUTS_FOUND.fetch_add(1, Relaxed);
                        }
                    }
                }
            }
        }
        let ran = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        super::inputs::hold_until_run(Box::new(SlotRan(ran.clone())));
        self.ran[at as usize] = Some(ran);
        Some(at)
    }
}

// SAFETY: D3D12 objects are free-threaded; used under `PASSES`' lock.
unsafe impl Send for Passes {}

static PASSES: Mutex<Option<Result<Passes, ()>>> = Mutex::new(None);

impl Passes {
    fn new(device: &ID3D12Device, tiles: bool, cuts: bool) -> windows::core::Result<Passes> {
        let code = crate::host::compile(SOURCE, s!("slide"), s!("cs_5_1"))?;
        // SAFETY: the root signature is inside the shader; plain creations.
        unsafe {
            let root: ID3D12RootSignature = device.CreateRootSignature(0, &code)?;
            let pipe = device.CreateComputePipelineState::<ID3D12PipelineState>(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            })?;
            let heap: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: SETS * PER,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            let mut p = Passes {
                device: device.clone(),
                root,
                pipe,
                heap,
                step,
                next: 0,
                stores: Vec::new(),
                timer: Timer::new(device),
                tiles_pipe: None,
                tile_tex: None,
                retired: Vec::new(),
                slides: 0,
                cuts: None,
            };
            if tiles {
                p.tiles_pipe();
            }
            if cuts {
                p.cuts_pass();
            }
            Ok(p)
        }
    }

    /// The cut pass, built the first time (a failure said once, then None every time): by [`warm`] when the switch
    /// is on, so never on the present path then; tests that ask for CUTS without the switch build it at their first slide.
    fn cuts_pass(&mut self) -> Option<&mut Cuts> {
        if self.cuts.is_none() {
            self.cuts = Some(Cuts::new(&self.device, &self.root).map_err(|e| tracing::warn!(error = %e, "mud-vision: the cut pass did not build; no cut verdicts")));
        }
        self.cuts.as_mut().and_then(|r| r.as_mut().ok())
    }

    /// TILES' pipeline, built the first time (a failure said once, then None every time).
    fn tiles_pipe(&mut self) -> Option<ID3D12PipelineState> {
        if self.tiles_pipe.is_none() {
            let made = crate::host::compile(SOURCE, s!("mv_tiles"), s!("cs_5_1")).and_then(|code| {
                // SAFETY: the slide's root signature (the same RS string); a plain creation.
                unsafe {
                    self.device.CreateComputePipelineState::<ID3D12PipelineState>(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                        pRootSignature: std::mem::transmute_copy(&self.root),
                        CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                        ..Default::default()
                    })
                }
            });
            self.tiles_pipe = Some(made.map_err(|e| tracing::warn!(error = %e, "mud-vision: the tiles pass did not build; slide 2 without tiles")));
        }
        self.tiles_pipe.as_ref().and_then(|r| r.as_ref().ok()).cloned()
    }

    /// The tiles' texture for a picture of `out` (at rest in a compute shader's read); a texture of another grid is
    /// retired, released [`TILE_RETIRE`] slides on.
    fn tiles_for(&mut self, out: [u32; 2]) -> Option<ID3D12Resource> {
        let grid = tile_grid(out);
        let slides = self.slides;
        self.retired.retain(|(t, at)| {
            let keep = slides < at.saturating_add(u64::from(TILE_RETIRE));
            if !keep {
                super::memory::freed(tile_bytes_of(t));
            }
            keep
        });
        if let Some((t, g)) = &self.tile_tex
            && *g == grid
        {
            return Some(t.clone());
        }
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(grid[0]),
            Height: grid[1],
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: TILE_FORMAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: a plain creation of a texture of ours.
        unsafe {
            self.device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                    None,
                    &mut made,
                )
                .ok()?;
        }
        let made = made?;
        super::memory::made(tile_bytes_of(&made));
        if let Some((old, _)) = self.tile_tex.replace((made.clone(), grid)) {
            self.retired.push((old, slides));
        }
        Some(made)
    }

    /// Whether a shader can store to a texture of `format`.
    fn can_store(&mut self, format: DXGI_FORMAT) -> bool {
        if let Some(&(_, fits)) = self.stores.iter().find(|(f, _)| *f == format.0) {
            return fits;
        }
        let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT { Format: format, ..Default::default() };
        // SAFETY: the query writes the structure of its size.
        let asked = unsafe {
            self.device.CheckFeatureSupport(D3D12_FEATURE_FORMAT_SUPPORT, (&raw mut support).cast(), size_of_val(&support) as u32)
        };
        let fits = asked.is_ok() && support.Support2.0 & D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE.0 != 0;
        self.stores.push((format.0, fits));
        fits
    }

    /// The slide's descriptors (`srvs` t0-t16, then `out` u0 and a null u1) in the next set; the table's first.
    /// The descriptor set of one slide; `fill`: u1 is the revealed fill's counter (`fill::write_count_uav`), else null.
    fn table(
        &mut self,
        srvs: &[Option<(&ID3D12Resource, DXGI_FORMAT)>; SRVS as usize],
        out: (&ID3D12Resource, DXGI_FORMAT),
        fill: bool,
    ) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        let at = self.next * PER;
        self.next = (self.next + 1) % SETS;
        // SAFETY: our heap; views of live resources (or null views).
        unsafe {
            let cpu = self.heap.GetCPUDescriptorHandleForHeapStart();
            let gpu = self.heap.GetGPUDescriptorHandleForHeapStart();
            let cpu_at = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu.ptr + ((at + k) * self.step) as usize };
            for (k, srv) in srvs.iter().enumerate() {
                // (t16 is read as uint: its null view so too.)
                let none = if k == 16 { super::back::MASK_FORMAT } else { DXGI_FORMAT_R8G8B8A8_UNORM };
                let format = srv.map_or(none, |(_, f)| readable(f));
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, PlaneSlice: 0, ResourceMinLODClamp: 0.0 },
                    },
                };
                self.device.CreateShaderResourceView(srv.map(|(r, _)| r), Some(&desc), cpu_at(k as u32));
            }
            let uav = |format: DXGI_FORMAT| D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 } },
            };
            self.device.CreateUnorderedAccessView(out.0, None, Some(&uav(readable(out.1))), cpu_at(SRVS));
            self.device.CreateUnorderedAccessView(None, None, Some(&uav(DXGI_FORMAT_R8G8B8A8_UNORM)), cpu_at(SRVS + 1));
            if fill {
                // (Where the counter cannot be had, the null view stays: the shader's counts are dropped.)
                let _ = super::fill::write_count_uav(&self.device, cpu_at(SRVS + 1));
            }
            D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu.ptr + u64::from(at * self.step) }
        }
    }
}

/// What tells one frame's N+1 copies from another's (`inputs::next_motion`): the motion and depth textures and the
/// ready fence value (raw pointers compared, never read).
fn next_key(n: &crate::gdfg::mudvision::inputs::NextMotion) -> (*mut std::ffi::c_void, *mut std::ffi::c_void, usize, u64) {
    (n.motion.as_raw(), n.depth.as_raw(), n.ready.queue, n.ready.value)
}

/// M3 reflections (PLAN.md M3, `reflect.rs`'s research note): the slide pass's own call for N+1's ray-traced
/// reflection layer. Only for a mode-0 slide of the newest presented N (the motion handed in must be N+1's own
/// copy, so a slide of an older N never reads a newer frame's layer), and only when `reflect::usable` finds the
/// layer stamped final before this slide's record point. Otherwise None: N's reflections slide with their surface
/// (today's look). With `CMAC_AMD_MUDVISION_REFLECT` off (or on another card) nothing is locked, read or counted.
fn reflect_layer(i: &SlideInputs) -> Option<ID3D12Resource> {
    use super::frame::FrameId;
    if !super::reflect::wanted() || i.mode != MODE_NEXT {
        return None;
    }
    let next = i.next?;
    let (n, shown) = {
        let ring = super::frame::ring();
        let n = ring.last();
        (n, ring.get(n).and_then(|f| f.shown_at.or(f.presented_at)))
    };
    let n1 = FrameId(n.0 + 1);
    let ours = super::inputs::next_motion(n1).is_some_and(|m| next_key(&m) == next_key(next));
    if !ours {
        return None;
    }
    super::reflect::for_slide(n1, shown?, std::time::Instant::now())
}

/// A texture's size.
fn size_of_tex(r: &ID3D12Resource) -> ([u32; 2], D3D12_RESOURCE_DESC) {
    // SAFETY: a live resource's description.
    let d = unsafe { r.GetDesc() };
    ([d.Width as u32, d.Height], d)
}

/// Builds the slide pass on the caller's thread (the present side's warm-up thread), the compile outside
/// [`PASSES`]' lock so the pacer's `cost_window` and `record` are never held behind it; a slot already filled
/// is kept. True once built. A build that fails turns Mud-Vision off, as in [`record`].
pub(crate) fn warm(device: &ID3D12Device) -> bool {
    if let Some(done) = PASSES.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return done.is_ok();
    }
    let cfg = super::switches::config();
    let made = Passes::new(device, cfg.tiles, cfg.cuts).map_err(|e| tracing::warn!(error = %e, "mud-vision: the slide pass did not build; no slides"));
    let mut slot = PASSES.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_none() && made.is_err() {
        super::switches::turn_off(super::OffReason::PassesFailed);
    }
    slot.get_or_insert(made).is_ok()
}

/// Records one slide. False: not made (passes not built, a format the card cannot store, sizes); the
/// caller shows N again instead (counted).
///
/// States: N's pictures and `out` are taken in the states given and left in them; N's stash is in a compute
/// shader's read (`gdfg::with_stash`); N+1's motion and depth copies and the M3 inputs are taken as already in
/// `NON_PIXEL_SHADER_RESOURCE` (their owners leave them so). The list's descriptor heaps are set to ours.
pub(crate) fn record(i: &SlideInputs) -> bool {
    let mut slot = PASSES.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_none() {
        let made = crate::host::host().ok_or(()).and_then(|h| {
            Passes::new(&h.device, i.extra.tiles, super::switches::config().cuts).map_err(|e| tracing::warn!(error = %e, "mud-vision: the slide pass did not build; no slides"))
        });
        if made.is_err() {
            super::switches::turn_off(super::OffReason::PassesFailed);
        }
        *slot = Some(made);
    }
    let Some(Ok(p)) = slot.as_mut() else {
        return false;
    };
    let (out_size, od) = size_of_tex(i.out.0);
    let (hud_size, hd) = size_of_tex(i.n_hudless.0);
    let (fin_size, fd) = size_of_tex(i.n_final.0);
    let out_uav = od.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0 != 0;
    let Ok(a) = admit(out_size, hud_size, fin_size, out_uav, i.mode, i.next.is_some(), i.n_stash.is_some(), i.cam_override.is_some(), i.a) else {
        return false;
    };
    if !p.can_store(readable(od.Format)) {
        return false;
    }

    let mut srvs: [Option<(&ID3D12Resource, DXGI_FORMAT)>; SRVS as usize] = [None; SRVS as usize];
    srvs[0] = Some((i.n_hudless.0, hd.Format));
    srvs[1] = Some((i.n_final.0, fd.Format));
    let mut flags = 0;
    if i.n_hudless.0.as_raw() != i.n_final.0.as_raw() {
        flags |= flag::HUDLESS;
    }
    let mut stash_share = [0.0; 2];
    // (Mode 2's camera override; in mode 0 STEADY's STEP may send its ratio in the first word.)
    let mut cam = i.cam_override;
    if let Some(st) = &i.n_stash {
        srvs[2] = Some((&st.tex, DXGI_FORMAT_R16G16B16A16_FLOAT));
        stash_share = st.share;
        flags |= flag::STASH;
        if st.log_depth {
            flags |= flag::STASH_LOG;
        }
        if st.near_larger {
            flags |= flag::STASH_NEAR;
        }
    }
    let (mut render, mut scale) = ([1.0f32; 2], [0.0f32; 2]);
    if let Some(n) = i.next.filter(|_| i.mode == MODE_NEXT) {
        if n.render.contains(&0) {
            return false;
        }
        srvs[3] = Some((&n.motion, size_of_tex(&n.motion).1.Format));
        srvs[4] = Some((&n.depth, size_of_tex(&n.depth).1.Format));
        render = [n.render[0] as f32, n.render[1] as f32];
        scale = n.scale;
        if n.inverted {
            flags |= flag::INVERTED;
        }
    }
    let (mut shadow_n1, mut shadow_n) = (UNIT, UNIT);
    if let Some(m) = &i.extra.shadow {
        for (k, r) in [m.n1[0], m.n1[1], m.n[0], m.n[1]].into_iter().enumerate() {
            srvs[7 + k] = Some((r, size_of_tex(r).1.Format));
        }
        shadow_n1 = m.n1_matrix;
        shadow_n = m.n_matrix;
        flags |= flag::SHADOW;
        // (The title's screen shadow mask, N+1's and N's, where both copies finished in time: `shadow::mask`. Our
        // copies are typed and rest in NON_PIXEL_SHADER_RESOURCE.)
        if let Some([n1, n]) = m.mask {
            srvs[14] = Some((n1, size_of_tex(n1).1.Format));
            srvs[15] = Some((n, size_of_tex(n).1.Format));
            flags |= flag::SHADOW_MASK;
        }
    }
    if let Some([albedo, normal]) = i.extra.surfaces {
        srvs[11] = Some((albedo, size_of_tex(albedo).1.Format));
        srvs[12] = Some((normal, size_of_tex(normal).1.Format));
        flags |= flag::FILL;
    }
    // (Held for the record: the descriptor is made from it below.)
    let own_reflect = if i.extra.reflect.is_none() { reflect_layer(i) } else { None };
    if let Some(r) = i.extra.reflect.or(own_reflect.as_ref()) {
        srvs[13] = Some((r, size_of_tex(r).1.Format));
        flags |= flag::REFLECT;
    }
    if i.extra.rot.is_some() {
        flags |= flag::INPUT_CAM;
    }
    if let Some(f) = i.extra.follow.filter(|_| i.n_stash.is_some()) {
        srvs[6] = Some((f, crate::gdfg::gapframe::FIELD_FORMAT));
        flags |= flag::FOLLOW;
    }
    // (`CMAC_AMD_MUDVISION_STEADY`'s parts, mode 0 only; none: as before. TWOSIDED's STEADY2 bits kept for below.)
    let mut two_bits = 0;
    if i.mode == MODE_NEXT {
        let mut steady = super::steady::flags();
        // (GLASS, HALO and GAPS read t5: only with N's own depth bound, else the three bits are dropped and t5 stays
        // null.)
        match i.extra.n_depth.filter(|_| steady & super::steady::flag::OWN_DEPTH != 0 && i.next.is_some()) {
            Some(d) => srvs[5] = Some((d, size_of_tex(d).1.Format)),
            None => steady &= !super::steady::flag::OWN_DEPTH,
        }
        // (STEP: the ratio in cam_override's first word, unused in mode 0; none known, the bit dropped.)
        let step = i.extra.step.filter(|r| steady & super::steady::flag::STEP != 0 && r.is_finite() && *r > 0.0);
        if step.is_none() {
            steady &= !super::steady::flag::STEP;
        }
        // (NEXT: N+1's stash at t15, read in place of N+1's raw copies; not fitting, the bit dropped and t15 as it was.
        // Counted for 1008 aux 3.)
        if steady & super::steady::flag::NEXT != 0 && i.next.is_some() {
            let n_form = i.n_stash.as_ref().map(|s| (s.near_larger, s.log_depth));
            let fits = i.extra.next_stash.as_ref().filter(|e| {
                next_stash_fits(e.share, size_of_tex(&e.tex).0, (e.near_larger, e.log_depth), n_form, [render[0] as u32, render[1] as u32], srvs[15].is_none())
            });
            match fits {
                Some(e) => srvs[15] = Some((&e.tex, DXGI_FORMAT_R16G16B16A16_FLOAT)),
                None => steady &= !super::steady::flag::NEXT,
            }
            super::inputs::next_counted(fits.is_some());
        } else {
            steady &= !super::steady::flag::NEXT;
        }
        // (TWOSIDED: its bits in STEADY2; with N+1 -> N's cameras, their matrix in cam_override, scaled so that its
        // first word stays STEP's ratio. Off: STEP's matrix as before.)
        let (two, m) = super::twosided::pack_camera(super::twosided::asked().0, i.extra.two_cam, step);
        if m.is_some() {
            cam = m;
        }
        two_bits = two;
        flags |= steady;
    }
    p.slides += 1;
    // (TILES: N+1's tiles made by our tiles pass just ahead of the slide, read at t17; mode 0 with N+1's motion only.
    // The pass or its texture not had: the bit unset, the slide as before.)
    let tiles: Option<(ID3D12PipelineState, ID3D12Resource)> = if i.extra.tiles && i.mode == MODE_NEXT && i.next.is_some() {
        p.tiles_pipe().and_then(|pipe| p.tiles_for(out_size).map(|tex| (pipe, tex)))
    } else {
        None
    };
    // (STEADY2, mode 0 only: CUTS needs N's stash (a slide of N) and N+1's copies, and the cut pass built; N's own
    // depth bound for it judges N's depth like with like (CUTS_OWN), else only the mean motion is judged.)
    use super::steady::flag2;
    let mut steady2 = 0;
    let mut cut: Option<(ID3D12Resource, Option<u32>)> = None;
    if i.mode == MODE_NEXT && i.next.is_some() {
        steady2 = i.extra.steady2.unwrap_or_else(super::steady::flags2) & (flag2::CUTS | flag2::EDGEMOTION);
        if steady2 & flag2::CUTS != 0 && i.n_stash.is_some() {
            // (Built by `warm` with the switch on: never compiled here then.)
            if let Some(c) = p.cuts_pass() {
                let t = c.texel();
                cut = Some((t, c.back_slot()));
            }
        }
        if cut.is_none() {
            steady2 &= !flag2::CUTS;
        }
        if steady2 & flag2::EDGEMOTION != 0 {
            EDGE_SLIDES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let mut cut_srvs: [Option<(&ID3D12Resource, DXGI_FORMAT)>; SRVS as usize] = [None; SRVS as usize];
    if let Some((t, _)) = &cut {
        srvs[CUT_SLOT] = Some((t, DXGI_FORMAT_R32G32B32A32_FLOAT));
        cut_srvs[3] = srvs[3];
        cut_srvs[4] = srvs[4];
        if let Some(d) = i.extra.n_depth {
            cut_srvs[5] = Some((d, size_of_tex(d).1.Format));
            steady2 |= flag2::CUTS_OWN;
        }
    }
    // (TWOSIDED's, mode 0 only: one STEADY2 word for every part, each bit its own.)
    steady2 |= two_bits;
    // (BACK's mask at t16, only with N's stash (its used share addresses it); the steady2 word's bit says so.)
    if let Some(b) = i.extra.back.filter(|_| flags & flag::STASH != 0) {
        srvs[16] = Some((b, super::back::MASK_FORMAT));
        steady2 |= super::back::S2_BACK;
    }
    if let Some((_, tex)) = &tiles {
        srvs[17] = Some((tex, TILE_FORMAT));
        steady2 |= S2_TILES;
    }
    let consts = Consts {
        cam_override: cam.unwrap_or(UNIT),
        shadow_n1,
        shadow_n,
        a,
        mode: i.mode,
        flags,
        ui_tol: UI_TOL,
        out_size: [out_size[0] as f32, out_size[1] as f32],
        render_size: render,
        motion_scale: scale,
        input_rot: i.extra.rot.unwrap_or([0.0; 2]),
        stencil_mask: STENCIL_ALL,
        steady2,
        stash_share,
    }
    .pack();

    const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    const UAV: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let tr = crate::host::transition;
    // (N's pictures not readable by compute shaders are moved there and back, each once.)
    let mut moved: Vec<(&ID3D12Resource, D3D12_RESOURCE_STATES)> = Vec::with_capacity(2);
    for (r, state) in [i.n_hudless, i.n_final] {
        if state.0 & READ.0 != READ.0 && !moved.iter().any(|(m, _)| m.as_raw() == r.as_raw()) {
            moved.push((r, state));
        }
    }
    if super::capture::wanted() {
        *LAST_CONSTANTS.lock().unwrap_or_else(|e| e.into_inner()) = Some(consts);
    }
    let cut_table = cut.as_ref().map(|(t, _)| p.table(&cut_srvs, (t, DXGI_FORMAT_R32G32B32A32_FLOAT), false));
    let table = p.table(&srvs, (i.out.0, od.Format), flags & flag::FILL != 0);
    // (The tiles pass's set: the slide's inputs without t17 and t18 (the cut verdict, written after it), u0 the tiles.)
    let tiles_table = tiles.as_ref().map(|(_, tex)| {
        let mut ins = srvs;
        ins[17] = None;
        ins[CUT_SLOT] = None;
        p.table(&ins, (tex, TILE_FORMAT), false)
    });
    let list = i.list;
    // SAFETY: an open list; our heap, root signature and pipelines; the inputs moved to a shader's read and put
    // back, `out` to unordered access and back, the tiles to unordered access for their pass and back to a read.
    unsafe {
        let mut before: Vec<_> = moved.iter().map(|(t, s)| tr(t, *s, READ)).collect();
        if i.out.1 != UAV {
            before.push(tr(i.out.0, i.out.1, UAV));
        }
        if let Some((_, tex)) = &tiles {
            before.push(tr(tex, READ, UAV));
        }
        if !before.is_empty() {
            list.ResourceBarrier(&before);
        }
        let stamp = p.timer.as_mut().map(|t| t.begin(list));
        list.SetDescriptorHeaps(&[Some(p.heap.clone())]);
        list.SetComputeRootSignature(&p.root);
        list.SetComputeRoot32BitConstants(0, CONSTANTS as u32, consts.as_ptr().cast(), 0);
        if let (Some((pipe, tex)), Some(t)) = (&tiles, tiles_table) {
            let grid = tile_grid(out_size);
            list.SetPipelineState(pipe);
            list.SetComputeRootDescriptorTable(1, t);
            list.SetComputeRootDescriptorTable(2, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: t.ptr + u64::from(SRVS * p.step) });
            list.Dispatch(grid[0].div_ceil(8), grid[1].div_ceil(8), 1);
            list.ResourceBarrier(&[tr(tex, UAV, READ)]);
        }
        // (CUTS: the verdict for N -> N+1 first, into this slide's texel, then read by the slide at t18.)
        if let (Some((t, _)), Some(ct), Some(Ok(c))) = (&cut, cut_table, p.cuts.as_ref()) {
            list.SetPipelineState(&c.pipe);
            list.SetComputeRootDescriptorTable(1, ct);
            list.SetComputeRootDescriptorTable(2, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: ct.ptr + u64::from(SRVS * p.step) });
            list.Dispatch(1, 1, 1);
            list.ResourceBarrier(&[tr(t, UAV, READ)]);
        }
        list.SetPipelineState(&p.pipe);
        list.SetComputeRootDescriptorTable(1, table);
        list.SetComputeRootDescriptorTable(2, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: table.ptr + u64::from(SRVS * p.step) });
        list.Dispatch(out_size[0].div_ceil(8), out_size[1].div_ceil(8), 1);
        if let (Some(t), Some(at)) = (p.timer.as_mut(), stamp) {
            t.end(list, at);
        }
        if flags & flag::FILL != 0 {
            // (The fill's counts read back behind the dispatch; 1014 from there.)
            super::fill::after_slide(list, out_size);
        }
        let mut after: Vec<_> = moved.iter().map(|(t, s)| tr(t, READ, *s)).collect();
        if i.out.1 != UAV {
            after.push(tr(i.out.0, UAV, i.out.1));
        } else {
            after.push(D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::transmute_copy(i.out.0) }),
                },
            });
        }
        list.ResourceBarrier(&after);
        // (CUTS: the verdict texel back at rest, after a copy for the black box's counts when there is a slot.)
        if let (Some((t, slot)), Some(Ok(c))) = (&cut, p.cuts.as_ref()) {
            match (slot, c.back.as_ref()) {
                (Some(at), Some(back)) => {
                    list.ResourceBarrier(&[tr(t, READ, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                    let dst = D3D12_TEXTURE_COPY_LOCATION {
                        pResource: std::mem::transmute_copy(back),
                        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                                Offset: u64::from(*at) * CUT_BACK_STEP,
                                Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R32G32B32A32_FLOAT, Width: 1, Height: 1, Depth: 1, RowPitch: 256 },
                            },
                        },
                    };
                    let src = D3D12_TEXTURE_COPY_LOCATION {
                        pResource: std::mem::transmute_copy(t),
                        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                    };
                    list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
                    list.ResourceBarrier(&[tr(t, D3D12_RESOURCE_STATE_COPY_SOURCE, UAV)]);
                }
                _ => list.ResourceBarrier(&[tr(t, READ, UAV)]),
            }
        }
    }
    true
}

/// Card tests that stash GDFG motion into the shared stash ring's slot 0 (frame numbers 0 mod 4) take this, one
/// at a time: this file's and `twin.rs`'s comparison with the card.
#[cfg(test)]
pub(crate) static CARD_STASH: Mutex<()> = Mutex::new(());

/// The root constants of the last slide recorded while a capture is asked (`capture.rs`, L27).
static LAST_CONSTANTS: Mutex<Option<[u32; CONSTANTS]>> = Mutex::new(None);

/// The last captured slide's root constants (62 words, `common.hlsl` order); None unless a capture is asked.
pub(crate) fn last_constants() -> Option<[u32; CONSTANTS]> {
    *LAST_CONSTANTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Card time per slide, for 1007 and `clock::lead`: p50, p99 µs of the last slides read back (our own timestamp
/// ring, not GDFG's `costs` ring, whose sums are GDFG's part); None before any.
pub(crate) fn cost_window() -> Option<[u32; 2]> {
    let slot = PASSES.lock().unwrap_or_else(|e| e.into_inner());
    let Some(Ok(p)) = slot.as_ref() else {
        return None;
    };
    window_of(&p.timer.as_ref()?.samples)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The joined source compiles as it is (the skeleton's identity fragments, then each lane's).
    #[test]
    fn source_compiles() {
        let code = crate::host::compile(super::SOURCE, s!("slide"), s!("cs_5_1")).expect("slide shader");
        assert!(!code.is_empty());
        let tiles = crate::host::compile(super::SOURCE, s!("mv_tiles"), s!("cs_5_1")).expect("tiles pass");
        assert!(!tiles.is_empty());
        // (The cut pass: its own small source, the same root signature.)
        let cuts = crate::host::compile(super::CUTS_SOURCE, s!("mv_cuts"), s!("cs_5_1")).expect("cut pass");
        assert!(!cuts.is_empty());
        assert!(super::SOURCE.contains("numDescriptors=19") && CUT_SLOT == SRVS as usize - 1);
        assert!(include_str!("cuts.hlsl").contains("register(t18)"));
    }

    /// TILES' bit, tile size and slot are the shader's (and the twin's); the steady2 word never meets the classes.
    #[test]
    fn tiles_bits_and_slot_match_the_shader() {
        let src = include_str!("slide.hlsl");
        assert!(src.contains("#define MV_S2_TILES (1u << 17)") && S2_TILES == 1 << 17);
        assert_eq!(crate::gdfg::mudvision::twin::S2_TILES, S2_TILES);
        assert!(src.contains("#define MV_TILE_PX 32.0") && TILE_PX == 32);
        assert!(src.contains("Texture2D<float4> MvTiles : register(t17);") && SRVS == 19);
        assert!(include_str!("common.hlsl").contains("DescriptorTable(SRV(t0, numDescriptors=19))"));
        assert!(include_str!("tiles.hlsl").contains("void mv_tiles(uint3 id : SV_DispatchThreadID)"));
        assert_eq!(S2_TILES & STENCIL_ALL, 0);
        assert_eq!(tile_grid([3840, 2160]), [120, 68]);
        assert_eq!(tile_grid([2560, 1440]), [80, 45]);
        assert_eq!(tile_grid([1, 1]), [1, 1]);
    }

    /// STEADY2 rides in stencil_mask's high bits, the classes in its low 8 (`MV_STENCIL`), as `steady::flag2` says.
    #[test]
    fn steady2_packs_above_the_stencil_classes() {
        use super::super::steady::flag2;
        let c = Consts {
            cam_override: UNIT,
            shadow_n1: UNIT,
            shadow_n: UNIT,
            a: 0.5,
            mode: MODE_NEXT,
            flags: 0,
            ui_tol: UI_TOL,
            out_size: [8.0, 8.0],
            render_size: [8.0, 8.0],
            motion_scale: [1.0, 1.0],
            input_rot: [0.0; 2],
            stencil_mask: STENCIL_ALL,
            steady2: flag2::CUTS | flag2::EDGEMOTION | flag2::CUTS_OWN,
            stash_share: [1.0, 1.0],
        }
        .pack();
        assert_eq!(c[60], 0xFF | (1 << 8) | (1 << 9) | (1 << 10));
        let common = include_str!("common.hlsl");
        for d in ["#define MV_STEADY2_CUTS (1u << 8)", "#define MV_STEADY2_EDGEMOTION (1u << 9)", "#define MV_STEADY2_CUTS_OWN (1u << 10)", "#define MV_STENCIL (stencil_mask & 0xFFu)"] {
            assert!(common.contains(d), "{d}");
        }
        assert_eq!(flag2::STENCIL & (flag2::CUTS | flag2::EDGEMOTION | flag2::CUTS_OWN), 0);
        // (No class test reads stencil_mask whole: the high bits never meet a class.)
        for f in [include_str!("slide.hlsl"), include_str!("steady.hlsl")] {
            assert!(!f.contains("& stencil_mask)"));
        }
    }

    /// A verdict slot is read only once the lease held with its list has gone (no fence waited for).
    #[test]
    fn a_verdict_slot_is_read_only_once_its_list_ran() {
        use std::sync::atomic::{AtomicBool, Ordering::Acquire};
        assert_eq!(slot_read(None), SlotRead::Empty, "nothing copied there");
        let ran = std::sync::Arc::new(AtomicBool::new(false));
        let lease = SlotRan(ran.clone());
        assert_eq!(slot_read(Some(ran.load(Acquire))), SlotRead::Skip, "its list not seen run: skipped, never waited for");
        // (The lease goes behind the list's own signal, or at once where the list was never sent.)
        drop(lease);
        assert_eq!(slot_read(Some(ran.load(Acquire))), SlotRead::Read);
    }

    /// A read-back verdict texel: counted when its list ran (w 1 + the points judged), a cut when x is 1.
    #[test]
    fn verdicts_count_only_once_written() {
        assert_eq!(count_verdict([0.0; 4]), None);
        assert_eq!(count_verdict([0.0, 0.01, 0.1, 1.0]), Some(false));
        assert_eq!(count_verdict([1.0, 0.3, 0.0, 1.0]), Some(true));
        assert_eq!(count_verdict([1.0, 0.0, 0.9, 577.0]), Some(true));
    }

    /// The constants land where `common.hlsl`'s packing puts them: 3 matrices (48 words), then a, mode, flags,
    /// ui_tol, the four pairs, stencil_mask and the stash share; 62 in all.
    fn unpacked_plain() -> Consts {
        Consts {
            cam_override: UNIT,
            shadow_n1: UNIT,
            shadow_n: UNIT,
            a: 0.5,
            mode: MODE_NEXT,
            flags: 0,
            ui_tol: UI_TOL,
            out_size: [64.0, 64.0],
            render_size: [64.0, 64.0],
            motion_scale: [1.0, 1.0],
            input_rot: [0.0, 0.0],
            stencil_mask: 0,
            steady2: 0,
            stash_share: [1.0, 1.0],
        }
    }

    #[test]
    fn constants_follow_the_cbuffer() {
        let mut cam = UNIT;
        cam[0][3] = 0.25;
        let c = Consts {
            cam_override: cam,
            shadow_n1: UNIT,
            shadow_n: UNIT,
            a: 0.5,
            mode: MODE_CAMERA,
            flags: flag::HUDLESS | flag::STASH,
            ui_tol: UI_TOL,
            out_size: [2560.0, 1440.0],
            render_size: [1707.0, 960.0],
            motion_scale: [1.0, -1.0],
            input_rot: [0.0, 0.0],
            stencil_mask: STENCIL_ALL,
            steady2: 0,
            stash_share: [1.0, 0.5],
        }
        .pack();
        assert_eq!(c.len(), 62);
        assert_eq!(f32::from_bits(c[3]), 0.25, "row 0, column 3: the rows in order");
        assert_eq!(f32::from_bits(c[48]), 0.5);
        assert_eq!(c[49], MODE_CAMERA);
        assert_eq!(c[50], 64 | 128);
        assert_eq!(f32::from_bits(c[51]), 0.02);
        assert_eq!([f32::from_bits(c[52]), f32::from_bits(c[53])], [2560.0, 1440.0]);
        assert_eq!([f32::from_bits(c[54]), f32::from_bits(c[55])], [1707.0, 960.0]);
        assert_eq!(f32::from_bits(c[57]), -1.0);
        assert_eq!(c[60], 0xFF);
        assert_eq!(c[61], 0xFFFF | (32768 << 16));
        // (STEADY2 above the classes in the same word: a class test reads the low 8 bits alone (MV_STENCIL).)
        let two = super::super::twosided::bit::ON | super::super::twosided::bit::CAM;
        let mut d = Consts { steady2: two, stencil_mask: STENCIL_ALL, ..unpacked_plain() };
        assert_eq!(d.pack()[60], 0xFF | two);
        d.stencil_mask = 0x1FF;
        assert_eq!(d.pack()[60], 0xFF | two, "a class mask past 8 bits never reaches STEADY2");
        d.steady2 |= 0x7F;
        assert_eq!(d.pack()[60], 0xFF | two, "STEADY2 never reaches the classes");
        // (The root signature's count is the same.)
        assert!(SOURCE.contains("num32BitConstants=62"));
    }

    #[test]
    fn the_stash_share_packs_to_a_twentieth_of_a_pixel() {
        for share in [[0.0, 1.0], [0.6667, 0.75], [2.0 / 3.0, 1707.0 / 2048.0]] {
            let u = pack_share(share);
            let back = [(u & 0xFFFF) as f32 / 65535.0, (u >> 16) as f32 / 65535.0];
            for k in 0..2 {
                // (At a 3840-pixel stash, under a twentieth of a pixel.)
                assert!((back[k] - share[k]).abs() * 3840.0 < 0.05, "{share:?} -> {back:?}");
            }
        }
        assert_eq!(pack_share([-1.0, 3.0]), 0xFFFF << 16);
    }

    #[test]
    fn formats_read_as_their_plain_forms() {
        assert_eq!(readable(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB), DXGI_FORMAT_R8G8B8A8_UNORM);
        assert_eq!(readable(DXGI_FORMAT_R32_TYPELESS), DXGI_FORMAT_R32_FLOAT);
        assert_eq!(readable(DXGI_FORMAT_D32_FLOAT), DXGI_FORMAT_R32_FLOAT);
        assert_eq!(readable(DXGI_FORMAT_R16G16_TYPELESS), DXGI_FORMAT_R16G16_FLOAT);
        assert_eq!(readable(DXGI_FORMAT_R24G8_TYPELESS), DXGI_FORMAT_R24_UNORM_X8_TYPELESS);
        assert_eq!(readable(DXGI_FORMAT_R11G11B10_FLOAT), DXGI_FORMAT_R11G11B10_FLOAT);
    }

    #[test]
    fn a_slide_is_refused_without_its_inputs() {
        let s = [2560, 1440];
        let ok = |mode, next, stash, cam, a| admit(s, s, s, true, mode, next, stash, cam, a);
        assert_eq!(ok(MODE_NEXT, true, false, false, 0.5), Ok(0.5));
        assert_eq!(ok(MODE_NEXT, false, true, false, 0.5), Err(Refused::NoNext));
        assert_eq!(ok(MODE_GAP, true, false, false, 0.5), Err(Refused::NoStash));
        assert_eq!(ok(MODE_GAP, false, true, false, 0.5), Ok(0.5));
        assert_eq!(ok(MODE_CAMERA, false, true, false, 0.5), Err(Refused::NoCamera));
        assert_eq!(ok(MODE_CAMERA, false, true, true, 0.5), Ok(0.5));
        assert_eq!(ok(3, true, true, true, 0.5), Err(Refused::Mode));
        assert_eq!(ok(MODE_NEXT, true, false, false, f32::NAN), Err(Refused::BadA));
        assert_eq!(ok(MODE_NEXT, true, false, false, 7.0), Ok(1.0 + crate::gdfg::gapframe::MOST_AHEAD));
        assert_eq!(ok(MODE_NEXT, true, false, false, -1.0), Ok(0.0));
        assert_eq!(admit(s, [1280, 720], s, true, MODE_NEXT, true, false, false, 0.5), Err(Refused::Sizes));
        assert_eq!(admit([0, 0], [0, 0], [0, 0], true, MODE_NEXT, true, false, false, 0.5), Err(Refused::Sizes));
        assert_eq!(admit(s, s, s, false, MODE_NEXT, true, false, false, 0.5), Err(Refused::NotUav));
    }

    #[test]
    fn card_time_and_its_window() {
        assert_eq!(ticks_us(1_000, 101_000, 100_000_000), Some(1_000));
        assert_eq!(ticks_us(0, 5, 100), None, "an unwritten pair");
        assert_eq!(ticks_us(9, 9, 100), None);
        assert_eq!(ticks_us(1, 2, 0), None);
        assert_eq!(window_of(&VecDeque::new()), None);
        let w: VecDeque<u32> = (1..=100).collect();
        assert_eq!(window_of(&w), Some([50, 99]));
    }

    // ---- A CPU twin of slide.hlsl's search (mode 0 and mode 1), on one row of pixels ----

    /// `mv_find_next` on a row of `w` pixels (shares of it): m the N+1 backward motion, n1 its nearness, nn N's
    /// nearness and motion from N-1 (the stash), all by pixel. Some(src) when it lands on a surface N saw; Err(src) otherwise.
    fn find_next(x: f32, a: f32, w: f32, m: &dyn Fn(f32) -> f32, n1: &dyn Fn(f32) -> f32, nn: Option<(&dyn Fn(f32) -> f32, &dyn Fn(f32) -> f32)>) -> Result<f32, f32> {
        let s = 1.0 - a;
        let px = 1.0 / w;
        let offs = [-8.0 * px, 8.0 * px];
        let mut cand = vec![m(x), 0.0];
        if let Some((_, vn)) = nn {
            cand.push(-vn(x));
        }
        let (mut far, mut bg) = (f32::MAX, m(x));
        for o in offs {
            cand.push(m(x + o));
            if n1(x + o) < far {
                far = n1(x + o);
                bg = m(x + o);
            }
        }
        let mut best: Option<(f32, f32, f32)> = None;
        for c in cand {
            let mut q = x - s * c;
            let mut mq = m(q);
            for _ in 0..3 {
                q = x - s * mq;
                mq = m(q);
            }
            let e = ((q + s * mq - x) * w).abs();
            let n = n1(q);
            if (0.0..=1.0).contains(&q) && e < 1.0 + 0.05 * (s * mq * w).abs() && best.is_none_or(|b| n > b.0) {
                best = Some((n, q, mq));
            }
        }
        if let Some((bn, q, mq)) = best {
            let src = q + mq;
            let Some((nn, _)) = nn else { return Ok(src) };
            if nn(src) <= bn * 1.1 + 1e-6 {
                return Ok(src);
            }
            let mut r = 4.0;
            while r <= 32.0 {
                for d in [-px, px] {
                    let t = src + d * r;
                    if (0.0..=1.0).contains(&t) && nn(t) <= bn * 1.1 + 1e-6 {
                        return Err(t);
                    }
                }
                r *= 2.0;
            }
        }
        Err((x + a * bg).clamp(0.0, 1.0))
    }

    /// A 256-pixel row: a square on x 100-131 in N moving 16 pixels right to 116-147 in N+1 over a still
    /// background; depth (larger near) 0.9 on the square, 0.1 behind.
    const W: f32 = 256.0;
    fn at(x: f32) -> f32 {
        (x * W).floor()
    }
    fn on_next(x: f32) -> bool {
        (116.0..148.0).contains(&at(x))
    }
    fn on_n(x: f32) -> bool {
        (100.0..132.0).contains(&at(x))
    }

    #[test]
    fn the_twin_finds_where_each_point_was() {
        let m = |x: f32| if on_next(x) { -16.0 / W } else { 0.0 };
        let n1 = |x: f32| if on_next(x) { 0.9 } else { 0.1 };
        let nn = |x: f32| if on_n(x) { 0.9 } else { 0.1 };
        let vn = |x: f32| if on_n(x) { 16.0 / W } else { 0.0 };
        let px = |x: f32| (x + 0.5) / W;
        // Halfway, the square is on 108-139: ahead of it covered, from where it was in N.
        let src = find_next(px(136.0), 0.5, W, &m, &n1, Some((&nn, &vn))).expect("lands");
        assert!(on_n(src) && (at(src) - 128.0).abs() <= 1.0, "136 at a half came from 128: {}", src * W);
        assert!(on_n(find_next(px(120.0), 0.5, W, &m, &n1, Some((&nn, &vn))).expect("lands")));
        // Behind it, revealed: N's square was there, so the background beside it.
        let r = find_next(px(104.0), 0.5, W, &m, &n1, Some((&nn, &vn))).expect_err("revealed");
        assert!(!on_n(r), "revealed 104 takes background, not the square: {}", r * W);
        // Without N's depth the revealed point cannot be told (the square smears there).
        assert!(on_n(find_next(px(104.0), 0.5, W, &m, &n1, None).expect("no depth test")));
        // The still background stays.
        let src = find_next(px(40.0), 0.5, W, &m, &n1, Some((&nn, &vn))).expect("lands");
        assert!((src * W - 40.5).abs() < 1e-3);
        // At a = 1 the slide is N+1: the square's left edge at 116 came from 100.
        let src = find_next(px(116.0), 1.0, W, &m, &n1, Some((&nn, &vn))).expect("lands");
        assert!((src * W - 100.5).abs() < 1e-3, "{}", src * W);
        // At a = 0 it is N.
        let src = find_next(px(110.0), 0.0, W, &m, &n1, Some((&nn, &vn))).expect("lands");
        assert!((src * W - 110.5).abs() < 1e-3, "{}", src * W);
        // (The square's left edge at a = 0 is found only from N's own motion turned back.)
        let src = find_next(px(100.0), 0.0, W, &m, &n1, Some((&nn, &vn))).expect("lands");
        assert!((src * W - 100.5).abs() < 1e-3, "{}", src * W);
    }

    /// Late (a = 1.5): carried on past N+1 along N+1's motion, the square's left edge at 124.
    #[test]
    fn the_twin_carries_on_past_the_next_frame() {
        let m = |x: f32| if on_next(x) { -16.0 / W } else { 0.0 };
        let n1 = |x: f32| if on_next(x) { 0.9 } else { 0.1 };
        let src = find_next((126.5) / W, 1.5, W, &m, &n1, None).expect("lands");
        assert!(on_n(src) && (src * W - 102.5).abs() < 1e-3, "{}", src * W);
    }

    // ---- On the card ----

    use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};

    /// Which slide the card test makes.
    #[derive(Clone, Copy)]
    enum Kind {
        /// Mode 0 with N+1's motion; `stash` gives N's depth test.
        Next { stash: bool },
        /// Mode 1, N's own motion.
        Gap,
    }

    /// On the host GPU: N a bright square (x 100 to 131, y 56 to 87) that moved 16 pixels right from N-1, over a
    /// still pattern, a red box of the HUD (x 200 to 219, y 10 to 19) in N's final picture and not its HUD-less
    /// one; N+1 the square 16 further right (x 116 to 147). The slide at `a`, as RGBA8 bytes.
    fn slide_on_card(kind: Kind, a: f32, game: u64) -> Option<Vec<u8>> {
        // (GDFG's stash ring is shared: a slot by the frame's number mod 4. Ours are 0 mod 4, one test at a
        // time; the gap frames' tests take 1 to 3. Another stash in our slot meanwhile: made again.)
        let _one = CARD_STASH.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(game % 4, 0);
        for attempt in 0..8u64 {
            let bytes = slide_once(kind, a, game + 4 * 1000 * attempt)?;
            if !bytes.is_empty() {
                return Some(bytes);
            }
        }
        panic!("N's stash taken every time");
    }

    fn slide_once(kind: Kind, a: f32, game: u64) -> Option<Vec<u8>> {
        let host = crate::host::host()?;
        let device = &host.device;
        let (w, h) = (256u32, 144u32);
        let square = |x: u32, y: u32, from: u32| (from..from + 32).contains(&x) && (56..88).contains(&y);
        let pattern = |x: u32, y: u32| ((x * 7 + y * 13) % 17) as u8 + 40;
        let picture = |hud: bool| -> Vec<u8> {
            let mut px = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h {
                for x in 0..w {
                    let red = hud && (200..220).contains(&x) && (10..20).contains(&y);
                    px.extend(if red {
                        [255, 0, 0, 255]
                    } else if square(x, y, 100) {
                        [230, 230, 230, 255]
                    } else {
                        let v = pattern(x, y);
                        [v, v, v, 255]
                    });
                }
            }
            px
        };
        let floats = |f: &dyn Fn(u32, u32) -> Vec<f32>| -> Vec<u8> {
            (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| f(x, y)).flat_map(f32::to_le_bytes).collect()
        };
        // (Where each pixel was, 16 to the left on the square, in shares of the picture: times the scale w, h
        // in pixels.)
        let motion_n = floats(&|x, y| if square(x, y, 100) { vec![-16.0 / w as f32, 0.0] } else { vec![0.0, 0.0] });
        let depth_n = floats(&|x, y| vec![if square(x, y, 100) { 0.9 } else { 0.1 }]);
        let motion_n1 = floats(&|x, y| if square(x, y, 116) { vec![-16.0 / w as f32, 0.0] } else { vec![0.0, 0.0] });
        let depth_n1 = floats(&|x, y| vec![if square(x, y, 116) { 0.9 } else { 0.1 }]);
        // SAFETY: plain creations; the list is waited for before reading.
        unsafe {
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).ok()?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).ok()?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).ok()?;
            let resource = |desc: D3D12_RESOURCE_DESC, kind: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES| -> Option<ID3D12Resource> {
                let mut made: Option<ID3D12Resource> = None;
                device
                    .CreateCommittedResource(&D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() }, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made)
                    .ok()?;
                made
            };
            let tex_desc = |format: DXGI_FORMAT, uav: bool| D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(w),
                Height: h,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: if uav { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
                ..Default::default()
            };
            let buf_desc = |bytes: u64| D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: bytes,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let placed = |r: &ID3D12Resource, format: DXGI_FORMAT, texel: u32| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(r),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: w, Height: h, Depth: 1, RowPitch: w * texel },
                    },
                },
            };
            let at = |r: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(r),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let mut held = Vec::new();
            let mut filled = |format: DXGI_FORMAT, texel: u32, bytes: &[u8], state: D3D12_RESOURCE_STATES| -> Option<ID3D12Resource> {
                let t = resource(tex_desc(format, false), D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COPY_DEST)?;
                let up = resource(buf_desc(bytes.len() as u64), D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ)?;
                let mut data = std::ptr::null_mut();
                up.Map(0, None, Some(&mut data)).ok()?;
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast::<u8>(), bytes.len());
                up.Unmap(0, None);
                list.CopyTextureRegion(&at(&t), 0, 0, 0, &placed(&up, format, texel), None);
                list.ResourceBarrier(&[crate::host::transition(&t, D3D12_RESOURCE_STATE_COPY_DEST, state)]);
                held.push(up);
                Some(t)
            };
            let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
            let common = D3D12_RESOURCE_STATE_COMMON;
            let fin = filled(DXGI_FORMAT_R8G8B8A8_UNORM, 4, &picture(true), common)?;
            let hudless = filled(DXGI_FORMAT_R8G8B8A8_UNORM, 4, &picture(false), common)?;
            let mv_n = filled(DXGI_FORMAT_R32G32_FLOAT, 8, &motion_n, read)?;
            let dp_n = filled(DXGI_FORMAT_R32_FLOAT, 4, &depth_n, read)?;
            let mv_n1 = filled(DXGI_FORMAT_R32G32_FLOAT, 8, &motion_n1, read)?;
            let dp_n1 = filled(DXGI_FORMAT_R32_FLOAT, 4, &depth_n1, read)?;
            let out = resource(tex_desc(DXGI_FORMAT_R8G8B8A8_UNORM, true), D3D12_HEAP_TYPE_DEFAULT, common)?;
            let back = resource(buf_desc(u64::from(w * h * 4)), D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST)?;
            let stashed = crate::gdfg::stash(&crate::gdfg::GameMotion {
                list: &list,
                frame: game,
                motion: (&mv_n, read),
                depth: (&dp_n, read),
                render: [w, h],
                grid: [w, h],
                scale: [w as f32, h as f32],
                inverted: true,
                reactive: None,
                transparency: None,
                camera: None,
            });
            assert!(stashed, "stashed");
            let next = crate::gdfg::mudvision::inputs::NextMotion {
                depth: dp_n1.clone(),
                motion: mv_n1.clone(),
                render: [w, h],
                scale: [1.0, 1.0], // (The texels are UV offsets already.)
                inverted: true,
                ready: crate::gdfg::mudvision::frame::Sent { queue: 0, value: 0 },
            };
            let made = crate::gdfg::with_stash(&list, game, |st| {
                let copy = || crate::gdfg::StashRead { tex: st.tex.clone(), share: st.share, near_larger: st.near_larger, log_depth: st.log_depth };
                let (mode, n_stash, next) = match kind {
                    Kind::Next { stash } => (MODE_NEXT, stash.then(copy), Some(&next)),
                    Kind::Gap => (MODE_GAP, Some(copy()), None),
                };
                let inputs = SlideInputs {
                    list: &list,
                    n_hudless: (&hudless, common),
                    n_final: (&fin, common),
                    n_stash,
                    next,
                    out: (&out, common),
                    a,
                    mode,
                    cam_override: None,
                    extra: Extra {
                        shadow: None,
                        surfaces: None,
                        reflect: None,
                        rot: None,
                        follow: None,
                        n_depth: None,
                        step: None,
                        next_stash: None,
                        back: None,
                        tiles: false,
                        two_cam: None,
                        steady2: None,
                    },
                };
                // (REFLECT off, as in every test: the slide pass asks for no layer, and nothing is counted.)
                assert!(reflect_layer(&inputs).is_none());
                record(&inputs)
            });
            let Some(made) = made else {
                // (N's stash taken by another test's since: an empty picture, made again.)
                return Some(Vec::new());
            };
            assert!(made, "a slide recorded");
            list.ResourceBarrier(&[crate::host::transition(&out, common, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            list.CopyTextureRegion(&placed(&back, DXGI_FORMAT_R8G8B8A8_UNORM, 4), 0, 0, 0, &at(&out), None);
            list.Close().ok()?;
            queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().ok()?)]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
            queue.Signal(&fence, 1).ok()?;
            let event = CreateEventW(None, false, false, None).ok()?;
            fence.SetEventOnCompletion(1, event).ok()?;
            WaitForSingleObject(event, INFINITE);
            let _ = windows::Win32::Foundation::CloseHandle(event);
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data)).ok()?;
            let bytes = std::slice::from_raw_parts(data.cast::<u8>(), (w * h * 4) as usize).to_vec();
            back.Unmap(0, None);
            drop((fin, hudless, mv_n, dp_n, mv_n1, dp_n1, out, held, next));
            Some(bytes)
        }
    }

    fn px(bytes: &[u8], x: u32, y: u32) -> [u8; 4] {
        let at = ((y * 256 + x) * 4) as usize;
        [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]
    }
    fn bright(p: [u8; 4]) -> bool {
        p[0] > 200 && p[1] > 200
    }
    fn bg(x: u32, y: u32) -> u8 {
        ((x * 7 + y * 13) % 17) as u8 + 40
    }

    /// Halfway to N+1 the square is on 108-139: ahead of it covered, behind it (revealed, N's depth says so)
    /// the background, never the square; the background and the HUD's box unmoved.
    #[test]
    fn a_slide_moves_the_scene_halfway_to_the_next_frame() {
        let Some(out) = slide_on_card(Kind::Next { stash: true }, 0.5, 910_000) else {
            return;
        };
        assert!(bright(px(&out, 136, 70)), "ahead of the square: covered {:?}", px(&out, 136, 70));
        assert!(bright(px(&out, 120, 70)), "inside it {:?}", px(&out, 120, 70));
        let p = px(&out, 103, 70);
        assert!((30..=70).contains(&p[0]), "behind it: background, not the square {p:?}");
        assert!(px(&out, 40, 30)[0].abs_diff(bg(40, 30)) <= 1, "the background unmoved {:?}", px(&out, 40, 30));
        for (x, y) in [(200, 10), (210, 15), (219, 19)] {
            assert_eq!(px(&out, x, y), [255, 0, 0, 255], "the HUD's box at {x},{y}");
        }
        // At a = 1, N+1: the square on 116-147.
        let Some(one) = slide_on_card(Kind::Next { stash: true }, 1.0, 910_004) else { return };
        assert!(bright(px(&one, 146, 70)) && bright(px(&one, 117, 70)) && !bright(px(&one, 112, 70)));
        // At a = 0, N itself: the square on 100-131.
        let Some(zero) = slide_on_card(Kind::Next { stash: true }, 0.0, 910_016) else { return };
        assert!(bright(px(&zero, 100, 70)) && bright(px(&zero, 131, 70)) && !bright(px(&zero, 133, 70)));
    }

    /// Slide 1's gap mode: N carried on half a frame along its own motion (as a gap frame).
    #[test]
    fn a_gap_slide_carries_n_on() {
        let Some(out) = slide_on_card(Kind::Gap, 0.5, 910_008) else {
            return;
        };
        assert!(bright(px(&out, 136, 70)), "ahead of the square: covered {:?}", px(&out, 136, 70));
        assert!(bright(px(&out, 120, 70)), "inside it {:?}", px(&out, 120, 70));
        assert!(!bright(px(&out, 103, 70)), "behind it: what N hid, background {:?}", px(&out, 103, 70));
        assert_eq!(px(&out, 210, 15), [255, 0, 0, 255]);
    }

    /// Without N's stash, mode 0 still makes a slide (no depth test, no masks).
    #[test]
    fn a_slide_without_the_stash() {
        let Some(out) = slide_on_card(Kind::Next { stash: false }, 0.5, 910_012) else {
            return;
        };
        assert!(bright(px(&out, 136, 70)));
        assert!(px(&out, 40, 30)[0].abs_diff(bg(40, 30)) <= 1);
    }
}
