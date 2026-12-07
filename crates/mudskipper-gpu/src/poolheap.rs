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
static COUNT: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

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
    if let Some(p) = pooled().as_mut() {
        p.remove(&object);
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

/// Which heap a texture of `desc` goes in on a host whose heaps hold one
/// kind: targets and depth, other textures.
fn kind(desc: &D3D12_RESOURCE_DESC) -> usize {
    usize::from((desc.Flags & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)).0 == 0)
}

fn lay_out(range: (usize, usize), generation: u64) -> Result<Layout, Why> {
    let host = crate::host::host().ok_or(Why::NoHeap)?;
    let members = crate::resource::pool_members(range.0, range.1).ok_or(Why::Busy)?;
    let pages = crate::inplace::pool_pages(range.0, range.1).ok_or(Why::Busy)?;
    // (In address order.)
    let under = |from: usize, to: usize| {
        let first = pages.partition_point(|p| p.0 < from & !(PAGE - 1));
        pages[first..].iter().take_while(move |p| p.0 < to).map(|p| p.1)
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
    for m in &members {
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
    let heaps_n = if one_heap { 1 } else { 2 };
    let offsets = pack(&sizes, &shares, heaps_n);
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
    Ok(Layout { range, generation, heaps, places })
}

/// `D3D12_BARRIER_LAYOUT_UNDEFINED`.
const UNDEFINED: u32 = u32::MAX;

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
        // SAFETY: a plain query of a live texture.
        let desc = unsafe { copy.GetDesc() };
        const RENDER_TARGET: u32 = 0x4;
        const UNORDERED_ACCESS: u32 = 0x8;
        const DEPTH_WRITE: u32 = 0x10;
        let flags = desc.Flags;
        let target = (flags & D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET).0 != 0;
        let depth = (flags & D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL).0 != 0;
        let unordered = (flags & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS).0 != 0;
        let state = if list.compute() {
            (unordered && !target && !depth).then_some(UNORDERED_ACCESS)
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
            continue;
        };
        crate::list::ensure_state(list, t.resource, state);
        let mips = u32::from(desc.MipLevels.max(1));
        let slices = if desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D { 1 } else { u32::from(desc.DepthOrArraySize.max(1)) };
        for (first, n) in discards(t.subresources, mips, slices) {
            let region = D3D12_DISCARD_REGION { NumRects: 0, pRects: std::ptr::null(), FirstSubresource: first, NumSubresources: n };
            // SAFETY: an open list; the texture in the state discarding asks.
            unsafe { list.list.DiscardResource(&copy, (n != ALL).then_some(&raw const region)) };
        }
        COUNT[DISCARDED].fetch_add(1, Relaxed);
    }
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
