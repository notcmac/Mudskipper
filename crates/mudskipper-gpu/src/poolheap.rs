//! The title's render-target aliasing pool on the card in one heap, its
//! targets overlapping where the title has them share physical pages
//! (`MUD_ALIAS_SHARE=1`; unset: each target has memory of its own, as
//! before). Ported from larp (`larp_gpu::poolheap`), on any card. Off by
//! default since the 2026-12-06 evening merge (plan rule 1: on by default
//! only after an A/B on an AMD and an NVIDIA card; Mudskipper(1) had it on).
//!
//! The title's render targets and the other textures its passes write lie
//! in one reservation, the alias pool (`crate::watch::title_memory_gpu_only`),
//! whose address pages show few physical pages: textures whose passes do
//! not overlap are given the same pages. A host copy of memory of its own
//! for each holds what the addresses come to, not what the pages do (larp
//! measured 1,072 MiB for 530 resources of one run, 387 MiB packed).
//!
//! **The members** are the title's textures at pool addresses, as
//! `crate::resource`'s table of targets by address holds them (the last made
//! at an address; views' own textures are not members). **The layout** of
//! a reservation is made at the first host copy asked for in it: each
//! member's host description, size and alignment from the device, the
//! physical pages under it from the GPU side's record of the runtime's views
//! (`crate::inplace::pool_pages`), the members packed largest first at the
//! lowest offset where everything they would overlap shares a page with
//! them, and a heap of what that comes to (one heap where the host takes
//! every kind of resource in one, else one for targets and one for other
//! textures). A member made after the layout, or whose host description is
//! not the one laid out, gets memory of its own as before (counted).
//! Buffers in the pool keep memory of their own.
//!
//! **Taking a texture into use.** The title takes a pool texture into use by
//! an enhanced texture barrier from the undefined layout. The host keeps its
//! textures' states with legacy transitions and drops layouts
//! (`crate::list::groups`), so for a texture placed here such a barrier is
//! made, in front of everything else the call asks ([`fresh`]): an aliasing
//! barrier that makes it the texture its memory holds, then, in a drawing
//! list, the subresources named discarded (a target in the render-target
//! state, depth in depth-write, a texture shaders write in unordered
//! access), which is how D3D12 asks a placed target or depth texture to be
//! begun after another used its memory (their compression metadata
//! included). In a compute list a texture shaders write is discarded the same
//! way; a target or depth texture there gets the aliasing barrier only
//! (counted).

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;

/// Plain 2D targets mapped page by page as the title maps them
/// (`MUD_ALIAS_TITLE_PAGES`).
mod title_pages;

const PAGE: usize = 64 << 10;

/// Whether the pool's targets are packed (`MUD_ALIAS_SHARE=1`, any card;
/// on by default again since 2026-12-07 at the user's word, as in the previous build; off from the 2026-12-06 evening merge, plan rule 1).
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
        let on = std::env::var_os("MUD_ALIAS_SHARE").is_none_or(|v| v != "0");
        if on {
            tracing::info!("alias pool: its targets share one heap where the title has them share pages (MUD_ALIAS_SHARE)");
        }
        on
    })
}

/// A member as `crate::resource::pool_members` gives it.
pub(crate) struct Member {
    pub(crate) address: usize,
    /// The end of its title memory.
    pub(crate) end: usize,
    /// Its host copy's description.
    pub(crate) desc: D3D12_RESOURCE_DESC,
}

/// Where a member's host copy lies.
struct Place {
    heap: usize,
    offset: u64,
    desc: D3D12_RESOURCE_DESC,
}

struct Layout {
    range: (usize, usize),
    /// Which reservation of the range it is of ([`State::generation`]).
    generation: u64,
    heaps: Vec<ID3D12Heap>,
    places: HashMap<usize, Place>,
    /// Bytes of its heaps, when it was laid out (ms), and whether it was
    /// looked at for [`relayout_s`] already.
    bytes: u64,
    made_at: u64,
    relaid: bool,
}

#[derive(Default)]
struct State {
    /// The pool's reservations: start, end, and the count of reservations
    /// when it was made.
    ranges: Vec<(usize, usize, u64)>,
    reservations: u64,
    layouts: Vec<Layout>,
    /// Reservations no heap could be made for: not tried again.
    refused: Vec<(usize, usize, u64)>,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// Whether any pool range is known: the barriers' way out.
static ANY: AtomicBool = AtomicBool::new(false);
/// The title objects whose host copy is placed in a pool heap.
static POOLED: Mutex<Option<HashSet<usize>>> = Mutex::new(None);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn pooled() -> std::sync::MutexGuard<'static, Option<HashSet<usize>>> {
    POOLED.lock().unwrap_or_else(|e| e.into_inner())
}

// Since the start.
const LAID_OUT: usize = 0;
const PLACED: usize = 1;
const LATE: usize = 2;
const UNLIKE: usize = 3;
const BUSY: usize = 4;
const NO_HEAP: usize = 5;
const REFUSED: usize = 6;
const FRESH: usize = 7;
const DISCARDED: usize = 8;
const NOT_DISCARDED: usize = 9;
/// Textures only shaders write kept whole (`MUD_POOL_KEEP_UAV`).
const KEPT_UAV: usize = 10;
static COUNT: [AtomicU64; 11] = [const { AtomicU64::new(0) }; 11];

/// The addresses of the members placed since the last layout
/// ([`relayout_s`]).
static PLACED_AT: Mutex<Option<HashSet<usize>>> = Mutex::new(None);

/// `MUD_ALIAS_RELAYOUT_S=<s>` (off by default): that many seconds after a
/// layout, the members placed since are laid out again alone, if that takes
/// at most four fifths of the heaps: the new heaps take the layout's place,
/// and the members' host copies are made again in them at their next use
/// (the old ones go when nothing holds them, the old heaps with the last).
/// In the run of 2026-12-10 (M7) the layout, made in the title's menu, held
/// 513 members (2,676 MB had each memory of its own) in 1,027 MB, and 388
/// were placed in four minutes. A member's bytes are not kept across: the
/// title takes a pool texture into use from the undefined layout, and one
/// it kept across frames would show what its new copy holds once.
fn relayout_s() -> Option<u64> {
    static S: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *S.get_or_init(|| std::env::var("MUD_ALIAS_RELAYOUT_S").ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|&s| s > 0))
}

/// Since the start: layouts laid out again, and the MB they gave up; and
/// those looked at and left as they were.
static RELAID: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Once a second, from the sweep (`crate::resource::let_go_idle`): a layout
/// whose time is out ([`relayout_s`]) is laid out again on a thread of its
/// own.
pub(crate) fn relayout_tick() {
    let Some(s) = relayout_s() else { return };
    if !ANY.load(Relaxed) {
        return;
    }
    let now = crate::host::now_ms();
    let due = {
        let mut g = state();
        let Some(st) = g.as_mut() else { return };
        let Some(l) = st.layouts.iter_mut().find(|l| !l.relaid && now >= l.made_at + s * 1000) else { return };
        l.relaid = true;
        (l.range, l.generation)
    };
    let spawned = std::thread::Builder::new().name("mudskipper-alias-relayout".into()).spawn(move || relayout(due.0, due.1));
    if let Err(error) = spawned {
        tracing::warn!(%error, "alias pool: no thread to lay it out again");
    }
}

/// [`relayout_tick`]'s work for the layout of `range` and `generation`.
fn relayout(range: (usize, usize), generation: u64) {
    let keep: HashSet<usize> = {
        let placed = PLACED_AT.lock().unwrap_or_else(|e| e.into_inner());
        placed.as_ref().map(|p| p.iter().copied().filter(|&a| range.0 <= a && a < range.1).collect()).unwrap_or_default()
    };
    let (old_bytes, old_members) = {
        let g = state();
        let Some(l) = g.as_ref().and_then(|s| s.layouts.iter().find(|l| l.range == range && l.generation == generation)) else {
            return;
        };
        (l.bytes, l.places.len())
    };
    if keep.is_empty() || keep.len() * 10 >= old_members * 9 {
        RELAID[2].fetch_add(1, Relaxed);
        return;
    }
    let Ok(mut new) = lay_out_of(range, generation, Some(&keep)) else {
        RELAID[2].fetch_add(1, Relaxed);
        return;
    };
    if new.bytes * 5 > old_bytes * 4 {
        RELAID[2].fetch_add(1, Relaxed);
        tracing::info!(mb = new.bytes >> 20, was = old_bytes >> 20, "alias pool: laid out again, too little given up: left as it was");
        return;
    }
    new.relaid = true;
    // The new layout takes the old one's place; what is placed in the old
    // heaps holds them until it goes.
    let objects: Vec<usize> = {
        let mut g = state();
        let Some(s) = g.as_mut() else { return };
        s.layouts.retain(|l| !(l.range == range && l.generation == generation));
        s.layouts.push(new);
        let objects: Vec<usize> = pooled().take().map(|p| p.into_iter().collect()).unwrap_or_default();
        PLACED_AT.lock().unwrap_or_else(|e| e.into_inner()).take();
        objects
    };
    RELAID[0].fetch_add(1, Relaxed);
    let new_bytes = {
        let g = state();
        g.as_ref().and_then(|s| s.layouts.iter().find(|l| l.range == range && l.generation == generation)).map_or(0, |l| l.bytes)
    };
    RELAID[1].fetch_add(old_bytes.saturating_sub(new_bytes), Relaxed);
    let remade = crate::resource::remake_pooled(&objects);
    tracing::info!(
        members = keep.len(),
        of = old_members,
        mb = new_bytes >> 20,
        was = old_bytes >> 20,
        remade,
        "alias pool: laid out again from the members placed since (MUD_ALIAS_RELAYOUT_S)"
    );
}

/// For the card's memory line: layouts laid out again and the MB given up,
/// and those left as they were (`MUD_ALIAS_RELAYOUT_S`).
pub(crate) fn relayout_line() -> String {
    format!(
        "alias pool laid out again (MUD_ALIAS_RELAYOUT_S {}): {} ({:.0} MB given up), {} left as they were{}",
        relayout_s().map_or_else(|| "off".to_owned(), |s| format!("{s} s")),
        RELAID[0].load(Relaxed),
        RELAID[1].load(Relaxed) as f64 / (1 << 20) as f64,
        RELAID[2].load(Relaxed),
        title_pages::line(),
    )
}

/// Textures placed in the pool's heaps since the start (`crate::vram`'s
/// line of owners).
pub(crate) fn placed() -> u64 {
    COUNT[PLACED].load(Relaxed)
}

/// Since the start ([`fresh`]): pool textures taken into use from the
/// undefined layout, of them discarded, and those not (a target or depth
/// texture in a compute list), for the line of the card's memory.
pub(crate) fn taken() -> [u64; 3] {
    [COUNT[FRESH].load(Relaxed), COUNT[DISCARDED].load(Relaxed), COUNT[NOT_DISCARDED].load(Relaxed)]
}

/// `MUD_ALIAS_DISCARD_COMPUTE=1` (off by default): a target or depth texture
/// of the pool that shaders may also write, taken into use from the
/// undefined layout in a compute list, is brought to unordered access and
/// discarded there ([`fresh`]), as a texture only shaders write is: D3D12
/// discards in a compute list only in that state. Without it such a texture
/// gets the aliasing barrier alone, and its compression metadata is what the
/// texture that used the memory before left (blocks of green, cyan, purple
/// or black where it is shown, until the title clears or draws all of it;
/// the user's flashes on the road of 2026-12-10 are of that look). One that
/// shaders cannot write stays as before.
pub(crate) fn discard_in_compute() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_ALIAS_DISCARD_COMPUTE").is_some_and(|v| v == "1"))
}

/// The title reserved `[at, at + len)` for its alias pool.
pub(crate) fn reserved(at: usize, len: usize) {
    if !on() || len == 0 {
        return;
    }
    let mut g = state();
    let s = g.get_or_insert_with(State::default);
    s.reservations += 1;
    let n = s.reservations;
    s.ranges.retain(|&(a, b, _)| b <= at || at + len <= a);
    s.ranges.push((at, at + len, n));
    ANY.store(true, Relaxed);
}

/// Whether title memory at `address` lies in one of the alias pool's
/// reservations: a texture there is a member of its layout, which is made
/// at the first host copy asked for in it (`crate::resource`'s textures
/// made ahead leave such textures to their first use).
pub(crate) fn in_reservation(address: usize) -> bool {
    if !ANY.load(Relaxed) {
        return false;
    }
    state().as_ref().is_some_and(|s| s.ranges.iter().any(|r| r.0 <= address && address < r.1))
}

/// `[at, at + len)` was freed (`len` 0: the reservation at `at`).
pub(crate) fn freed(at: usize, len: usize) {
    if !ANY.load(Relaxed) {
        return;
    }
    let mut g = state();
    let Some(s) = g.as_mut() else { return };
    if len == 0 {
        s.ranges.retain(|r| r.0 != at);
    } else {
        s.ranges.retain(|r| r.1 <= at || at + len <= r.0);
    }
}

/// The title object `object` is gone.
pub(crate) fn gone(object: usize) {
    if !ANY.load(Relaxed) {
        return;
    }
    let was = pooled().as_mut().is_some_and(|p| p.remove(&object));
    // (`MUD_ALIAS_TITLE_PAGES`: its own tiles rest, then go to others.)
    if was {
        title_pages::gone(object);
    }
    // (`MUD_POOL_KEEP`: its pages are no one's: a texture made later at its
    // address is not taken for it.)
    if was && let Some(owners) = OWNERS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        owners.retain(|_, o| o.0 != object);
    }
}

/// The host copy of `object`, a texture at `address`, placed in a pool heap,
/// if it is a member of a layout and its description `desc` (the host's) is
/// the one laid out; `None`: the caller makes it with memory of its own.
pub(crate) fn texture(
    object: usize,
    address: usize,
    desc: &D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
    clear: Option<&[u32; 5]>,
) -> Option<ID3D12Resource> {
    if !ANY.load(Relaxed) {
        return None;
    }
    // (`MUD_ALIAS_TITLE_PAGES`: a plain 2D target, a reserved texture whose
    // tiles show the physical pages the title maps under it; the packed
    // layout leaves such members out, and one refused here gets memory of
    // its own.)
    if title_pages::on() && title_pages::eligible(desc) {
        if !in_reservation(address) {
            return None;
        }
        let texture = title_pages::texture(object, address, desc, state, clear)?;
        COUNT[PLACED].fetch_add(1, Relaxed);
        pooled().get_or_insert_with(HashSet::new).insert(object);
        return Some(texture);
    }
    let (heap, offset) = place(address, desc)?;
    let host = crate::host::host()?;
    let mut texture: Option<ID3D12Resource> = None;
    // `MUD_FORMAT_VIEWS=1`: castable to the formats its placed views read
    // it in, as the layout gave it room for (`crate::formatviews`);
    // refused, placed as before.
    let casts = crate::formatviews::casts_for(desc.Format.0 as u32, desc.Flags.0 as u32, desc.SampleDesc.Count);
    // SAFETY: as below.
    let castable = (!casts.is_empty())
        .then(|| unsafe {
            crate::formatviews::placed(&heap, offset, desc, state.0 as u32, clear.map(|c| std::ptr::from_ref(c).cast()), &casts)
        })
        .flatten();
    // SAFETY: a heap of ours and an offset the layout gave this description;
    // the clear value has the D3D12 layout (format, then the values).
    let made = if castable.is_some() {
        texture = castable;
        Ok(())
    } else {
        unsafe {
            host.device.CreatePlacedResource(
                &heap,
                offset,
                desc,
                state,
                clear.map(|c| std::ptr::from_ref(c).cast()),
                &mut texture,
            )
        }
    };
    let Some(texture) = made.ok().and(texture) else {
        COUNT[REFUSED].fetch_add(1, Relaxed);
        return None;
    };
    // The texture holds its heap until the host destroys it.
    // {8E0B2F64-6C1D-4E57-9A33-51D0C7A4E2B9}
    const KEY: windows::core::GUID = windows::core::GUID::from_u128(0x8e0b2f64_6c1d_4e57_9a33_51d0c7a4e2b9);
    // SAFETY: a plain call on a live object; the host takes a reference of
    // its own to the heap and releases it when it destroys the texture.
    if unsafe { texture.SetPrivateDataInterface(&KEY, &heap) }.is_err() {
        COUNT[REFUSED].fetch_add(1, Relaxed);
        return None;
    }
    COUNT[PLACED].fetch_add(1, Relaxed);
    pooled().get_or_insert_with(HashSet::new).insert(object);
    PLACED_AT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).insert(address);
    Some(texture)
}

fn same(a: &D3D12_RESOURCE_DESC, b: &D3D12_RESOURCE_DESC) -> bool {
    (a.Dimension, a.Width, a.Height, a.DepthOrArraySize, a.MipLevels, a.Format, a.SampleDesc.Count, a.SampleDesc.Quality, a.Flags)
        == (b.Dimension, b.Width, b.Height, b.DepthOrArraySize, b.MipLevels, b.Format, b.SampleDesc.Count, b.SampleDesc.Quality, b.Flags)
}

fn place(address: usize, desc: &D3D12_RESOURCE_DESC) -> Option<(ID3D12Heap, u64)> {
    let mut g = state();
    let s = g.as_mut()?;
    let &(from, to, generation) = s.ranges.iter().find(|r| r.0 <= address && address < r.1)?;
    let range = (from, to);
    if !s.layouts.iter().any(|l| l.range == range && l.generation == generation) {
        // The layouts of reservations gone go: their heaps stay with what is
        // still placed in them.
        let live: Vec<(usize, usize, u64)> = s.ranges.clone();
        s.layouts.retain(|l| live.iter().any(|r| (r.0, r.1, r.2) == (l.range.0, l.range.1, l.generation)));
        s.refused.retain(|r| live.contains(r));
        if s.refused.contains(&(from, to, generation)) {
            return None;
        }
        match lay_out(range, generation) {
            Ok(layout) => s.layouts.push(layout),
            Err(Why::Busy) => {
                COUNT[BUSY].fetch_add(1, Relaxed);
                return None;
            }
            Err(Why::NoHeap) => {
                COUNT[NO_HEAP].fetch_add(1, Relaxed);
                s.refused.push((from, to, generation));
                return None;
            }
        }
    }
    let layout = s.layouts.iter().find(|l| l.range == range && l.generation == generation)?;
    // (By address: another texture the title makes at a member's address,
    // of the same description, is placed with it, as the title has them.)
    let Some(place) = layout.places.get(&address) else {
        COUNT[LATE].fetch_add(1, Relaxed);
        return None;
    };
    if !same(&place.desc, desc) {
        COUNT[UNLIKE].fetch_add(1, Relaxed);
        return None;
    }
    Some((layout.heaps[place.heap].clone(), place.offset))
}

enum Why {
    Busy,
    NoHeap,
}

/// Packs `ones` (size, alignment, heap, and which share a page with which):
/// largest first, each at the lowest offset (0, or the end of one placed)
/// where everything placed that it would overlap shares a page with it.
/// The offsets, by index.
fn pack(sizes: &[(u64, u64, usize)], shares: &[Vec<bool>], heaps: usize) -> Vec<u64> {
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by_key(|&i| (std::cmp::Reverse(sizes[i].0), i));
    let mut placed: Vec<Vec<(u64, u64, usize)>> = vec![Vec::new(); heaps];
    let mut ends: Vec<Vec<u64>> = vec![vec![0]; heaps];
    let mut offsets = vec![0u64; sizes.len()];
    for &i in &order {
        let (size, alignment, heap) = sizes[i];
        let there = &mut placed[heap];
        let at = ends[heap]
            .iter()
            .map(|&end| end.next_multiple_of(alignment))
            .find(|&at| there.iter().all(|&(from, to, j)| to <= at || from >= at + size || shares[i][j]))
            .unwrap_or(0);
        offsets[i] = at;
        there.push((at, at + size, i));
        let end = at + size;
        let ends = &mut ends[heap];
        if let Err(spot) = ends.binary_search(&end) {
            ends.insert(spot, end);
        }
    }
    offsets
}

/// `MUD_ALIAS_BYTES=1` (off by default; read at each layout, so not one a
/// run's A/B can change): two members of the pool may lie over each other
/// in a heap only if the title has some of their bytes in the same place,
/// not as soon as they have a 64 KiB page in common.
///
/// Why: the title packs its targets end to end, so one whose memory ends
/// inside a page shares that page with the next (a 640x360 four-byte target
/// is 14.06 pages), and both may be in use at once; packed by pages, we laid
/// such neighbours over each other whole. The ray-tracing pre-pass writes
/// its 640x360 R32F output and its R32_UINT marker of skipped pixels
/// (0xFFFFFFFF, a NaN read as a float) in one pass: its output held 358 NaN a
/// frame, 356 of them on skipped pixels (DZ4, play-1796970683), none with
/// each target in memory of its own (`MUD_ALIAS_SHARE=0`), and the same
/// with the targets zeroed as they were taken into use (`MUD_ALIAS_ZERO`,
/// play-1796972912): the marker writes after.
fn bytes() -> bool {
    std::env::var_os("MUD_ALIAS_BYTES").is_some_and(|v| v == "1")
}

/// `MUD_ALIAS_WHOLE` (on by default since 2026-12-11; `0`: off; read at each
/// layout, so not one a run's A/B can change): two members of the pool may lie over each other
/// in a heap only if the title lays the smaller of them over the other
/// whole, or nearly (15/16 of its bytes at least).
///
/// Why: in our heap two members that may overlap lie over each other whole,
/// but the title has many overlap only in part, and such a pair may be in
/// use at once there (the part one of them does not use then). The
/// ray-tracing pre-pass's 640x360 outputs (R32F, RG16F, taken from the
/// undefined layout each frame with the title's own discard) lay whole over
/// a 33x33 RGBA16F texture and a 2560x1440 R11G11B10 one for us, of which the
/// title has 500 KB and 260 KB in the same place of their 900 (run
/// play-1796975047, `MUD_ALIAS_SHOW=640x360`); zeroed as they were taken
/// into use, the NaN came back (play-1796975383), and with memory of their
/// own (`MUD_ALIAS_SHARE=0`) there were none. With it (play-1796976288, the
/// user's mode): the spatial filter's outputs held 0 and 197 NaN against
/// ~20.8K and 35K, no pair laid over whole that the title lays over in part,
/// the pool's heap 825 MB against 577.
fn whole() -> bool {
    whole_of(std::env::var("MUD_ALIAS_WHOLE").ok().as_deref())
}

/// [`whole`] as set: on unless `0`.
fn whole_of(value: Option<&str>) -> bool {
    value.is_none_or(|v| v.trim() != "0")
}

/// Of the members of `title` bytes each, which pairs the title lays the
/// smaller of over the other whole or nearly (15/16 of its bytes): for each
/// page, the members in it with the bytes of it each holds.
fn title_wholes<'a>(title: &[usize], pages: impl Iterator<Item = &'a Vec<(usize, usize, usize)>>) -> Vec<Vec<bool>> {
    let n = title.len();
    let mut common: HashMap<(usize, usize), usize> = HashMap::new();
    for there in pages {
        for &(i, lo, hi) in there {
            for &(j, lo_j, hi_j) in there {
                if i < j && lo < hi_j && lo_j < hi {
                    *common.entry((i, j)).or_default() += hi.min(hi_j) - lo.max(lo_j);
                }
            }
        }
    }
    let mut wholes = vec![vec![false; n]; n];
    for ((i, j), bytes) in common {
        let smaller = title[i].min(title[j]);
        if bytes * 16 >= smaller * 15 {
            wholes[i][j] = true;
            wholes[j][i] = true;
        }
    }
    wholes
}

/// Of `n` members, which pairs the title has bytes of in the same place:
/// for each page, the members in it with the bytes of it each holds
/// (member, from, to).
fn title_overlaps<'a>(n: usize, pages: impl Iterator<Item = &'a Vec<(usize, usize, usize)>>) -> Vec<Vec<bool>> {
    let mut overlaps = vec![vec![false; n]; n];
    for there in pages {
        for &(i, lo, hi) in there {
            for &(j, lo_j, hi_j) in there {
                if i != j && lo < hi_j && lo_j < hi {
                    overlaps[i][j] = true;
                }
            }
        }
    }
    overlaps
}

/// At a layout: the pairs of members laid over each other in a heap whose
/// bytes the title keeps apart (in a page they share or in none), how many
/// and the bytes laid over, and the first few of them (size, format and
/// title address of each), the largest overlap first.
fn overlap_line(ones: &[&Member], sizes: &[(u64, u64, usize)], offsets: &[u64], overlaps: &[Vec<bool>], by_bytes: bool) {
    let mut pairs: Vec<(u64, usize, usize)> = Vec::new();
    for i in 0..ones.len() {
        for j in i + 1..ones.len() {
            if sizes[i].2 != sizes[j].2 || overlaps[i][j] {
                continue;
            }
            let (a0, a1) = (offsets[i], offsets[i] + sizes[i].0);
            let (b0, b1) = (offsets[j], offsets[j] + sizes[j].0);
            let common = a1.min(b1).saturating_sub(a0.max(b0));
            if common > 0 {
                pairs.push((common, i, j));
            }
        }
    }
    pairs.sort_unstable_by_key(|p| std::cmp::Reverse(p.0));
    let all: u64 = pairs.iter().map(|p| p.0).sum();
    let said = |i: usize| {
        let d = &ones[i].desc;
        format!("{}x{} format {} at {:#x}", d.Width, d.Height, d.Format.0, ones[i].address)
    };
    let first: Vec<String> = pairs.iter().take(12).map(|&(common, i, j)| format!("{} over {} ({} KB)", said(i), said(j), common >> 10)).collect();
    tracing::info!(
        "alias pool: members laid over each other whose bytes the title keeps apart (MUD_ALIAS_BYTES {}, MUD_ALIAS_WHOLE {}): {} pairs, \
         {} MB laid over; the largest: {}",
        if by_bytes { "on" } else { "off" },
        if whole() { "on" } else { "off" },
        pairs.len(),
        all >> 20,
        first.join("; "),
    );
}

/// `MUD_ALIAS_SHOW=<width>x<height>` (nothing unless set; diagnostics in every
/// build): for the pool's textures of that size, at a layout the members
/// laid over each of them in its heap (ours and the title's bytes in
/// common), and their first barriers ([`show_barrier`]).
fn show() -> Option<(u64, u32)> {
    static SHOW: std::sync::OnceLock<Option<(u64, u32)>> = std::sync::OnceLock::new();
    *SHOW.get_or_init(|| {
        let v = std::env::var("MUD_ALIAS_SHOW").ok()?;
        let (w, h) = v.trim().split_once('x')?;
        Some((w.parse().ok()?, h.parse().ok()?))
    })
}

/// [`show`] at a layout: each member of `size` with the others laid over it.
fn show_partners(
    size: (u64, u32),
    ones: &[&Member],
    sizes: &[(u64, u64, usize)],
    offsets: &[u64],
    by_bytes: &HashMap<(usize, u64), Vec<(usize, usize, usize)>>,
) {
    let said = |i: usize| {
        let d = &ones[i].desc;
        format!("{}x{} format {} flags {:#x} at {:#x}", d.Width, d.Height, d.Format.0, d.Flags.0, ones[i].address)
    };
    for i in (0..ones.len()).filter(|&i| (ones[i].desc.Width, ones[i].desc.Height) == size) {
        let mut partners = Vec::new();
        for j in (0..ones.len()).filter(|&j| j != i && sizes[j].2 == sizes[i].2) {
            let ours = (offsets[i] + sizes[i].0).min(offsets[j] + sizes[j].0).saturating_sub(offsets[i].max(offsets[j]));
            if ours == 0 {
                continue;
            }
            let (mut title, mut pages) = (0usize, 0usize);
            for there in by_bytes.values() {
                let (Some(a), Some(b)) = (there.iter().find(|m| m.0 == i), there.iter().find(|m| m.0 == j)) else { continue };
                pages += 1;
                title += a.2.min(b.2).saturating_sub(a.1.max(b.1));
            }
            partners.push(format!("{} (ours {} KB, the title's {} KB in {} pages shared)", said(j), ours >> 10, title >> 10, pages));
        }
        tracing::info!(
            "alias pool (MUD_ALIAS_SHOW): {} at heap {} offset {:#x}, {} KB, laid over {} others: {}",
            said(i),
            sizes[i].2,
            offsets[i],
            sizes[i].0 >> 10,
            partners.len(),
            partners.join("; "),
        );
    }
}

/// [`show`]: a texture barrier of the title's on a texture of that size,
/// said for its first 12 barriers: its layouts, the list's kind, and
/// whether it is placed in a pool heap.
fn show_barrier(list: &crate::host::HostList, t: &crate::list::groups::TextureBarrier) {
    static SAID: Mutex<Option<HashMap<usize, u32>>> = Mutex::new(None);
    let Some(size) = show() else { return };
    let Some(copy) = crate::resource::host_copy_with(t.resource, |h| h.texture.clone()) else { return };
    // SAFETY: a plain query of a live texture.
    let desc = unsafe { copy.GetDesc() };
    if (desc.Width, desc.Height) != size {
        return;
    }
    {
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        let n = said.get_or_insert_with(HashMap::new).entry(t.resource as usize).or_insert(0);
        if *n >= 12 {
            return;
        }
        *n += 1;
    }
    let pooled = pooled().as_ref().is_some_and(|p| p.contains(&(t.resource as usize)));
    tracing::info!(
        "alias pool (MUD_ALIAS_SHOW): a barrier of {}x{} format {} (title object {:#x}, at {:#x}): layout {:#x} -> {:#x}, subresources \
         {:?}, flags {:#x}, in a {} list; in a pool heap {pooled}; taken from the undefined layout {}",
        desc.Width,
        desc.Height,
        desc.Format.0,
        t.resource as usize,
        crate::resource::address_of(t.resource).unwrap_or(0),
        t.layout_before,
        t.layout_after,
        t.subresources,
        t.flags,
        if list.compute() { "compute" } else { "drawing" },
        t.layout_before == UNDEFINED,
    );
}

/// At a layout: the pairs of members laid over each other in a heap that the
/// title lays over each other only in part ([`whole`]), how many and the
/// bytes laid over, and the first few, the largest overlap first.
fn partial_line(ones: &[&Member], sizes: &[(u64, u64, usize)], offsets: &[u64], overlaps: &[Vec<bool>], wholes: &[Vec<bool>]) {
    let mut pairs: Vec<(u64, usize, usize)> = Vec::new();
    for i in 0..ones.len() {
        for j in i + 1..ones.len() {
            if sizes[i].2 != sizes[j].2 || !overlaps[i][j] || wholes[i][j] {
                continue;
            }
            let common = (offsets[i] + sizes[i].0).min(offsets[j] + sizes[j].0).saturating_sub(offsets[i].max(offsets[j]));
            if common > 0 {
                pairs.push((common, i, j));
            }
        }
    }
    pairs.sort_unstable_by_key(|p| std::cmp::Reverse(p.0));
    let all: u64 = pairs.iter().map(|p| p.0).sum();
    let said = |i: usize| {
        let d = &ones[i].desc;
        format!("{}x{} format {} at {:#x}", d.Width, d.Height, d.Format.0, ones[i].address)
    };
    let first: Vec<String> = pairs.iter().take(12).map(|&(common, i, j)| format!("{} over {} ({} KB)", said(i), said(j), common >> 10)).collect();
    tracing::info!(
        "alias pool: members laid over each other whole that the title lays over each other only in part (MUD_ALIAS_WHOLE {}): {} pairs, \
         {} MB laid over; the largest: {}",
        if whole() { "on" } else { "off" },
        pairs.len(),
        all >> 20,
        first.join("; "),
    );
}

/// Which heap a texture of `desc` goes in on a host whose heaps hold one
/// kind: targets and depth, other textures.
fn kind(desc: &D3D12_RESOURCE_DESC) -> usize {
    usize::from((desc.Flags & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)).0 == 0)
}

fn lay_out(range: (usize, usize), generation: u64) -> Result<Layout, Why> {
    lay_out_of(range, generation, None)
}

/// [`lay_out`] of the members at the addresses `keep` only, if given
/// ([`relayout_s`]).
fn lay_out_of(range: (usize, usize), generation: u64, keep: Option<&HashSet<usize>>) -> Result<Layout, Why> {
    let host = crate::host::host().ok_or(Why::NoHeap)?;
    let mut members = crate::resource::pool_members(range.0, range.1).ok_or(Why::Busy)?;
    if let Some(keep) = keep {
        members.retain(|m| keep.contains(&m.address));
    }
    let pages = crate::inplace::pool_pages(range.0, range.1).ok_or(Why::Busy)?;
    // (In address order.)
    let under = |from: usize, to: usize| {
        let first = pages.partition_point(|p| p.0 < from & !(PAGE - 1));
        pages[first..].iter().take_while(move |p| p.0 < to).map(|p| p.1)
    };
    // Each page under `[from, to)` with the bytes of it the range holds.
    let spans = |from: usize, to: usize| {
        let first = pages.partition_point(|p| p.0 < from & !(PAGE - 1));
        pages[first..].iter().take_while(move |p| p.0 < to).map(move |&(at, page)| (page, (from.max(at) - at, to.min(at + PAGE) - at)))
    };
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    // SAFETY: a plain query into a structure of the size given.
    let one_heap = unsafe {
        host.device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS,
            (&raw mut options).cast(),
            size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS>() as u32,
        )
    }
    .is_ok()
        && options.ResourceHeapTier.0 >= D3D12_RESOURCE_HEAP_TIER_2.0;
    let mut ones: Vec<&Member> = Vec::new();
    let mut sizes: Vec<(u64, u64, usize)> = Vec::new();
    let mut by_page: HashMap<(usize, u64), Vec<usize>> = HashMap::new();
    // The same, with the bytes of the page each member holds.
    let mut by_bytes: HashMap<(usize, u64), Vec<(usize, usize, usize)>> = HashMap::new();
    for m in &members {
        // (`MUD_ALIAS_TITLE_PAGES`: mapped as the title maps it, not here.)
        if title_pages::on() && title_pages::eligible(&m.desc) {
            continue;
        }
        let mut under_it: Vec<(usize, u64)> = under(m.address, m.end).collect();
        // One the title gave no pages has no memory of the pool's.
        if under_it.is_empty() {
            continue;
        }
        // SAFETY: a plain query on a live device.
        let mut info = unsafe { host.device.GetResourceAllocationInfo(0, &[m.desc]) };
        if info.SizeInBytes == u64::MAX || info.Alignment == 0 {
            continue;
        }
        // `MUD_FORMAT_VIEWS=1`: no less than it takes made castable
        // (`crate::formatviews`); none otherwise.
        let casts = crate::formatviews::casts_for(m.desc.Format.0 as u32, m.desc.Flags.0 as u32, m.desc.SampleDesc.Count);
        if let Some((size, alignment)) = crate::formatviews::allocation(&m.desc, &casts) {
            info.SizeInBytes = info.SizeInBytes.max(size);
            info.Alignment = info.Alignment.max(alignment);
        }
        let i = ones.len();
        under_it.dedup();
        for page in under_it {
            by_page.entry(page).or_default().push(i);
        }
        for (page, (lo, hi)) in spans(m.address, m.end) {
            by_bytes.entry(page).or_default().push((i, lo, hi));
        }
        ones.push(m);
        sizes.push((info.SizeInBytes, info.Alignment.max(PAGE as u64), if one_heap { 0 } else { kind(&m.desc) }));
    }
    let mut shares: Vec<Vec<bool>> = vec![vec![false; ones.len()]; ones.len()];
    for there in by_page.values() {
        for &i in there {
            for &j in there {
                shares[i][j] = i != j;
            }
        }
    }
    // Whose bytes the title has in the same place (not only in one page).
    let overlaps = title_overlaps(ones.len(), by_bytes.values());
    let by_bytes_on = bytes();
    // Those of them the title lays the smaller of over the other (almost) whole.
    let title: Vec<usize> = ones.iter().map(|m| m.end - m.address).collect();
    let wholes = title_wholes(&title, by_bytes.values());
    let heaps_n = if one_heap { 1 } else { 2 };
    let allowed = if whole() {
        &wholes
    } else if by_bytes_on {
        &overlaps
    } else {
        &shares
    };
    let offsets = pack(&sizes, allowed, heaps_n);
    overlap_line(&ones, &sizes, &offsets, &overlaps, by_bytes_on);
    partial_line(&ones, &sizes, &offsets, &overlaps, &wholes);
    if let Some(size) = show() {
        show_partners(size, &ones, &sizes, &offsets, &by_bytes);
    }
    let flags: [D3D12_HEAP_FLAGS; 2] = if one_heap {
        [D3D12_HEAP_FLAG_NONE; 2]
    } else {
        [D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES, D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES]
    };
    let mut heaps: Vec<ID3D12Heap> = Vec::new();
    let mut held = 0u64;
    for n in 0..heaps_n {
        let sizes = &sizes;
        let in_it = || (0..ones.len()).filter(move |&i| sizes[i].2 == n);
        let top = in_it().map(|i| offsets[i] + sizes[i].0).max().unwrap_or(0).max(PAGE as u64);
        let alignment = in_it().map(|i| sizes[i].1).max().unwrap_or(PAGE as u64);
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: top.next_multiple_of(alignment),
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Alignment: alignment,
            Flags: flags[n],
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation.
        let made = unsafe { host.device.CreateHeap(&desc, &mut heap) };
        let Some(heap) = made.as_ref().ok().and(heap) else {
            tracing::warn!(error = ?made.err(), bytes = desc.SizeInBytes, "alias pool: no heap for its targets: each gets memory of its own");
            return Err(Why::NoHeap);
        };
        crate::host::name(&heap, || format!("the alias pool {:#x}+{:#x}, heap {n}", range.0, range.1 - range.0));
        // (`MUD_HEAP_PRIORITY`: the frame's targets, high; 2026-12-13.)
        crate::heap_priority::set(&host.device, &heap, crate::heap_priority::Kind::AliasPool, desc.SizeInBytes);
        // (`MUD_VRAM_LEDGER`: the card's memory by owner, `crate::vram`.)
        static SLOT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        crate::ledger::note(&heap, crate::ledger::slot_in(&SLOT, "the alias pool's heaps", true), desc.SizeInBytes, || {
            format!("the alias pool's heap {n}")
        });
        held += desc.SizeInBytes;
        heaps.push(heap);
    }
    let own: u64 = sizes.iter().map(|s| s.0).sum();
    COUNT[LAID_OUT].fetch_add(1, Relaxed);
    tracing::info!(
        "alias pool {:#x}+{:#x} laid out (MUD_ALIAS_SHARE): {} targets of {} with pages under them, {} MB with memory of their \
         own each, {} MB in {} heap(s); so far {} placed, {} with memory of their own made after a layout, {} of another \
         description, {} refused, {} put off (pages busy), {} heaps refused; {} taken into use, {} discarded, {} not (in a \
         compute list)",
        range.0,
        range.1 - range.0,
        ones.len(),
        members.len(),
        own >> 20,
        held >> 20,
        heaps.len(),
        COUNT[PLACED].load(Relaxed),
        COUNT[LATE].load(Relaxed),
        COUNT[UNLIKE].load(Relaxed),
        COUNT[REFUSED].load(Relaxed),
        COUNT[BUSY].load(Relaxed),
        COUNT[NO_HEAP].load(Relaxed),
        COUNT[FRESH].load(Relaxed),
        COUNT[DISCARDED].load(Relaxed),
        COUNT[NOT_DISCARDED].load(Relaxed),
    );
    let places = ones
        .iter()
        .enumerate()
        .map(|(i, m)| (m.address, Place { heap: sizes[i].2, offset: offsets[i], desc: m.desc }))
        .collect();
    Ok(Layout { range, generation, heaps, places, bytes: held, made_at: crate::host::now_ms(), relaid: false })
}

/// `D3D12_BARRIER_LAYOUT_UNDEFINED`.
const UNDEFINED: u32 = u32::MAX;

/// Whether a pool texture the title takes from the undefined layout keeps
/// its bytes, where no other member of the pool was taken into use over its
/// pages since this one last was (`MUD_POOL_KEEP=1`; off by default; with
/// `MUD_AB` naming it, on and off phase by phase): the aliasing barrier is
/// made, the discard (and `MUD_ALIAS_ZERO`'s zeroing) left out. The first
/// use of the pages by a texture, and a use after another member's, are
/// discarded as before (the compression metadata begun anew).
///
/// The console's card keeps the bytes over such a move, and the title reads
/// them: its history and accumulation textures (the irradiance cache's
/// 256x256 history, `IrradianceCache_ShadeVerify`; the disturber trail map,
/// `CS_CreateDisturberTrailMap`; 1280x720 targets) are taken from the
/// undefined layout and read before anything writes them again, the same
/// frame (`MUD_POOL_READ_FIRST`, play-1796973086). Here the discard wiped
/// them: 69 % of the irradiance cache's radiance zero.
pub(crate) fn pool_keep() -> bool {
    if let Some(on) = crate::ab::pick("MUD_POOL_KEEP") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_POOL_KEEP"))
}

/// Whether a pool texture only shaders write (unordered access, no render
/// target or depth use) that the title takes from the undefined layout
/// keeps its bytes whoever took its pages since (`MUD_POOL_KEEP_UAV=1`; off
/// by default; with `MUD_AB` naming it, on and off phase by phase;
/// 2026-12-13, the RT shadows' "pixelated" look): the aliasing barrier is
/// made, the discard (and `MUD_ALIAS_ZERO`'s zeroing) left out.
///
/// The ray-traced sun shadows trace one pixel in four or sixteen a frame
/// (`CS_RTDistantShadowTrace*TemporalUpsample4X32_Tiled`, the checkerboard
/// shadow masks) and take the rest from the frame before: the mask they
/// wrote then and the depth they compare with, read through `GatherRed` at
/// the reprojected place. Wiped by a discard, every 2x2 or 4x4 block shows
/// its one traced value, which is the pixelation. `MUD_POOL_KEEP` and
/// `MUD_ALIAS_TITLE_PAGES` keep a member only where no other member was
/// taken over its pages since; this keeps every one shaders alone write, as
/// the console's card does (it never discards). D3D12 asks a texture
/// without render target or depth use for nothing but the aliasing barrier
/// when it takes the memory (its contents are then what the memory holds),
/// so leaving out the discard is within the rules for these.
pub(crate) fn keep_uav() -> bool {
    if let Some(on) = crate::ab::pick("MUD_POOL_KEEP_UAV") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_POOL_KEEP_UAV"))
}

/// [`keep_uav`]'s choice for a texture of these uses: kept only with the
/// switch on, and only one shaders write that is neither a render target
/// nor depth (those need their compression metadata begun anew). Pure.
fn keeps_unordered(target: bool, depth: bool, unordered: bool, on: bool) -> bool {
    on && unordered && !target && !depth
}

/// The pool's 64 KiB blocks (a heap, by its address, and the block's
/// number) and who was taken into use over each last: the title object and
/// its host copy (both: a copy made again is another resource in the same
/// memory).
static OWNERS: Mutex<Option<HashMap<(usize, u64), (usize, usize)>>> = Mutex::new(None);

/// The bytes the host gives each pool copy, by copy (asked once).
static SIZES: Mutex<Option<HashMap<usize, u64>>> = Mutex::new(None);

/// Since the start: takings looked at for [`pool_keep`] (their place known),
/// those whose pages no other member was taken over since (the bytes kept
/// with the switch on), and those kept; then by kind (2026-12-12, R2 of the
/// full sweep): plain 2D members mapped as the title maps them
/// (`title_pages`) looked at and kept, the other members (levels, slices,
/// 3D, castable: the packed layout) looked at, whose pages were their own,
/// and kept ([`pool_keep`]), and pool members whose place was not known.
static KEEPS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];
const TITLE_LOOKED: usize = 3;
const TITLE_KEPT: usize = 4;
const PACKED_LOOKED: usize = 5;
const PACKED_OWN: usize = 6;
const PACKED_KEPT: usize = 7;
const PLACE_UNKNOWN: usize = 8;

/// Title object `object`, at title `address`, with pool copy `copy`, is
/// taken into use: whether its pages were last taken by it (and this copy),
/// noting it as theirs now. `None`: its place is not known.
fn taken_over(object: usize, address: usize, copy: &ID3D12Resource) -> Option<bool> {
    use windows::core::Interface;
    let (heap, offset) = {
        let g = state();
        let s = g.as_ref()?;
        s.layouts.iter().find_map(|l| {
            let p = l.places.get(&address)?;
            Some((l.heaps.get(p.heap)?.as_raw() as usize, p.offset))
        })?
    };
    let raw = copy.as_raw() as usize;
    let size = {
        let mut sizes = SIZES.lock().unwrap_or_else(|e| e.into_inner());
        let sizes = sizes.get_or_insert_with(Default::default);
        match sizes.get(&raw) {
            Some(&size) => size,
            None => {
                let host = crate::host::host()?;
                // SAFETY: plain queries of a live texture.
                let size = unsafe { host.device.GetResourceAllocationInfo(0, &[copy.GetDesc()]) }.SizeInBytes;
                if sizes.len() > 1 << 14 {
                    sizes.clear();
                }
                sizes.insert(raw, size);
                size
            }
        }
    };
    let block = PAGE as u64;
    let (first, end) = (offset / block, (offset + size.max(1)).div_ceil(block));
    let mut owners = OWNERS.lock().unwrap_or_else(|e| e.into_inner());
    let owners = owners.get_or_insert_with(Default::default);
    let mine = (first..end).all(|b| owners.get(&(heap, b)) == Some(&(object, raw)));
    for b in first..end {
        owners.insert((heap, b), (object, raw));
    }
    Some(mine)
}

/// [`KEEPS`] as a line, every ten seconds or so (`MUD_POOL_KEEP`).
fn keep_line() {
    static LINE: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    let was = LINE.load(Relaxed);
    if now.saturating_sub(was) < 10_000 || LINE.compare_exchange(was, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let [looked, own, kept, title_looked, title_kept, packed_looked, packed_own, packed_kept, place_unknown] =
        KEEPS.each_ref().map(|n| n.load(Relaxed));
    tracing::info!(
        looked,
        own_pages = own,
        kept,
        discarded = COUNT[DISCARDED].load(Relaxed),
        title_pages_looked = title_looked,
        title_pages_kept = title_kept,
        other_members_looked = packed_looked,
        other_members_own_pages = packed_own,
        other_members_kept = packed_kept,
        other_members_keep = if pool_keep() { "on" } else { "off" },
        place_unknown,
        shader_written_kept = COUNT[KEPT_UAV].load(Relaxed),
        shader_written_keep = if keep_uav() { "on" } else { "off" },
        "pool textures taken from the undefined layout, since the start: looked at, those whose pages no other member was taken \
         over since their last use, those that kept their bytes (MUD_POOL_KEEP), and discards; by kind: plain 2D members mapped as          the title maps them (MUD_ALIAS_TITLE_PAGES: kept where their tiles were their own), the other members (levels, slices, 3D,          castable: kept where their pages were their own only with MUD_POOL_KEEP); then those only shaders write kept whoever \
         took their pages (MUD_POOL_KEEP_UAV)"
    );
}

/// The title's barrier call `items` in `list`: each texture taken from the
/// undefined layout whose host copy is placed in a pool heap gets an
/// aliasing barrier and its named subresources discarded (module comment),
/// before the rest of the call is done.
#[cfg(windows)]
pub(crate) fn fresh(list: &crate::host::HostList, items: &[crate::list::groups::Item]) {
    use crate::list::groups::Item;
    if !ANY.load(Relaxed) {
        return;
    }
    for item in items {
        let Item::Texture(t) = item else { continue };
        if show().is_some() && !t.resource.is_null() && crate::resource::is_resource(t.resource) {
            show_barrier(list, t);
        }
        if t.layout_before != UNDEFINED || t.resource.is_null() || !crate::resource::is_resource(t.resource) {
            continue;
        }
        // (A member's copy is made here, at the latest: it is used next.)
        let in_pool = state()
            .as_ref()
            .is_some_and(|s| crate::resource::address_of(t.resource).is_some_and(|a| s.ranges.iter().any(|r| r.0 <= a && a < r.1)));
        if !in_pool {
            continue;
        }
        let Some(copy) = crate::resource::host_copy_with(t.resource, |h| h.texture.clone()) else { continue };
        if !pooled().as_ref().is_some_and(|p| p.contains(&(t.resource as usize))) {
            continue;
        }
        COUNT[FRESH].fetch_add(1, Relaxed);
        let barrier = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_ALIASING,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Aliasing: std::mem::ManuallyDrop::new(D3D12_RESOURCE_ALIASING_BARRIER {
                    pResourceBefore: std::mem::ManuallyDrop::new(None),
                    // SAFETY: a borrowed pointer the barrier never releases;
                    // the title's texture holds its copy until the list has run.
                    pResourceAfter: unsafe { std::mem::transmute_copy(&copy) },
                }),
            },
        };
        // SAFETY: an open list and a live texture.
        unsafe { list.list.barriers(&[barrier]) };
        // (`MUD_POOL_KEEP`: its pages last taken by it: its bytes are kept,
        // no discard, no zeroing. Who took them is noted either way.
        // `MUD_ALIAS_TITLE_PAGES`: a member mapped tile by tile keeps its
        // bytes where its tiles were last taken by it, as on the console,
        // whatever `MUD_POOL_KEEP` says: `title_pages::taken_over`.)
        if let Some(own) = title_pages::taken_over(&copy) {
            KEEPS[0].fetch_add(1, Relaxed);
            KEEPS[1].fetch_add(u64::from(own), Relaxed);
            KEEPS[2].fetch_add(u64::from(own), Relaxed);
            KEEPS[TITLE_LOOKED].fetch_add(1, Relaxed);
            KEEPS[TITLE_KEPT].fetch_add(u64::from(own), Relaxed);
            keep_line();
            if own {
                continue;
            }
        } else if let Some(address) = crate::resource::address_of(t.resource)
            && let Some(own) = taken_over(t.resource as usize, address, &copy)
        {
            KEEPS[0].fetch_add(1, Relaxed);
            KEEPS[1].fetch_add(u64::from(own), Relaxed);
            KEEPS[PACKED_LOOKED].fetch_add(1, Relaxed);
            KEEPS[PACKED_OWN].fetch_add(u64::from(own), Relaxed);
            let keep = own && pool_keep();
            if keep {
                KEEPS[2].fetch_add(1, Relaxed);
                KEEPS[PACKED_KEPT].fetch_add(1, Relaxed);
            }
            keep_line();
            if keep {
                continue;
            }
        } else {
            KEEPS[PLACE_UNKNOWN].fetch_add(1, Relaxed);
        }
        // SAFETY: a plain query of a live texture.
        let desc = unsafe { copy.GetDesc() };
        const RENDER_TARGET: u32 = 0x4;
        const UNORDERED_ACCESS: u32 = 0x8;
        const DEPTH_WRITE: u32 = 0x10;
        let flags = desc.Flags;
        let target = (flags & D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET).0 != 0;
        let depth = (flags & D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL).0 != 0;
        let unordered = (flags & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS).0 != 0;
        // (`MUD_POOL_KEEP_UAV`: a texture only shaders write keeps its
        // bytes, whoever took its pages last; the aliasing barrier above is
        // all D3D12 asks for one without target or depth use.)
        if keeps_unordered(target, depth, unordered, keep_uav()) {
            COUNT[KEPT_UAV].fetch_add(1, Relaxed);
            keep_line();
            continue;
        }
        let mips = u32::from(desc.MipLevels.max(1));
        let slices = if desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D { 1 } else { u32::from(desc.DepthOrArraySize.max(1)) };
        // Shaders may write it: its named subresources zeroed (`MUD_ALIAS_ZERO`).
        let zeroed = unordered && !depth && desc.SampleDesc.Count <= 1 && zero();
        let state = if list.compute() {
            // (`MUD_ALIAS_DISCARD_COMPUTE`: a target or depth texture shaders
            // may write, too.)
            (unordered && (discard_in_compute() || (!target && !depth))).then_some(UNORDERED_ACCESS)
        } else if target {
            Some(RENDER_TARGET)
        } else if depth {
            Some(DEPTH_WRITE)
        } else if unordered {
            Some(UNORDERED_ACCESS)
        } else {
            None
        };
        let Some(state) = state else {
            COUNT[NOT_DISCARDED].fetch_add(1, Relaxed);
            if zeroed {
                zero_named(list, t.resource, &copy, &desc, discards(t.subresources, mips, slices), mips * slices, UNORDERED_ACCESS);
            }
            continue;
        };
        crate::list::ensure_state(list, t.resource, state);
        let runs = discards(t.subresources, mips, slices);
        for &(first, n) in &runs {
            let region = D3D12_DISCARD_REGION { NumRects: 0, pRects: std::ptr::null(), FirstSubresource: first, NumSubresources: n };
            // SAFETY: an open list; the texture in the state discarding asks.
            unsafe { list.list.DiscardResource(&copy, (n != ALL).then_some(&raw const region)) };
        }
        COUNT[DISCARDED].fetch_add(1, Relaxed);
        if zeroed {
            zero_named(list, t.resource, &copy, &desc, runs, mips * slices, state);
        }
    }
}

/// `MUD_ALIAS_ZERO=1` (off by default; `MUD_AB` can pick it): a pool
/// texture shaders may write (not depth, not multisampled), taken into use
/// from the undefined layout ([`fresh`]), has the subresources named zeroed
/// on the card there, after its discard: a copy from a buffer of zeros.
///
/// Why: the pool's textures share memory, and what one left is what the
/// next holds where it is not written. The title never clears these; the
/// ray-tracing pre-pass (`CS_RayPrePass_Opaque_SSR`) skips 228,712 pixels a
/// frame of its 640x360 R32F output, which then held another texture's
/// floats: 359 NaN a frame, 356 of them on skipped pixels, and the spatial
/// filter after it ~20.8K NaN (the speckles; DZ4, play-1796970683). Each
/// target with memory of its own (`MUD_ALIAS_SHARE=0`, DZ5,
/// play-1796970869) had none, and 603 MB more of the card's memory.
pub(crate) fn zero() -> bool {
    if let Some(on) = crate::ab::pick("MUD_ALIAS_ZERO") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| zero_of(std::env::var("MUD_ALIAS_ZERO").ok().as_deref()))
}

/// [`zero`] as set: on only for `1`.
fn zero_of(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

/// The copy destination's state.
const COPY_DEST: u32 = 0x400;

/// The most bytes a subresource of one may have to be zeroed (its buffer of
/// zeros is that large at most).
const ZERO_MOST: u64 = 64 << 20;

/// The buffers of zeros made (committed on the card, so zeroed by D3D12),
/// with their bytes; the last is the largest. Kept: lists recorded with an
/// older one may still be on the card.
static ZEROS: Mutex<Vec<(ID3D12Resource, u64)>> = Mutex::new(Vec::new());

/// A buffer of at least `bytes` zeros.
fn zeros(bytes: u64) -> Option<ID3D12Resource> {
    let mut made = ZEROS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((buffer, size)) = made.last()
        && *size >= bytes
    {
        return Some(buffer.clone());
    }
    if bytes > ZERO_MOST {
        return None;
    }
    let size = bytes.next_power_of_two().max(4 << 20);
    let buffer = crate::host::host()?.later_uav_buffer(size)?;
    crate::host::name(&buffer, || "zeros for the alias pool's textures (MUD_ALIAS_ZERO)".into());
    made.push((buffer.clone(), size));
    Some(buffer)
}

/// Since the start ([`zero_named`]): textures zeroed, subresources, bytes,
/// textures left as they were (a subresource larger than [`ZERO_MOST`], or
/// no buffer).
static ZEROED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// The subresources `runs` names ([`discards`]; `all` of them for [`ALL`])
/// of pool texture `copy` (the title's `resource`, of `desc`) zeroed in
/// `list`, and the texture back in `after`.
fn zero_named(
    list: &crate::host::HostList,
    resource: crate::object::This,
    copy: &ID3D12Resource,
    desc: &D3D12_RESOURCE_DESC,
    runs: Vec<(u32, u32)>,
    all: u32,
    after: u32,
) {
    let subresources: Vec<u32> = runs.iter().flat_map(|&(first, n)| if n == ALL { 0..all } else { first..first.saturating_add(n).min(all) }).collect();
    let Some(host) = crate::host::host() else { return };
    let mut footprints = Vec::with_capacity(subresources.len());
    let mut most = 0u64;
    for &sub in &subresources {
        let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut bytes = 0u64;
        // SAFETY: a plain query of a description.
        unsafe { host.device.GetCopyableFootprints(desc, sub, 1, 0, Some(&mut footprint), None, None, Some(&mut bytes)) };
        most = most.max(bytes);
        footprints.push((sub, footprint));
    }
    let Some(zeros) = zeros(most).filter(|_| most > 0) else {
        ZEROED[3].fetch_add(1, Relaxed);
        return;
    };
    let timed = list.own_begin("the alias pool's textures zeroed (MUD_ALIAS_ZERO)");
    crate::list::ensure_state(list, resource, COPY_DEST);
    for (sub, footprint) in &footprints {
        // SAFETY: an open list; the texture in the copy destination's state,
        // the buffer holds the footprint's bytes from offset 0.
        unsafe {
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(copy),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: *sub },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&zeros),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *footprint },
            };
            list.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        }
    }
    crate::list::ensure_state(list, resource, after);
    list.cost_end(timed);
    let bytes: u64 = footprints.iter().map(|(_, f)| u64::from(f.Footprint.RowPitch) * u64::from(f.Footprint.Height) * u64::from(f.Footprint.Depth)).sum();
    ZEROED[0].fetch_add(1, Relaxed);
    ZEROED[1].fetch_add(footprints.len() as u64, Relaxed);
    ZEROED[2].fetch_add(bytes, Relaxed);
    zero_line();
}

/// Every ten seconds while textures are zeroed: [`ZEROED`] per frame.
fn zero_line() {
    static LAST: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
    let now = crate::host::now_ms();
    let last = LAST[4].load(Relaxed);
    if now < last + 10_000 || LAST[4].compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let frame = crate::frame::current();
    let frames = frame.saturating_sub(LAST[5].swap(frame, Relaxed)).max(1) as f64;
    let d: [f64; 4] = std::array::from_fn(|i| {
        let v = ZEROED[i].load(Relaxed);
        v.saturating_sub(LAST[i].swap(v, Relaxed)) as f64 / frames
    });
    tracing::info!(
        "the alias pool's textures shaders write, zeroed as they are taken into use (MUD_ALIAS_ZERO), per frame: {:.1} textures, {:.1} \
         subresources, {:.2} MB; {:.2} left as they were (too large or no buffer); on the card: the OURS line's \
         \"the alias pool's textures zeroed\" (MUD_SHADER_COSTS)",
        d[0],
        d[1],
        d[2] / (1 << 20) as f64,
        d[3],
    );
}

/// A run of [`discards`] that is the whole texture.
const ALL: u32 = u32::MAX;

/// The runs of subresources (first, count) a barrier's subresource range
/// `[first level, levels, first slice, slices, first plane, planes]` names,
/// in a texture of `mips` levels and `slices` slices. Levels 0: the first
/// word is one subresource's index, all of them when it is `u32::MAX`.
fn discards(r: [u32; 6], mips: u32, slices: u32) -> Vec<(u32, u32)> {
    let [first_mip, levels, first_slice, n_slices, first_plane, planes] = r;
    if levels == 0 {
        return if first_mip == u32::MAX {
            // Every subresource ([`ALL`]: the whole texture, every plane).
            vec![(0, ALL)]
        } else {
            vec![(first_mip, 1)]
        };
    }
    let levels = levels.min(mips.saturating_sub(first_mip));
    let mut out = Vec::new();
    for plane in first_plane..first_plane + planes.max(1) {
        for slice in first_slice..(first_slice + n_slices.max(1)).min(slices) {
            if levels > 0 {
                out.push((first_mip + slice * mips + plane * mips * slices, levels));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_textures_shaders_alone_write_keep_their_bytes_with_the_switch() {
        // On: a texture only shaders write keeps its bytes.
        assert!(keeps_unordered(false, false, true, true));
        // Render targets and depth begin their compression metadata anew;
        // one shaders cannot write is not discarded anyway.
        for (target, depth, unordered) in [(true, false, true), (false, true, true), (true, false, false), (false, true, false), (false, false, false)] {
            assert!(!keeps_unordered(target, depth, unordered, true), "{target} {depth} {unordered}");
        }
        // Off: discarded as before.
        assert!(!keeps_unordered(false, false, true, false));
    }

    #[test]
    fn only_textures_that_share_a_page_overlap() {
        // Three of 1 MiB: 0 and 1 share a page, 2 shares none.
        let sizes = [(1 << 20, PAGE as u64, 0), (1 << 20, PAGE as u64, 0), (1 << 20, PAGE as u64, 0)];
        let mut shares = vec![vec![false; 3]; 3];
        shares[0][1] = true;
        shares[1][0] = true;
        let at = pack(&sizes, &shares, 1);
        assert_eq!(at[0], at[1], "sharing a page: the same memory");
        assert!(at[2] >= at[0] + (1 << 20) || at[2] + (1 << 20) <= at[0], "no page shared: apart");
    }

    #[test]
    fn a_larger_one_overlaps_only_those_it_shares_with() {
        let sizes = [(4 << 20, PAGE as u64, 0), (1 << 20, PAGE as u64, 0), (1 << 20, PAGE as u64, 0)];
        let mut shares = vec![vec![false; 3]; 3];
        for (a, b) in [(0, 1), (0, 2)] {
            shares[a][b] = true;
            shares[b][a] = true;
        }
        let at = pack(&sizes, &shares, 1);
        // 1 and 2 may lie in 0, not in each other.
        assert!(at[1] + (1 << 20) <= at[2] || at[2] + (1 << 20) <= at[1]);
    }

    /// Two 640x360 four-byte targets the title has end to end share a page
    /// and no byte: by bytes they are kept apart (by pages they lay over
    /// each other); two the title has over each other may still be.
    #[test]
    fn neighbours_in_one_page_are_kept_apart_by_bytes() {
        const SIZE: usize = 640 * 360 * 4;
        let (a, b, c) = (0usize, SIZE, 0usize);
        // Each member's pages (the title's own, one to one) with its bytes.
        let mut pages: HashMap<usize, Vec<(usize, usize, usize)>> = HashMap::new();
        for (i, from) in [(0, a), (1, b), (2, c)] {
            let to = from + SIZE;
            for page in (from / PAGE)..to.div_ceil(PAGE) {
                let at = page * PAGE;
                pages.entry(page).or_default().push((i, from.max(at) - at, to.min(at + PAGE) - at));
            }
        }
        let overlaps = title_overlaps(3, pages.values());
        assert!(!overlaps[0][1] && !overlaps[1][0], "end to end: no byte in common");
        assert!(overlaps[0][2] && overlaps[2][0], "over each other in the title");
        let shares: Vec<Vec<bool>> = (0..3).map(|i| (0..3).map(|j| i != j && pages.values().any(|t| t.iter().any(|m| m.0 == i) && t.iter().any(|m| m.0 == j))).collect()).collect();
        assert!(shares[0][1], "by pages they share one");
        let sizes = [(SIZE as u64, PAGE as u64, 0); 3];
        let by_bytes = pack(&sizes, &overlaps, 1);
        assert!(by_bytes[0] + SIZE as u64 <= by_bytes[1] || by_bytes[1] + SIZE as u64 <= by_bytes[0], "kept apart: {by_bytes:?}");
        let by_pages = pack(&sizes, &shares, 1);
        assert_eq!(by_pages[0], by_pages[1], "by pages: laid over each other");
    }

    /// A member the title lays only in part over another is kept apart from
    /// it; one it lays whole (or nearly) over another may lie over it.
    #[test]
    fn only_members_the_title_lays_over_whole_may_overlap() {
        const SIZE: usize = 640 * 360 * 4;
        // 0: in part over 1 (500 KB of 900); 2: whole inside 1.
        let starts = [0usize, SIZE - 500 * 1024, SIZE];
        let title = [SIZE, 4 * SIZE, SIZE];
        let mut pages: HashMap<usize, Vec<(usize, usize, usize)>> = HashMap::new();
        for (i, (&from, &len)) in starts.iter().zip(&title).enumerate() {
            let to = from + len;
            for page in (from / PAGE)..to.div_ceil(PAGE) {
                let at = page * PAGE;
                pages.entry(page).or_default().push((i, from.max(at) - at, to.min(at + PAGE) - at));
            }
        }
        let wholes = title_wholes(&title, pages.values());
        assert!(!wholes[0][1], "in part: kept apart");
        assert!(wholes[1][2] && wholes[2][1], "whole inside: may overlap");
        assert!(title_overlaps(3, pages.values())[0][1], "by bytes they would");
    }

    /// `MUD_ALIAS_WHOLE`: on unless `0`.
    #[test]
    fn members_overlap_only_where_the_title_nests_them_unless_told_not_to() {
        assert!(whole_of(None) && whole_of(Some("1")) && !whole_of(Some("0")) && !whole_of(Some(" 0 ")));
    }

    /// `MUD_ALIAS_ZERO`: on only for `1`.
    #[test]
    fn pool_textures_are_zeroed_only_when_asked() {
        assert!(!zero_of(None) && !zero_of(Some("0")) && zero_of(Some(" 1 ")));
    }

    #[test]
    fn discards_name_the_subresources_asked() {
        // All of them.
        assert_eq!(discards([u32::MAX, 0, 0, 0, 0, 0], 4, 2), vec![(0, ALL)]);
        // One by index.
        assert_eq!(discards([5, 0, 0, 0, 0, 0], 4, 2), vec![(5, 1)]);
        // Levels 1-2 of slice 1.
        assert_eq!(discards([1, 2, 1, 1, 0, 1], 4, 2), vec![(5, 2)]);
        // Level 0 of both slices.
        assert_eq!(discards([0, 1, 0, 2, 0, 1], 4, 2), vec![(0, 1), (4, 1)]);
    }
}
