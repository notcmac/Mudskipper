//! Read Maps of textures the card writes, answered with a read-back buffer
//! per texture (`MUD_TEXTURE_READBACK=1`, read once; off unless set since
//! the 2026-12-06 evening merge, plan rule 1: on by default only after an
//! A/B on an AMD and an NVIDIA card; Mudskipper(1) had it on).
//! Stage 7b of the engine exchange (§3.9), the read-Map part of larp's
//! texture copies back (larp `larp-gpu/src/copyback.rs` `mapped`,
//! `copyback/buffers.rs` `texture_buffer`, `Case::ReadMap`;
//! GPL-3.0-or-later).
//!
//! **What the title does.** Some textures the card writes are read by the
//! title's CPU through a read lock (`tex_lock` of mode 1, which Maps the
//! resource with `out` the lock itself): larp names the exposure value
//! targets, the trail map's two byte grids and the 1k block. On the console
//! the Map hands out the texture's memory, which the card wrote. Here the
//! card writes the texture's host copy, and without the switch the Map
//! hands out title memory, which holds nothing of the card's (only the four
//! water kinds of [`crate::texback`] are landed there).
//!
//! **With the switch.** A read Map of a texture the host writes (a render
//! target or unordered-access flag, no depth, one sample) whose console
//! layout is plain, with its first level at the start and its rows at the
//! pitch a copy into a buffer gives them, is answered with a read-back
//! buffer of its own ([`mapped`]):
//! - made at the first such Map, mapped for the texture's life, and first
//!   filled with what title memory holds (what the title read before), then
//!   with a copy of the host copy's first subresource at the close of the
//!   next direct list ([`closing`]);
//! - filled again at the close of every list that moves the host copy into
//!   a write state ([`transitioned`]: render target, unordered access, copy
//!   or resolve destination), in that list, after its last write;
//! - never waited for: the title reads the Mapped targets a frame or more
//!   after their write with no fence, as on the console (larp's reading);
//! - released with the texture ([`forget`]); a list that copied into it
//!   holds it until the list is reset.
//!
//! **Left as they were** (the Map hands out title memory, as without the
//! switch): locks that may write; a Map with a read range that does not
//! start at 0 or of a subresource other than 0; textures the title fills
//! (no target or unordered-access flag); depth and multisampled textures;
//! the four water kinds that [`crate::texback`] lands in title memory (their
//! readers by address, the boats, read title memory; a Map of one keeps
//! reading what was landed there); a texture whose console layout is
//! swizzled or whose rows lie at another pitch (larp answers those with the
//! buffer anyway and warns; here the reader would find texels where the
//! buffer does not hold them, so the Map is left alone); a texture with no
//! host copy yet (the card never wrote it: asked again at its next Map).
//!
//! **Not ported** (larp's `apps/larp/src/copyback.rs`): the water functions
//! replaced game-side (region map views, water set A and B targets, the
//! water query items and step, the readback items' blocks), which let larp
//! stop landing anything in title memory. Here the landing stays, so every
//! reader by address reads what it read before.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use windows::Win32::Graphics::Direct3D12::*;

use super::HostList;
use crate::object::This;
use crate::resource::HostTexture;

/// Whether read Maps are answered with read-back buffers
/// (`MUD_TEXTURE_READBACK=1` or `on`; off unless set, plan rule 1,
/// 2026-12-06 evening; read once).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
        let on = std::env::var("MUD_TEXTURE_READBACK").map_or(true, |v| !matches!(v.trim(), "0" | "off"));
        if on {
            tracing::info!(
                "texture read-backs per texture (MUD_TEXTURE_READBACK): on: a read Map of a texture the card writes \
                 is answered with a read-back buffer of its own, filled at the close of each list that writes it"
            );
        }
        on
    })
}

/// A texture's read-back buffer.
struct Kept {
    buffer: ID3D12Resource,
    /// Where it is mapped, for its life.
    data: usize,
    /// The host copy's subresource 0 in the buffer, at offset 0.
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    /// The bytes one copy writes.
    copy_bytes: u64,
    /// False once its texture is released: no copy is recorded into it.
    alive: AtomicBool,
}

type Work = Vec<(Arc<Kept>, Arc<HostTexture>)>;

/// The buffers, by the texture's resource object.
static KEPT: RwLock<BTreeMap<usize, Arc<Kept>>> = RwLock::new(BTreeMap::new());
/// Whether any buffer was made (one relaxed load per transition and close
/// otherwise).
static ANY: AtomicBool = AtomicBool::new(false);
/// Textures whose read Maps are left alone for good ([`mapped`]).
static REFUSED: Mutex<BTreeSet<usize>> = Mutex::new(BTreeSet::new());
/// Buffers made since the last direct list closed, owed their first copy.
static FIRST: Mutex<Work> = Mutex::new(Vec::new());
/// The copies owed at each open list's close, by the list.
static PENDING: Mutex<BTreeMap<usize, Work>> = Mutex::new(BTreeMap::new());

fn kept() -> std::sync::RwLockReadGuard<'static, BTreeMap<usize, Arc<Kept>>> {
    KEPT.read().unwrap_or_else(|e| e.into_inner())
}

// ----- Counts (since the start) -----

const MAP_READ: usize = 0;
const MAP_ANSWERED: usize = 1;
const MAP_LEFT: usize = 2;
const MAP_NOT_READ: usize = 3;
const MADE: usize = 4;
const MADE_BYTES: usize = 5;
const COPIES: usize = 6;
const COPY_BYTES: usize = 7;
const FIRST_COPIES: usize = 8;
const RELEASED: usize = 9;
const N: usize = 10;

static EVER: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];

fn add(i: usize, n: u64) -> u64 {
    EVER[i].fetch_add(n, Relaxed) + n
}

/// Said once for each reason a texture's read Maps are left alone.
fn refused(resource: usize, why: &'static str, keep: bool) -> Option<*mut u8> {
    add(MAP_LEFT, 1);
    if keep {
        REFUSED.lock().unwrap_or_else(|e| e.into_inner()).insert(resource);
    }
    static SAID: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    if SAID.lock().unwrap_or_else(|e| e.into_inner()).insert(why) {
        tracing::info!(
            resource = format_args!("{resource:#x}"),
            why,
            "texture read-backs (MUD_TEXTURE_READBACK): a read Map of a texture is answered with title memory, as \
             without the switch (said once for this reason)"
        );
    }
    None
}

// ----- Pure parts -----

/// Host states that write a texture: render target, unordered access, copy
/// or resolve destination (depth write is left out: depth textures are
/// never answered).
const WRITES: u32 = 0x4 | 0x8 | 0x400 | 0x1000;

/// Whether host state `state` writes the texture.
fn writes(state: u32) -> bool {
    state & WRITES != 0
}

/// The bytes of a row of `layout`'s first level, if its texels are where a
/// copy of that level into a buffer puts them, at a pitch to be compared
/// with the copy's: the plain (linear) layout, the first level at the
/// layout's start and not in a mip tail.
pub(crate) fn plain_first_rows(layout: &mudskipper_formats::texture::Layout) -> Option<u64> {
    use mudskipper_formats::texture::Swizzle;
    let first = layout.mips.first()?;
    (layout.desc.swizzle == Swizzle::LINEAR && first.offset == 0 && first.tail.is_none())
        .then(|| u64::from(first.pitch) * u64::from(layout.desc.element_bytes))
}

/// The bytes of a texture's buffer: every row of the copy whole (a reader
/// of the last row at the row pitch stays inside it), and at least what the
/// texture takes in title memory (`title`; a reader past the first level
/// finds zeros, not a fault).
fn buffer_bytes(total: u64, row_pitch: u32, rows: u32, depth: u32, title: u64) -> u64 {
    total.max(u64::from(row_pitch) * u64::from(rows) * u64::from(depth.max(1))).max(title).max(1)
}

/// Adds `item` to `work` unless its buffer is there already.
fn push_once(work: &mut Work, item: (Arc<Kept>, Arc<HostTexture>)) {
    if !work.iter().any(|(k, _)| Arc::ptr_eq(k, &item.0)) {
        work.push(item);
    }
}

// ----- The Map -----

/// The mode of the title's lock this Map of `resource` serves, if `out` is
/// that lock: `tex_lock` Maps with `out` the lock itself (`rage_tex_lock`,
/// +0x30 the title's texture, whose +0x20 is the resource; +0x3C the mode:
/// 1 read, 2 write, 3 read-write, 4 discard, 5 no-overwrite; larp's
/// reading, as `crate::wcheap::Lock`).
fn lock_mode(resource: This, out: *mut *mut u8) -> Option<u8> {
    let mut lock = [0u8; 64];
    if out.is_null() || !super::read_into(out.cast_const().cast(), &mut lock) {
        return None;
    }
    let object = usize::from_le_bytes(lock[0x30..0x38].try_into().ok()?);
    if object == 0 {
        return None;
    }
    let mut d3d = [0u8; 8];
    if !super::read_into(object.wrapping_add(0x20) as *const u8, &mut d3d) || usize::from_le_bytes(d3d) != resource as usize {
        return None;
    }
    Some(lock[0x3C])
}

/// A Map of `resource`'s subresource `sub` with read range `read` and out
/// pointer `out` (`crate::resource` `map`): the address to hand the title
/// in place of title memory, if any (see the module's comment).
pub(crate) fn mapped(resource: This, sub: u32, read: *const std::ffi::c_void, out: *mut *mut u8) -> Option<*mut u8> {
    if !on() || crate::resource::texture_memory(resource).is_none() {
        return None;
    }
    const READ: u8 = 1;
    if lock_mode(resource, out) != Some(READ) {
        add(MAP_NOT_READ, 1);
        return None;
    }
    add(MAP_READ, 1);
    let key = resource as usize;
    if let Some(k) = kept().get(&key) {
        add(MAP_ANSWERED, 1);
        return Some(k.data as *mut u8);
    }
    // The read range's start (`D3D12_RANGE::Begin`): the offset the title
    // adds to the answer.
    let mut begin = [0u8; 8];
    let offset = if read.is_null() || !super::read_into(read.cast(), &mut begin) { 0 } else { usize::from_le_bytes(begin) };
    if sub != 0 || offset != 0 {
        return refused(key, "a Map of another subresource, or with a read range not at 0", false);
    }
    if REFUSED.lock().unwrap_or_else(|e| e.into_inner()).contains(&key) {
        add(MAP_LEFT, 1);
        return None;
    }
    match make(resource) {
        Ok(data) => {
            let answered = add(MAP_ANSWERED, 1);
            if answered == 1 {
                tracing::info!("texture read-backs (MUD_TEXTURE_READBACK): the first read Map answered with a read-back buffer");
            }
            Some(data as *mut u8)
        }
        Err((why, keep)) => refused(key, why, keep),
    }
}

/// `resource`'s buffer, made: its mapped address; or why there is none and
/// whether that holds for good.
fn make(resource: This) -> Result<usize, (&'static str, bool)> {
    if crate::texback::wanted(resource) {
        return Err(("one of the water kinds landed in title memory (MUD_TEXTURE_BACK)", true));
    }
    let (row_bytes, title_bytes) = crate::resource::card_written_plain(resource).map_err(|why| (why, true))?;
    // No host copy yet: the card never wrote it; asked again next time.
    let copy = crate::resource::made_copy(resource).ok_or(("no host copy yet", false))?;
    let host = super::host().ok_or(("no host", false))?;
    // SAFETY: a live texture.
    let d = unsafe { copy.texture.GetDesc() };
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut rows = 0u32;
    let mut total = 0u64;
    // SAFETY: outputs for one subresource.
    unsafe {
        host.device.GetCopyableFootprints(&d, 0, 1, 0, Some(&raw mut footprint), Some(&raw mut rows), None, Some(&raw mut total));
    }
    if total == 0 || total == u64::MAX || rows == 0 {
        return Err(("no copyable footprint", true));
    }
    if u64::from(footprint.Footprint.RowPitch) != row_bytes {
        return Err(("its console rows lie at another pitch than a copy's", true));
    }
    let size = buffer_bytes(total, footprint.Footprint.RowPitch, rows, footprint.Footprint.Depth, title_bytes);
    let buffer = host.read_back_buffer(size).ok_or(("no read-back buffer could be made", false))?;
    super::name(&buffer, || format!("texture read-back of {resource:p} (MUD_TEXTURE_READBACK)"));
    let mut data = std::ptr::null_mut();
    // SAFETY: our read-back buffer, mapped for its life.
    unsafe {
        if buffer.Map(0, None, Some(&mut data)).is_err() || data.is_null() {
            return Err(("the read-back buffer could not be mapped", false));
        }
        std::ptr::write_bytes(data.cast::<u8>(), 0, size as usize);
    }
    // What the title read before, until the first copy has run.
    if let Some((at, _)) = crate::resource::texture_memory(resource) {
        // SAFETY: `size` bytes mapped above.
        let into = unsafe { std::slice::from_raw_parts_mut(data.cast::<u8>(), title_bytes.min(size) as usize) };
        let _ = super::read_into(at, into);
    }
    let copy_bytes = total;
    let k = Arc::new(Kept { buffer, data: data as usize, footprint, copy_bytes, alive: AtomicBool::new(true) });
    {
        let mut map = KEPT.write().unwrap_or_else(|e| e.into_inner());
        if let Some(other) = map.get(&(resource as usize)) {
            // Asked for on two threads at once: the first made stands.
            return Ok(other.data);
        }
        map.insert(resource as usize, k.clone());
        ANY.store(true, Relaxed);
    }
    push_once(&mut FIRST.lock().unwrap_or_else(|e| e.into_inner()), (k.clone(), copy));
    let made = add(MADE, 1);
    let bytes = add(MADE_BYTES, size);
    if made.is_power_of_two() {
        tracing::info!(
            made,
            megabytes = bytes as f64 / 1e6,
            width = d.Width,
            height = d.Height,
            format = d.Format.0,
            "texture read-backs (MUD_TEXTURE_READBACK): buffers made for textures the card writes and the CPU reads"
        );
    }
    Ok(k.data)
}

/// The title released texture `resource`: its buffer is copied into no more
/// and let go of (a list that copied into it holds it until it is reset).
pub(crate) fn forget(resource: usize) {
    if !ANY.load(Relaxed) {
        return;
    }
    REFUSED.lock().unwrap_or_else(|e| e.into_inner()).remove(&resource);
    let Some(k) = KEPT.write().unwrap_or_else(|e| e.into_inner()).remove(&resource) else {
        return;
    };
    k.alive.store(false, Relaxed);
    FIRST.lock().unwrap_or_else(|e| e.into_inner()).retain(|(f, _)| !Arc::ptr_eq(f, &k));
    add(RELEASED, 1);
}

// ----- The copies -----

/// `list` moves title texture `resource`'s host copy to host state
/// `wanted` (`HostList::transition`): a write of a texture with a buffer is
/// copied into it at the list's close.
pub(crate) fn transitioned(list: &HostList, resource: This, wanted: u32) {
    if !ANY.load(Relaxed) || !writes(wanted) {
        return;
    }
    let Some(k) = kept().get(&(resource as usize)).cloned() else {
        return;
    };
    let Some(copy) = crate::resource::made_copy(resource) else {
        return;
    };
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    push_once(pending.entry(std::ptr::from_ref(list) as usize).or_default(), (k, copy));
}

/// `list` closes: the textures with a buffer it wrote, and in a direct list
/// the buffers owed their first copy, are copied into their buffers, the
/// host copies taken to the copy source state.
pub(crate) fn closing(list: &HostList) {
    if !ANY.load(Relaxed) {
        return;
    }
    let mut work = PENDING.lock().unwrap_or_else(|e| e.into_inner()).remove(&(std::ptr::from_ref(list) as usize)).unwrap_or_default();
    let mut first = 0;
    if list.kind() == D3D12_COMMAND_LIST_TYPE_DIRECT {
        for item in std::mem::take(&mut *FIRST.lock().unwrap_or_else(|e| e.into_inner())) {
            first += 1;
            push_once(&mut work, item);
        }
    }
    work.retain(|(k, _)| k.alive.load(Relaxed));
    if work.is_empty() {
        return;
    }
    const COPY_SOURCE: u32 = 0x800;
    for (k, copy) in &work {
        list.settle(copy, COPY_SOURCE);
        // SAFETY: an open list; the buffer and the texture are live (the
        // work holds both; the list's states hold the copy and its kept
        // objects the buffer from here on).
        unsafe {
            let dst = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&k.buffer),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: k.footprint },
            };
            let src = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&copy.texture),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            list.list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
        }
        list.deferred().kept.push(k.buffer.clone().into());
        add(COPY_BYTES, k.copy_bytes);
    }
    add(FIRST_COPIES, first);
    let copies = add(COPIES, work.len() as u64);
    if copies == 1 || (copies.is_power_of_two() && copies >= 1024) {
        tracing::info!(
            copies,
            first_copies = EVER[FIRST_COPIES].load(Relaxed),
            megabytes = EVER[COPY_BYTES].load(Relaxed) as f64 / 1e6,
            read_maps = EVER[MAP_READ].load(Relaxed),
            answered = EVER[MAP_ANSWERED].load(Relaxed),
            left_alone = EVER[MAP_LEFT].load(Relaxed),
            other_maps = EVER[MAP_NOT_READ].load(Relaxed),
            buffers = EVER[MADE].load(Relaxed),
            released = EVER[RELEASED].load(Relaxed),
            "texture read-backs (MUD_TEXTURE_READBACK): copies into textures' read-back buffers since the start"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mudskipper_formats::texture::{Desc, Dimension, Layout, Swizzle};

    fn layout(width: u32, height: u32, mips: u32, element_bytes: u32, swizzle: Swizzle) -> Layout {
        Layout::new(&Desc {
            dimension: Dimension::Tex2d,
            width,
            height,
            depth: 1,
            mips,
            element_bytes,
            block: 1,
            samples: 1,
            swizzle,
        })
        .unwrap()
    }

    #[test]
    fn a_plain_first_level_gives_its_row_bytes() {
        let l = layout(64, 64, 1, 4, Swizzle::LINEAR);
        let row = plain_first_rows(&l).unwrap();
        assert!(row >= 64 * 4);
        assert_eq!(row, u64::from(l.mips[0].pitch) * 4);
    }

    #[test]
    fn a_swizzled_layout_is_left_alone() {
        let l = layout(64, 64, 1, 4, Swizzle::SW_4KB_S);
        assert_eq!(plain_first_rows(&l), None);
    }

    #[test]
    fn write_states_are_told_apart() {
        for state in [0x4, 0x8, 0x400, 0x1000, 0x8 | 0x40] {
            assert!(writes(state), "{state:#x}");
        }
        for state in [0, 0x10, 0x20, 0x40, 0x80, 0x800, 0x40 | 0x80] {
            assert!(!writes(state), "{state:#x}");
        }
    }

    #[test]
    fn a_buffer_holds_every_row_and_the_title_bytes() {
        // A 5x1 float target: one row of 256 bytes, though the copy needs 20.
        assert_eq!(buffer_bytes(20, 256, 1, 1, 0), 256);
        // The title's memory is larger: it is covered.
        assert_eq!(buffer_bytes(256 * 64, 256, 64, 1, 65536), 65536);
        assert_eq!(buffer_bytes(0, 0, 0, 0, 0), 1);
    }
}
