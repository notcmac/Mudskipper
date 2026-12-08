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

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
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
    /// What its last upload took.
    upload: Mutex<Upload>,
    /// The first level the card holds the title's picture from ([`NONE`]:
    /// none uploaded yet). Slots show no larger level than this until it
    /// is there (the old picture, at less detail, meanwhile).
    from: AtomicU32,
    /// The present it was last asked for (the budget lets idle ones go).
    pub(crate) used: AtomicU64,
    /// In a block's memory another texture may have used: an aliasing
    /// barrier before its first upload.
    fresh: AtomicBool,
    /// Card bytes it takes.
    bytes: u64,
    /// Its piece of a texture block (given back after the resource goes).
    #[allow(dead_code)]
    piece: Option<super::blocks::Piece>,
}

/// No level uploaded.
pub(crate) const NONE: u32 = u32::MAX;

/// What a texture's last upload took: the page asking, the digest of
/// memory the kernel does not watch, the present of the last look at such
/// memory, and the first level read.
#[derive(Default)]
struct Upload {
    asked: u64,
    digest: Option<[u8; 32]>,
    checked: u64,
    first: u32,
    /// The present a read last found part of it unmapped.
    partial: u64,
}

impl HostSide {
    /// The first level the card holds the title's picture from.
    pub(crate) fn from(&self) -> u32 {
        self.from.load(Relaxed)
    }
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
    let fills = flags == 0;
    // Textures the title fills: a piece of a block where one fits (an
    // allocation of its own takes some 0.3 ms on an RX 7900 XTX whatever
    // its size), else memory of their own.
    let placed = (fills && d.SampleDesc.Count == 1).then(|| super::blocks::place(&host.device, &d, rest)).flatten();
    let fresh = placed.is_some();
    // SAFETY: a plain query.
    let bytes = unsafe { host.device.GetResourceAllocationInfo(0, &[d]) }.SizeInBytes;
    let (resource, piece) = match placed {
        Some((r, p)) => (r, Some(p)),
        None => {
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let mut resource: Option<ID3D12Resource> = None;
            // SAFETY: plain creation on a live device.
            unsafe { host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &d, rest, None, &mut resource) }
                .map_err(|e| format!("the card refused it: {e}"))?;
            (resource.ok_or("no texture")?, None)
        }
    };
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
        fills,
        card_written: std::sync::atomic::AtomicBool::new(false),
        upload: Mutex::new(Upload::default()),
        from: AtomicU32::new(NONE),
        used: AtomicU64::new(crate::watch::frames::presents()),
        fresh: AtomicBool::new(fresh),
        bytes,
        piece,
    })
}

/// The step that brings the texture at `address` described by `desc` up to
/// date on the card from level `first` before a submission that reads it,
/// if the title fills it: run on the submit thread, it records the upload
/// in a list sent first. `before_card`: the card writes it next (a copy's
/// destination), so it starts from the title's picture even though it is
/// marked card-written already.
pub(crate) fn upload_step(address: u64, desc: &ResourceDesc, side: &Arc<HostSide>, first: u32, before_card: bool) -> Option<crate::timeline::Before> {
    side.used.store(crate::watch::frames::presents(), Relaxed);
    if !side.fills || address == 0 || (side.card_written.load(Relaxed) && !before_card) {
        return None;
    }
    let (desc, side) = (*desc, side.clone());
    Some(Box::new(move |prelude: &mut crate::timeline::Prelude| upload(address, &desc, &side, first, before_card, prelude)))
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

fn upload(address: u64, desc: &ResourceDesc, side: &Arc<HostSide>, first: u32, before_card: bool, prelude: &mut crate::timeline::Prelude) {
    if side.card_written.load(Relaxed) && !before_card {
        return;
    }
    let Some(layout) = super::texture_layout(desc) else { return };
    let plane = &layout.planes[0].layout;
    // The title holds a texture's levels from the one a view shows down;
    // the memory of the larger ones is the next texture's, or nothing. The
    // mip tail is one block: from its first level costs no more.
    let first = if levels() { first.min(plane.first_tail_mip).min(side.mips.saturating_sub(1)) } else { 0 };
    let len = plane.bytes_from(first);
    let had = side.from.load(Relaxed);
    let now = crate::watch::frames::presents();
    // Changed since the last upload? The pages tell for watched memory; a
    // digest of the bytes for the rest, looked at once a frame.
    let (n, pages) = crate::watch::pages::ask(address, len);
    let mut last = side.upload.lock().unwrap_or_else(PoisonError::into_inner);
    let unwatched = pages.contains(&u64::MAX);
    let newest = pages.iter().copied().filter(|&p| p != u64::MAX).max().unwrap_or(0);
    let covered = had != NONE && had <= first && !before_card;
    if covered && !unwatched && newest <= last.asked {
        return;
    }
    if covered && unwatched && last.checked == now && once_a_frame() {
        return;
    }
    if had != NONE && last.partial == now && once_a_frame() {
        // Mid-stream: tried this frame; the slots show what is up.
        return;
    }
    let mut tiled = vec![0u8; len as usize];
    let readable = read(address, &mut tiled);
    let mut from = first;
    if readable < len {
        // Part of it is not mapped (mid-stream): the levels that are there
        // go up; the rest keep what they show, and the next submission that
        // reads them tries again. Zeros never go over a picture.
        PARTIAL.fetch_add(1, Relaxed);
        last.partial = now;
        match (first..side.mips).find(|&f| plane.bytes_from(f) <= readable) {
            Some(f) if levels() => from = f,
            _ => {
                if had == NONE {
                    // Never uploaded: the list that asked shows it empty.
                    faults::note(Fault::ShownBeforeUpload);
                }
                return;
            }
        }
    }
    let digest = unwatched.then(|| *blake3::hash(&tiled[..plane.bytes_from(from) as usize]).as_bytes());
    last.checked = now;
    if covered && unwatched && digest == last.digest && last.first == from {
        last.asked = n;
        return;
    }
    *last = Upload { asked: n, digest, checked: now, first: from, partial: last.partial };
    drop(last);
    match record_upload(&tiled, plane, side, from, prelude) {
        Ok(()) => {
            let shown = had.min(from);
            side.from.store(shown, Relaxed);
            if shown < had && had != NONE {
                // Slots held at less detail show the new levels now.
                crate::descriptor::host::changed();
            }
        }
        Err(why) => {
            NOT_DETILED.fetch_add(1, Relaxed);
            static SAID: AtomicU64 = AtomicU64::new(0);
            if SAID.fetch_add(1, Relaxed) < 8 {
                tracing::warn!(%why, desc = ?desc, "a texture was not uploaded");
            }
        }
    }
}

/// Uploads from the first level a view shows, slots held on the levels
/// the card has (`MUD_TEXTURE_LEVELS`, on; `=0`: whole textures, as
/// before).
pub(crate) fn levels() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_TEXTURE_LEVELS").is_none_or(|v| v != "0"))
}

/// Memory nothing watches is read and hashed at most once a frame per
/// texture (`MUD_TEXTURE_CHECK_ONCE`, on; `=0`: at every submission).
fn once_a_frame() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_TEXTURE_CHECK_ONCE").is_none_or(|v| v != "0"))
}

/// Reads title memory under the remap lock; the bytes read from the start
/// before the first page that could not be (all of them: `into.len()`).
/// Pages that could not be read are zeros (counted).
fn read(at: u64, into: &mut [u8]) -> u64 {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let _reading = crate::memory::reading();
    let mut done = 0usize;
    // SAFETY: our own process; the destination is ours.
    if unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, into.as_mut_ptr().cast(), into.len(), &mut done) } != 0 {
        return into.len() as u64;
    }
    let mut prefix = None;
    let page = crate::watch::pages::PAGE as usize;
    let mut off = 0;
    while off < into.len() {
        let step = (page - (at as usize + off) % page).min(into.len() - off);
        // SAFETY: as above.
        let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), (at as usize + off) as *const _, into[off..].as_mut_ptr().cast(), step, &mut done) } != 0;
        if !ok {
            into[off..off + step].fill(0);
            faults::note(Fault::ReadUnmapped);
            prefix.get_or_insert(off as u64);
        }
        off += step;
    }
    prefix.unwrap_or(into.len() as u64)
}

/// Detiles every subresource from level `from` into an upload buffer and
/// records the copies in a list of their own, sent before the submission.
fn record_upload(tiled: &[u8], layout: &mudskipper_formats::texture::Layout, side: &HostSide, from: u32, prelude: &mut crate::timeline::Prelude) -> Result<(), String> {
    let host = crate::host::host().ok_or("no host device")?;
    // SAFETY: a plain query of a live resource.
    let desc = unsafe { side.resource.GetDesc() };
    let count = side.mips * side.slices;
    let mut footprints = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); count as usize];
    let mut rows = vec![0u32; count as usize];
    // SAFETY: the outputs hold `count` entries.
    unsafe { host.device.GetCopyableFootprints(&desc, 0, count, 0, Some(footprints.as_mut_ptr()), Some(rows.as_mut_ptr()), None, None) };
    // The subresources that go up, packed one after another.
    let mut packed = Vec::new();
    let mut total = 0u64;
    for slice in 0..side.slices {
        for mip in from..side.mips {
            let k = (mip + slice * side.mips) as usize;
            let mut f = footprints[k];
            let bytes = u64::from(f.Footprint.RowPitch) * u64::from(rows[k]) * u64::from(f.Footprint.Depth);
            f.Offset = total;
            total = (total + bytes).next_multiple_of(u64::from(D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT));
            packed.push((k as u32, mip, slice, f, rows[k]));
        }
    }
    if packed.is_empty() {
        return Ok(());
    }
    let upload = upload_buffer(&host.device, total)?;
    let mut mapped = std::ptr::null_mut();
    // SAFETY: an upload buffer, mapped while we fill it.
    unsafe { upload.Map(0, None, Some(&mut mapped)) }.map_err(|e| e.to_string())?;
    // SAFETY: the mapping holds `total` bytes.
    let linear = unsafe { std::slice::from_raw_parts_mut(mapped.cast::<u8>(), total as usize) };
    for (_, mip, slice, f, rows) in &packed {
        let row_pitch = f.Footprint.RowPitch as usize;
        let depth_pitch = row_pitch * *rows as usize;
        let start = f.Offset as usize;
        let end = start + depth_pitch * f.Footprint.Depth as usize;
        layout.detile(tiled, *mip, *slice, &mut linear[start..end], row_pitch, depth_pitch).map_err(|e| format!("{e:?} at mip {mip} slice {slice}"))?;
    }
    // SAFETY: done writing.
    unsafe { upload.Unmap(0, None) };
    let recorder = crate::translate::Recorder::take(prelude.kind).map_err(|e| e.to_string())?;
    let list = &recorder.list;
    // SAFETY: recording into our own open list; the resources live until it ran.
    unsafe {
        if side.fresh.swap(false, Relaxed) && prelude.kind != D3D12_COMMAND_LIST_TYPE_COPY.0 as u32 {
            // First use of block memory another texture had.
            list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_ALIASING,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Aliasing: std::mem::ManuallyDrop::new(D3D12_RESOURCE_ALIASING_BARRIER { pResourceBefore: std::mem::ManuallyDrop::new(None), pResourceAfter: std::mem::transmute_copy(&side.resource) }),
                },
            }]);
        }
        if let Some(b) = crate::record::transition_on(prelude.kind, &side.resource, side.rest, D3D12_RESOURCE_STATE_COPY_DEST) {
            list.ResourceBarrier(&[b]);
        }
        for (k, _, _, f, _) in &packed {
            let dst = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&side.resource),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: *k },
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
    if now.is_multiple_of(30) {
        let_go_idle(now);
    }
}

/// Card memory in use past this share of the budget lets idle textures go,
/// down to [`DRAIN`] (the old engine's lines: 85 % to sweep).
const OVER: f64 = 0.85;
const DRAIN: f64 = 0.80;
/// Presents a texture must go unasked before it may go.
const IDLE_PRESENTS: u64 = 120;

static LET_GO: AtomicU64 = AtomicU64::new(0);

/// Textures let go for room, for the log.
pub(crate) fn let_go() -> u64 {
    LET_GO.load(Relaxed)
}

/// Keeps card memory under the line (`MUD_TEXTURE_BUDGET`, on; `=0` off):
/// over it, textures the title fills that nothing but their owner holds (no
/// slot, no list) and nobody asked for in [`IDLE_PRESENTS`] go, the least
/// recently asked first. Their next use makes them anew and uploads the
/// title's memory again. Textures the card wrote never go (their picture is
/// only on the card).
fn let_go_idle(now: u64) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("MUD_TEXTURE_BUDGET").is_none_or(|v| v != "0")) {
        return;
    }
    let Some([budget, used, _, _]) = crate::host::host().and_then(|h| h.video_memory()) else { return };
    if budget == 0 || (used as f64) < OVER * budget as f64 {
        return;
    }
    let mut want = used.saturating_sub((DRAIN * budget as f64) as u64);
    let idle = |side: &Arc<HostSide>| {
        Arc::strong_count(side) == 1 && side.fills && !side.card_written.load(Relaxed) && side.used.load(Relaxed) + IDLE_PRESENTS <= now
    };
    // Who may go: (last asked, bytes, where).
    enum Owner {
        Placed((u64, [u32; 14])),
        Resource(usize),
    }
    let mut may = Vec::new();
    if let Some(map) = PLACED.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
        for (key, side) in map {
            if idle(side) {
                may.push((side.used.load(Relaxed), side.bytes, Owner::Placed(*key)));
            }
        }
    }
    super::each(|r| {
        if let Some(side) = r.host.lock().unwrap_or_else(PoisonError::into_inner).as_ref()
            && idle(side)
        {
            may.push((side.used.load(Relaxed), side.bytes, Owner::Resource(std::ptr::from_ref(r) as usize)));
        }
    });
    may.sort_by_key(|m| m.0);
    // The least recently asked, until enough would go.
    let mut placed = Vec::new();
    let mut owned = std::collections::HashSet::new();
    for (_, bytes, owner) in may {
        if want == 0 {
            break;
        }
        want = want.saturating_sub(bytes);
        match owner {
            Owner::Placed(key) => placed.push(key),
            Owner::Resource(r) => {
                owned.insert(r);
            }
        }
    }
    let mut gone = 0u64;
    if let Some(map) = PLACED.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        for key in placed {
            if let Some(side) = map.remove(&key) {
                linger(side);
                gone += 1;
            }
        }
    }
    if !owned.is_empty() {
        super::each(|r| {
            if owned.contains(&(std::ptr::from_ref(r) as usize))
                && let Some(side) = r.host.lock().unwrap_or_else(PoisonError::into_inner).take()
            {
                linger(side);
                gone += 1;
            }
        });
    }
    if gone > 0 {
        LET_GO.fetch_add(gone, Relaxed);
        crate::descriptor::host::changed();
        tracing::info!(gone, used_mib = used >> 20, budget_mib = budget >> 20, "idle textures let go for room");
    }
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
