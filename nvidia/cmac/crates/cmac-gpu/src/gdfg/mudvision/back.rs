//! Backward picture checks (`CMAC_AMD_MUDVISION_BACK`, 1 under the master; AMD only): GDFG's picture checks run
//! N-1 against N, once per real frame, into a small per-pixel mask both slide paths read (`back.hlsl`).
//!
//! GDFG's late artifact fixes compare its two real frames' pictures along the motion (`unlike`,
//! `gdfg.hlsl:298-314`; STATIC, `:948-976`), and its second picture is N+1's, which Mud-Vision never has. Run
//! backward they say whether N's own motion explains N's own colour: GDFG's `keep` (`gdfg.hlsl:1246-1252`) does
//! not run under Mud-Vision (`dlssfg.rs` only stashes for it), so this file keeps N's HUD-less picture itself, at the
//! stash's size, for N+1's checks. Plan #10 and fix history #5/#6/#7/#15 (`research/lookahead/`).
//!
//! Who reads the mask (its bits in `back.hlsl`):
//! - mode 0 (slide 2, `slide.hlsl`, t16, the steady2 word's bit [`S2_BACK`] in `stencil_mask`'s upper half): a
//!   STATIC point is N's own, unmoved (panels drawn into the HUD-less picture, the followed car's shadow); a
//!   landing on a GHOST texel is revealed (N's colour there moved with another surface: a mover's soft edge left
//!   with the road's motion), and the reveal search skips GHOST texels.
//! - slides 0-1 (`gapframe.rs` edge passes, T5, ext.w bit 512): a STATIC point N's own, unmoved.
//! - the follow field (`gapframe.rs` `follow_field`, T5, prm.y 1): an edge's vote counts as moved only where the
//!   jitter-proof change detector (SHADE) says the light there changed the right way; unchanged, still.
//!
//! Granularity: STATIC (and GHOST) are decided per stash texel (the render grid; the HUD-less picture read
//! bilinearly down to it) but held on the output picture: `mv_back_at` takes the stash texel that holds each output
//! pixel (no filter: the bits are R8_UINT). So the edge of a held panel steps by render texels: 2 x 2 output pixels
//! at a 2x upscale, 1 or 2 alternately at 1.5x; at most one render texel of the background beside a panel is held
//! with it, or of the panel left to slide [read in code; not seen on a flight yet]. Finer needs the mask at the
//! output size (a pass and its memory per frame), not done.
//!
//! Memory: one RGBA16F picture (N kept) and two R8_UINT masks (by frame, as the follow field's), all at the stash
//! texture's size: at a 2560 x 1440 render 29.5 + 7.4 MB [estimate: 8 + 2 x 1 bytes a texel], counted in
//! `memory::made` when made and taken off by `memory::freed` when a retired set is let go.
//!
//! The passes are built only by the warm-up ([`warm`]), never on the present path. The textures need the stash's
//! size, GDFG's, known only at the first slide and at each resize: they are made there (three plain creations, no
//! compile); a size whose textures failed is not tried again until a new size. With the switch off nothing is built,
//! made or bound, and every slide is as before byte for byte.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::s;

/// The shader, once with each entry's output (`MV_BACK_KEEP`).
const SOURCE: &str = include_str!("back.hlsl");

/// The mask's bits (`back.hlsl`'s `MV_BACK_*`).
pub(crate) mod bit {
    pub const STATIC: u32 = 1;
    pub const UNLIKE: u32 = 2;
    pub const GHOST: u32 = 4;
    pub const DARKER: u32 = 8;
    pub const LIGHTER: u32 = 16;
}

/// The steady2 word's BACK bit, in `MvConst.stencil_mask`'s upper half (the stencil classes are 8 bits; the root
/// signature has no word left: 62 constants and 2 tables are its 64).
pub(crate) const S2_BACK: u32 = 1 << 16;

/// The mask's format and the kept picture's.
pub(crate) const MASK_FORMAT: DXGI_FORMAT = DXGI_FORMAT_R8_UINT;
const KEPT_FORMAT: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;

/// Sets of descriptors (3 shader resources, 1 unordered access) used in turn; two a frame.
const SETS: u32 = 64;
const PER: u32 = 4;
const CONSTANTS: u32 = 8;
/// Frames a retired texture is kept past the frame it was let go at (as the follow field's).
const RETIRE_FRAMES: u64 = 8;

/// Whether the backward checks are on (`switches::Config::back`).
pub(crate) fn on() -> bool {
    super::switches::config().back
}

fn readable(format: DXGI_FORMAT) -> DXGI_FORMAT {
    match format {
        DXGI_FORMAT_R8G8B8A8_TYPELESS | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_B8G8R8A8_TYPELESS | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => DXGI_FORMAT_B8G8R8A8_UNORM,
        DXGI_FORMAT_R10G10B10A2_TYPELESS => DXGI_FORMAT_R10G10B10A2_UNORM,
        DXGI_FORMAT_R16G16B16A16_TYPELESS => DXGI_FORMAT_R16G16B16A16_FLOAT,
        f => f,
    }
}

/// The source of one entry (`keep` with `MV_BACK_KEEP` 1, `mask` with 0).
fn source_of(keep: bool) -> String {
    format!("#define MV_BACK_KEEP {}\n{SOURCE}", u8::from(keep))
}

struct Passes {
    device: ID3D12Device,
    root: ID3D12RootSignature,
    keep: ID3D12PipelineState,
    mask: ID3D12PipelineState,
    heap: ID3D12DescriptorHeap,
    step: u32,
    next: u32,
}

impl Passes {
    fn new(device: &ID3D12Device) -> windows::core::Result<Passes> {
        let mask_code = crate::host::compile(&source_of(false), s!("mask"), s!("cs_5_1"))?;
        let keep_code = crate::host::compile(&source_of(true), s!("keep"), s!("cs_5_1"))?;
        // SAFETY: the root signature is inside the shader (the same text for both); plain creations.
        unsafe {
            let root: ID3D12RootSignature = device.CreateRootSignature(0, &mask_code)?;
            let pipe = |code: &[u8]| {
                device.CreateComputePipelineState::<ID3D12PipelineState>(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                    ..Default::default()
                })
            };
            let (mask, keep) = (pipe(&mask_code)?, pipe(&keep_code)?);
            let heap: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: SETS * PER,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            Ok(Passes { device: device.clone(), root, keep, mask, heap, step, next: 0 })
        }
    }

    /// A texture of ours of `size` and `format`, open to unordered access, made in a shader's read.
    fn tex(&self, size: [u32; 2], format: DXGI_FORMAT) -> Option<ID3D12Resource> {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size[0]),
            Height: size[1],
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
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
        made
    }

    /// One pass: `srvs` t0-t2 and `out` u0 in the next set, the constants, one thread a texel of `used`.
    fn dispatch(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        pipe: &ID3D12PipelineState,
        srvs: [Option<(&ID3D12Resource, DXGI_FORMAT)>; 3],
        out: (&ID3D12Resource, DXGI_FORMAT),
        consts: [f32; CONSTANTS as usize],
        used: [u32; 2],
    ) {
        let at = self.next * PER;
        self.next = (self.next + 1) % SETS;
        // SAFETY: our heap; views of live resources (or null views); an open list with our heap set.
        unsafe {
            let cpu = self.heap.GetCPUDescriptorHandleForHeapStart();
            let gpu = self.heap.GetGPUDescriptorHandleForHeapStart();
            let cpu_at = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu.ptr + ((at + k) * self.step) as usize };
            for (k, srv) in srvs.iter().enumerate() {
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: srv.map_or(DXGI_FORMAT_R8G8B8A8_UNORM, |(_, f)| readable(f)),
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, PlaneSlice: 0, ResourceMinLODClamp: 0.0 },
                    },
                };
                self.device.CreateShaderResourceView(srv.map(|(r, _)| r), Some(&desc), cpu_at(k as u32));
            }
            let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: out.1,
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 } },
            };
            self.device.CreateUnorderedAccessView(out.0, None, Some(&desc), cpu_at(3));
            let table = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu.ptr + u64::from(at * self.step) };
            list.SetComputeRootSignature(&self.root);
            list.SetPipelineState(pipe);
            list.SetComputeRoot32BitConstants(0, CONSTANTS, consts.as_ptr().cast(), 0);
            list.SetComputeRootDescriptorTable(1, table);
            list.SetComputeRootDescriptorTable(2, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: table.ptr + u64::from(3 * self.step) });
            list.Dispatch(used[0].div_ceil(8), used[1].div_ceil(8), 1);
        }
    }
}

/// The textures for a stash texture of `size`: N kept (for N+1) and the masks by frame.
struct Tex {
    size: [u32; 2],
    kept: ID3D12Resource,
    mask: [ID3D12Resource; 2],
}

/// The bytes of one [`Tex`] set at a stash texture of `size` (pure): N kept (8 a texel) and two masks (1 each), as
/// counted by `memory::made` and taken off by `memory::freed`.
fn tex_bytes(size: [u32; 2]) -> u64 {
    u64::from(size[0]) * u64::from(size[1]) * (8 + 2)
}

/// Whether a set for a stash texture of `size` is made now (pure): none held at that size, and no failure at that
/// size already (a failed size is tried again only after a new size).
fn make_now(held: Option<[u32; 2]>, failed: Option<[u32; 2]>, size: [u32; 2]) -> bool {
    held != Some(size) && failed != Some(size)
}

/// A mask's key: its frame and the stash's used part it was made at.
type Key = (u64, [u32; 2]);

struct Back {
    passes: Passes,
    tex: Option<Tex>,
    retired: Vec<(Tex, u64)>,
    /// Made in the slide being recorded, not yet known to be sent ([`settle`]).
    pending: Option<Key>,
    /// The last mask in a list that was sent (the kept picture is that frame's).
    sent: Option<Key>,
    /// `sent` before the last settle, while its list may still fail to go ([`unsent`]).
    undo: Option<Option<Key>>,
    /// The frame (and used part) whose keep pass was last recorded: what `kept` holds once that list runs. Set at the
    /// recording, not the settle, because a slide that fails can still leave its list running (the inline
    /// present-queue path, `Unsent::Unsignalled`) with `sent` one frame behind; see [`had_last`].
    kept_for: Option<Key>,
    /// The stash size whose textures could not be made: not tried again until the size changes ([`make_now`]).
    failed: Option<[u32; 2]>,
}

// SAFETY: D3D12 objects are free-threaded; used under `BACK`'s lock.
unsafe impl Send for Back {}

static BACK: Mutex<Option<Result<Back, ()>>> = Mutex::new(None);

/// Masks made, and slides that read one (N+1's, the gap path's), since the start (1012 aux [`super::present`]'s
/// BACK line).
static MASKS: AtomicU64 = AtomicU64::new(0);
static NEXT_SLIDES: AtomicU64 = AtomicU64::new(0);
static GAP_SLIDES: AtomicU64 = AtomicU64::new(0);

/// (masks made, N+1 slides that read one, gap slides that read one).
pub(crate) fn counts() -> [u64; 3] {
    [MASKS.load(Relaxed), NEXT_SLIDES.load(Relaxed), GAP_SLIDES.load(Relaxed)]
}
/// A slide along N+1's motion (true) or along N's own (false) was made with the mask bound.
pub(crate) fn count_slide(next: bool) {
    if next { &NEXT_SLIDES } else { &GAP_SLIDES }.fetch_add(1, Relaxed);
}

/// The state after one settle (pure; tested): as `gapframe`'s follow field.
fn settled(pending: Option<Key>, sent: Option<Key>, made: bool) -> (Option<Key>, Option<Key>, Option<Option<Key>>) {
    match (made, pending) {
        (true, Some(k)) => (None, Some(k), Some(sent)),
        _ => (None, sent, None),
    }
}

/// Whether frame `n`'s mask may read the kept picture as N-1's (pure; tested): N-1's mask sent at `used`, and the
/// last keep recorded N-1's. A failed slide whose list still ran leaves `sent` at N-1 but `kept` at N; reading N as
/// N-1 would pass every moving texel as STATIC.
fn had_last(n: u64, used: [u32; 2], sent: Option<Key>, kept_for: Option<Key>) -> bool {
    n.checked_sub(1).is_some_and(|l| sent == Some((l, used)) && kept_for == Some((l, used)))
}

/// Builds the passes on the caller's thread (the warm-up's), outside the lock; true once built. Off: nothing.
pub(crate) fn warm(device: &ID3D12Device) -> bool {
    if !on() {
        return true;
    }
    if let Some(done) = BACK.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return done.is_ok();
    }
    let made = Passes::new(device)
        .map(|passes| Back { passes, tex: None, retired: Vec::new(), pending: None, sent: None, undo: None, kept_for: None, failed: None })
        .map_err(|e| tracing::warn!(error = %e, "mud-vision: the backward checks did not build; the slides go without them"));
    BACK.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(made).is_ok()
}

/// Frame `n`'s mask, made on `list` once per frame (the first slide of `n` whose list is sent; its later slides
/// read the same) from N's stash (readable: inside `with_stash`) and N's HUD-less picture in `hudless.1` (moved to a
/// shader's read and back), then N kept for N+1. Left in a shader's read. Sets our descriptor heap on `list` when it
/// records (the caller's pass sets its own after). None: off, not warmed, or no textures (the slide goes without).
pub(crate) fn mask_for(
    list: &ID3D12GraphicsCommandList,
    stash: &crate::gdfg::StashRead,
    hudless: (&ID3D12Resource, D3D12_RESOURCE_STATES),
    n: u64,
) -> Option<ID3D12Resource> {
    const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    const UAV: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    if !on() {
        return None;
    }
    let mut slot = BACK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(Ok(b)) = slot.as_mut() else { return None };
    // SAFETY: live resources' descriptions.
    let (sd, hd) = unsafe { (stash.tex.GetDesc(), hudless.0.GetDesc()) };
    let size = [sd.Width as u32, sd.Height];
    let used = [
        ((stash.share[0] * size[0] as f32).round() as u32).clamp(1, size[0]),
        ((stash.share[1] * size[1] as f32).round() as u32).clamp(1, size[1]),
    ];
    b.retired.retain(|(t, at)| {
        let keep = n < at.saturating_add(RETIRE_FRAMES);
        if !keep {
            super::memory::freed(tex_bytes(t.size));
        }
        keep
    });
    // (The stash's size is GDFG's, known only at the first slide and at each resize, so the set is made here, counted
    // in the memory book; a size whose set failed is not tried every frame, only again after a new size.)
    let held = b.tex.as_ref().map(|t| t.size);
    if held != Some(size) {
        if !make_now(held, b.failed, size) {
            return None;
        }
        let p = &b.passes;
        let made = (|| Some(Tex { size, kept: p.tex(size, KEPT_FORMAT)?, mask: [p.tex(size, MASK_FORMAT)?, p.tex(size, MASK_FORMAT)?] }))();
        let Some(made) = made else {
            b.failed = Some(size);
            tracing::warn!(width = size[0], height = size[1], "mud-vision: the backward checks' textures were not made; the slides go without them until a new size");
            return None;
        };
        b.failed = None;
        super::memory::made(tex_bytes(size));
        if let Some(old) = b.tex.replace(made) {
            b.retired.push((old, n));
        }
        (b.pending, b.sent, b.undo, b.kept_for) = (None, None, None, None);
    }
    let key = (n, used);
    let slot_k = (n % 2) as usize;
    let t = b.tex.as_ref()?;
    let (kept, out) = (t.kept.clone(), t.mask[slot_k].clone());
    if b.sent == Some(key) || b.pending == Some(key) {
        return Some(out);
    }
    let had = had_last(n, used, b.sent, b.kept_for);
    let tr = crate::host::transition;
    let moved = hudless.1.0 & READ.0 != READ.0;
    let p = &mut b.passes;
    let consts = [used[0] as f32, used[1] as f32, size[0] as f32, size[1] as f32, if had { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0];
    // SAFETY: an open list; our heap; textures of ours moved between their rest state and back, the picture to a
    // shader's read and back.
    unsafe {
        list.SetDescriptorHeaps(&[Some(p.heap.clone())]);
        let mut before = vec![tr(&out, READ, UAV)];
        if moved {
            before.push(tr(hudless.0, hudless.1, READ));
        }
        list.ResourceBarrier(&before);
    }
    let stash_in = Some((&stash.tex, DXGI_FORMAT_R16G16B16A16_FLOAT));
    let pic = Some((hudless.0, hd.Format));
    let mask_pipe = p.mask.clone();
    p.dispatch(list, &mask_pipe, [stash_in, pic, Some((&kept, KEPT_FORMAT))], (&out, MASK_FORMAT), consts, used);
    // SAFETY: as above; the mask written then read, N-1's picture read then overwritten by N's.
    unsafe { list.ResourceBarrier(&[tr(&out, UAV, READ), tr(&kept, READ, UAV)]) };
    let keep_pipe = p.keep.clone();
    p.dispatch(list, &keep_pipe, [None, pic, None], (&kept, KEPT_FORMAT), consts, used);
    b.kept_for = Some(key);
    // SAFETY: as above.
    unsafe {
        let mut after = vec![tr(&kept, UAV, READ)];
        if moved {
            after.push(tr(hudless.0, READ, hudless.1));
        }
        list.ResourceBarrier(&after);
    }
    b.pending = Some(key);
    b.undo = None;
    MASKS.fetch_add(1, Relaxed);
    Some(out)
}

/// After a slide was recorded (`present::record_slide`, both paths): `made` true, the mask it made (if any) and N
/// kept are taken as sent; false, forgotten (the next slide makes them again).
pub(crate) fn settle(made: bool) {
    let mut slot = BACK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(Ok(b)) = slot.as_mut() {
        (b.pending, b.sent, b.undo) = settled(b.pending, b.sent, made);
    }
}

/// The list of the slide just settled was not sent after all.
pub(crate) fn unsent() {
    let mut slot = BACK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(Ok(b)) = slot.as_mut()
        && let Some(before) = b.undo.take()
    {
        b.sent = before;
    }
}

#[cfg(test)]
pub(crate) mod twin {
    //! `back.hlsl`'s mask in f32 on the CPU, line for line, on the mode-0 twin's pictures (`super::super::twin::Img`):
    //! `stash` the used part (xy motion N-1 to N in shares), `n` N's HUD-less picture, `kept` N-1's at the stash's
    //! size (made by [`keep`]). The bits in channel 0 as a number.
    use crate::gdfg::mudvision::twin::Img;

    const STATIC_ABOVE: f32 = 0.12;
    const UNLIKE: f32 = 0.35;
    const REACH: i32 = 2;
    const SHADE: f32 = 0.08;

    fn maxc(v: [f32; 3]) -> f32 {
        v[0].max(v[1]).max(v[2])
    }
    fn lum(c: [f32; 4]) -> f32 {
        0.2126 * c[0].max(0.0) + 0.7152 * c[1].max(0.0) + 0.0722 * c[2].max(0.0)
    }
    fn rgb(c: [f32; 4]) -> [f32; 3] {
        [c[0].max(0.0), c[1].max(0.0), c[2].max(0.0)]
    }
    fn diff(a: [f32; 3], b: [f32; 3]) -> f32 {
        maxc([(a[0] - b[0]).abs(), (a[1] - b[1]).abs(), (a[2] - b[2]).abs()]) / (maxc([0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1]), 0.5 * (a[2] + b[2])]) + 0.05)
    }

    /// `keep`: N at each stash texel's centre (bilinear over the used part).
    pub(crate) fn keep(n: &Img, used: [u32; 2]) -> Img {
        Img::new(used[0], used[1], |x, y| {
            let c = n.sample([(x as f32 + 0.5) / used[0] as f32, (y as f32 + 0.5) / used[1] as f32]);
            [c[0].max(0.0), c[1].max(0.0), c[2].max(0.0), 1.0]
        })
    }

    /// `mask`: the bits of every texel of the used part (`kept` None: had 0, all 0).
    pub(crate) fn mask(stash: &Img, n: &Img, kept: Option<&Img>) -> Img {
        let used = [stash.w as f32, stash.h as f32];
        let m = [stash.w as i32 - 1, stash.h as i32 - 1];
        let na = |q: [f32; 2]| rgb(n.sample([q[0] / used[0], q[1] / used[1]]));
        Img::new(stash.w, stash.h, |x, y| {
            let Some(k) = kept else { return [0.0; 4] };
            let ka = |q: [f32; 2]| rgb(k.sample([q[0].clamp(0.5, used[0] - 0.5) / used[0], q[1].clamp(0.5, used[1] - 0.5) / used[1]]));
            let inside = |q: [f32; 2]| q[0] >= 0.0 && q[1] >= 0.0 && q[0] <= used[0] && q[1] <= used[1];
            let st = stash.at(x, y);
            let v = [st[0] * used[0], st[1] * used[1]];
            let pc = [x as f32 + 0.5, y as f32 + 0.5];
            let pb = [pc[0] - v[0], pc[1] - v[1]];
            if !v.iter().all(|c| c.is_finite()) || !inside(pb) {
                return [0.0; 4];
            }
            let o = [[0.0f32, 0.0], [1.0, 0.0], [-1.0, 0.0], [0.0, 1.0], [0.0, -1.0]];
            let add = |a: [f32; 2], d: [f32; 2]| [a[0] + d[0], a[1] + d[1]];
            let unlike = |pc: [f32; 2], pb: [f32; 2]| o.iter().map(|&d| diff(ka(add(pb, d)), na(add(pc, d)))).sum::<f32>() * 0.2;
            let (mut es, mut em, mut ea) = (0.0f32, 0.0f32, 0.0f32);
            for d in o {
                let cs = na(add(pc, d));
                es = es.max(diff(cs, ka(add(pc, d))));
                let m = diff(cs, ka(add(pb, d)));
                em = em.max(m);
                ea += 0.2 * m;
            }
            let mut bits = 0u32;
            if em > STATIC_ABOVE && es < (0.5 * em).min(STATIC_ABOVE) && ea > STATIC_ABOVE {
                bits |= super::bit::STATIC;
            } else if unlike(pc, pb) > UNLIKE {
                bits |= super::bit::UNLIKE;
                let len = |a: [f32; 2]| (a[0] * a[0] + a[1] * a[1]).sqrt();
                let same = |a: [f32; 2], b: [f32; 2]| len([a[0] - b[0], a[1] - b[1]]) <= 2.0 + 0.3 * len(a).max(len(b));
                let ghost = (-1..=1).flat_map(|j| (-1..=1).map(move |i| (i, j))).filter(|&(i, j)| (i, j) != (0, 0)).any(|(i, j)| {
                    let s2 = stash.load([(x as i32 + i * REACH).clamp(0, m[0]), (y as i32 + j * REACH).clamp(0, m[1])]);
                    let v2 = [s2[0] * used[0], s2[1] * used[1]];
                    let p2 = [pc[0] - v2[0], pc[1] - v2[1]];
                    !same(v, v2) && inside(p2) && unlike(pc, p2) <= UNLIKE
                });
                if ghost {
                    bits |= super::bit::GHOST;
                }
            }
            let l = lum(n.sample([pc[0] / used[0], pc[1] / used[1]]));
            let b = [(pb[0].floor() as i32).clamp(0, m[0]), (pb[1].floor() as i32).clamp(0, m[1])];
            let (mut lo, mut hi) = (f32::MAX, 0.0f32);
            for j in -1..=1 {
                for i in -1..=1 {
                    let lk = lum(k.load([(b[0] + i).clamp(0, m[0]), (b[1] + j).clamp(0, m[1])]));
                    lo = lo.min(lk);
                    hi = hi.max(lk);
                }
            }
            if l < lo * (1.0 - SHADE) - 1e-4 {
                bits |= super::bit::DARKER;
            } else if l > hi * (1.0 + SHADE) + 1e-4 {
                bits |= super::bit::LIGHTER;
            }
            [bits as f32, 0.0, 0.0, 1.0]
        })
    }

    /// The mask's bits at texel (x, y).
    pub(crate) fn bits(mask: &Img, x: u32, y: u32) -> u32 {
        mask.at(x, y)[0] as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_entries_compile() {
        for (keep, entry) in [(false, s!("mask")), (true, s!("keep"))] {
            let code = crate::host::compile(&source_of(keep), entry, s!("cs_5_1")).expect("back shader");
            assert!(!code.is_empty());
        }
    }

    #[test]
    fn the_bits_match_the_shaders() {
        let src = include_str!("back.hlsl");
        for (name, v) in [("MV_BACK_STATIC", bit::STATIC), ("MV_BACK_UNLIKE_BIT", bit::UNLIKE), ("MV_BACK_GHOST", bit::GHOST), ("MV_BACK_DARKER", bit::DARKER), ("MV_BACK_LIGHTER", bit::LIGHTER)] {
            assert!(src.contains(&format!("#define {name} {v}u")), "{name}");
        }
        assert!(include_str!("slide.hlsl").contains("#define MV_S2_BACK (1u << 16)") && S2_BACK == 1 << 16);
        // (The stencil classes the slides test are 8 bits: the steady2 word never meets them.)
        assert_eq!(S2_BACK & 0xFF, 0);
    }

    // ---- Made scenes through the mode-0 twin (`twin.rs`, line for line `slide.hlsl`) with the mask of
    // [`twin::mask`]: the picture 96 x 24, the render grid 48 x 12 (2x), every STEADY part on (the default), N's own
    // depth not held. Each test counts the wrong pixels on 50443946's slide (no mask) and with BACK.

    use crate::gdfg::mudvision::twin::{Consts, Img, Inputs, flag};

    const W: u32 = 96;
    const H: u32 = 24;
    const RW: u32 = 48;
    const RH: u32 = 12;
    const FLAGS: u32 = flag::INVERTED | flag::STASH | flag::STASH_NEAR | crate::gdfg::mudvision::steady::flag::ALL;

    /// A scene: pictures at any time, N's stash and N+1's motion and depth at the render size.
    struct Scene {
        pic: Box<dyn Fn(f32, f32, f32) -> f32>,
        stash: Img,
        motion: Img,
        depth: Img,
    }

    impl Scene {
        fn picture(&self, t: f32) -> Img {
            Img::new(W, H, |x, y| {
                let v = (self.pic)(x as f32 + 0.5, y as f32 + 0.5, t);
                [v, v, v, 1.0]
            })
        }
        fn mask(&self) -> Img {
            twin::mask(&self.stash, &self.picture(0.0), Some(&twin::keep(&self.picture(-1.0), [RW, RH])))
        }
        /// The slide at a: without the mask (the base) or with it.
        fn slide(&self, a: f32, back: bool) -> Img {
            let n = self.picture(0.0);
            let mask = self.mask();
            let mut c = Consts::plain([W, H], a, 0, FLAGS);
            c.render_size = [RW as f32, RH as f32];
            c.motion_scale = [1.0 / RW as f32, 1.0 / RH as f32];
            if back {
                c.steady2 |= S2_BACK;
            }
            let i = Inputs {
                n: &n,
                fin: &n,
                stash: Some(&self.stash),
                next_motion: Some(&self.motion),
                next_depth: Some(&self.depth),
                back: back.then_some(&mask),
                c,
                ..Default::default()
            };
            i.slide()
        }
        /// Pixels of `got` off the truth at a by more than `tol` inside x xs, y ys (picture pixels).
        fn wrong(&self, got: &Img, a: f32, xs: std::ops::Range<u32>, ys: std::ops::Range<u32>, tol: f32) -> usize {
            let truth = self.picture(a);
            ys.flat_map(|y| xs.clone().map(move |x| (x, y))).filter(|&(x, y)| (got.at(x, y)[0] - truth.at(x, y)[0]).abs() > tol).count()
        }
    }

    /// The road texture at world pixel u (6 render texels a period: a 3-texel step is half of one).
    fn road(u: f32) -> f32 {
        0.45 + 0.25 * (0.5 * u).sin()
    }

    /// The view panning: the road streams right 3 render texels (6 pixels) a frame, all one surface.
    fn pan(pic: Box<dyn Fn(f32, f32, f32) -> f32>, stash: impl Fn(u32, u32) -> [f32; 4], next: impl Fn(u32, u32) -> (f32, f32)) -> Scene {
        Scene {
            pic,
            stash: Img::new(RW, RH, stash),
            motion: Img::new(RW, RH, |x, y| [next(x, y).0, 0.0, 0.0, 0.0]),
            depth: Img::new(RW, RH, |x, y| [next(x, y).1, 0.0, 0.0, 0.0]),
        }
    }

    /// A minimap drawn into the HUD-less picture (pixels 16-40 x 4-20, its own texture, fixed on the screen) over
    /// the panning road: the motion pass gave it the road's motion. GDFG's STATIC run N-1 against N holds it.
    fn panel() -> Scene {
        let on = |x: f32, y: f32| (16.0..40.0).contains(&x) && (4.0..20.0).contains(&y);
        let pic = move |x: f32, y: f32, t: f32| if on(x, y) { 0.8 + 0.12 * (0.5 * x + 0.3 * y).sin() } else { road(x - 6.0 * t) };
        pan(Box::new(pic), |_, _| [3.0 / RW as f32, 0.0, 0.2, 0.0], |_, _| (-3.0, 0.2))
    }

    #[test]
    fn a_panel_in_the_hudless_picture_stays_put() {
        let s = panel();
        let mask = s.mask();
        // (STATIC inside the panel, a texel in from its sides; nothing on the road.)
        let inner = (9..19).flat_map(|x| (3..9).map(move |y| (x, y)));
        assert!(inner.clone().all(|(x, y)| twin::bits(&mask, x, y) & bit::STATIC != 0), "the panel is screen-fixed");
        assert!((24..RW).flat_map(|x| (0..RH).map(move |y| (x, y))).all(|(x, y)| twin::bits(&mask, x, y) & (bit::STATIC | bit::GHOST) == 0), "the road moves");
        for a in [0.25f32, 0.5, 0.75] {
            let (before, after) = (s.slide(a, false), s.slide(a, true));
            let (wb, wa) = (s.wrong(&before, a, 20..36, 8..16, 0.05), s.wrong(&after, a, 20..36, 8..16, 0.05));
            eprintln!("panel a {a}: wrong panel pixels {wb} -> {wa} of 128");
            assert!(wb >= 64, "a {a}: the base moves the panel with the road ({wb})");
            assert_eq!(wa, 0, "a {a}: the panel held");
            // (The road away from the panel as before, bit for bit.)
            let bits = |img: &Img| (52..W).flat_map(|x| (0..H).map(move |y| img.at(x, y).map(f32::to_bits))).collect::<Vec<_>>();
            assert!(bits(&before) == bits(&after), "a {a}: the road beside it");
        }
    }

    /// A chase camera: the player's car still on the picture (pixels 40-56, nearer, its stash dilated 3 x 3), the
    /// road streaming right under it, and the car's shadow still on the picture beside it (pixels 60-76, 0.35 of the
    /// road's light; the road's texture faint, as asphalt). The motion pass gives the shadow the road's motion: the
    /// slides carried its ends with the road (the shadow "flicking back and forward" at the real frames).
    fn chased_shadow() -> Scene {
        let asphalt = |u: f32| 0.5 + 0.03 * (0.5 * u).sin();
        let pic = move |x: f32, _: f32, t: f32| {
            if (40.0..56.0).contains(&x) {
                0.9
            } else if (60.0..76.0).contains(&x) {
                0.35 * asphalt(x - 6.0 * t)
            } else {
                asphalt(x - 6.0 * t)
            }
        };
        let car = |tx: i32| (20..28).contains(&tx);
        let stash = move |x: u32, _: u32| {
            if (x as i32 - 1..=x as i32 + 1).any(car) { [0.0, 0.0, 0.5, 0.0] } else { [3.0 / RW as f32, 0.0, 0.2, 0.0] }
        };
        let next = move |x: u32, _: u32| if car(x as i32) { (0.0, 0.5) } else { (-3.0, 0.2) };
        pan(Box::new(pic), stash, next)
    }

    #[test]
    fn a_chased_cars_shadow_stays_with_the_car() {
        let s = chased_shadow();
        for a in [0.25f32, 0.5, 0.75] {
            let (before, after) = (s.slide(a, false), s.slide(a, true));
            // (The shadow and 6 pixels round it, the car's side away.)
            let (wb, wa) = (s.wrong(&before, a, 58..82, 0..H, 0.08), s.wrong(&after, a, 58..82, 0..H, 0.08));
            eprintln!("chased shadow a {a}: wrong pixels round the shadow {wb} -> {wa}");
            assert!(wb >= 48, "a {a}: the base carries the shadow's ends with the road ({wb})");
            assert!(wa * 4 <= wb, "a {a}: the shadow held ({wb} -> {wa})");
            // (The car itself as before.)
            assert!((0..H).all(|y| (42..54).all(|x| after.at(x, y)[0] > 0.85)), "a {a}: the car");
        }
    }

    /// A car driving right past a still camera, 6 render texels a frame, its soft trailing edge (the upscaled
    /// picture's, 6 pixels of blend) wider than the stash's dilation: those pixels carry the road's motion (none), so
    /// slide 2 left them on the road where N had them (a ghost of the car's rear edge). GDFG's candidate swap run
    /// N-1 against N finds the car's motion explains them (GHOST): they are revealed (the road around).
    fn soft_car() -> Scene {
        let ground = |u: f32| 0.25 + 0.1 * (0.5 * u).sin();
        let x0 = |t: f32| 40.0 + 12.0 * t;
        let pic = move |x: f32, _: f32, t: f32| {
            let l = x0(t);
            if (l..l + 24.0).contains(&x) {
                0.9
            } else if (l - 6.0..l).contains(&x) {
                let k = (x - (l - 6.0)) / 6.0;
                ground(x) + (0.9 - ground(x)) * k
            } else {
                ground(x)
            }
        };
        let car_at = move |tx: i32, t: f32| (x0(t)..x0(t) + 24.0).contains(&(2.0 * tx as f32 + 1.0));
        let stash = move |x: u32, _: u32| {
            if (x as i32 - 1..=x as i32 + 1).any(|t| car_at(t, 0.0)) { [6.0 / RW as f32, 0.0, 0.5, 0.0] } else { [0.0, 0.0, 0.2, 0.0] }
        };
        let next = move |x: u32, _: u32| if car_at(x as i32, 1.0) { (-6.0, 0.5) } else { (0.0, 0.2) };
        pan(Box::new(pic), stash, next)
    }

    #[test]
    fn a_cars_soft_rear_edge_leaves_no_ghost() {
        let s = soft_car();
        let mask = s.mask();
        assert!((0..RH).all(|y| twin::bits(&mask, 17, y) & bit::GHOST != 0), "the soft edge's texels move with the car");
        for a in [0.25f32, 0.5, 0.75] {
            let truth = s.picture(a);
            // (Left of the moved soft edge, from where N's soft edge began: road in the truth.)
            let to = (40.0 + 12.0 * a - 6.0) as u32;
            let ghost = |img: &Img| (32..to).flat_map(|x| (0..H).map(move |y| (x, y))).filter(|&(x, y)| img.at(x, y)[0] > truth.at(x, y)[0] + 0.15).count();
            let (before, after) = (s.slide(a, false), s.slide(a, true));
            eprintln!("soft car a {a}: ghost pixels {} -> {}", ghost(&before), ghost(&after));
            assert!(ghost(&before) >= 2 * H as usize, "a {a}: the base leaves the soft edge behind ({})", ghost(&before));
            assert_eq!(ghost(&after), 0, "a {a}: no ghost");
            // (The car's body as before: carried on.)
            let body = (40.0 + 12.0 * a).ceil() as u32 + 2;
            assert!((0..H).all(|y| (body..body + 18).all(|x| after.at(x, y)[0] > 0.85)), "a {a}: the car's body");
        }
    }

    /// Nothing moved between N-1 and N, or everything moved as its motion says: no bit but SHADE's (none here),
    /// and the slide as before, bit for bit.
    #[test]
    fn a_plain_pan_and_a_still_view_are_as_before() {
        let still = pan(Box::new(|x: f32, _: f32, _: f32| road(x)), |_, _| [0.0, 0.0, 0.2, 0.0], |_, _| (0.0, 0.2));
        let moving = pan(Box::new(|x: f32, _: f32, t: f32| road(x - 6.0 * t)), |_, _| [3.0 / RW as f32, 0.0, 0.2, 0.0], |_, _| (-3.0, 0.2));
        for (name, s) in [("still", still), ("pan", moving)] {
            let mask = s.mask();
            // (The last column's cross reads the clamped edge: only texels a step in are asked.)
            assert!((1..RW - 4).flat_map(|x| (1..RH - 1).map(move |y| (x, y))).all(|(x, y)| twin::bits(&mask, x, y) == 0), "{name}: no bit");
            for a in [0.25f32, 0.5, 0.75] {
                let bits = |img: &Img| img.px.iter().map(|p| p.map(f32::to_bits)).collect::<Vec<_>>();
                assert!(bits(&s.slide(a, false)) == bits(&s.slide(a, true)), "{name} a {a}");
            }
        }
    }

    /// Without N-1's picture kept (the first frame, a new size) the mask is 0 everywhere.
    #[test]
    fn no_last_picture_no_bits() {
        let s = panel();
        let m = twin::mask(&s.stash, &s.picture(0.0), None);
        assert!(m.px.iter().all(|p| p[0] == 0.0));
    }

    /// A failed set is not tried again at the same size (no creation every frame), only after a new size.
    #[test]
    fn a_failed_size_waits_for_a_new_size() {
        let (a, b) = ([1280, 720], [1920, 1080]);
        assert!(make_now(None, None, a));
        assert!(!make_now(Some(a), None, a));
        assert!(!make_now(None, Some(a), a), "failed at this size: not again");
        assert!(make_now(None, Some(a), b), "a new size: tried again");
        assert!(!make_now(Some(a), Some(b), a), "held at this size: nothing made");
        assert_eq!(tex_bytes([2560, 1440]), 2560 * 1440 * 10);
    }

    #[test]
    fn the_mask_counts_only_once_sent() {
        let (k7, k8) = ((7, [100, 50]), (8, [100, 50]));
        assert_eq!(settled(Some(k8), Some(k7), true), (None, Some(k8), Some(Some(k7))));
        assert_eq!(settled(Some(k8), Some(k7), false), (None, Some(k7), None));
        assert_eq!(settled(None, Some(k7), true), (None, Some(k7), None));
    }

    /// A slide of 8 failed but its list ran (keep recorded 8, `sent` still 7): the next slide of 8 must not read 8 as 7.
    #[test]
    fn a_failed_slide_whose_list_ran_reads_no_last_picture() {
        let u = [100, 50];
        assert!(had_last(8, u, Some((7, u)), Some((7, u))));
        assert!(!had_last(8, u, Some((7, u)), Some((8, u))));
        assert!(!had_last(8, u, Some((7, u)), None));
        assert!(!had_last(8, u, Some((7, [99, 50])), Some((7, [99, 50]))));
        assert!(!had_last(0, u, None, None));
    }
}
