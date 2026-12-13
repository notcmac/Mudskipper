//! The alias pool's targets mapped page by page as the title maps them
//! (`MUD_ALIAS_TITLE_PAGES=1`; off by default; read once, since a host copy
//! keeps the memory it was made in). The decompile plan's R2.2 (chapter 9,
//! P3), 2026-12-12.
//!
//! The title fits every transient render target in 0x2C60 physical pages
//! (710 MB, FUN_141d488a0): each member has an address range of its own
//! (FUN_142473e20) whose 64 KiB pages it maps (FUN_142474660) to pages of
//! that array by lifetime, members whose passes do not overlap on the same
//! pages. Our packer (`super::lay_out`) gives each member a range of one
//! heap where all it would overlap shares a page with it: 1,027 MB in M7
//! (2026-12-10), 1,632 MB at the user's 4K output (member addresses 3,560 MB),
//! and laid out late it collapsed to 3.4 GB.
//!
//! With the switch, a member that is a plain 2D texture (one level, one
//! slice, one sample; [`eligible`]) gets a reserved texture
//! (`CreateReservedResource`, 64 KiB tiles in the card's order) instead,
//! whose tiles are mapped (`UpdateTileMappings` on the host's queue, before
//! the list that first uses it runs) as the title maps its pages:
//! - tile `t` shows the heap tile of the physical page under the member's
//!   `t`-th title page where the member covers that page whole: one heap
//!   tile per physical page of the title's ([`Tiles::page`]);
//! - where the member covers a page in part (its first or last page: the
//!   title packs targets end to end, and two in use at once may share a page
//!   with their bytes apart, `MUD_ALIAS_WHOLE`'s lesson), where a physical
//!   page comes twice in it, where the title gave the page none, and past the
//!   title's pages (the host's layout may take more tiles), a tile of its own
//!   ([`Tiles::own`]), given back [`REST_MS`] after the member goes.
//!
//! Two copies then share a tile only where the title lays both over a whole
//! page, which it never has in use at once. Taking one into use (the
//! aliasing barrier and the discard, `super::fresh`) is as for the packed
//! layout, which leaves these members out. Other members (levels, slices,
//! samples, castable formats) stay with the packed layout.
//!
//! What it may cost: a reserved texture is not compressed on some cards
//! (AMD's DCC on render targets); the frame time on and off is the A/B
//! (keep it off if it costs over 0.3 ms). Needs resource heap tier 2 and
//! tiled resources (nothing changes otherwise).

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;

/// Bytes of a tile and of the title's page.
const TILE: u64 = 64 << 10;
/// Tiles of each heap the tiles are taken from (64 MiB).
const HEAP_TILES: u32 = 1024;
/// How long a member's own tiles rest after it goes before another takes
/// them (lists that named it may still run).
const REST_MS: u64 = 10_000;

/// Whether the switch is on (read once).
pub(crate) fn on() -> bool {
    static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static ABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // Off unless set to something other than `0` or `off` (`1` turns it on).
    // Mud's merge (a5094fe) made it on by default; off by default again since
    // 2026-12-12 at the user's word ("set those for default values for those
    // switches on amd side": `MUD_ALIAS_TITLE_PAGES=0`).
    // (On by default again since 2026-12-13 at the user's word ("ok make those default"): with it off the RT shadows' history was wiped every frame; `0` or `off` turns it off.)
    if !*ASKED.get_or_init(|| std::env::var("MUD_ALIAS_TITLE_PAGES").map_or(true, |v| !matches!(v.trim(), "0" | "off"))) {
        return false;
    }
    if let Some(&able) = ABLE.get() {
        return able;
    }
    // (Asked of the card once there is one.)
    if crate::host::host().is_none() {
        return false;
    }
    *ABLE.get_or_init(|| {
        let on = able();
        if on {
            tracing::info!(
                "alias pool: plain 2D targets are reserved textures whose 64 KiB tiles show the physical pages the title maps under \
                 them (MUD_ALIAS_TITLE_PAGES)"
            );
        } else {
            tracing::warn!("alias pool: MUD_ALIAS_TITLE_PAGES asked, but the card has no resource heap tier 2 or no tiled resources: off");
        }
        on
    })
}

/// Whether the card takes it: resource heap tier 2 (targets and other
/// textures in one heap) and tiled resources.
fn able() -> bool {
    let Some(host) = crate::host::host() else { return false };
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    // SAFETY: a plain query into a structure of the size given.
    let asked = unsafe {
        host.device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS,
            (&raw mut options).cast(),
            size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS>() as u32,
        )
    };
    asked.is_ok()
        && options.ResourceHeapTier.0 >= D3D12_RESOURCE_HEAP_TIER_2.0
        && options.TiledResourcesTier.0 >= D3D12_TILED_RESOURCES_TIER_1.0
}

/// Whether a member of host description `desc` is mapped here: a 2D
/// texture of one level, one slice and one sample, of a format with no
/// casts (`crate::formatviews`).
pub(crate) fn eligible(desc: &D3D12_RESOURCE_DESC) -> bool {
    desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.MipLevels == 1
        && desc.DepthOrArraySize == 1
        && desc.SampleDesc.Count <= 1
        && crate::formatviews::casts_for(desc.Format.0 as u32, desc.Flags.0 as u32, desc.SampleDesc.Count).is_empty()
}

/// Where a tile lies: which of [`Tiles::heaps`], and the tile in it.
type At = (u32, u32);

/// The tiles: heaps of [`HEAP_TILES`] each, the tile of each physical page
/// of the title's, the tiles of their own each member has, and those given
/// back.
#[derive(Default)]
struct Tiles {
    heaps: Vec<ID3D12Heap>,
    /// The next tile never taken, in the last heap.
    next: u32,
    /// By the title's physical page (its section and byte offset,
    /// `crate::inplace::pool_pages`): its tile.
    pages: HashMap<(usize, u64), At>,
    /// By member (the title object): its own tiles.
    owned: HashMap<usize, Vec<At>>,
    /// Own tiles of members gone, and since when (ms).
    resting: VecDeque<(u64, Vec<At>)>,
    free: Vec<At>,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Tiles {}

static TILES: Mutex<Option<Tiles>> = Mutex::new(None);

/// Taking a member into use (`super::fresh`) keeps its bytes where every
/// tile it shows was last taken by it (2026-12-12, the visuals agent's check
/// before the drive): as on the console, whose card keeps a physical page's
/// bytes until another member is taken over it, and whose title reads its
/// history textures (the irradiance cache's 256x256 history, the disturber
/// trail map) right after taking them from the undefined layout. The packed
/// layout's keep (`MUD_POOL_KEEP`) finds its members by their place in a
/// heap, which these have none of, so every taking of them was a discard.
/// A tile another member was taken over since (the title's lifetimes, a
/// shared physical page), or the member's first taking, is discarded as
/// before (its compression metadata begun anew).
#[derive(Default)]
struct Takers {
    /// By copy (its pointer): the tiles it shows and its title object.
    tiles_of: HashMap<usize, (usize, Vec<At>)>,
    /// By tile: the last copy taken into use over it.
    last: HashMap<At, usize>,
}

static TAKERS: Mutex<Option<Takers>> = Mutex::new(None);

impl Takers {
    /// Copy `copy` is taken into use: whether every tile of it was last
    /// taken by it (`None`: not one of these), noting it as theirs now.
    fn take(&mut self, copy: usize) -> Option<bool> {
        let (_, tiles) = self.tiles_of.get(&copy)?;
        let mine = !tiles.is_empty() && tiles.iter().all(|t| self.last.get(t) == Some(&copy));
        for &t in tiles {
            self.last.insert(t, copy);
        }
        Some(mine)
    }

    /// The copies of title object `object` are gone.
    fn forget(&mut self, object: usize) {
        let copies: Vec<usize> = self.tiles_of.iter().filter(|(_, (o, _))| *o == object).map(|(&c, _)| c).collect();
        for c in copies {
            if let Some((_, tiles)) = self.tiles_of.remove(&c) {
                for t in tiles {
                    if self.last.get(&t) == Some(&c) {
                        self.last.remove(&t);
                    }
                }
            }
        }
    }
}

/// [`Takers::take`] for the copy `copy` of a member, as `super::fresh` asks
/// it; `None` with the switch off or for a copy not mapped here.
pub(crate) fn taken_over(copy: &ID3D12Resource) -> Option<bool> {
    use windows::core::Interface;
    if !on() {
        return None;
    }
    TAKERS.lock().unwrap_or_else(|e| e.into_inner()).as_mut()?.take(copy.as_raw() as usize)
}

impl Tiles {
    /// A tile never taken (a new heap when the last is full).
    fn fresh(&mut self) -> Option<At> {
        if self.heaps.is_empty() || self.next == HEAP_TILES {
            let host = crate::host::host()?;
            let desc = D3D12_HEAP_DESC {
                SizeInBytes: u64::from(HEAP_TILES) * TILE,
                Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                Alignment: TILE,
                Flags: D3D12_HEAP_FLAG_NONE,
            };
            let mut heap: Option<ID3D12Heap> = None;
            // SAFETY: plain creation.
            let made = unsafe { host.device.CreateHeap(&desc, &mut heap) };
            let heap = made.ok().and(heap)?;
            let n = self.heaps.len();
            crate::host::name(&heap, || format!("the alias pool's tiles as the title maps them, heap {n}"));
            // (`MUD_HEAP_PRIORITY`: the frame's targets, high; 2026-12-13.)
            crate::heap_priority::set(&host.device, &heap, crate::heap_priority::Kind::TitlePages, desc.SizeInBytes);
            static SLOT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
            crate::ledger::note(&heap, crate::ledger::slot_in(&SLOT, "the alias pool's heaps", true), desc.SizeInBytes, || {
                format!("the alias pool's tiles, heap {n}")
            });
            self.heaps.push(heap);
            self.next = 0;
            COUNT[HEAPS].fetch_add(1, Relaxed);
        }
        let at = (self.heaps.len() as u32 - 1, self.next);
        self.next += 1;
        Some(at)
    }

    /// The tile of the title's physical page `page`.
    fn page(&mut self, page: (usize, u64)) -> Option<At> {
        if let Some(&at) = self.pages.get(&page) {
            return Some(at);
        }
        let at = self.fresh()?;
        self.pages.insert(page, at);
        COUNT[PAGES].fetch_add(1, Relaxed);
        Some(at)
    }

    /// A tile of member `object`'s own: one given back that rested long
    /// enough at `now` (ms), else a new one.
    fn own(&mut self, object: usize, now: u64) -> Option<At> {
        while self.resting.front().is_some_and(|(at, _)| at + REST_MS <= now) {
            if let Some((_, tiles)) = self.resting.pop_front() {
                self.free.extend(tiles);
            }
        }
        let at = match self.free.pop() {
            Some(at) => at,
            None => {
                COUNT[OWN].fetch_add(1, Relaxed);
                self.fresh()?
            }
        };
        self.owned.entry(object).or_default().push(at);
        Some(at)
    }
}

// Since the start.
const MAPPED: usize = 0;
const PAGES: usize = 1;
const OWN: usize = 2;
const HEAPS: usize = 3;
const REFUSED: usize = 4;
const SHARED_TILES: usize = 5;
const OWN_TILES: usize = 6;
static COUNT: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

/// For each of a member's `tiles` (in the card's order): the physical page of
/// its title page of the same number if the member covers that page whole
/// and it came first in it, else `None` (a tile of its own). `title` is its
/// title memory `[address, end)`, `pages` the physical page under each of
/// its title pages (`None`: the title gave it none), in address order from
/// the page `address` lies in.
fn plan(tiles: u32, title: (usize, usize), pages: &[Option<(usize, u64)>]) -> Vec<Option<(usize, u64)>> {
    let (address, end) = title;
    let page = TILE as usize;
    let first = address - address % page;
    let mut seen = std::collections::HashSet::new();
    (0..tiles as usize)
        .map(|t| {
            let from = first + t * page;
            let whole = from >= address && from + page <= end;
            let p = (*pages.get(t)?)?;
            (whole && seen.insert(p)).then_some(p)
        })
        .collect()
}

/// The host copy of member `object` (title memory `[address, end)`) of
/// host description `desc`, a reserved texture mapped as the title maps the
/// member's pages; `None`: not made here (the caller goes on as before).
pub(crate) fn texture(
    object: usize,
    address: usize,
    desc: &D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
    clear: Option<&[u32; 5]>,
) -> Option<ID3D12Resource> {
    let bytes = crate::resource::title_bytes(object as crate::object::This)? as usize;
    let end = address.checked_add(bytes)?;
    // The physical page under each of its title pages.
    let Some(found) = crate::inplace::pool_pages(address, end) else {
        COUNT[REFUSED].fetch_add(1, Relaxed);
        return None;
    };
    let first = address - address % TILE as usize;
    let n = (end - first).div_ceil(TILE as usize);
    let mut pages: Vec<Option<(usize, u64)>> = vec![None; n];
    for (at, page) in found {
        if let Some(slot) = at.checked_sub(first).map(|o| o / TILE as usize).and_then(|i| pages.get_mut(i)) {
            *slot = Some(page);
        }
    }
    mapped(object, (address, end), &pages, desc, state, clear)
}

/// [`texture`] for member `object` over title memory `title`, the physical
/// page under each of its title pages being `pages` (from the page its start
/// lies in): the reserved texture made and its tiles mapped.
fn mapped(
    object: usize,
    title: (usize, usize),
    pages: &[Option<(usize, u64)>],
    desc: &D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
    clear: Option<&[u32; 5]>,
) -> Option<ID3D12Resource> {
    let host = crate::host::host()?;
    let refused = || {
        COUNT[REFUSED].fetch_add(1, Relaxed);
        None
    };
    let mut reserved_desc = *desc;
    reserved_desc.Layout = D3D12_TEXTURE_LAYOUT_64KB_UNDEFINED_SWIZZLE;
    reserved_desc.Alignment = 0;
    let mut texture: Option<ID3D12Resource> = None;
    // SAFETY: plain creation; the clear value has the D3D12 layout (format,
    // then the values) and lives through the call.
    let made = unsafe {
        host.device.CreateReservedResource(&reserved_desc, state, clear.map(|c| std::ptr::from_ref(c).cast()), &mut texture)
    };
    let Some(texture) = made.ok().and(texture) else { return refused() };
    // How the card cuts it: its one subresource's tiles, or its packed ones.
    let mut total = 0u32;
    let mut packed = D3D12_PACKED_MIP_INFO::default();
    let mut shape = D3D12_TILE_SHAPE::default();
    let mut count = 1u32;
    let mut tiling = D3D12_SUBRESOURCE_TILING::default();
    // SAFETY: outputs of our own, room for one subresource's tiling.
    unsafe {
        host.device.GetResourceTiling(
            &texture,
            Some(&raw mut total),
            Some(&raw mut packed),
            Some(&raw mut shape),
            Some(&raw mut count),
            0,
            &raw mut tiling,
        );
    }
    if total == 0 {
        return refused();
    }
    let standard = packed.NumStandardMips == 1;
    let width = if standard { tiling.WidthInTiles.max(1) } else { 1 };
    let per_row = u32::from(tiling.HeightInTiles.max(1)) * width;
    let plan = plan(total, title, pages);
    let now = crate::host::now_ms();
    let tiles: Vec<At> = {
        let mut g = TILES.lock().unwrap_or_else(|e| e.into_inner());
        let t = g.get_or_insert_with(Tiles::default);
        let mut out = Vec::with_capacity(plan.len());
        for p in &plan {
            let at = match *p {
                Some(page) => t.page(page),
                None => t.own(object, now),
            };
            let Some(at) = at else { return refused() };
            out.push(at);
        }
        out
    };
    // One call a heap: a region of one tile for each tile it shows.
    let mut by_heap: HashMap<u32, (Vec<D3D12_TILED_RESOURCE_COORDINATE>, Vec<u32>)> = HashMap::new();
    for (t, &(heap, index)) in tiles.iter().enumerate() {
        let t = t as u32;
        let at = if standard {
            D3D12_TILED_RESOURCE_COORDINATE { X: t % width, Y: (t / width) % u32::from(tiling.HeightInTiles.max(1)), Z: t / per_row, Subresource: 0 }
        } else {
            // (Packed: the tiles of the packed levels, from the first.)
            D3D12_TILED_RESOURCE_COORDINATE { X: t, Y: 0, Z: 0, Subresource: 0 }
        };
        let e = by_heap.entry(heap).or_default();
        e.0.push(at);
        e.1.push(index);
    }
    let heaps: Vec<ID3D12Heap> = {
        let g = TILES.lock().unwrap_or_else(|e| e.into_inner());
        g.as_ref().map(|t| t.heaps.clone()).unwrap_or_default()
    };
    for (heap, (coordinates, starts)) in &by_heap {
        let Some(h) = heaps.get(*heap as usize) else { return refused() };
        let n = coordinates.len();
        let sizes = vec![D3D12_TILE_REGION_SIZE { NumTiles: 1, ..Default::default() }; n];
        let flags = vec![D3D12_TILE_RANGE_FLAG_NONE; n];
        let counts = vec![1u32; n];
        if !standard {
            // Packed levels are mapped as one region from their first tile.
            let at = D3D12_TILED_RESOURCE_COORDINATE { X: 0, Y: 0, Z: 0, Subresource: u32::from(packed.NumStandardMips) };
            let size = D3D12_TILE_REGION_SIZE { NumTiles: packed.NumTilesForPackedMips, ..Default::default() };
            if by_heap.len() != 1 || n as u32 != packed.NumTilesForPackedMips {
                return refused();
            }
            // SAFETY: a live reserved texture and a live heap of ours; one
            // region of its packed tiles; `n` ranges of one tile each, in
            // arrays of that length that live through the call.
            unsafe {
                host.queue().UpdateTileMappings(
                    &texture,
                    1,
                    Some(&raw const at),
                    Some(&raw const size),
                    h,
                    n as u32,
                    Some(flags.as_ptr()),
                    Some(starts.as_ptr()),
                    Some(counts.as_ptr()),
                    D3D12_TILE_MAPPING_FLAG_NONE,
                );
            }
            continue;
        }
        // SAFETY: a live reserved texture and a live heap of ours; `n`
        // regions of one tile each and `n` ranges of one tile each, in
        // arrays of that length that live through the call.
        unsafe {
            host.queue().UpdateTileMappings(
                &texture,
                n as u32,
                Some(coordinates.as_ptr()),
                Some(sizes.as_ptr()),
                h,
                n as u32,
                Some(flags.as_ptr()),
                Some(starts.as_ptr()),
                Some(counts.as_ptr()),
                D3D12_TILE_MAPPING_FLAG_NONE,
            );
        }
    }
    {
        use windows::core::Interface;
        let mut g = TAKERS.lock().unwrap_or_else(|e| e.into_inner());
        g.get_or_insert_with(Takers::default).tiles_of.insert(texture.as_raw() as usize, (object, tiles.clone()));
    }
    let shared = plan.iter().filter(|p| p.is_some()).count() as u64;
    COUNT[MAPPED].fetch_add(1, Relaxed);
    COUNT[SHARED_TILES].fetch_add(shared, Relaxed);
    COUNT[OWN_TILES].fetch_add(plan.len() as u64 - shared, Relaxed);
    Some(texture)
}

/// Member `object` is gone: its own tiles rest, then go to others.
pub(crate) fn gone(object: usize) {
    if !on() {
        return;
    }
    if let Some(takers) = TAKERS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        takers.forget(object);
    }
    let mut g = TILES.lock().unwrap_or_else(|e| e.into_inner());
    let Some(t) = g.as_mut() else { return };
    if let Some(tiles) = t.owned.remove(&object) {
        t.resting.push_back((crate::host::now_ms(), tiles));
    }
}

/// For the card's memory line (`super::relayout_line`): what is mapped
/// here.
pub(crate) fn line() -> String {
    let c: [u64; 7] = std::array::from_fn(|i| COUNT[i].load(Relaxed));
    let (heaps, pages, resting, free) = {
        let g = TILES.lock().unwrap_or_else(|e| e.into_inner());
        g.as_ref().map_or((0, 0, 0, 0), |t| {
            (t.heaps.len() as u64, t.pages.len() as u64, t.resting.iter().map(|r| r.1.len()).sum::<usize>() as u64, t.free.len() as u64)
        })
    };
    let mb = |tiles: u64| (tiles * TILE) >> 20;
    format!(
        "; alias pool's targets mapped as the title maps them (MUD_ALIAS_TITLE_PAGES {}): {} members since the start ({} tiles on the \
         title's pages, {} of their own), {} refused; {} MB in {} heaps: the title's physical pages {} ({} MB), own tiles resting {} and \
         free {}",
        if on() { "on" } else { "off" },
        c[MAPPED],
        c[SHARED_TILES],
        c[OWN_TILES],
        c[REFUSED],
        mb(heaps * u64::from(HEAP_TILES)),
        heaps,
        pages,
        mb(pages),
        resting,
        free,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: usize = TILE as usize;

    #[test]
    fn whole_pages_show_the_titles_pages_and_the_rest_own_tiles() {
        // A member from a page's middle over three more pages and a part:
        // [0.5, 4.25) pages; physical pages 10..15 under them.
        let address = 0x1000_0000 + P / 2;
        let end = 0x1000_0000 + 4 * P + P / 4;
        let pages: Vec<Option<(usize, u64)>> = (0..5).map(|i| Some((7, 10 + i as u64))).collect();
        let plan = plan(6, (address, end), &pages);
        assert_eq!(plan, vec![None, Some((7, 11)), Some((7, 12)), Some((7, 13)), None, None], "first and last in part; one past the title's");
    }

    #[test]
    fn a_member_keeps_its_bytes_until_another_is_taken_over_its_tiles() {
        let mut t = Takers::default();
        let (a, b) = (0xa0, 0xb0);
        t.tiles_of.insert(a, (1, vec![(0, 1), (0, 2), (0, 3)]));
        t.tiles_of.insert(b, (2, vec![(0, 3), (0, 4)]));
        assert_eq!(t.take(0xc0), None, "not mapped here");
        assert_eq!(t.take(a), Some(false), "the first taking is discarded");
        assert_eq!(t.take(a), Some(true), "its tiles still its own: kept");
        assert_eq!(t.take(b), Some(false));
        assert_eq!(t.take(a), Some(false), "b was taken over one of its tiles since");
        assert_eq!(t.take(a), Some(true));
        t.forget(1);
        assert_eq!(t.take(a), None);
        assert_eq!(t.last.get(&(0, 1)), None, "its tiles' last taker forgotten");
        assert_eq!(t.take(b), Some(false), "tile 3 was a's last, then no one's");
        assert_eq!(t.take(b), Some(true));
    }

    #[test]
    fn a_page_twice_or_none_is_a_tile_of_its_own() {
        let address = 0x2000_0000;
        let pages = vec![Some((1, 0)), Some((1, 0)), None, Some((1, 3 * TILE))];
        let plan = plan(4, (address, address + 4 * P), &pages);
        assert_eq!(plan, vec![Some((1, 0)), None, None, Some((1, 3 * TILE))]);
    }

    /// On the card: two members over the same whole pages share their tiles,
    /// the parts of pages are their own, and the card takes the mappings.
    #[test]
    fn members_over_one_whole_page_share_its_tile_on_the_card() {
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
        let Some(host) = crate::host::host() else {
            eprintln!("skipping the alias pool's tiles: no D3D12 device");
            return;
        };
        if !able() {
            eprintln!("skipping the alias pool's tiles: no heap tier 2 or tiled resources");
            return;
        }
        // 512x512 four-byte texels: 1 MiB, 16 tiles.
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 512,
            Height: 512,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        // (A section no title has: these pages are this test's alone.)
        let section = 0x7e57_0000;
        let pages: Vec<Option<(usize, u64)>> = (0..16).map(|i| Some((section, i * TILE))).collect();
        let a_at = 0x10_0000_0000;
        let a = mapped(0x7e57_000a, (a_at, a_at + 16 * P), &pages, &desc, D3D12_RESOURCE_STATE_RENDER_TARGET, None);
        // B begins half a page in: its first and last pages are its own.
        let b_at = 0x20_0000_0000 + P / 2;
        let b = mapped(0x7e57_000b, (b_at, b_at + 15 * P), &pages, &desc, D3D12_RESOURCE_STATE_RENDER_TARGET, None);
        let (Some(a), Some(b)) = (a, b) else { panic!("both made") };
        {
            let g = TILES.lock().unwrap_or_else(|e| e.into_inner());
            let t = g.as_ref().expect("tiles");
            assert_eq!(t.pages.keys().filter(|p| p.0 == section).count(), 16, "a tile for each physical page, shared");
            assert_eq!(t.owned.get(&0x7e57_000b).map(Vec::len), Some(2), "B's first and last page in part");
            assert!(!t.owned.contains_key(&0x7e57_000a));
        }
        // The card took the mappings: a fence after them is reached.
        // SAFETY: plain creation, a signal on the host's queue, and a read.
        unsafe {
            let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
            host.queue().Signal(&fence, 1).expect("a signal");
            let began = std::time::Instant::now();
            while fence.GetCompletedValue() < 1 && began.elapsed() < std::time::Duration::from_secs(5) {
                std::thread::yield_now();
            }
            assert_eq!(fence.GetCompletedValue(), 1, "the queue ran past the mappings");
            host.device.GetDeviceRemovedReason().expect("the device stays");
        }
        gone(0x7e57_000b);
        drop((a, b));
    }

    #[test]
    fn plain_targets_are_eligible() {
        let mut d = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 1920,
            Height: 1080,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        assert!(eligible(&d));
        d.MipLevels = 2;
        assert!(!eligible(&d), "levels");
        d.MipLevels = 1;
        d.DepthOrArraySize = 6;
        assert!(!eligible(&d), "slices");
        d.DepthOrArraySize = 1;
        d.SampleDesc.Count = 4;
        assert!(!eligible(&d), "samples");
    }
}
