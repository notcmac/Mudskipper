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
    /// The title's own format (stand-ins applied): what views with no format
    /// of their own read and write a typeless copy as.
    pub(crate) title_format: u32,
    /// What its last upload took.
    upload: Mutex<Upload>,
    /// The first level the card holds the title's picture from ([`NONE`]:
    /// none uploaded yet). Slots show no larger level than this until it
    /// is there (the old picture, at less detail, meanwhile).
    from: AtomicU32,
    /// The present it was last asked for (the budget lets idle ones go).
    pub(crate) used: AtomicU64,
    /// When it was last asked for (milliseconds), for the same.
    used_ms: AtomicU64,
    /// A placed texture whose memory the title used for another, or freed:
    /// slots that still show it let it go ([`crate::descriptor::host::release_retired`]).
    pub(crate) retired: AtomicBool,
    /// Filled with zeros while its first upload waits.
    zeroed: AtomicBool,
    /// In a block's memory another texture may have used: an aliasing
    /// barrier before its first upload.
    fresh: AtomicBool,
    /// Card bytes it takes.
    bytes: u64,
    /// A depth texture the title writes through unordered views: the
    /// colour texture those views write, and which side is newer.
    pub(crate) twin: Option<Arc<HostSide>>,
    pub(crate) newer: std::sync::atomic::AtomicU8,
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
    /// What it holds (description, first level, bytes), for the kept
    /// cache's estimate.
    content: Option<[u8; 32]>,
    /// When it last went up (milliseconds): memory still being remapped
    /// waits to settle at most [`SETTLE_MAX_MS`] after it.
    at_ms: u64,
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
    // A target of the sRGB families: typeless, so each target view writes
    // in its own format. The title draws into an sRGB texture through a
    // linear view (its pipelines name the linear format); a typed copy
    // made every such view sRGB and the picture washed out (2026-12-08).
    if flags & RENDER_TARGET != 0 && srgb_target_views() && SRGB.iter().any(|&(s, l)| s == format || l == format) {
        format = family(format);
    }
    // The host refuses depth targets that are also unordered-access (the
    // title's shadow maps ask for it): a colour twin takes those writes.
    let flags = if flags & DEPTH_STENCIL != 0 { flags & !UNORDERED } else { flags };
    (format, flags)
}

/// The colour format of a depth texture's twin: the depth copy's own
/// typeless format where a colour texture can hold it (32 and 16 bits; a
/// 24-bit plane has no colour twin).
fn twin_format(typeless: u32) -> Option<u32> {
    matches!(typeless, 39 | 53).then_some(typeless)
}

/// Depth textures the title also writes through unordered views get a
/// colour twin (`MUD_DEPTH_TWINS`, on; `=0`: such views are null).
fn depth_twins() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_DEPTH_TWINS").is_none_or(|v| v != "0"))
}

/// Views placed in a target's memory show the target (`MUD_TARGET_ALIASES`,
/// on; `=0`: they read title memory, which the target never reached: the
/// old engine's packed light read black that way).
pub(crate) fn aliases() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_TARGET_ALIASES").is_none_or(|v| v != "0"))
}

/// Which side of a depth texture and its twin holds the newest picture.
pub(crate) const SAME: u8 = 0;
pub(crate) const DEPTH_NEWER: u8 = 1;
pub(crate) const TWIN_NEWER: u8 = 2;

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
    let twin = if desc.flags & DEPTH_STENCIL != 0 && desc.flags & UNORDERED != 0 && depth_twins() {
        match twin_format(format) {
            Some(f) => {
                // The same texture in colour, written through unordered views.
                let mut t = *desc;
                t.flags = UNORDERED;
                t.format = f;
                let made = make(&t).map(Arc::new);
                if let Err(why) = &made {
                    tracing::warn!(%why, "a depth texture's colour twin was refused");
                }
                made.ok()
            }
            None => {
                static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if !SAID.swap(true, Relaxed) {
                    tracing::warn!(format, "a depth texture with stencil is written through unordered views: no colour twin holds its plane; those views are null");
                }
                None
            }
        }
    } else {
        None
    };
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
        title_format: target_format(pc_format(desc.format)),
        upload: Mutex::new(Upload::default()),
        from: AtomicU32::new(NONE),
        used: AtomicU64::new(crate::watch::frames::presents()),
        used_ms: AtomicU64::new(crate::watch::frames::millis()),
        retired: AtomicBool::new(false),
        zeroed: AtomicBool::new(false),
        fresh: AtomicBool::new(fresh),
        bytes,
        twin,
        newer: std::sync::atomic::AtomicU8::new(SAME),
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
    side.used_ms.store(crate::watch::frames::millis(), Relaxed);
    if !side.fills || address == 0 || (side.card_written.load(Relaxed) && !before_card) {
        return None;
    }
    let (desc, side) = (*desc, side.clone());
    Some(Box::new(move |prelude: &mut crate::timeline::Prelude| upload(address, &desc, &side, first, before_card, prelude)))
}

/// Textures placed by address with no resource object (placed views,
/// device 0x230), one per address and description, with the bytes of title
/// memory each covers; in address order.
type Placed = std::collections::BTreeMap<(u64, [u32; 14]), (Arc<HostSide>, u64)>;
static PLACED: Mutex<Option<Placed>> = Mutex::new(None);

/// Placed textures made over memory an older one of another shape covers
/// let the older go (`MUD_PLACED_REPLACE`, on; `=0` off): the title's
/// streaming reuses its pools without freeing them, and the old texture's
/// picture is gone from that memory. Without this a loading screen piled up
/// 53,676 textures and filled the card. Views of the same shape in another
/// format (aliases the title reads side by side) stay.
fn placed_replace() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_PLACED_REPLACE").is_none_or(|v| v != "0"))
}

/// The words that give a placed texture's shape: dimension, width, height,
/// depth or array size with levels.
fn shape_of(w: &[u32; 14]) -> [u32; 5] {
    [w[0], w[4], w[5], w[6], w[7]]
}

/// Older entries of `map` that `[address, address + len)` of `shape` covers
/// in part or whole and that have another shape. Entries before `address`
/// are looked at back to [`REPLACE_LOOK_BACK`] of them.
fn replaced<V>(map: &std::collections::BTreeMap<(u64, [u32; 14]), (V, u64)>, address: u64, len: u64, shape: [u32; 5]) -> Vec<(u64, [u32; 14])> {
    const REPLACE_LOOK_BACK: usize = 64;
    let end = address.saturating_add(len.max(1));
    let after = map.range((address, [0; 14])..(end, [0; 14]));
    let before = map.range(..(address, [0; 14])).rev().take(REPLACE_LOOK_BACK).filter(|((a, _), (_, l))| a.saturating_add(*l) > address);
    after.chain(before).filter(|((_, w), _)| shape_of(w) != shape).map(|(k, _)| *k).collect()
}

/// The host texture for a view of title-placed memory at `address` whose
/// resource description is `words` (filler words 1 and 13 blanked).
pub(crate) fn placed(address: u64, words: &[u32; 14]) -> Option<(Arc<HostSide>, ResourceDesc)> {
    let desc = desc_of(words);
    let mut map = PLACED.lock().unwrap_or_else(PoisonError::into_inner);
    let map = map.get_or_insert_with(Default::default);
    if let Some((side, _)) = map.get(&(address, *words)) {
        return Some((side.clone(), desc));
    }
    match make(&desc) {
        Ok(side) => {
            let side = Arc::new(side);
            let len = super::layout::footprint(&desc).map_or(0, |f| f.size);
            if placed_replace() {
                for key in replaced(map, address, len, shape_of(words)) {
                    if let Some((old, _)) = map.remove(&key) {
                        old.retired.store(true, Relaxed);
                        RETIRED.fetch_add(1, Relaxed);
                        linger(old);
                        REPLACED.fetch_add(1, Relaxed);
                    }
                }
            }
            map.insert((address, *words), (side.clone(), len));
            Some((side, desc))
        }
        Err(why) => {
            tracing::error!(%why, ?desc, "a placed texture has no host copy");
            faults::note(Fault::DeviceError);
            None
        }
    }
}

static REPLACED: AtomicU64 = AtomicU64::new(0);
/// Placed textures retired so far; the sweep frees slots when it moved.
static RETIRED: AtomicU64 = AtomicU64::new(0);

/// Placed textures let go for a newer one over their memory, and those
/// held now, for the log.
pub(crate) fn placed_counts() -> (u64, usize) {
    let held = PLACED.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map_or(0, Placed::len);
    (REPLACED.load(Relaxed), held)
}

/// The title freed `[at, at + len)`: placed textures in it are not those
/// made there next (slots and lists that hold one keep it).
pub(crate) fn freed(at: u64, len: u64) {
    if let Some(map) = PLACED.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        map.retain(|(address, _), (side, _)| {
            let gone = *address >= at && *address < at + len;
            if gone {
                side.retired.store(true, Relaxed);
                RETIRED.fetch_add(1, Relaxed);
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
    let _textures = PartTime(std::time::Instant::now());
    // Out of upload time this frame: put off before any look at memory
    // (asking the kernel about 90,000 waiting textures a frame took longer
    // than the uploads).
    if !before_card && !upload_time_left(now, upload_ms()) {
        UPLOAD_PUT_OFF.fetch_add(1, Relaxed);
        if had == NONE && side.piece.is_some() && !side.zeroed.swap(true, Relaxed) {
            // Never uploaded, in block memory another texture had: zeros
            // until its turn comes.
            let _ = record_upload(None, plane, side, first, prelude);
        }
        return;
    }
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
    if covered && unwatched && recheck_on() {
        match crate::watch::pages::newest_forget_since(address, len, last.asked) {
            None if !recheck_due(now, last.checked, len) => return,
            Some((_, forgot)) if settling(crate::watch::frames::millis(), forgot, last.at_ms) => {
                SETTLING.fetch_add(1, Relaxed);
                return;
            }
            _ => {}
        }
    }
    if had != NONE && last.partial == now && once_a_frame() {
        // Mid-stream: tried this frame; the slots show what is up.
        return;
    }
    let _spent = Spent(now, std::time::Instant::now());
    // The read's buffer is the thread's own, kept between uploads
    // (`MUD_STAGING_RING`; `read` fills every byte of it).
    let mut buffer = if super::staging::on() { TILED.take() } else { Vec::new() };
    if buffer.len() < len as usize {
        buffer.resize(len as usize, 0);
    }
    let tiled = &mut buffer[..len as usize];
    let readable = read(address, tiled);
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
                TILED.set(buffer);
                return;
            }
        }
    }
    let digest = unwatched.then(|| *blake3::hash(&tiled[..plane.bytes_from(from) as usize]).as_bytes());
    last.checked = now;
    if covered && unwatched && digest == last.digest && last.first == from {
        last.asked = n;
        TILED.set(buffer);
        return;
    }
    let content = kept_estimate().then(|| {
        let mut h = blake3::Hasher::new();
        h.update(format!("{desc:?} {from}").as_bytes());
        h.update(&tiled[..plane.bytes_from(from) as usize]);
        *h.finalize().as_bytes()
    });
    if had == NONE
        && let Some(c) = content
    {
        would_keep(&c, plane.bytes_from(from));
    }
    *last = Upload { asked: n, digest, checked: now, first: from, partial: last.partial, content, at_ms: crate::watch::frames::millis() };
    drop(last);
    let recorded = record_upload(Some(tiled), plane, side, from, prelude);
    if buffer.len() <= KEEP_TILED {
        TILED.set(buffer);
    }
    match recorded {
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
/// `MUD_TEXTURE_RECHECK` (on; `=0` off): a texture in memory the kernel
/// does not watch (the page pool the title streams into) is read and
/// digested again at once after its memory was remapped or freed, else at
/// most every [`RECHECK_EVERY`] presents and within [`RECHECK_BUDGET`] bytes a
/// present. Read and digested every frame, the loading screen's tens of
/// thousands of textures took the frame to seconds (2026-12-08).
/// `MUD_SRGB_TARGET_VIEWS` (on; `=0` off): targets of the sRGB families get
/// typeless copies, and views with no format of their own use the title's.
pub(crate) fn srgb_target_views() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_SRGB_TARGET_VIEWS").is_none_or(|v| v != "0"))
}

impl HostSide {
    /// The format a view that names none reads or writes this copy in:
    /// the title's, where the copy is its typeless family; else none (0).
    pub(crate) fn default_view_format(&self) -> u32 {
        let typeless = family(self.format) == self.format;
        if srgb_target_views() && typeless && self.title_format != self.format && family(self.title_format) == self.format { self.title_format } else { 0 }
    }
}

fn recheck_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_TEXTURE_RECHECK").is_none_or(|v| v != "0"))
}

const RECHECK_EVERY: u64 = 16;
const RECHECK_BUDGET: u64 = 256 << 20;

/// Whether a texture of `len` bytes last checked at present `checked` is
/// checked again now (present `now`): old enough, and this present's budget
/// has room (a texture larger than the whole budget goes when it is fresh).
fn recheck_due(now: u64, checked: u64, len: u64) -> bool {
    static SPENT: Mutex<(u64, u64)> = Mutex::new((0, 0));
    if now.saturating_sub(checked) < RECHECK_EVERY {
        return false;
    }
    let mut spent = SPENT.lock().unwrap_or_else(PoisonError::into_inner);
    if spent.0 != now {
        *spent = (now, 0);
    }
    if spent.1 > 0 && spent.1 + len > RECHECK_BUDGET {
        RECHECK_PUT_OFF.fetch_add(1, Relaxed);
        return false;
    }
    spent.1 += len;
    true
}

static RECHECK_PUT_OFF: AtomicU64 = AtomicU64::new(0);

/// Memory the title is still remapping (it streams a texture in over many
/// page-mapping calls, each of which forgets part of it) is read again once
/// no remap touched it for [`SETTLE_MS`], or [`SETTLE_MAX_MS`] after its
/// last upload at the latest (`MUD_TEXTURE_SETTLE`, on; `=0`: at once).
/// Read at every remap, a 16 MiB texture streamed in 64 KiB pages went up
/// some 256 times: 16 GB read in a loading screen (2026-12-08).
const SETTLE_MS: u64 = 100;
const SETTLE_MAX_MS: u64 = 1000;
static SETTLING: AtomicU64 = AtomicU64::new(0);

fn settling(now_ms: u64, forgot_ms: u64, uploaded_ms: u64) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_TEXTURE_SETTLE").is_none_or(|v| v != "0"))
        && now_ms.saturating_sub(forgot_ms) < SETTLE_MS
        && now_ms.saturating_sub(uploaded_ms) < SETTLE_MAX_MS
}

/// Re-reads put off while memory settled, for the log.
pub(crate) fn settled_put_off() -> u64 {
    SETTLING.load(Relaxed)
}

/// Texture checks put off to a later present by the budget.
pub(crate) fn rechecks_put_off() -> u64 {
    RECHECK_PUT_OFF.load(Relaxed)
}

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
/// `tiled`: the title's bytes; none: zeros from a buffer nobody writes
/// (a texture whose upload was put off shows nothing, not the texels of
/// the texture its block memory held before).
fn record_upload(tiled: Option<&[u8]>, layout: &mudskipper_formats::texture::Layout, side: &HostSide, from: u32, prelude: &mut crate::timeline::Prelude) -> Result<(), String> {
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
    let Some(tiled) = tiled else { return record_zeros(&host.device, side, &packed, total, prelude) };
    // Room in a staging buffer used again, else an upload buffer of its own.
    let mut room = if super::staging::on() { super::staging::take(&host.device, total) } else { None };
    let (upload, base) = match &room {
        Some(r) => (r.buffer().clone(), r.offset),
        None => (upload_buffer(&host.device, total)?, 0),
    };
    let linear: &mut [u8] = match room.as_mut() {
        Some(r) => r.bytes(),
        None => {
            let mut mapped = std::ptr::null_mut();
            // SAFETY: an upload buffer, mapped while we fill it.
            unsafe { upload.Map(0, None, Some(&mut mapped)) }.map_err(|e| e.to_string())?;
            // SAFETY: the mapping holds `total` bytes.
            unsafe { std::slice::from_raw_parts_mut(mapped.cast::<u8>(), total as usize) }
        }
    };
    for (_, mip, slice, f, rows) in &packed {
        let row_pitch = f.Footprint.RowPitch as usize;
        let depth_pitch = row_pitch * *rows as usize;
        let start = f.Offset as usize;
        let end = start + depth_pitch * f.Footprint.Depth as usize;
        layout.detile(tiled, *mip, *slice, &mut linear[start..end], row_pitch, depth_pitch).map_err(|e| format!("{e:?} at mip {mip} slice {slice}"))?;
    }
    if room.is_none() {
        // SAFETY: done writing.
        unsafe { upload.Unmap(0, None) };
    }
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
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT { Offset: f.Offset + base, Footprint: f.Footprint },
                },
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
    prelude.keep.push(Box::new((crate::translate::Kept(Some(recorder)), SendBuffer(upload), room)));
    UPLOADS.fetch_add(1, Relaxed);
    UPLOADED_BYTES.fetch_add(total, Relaxed);
    Ok(())
}

thread_local! {
    /// The submit thread's buffer for title bytes being uploaded.
    static TILED: std::cell::Cell<Vec<u8>> = const { std::cell::Cell::new(Vec::new()) };
}

/// The most bytes the thread's upload buffer keeps between uploads.
const KEEP_TILED: usize = 64 << 20;

/// An upload buffer kept until its copies ran.
/// The subresources of `packed` filled from [`ZEROS`].
fn record_zeros(device: &ID3D12Device, side: &HostSide, packed: &[(u32, u32, u32, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, u32)], total: u64, prelude: &mut crate::timeline::Prelude) -> Result<(), String> {
    static ZEROS: std::sync::OnceLock<Option<SendBuffer>> = std::sync::OnceLock::new();
    if total > ZEROS_BYTES {
        return Err("larger than the zero buffer".into());
    }
    // An upload buffer is zeroed when made and never written.
    let Some(zeros) = ZEROS.get_or_init(|| upload_buffer(device, ZEROS_BYTES).ok().map(SendBuffer)) else { return Err("no zero buffer".into()) };
    if prelude.zeros.is_none() {
        prelude.zeros = Some(crate::translate::Recorder::take(prelude.kind).map_err(|e| e.to_string())?);
    }
    let Some(recorder) = prelude.zeros.as_ref() else { return Err("no list".into()) };
    let list = &recorder.list;
    // SAFETY: recording into our own open list; the buffer lives for the run.
    unsafe {
        if side.fresh.swap(false, Relaxed) && prelude.kind != D3D12_COMMAND_LIST_TYPE_COPY.0 as u32 {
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
        for (k, _, _, f, _) in packed {
            let dst = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&side.resource),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: *k },
            };
            let src = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&zeros.0),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *f },
            };
            list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
        }
        if let Some(b) = crate::record::transition_on(prelude.kind, &side.resource, D3D12_RESOURCE_STATE_COPY_DEST, side.rest) {
            list.ResourceBarrier(&[b]);
        }
    }
    ZEROED.fetch_add(1, Relaxed);
    Ok(())
}

/// After a submission's steps: the shared zero-fill list, closed, goes
/// first.
pub(crate) fn close_zeros(prelude: &mut crate::timeline::Prelude) {
    let Some(recorder) = prelude.zeros.take() else { return };
    // SAFETY: our own open list.
    if unsafe { recorder.list.Close() }.is_err() {
        return;
    }
    use windows::core::Interface;
    if let Ok(list) = recorder.list.cast() {
        prelude.lists.insert(0, list);
        prelude.keep.push(Box::new(crate::translate::Kept(Some(recorder))));
    }
}

/// Adds the time since it was made to the frame's texture part, when dropped.
struct PartTime(std::time::Instant);

impl Drop for PartTime {
    fn drop(&mut self) {
        crate::watch::parts::add(crate::watch::parts::TEXTURES, self.0.elapsed());
    }
}

/// The zero buffer: block pieces are at most 8 MiB, their linear layout a
/// little more.
const ZEROS_BYTES: u64 = 16 << 20;
static ZEROED: AtomicU64 = AtomicU64::new(0);

/// Upload work a present may take (`MUD_UPLOAD_MS`, 12; `0`: no limit, as
/// before): past it, textures wait for a later frame, those never uploaded
/// showing zeros meanwhile. The first upload of a present always goes, as
/// do textures a card copy reads. Every texture a submission named went up
/// before it was sent: a loading screen made 99,000 textures (9 GB) and its
/// frames took up to 4 s (2026-12-08). The old engine's limit was 384 MiB a
/// frame on this card.
fn upload_ms() -> u64 {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MS.get_or_init(|| std::env::var("MUD_UPLOAD_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(12))
}

/// Microseconds of upload work in present `now` so far.
static UPLOAD_SPENT: Mutex<(u64, u64)> = Mutex::new((0, 0));
static UPLOAD_PUT_OFF: AtomicU64 = AtomicU64::new(0);

/// Whether present `now` has upload time left.
fn upload_time_left(now: u64, limit_ms: u64) -> bool {
    if limit_ms == 0 {
        return true;
    }
    let mut spent = UPLOAD_SPENT.lock().unwrap_or_else(PoisonError::into_inner);
    if spent.0 != now {
        *spent = (now, 0);
    }
    spent.1 == 0 || spent.1 < limit_ms * 1000
}

/// Adds the upload work since it was made to its present's, when dropped.
struct Spent(u64, std::time::Instant);

impl Drop for Spent {
    fn drop(&mut self) {
        upload_spent(self.0, self.1.elapsed().as_micros() as u64);
    }
}

fn upload_spent(now: u64, us: u64) {
    let mut spent = UPLOAD_SPENT.lock().unwrap_or_else(PoisonError::into_inner);
    if spent.0 != now {
        *spent = (now, 0);
    }
    spent.1 += us.max(1);
}

/// Uploads put off to a later frame, and textures shown as zeros meanwhile.
pub(crate) fn upload_counts() -> (u64, u64) {
    (UPLOAD_PUT_OFF.load(Relaxed), ZEROED.load(Relaxed))
}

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
    if let Some(c) = side.upload.lock().unwrap_or_else(PoisonError::into_inner).content {
        released(c);
    }
    linger_any(Box::new(side));
}

/// The kept cache's estimate (`MUD_KEPT_ESTIMATE`, on; measuring only, to
/// go once the cache is decided): each upload's content is hashed, those of
/// released textures remembered (the last 8,192), and a texture's first
/// upload that matches one is counted with its bytes: what a cache of
/// released textures would have saved.
fn kept_estimate() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_KEPT_ESTIMATE").is_none_or(|v| v != "0"))
}

const RELEASED_MAX: usize = 8192;
type Released = (std::collections::HashSet<[u8; 32]>, std::collections::VecDeque<[u8; 32]>);
static RELEASED: Mutex<Option<Released>> = Mutex::new(None);
static WOULD_KEEP: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

fn released(content: [u8; 32]) {
    let mut r = RELEASED.lock().unwrap_or_else(PoisonError::into_inner);
    let r = r.get_or_insert_with(Default::default);
    if r.0.insert(content) {
        r.1.push_back(content);
        if r.1.len() > RELEASED_MAX
            && let Some(old) = r.1.pop_front()
        {
            r.0.remove(&old);
        }
    }
}

fn would_keep(content: &[u8; 32], bytes: u64) {
    if RELEASED.lock().unwrap_or_else(PoisonError::into_inner).as_ref().is_some_and(|r| r.0.contains(content)) {
        WOULD_KEEP[0].fetch_add(1, Relaxed);
        WOULD_KEEP[1].fetch_add(bytes, Relaxed);
    }
}

/// First uploads a kept cache would have saved, and their bytes.
pub(crate) fn would_keep_counts() -> [u64; 2] {
    WOULD_KEEP.each_ref().map(|v| v.load(Relaxed))
}

/// Keeps anything the card may still read for [`LINGER_PRESENTS`] presents.
/// With `MUD_LINGER_BY_CARD` (on) until the card ran the work queued now.
pub(crate) fn linger_any(held: Held) {
    let Err(held) = crate::timeline::keep_after_all(held) else { return };
    let at = crate::watch::frames::presents() + LINGER_PRESENTS;
    LINGERING.lock().unwrap_or_else(PoisonError::into_inner).push((at, held));
}

/// At each present: host sides whose time came are let go.
pub(crate) fn presented() {
    let now = crate::watch::frames::presents();
    LINGERING.lock().unwrap_or_else(PoisonError::into_inner).retain(|(at, _)| *at > now);
    sweep();
}

/// Card memory in use past this share of the budget lets idle textures go,
/// down to [`DRAIN`] (the old engine's lines: 85 % to sweep).
const OVER: f64 = 0.85;
const DRAIN: f64 = 0.80;
/// Past this share (the old engine's admit line, 93 %) the sweep runs
/// before every submission, not every [`SWEEP_EVERY_MS`].
const ADMIT: f64 = 0.93;
const SWEEP_EVERY_MS: u64 = 250;
/// How long and how many presents a texture must go unasked before it may
/// go (the old engine: an idle time and 4 frames). Presents alone kept
/// everything in a loading screen showing one picture every few seconds.
const IDLE_MS: u64 = 2000;
const IDLE_PRESENTS: u64 = 2;

/// Before each submission (and at presents): the budget's sweep, every
/// [`SWEEP_EVERY_MS`], or every time once memory is past [`ADMIT`].
pub(crate) fn sweep() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    static OVER_ADMIT: AtomicBool = AtomicBool::new(false);
    let ms = crate::watch::frames::millis();
    let last = LAST.load(Relaxed);
    if ms.saturating_sub(last) < SWEEP_EVERY_MS && !OVER_ADMIT.load(Relaxed) {
        return;
    }
    if LAST.compare_exchange(last, ms, Relaxed, Relaxed).is_err() {
        return;
    }
    // Slots that still show retired textures let them go first: then the
    // budget sees what is really held.
    static RELEASED_AT: AtomicU64 = AtomicU64::new(0);
    let retired = RETIRED.load(Relaxed);
    if RELEASED_AT.swap(retired, Relaxed) != retired {
        crate::descriptor::host::release_retired();
    }
    OVER_ADMIT.store(let_go_idle(crate::watch::frames::presents(), ms), Relaxed);
}

static LET_GO: AtomicU64 = AtomicU64::new(0);

/// Textures let go for room, for the log.
pub(crate) fn let_go() -> u64 {
    LET_GO.load(Relaxed)
}

/// Keeps card memory under the line (`MUD_TEXTURE_BUDGET`, on; `=0` off):
/// over it, textures the title fills that nothing but their owner holds (no
/// slot, no list) and nobody asked for in [`IDLE_MS`] and [`IDLE_PRESENTS`] go, the least
/// recently asked first. Their next use makes them anew and uploads the
/// title's memory again. Textures the card wrote never go (their picture is
/// only on the card).
/// Returns whether memory was past [`ADMIT`].
fn let_go_idle(now: u64, ms: u64) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("MUD_TEXTURE_BUDGET").is_none_or(|v| v != "0")) {
        return false;
    }
    let Some([budget, used, _, _]) = crate::host::host().and_then(|h| h.video_memory()) else { return false };
    if budget == 0 || (used as f64) < OVER * budget as f64 {
        return false;
    }
    let past_admit = used as f64 >= ADMIT * budget as f64;
    let mut want = used.saturating_sub((DRAIN * budget as f64) as u64);
    let idle = |side: &Arc<HostSide>| {
        Arc::strong_count(side) == 1
            && side.fills
            && !side.card_written.load(Relaxed)
            && side.used.load(Relaxed) + IDLE_PRESENTS <= now
            && side.used_ms.load(Relaxed) + IDLE_MS <= ms
    };
    // Who may go: (last asked, bytes, where).
    enum Owner {
        Placed((u64, [u32; 14])),
        Resource(usize),
    }
    let mut may = Vec::new();
    if let Some(map) = PLACED.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
        for (key, (side, _)) in map {
            if idle(side) {
                may.push((side.used_ms.load(Relaxed), side.bytes, Owner::Placed(*key)));
            }
        }
    }
    super::each(|r| {
        if let Some(side) = r.host.lock().unwrap_or_else(PoisonError::into_inner).as_ref()
            && idle(side)
        {
            may.push((side.used_ms.load(Relaxed), side.bytes, Owner::Resource(std::ptr::from_ref(r) as usize)));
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
            if let Some((side, _)) = map.remove(&key) {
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
    past_admit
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
    fn unwatched_textures_are_checked_again_by_age_and_budget() {
        // Presents far apart from other tests' (the budget is per present).
        let now = 1_000_000;
        assert!(!recheck_due(now, now - 1, 1));
        assert!(recheck_due(now, now - RECHECK_EVERY, RECHECK_BUDGET - 1));
        // The budget is spent: the next waits for a later present.
        assert!(!recheck_due(now, 0, 2));
        assert!(recheck_due(now + 1, 0, 2));
        // One larger than the budget still goes first in a present.
        assert!(recheck_due(now + 2, 0, 2 * RECHECK_BUDGET));
    }

    #[test]
    fn upload_time_is_shared_out_by_present() {
        // Presents far from other tests'.
        let now = 2_000_000;
        assert!(upload_time_left(now, 12), "the first upload always goes");
        upload_spent(now, 13_000);
        assert!(!upload_time_left(now, 12), "spent");
        assert!(upload_time_left(now, 0), "no limit");
        assert!(upload_time_left(now + 1, 12), "a new present");
    }

    #[test]
    fn memory_being_remapped_settles_before_it_is_read_again() {
        // Remapped 50 ms ago, uploaded 200 ms ago: wait.
        assert!(settling(10_000, 9_950, 9_800));
        // Quiet for the settle time: read.
        assert!(!settling(10_000, 10_000 - SETTLE_MS, 9_800));
        // Still remapping, but the last upload is too old: read anyway.
        assert!(!settling(10_000, 9_990, 10_000 - SETTLE_MAX_MS));
    }

    #[test]
    fn a_placed_texture_of_another_shape_replaces_what_it_covers() {
        let words = |w: u32, f: u32| {
            let mut x = [0u32; 14];
            (x[0], x[4], x[6], x[7], x[8]) = (3, w, 64, 1 | 1 << 16, f);
            x
        };
        let mut map = std::collections::BTreeMap::new();
        map.insert((0x1000, words(64, 28)), ((), 0x4000));
        map.insert((0x1000, words(64, 71)), ((), 0x4000));
        map.insert((0x9000, words(32, 28)), ((), 0x1000));
        // Same shape, other format: an alias, kept.
        assert!(replaced(&map, 0x1000, 0x4000, shape_of(&words(64, 87))).is_empty());
        // Another shape starting inside the first: both its formats go.
        assert_eq!(replaced(&map, 0x2000, 0x1000, shape_of(&words(16, 28))).len(), 2);
        // Past the end of everything: nothing goes.
        assert!(replaced(&map, 0xA000, 0x1000, shape_of(&words(16, 28))).is_empty());
        // Covering the start of the third.
        assert_eq!(replaced(&map, 0x8000, 0x2000, shape_of(&words(16, 28))), vec![(0x9000, words(32, 28))]);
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

    #[test]
    fn depth_written_unordered_drops_the_flag_and_gets_a_twin_format() {
        // The host refuses depth targets that are also unordered-access.
        assert_eq!(host_desc(&desc(40, DEPTH_STENCIL | UNORDERED)), (39, DEPTH_STENCIL));
        // 32- and 16-bit depth have colour twins; 24-bit planes do not.
        assert_eq!(twin_format(39), Some(39));
        assert_eq!(twin_format(53), Some(53));
        assert_eq!(twin_format(44), None);
        assert_eq!(twin_format(19), None);
    }
}
