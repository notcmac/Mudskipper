//! M3 shadows, the screen mask (`CMAC_AMD_MUDVISION_SHADOW_MASK`, PLAN.md M3, L23 note 5): the title's own
//! screen-space sun shadow mask of N and N+1, copied, so the slide's shadow step can take each frame's lit share
//! from it (`shadow.hlsl`, flags bit 2) instead of looking the world point up in the first sun cascade.
//!
//! # Source (2026-12-29, read in code and in the on-disk research; no capture taken)
//!
//! - The screen mask is written in phase 1 (lighting) by `CS_GenerateShadowMasks_Checkerboard_NoHair`
//!   (5cf00dc39042edaf), one dispatch every frame over the whole render picture (278 × 156 groups of 4 × 8)
//!   [measured, research `cut-plan/map/M10-targets.md`]; its siblings `CS_GenerateShadowMasks` (bc76c37f9fa3672b)
//!   and `_Raytraced` (12b0005a30bc18a9) are the same program without the checkerboard and with traced rays
//!   [read in code, `cmac-shader` by-hash tables]. `CS_GenerateShadowMasks_HairOnly` runs in the same 2-command
//!   group (so the same list) and is not needed to find the target. The tiled cascade programs
//!   (`CS_ShadowRenderTiledCascades*`) are indirect, per tile, and feed the mask: not taken.
//! - [`PROGRAMS`] are those hashes; the dispatch path hands [`at_dispatch`] the textures the program writes
//!   (its unordered-access views), and [`pick`] takes the largest plain 2D one as the mask [estimate: one
//!   capture with resource ids would confirm the slot]. Its first channel is read as the lit share (1 lit,
//!   0 shadowed) [estimate: the channel layout is unknown].
//! - **It is final late:** phase 1 ends at about 12.6-14.9 ms of a 20.9 ms frame (`motion-timing.md` §5), and
//!   most slides of N are recorded before N+1 gets there. So the mask is only used where N+1's copy has
//!   *already finished* on the card when the slide is recorded (a CPU read of the fence, no wait added:
//!   [`masks_for`]); otherwise the slide uses the cascades as before. 1012's `mask_in_time` counts the uses.
//!
//! # Hooks (other owners' files; the exact lines are in the lane's report)
//!
//! - `draw.rs` `Draw::dispatch`: while [`wanted`] and [`is_mask_program`], [`at_dispatch`] with the list and
//!   the program's written textures. Until that line is in, nothing is ever seen: the switch logs once
//!   ([`cascade_frame`]) and does nothing.
//! - `host.rs` submit: [`mask_end`] over the submission's lists; after that list our list from [`record_copy`],
//!   a fence group behind it, and [`copied`] with its value (as the cascades' copy).
//! - `slide.rs`: bind `Maps::mask` as t14 (N+1) and t15 (N) and set flags bit 2 when it is Some.
//!
//! Off (the default, and always on another card): [`wanted`] is false; nothing is stored, made or counted.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATES, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::*;

use super::super::frame::{FrameId, Sent};

/// The programs that write the screen shadow mask (see the module notes).
pub(crate) const PROGRAMS: [u64; 3] = [0x5cf0_0dc3_9042_edaf, 0xbc76_c37f_9fa3_672b, 0x12b0_005a_30bc_18a9];
/// Ring slots of our copies (as the cascades': N's and N+1's read while N+2's are copied).
const SLOTS: usize = 3;
/// Copy sets made in a run (one per size and format of the title's mask).
const MOST_SETS: usize = 4;
/// Cascade copy points with the switch on and no mask seen before the one-line log.
pub(crate) const SILENT_FRAMES: u32 = 240;
/// Lists remembered as holding a mask dispatch, waiting for their submission.
const MOST_MARKED: usize = 16;

/// Whether the screen mask is asked for and can be used: the shadow fix runs ([`super::wanted`]: the master,
/// SHADOW, not given up, the memory level) and `CMAC_AMD_MUDVISION_SHADOW_MASK=1`. Cheap.
#[inline]
pub(crate) fn wanted() -> bool {
    super::super::config().shadow_mask && super::wanted()
}

/// Whether `program` writes the screen shadow mask. Pure.
pub(crate) fn is_mask_program(program: u64) -> bool {
    PROGRAMS.contains(&program)
}

/// The SRV-ready format of our copy of a mask in `f` (same copy group, typed), Unknown for one not taken. The
/// typeless 16- and 32-bit ones are read as float [estimate]. Pure.
pub(crate) fn copy_format(f: DXGI_FORMAT) -> DXGI_FORMAT {
    match f {
        DXGI_FORMAT_R8_TYPELESS | DXGI_FORMAT_R8_UNORM => DXGI_FORMAT_R8_UNORM,
        DXGI_FORMAT_R8G8_TYPELESS | DXGI_FORMAT_R8G8_UNORM => DXGI_FORMAT_R8G8_UNORM,
        DXGI_FORMAT_R8G8B8A8_TYPELESS | DXGI_FORMAT_R8G8B8A8_UNORM => DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_R16_TYPELESS | DXGI_FORMAT_R16_FLOAT => DXGI_FORMAT_R16_FLOAT,
        DXGI_FORMAT_R16_UNORM => DXGI_FORMAT_R16_UNORM,
        DXGI_FORMAT_R16G16_TYPELESS | DXGI_FORMAT_R16G16_FLOAT => DXGI_FORMAT_R16G16_FLOAT,
        DXGI_FORMAT_R16G16_UNORM => DXGI_FORMAT_R16G16_UNORM,
        DXGI_FORMAT_R16G16B16A16_TYPELESS | DXGI_FORMAT_R16G16B16A16_FLOAT => DXGI_FORMAT_R16G16B16A16_FLOAT,
        DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_R32_FLOAT => DXGI_FORMAT_R32_FLOAT,
        DXGI_FORMAT_R11G11B10_FLOAT => DXGI_FORMAT_R11G11B10_FLOAT,
        DXGI_FORMAT_R10G10B10A2_TYPELESS | DXGI_FORMAT_R10G10B10A2_UNORM => DXGI_FORMAT_R10G10B10A2_UNORM,
        _ => DXGI_FORMAT_UNKNOWN,
    }
}

fn bytes_per_texel(f: DXGI_FORMAT) -> u64 {
    match copy_format(f) {
        DXGI_FORMAT_R8_UNORM => 1,
        DXGI_FORMAT_R8G8_UNORM | DXGI_FORMAT_R16_FLOAT | DXGI_FORMAT_R16_UNORM => 2,
        DXGI_FORMAT_R16G16B16A16_FLOAT => 8,
        _ => 4,
    }
}

/// Whether a written texture of `desc` can be the mask: one plain 2D level of a taken format. Pure.
pub(crate) fn maskable(desc: &D3D12_RESOURCE_DESC) -> bool {
    desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.DepthOrArraySize == 1
        && desc.MipLevels == 1
        && desc.SampleDesc.Count == 1
        && copy_format(desc.Format) != DXGI_FORMAT_UNKNOWN
}

/// Of the written textures' descriptions, the mask's index: the largest maskable one (the first of equals).
/// Pure.
pub(crate) fn pick(descs: &[D3D12_RESOURCE_DESC]) -> Option<usize> {
    let mut best: Option<(usize, u64)> = None;
    for (i, d) in descs.iter().enumerate() {
        if !maskable(d) {
            continue;
        }
        let area = d.Width * u64::from(d.Height);
        if best.is_none_or(|(_, a)| area > a) {
            best = Some((i, area));
        }
    }
    best.map(|(i, _)| i)
}

/// The last of a submission's lists (by their addresses, `runs`) that recorded a mask dispatch (`marked`):
/// where the copy goes. Pure.
pub(crate) fn last_marked(runs: &[usize], marked: &[usize]) -> Option<usize> {
    runs.iter().rposition(|r| marked.contains(r))
}

/// What a copy of frame `id` into a slot holding `held` does (as the cascades': `super::slot_use`). Pure.
pub(crate) fn slot_use(held: Option<FrameId>, id: FrameId) -> super::SlotUse {
    super::slot_use(held, id)
}

/// Whether a copy signalled at `ready` has finished, given the fence's completed value. Pure.
pub(crate) fn finished(ready: Sent, completed: u64) -> bool {
    completed != u64::MAX && completed >= ready.value
}

// ---- Runtime ----

struct CopySet {
    desc: D3D12_RESOURCE_DESC,
    slots: [ID3D12Resource; SLOTS],
}

#[derive(Clone, Copy)]
struct Copied {
    id: FrameId,
    texture: &'static ID3D12Resource,
    ready: Option<Sent>,
}

#[derive(Default)]
struct Store {
    /// The mask texture the latest mask dispatch wrote, not yet copied.
    pending: Option<Arc<crate::resource::HostTexture>>,
    /// Lists (addresses) that recorded a mask dispatch since their last submission.
    marked: Vec<usize>,
    sets: Vec<&'static CopySet>,
    states: Vec<[D3D12_RESOURCE_STATES; SLOTS]>,
    copied: [Option<Copied>; SLOTS],
    /// Cascade copy points with no mask seen, until one is.
    silent: u32,
}

// SAFETY: as `super::Store`: the COM pointers are used under the lock or as `'static` references to objects never
// released; D3D12 resources are free-threaded.
unsafe impl Send for Store {}

static STORE: Mutex<Option<Store>> = Mutex::new(None);
static SAID_SILENT: AtomicBool = AtomicBool::new(false);
/// Slides given both masks (in time), and slides that asked with N+1's copy not finished, since the last 1012.
static IN_TIME: AtomicU64 = AtomicU64::new(0);
static LATE: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);

fn store() -> std::sync::MutexGuard<'static, Option<Store>> {
    STORE.lock().unwrap_or_else(|e| e.into_inner())
}

/// draw.rs, a dispatch of `program` recorded on list `list` (its address), writing `written` (the textures of
/// its unordered-access views). Only while [`wanted`]; returns at once for any other program.
#[allow(dead_code)] // (Called from the hooks the integrator adds: see the module notes.)
pub(crate) fn at_dispatch(list: usize, program: u64, written: &[Arc<crate::resource::HostTexture>]) {
    if !is_mask_program(program) || !wanted() {
        return;
    }
    // SAFETY: the title's textures, held by the Arcs.
    let descs: Vec<D3D12_RESOURCE_DESC> = written.iter().map(|t| unsafe { t.texture.GetDesc() }).collect();
    let Some(i) = pick(&descs) else { return };
    let mut guard = store();
    let s = guard.get_or_insert_with(Store::default);
    s.pending = Some(written[i].clone());
    s.silent = 0;
    if !s.marked.contains(&list) {
        if s.marked.len() >= MOST_MARKED {
            s.marked.remove(0);
        }
        s.marked.push(list);
    }
}

/// host.rs submit: the index in `runs` (the submission's lists, by address) after which our copy of the mask
/// goes. None: off, or no list of this submission recorded the mask. The lists' marks are let go either way.
#[allow(dead_code)] // (Called from the hooks the integrator adds: see the module notes.)
pub(crate) fn mask_end(runs: &[usize]) -> Option<usize> {
    if !wanted() {
        return None;
    }
    let mut guard = store();
    let s = guard.as_mut()?;
    let at = last_marked(runs, &s.marked);
    s.marked.retain(|m| !runs.contains(m));
    at
}

/// Called at each cascade copy point (`super::record_copy`) while [`wanted`]: counts frames with no mask seen and
/// says once, after [`SILENT_FRAMES`], that the switch does nothing (no dispatch hook, or the title's programs
/// differ).
pub(crate) fn cascade_frame() {
    if !wanted() {
        return;
    }
    let mut guard = store();
    let s = guard.get_or_insert_with(Store::default);
    if s.pending.is_some() || s.copied.iter().any(Option::is_some) {
        return;
    }
    s.silent = s.silent.saturating_add(1);
    if s.silent >= SILENT_FRAMES && !SAID_SILENT.swap(true, Relaxed) {
        tracing::warn!(frames = s.silent, "mud-vision: no screen shadow mask seen; CMAC_AMD_MUDVISION_SHADOW_MASK does nothing this run");
    }
}

fn set_for(s: &mut Store, device: &windows::Win32::Graphics::Direct3D12::ID3D12Device, desc: &D3D12_RESOURCE_DESC) -> Option<usize> {
    let same = |d: &D3D12_RESOURCE_DESC| d.Width == desc.Width && d.Height == desc.Height && d.Format == desc.Format;
    if let Some(i) = s.sets.iter().position(|set| same(&set.desc)) {
        return Some(i);
    }
    if s.sets.len() >= MOST_SETS {
        return None;
    }
    let ours = D3D12_RESOURCE_DESC { Format: copy_format(desc.Format), Flags: D3D12_RESOURCE_FLAG_NONE, ..*desc };
    let made: Option<Vec<ID3D12Resource>> = (0..SLOTS)
        .map(|_| {
            let mut texture: Option<ID3D12Resource> = None;
            // SAFETY: plain committed texture, the title's size in a typed format of its copy group.
            unsafe {
                device.CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &ours,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut texture,
                )
            }
            .ok()?;
            texture
        })
        .collect();
    let slots: [ID3D12Resource; SLOTS] = made?.try_into().ok()?;
    super::super::memory::made(desc.Width * u64::from(desc.Height) * bytes_per_texel(desc.Format) * SLOTS as u64);
    tracing::info!(width = desc.Width, height = desc.Height, format = desc.Format.0, "mud-vision: screen shadow mask copies made");
    s.sets.push(Box::leak(Box::new(CopySet { desc: *desc, slots })));
    s.states.push([D3D12_RESOURCE_STATE_COPY_DEST; SLOTS]);
    Some(s.sets.len() - 1)
}

/// host.rs submit, graphics queue: our own list placed after list [`mask_end`]. Copies frame `id`'s mask into
/// slot `id % 3`, bracketing the title's texture for a copy and putting it back. False: nothing recorded (no
/// mask seen, a texture not taken, no room for a set, or the slot already holds `id` or a later frame: a
/// second copy of a frame would rewrite what a slide may be reading). States change only on true.
#[allow(dead_code)] // (Called from the hooks the integrator adds: see the module notes.)
pub(crate) fn record_copy(host: &crate::host::Host, list: &ID3D12GraphicsCommandList, id: FrameId) -> bool {
    if !wanted() {
        return false;
    }
    let mut guard = store();
    let s = guard.get_or_insert_with(Store::default);
    let Some(mask) = s.pending.take() else { return false };
    let slot = (id.0 % SLOTS as u64) as usize;
    if slot_use(s.copied[slot].map(|c| c.id), id) != super::SlotUse::Write {
        REFUSED.fetch_add(1, Relaxed);
        return false;
    }
    // SAFETY: the title's texture, held by the Arc.
    let desc = unsafe { mask.texture.GetDesc() };
    if !maskable(&desc) {
        return false;
    }
    let Some(i) = set_for(s, &host.device, &desc) else { return false };
    let ours: &'static ID3D12Resource = &s.sets[i].slots[slot];
    let (there, back) = crate::barriers::bracket(&mask, crate::barriers::ACCESS_COPY_SOURCE);
    crate::barriers::record_textures(list, &there);
    super::transition(list, ours, s.states[i][slot], D3D12_RESOURCE_STATE_COPY_DEST);
    // SAFETY: same size and copy group, ours in COPY_DEST, the title's in a copy-source layout.
    unsafe { list.CopyResource(ours, &mask.texture) };
    crate::barriers::record_textures(list, &back);
    super::transition(list, ours, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
    s.states[i][slot] = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    s.copied[slot] = Some(Copied { id, texture: ours, ready: None });
    true
}

/// The copy list's group signal: `id`'s mask is ready at `sent`.
#[allow(dead_code)] // (Called from the hooks the integrator adds: see the module notes.)
pub(crate) fn copied(id: FrameId, sent: Sent) {
    if let Some(s) = store().as_mut()
        && let Some(c) = s.copied.iter_mut().flatten().find(|c| c.id == id)
    {
        c.ready = Some(sent);
    }
}

/// For the slides of N: N+1's and N's mask copies, `[n1, n]`, only when both were copied and N+1's copy has
/// already finished on the card (read on the CPU; no wait is added, so a late mask costs nothing: the slide
/// uses the cascades). Counted for 1012's `mask_in_time`.
pub(crate) fn masks_for(n: FrameId) -> Option<[&'static ID3D12Resource; 2]> {
    if !wanted() {
        return None;
    }
    let (now, next) = {
        let guard = store();
        let s = guard.as_ref()?;
        let find = |id: FrameId| s.copied.iter().flatten().find(|c| c.id == id).copied();
        (find(n)?, find(FrameId(n.0 + 1))?)
    };
    let (Some(ready_n), Some(ready_n1)) = (now.ready, next.ready) else {
        LATE.fetch_add(1, Relaxed);
        return None;
    };
    let host = crate::host::host()?;
    // SAFETY: the host's own queue fences, alive for the run.
    let completed = |r: Sent| unsafe { host.queue_fence(r.queue).GetCompletedValue() };
    if !finished(ready_n1, completed(ready_n1)) || !finished(ready_n, completed(ready_n)) {
        LATE.fetch_add(1, Relaxed);
        return None;
    }
    IN_TIME.fetch_add(1, Relaxed);
    Some([next.texture, now.texture])
}

/// Slides given the masks since the last call (1012's `mask_in_time`), and those that found N+1's not ready.
pub(crate) fn take_counts() -> (u64, u64) {
    (IN_TIME.swap(0, Relaxed), LATE.swap(0, Relaxed))
}

/// Copies refused because their slot already held the frame or a later one.
pub(crate) fn refused() -> u64 {
    REFUSED.load(Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DIMENSION_BUFFER;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

    fn tex(w: u64, h: u32, f: DXGI_FORMAT) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: w,
            Height: h,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: f,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        }
    }

    #[test]
    fn mask_programs_are_the_generators_not_the_tiles_nor_hair() {
        assert!(is_mask_program(0x5cf0_0dc3_9042_edaf));
        assert!(is_mask_program(0xbc76_c37f_9fa3_672b));
        assert!(is_mask_program(0x12b0_005a_30bc_18a9));
        assert!(!is_mask_program(0x0a5e_cfee_6b79_e13b), "hair only");
        assert!(!is_mask_program(0x191e_caed_66ee_a3b1), "tiled cascades");
        assert!(!is_mask_program(0));
    }

    #[test]
    fn pick_takes_the_largest_plain_2d_texture() {
        let small = tex(640, 360, DXGI_FORMAT_R8_UNORM);
        let big = tex(2560, 1440, DXGI_FORMAT_R8G8_TYPELESS);
        let mut array = tex(4096, 4096, DXGI_FORMAT_R8_UNORM);
        array.DepthOrArraySize = 4;
        let mut buffer = tex(1 << 24, 1, DXGI_FORMAT_UNKNOWN);
        buffer.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
        let odd = tex(8192, 8192, DXGI_FORMAT_BC1_UNORM);
        assert_eq!(pick(&[small, array, big, buffer, odd]), Some(2));
        assert_eq!(pick(&[small, small]), Some(0), "the first of equals");
        assert_eq!(pick(&[array, buffer]), None);
        assert_eq!(pick(&[]), None);
    }

    #[test]
    fn copy_formats_are_typed_in_the_same_group() {
        assert_eq!(copy_format(DXGI_FORMAT_R8_TYPELESS), DXGI_FORMAT_R8_UNORM);
        assert_eq!(copy_format(DXGI_FORMAT_R16_TYPELESS), DXGI_FORMAT_R16_FLOAT);
        assert_eq!(copy_format(DXGI_FORMAT_R8G8B8A8_TYPELESS), DXGI_FORMAT_R8G8B8A8_UNORM);
        assert_eq!(copy_format(DXGI_FORMAT_R32_TYPELESS), DXGI_FORMAT_R32_FLOAT);
        assert_eq!(copy_format(DXGI_FORMAT_D32_FLOAT), DXGI_FORMAT_UNKNOWN, "a depth target is not a mask");
        assert_eq!(bytes_per_texel(DXGI_FORMAT_R8_TYPELESS), 1);
        assert_eq!(bytes_per_texel(DXGI_FORMAT_R16G16B16A16_TYPELESS), 8);
    }

    #[test]
    fn the_copy_goes_after_the_last_marked_list() {
        assert_eq!(last_marked(&[10, 20, 30, 40], &[20, 30]), Some(2));
        assert_eq!(last_marked(&[10, 20], &[99]), None);
        assert_eq!(last_marked(&[], &[1]), None);
    }

    #[test]
    fn a_frame_is_copied_once_and_never_over_a_later_one() {
        use super::super::SlotUse;
        assert_eq!(slot_use(None, FrameId(4)), SlotUse::Write);
        assert_eq!(slot_use(Some(FrameId(1)), FrameId(4)), SlotUse::Write);
        assert_eq!(slot_use(Some(FrameId(4)), FrameId(4)), SlotUse::Again);
        assert_eq!(slot_use(Some(FrameId(7)), FrameId(4)), SlotUse::Older);
    }

    #[test]
    fn finished_only_when_the_fence_passed() {
        let r = Sent { queue: 0, value: 10 };
        assert!(!finished(r, 9));
        assert!(finished(r, 10));
        assert!(finished(r, 11));
        assert!(!finished(r, u64::MAX), "a removed device's fence");
    }

    #[test]
    fn off_by_default() {
        assert!(!wanted());
        assert!(masks_for(FrameId(1)).is_none());
        assert_eq!(mask_end(&[1, 2, 3]), None);
        at_dispatch(1, PROGRAMS[0], &[]);
        assert!(store().as_ref().is_none_or(|s| s.pending.is_none() && s.marked.is_empty()), "nothing stored while off");
    }
}
