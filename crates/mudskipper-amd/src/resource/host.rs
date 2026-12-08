//! A title texture's copy on the card (spec: `spec-memory.md` 2, 7.2 steps
//! 3-5; buffers are `crate::copies`).
//!
//! Made at first use. Every texture rests in one state between lists, a
//! shader-readable one (`rest`): lists change it where they write it and
//! put it back before they end, so a texture read through the heap by an
//! index no list names is always readable. Textures the title fills
//! itself are uploaded from title memory by the submit thread just before
//! the lists that read them run (detiled into an upload buffer, copied by
//! a list sent first), when their memory changed since the last upload.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::{DEPTH_FORMATS, Resource, ResourceDesc, SRGB, family, pc_format, target_format};
use crate::object::This;
use crate::watch::faults::{self, Fault};

const RENDER_TARGET: u32 = 1;
const DEPTH_STENCIL: u32 = 2;
const UNORDERED: u32 = 4;

/// The card's copy of a title texture.
pub(crate) struct HostSide {
    pub(crate) resource: ID3D12Resource,
    /// Its format on the host (stand-ins and typeless forms applied).
    pub(crate) format: u32,
    /// The state it rests in between lists.
    pub(crate) rest: D3D12_RESOURCE_STATES,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) mips: u32,
    pub(crate) slices: u32,
    /// The title fills it (no target, depth or unordered use).
    pub(crate) fills: bool,
    /// The card wrote it (a copy, resolve or clear destination): from then
    /// on it is not taken from title memory again, which no longer holds
    /// its picture.
    pub(crate) card_written: std::sync::atomic::AtomicBool,
    /// What its last upload took: the page asking, and the digest of
    /// memory the kernel does not watch.
    upload: Mutex<(u64, Option<[u8; 32]>)>,
}
// SAFETY: D3D12 resources are free-threaded; the rest is locked or plain.
unsafe impl Send for HostSide {}
// SAFETY: as above.
unsafe impl Sync for HostSide {}

/// The host description of a title texture: its format and flags.
pub(crate) fn host_desc(desc: &ResourceDesc) -> (u32, u32) {
    let mut format = pc_format(desc.format);
    let flags = desc.flags & (RENDER_TARGET | DEPTH_STENCIL | UNORDERED);
    if flags & (RENDER_TARGET | UNORDERED) != 0 {
        format = target_format(format);
    }
    // Shaders read depth through colour views: the copy is typeless.
    if flags & DEPTH_STENCIL != 0
        && let Some(&(_, typeless)) = DEPTH_FORMATS.iter().find(|(d, _)| *d == format)
    {
        format = typeless;
    }
    // sRGB has no unordered views: the copy is typeless, views linear.
    if flags & UNORDERED != 0 && SRGB.iter().any(|(s, _)| *s == format) {
        format = family(format);
    }
    (format, flags)
}

/// The state a texture with title `flags` rests in.
pub(crate) fn rest_for(flags: u32) -> D3D12_RESOURCE_STATES {
    if flags & DEPTH_STENCIL != 0 {
        D3D12_RESOURCE_STATE_DEPTH_READ | D3D12_RESOURCE_STATE_ALL_SHADER_RESOURCE
    } else {
        D3D12_RESOURCE_STATE_ALL_SHADER_RESOURCE
    }
}

static MADE: AtomicU64 = AtomicU64::new(0);
static UPLOADS: AtomicU64 = AtomicU64::new(0);
static UPLOADED_BYTES: AtomicU64 = AtomicU64::new(0);
static NOT_DETILED: AtomicU64 = AtomicU64::new(0);
/// Uploads put off because part of the texture's memory was not mapped.
static PARTIAL: AtomicU64 = AtomicU64::new(0);

pub(crate) fn partial_reads() -> u64 {
    PARTIAL.load(Relaxed)
}

/// Textures made, uploads, bytes uploaded, uploads that could not be
/// detiled.
pub(crate) fn counts() -> [u64; 4] {
    [MADE.load(Relaxed), UPLOADS.load(Relaxed), UPLOADED_BYTES.load(Relaxed), NOT_DETILED.load(Relaxed)]
}

/// The host side of title texture `this`, made at first ask.
pub(crate) fn side(this: This) -> Option<Arc<HostSide>> {
    let r = Resource::of(this);
    if r.desc.dimension == super::BUFFER {
        return None;
    }
    let mut host = r.host.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(side) = host.as_ref() {
        return Some(side.clone());
    }
    match make(&r.desc) {
        Ok(side) => {
            let side = Arc::new(side);
            *host = Some(side.clone());
            Some(side)
        }
        Err(why) => {
            tracing::error!(%why, desc = ?r.desc, "a title texture has no host copy");
            faults::note(Fault::DeviceError);
            None
        }
    }
}

fn make(desc: &ResourceDesc) -> Result<HostSide, String> {
    let host = crate::host::host().ok_or("no host device")?;
    let (format, flags) = host_desc(desc);
    let mips = super::mip_count(desc);
    let d = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION(desc.dimension as i32),
        Alignment: 0,
        Width: desc.width,
        Height: desc.height,
        DepthOrArraySize: desc.depth_or_array_size,
        MipLevels: mips as u16,
        Format: DXGI_FORMAT(format as i32),
        SampleDesc: DXGI_SAMPLE_DESC { Count: desc.sample_count.max(1), Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAGS(flags as i32),
    };
    let rest = rest_for(flags);
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut resource: Option<ID3D12Resource> = None;
    // SAFETY: plain creation on a live device.
    unsafe { host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &d, rest, None, &mut resource) }
        .map_err(|e| format!("the card refused it: {e}"))?;
    let resource = resource.ok_or("no texture")?;
    MADE.fetch_add(1, Relaxed);
    let slices = if desc.dimension == super::TEXTURE_3D { 1 } else { u32::from(desc.depth_or_array_size) };
    Ok(HostSide {
        resource,
        format,
        rest,
        width: desc.width as u32,
        height: desc.height,
        mips,
        slices,
        fills: flags == 0,
        card_written: std::sync::atomic::AtomicBool::new(false),
        upload: Mutex::new((0, None)),
    })
}

/// The step that brings the texture at `address` described by `desc` up to
/// date on the card before a submission that reads it, if the title fills
/// it: run on the submit thread, it records the upload in a list sent first.
pub(crate) fn upload_step(address: u64, desc: &ResourceDesc, side: &Arc<HostSide>) -> Option<crate::timeline::Before> {
    if !side.fills || address == 0 || side.card_written.load(Relaxed) {
        return None;
    }
    let (desc, side) = (*desc, side.clone());
    Some(Box::new(move |prelude: &mut crate::timeline::Prelude| upload(address, &desc, &side, prelude)))
}

/// Textures placed by address with no resource object (placed views,
/// device 0x230), one per address and description.
static PLACED: Mutex<Option<std::collections::HashMap<(u64, [u32; 14]), Arc<HostSide>>>> = Mutex::new(None);

/// The host texture for a view of title-placed memory at `address` whose
/// resource description is `words` (filler words 1 and 13 blanked).
pub(crate) fn placed(address: u64, words: &[u32; 14]) -> Option<(Arc<HostSide>, ResourceDesc)> {
    let desc = desc_of(words);
    let mut map = PLACED.lock().unwrap_or_else(PoisonError::into_inner);
    let map = map.get_or_insert_with(Default::default);
    if let Some(side) = map.get(&(address, *words)) {
        return Some((side.clone(), desc));
    }
    match make(&desc) {
        Ok(side) => {
            let side = Arc::new(side);
            map.insert((address, *words), side.clone());
            Some((side, desc))
        }
        Err(why) => {
            tracing::error!(%why, ?desc, "a placed texture has no host copy");
            faults::note(Fault::DeviceError);
            None
        }
    }
}

/// The title freed `[at, at + len)`: placed textures in it are not those
/// made there next (slots and lists that hold one keep it).
pub(crate) fn freed(at: u64, len: u64) {
    if let Some(map) = PLACED.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        map.retain(|(address, _), side| {
            let gone = *address >= at && *address < at + len;
            if gone {
                linger(side.clone());
            }
            !gone
        });
    }
}

/// A resource description from its 14 words (as the title lays it out).
pub(crate) fn desc_of(w: &[u32; 14]) -> ResourceDesc {
    ResourceDesc {
        dimension: w[0],
        alignment: u64::from(w[2]) | u64::from(w[3]) << 32,
        width: u64::from(w[4]) | u64::from(w[5]) << 32,
        height: w[6],
        depth_or_array_size: w[7] as u16,
        mip_levels: (w[7] >> 16) as u16,
        format: w[8],
        sample_count: w[9],
        sample_quality: w[10],
        layout: w[11],
        flags: w[12],
    }
}

fn upload(address: u64, desc: &ResourceDesc, side: &Arc<HostSide>, prelude: &mut crate::timeline::Prelude) {
    if side.card_written.load(Relaxed) {
        return;
    }
    let Some(layout) = super::texture_layout(desc) else { return };
    let plane = &layout.planes[0].layout;
    let size = plane.size;
    // Changed since the last upload? The pages tell for watched memory; a
    // digest of the bytes for the rest.
    let (n, pages) = crate::watch::pages::ask(address, size);
    let mut last = side.upload.lock().unwrap_or_else(PoisonError::into_inner);
    let unwatched = pages.contains(&u64::MAX);
    let newest = pages.iter().copied().filter(|&p| p != u64::MAX).max().unwrap_or(0);
    if last.0 != 0 && !unwatched && newest <= last.0 {
        return;
    }
    let mut tiled = vec![0u8; size as usize];
    if !read(address, &mut tiled) {
        // Part of it is not mapped (mid-stream): the texture keeps what it
        // shows, and the next submission that reads it tries again. Zeros
        // never go over a picture.
        PARTIAL.fetch_add(1, Relaxed);
        if last.0 == 0 {
            // Never uploaded: the list that asked shows it empty.
            faults::note(Fault::ShownBeforeUpload);
        }
        return;
    }
    let digest = unwatched.then(|| *blake3::hash(&tiled).as_bytes());
    if last.0 != 0 && unwatched && digest == last.1 {
        last.0 = n;
        return;
    }
    *last = (n, digest);
    drop(last);
    if let Err(why) = record_upload(&tiled, plane, side, prelude) {
        NOT_DETILED.fetch_add(1, Relaxed);
        static SAID: AtomicU64 = AtomicU64::new(0);
        if SAID.fetch_add(1, Relaxed) < 8 {
            tracing::warn!(%why, desc = ?desc, "a texture was not uploaded");
        }
    }
}

/// Reads title memory under the remap lock; false if any page could not be
/// read (zeros there, counted).
fn read(at: u64, into: &mut [u8]) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let _reading = crate::memory::reading();
    let mut done = 0usize;
    // SAFETY: our own process; the destination is ours.
    if unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, into.as_mut_ptr().cast(), into.len(), &mut done) } != 0 {
        return true;
    }
    let mut whole = true;
    let page = crate::watch::pages::PAGE as usize;
    let mut off = 0;
    while off < into.len() {
        let step = (page - (at as usize + off) % page).min(into.len() - off);
        // SAFETY: as above.
        let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), (at as usize + off) as *const _, into[off..].as_mut_ptr().cast(), step, &mut done) } != 0;
        if !ok {
            into[off..off + step].fill(0);
            faults::note(Fault::ReadUnmapped);
            whole = false;
        }
        off += step;
    }
    whole
}

/// Detiles every subresource into an upload buffer and records the copies
/// in a list of their own, sent before the submission.
fn record_upload(tiled: &[u8], layout: &mudskipper_formats::texture::Layout, side: &HostSide, prelude: &mut crate::timeline::Prelude) -> Result<(), String> {
    let host = crate::host::host().ok_or("no host device")?;
    // SAFETY: a plain query of a live resource.
    let desc = unsafe { side.resource.GetDesc() };
    let count = side.mips * side.slices;
    let mut footprints = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); count as usize];
    let mut rows = vec![0u32; count as usize];
    let mut total = 0u64;
    // SAFETY: the outputs hold `count` entries.
    unsafe { host.device.GetCopyableFootprints(&desc, 0, count, 0, Some(footprints.as_mut_ptr()), Some(rows.as_mut_ptr()), None, Some(&mut total)) };
    let upload = upload_buffer(&host.device, total)?;
    let mut mapped = std::ptr::null_mut();
    // SAFETY: an upload buffer, mapped while we fill it.
    unsafe { upload.Map(0, None, Some(&mut mapped)) }.map_err(|e| e.to_string())?;
    // SAFETY: the mapping holds `total` bytes.
    let linear = unsafe { std::slice::from_raw_parts_mut(mapped.cast::<u8>(), total as usize) };
    for slice in 0..side.slices {
        for mip in 0..side.mips {
            let k = (mip + slice * side.mips) as usize;
            let f = &footprints[k];
            let row_pitch = f.Footprint.RowPitch as usize;
            let depth_pitch = row_pitch * rows[k] as usize;
            let start = f.Offset as usize;
            let end = start + depth_pitch * f.Footprint.Depth as usize;
            layout.detile(tiled, mip, slice, &mut linear[start..end], row_pitch, depth_pitch).map_err(|e| format!("{e:?} at mip {mip} slice {slice}"))?;
        }
    }
    // SAFETY: done writing.
    unsafe { upload.Unmap(0, None) };
    let recorder = crate::translate::Recorder::take(prelude.kind).map_err(|e| e.to_string())?;
    let list = &recorder.list;
    // SAFETY: recording into our own open list; the resources live until it ran.
    unsafe {
        if let Some(b) = crate::record::transition_on(prelude.kind, &side.resource, side.rest, D3D12_RESOURCE_STATE_COPY_DEST) {
            list.ResourceBarrier(&[b]);
        }
        for (k, f) in footprints.iter().enumerate() {
            let dst = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&side.resource),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: k as u32 },
            };
            let src = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&upload),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *f },
            };
            list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
        }
        if let Some(b) = crate::record::transition_on(prelude.kind, &side.resource, D3D12_RESOURCE_STATE_COPY_DEST, side.rest) {
            list.ResourceBarrier(&[b]);
        }
        list.Close().map_err(|e| e.to_string())?;
    }
    use windows::core::Interface;
    prelude.lists.push(recorder.list.cast().map_err(|e| e.to_string())?);
    prelude.keep.push(Box::new((crate::translate::Kept(Some(recorder)), SendBuffer(upload))));
    UPLOADS.fetch_add(1, Relaxed);
    UPLOADED_BYTES.fetch_add(total, Relaxed);
    Ok(())
}

/// An upload buffer kept until its copies ran.
struct SendBuffer(#[allow(dead_code)] ID3D12Resource);
// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for SendBuffer {}

fn upload_buffer(device: &ID3D12Device, size: u64) -> Result<ID3D12Resource, String> {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(256),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation on a live device.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_GENERIC_READ, None, &mut made) }.map_err(|e| e.to_string())?;
    made.ok_or_else(|| "no upload buffer".into())
}

/// Host sides of released resources, by the present count they may go at.
type Held = Box<dyn std::any::Any + Send + Sync>;

static LINGERING: Mutex<Vec<(u64, Held)>> = Mutex::new(Vec::new());

/// Presents a released resource's host side outlives its release by: every
/// list naming it was sent and ran by then (lists also hold what they name).
const LINGER_PRESENTS: u64 = 3;

pub(crate) fn linger(side: Arc<HostSide>) {
    linger_any(Box::new(side));
}

/// Keeps anything the card may still read for [`LINGER_PRESENTS`] presents.
pub(crate) fn linger_any(held: Held) {
    let at = crate::watch::frames::presents() + LINGER_PRESENTS;
    LINGERING.lock().unwrap_or_else(PoisonError::into_inner).push((at, held));
}

/// At each present: host sides whose time came are let go.
pub(crate) fn presented() {
    let now = crate::watch::frames::presents();
    LINGERING.lock().unwrap_or_else(PoisonError::into_inner).retain(|(at, _)| *at > now);
}

/// The scene plane's card copy for the present: texture, size, state.
pub(crate) fn for_present(resource: This) -> Option<(ID3D12Resource, u32, u32, u32)> {
    if resource.is_null() {
        return None;
    }
    let side = side(resource)?;
    Some((side.resource.clone(), side.width, side.height, side.rest.0 as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc(format: u32, flags: u32) -> ResourceDesc {
        ResourceDesc { dimension: 3, alignment: 0, width: 64, height: 64, depth_or_array_size: 1, mip_levels: 1, format, sample_count: 1, sample_quality: 0, layout: 0, flags }
    }

    #[test]
    fn host_formats_follow_the_rules() {
        // Console 16-bit depth with stencil: the 24-bit typeless family.
        assert_eq!(host_desc(&desc(118, DEPTH_STENCIL)).0, 44);
        // Plain depth: typeless so shaders can read it.
        assert_eq!(host_desc(&desc(40, DEPTH_STENCIL)).0, 39);
        // sRGB written as unordered access: typeless.
        assert_eq!(host_desc(&desc(29, UNORDERED)).0, 27);
        // A texture the title fills keeps its format and fills.
        assert_eq!(host_desc(&desc(71, 0)), (71, 0));
        assert_eq!(rest_for(DEPTH_STENCIL), D3D12_RESOURCE_STATE_DEPTH_READ | D3D12_RESOURCE_STATE_ALL_SHADER_RESOURCE);
    }
}
