//! Views of a texture in another format (`MUD_FORMAT_VIEWS=1`; off unless
//! set since the 2026-12-06 evening merge, plan rule 1: on by default only
//! after an A/B on an AMD and an NVIDIA card). Ported from larp (`larp-gpu`
//! `formatviews.rs`).
//!
//! The title packs light as R9G9B9E5 into R32_UINT textures with compute
//! shaders and reads them through shader views it places at the textures'
//! addresses in R9G9B9E5 (`crate::resource::alias_of`). Without this the
//! placed view has a texture of its own, which the host copies the written
//! one into before it is read (`crate::texture::alias`), in every list that
//! reads it after a write.
//!
//! With it, where the card reports relaxed format casting
//! (`D3D12_OPTIONS12.RelaxedFormatCastingSupported`, with enhanced barriers,
//! whose creation calls take the castable list; any maker), such a texture's
//! host copy is made castable to R9G9B9E5 ([`committed`]), and a placed
//! view of it in that format is a view of the written texture itself
//! ([`shader_view`]): the same bits read in the same format, so the same
//! picture, without the copy. A draw that reads it puts the written texture
//! in the shader read state ([`read`]). Where the card has no such answer,
//! or a texture could not be made castable, the copy goes on as before.
//!
//! A placed view whose slot was made the old way at any time (no cast) keeps
//! its copy as well ([`read`]): every slot that shows its own texture finds
//! it up to date.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::{GUID, Interface};

use crate::object::This;

/// The pairs (format written, format read through a placed view), in the
/// host's numbering: R32_UINT written, R9G9B9E5 read.
const CASTS: [(u32, u32); 1] = [(42, 67)];

/// Whether the pair table casts textures written as `written` to `read`.
fn pair(written: u32, read: u32) -> bool {
    CASTS.contains(&(written, read))
}

/// Whether `MUD_FORMAT_VIEWS`'s value asks for it (where the card can):
/// `1` or `on`. Mudskipper(1) had it on unless `0`; off unless set since the
/// 2026-12-06 evening merge (plan rule 1).
fn asked(value: Option<&std::ffi::OsStr>) -> bool {
    // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
    !value.is_some_and(|v| v == "0" || v == "off")
}

/// The host device to make castable textures with: asked for, and the
/// host has `ID3D12Device10` and reports relaxed format casting and
/// enhanced barriers. Asked once (once the host is made), and said.
fn device() -> Option<&'static ID3D12Device10> {
    static DEVICE: OnceLock<Option<ID3D12Device10>> = OnceLock::new();
    if let Some(device) = DEVICE.get() {
        return device.as_ref();
    }
    if !asked(std::env::var_os("MUD_FORMAT_VIEWS").as_deref()) {
        return DEVICE.get_or_init(|| None).as_ref();
    }
    let host = crate::host::host()?;
    DEVICE
        .get_or_init(|| {
            let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
            // SAFETY: writes `options` of the given size.
            let known = unsafe {
                host.device
                    .CheckFeatureSupport(
                        D3D12_FEATURE_D3D12_OPTIONS12,
                        (&raw mut options).cast(),
                        size_of_val(&options) as u32,
                    )
                    .is_ok()
            };
            let relaxed = known && options.RelaxedFormatCastingSupported.as_bool();
            let enhanced = known && options.EnhancedBarriersSupported.as_bool();
            let device = host.device.cast::<ID3D12Device10>().ok();
            tracing::info!(
                relaxed_format_casting = relaxed,
                enhanced_barriers = enhanced,
                device10 = device.is_some(),
                "format views (MUD_FORMAT_VIEWS): the R32_UINT light textures are made castable to R9G9B9E5 and the \
                 views the title places at them are views of them (without the host's answer: copied into a texture \
                 of their own, as before)"
            );
            device.filter(|_| relaxed && enhanced)
        })
        .as_ref()
}

/// Whether castable textures are made and viewed.
fn on() -> bool {
    device().is_some()
}

/// The formats outside its family a host texture of `format` with resource
/// `flags` and `samples` is made castable to: those the pair table pairs
/// with its format, for a texture shaders write (unordered access) that is
/// no depth texture and has one sample.
fn casts_of(format: u32, flags: u32, samples: u32) -> Vec<u32> {
    const DEPTH: u32 = 0x2;
    const UNORDERED: u32 = 0x4;
    if flags & UNORDERED == 0 || flags & DEPTH != 0 || samples > 1 {
        return Vec::new();
    }
    CASTS.iter().filter(|c| c.0 == format).map(|c| c.1).collect()
}

/// [`casts_of`] where castable textures are made; none otherwise.
pub(crate) fn casts_for(format: u32, flags: u32, samples: u32) -> Vec<u32> {
    let casts = casts_of(format, flags, samples);
    if casts.is_empty() || !on() { Vec::new() } else { casts }
}

/// The layout a texture made in legacy state `state` starts in, for the
/// states whose layout is one (the texture is used with the host's legacy
/// barriers afterwards); `None` for any other state: not made castable.
fn layout_for(state: u32) -> Option<D3D12_BARRIER_LAYOUT> {
    Some(match state {
        0 => D3D12_BARRIER_LAYOUT_COMMON,
        0x4 => D3D12_BARRIER_LAYOUT_RENDER_TARGET,
        0x8 => D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS,
        0x40 | 0x80 | 0xc0 => D3D12_BARRIER_LAYOUT_SHADER_RESOURCE,
        0x400 => D3D12_BARRIER_LAYOUT_COPY_DEST,
        0x800 => D3D12_BARRIER_LAYOUT_COPY_SOURCE,
        _ => return None,
    })
}

/// Marks a texture made castable, with its castable formats: kept with the
/// texture itself, so the mark goes when it does.
const CASTABLE: GUID = GUID::from_u128(0x6d75_6466_6f72_6d61_7476_6965_7773_0001);

/// Counts since the start: textures made castable; refused by the host
/// (made as before); slots made views of a written texture.
static COUNT: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// A committed texture of `desc` in legacy state `state`, castable to
/// `casts` ([`casts_for`], not empty), as `CreateCommittedResource` would
/// make it otherwise. `None`: the host refused it, or the state has no
/// layout; the caller makes it as before.
///
/// # Safety
/// `desc` has the host's layout; `clear` is a whole clear value or null.
pub(crate) unsafe fn committed(
    heap: &D3D12_HEAP_PROPERTIES,
    flags: D3D12_HEAP_FLAGS,
    desc: *const D3D12_RESOURCE_DESC,
    state: u32,
    clear: Option<*const D3D12_CLEAR_VALUE>,
    casts: &[u32],
) -> Option<ID3D12Resource> {
    let device = device()?;
    let layout = layout_for(state)?;
    // SAFETY: the host's layout, by the contract.
    let desc1 = desc1(unsafe { &*desc });
    let formats = formats(casts);
    let mut texture: Option<ID3D12Resource> = None;
    // SAFETY: a description of the host's layout, a whole clear value or
    // none, the formats as many as given; the out pointer is ours.
    let made = unsafe {
        device.CreateCommittedResource3(
            heap,
            flags,
            &desc1,
            layout,
            clear,
            None::<&ID3D12ProtectedResourceSession>,
            Some(formats.as_slice()),
            &mut texture,
        )
    };
    marked(made, texture, casts)
}

/// [`committed`] placed in `heap` at `offset` (`crate::poolheap`, whose
/// layout gave it room as castable, [`allocation`]).
///
/// # Safety
/// `heap` is live and the layout gave this description `offset` in it;
/// `clear` is a whole clear value or null.
pub(crate) unsafe fn placed(
    heap: &ID3D12Heap,
    offset: u64,
    desc: &D3D12_RESOURCE_DESC,
    state: u32,
    clear: Option<*const D3D12_CLEAR_VALUE>,
    casts: &[u32],
) -> Option<ID3D12Resource> {
    let device = device()?;
    let layout = layout_for(state)?;
    let desc1 = desc1(desc);
    let formats = formats(casts);
    let mut texture: Option<ID3D12Resource> = None;
    // SAFETY: a live heap at an offset of its layout's, by the contract; as
    // in `committed`.
    let made = unsafe {
        device.CreatePlacedResource2(heap, offset, &desc1, layout, clear, Some(formats.as_slice()), &mut texture)
    };
    marked(made, texture, casts)
}

/// The size and alignment of a texture of `desc` made castable to `casts`
/// ([`casts_for`]), where the host has the call that says: the pool's
/// layout gives it no less room (`crate::poolheap`).
pub(crate) fn allocation(desc: &D3D12_RESOURCE_DESC, casts: &[u32]) -> Option<(u64, u64)> {
    if casts.is_empty() {
        return None;
    }
    let device: ID3D12Device12 = crate::host::host()?.device.cast().ok()?;
    let desc1 = desc1(desc);
    let formats = formats(casts);
    let (count, list) = (formats.len() as u32, formats.as_ptr());
    // SAFETY: one description, its one list of `count` formats.
    let info = unsafe { device.GetResourceAllocationInfo3(0, 1, &desc1, Some(&count), Some(&list), None) };
    (info.SizeInBytes != u64::MAX && info.Alignment != 0).then_some((info.SizeInBytes, info.Alignment))
}

fn desc1(plain: &D3D12_RESOURCE_DESC) -> D3D12_RESOURCE_DESC1 {
    D3D12_RESOURCE_DESC1 {
        Dimension: plain.Dimension,
        Alignment: plain.Alignment,
        Width: plain.Width,
        Height: plain.Height,
        DepthOrArraySize: plain.DepthOrArraySize,
        MipLevels: plain.MipLevels,
        Format: plain.Format,
        SampleDesc: plain.SampleDesc,
        Layout: plain.Layout,
        Flags: plain.Flags,
        SamplerFeedbackMipRegion: D3D12_MIP_REGION::default(),
    }
}

fn formats(casts: &[u32]) -> Vec<DXGI_FORMAT> {
    casts.iter().map(|&f| DXGI_FORMAT(f as i32)).collect()
}

/// A castable texture the host made (`made`, `texture`), marked as such;
/// `None` (counted, said once) if it refused.
fn marked(made: windows::core::Result<()>, texture: Option<ID3D12Resource>, casts: &[u32]) -> Option<ID3D12Resource> {
    let texture = match (made, texture) {
        (Ok(()), Some(t)) => t,
        (made, _) => {
            COUNT[1].fetch_add(1, Relaxed);
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(
                    error = ?made.err(),
                    ?casts,
                    "format views: the host refused a castable texture; made as before, its views in another format \
                     copied into (said once)"
                );
            });
            return None;
        }
    };
    let words: Vec<u32> = casts.to_vec();
    // SAFETY: the words live through the call, which copies them.
    let marked = unsafe { texture.SetPrivateData(&CASTABLE, (words.len() * 4) as u32, Some(words.as_ptr().cast())) };
    if marked.is_err() {
        // Not known as castable: its views are copied into, as before.
        return Some(texture);
    }
    COUNT[0].fetch_add(1, Relaxed);
    Some(texture)
}

/// Whether host texture `texture` was made castable to `format`
/// ([`committed`]).
fn castable_to(texture: &ID3D12Resource, format: u32) -> bool {
    let mut words = [0u32; 4];
    let mut size = size_of_val(&words) as u32;
    // SAFETY: the buffer holds `size` bytes; the call writes no more.
    let known = unsafe { texture.GetPrivateData(&CASTABLE, &mut size, Some(words.as_mut_ptr().cast())) };
    known.is_ok() && words[..(size as usize / 4).min(words.len())].contains(&format)
}

/// Placed textures (the views' own, `crate::resource::texture_at`) of which
/// a slot was made the old way, a view of their own texture: they keep their
/// copy ([`read`]).
static PLAIN: Mutex<Option<std::collections::HashSet<usize>>> = Mutex::new(None);

fn plain_shown(placed: This) -> bool {
    PLAIN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|p| p.contains(&(placed as usize)))
}

fn note_plain(placed: This) {
    PLAIN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(placed as usize);
}

/// For placed texture `placed` read in `view_format` (the host's): the
/// title texture the host writes in its memory, and that texture's host
/// copy, if the copy is castable to that format.
fn source_for(placed: This, view_format: u32) -> Option<(This, ID3D12Resource)> {
    let source = crate::resource::alias_of(placed)?;
    let copy = crate::resource::host_copy(source)?;
    let texture = &copy.texture;
    // SAFETY: a live resource.
    let own = unsafe { texture.GetDesc() }.Format.0 as u32;
    (pair(own, view_format) && castable_to(texture, view_format)).then(|| (source, texture.clone()))
}

/// The format a title view's words name, in the host's numbering, if the
/// pair table reads textures in it.
fn read_format(desc: Option<&[u32; 10]>) -> Option<u32> {
    let format = crate::resource::pc_format(desc?[0]);
    CASTS.iter().any(|c| c.1 == format).then_some(format)
}

/// Makes the host shader view of title texture `resource` with the title's
/// view `desc` at `at` as a view of the texture written in its memory,
/// where `resource` is a placed texture of a pair this casts: that texture's
/// host copy, which the slot then keeps. `None`: the caller makes the view
/// as before (always without `MUD_FORMAT_VIEWS=1` or the host's answer).
pub(crate) fn shader_view(
    resource: This,
    desc: Option<&[u32; 10]>,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
) -> Option<ID3D12Resource> {
    let format = read_format(desc)?;
    if resource.is_null() || !on() {
        return None;
    }
    let Some((_, texture)) = source_for(resource, format) else {
        // A view of its own texture: that one keeps its copy.
        note_plain(resource);
        return None;
    };
    let mut words = *desc?;
    words[0] = format;
    // SAFETY: 40 bytes in the host's layout.
    let view = unsafe { std::ptr::from_ref(&words).cast::<D3D12_SHADER_RESOURCE_VIEW_DESC>().read_unaligned() };
    let host = crate::host::host()?;
    // SAFETY: a live texture castable to the view's format (relaxed
    // casting: any format of the same texel width), of the same shape as
    // the placed one (`alias_of`), and a slot of our heap.
    unsafe { host.device.CreateShaderResourceView(&texture, Some(&view), at) };
    COUNT[2].fetch_add(1, Relaxed);
    Some(texture)
}

/// For a draw that reads placed texture `resource` through the title view
/// `desc`: the written texture its slots view ([`shader_view`]), to be put
/// in the shader read state, and whether the placed texture is copied into
/// all the same (a slot of it was made the old way). `None`: as before.
pub(crate) fn read(resource: This, desc: Option<&[u32; 10]>) -> Option<(This, bool)> {
    let format = read_format(desc)?;
    if resource.is_null() || !on() {
        return None;
    }
    let (source, _) = source_for(resource, format)?;
    Some((source, plain_shown(resource)))
}

#[cfg(test)]
mod tests {
    use super::{CASTS, asked, casts_of, layout_for, pair};
    use std::ffi::OsStr;
    use windows::Win32::Graphics::Direct3D12::*;

    /// On with `1` or `on` alone (Mudskipper(1): on unless `0` or `off`;
    /// on by default again since 2026-12-07 at the user's word, as in the previous build; off from the 2026-12-06 evening merge, plan rule 1).
    #[test]
    fn asked_unless_turned_off() {
        assert!(asked(None));
        assert!(!asked(Some(OsStr::new("0"))));
        assert!(!asked(Some(OsStr::new("off"))));
        assert!(asked(Some(OsStr::new("1"))));
        assert!(asked(Some(OsStr::new("on"))));
    }

    /// R32_UINT written, R9G9B9E5 read, and nothing else; castable only as
    /// unordered access of one sample, no depth.
    #[test]
    fn the_light_pair_only() {
        assert_eq!(CASTS, [(42, 67)]);
        assert!(pair(42, 67));
        assert!(!pair(67, 42));
        assert!(!pair(41, 67));
        const UNORDERED: u32 = 0x4;
        assert_eq!(casts_of(42, UNORDERED, 1), vec![67]);
        assert_eq!(casts_of(42, UNORDERED | 0x1, 1), vec![67]);
        assert!(casts_of(42, 0, 1).is_empty());
        assert!(casts_of(42, UNORDERED | 0x2, 1).is_empty());
        assert!(casts_of(42, UNORDERED, 4).is_empty());
        assert!(casts_of(28, UNORDERED, 1).is_empty());
    }

    /// The states a texture starts in that have a layout of their own.
    #[test]
    fn layouts_of_legacy_states() {
        assert_eq!(layout_for(0), Some(D3D12_BARRIER_LAYOUT_COMMON));
        assert_eq!(layout_for(0x8), Some(D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS));
        assert_eq!(layout_for(0x4), Some(D3D12_BARRIER_LAYOUT_RENDER_TARGET));
        assert_eq!(layout_for(0xc0), Some(D3D12_BARRIER_LAYOUT_SHADER_RESOURCE));
        assert_eq!(layout_for(0x800), Some(D3D12_BARRIER_LAYOUT_COPY_SOURCE));
        assert_eq!(layout_for(0x400), Some(D3D12_BARRIER_LAYOUT_COPY_DEST));
        assert_eq!(layout_for(0x8 | 0x40), None);
        assert_eq!(layout_for(0x10), None);
    }
}
