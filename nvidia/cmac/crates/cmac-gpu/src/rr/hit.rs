//! The reflections' hit distance for Ray Reconstruction's guides, copied where it is whole.
//!
//! The title keeps it for a moment only: when its reflections' temporal resolve
//! ([`super::VIEW_PASS`], `CS_TemporalResolve2_Opaque_FrameStatistics`) runs, the view 16 dwords
//! into its second root table is an RGBA16F texture whose active region holds the signed distance
//! in red, as the title's spatial filter left it. Later in the frame its memory is another
//! texture's. At half resolution the active region is the top left quarter; its size is in the
//! resolve's own constants. [`snapshot`] copies that region into a texture of ours in front of the
//! resolve, on the graphics queue, and [`take`] hands it to the conversion of the same frame.
//!
//! From larp-more-better v0.8.1 (rickestrickster/larp and its successors, GPL-3.0-or-later, commit
//! 82a3657, `crates/larp-gpu/src/rrhit.rs`), 2026-12-22. Before it this engine named the texture
//! the spatial filter reads (`super::HIT_PASS`, vodka 2c10381) and read it at the upscaling, the
//! unfiltered distance of one ray a pixel: larp-more-better keeps that as its option `prespatial`.

use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::convert;
use super::report::{Count, count};
use crate::host::HostList;
use crate::object::This;
use crate::resource::HostTexture;

/// Where the resolve has the texture: the compute root slot of the table, and the record's place
/// in it in dwords.
pub(crate) const TEXTURE_AT: (u8, u32) = (1, 16);
/// Where it has the constants that begin with the active region's size, two floats.
pub(crate) const SIZE_AT: (u8, u32) = (0, 1032);

/// How many frames an older copy still serves, where a frame has none (a list recorded ahead of
/// its frame, a cut): larp-more-better's two and one of carrying.
const KEPT_FRAMES: u64 = 3;

const FORMAT: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;

/// A copy of one of the title's textures, for the conversion of its frame ([`super::wet`] has one too).
pub(super) struct Copied {
    texture: ID3D12Resource,
    size: [u32; 2],
    /// The frame it is of, as [`crate::queue::presented`] counts the one being made; none after a
    /// failed copy or a cut.
    frame: Option<u64>,
}
// SAFETY: D3D12 resources are free-threaded; reached under `COPIED`'s lock.
unsafe impl Send for Copied {}

impl Copied {
    /// Records the copy of the first `size` pixels of `source` into `kept`'s texture, of `format`, made
    /// where it has none of that size. Whether it was made.
    pub(super) fn record(
        kept: &mut Option<Copied>,
        list: &HostList,
        source: Arc<HostTexture>,
        size: [u32; 2],
        format: DXGI_FORMAT,
        now: u64,
    ) -> Result<bool, String> {
        let layout = list.layout_now(&source).ok_or("the texture has several levels or no layout")?;
        let made = kept.as_ref().is_none_or(|c| c.size != size);
        if made {
            *kept = None;
            let host = crate::host::host().ok_or("host device unavailable")?;
            let texture = convert::create_texture(&host.device, size, format).map_err(|e| format!("no texture for the copy: {e}"))?;
            *kept = Some(Copied { texture, size, frame: None });
        }
        let Some(ours) = kept.as_mut() else { return Err("no texture for the copy".to_owned()) };
        copy(list, &source.texture, layout, &ours.texture, size);
        list.keep(&ours.texture);
        list.hold(Box::new(source));
        ours.frame = Some(now);
        Ok(made)
    }

    /// The texture, where `serves` says yes to its size and the frame it is of.
    pub(super) fn of(&self, serves: impl FnOnce([u32; 2], u64) -> bool) -> Option<ID3D12Resource> {
        self.frame.is_some_and(|frame| serves(self.size, frame)).then(|| self.texture.clone())
    }

    /// Forgets the frame it is of where that is `stale`; the texture stays.
    pub(super) fn forget(&mut self, stale: impl Fn(u64) -> bool) {
        self.frame.take_if(|frame| stale(*frame));
    }
}

/// The host copy of the title's `resource`, to copy from, and what it is: of the texture whose
/// memory it is, where it is another's, since that one was written.
pub(super) fn whole(resource: Option<usize>) -> Result<(Arc<HostTexture>, D3D12_RESOURCE_DESC), String> {
    let held = resource.and_then(crate::resource::held_texture).ok_or("the pass's table names no texture there")?;
    // The one whose memory it is, held as well while it is read: `alias_of` names it under its
    // table's lock only, and the title may let it go on another thread (every texture of that
    // table is one `held_texture` knows: `resource::hand_out_resource`).
    let written = match crate::resource::alias_of(held.get()) {
        Some(other) => Some(crate::resource::held_texture(other as usize).ok_or("the texture whose memory it is was just released")?),
        None => None,
    };
    let this: This = written.as_ref().map_or(held.get(), crate::resource::Held::get);
    let source = crate::resource::host_copy_made(this).ok_or("the texture has no host copy")?;
    // SAFETY: a live texture's description.
    let desc = unsafe { source.texture.GetDesc() };
    Ok((source, desc))
}

static COPIED: Mutex<Option<Copied>> = Mutex::new(None);

fn copied() -> std::sync::MutexGuard<'static, Option<Copied>> {
    COPIED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Lets the texture go (lists on their way hold it).
pub(super) fn release() {
    let texture = copied().take();
    drop(texture);
}

/// Forgets a copy of a frame that is `stale`; the texture stays.
pub(super) fn forget(stale: impl Fn(u64) -> bool) {
    if let Some(copied) = copied().as_mut() {
        copied.forget(stale);
    }
}

/// Whether the title's reflections are of the render's whole size: so where whoever turns the
/// title's reflection upscale switch off says it ([`super::reflections_full_size`]); the build's
/// own are of half. Asked only where the resolve's constants cannot be read.
static FULL_SIZE: AtomicBool = AtomicBool::new(false);

pub(super) fn told_full_size(full: bool) {
    FULL_SIZE.store(full, Relaxed);
}

/// The active region in a texture of `source` size: the size the resolve's constants say (`said`)
/// where it is one that fits; without them the whole of a texture that is of half the render size,
/// or, of one that is not, the whole where the reflections are of `full` size and the half where
/// they are not (larp-more-better's `resolve_active_size_for_tier`: the half of a full one is a
/// quarter of the picture laid over all of it). None: the constants name no such size.
fn active_size(source: [u32; 2], said: Option<[f32; 2]>, render: Option<[u32; 2]>, full: bool) -> Option<[u32; 2]> {
    if source.contains(&0) {
        return None;
    }
    let Some(said) = said else {
        let half = render.is_some_and(|render| (0..2).all(|i| render[i] > 0 && source[i] <= render[i].div_ceil(2)));
        return Some(if half || full { source } else { source.map(|side| side.div_ceil(2)) });
    };
    let fits = |i: usize| said[i].is_finite() && said[i] >= 1.0 && said[i] <= source[i] as f32 + 0.5;
    (fits(0) && fits(1)).then(|| [0, 1].map(|i| (said[i].round() as u32).clamp(1, source[i])))
}

/// Whether `desc` is a texture the resolve is known to have there.
fn known(desc: &D3D12_RESOURCE_DESC) -> bool {
    desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.DepthOrArraySize == 1
        && desc.SampleDesc.Count == 1
        && matches!(desc.Format, DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R16G16B16A16_TYPELESS)
}

/// In front of the reflections' temporal resolve in `list`: copies the active region of `source`,
/// the title's texture, into ours. `said`: the size its constants name. Leaves the list's
/// pipeline, roots and heaps as they are.
pub(crate) fn snapshot(list: &HostList, source: Option<usize>, said: Option<[f32; 2]>) {
    // Not with Beer RR's raw reflections, which have a distance of their own (the seam this file was written
    // with; joined at the merge of 2026-12-22).
    // Nor with the reflection test's "old distance" or "all old": the title's texture is then
    // read at the upscaling as before, and no copy of it is recorded here.
    if super::hit_off() || super::ReflectionTest::now().old_distance() || crate::rrraw::replaces_snapshot() {
        return;
    }
    let now = crate::queue::presented() + 1;
    if let Err(why) = record(list, source, said, now) {
        count(Count::HitRefused);
        // One older still serves for its frames; this frame's own is not there.
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!("Ray Reconstruction: the reflections' hit distance is not copied: {why} (said once)");
        }
    }
}

fn record(list: &HostList, source: Option<usize>, said: Option<[f32; 2]>, now: u64) -> Result<(), String> {
    // As the kept water: the conversion runs on the graphics queue.
    if list.on_compute() {
        return Err("the title resolves its reflections on the compute queue".to_owned());
    }
    let (source, desc) = whole(source)?;
    let all = [u32::try_from(desc.Width).unwrap_or(0), desc.Height];
    if !known(&desc) {
        return Err(format!("the texture there is {}x{} format {}", all[0], all[1], desc.Format.0));
    }
    let render = super::gbuffer::latest().map(|bound| bound.size);
    let full = FULL_SIZE.load(Relaxed);
    let size = active_size(all, said, render, full).ok_or_else(|| format!("its constants name a region of {said:?} in {all:?}"))?;
    // Held to the end: a copy is recorded whole before the next.
    if Copied::record(&mut copied(), list, source, size, FORMAT, now)? {
        tracing::info!(
            ?size,
            of = ?all,
            by_its_constants = said.is_some(),
            "Ray Reconstruction: the reflections' hit distance is taken at their temporal resolve"
        );
    }
    count(Count::HitCopied);
    Ok(())
}

/// Records the copy of the first `size` pixels of `from`, in host layout `layout`, to `to`, at rest
/// readable by shaders.
fn copy(list: &HostList, from: &ID3D12Resource, layout: u32, to: &ID3D12Resource, size: [u32; 2]) {
    use crate::barriers::{ACCESS_COPY_DEST, ACCESS_COPY_SOURCE, LAYOUT_SHADER_RESOURCE, WHOLE, around, record_textures};
    let location = |texture: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: borrowed for the one call the location is made for.
        pResource: unsafe { std::mem::transmute_copy(texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
    };
    let region = D3D12_BOX { left: 0, top: 0, front: 0, right: size[0], bottom: size[1], back: 1 };
    let [read, read_back] = around(from, WHOLE, layout, ACCESS_COPY_SOURCE);
    let [write, write_back] = around(to, WHOLE, LAYOUT_SHADER_RESOURCE, ACCESS_COPY_DEST);
    record_textures(&list.list, &[read, write]);
    // SAFETY: an open list; both textures are live and held by the list, in the layouts of a copy.
    unsafe { list.list.CopyTextureRegion(&location(to), 0, 0, 0, &location(from), Some(&region)) };
    record_textures(&list.list, &[read_back, write_back]);
}

/// The newest copy, where it is of this frame or a few before.
pub(super) fn take() -> Option<ID3D12Resource> {
    let now = crate::queue::presented() + 1;
    copied().as_ref()?.of(|_, frame| serves(frame, now))
}

fn serves(frame: u64, now: u64) -> bool {
    frame.abs_diff(now) <= KEPT_FRAMES
}

#[cfg(test)]
mod tests {
    use super::*;

    /// larp-more-better's cases of the same (GPL-3.0-or-later).
    #[test]
    fn the_active_region_is_what_the_constants_say_or_the_half_without_them() {
        let full = [1712, 960];
        assert_eq!(active_size(full, Some([856.0, 480.0]), Some(full), false), Some([856, 480]));
        assert_eq!(active_size(full, Some([1712.0, 960.0]), Some(full), false), Some(full), "reflections of full size");
        assert_eq!(active_size([1, 1], Some([1.0, 1.0]), None, false), Some([1, 1]));
        // Constants that name no size in the texture are no reason to guess.
        for bad in [[f32::NAN, 480.0], [4096.0, 480.0], [0.0, 480.0], [856.0, f32::INFINITY]] {
            assert_eq!(active_size(full, Some(bad), Some(full), false), None, "{bad:?}");
        }
        // No constants.
        assert_eq!(active_size(full, None, Some(full), false), Some([856, 480]));
        assert_eq!(active_size([1921, 1081], None, None, false), Some([961, 541]));
        assert_eq!(active_size([856, 480], None, Some(full), false), Some([856, 480]), "never halved twice");
        assert_eq!(active_size([0, 480], None, Some(full), false), None);
        // Reflections of the whole size, and no constants: the whole, not a quarter of the picture.
        assert_eq!(active_size(full, None, Some(full), true), Some(full));
        assert_eq!(active_size([856, 480], None, Some(full), true), Some([856, 480]));
        assert_eq!(active_size(full, Some([856.0, 480.0]), Some(full), true), Some([856, 480]), "the constants are believed first");
    }

    #[test]
    fn a_copy_serves_its_frame_and_the_three_beside_it() {
        assert!(serves(10, 10) && serves(10, 13) && serves(11, 10));
        assert!(!serves(10, 14) && !serves(10, 6));
    }

    #[test]
    fn only_the_resolves_own_kind_of_texture_is_copied() {
        let desc = |format| D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 1712,
            Height: 960,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT(format),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        assert!(known(&desc(9)) && known(&desc(10)));
        // The spatial filter's own input (R32F) and a colour are no such texture.
        assert!(!known(&desc(41)) && !known(&desc(28)));
        assert!(!known(&D3D12_RESOURCE_DESC { DepthOrArraySize: 2, ..desc(10) }));
    }
}
