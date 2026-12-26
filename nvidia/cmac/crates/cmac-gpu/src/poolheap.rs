//! The title's alias pool on the host: its resources' host copies share
//! memory where the title has them share physical pages.
//!
//! The title's render targets, the other textures its passes write and its
//! pass-lifetime buffers lie in one reservation, the alias pool, whose
//! address pages show few physical pages: resources whose passes do not
//! overlap are given the same pages.
//! A drive as a Series S had 1,739 MiB of addresses over 360 MiB of pages.
//! A host copy of memory of its own for each resource holds what the
//! addresses come to, not what the pages do: 1,072 MiB for the 530
//! resources used in one run, 1,645 for all 644.
//!
//! Here the pool's resources are placed in one heap, and two of them
//! overlap in it only if the title has them share a physical page. That
//! restriction is what makes the title's own records enough: the title
//! takes a resource into use by a barrier from the undefined layout, with
//! the discard flag or a clear behind it for a texture, and at that barrier
//! puts every resource that shares a page with it back to undefined
//! (`crate::barriers` passes them unchanged), which is what D3D12 asks of
//! resources that share memory. Two resources the title does not have
//! share get no such barriers between them, however far apart their passes
//! are, so they never overlap here. The title's pages cannot be followed
//! page by page: it gives a resource pages that are not next to each
//! other, and a placed resource is one range of its heap. So the layer
//! packs them itself under the restriction, which came to 387 MiB for
//! those 530 resources and 476 for the 644.
//!
//! **The members** are the title's objects at addresses in the pool
//! ([`member`], at `crate::resource` `create_at_address`; [`gone`] at their
//! end). The title places the pool and creates every object of it before
//! any is used, at start-up and again at a frame reset, where it frees the
//! reservation and takes a new one.
//!
//! **The layout** of a reservation is made at the first host copy asked
//! for in it ([`texture`], [`buffer`]): each member's size and alignment
//! from the device, the physical pages under it from `cmac_hle`
//! (`crate::regions::pool_pages`), the members packed largest first at the
//! lowest offset where everything they would overlap shares a page with
//! them, and a heap of what that comes to. A host whose heaps hold one kind
//! of resource gets a heap for targets, one for other textures and one for
//! buffers. A member made after the layout, or whose description is not
//! the one laid out, gets memory of its own as before (counted).
//!
//! A placed resource holds its heap (private data), so the heap of a layout
//! the title has replaced goes with the last resource in it. The title
//! releases its members before it places the pool again, but a view slot
//! keeps what it shows until something looks at the slot, and the title need
//! not write it again: so a replaced layout is kept here ([`Replaced`]) while
//! a submission has the slots that still show a resource in its heaps made
//! again from their records (`crate::host` `let_replaced_pools_go`), and
//! until nothing is placed in them.
//!
//! Sharing is for a card under a 10 GB budget (`crate::cardmem::share_pool`,
//! as in cmac again since 2026-12-09; `CMAC_ALIAS_SHARE=1` every card, `=0`
//! none); with room, nothing here is used.
//!
//! Since 2026-12-26 also on an NVIDIA card with a budget under 14 GB (`crate::cardmem::share_apart`), in tiles or not at
//! all. Flown at 3840x2160 with raw reflections on, the title's targets and its copies took 3,994 MB of the card for 4,329
//! (the sum of all members' sizes promises far more, but many of them never get a copy); the frame rate was the same.
//! What this layer reads after the title's own last use of it keeps memory of its own there ([`apart`]).
//!
//! The memory of a texture taken into use holds what the member before it
//! left: `crate::barriers` gives it zeros where the title's shaders may read
//! it unwritten.
//!
//! Lock order: [`STATE`] is taken under a texture's own lock
//! (`crate::resource` `hosted`); a buffer's copy asks for its place with no
//! lock of `crate::shadow`'s held. Under it only the reservations' lock
//! (`crate::regions`) is taken, and `cmac_hle`'s table of pages is
//! asked without waiting for it. A place is fixed per member and nothing
//! is reserved by asking: a copy made and let go unused (another thread's
//! was stored first) leaves nothing behind.
//! A submission takes it for its look at the replaced layouts with only its
//! own lock held, and never while it looks at or makes slots.
//!
//! **Tiled** (`CMAC_ALIAS_TILED`, by default whenever the pool is shared, 2026-12-19; from vodka 0.7.7, skuza-oss/vodka,
//! GPL-3.0-or-later, its port of larpcity/larp #5693). A placed resource is one range
//! of its heap, so the packing above, with the overlap limit, held 1,392 MB on the rig
//! as an 8 GB card; in tiles the same pool held 622 MB (vodka's: 435 MB). Where the host has one heap for any
//! resource and tiled resources of the second tier, the copies are reserved instead and
//! their 64 KiB tiles mapped to the heap's tiles as the title maps its pages
//! ([`tile_layout`], [`map`]): a heap tile for each of the title's pages, each copy's
//! tiles over its pages in address order. The restriction holds tile by tile: a heap
//! tile holds only members that share a page with each other, so the overlap limit is
//! not needed. A copy larger than the title's takes tiles past its pages wherever every
//! member there shares with it; what the host refuses to reserve (depth and stencil, a
//! 3D texture under the third tier) is placed whole in the same heap. The packed-float
//! target (R11G11B10) gets tiles of its own, and two partly overlapping HDR float
//! targets of different formats are kept apart, as vodka does. The mappings go to the
//! graphics queue ahead of the next submission's lists ([`send`]).

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{
    AtomicBool, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_FEATURE_D3D12_OPTIONS, D3D12_FEATURE_DATA_D3D12_OPTIONS, D3D12_HEAP_DESC, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES, D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_FLAGS, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_DIMENSION_TEXTURE3D, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    D3D12_RESOURCE_HEAP_TIER_2, D3D12_TEXTURE_LAYOUT_64KB_UNDEFINED_SWIZZLE, D3D12_TILE_MAPPING_FLAG_NONE,
    D3D12_TILE_REGION_SIZE, D3D12_TILED_RESOURCE_COORDINATE, D3D12_TILED_RESOURCES_TIER_2, D3D12_TILED_RESOURCES_TIER_3,
    ID3D12Heap, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R11G11B10_FLOAT;

const PAGE: usize = 64 << 10;

mod apart;
mod pack;

/// A title object at an address of the pool.
struct Member {
    /// The object (several may be made at one address; the last is the
    /// member).
    object: usize,
    /// The end of its title memory.
    end: usize,
    /// Its host copy's description (a buffer's: its bytes on 64 KiB), and
    /// the formats a texture's host copy is made castable to
    /// (`crate::formatviews::casts_for`).
    desc: D3D12_RESOURCE_DESC,
    casts: Box<[u32]>,
}

/// Where a member's host copy lies.
struct Place {
    heap: usize,
    offset: u64,
    desc: D3D12_RESOURCE_DESC,
    /// In a layout of tiles: the heap tile of each of its tiles.
    tiles: Option<Arc<[u32]>>,
}

/// Where a host copy goes ([`texture`], [`buffer`]): placed in a heap at an
/// offset, or reserved with its tiles mapped to the heap's tiles named
/// ([`map`]; module comment, "Tiled").
pub(crate) enum Where {
    Placed(ID3D12Heap, u64),
    Tiled(ID3D12Heap, Arc<[u32]>),
}

/// A reservation's layout.
struct Layout {
    range: (usize, usize),
    /// Which placement of the pool it is of
    /// (`crate::regions::pool_placements`).
    placement: u64,
    heaps: Vec<ID3D12Heap>,
    places: HashMap<usize, Place>,
    /// The members whose copies keep memory of their own ([`apart`]).
    apart: std::collections::HashSet<usize>,
}

/// A layout the title replaced: it placed the pool again, or freed the
/// reservation. Nothing is placed in its heaps any more.
struct Replaced {
    placement: u64,
    /// Held here so that a resource placed in one is known by it
    /// ([`heap_of`]): no other heap has its address meanwhile.
    heaps: Vec<ID3D12Heap>,
    /// The view slots that let go of a resource in them, the looks made
    /// for such slots, and when the next is due (`crate::host::now_ms`).
    slots: usize,
    looks: u64,
    due: u64,
}

/// A replaced layout's end here ([`State::ended`], [`State::looked`]).
struct Ended {
    layout: Replaced,
    /// How many resources are still placed in its heaps.
    left: usize,
}

/// The looks made for the slots of a replaced layout, the second this long
/// after the first and each later one that much longer after the one before:
/// the last is 45 seconds after the first.
const LOOKS: u64 = 10;
const LOOK_AGAIN_MS: u64 = 1000;

#[derive(Default)]
struct State {
    /// By address.
    members: BTreeMap<usize, Member>,
    layouts: Vec<Layout>,
    replaced: Vec<Replaced>,
    /// Reservations (with their placement) no heap could be made for: not
    /// tried again.
    refused: Vec<(usize, usize, u64)>,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for State {}

impl State {
    /// The layouts of placements before `placement`, and of reservations
    /// not in `live`, are replaced.
    fn replace(&mut self, placement: u64, live: &[(usize, usize)]) {
        // From LarpCity (larpcity/larp, GPL-3.0) #6271 3f516a155 (issue #6070): a replaced layout is kept
        // until the view slots that still show a resource in its heaps are made again, so the old heap
        // leaves the card after an in-game upscaler change (it stayed for the session before: card memory
        // that 8 to 12 GB cards miss most). `CMAC_POOL_LET_GO=0` drops the layout at once as before
        // (2026-12-12, round 8).
        let keep = pool_let_go_on();
        for l in self.layouts.extract_if(.., |l| l.placement < placement || !live.contains(&l.range)) {
            if keep {
                self.replaced.push(Replaced { placement: l.placement, heaps: l.heaps, slots: 0, looks: 0, due: 0 });
            }
        }
    }

    /// Takes the replaced layouts with nothing placed in their heaps
    /// (`left`: how many resources are).
    fn ended(&mut self, left: impl Fn(&Replaced) -> usize) -> Vec<Ended> {
        self.replaced.extract_if(.., |r| left(r) == 0).map(|layout| Ended { layout, left: 0 }).collect()
    }

    /// The slots of replaced layouts were looked for at time `now`, and
    /// `slots` of them let go of resources in a layout's heaps (`None`: that
    /// layout was not looked for). Takes the ones with nothing placed in
    /// their heaps now, and those looked for [`LOOKS`] times.
    fn looked(
        &mut self,
        now: u64,
        slots: impl Fn(&Replaced) -> Option<usize>,
        left: impl Fn(&Replaced) -> usize,
    ) -> Vec<Ended> {
        for r in &mut self.replaced {
            if let Some(slots) = slots(r) {
                r.slots += slots;
                r.looks += 1;
                r.due = now + LOOK_AGAIN_MS * r.looks;
            }
        }
        let mut ended = self.ended(&left);
        ended.extend(self.replaced.extract_if(.., |r| r.looks >= LOOKS).map(|layout| Ended { left: left(&layout), layout }));
        ended
    }

    /// Tells [`replaced_due`] what there is to look at.
    fn publish(&self) {
        OLDEST.store(self.layouts.iter().map(|l| l.placement).min().unwrap_or(u64::MAX), Relaxed);
        DUE.store(self.replaced.iter().map(|r| r.due).min().unwrap_or(u64::MAX), Relaxed);
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// `CMAC_POOL_LET_GO` (on unless `0` or `off`): the heaps of an alias pool
/// layout the title replaced are let go once no view slot shows what was
/// placed in them ([`State::replace`]). From LarpCity (larpcity/larp,
/// GPL-3.0) #6271 3f516a155, on there as here (2026-12-12, round 8).
fn pool_let_go_on() -> bool {
    if cfg!(test) {
        return true;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_POOL_LET_GO", "a replaced alias pool's heaps are let go")
}
/// The earliest placement a layout stands for, and when the next look for
/// the slots of a replaced one is due (`u64::MAX`: none): what
/// [`replaced_due`] goes by without the lock.
static OLDEST: AtomicU64 = AtomicU64::new(u64::MAX);
static DUE: AtomicU64 = AtomicU64::new(u64::MAX);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

// Since the start.
const LAID_OUT: usize = 0;
const PLACED_TEXTURES: usize = 1;
const PLACED_BUFFERS: usize = 2;
/// A host copy asked for at a pool address that the layout does not have
/// (made after it), and one whose description is not the one laid out.
const LATE: usize = 3;
const UNLIKE: usize = 4;
/// The pages could not be asked without waiting; a heap was refused; a
/// placement was refused (the caller then makes the copy on its own).
const BUSY: usize = 5;
const NO_HEAP: usize = 6;
const REFUSED: usize = 7;
/// A reserved copy with more tiles than laid out, or that could not hold its heap: made on its own.
const MORE_TILES: usize = 8;
const COUNTS: usize = 9;
static COUNT: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];
/// Of the layout made last: members, the bytes of a host copy each, the
/// heaps' bytes.
static LAST: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The title made `object`, of host description `desc`, at `[address,
/// end)` (a buffer's: its bytes on 64 KiB): a member, if the address is in
/// the pool.
/// `casts`: the formats a texture's host copy is made castable to.
pub(crate) fn member(object: usize, address: usize, end: usize, desc: D3D12_RESOURCE_DESC, casts: Box<[u32]>) {
    if crate::regions::pool_range_of(address).is_none() {
        return;
    }
    state().get_or_insert_with(State::default).members.insert(address, Member { object, end, desc, casts });
}

/// `object` at `address` ended.
pub(crate) fn gone(object: usize, address: usize) {
    let mut g = state();
    let Some(s) = g.as_mut() else { return };
    if s.members.get(&address).is_some_and(|m| m.object == object) {
        s.members.remove(&address);
    }
}

/// Where the host copy of the texture at `address`, of host description
/// `desc`, is placed: the heap and the offset. `None`: it is made with
/// memory of its own.
pub(crate) fn texture(address: usize, desc: &D3D12_RESOURCE_DESC) -> Option<Where> {
    let found = place(address, desc);
    if found.is_some() {
        COUNT[PLACED_TEXTURES].fetch_add(1, Relaxed);
    }
    found
}

/// As [`texture`], for the host copy of the buffer at `address` of `size`
/// bytes (on 64 KiB).
pub(crate) fn buffer(address: usize, size: u64) -> Option<Where> {
    let found = place(address, &buffer_desc(size));
    if found.is_some() {
        COUNT[PLACED_BUFFERS].fetch_add(1, Relaxed);
    }
    found
}

/// A placement the host refused: the caller made the copy on its own.
pub(crate) fn refused() {
    COUNT[REFUSED].fetch_add(1, Relaxed);
}

/// The private data under which a placed resource holds its heap ([`hold`]).
// {8E0B2F64-6C1D-4E57-9A33-51D0C7A4E2B9}
const KEY: windows::core::GUID = windows::core::GUID::from_u128(0x8e0b2f64_6c1d_4e57_9a33_51d0c7a4e2b9);

/// Whether host resource `resource` was placed in a pool's heap ([`hold`]):
/// its memory is other members' too, so what it held before the title took
/// it into use again is not what it was left with.
pub(crate) fn pooled(resource: &ID3D12Resource) -> bool {
    let mut size = 0u32;
    // SAFETY: a plain query on a live object; no data is asked for, only its size.
    let asked = unsafe { resource.GetPrivateData(&KEY, &mut size, None) };
    held(&asked, size)
}

/// The address of the heap `resource` was made to hold ([`hold`]), if any:
/// to compare with heaps held meanwhile ([`replaced_due`]).
pub(crate) fn heap_of(resource: &ID3D12Resource) -> Option<usize> {
    let mut raw: *mut std::ffi::c_void = std::ptr::null_mut();
    let mut size = size_of_val(&raw) as u32;
    // SAFETY: a plain query on a live object, into a place of the size given
    // for the one pointer `hold` keeps there.
    unsafe { resource.GetPrivateData(&KEY, &mut size, Some((&raw mut raw).cast())) }.ok()?;
    if raw.is_null() {
        return None;
    }
    // SAFETY: the host took a reference for the caller with the pointer it
    // gave; it ends here.
    drop(unsafe { <ID3D12Heap as windows::core::Interface>::from_raw(raw) });
    Some(raw as usize)
}

/// The heaps, by address, of the layouts the title has replaced whose slots
/// are to be looked for at time `now` ([`Replaced`]); `None`, at the cost of
/// three loads, while there are none. They stay until [`replaced_looked`]:
/// both are called under the submission lock alone.
pub(crate) fn replaced_due(now: u64) -> Option<Vec<usize>> {
    // A placement of the pool is seen here before anything is placed in it:
    // the old heaps can go before the new ones are made.
    let placement = crate::regions::pool_placements();
    if OLDEST.load(Relaxed) >= placement && DUE.load(Relaxed) > now {
        return None;
    }
    let (ended, heaps) = {
        let mut g = state();
        let s = g.as_mut()?;
        s.replace(placement, &crate::regions::pool_ranges());
        let ended = s.ended(left);
        s.publish();
        (ended, s.replaced.iter().filter(|r| r.due <= now).flat_map(|r| r.heaps.iter().map(raw)).collect::<Vec<_>>())
    };
    ended.into_iter().for_each(Ended::say);
    (!heaps.is_empty()).then_some(heaps)
}

/// The slots that showed resources in `heaps` ([`replaced_due`]'s at `now`)
/// were looked for, and as many as `slots` has for each let go of them. A
/// layout's heaps are let go here with the last resource in them, or after
/// [`LOOKS`] looks: what is placed in them then holds them, as before.
pub(crate) fn replaced_looked(now: u64, heaps: &[usize], slots: &[usize]) {
    let of = |r: &Replaced| {
        let theirs = |heap: usize| r.heaps.iter().any(|own| raw(own) == heap);
        heaps.iter().zip(slots).filter(|&(&heap, _)| theirs(heap)).map(|(_, &n)| n).reduce(|a, b| a + b)
    };
    let ended = {
        let mut g = state();
        let Some(s) = g.as_mut() else { return };
        let ended = s.looked(now, of, left);
        s.publish();
        ended
    };
    ended.into_iter().for_each(Ended::say);
}

fn raw(heap: &ID3D12Heap) -> usize {
    windows::core::Interface::as_raw(heap) as usize
}

/// How many resources are placed in the heaps of `layout`: each holds its
/// heap once ([`hold`]), beside the reference the layout has. (A heap
/// [`place`] gave for a resource not made yet counts as one too.)
fn left(layout: &Replaced) -> usize {
    layout.heaps.iter().map(|heap| crate::host::references(heap).saturating_sub(1) as usize).sum()
}

impl Ended {
    /// Lets the layout's heaps go and says so: the line that tells whether
    /// view slots were what kept them.
    fn say(self) {
        let Replaced { placement, heaps, slots, looks, .. } = self.layout;
        // SAFETY: plain queries of live heaps.
        let size = |heap: &ID3D12Heap| unsafe { heap.GetDesc() }.SizeInBytes;
        let bytes: u64 = heaps.iter().map(size).sum();
        // (Under the submission lock until 2026-12-22, some 100 MiB at once.)
        crate::releases::release_each(heaps, size);
        tracing::info!(
            "alias pool: the title replaced its placement {placement}, {} MB shared: {slots} view slots let go of what they \
             showed there in {looks} look(s), {} resources are still placed in it: {}",
            bytes >> 20,
            self.left,
            if self.left == 0 { "freed" } else { "not freed, they hold it; not looked at again" },
        );
    }
}

/// Whether a size query of private data ([`pooled`]) found some: the runtime
/// answers it with S_OK and the size; an answer of DXGI_ERROR_MORE_DATA (the
/// contract of a buffer too small) with a size is taken as found too, so the
/// answer does not hang on which of the two a runtime gives.
fn held(asked: &windows::core::Result<()>, size: u32) -> bool {
    use windows::Win32::Graphics::Dxgi::DXGI_ERROR_MORE_DATA;
    size != 0 && asked.as_ref().map_or_else(|e| e.code() == DXGI_ERROR_MORE_DATA, |()| true)
}

#[cfg(test)]
mod held_tests {
    use super::held;
    use windows::Win32::Graphics::Dxgi::{DXGI_ERROR_MORE_DATA, DXGI_ERROR_NOT_FOUND};

    /// A size query that found data says so by either answer, with a size; none
    /// found (DXGI_ERROR_NOT_FOUND, or no size) is not held.
    #[test]
    fn found_by_either_answer_with_a_size() {
        assert!(held(&Ok(()), 8));
        assert!(held(&Err(DXGI_ERROR_MORE_DATA.into()), 8));
        assert!(!held(&Ok(()), 0));
        assert!(!held(&Err(DXGI_ERROR_MORE_DATA.into()), 0));
        assert!(!held(&Err(DXGI_ERROR_NOT_FOUND.into()), 0));
        assert!(!held(&Err(DXGI_ERROR_NOT_FOUND.into()), 8));
    }
}

#[cfg(test)]
mod replaced_tests {
    use super::*;

    const POOL: (usize, usize) = (0x1000_0000, 0x2000_0000);
    const ELSEWHERE: (usize, usize) = (0x5000_0000, 0x6000_0000);

    /// A state with a layout per (range, placement); no heaps.
    fn laid_out(layouts: &[((usize, usize), u64)]) -> State {
        let layout = |&(range, placement): &_| Layout { range, placement, heaps: Vec::new(), places: HashMap::new(), apart: Default::default() };
        State { layouts: layouts.iter().map(layout).collect(), ..Default::default() }
    }

    fn placements(s: &State) -> (Vec<u64>, Vec<u64>) {
        (s.layouts.iter().map(|l| l.placement).collect(), s.replaced.iter().map(|r| r.placement).collect())
    }

    /// The same range placed again replaces the layout it had; a thread
    /// that comes late with the placement before does not replace the new one.
    #[test]
    fn a_placement_of_the_same_range_replaces_the_layout_before_it() {
        let mut s = laid_out(&[(POOL, 1)]);
        s.replace(1, &[POOL]);
        assert_eq!(placements(&s), (vec![1], vec![]));
        s.replace(2, &[POOL]);
        assert_eq!(placements(&s), (vec![], vec![1]));

        let mut s = laid_out(&[(POOL, 2)]);
        s.replace(1, &[POOL]);
        assert_eq!(placements(&s), (vec![2], vec![]));
        // A reservation the title freed.
        s.replace(2, &[ELSEWHERE]);
        assert_eq!(placements(&s), (vec![], vec![2]));
    }

    /// A replaced layout stays until nothing is placed in its heaps,
    /// whatever becomes of another.
    #[test]
    fn a_replaced_layout_stays_until_nothing_is_placed_in_it() {
        let mut s = laid_out(&[(POOL, 1), (POOL, 2)]);
        s.replace(3, &[POOL]);
        let held = |r: &Replaced| if r.placement == 1 { 3 } else { 0 };
        let ended = s.ended(held);
        assert_eq!(ended.iter().map(|e| (e.layout.placement, e.left)).collect::<Vec<_>>(), [(2, 0)]);
        assert_eq!(placements(&s).1, [1]);

        // Its slots let go of two resources; the third is still there.
        assert!(s.looked(500, |_| Some(2), |_| 1).is_empty());
        assert_eq!((s.replaced[0].slots, s.replaced[0].looks, s.replaced[0].due), (2, 1, 500 + LOOK_AGAIN_MS));
        let ended = s.looked(1500, |_| Some(1), |_| 0);
        assert_eq!(ended.iter().map(|e| (e.left, e.layout.slots, e.layout.looks)).collect::<Vec<_>>(), [(0, 3, 2)]);
        assert_eq!(placements(&s).1, []);
    }

    /// What goes on holding a heap is looked for a number of times, ever
    /// further apart, and the layout is then let go with it; a look for
    /// another layout's slots does not count.
    #[test]
    fn looks_for_a_layout_still_in_use_end() {
        let mut s = laid_out(&[(POOL, 1), (POOL, 2)]);
        s.replace(3, &[POOL]);
        let of_first = |r: &Replaced| (r.placement == 1).then_some(0);
        let mut now = 0;
        for look in 1..LOOKS {
            assert!(s.looked(now, of_first, |_| 1).is_empty(), "look {look}");
            assert_eq!(s.replaced[0].due, now + look * LOOK_AGAIN_MS);
            now = s.replaced[0].due;
        }
        assert_eq!(now, 45_000);
        let ended = s.looked(now, of_first, |_| 1);
        assert_eq!(ended.iter().map(|e| (e.layout.placement, e.layout.looks, e.left)).collect::<Vec<_>>(), [(1, LOOKS, 1)]);
        assert_eq!(placements(&s).1, [2]);
        assert_eq!((s.replaced[0].looks, s.replaced[0].due), (0, 0));
    }
}

/// `resource`, placed in `heap`, holds it until the host destroys it.
/// `false` where it cannot be made to (said once): the caller lets the
/// resource go and makes the copy on its own.
pub(crate) fn hold(resource: &ID3D12Resource, heap: &ID3D12Heap) -> bool {
    // SAFETY: a plain call on a live object; the host takes a reference of
    // its own to the heap and releases it when it destroys the resource.
    match unsafe { resource.SetPrivateDataInterface(&KEY, heap) } {
        Ok(()) => true,
        Err(e) => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::warn!(error = %e, "alias pool: a resource placed in its heap could not be made to hold the heap: made on its own (said once)"));
            false
        }
    }
}

/// The description of a host buffer of `size` bytes, as
/// `Host::uav_buffer_from` makes it.
pub(crate) fn buffer_desc(size: u64) -> D3D12_RESOURCE_DESC {
    use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_TEXTURE_LAYOUT_ROW_MAJOR};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    }
}

fn same(a: &D3D12_RESOURCE_DESC, b: &D3D12_RESOURCE_DESC) -> bool {
    (a.Dimension, a.Width, a.Height, a.DepthOrArraySize, a.MipLevels, a.Format, a.SampleDesc.Count, a.SampleDesc.Quality, a.Flags)
        == (b.Dimension, b.Width, b.Height, b.DepthOrArraySize, b.MipLevels, b.Format, b.SampleDesc.Count, b.SampleDesc.Quality, b.Flags)
}

/// Whether the pool's host copies share memory on this card.
fn shared() -> bool {
    crate::cardmem::share_pool() || crate::cardmem::share_apart()
}

fn place(address: usize, desc: &D3D12_RESOURCE_DESC) -> Option<Where> {
    let range = crate::regions::pool_range_of(address)?;
    if !shared() {
        return None;
    }
    let placement = crate::regions::pool_placements();
    let mut g = state();
    let s = g.as_mut()?;
    if !s.layouts.iter().any(|l| l.range == range && l.placement == placement) {
        // The layouts of placements before this one, and of reservations the
        // title freed, are replaced: a submission has their heaps let go.
        let live = crate::regions::pool_ranges();
        s.replace(placement, &live);
        s.publish();
        s.refused.retain(|r| r.2 == placement && live.contains(&(r.0, r.1)));
        if s.refused.contains(&(range.0, range.1, placement)) {
            return None;
        }
        match lay_out(&s.members, range, placement) {
            Ok(layout) => {
                s.layouts.push(layout);
                s.publish();
            }
            Err(Why::Busy) => {
                COUNT[BUSY].fetch_add(1, Relaxed);
                return None;
            }
            Err(Why::NoHeap) => {
                COUNT[NO_HEAP].fetch_add(1, Relaxed);
                s.refused.push((range.0, range.1, placement));
                return None;
            }
        }
    }
    let layout = s.layouts.iter().find(|l| l.range == range && l.placement == placement)?;
    if layout.apart.contains(&address) {
        return None;
    }
    let Some(place) = layout.places.get(&address) else {
        COUNT[LATE].fetch_add(1, Relaxed);
        return None;
    };
    if !same(&place.desc, desc) {
        COUNT[UNLIKE].fetch_add(1, Relaxed);
        return None;
    }
    let heap = layout.heaps[place.heap].clone();
    Some(match &place.tiles {
        Some(tiles) => Where::Tiled(heap, tiles.clone()),
        None => Where::Placed(heap, place.offset),
    })
}

/// `CMAC_ALIAS_TILED` (read once; 2026-12-19): `1` or `on` lays the alias pool out in
/// tiles where the host can (module comment, "Tiled"; vodka 0.7.7's `LARP_ALIAS_TILED`,
/// larpcity/larp #5693), `0` or `off` places its resources as before; unset (or `auto`)
/// tiles whenever the pool is shared ([`tiled_by_default`]). Asked only for a pool laid
/// out, which is shared (`crate::cardmem::share_pool`).
fn alias_tiled_asked() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let vram = crate::host::host().map_or(0, |h| h.adapter_memory());
        let shared = shared();
        let asked = tiled_asked_in(std::env::var_os("CMAC_ALIAS_TILED").as_deref());
        let on = asked.unwrap_or_else(|| tiled_by_default(shared));
        tracing::info!(on, asked, shared, vram_mb = vram >> 20, "alias pool: laid out in tiles where the host can (CMAC_ALIAS_TILED; unset: whenever the pool is shared)");
        on
    })
}
fn tiled_asked_in(value: Option<&std::ffi::OsStr>) -> Option<bool> {
    match cmac_core::switch::word_in("CMAC_ALIAS_TILED", value, &["1", "on", "0", "off", "auto"]) {
        Some("1" | "on") => Some(true),
        Some("0" | "off") => Some(false),
        _ => None,
    }
}

/// Whether a shared pool is laid out in tiles by default: always (2026-12-19). It went by
/// the card's own memory (under 10 GiB) while sharing goes by the budget, so a 12 GB card
/// whose budget started under 10 GiB (other programs holding card memory), and at times a
/// 16 GB one, shared the pool placed: a placed copy is one range of its heap and overlaps a
/// member that shares only some of its pages with it, which wrote over texels the title
/// kept (the blocky squares). Tiles share a heap tile only for the very same page
/// (`CMAC_ALIAS_EXACT_PAGES`), as vodka 0.8.0 lays a shared pool out on NVIDIA.
fn tiled_by_default(shared: bool) -> bool {
    shared
}
/// Tiles need, beyond being asked for, one heap of any resource and tiled resources of
/// the second tier.
fn alias_tiled(asked: bool, one_heap: bool, tier: i32) -> bool {
    asked && one_heap && tier >= D3D12_TILED_RESOURCES_TIER_2.0
}

/// The bytes a reserved texture of `desc` takes in tiles (as the host lays
/// it out in 64 KiB tiles of undefined swizzle).
fn tiled_size(host: &crate::host::Host, desc: &D3D12_RESOURCE_DESC) -> Option<u64> {
    let desc = reserved_desc(desc);
    // SAFETY: a plain query on a live device.
    let info = unsafe { host.device.GetResourceAllocationInfo(0, &[desc]) };
    (info.SizeInBytes != u64::MAX && info.Alignment != 0).then_some(info.SizeInBytes)
}

/// `desc` as a reserved resource is made: a texture in 64 KiB tiles.
pub(crate) fn reserved_desc(desc: &D3D12_RESOURCE_DESC) -> D3D12_RESOURCE_DESC {
    let mut desc = *desc;
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER {
        desc.Layout = D3D12_TEXTURE_LAYOUT_64KB_UNDEFINED_SWIZZLE;
    }
    desc.Alignment = 0;
    desc
}

/// Mappings to send ahead of the next submission's lists ([`send`]): each
/// resource, its heap, the heap's tile ranges (first tiles, counts) its tiles
/// go to in order, and its tiles. (Both arrays as D3D12 takes them, made here
/// and not under the submission's lock: vodka v0.9.0 613d1d9, there from
/// recompdev/tequila 49973e7, GPL-3.0; 2026-12-22.)
struct Mapping {
    resource: ID3D12Resource,
    heap: ID3D12Heap,
    starts: Vec<u32>,
    counts: Vec<u32>,
    tiles: u32,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Mapping {}

static MAPPINGS: Mutex<Vec<Mapping>> = Mutex::new(Vec::new());
static MAPPINGS_DUE: AtomicBool = AtomicBool::new(false);

/// The heap tiles `tiles` names, as ranges of tiles next to each other.
fn ranges(tiles: &[u32]) -> (Vec<u32>, Vec<u32>) {
    let (mut starts, mut counts) = (Vec::new(), Vec::<u32>::new());
    for &t in tiles {
        match (starts.last(), counts.last_mut()) {
            (Some(first), Some(count)) if u32::checked_add(*first, *count) == Some(t) => *count += 1,
            _ => {
                starts.push(t);
                counts.push(1);
            }
        }
    }
    (starts, counts)
}

/// Reserved `resource` ([`Where::Tiled`]) gets its tiles mapped to `heap`'s
/// tiles `tiles` names, on the graphics queue ahead of the next
/// submission's lists ([`send`]), and holds the heap ([`hold`]). `false`
/// where it has more tiles than laid out, or cannot hold the heap: the
/// caller lets it go and makes the copy on its own.
pub(crate) fn map(resource: &ID3D12Resource, heap: &ID3D12Heap, tiles: &[u32]) -> bool {
    let Some(host) = crate::host::host() else { return false };
    let mut count = 0u32;
    // SAFETY: a plain query on a live reserved resource; only the count is
    // asked for.
    unsafe { host.device.GetResourceTiling(resource, Some(&mut count), None, None, None, 0, std::ptr::null_mut()) };
    if count == 0 || count as usize > tiles.len() || !hold(resource, heap) {
        COUNT[MORE_TILES].fetch_add(1, Relaxed);
        return false;
    }
    let (starts, counts) = ranges(&tiles[..count as usize]);
    let mapping = Mapping { resource: resource.clone(), heap: heap.clone(), starts, counts, tiles: count };
    MAPPINGS.lock().unwrap_or_else(|e| e.into_inner()).push(mapping);
    MAPPINGS_DUE.store(true, Release);
    true
}

/// The mappings made since the last send ([`map`]), on the graphics queue
/// ahead of this submission's lists and copies (`Host::submit`, beside
/// `crate::sparse`'s): new mappings, which nothing sent before reaches. The
/// tile mappings' fence is signalled behind them, so a copy queue told to
/// wait for it (`Host::copies_behind_tiles`) writes only into mapped tiles.
/// `true` where anything was sent.
pub(crate) fn send(host: &crate::host::Host) -> bool {
    if !MAPPINGS_DUE.swap(false, Acquire) {
        return false;
    }
    let mappings = std::mem::take(&mut *MAPPINGS.lock().unwrap_or_else(|e| e.into_inner()));
    if mappings.is_empty() {
        return false;
    }
    host.tiles_send(false, |queue| {
        for m in &mappings {
            let first = [D3D12_TILED_RESOURCE_COORDINATE::default()];
            let size = [D3D12_TILE_REGION_SIZE { NumTiles: m.tiles, UseBox: false.into(), ..Default::default() }];
            // SAFETY: our queue, a live reserved resource and heap; one
            // region of every tile of the resource, from its first, in the
            // resource's tile order; ranges as many as their arrays, inside
            // the heap (laid out so).
            unsafe {
                queue.UpdateTileMappings(
                    &m.resource,
                    1,
                    Some(first.as_ptr()),
                    Some(size.as_ptr()),
                    &m.heap,
                    m.starts.len() as u32,
                    None,
                    Some(m.starts.as_ptr()),
                    Some(m.counts.as_ptr()),
                    D3D12_TILE_MAPPING_FLAG_NONE,
                );
            }
        }
    });
    host.geometry_tiles_sent();
    true
}

enum Why {
    Busy,
    NoHeap,
}

/// Which heap a resource of `desc` goes in on a host whose heaps hold one
/// kind: targets, other textures, buffers.
fn kind(desc: &D3D12_RESOURCE_DESC) -> usize {
    if desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
        2
    } else if (desc.Flags & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)).0 != 0 {
        0
    } else {
        1
    }
}

/// The layout of reservation `range`, the pool's `placement`th, for
/// `members` (module comment).
fn lay_out(members: &BTreeMap<usize, Member>, range: (usize, usize), placement: u64) -> Result<Layout, Why> {
    let host = crate::host::host().ok_or(Why::NoHeap)?;
    let pages = crate::regions::pool_pages(range.0, range.1).ok_or(Why::Busy)?;
    // (The pages come in address order.)
    let under = |from: usize, to: usize| {
        let first = pages.partition_point(|p| p.0 < from & !(PAGE - 1));
        pages[first..].iter().take_while(move |p| p.0 < to).map(|p| p.1)
    };
    struct One {
        address: usize,
        desc: D3D12_RESOURCE_DESC,
        size: u64,
        alignment: u64,
        heap: usize,
        /// The title's bytes of it, and the part of each of its pages it lies on (page, from, to), for the
        /// overlap limit (larpcity/larp #1816 via vodka 79a6612, 2026-12-11).
        bytes: u64,
        spans: Vec<([usize; 2], usize, usize)>,
    }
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
    // Tiles (module comment, "Tiled"): asked for, one heap of any resource, every tile
    // of a reserved texture mapped (3D textures need the third tier).
    let tier = options.TiledResourcesTier.0;
    let tiled = alias_tiled(alias_tiled_asked(), one_heap, tier);
    // (Placed whole, copies of a card with more room would overlap others in part: not for a saving.)
    if !tiled && !crate::cardmem::share_pool() {
        tracing::info!("alias pool: not shared, as its copies cannot be laid out in tiles here");
        return Err(Why::NoHeap);
    }
    let keep = apart::Apart::of(members.range(range.0..range.1).map(|(_, m)| &m.desc));
    let mut apart = std::collections::HashSet::new();
    let mut apart_bytes = 0u64;
    let mut ones: Vec<One> = Vec::new();
    let mut by_page: HashMap<[usize; 2], Vec<usize>> = HashMap::new();
    // Each member's pages, in address order, each once (for the tiles).
    let mut pages_of: Vec<Vec<[usize; 2]>> = Vec::new();
    for (&address, m) in members.range(range.0..range.1) {
        // One the title gave no pages has no memory of the pool's.
        let mut its: Vec<[usize; 2]> = Vec::new();
        for page in under(address, m.end) {
            if !its.contains(&page) {
                its.push(page);
            }
        }
        if its.is_empty() {
            continue;
        }
        let (size, alignment) = if m.desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
            (m.desc.Width.next_multiple_of(PAGE as u64), PAGE as u64)
        } else {
            // SAFETY: a plain query on a live device.
            let info = unsafe { host.device.GetResourceAllocationInfo(0, &[m.desc]) };
            if info.SizeInBytes == u64::MAX || info.Alignment == 0 {
                continue;
            }
            // What it takes made castable, where the host says: no less
            // than that; and laid out in tiles, where tiles are used.
            let castable = castable_info(host, &m.desc, &m.casts);
            let in_tiles = tiled.then(|| tiled_size(host, &m.desc)).flatten();
            (
                info.SizeInBytes.max(castable.map_or(0, |c| c.0)).max(in_tiles.unwrap_or(0)),
                info.Alignment.max(castable.map_or(0, |c| c.1)).max(PAGE as u64),
            )
        };
        let own = keep.keeps(&m.desc);
        if apart::listed() {
            let d = &m.desc;
            tracing::info!(
                "pool member {address:#x}: {}x{}x{} {} mips format {} flags {:#x}, {} KB, {} pages, {}",
                d.Width, d.Height, d.DepthOrArraySize, d.MipLevels, d.Format.0, d.Flags.0, size >> 10, its.len(),
                if own { "own memory" } else { "shared" },
            );
        }
        if own {
            apart.insert(address);
            apart_bytes += size;
            continue;
        }
        for &page in &its {
            by_page.entry(page).or_default().push(ones.len());
        }
        pages_of.push(its);
        // (Where on each of its pages it lies, for the overlap limit below: 2026-12-11.)
        let first = pages.partition_point(|p| p.0 < address & !(PAGE - 1));
        let spans = pages[first..]
            .iter()
            .take_while(|p| p.0 < m.end)
            .map(|p| (p.1, address.max(p.0) - p.0, m.end.min(p.0 + PAGE) - p.0))
            .collect();
        ones.push(One {
            address,
            desc: m.desc,
            size,
            alignment,
            heap: if one_heap { 0 } else { kind(&m.desc) },
            bytes: (m.end - address) as u64,
            spans,
        });
    }
    let mut shares: Vec<Vec<bool>> = vec![vec![false; ones.len()]; ones.len()];
    for there in by_page.values() {
        for &i in there {
            for &j in there {
                shares[i][j] = i != j;
            }
        }
    }
    // In tiles, as vodka 0.7.7 lays them out (from ka1qux/clancy-larp adae0edb there): the packed-float
    // (R11G11B10) target keeps tiles of its own, as even an overlap of whole pages wrote over the last
    // frame's scene colour in it; and of two HDR float targets of different formats that overlap only in
    // part, the smaller gets tiles of its own (bright fringes on foliage and water, vodka's #729). A
    // member taken off its pages here maps its tiles past them ([`tile_layout`]).
    if tiled {
        for i in 0..ones.len() {
            if ones[i].desc.Format == DXGI_FORMAT_R11G11B10_FLOAT {
                shares[i].iter_mut().for_each(|s| *s = false);
                (0..ones.len()).for_each(|j| shares[j][i] = false);
                pages_of[i].clear();
            }
        }
        let mut conflicts = Vec::new();
        for i in 0..ones.len() {
            for j in (i + 1)..ones.len() {
                let (a, b) = (&ones[i], &ones[j]);
                if shares[i][j]
                    && incompatible_tiled_2d_pair((&a.desc, a.bytes), (&b.desc, b.bytes), || common_bytes(&a.spans, &b.spans))
                {
                    conflicts.push((i, j));
                }
            }
        }
        let sizes: Vec<u64> = ones.iter().map(|o| o.size).collect();
        let isolated = isolate_tiled_conflicts(&sizes, &mut conflicts, &mut pages_of, &mut shares, alias_fewest_apart());
        if isolated != 0 {
            tracing::debug!(isolated, "alias pool: partly overlapping HDR targets kept on tiles of their own");
        }
    }
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) f66e98a, v0.6.0 wave 7, its pull request #443 (rison1337;
    // its issues #295 and #322), 2026-12-11: the shoreline pass's RGBA32F storage texture and the packed-float
    // (R11G11B10) render target that lies over part of it on the title's pages have opaque, different layouts
    // on the host, so even an overlap held to their common bytes left a blue fringe along water's edges. Two
    // such members that do not share all their bytes never share host memory (`CMAC_ALIAS_FLOAT_APART`, on
    // unless `0` or `off`). Vodka also keeps them apart in its tiled packer (larpcity/larp #5693), which this
    // tree does not have.
    if !tiled && alias_float_apart() {
        for i in 0..ones.len() {
            for j in (i + 1)..ones.len() {
                if shares[i][j]
                    && incompatible_float_alias((&ones[i].desc, ones[i].bytes), (&ones[j].desc, ones[j].bytes), common_bytes(&ones[i].spans, &ones[j].spans))
                {
                    shares[i][j] = false;
                    shares[j][i] = false;
                }
            }
        }
    }
    // Each at an offset (0, or the end of one placed) where everything
    // placed that it would overlap shares a page with it: largest first at
    // the lowest such offset, as before, and (from MiniXS, Androtim/MiniXS,
    // GPL-3.0-or-later, 429399a, its #545; 2026-12-10) six more orders of the
    // same rule, of which the one that takes the least heap is kept
    // ([`pack_alias_heaps`]; `CMAC_ALIAS_PACK=0`: the first alone).
    //
    // 2026-12-11: and by no more host bytes than the two have in common on the title's pages, scaled to their
    // host sizes (`CMAC_ALIAS_OVERLAP_LIMIT`). Two members that share a page mostly share only part of their
    // bytes, and the title reads bytes it kept from the part they do not share, even across an undefined
    // barrier; any overlap on the host wrote over those, and bright red, blue and purple outlines showed along
    // water's edges and around what stood over water. From larpcity/larp #1816 (hasmangreg, ivorycrayon), as
    // vodka (skuza-oss/vodka, GPL-3.0-or-later) 79a6612 took it (its issue #215). On by default except on an
    // AMD card (upstream's AMD release has no such limit); the heaps may take a little more memory with it.
    // (In tiles, every heap tile holds only members that share a page: no limit.)
    let allow: Vec<Vec<u64>> = if !tiled && alias_overlap_limit() {
        let mut on_page: HashMap<[usize; 2], Vec<(usize, usize, usize)>> = HashMap::new();
        for (i, one) in ones.iter().enumerate() {
            for &(page, from, to) in &one.spans {
                on_page.entry(page).or_default().push((i, from, to));
            }
        }
        let mut common = vec![vec![0u64; ones.len()]; ones.len()];
        for there in on_page.values() {
            for &(i, a0, a1) in there {
                for &(j, b0, b1) in there {
                    if i != j && a1.min(b1) > a0.max(b0) {
                        common[i][j] += (a1.min(b1) - a0.max(b0)) as u64;
                    }
                }
            }
        }
        (0..ones.len())
            .map(|i| {
                (0..ones.len())
                    .map(|j| allowed_overlap(common[i][j], ones[i].bytes, ones[i].size, ones[j].bytes, ones[j].size))
                    .collect()
            })
            .collect()
    } else {
        Vec::new()
    };
    let heaps_n = if one_heap { 1 } else { 3 };
    let mut tile_maps: Vec<Option<Arc<[u32]>>> = vec![None; ones.len()];
    let (offsets, placed, largest_first) = if tiled {
        // What the host will not reserve (depth and stencil; a 3D texture
        // under the third tier) is placed whole in the same heap.
        let whole: Vec<bool> = ones
            .iter()
            .map(|o| {
                (o.desc.Flags & D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL).0 != 0
                    || (o.desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D && tier < D3D12_TILED_RESOURCES_TIER_3.0)
            })
            .collect();
        let sizes: Vec<(u64, u64)> = ones.iter().map(|o| (o.size, o.alignment)).collect();
        let (offsets, maps, top) = tile_layout(&sizes, &whole, &pages_of, &shares);
        let mut placed: Vec<(u64, u64, usize)> =
            (0..ones.len()).filter(|&i| whole[i]).map(|i| (offsets[i], offsets[i] + ones[i].size, i)).collect();
        for (i, map) in maps.into_iter().enumerate() {
            tile_maps[i] = map.map(Into::into);
        }
        // (The tiles: no member's alignment of their own.)
        placed.push((0, top * PAGE as u64, usize::MAX));
        (offsets, vec![placed], 0)
    } else {
        let items: Vec<(u64, u64, usize, usize)> = ones.iter().map(|o| (o.size, o.alignment, o.heap, o.address)).collect();
        let (offsets, placed, largest_first) = pack_alias_heaps_within(&items, &shares, &allow, heaps_n, alias_pack());
        // (`CMAC_POOL_PACK`, on unless `0`: vodka v0.9.0, 2026-12-22.)
        let under: Vec<_> = ones.iter().map(|o| (o.spans.as_slice(), o.bytes)).collect();
        let (offsets, placed) = pack::smaller(&items, &shares, &allow, heaps_n, &under, (offsets, placed));
        (offsets, placed, largest_first)
    };
    let flags: [D3D12_HEAP_FLAGS; 3] = if one_heap {
        [D3D12_HEAP_FLAG_NONE; 3]
    } else {
        [D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES, D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS]
    };
    let mut heaps: Vec<ID3D12Heap> = Vec::new();
    let mut held = 0u64;
    for (n, there) in placed.iter().enumerate() {
        let top = there.iter().map(|p| p.1).max().unwrap_or(0).max(PAGE as u64).next_multiple_of(PAGE as u64);
        let alignment = there.iter().map(|p| ones.get(p.2).map_or(PAGE as u64, |o| o.alignment)).max().unwrap_or(PAGE as u64);
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: top.next_multiple_of(alignment),
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Alignment: alignment,
            Flags: flags[n],
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation. (Once more where refused for want of memory: `CMAC_COMMIT_GIVE_BACK`,
        // LARP More Better v0.8.1, 2026-12-22.)
        let made = crate::cardmem::commit::again("the alias pool's heap", desc.SizeInBytes, || {
            let _making = crate::releases::making();
            unsafe { host.device.CreateHeap(&desc, &mut heap) }
        });
        let Some(heap) = made.as_ref().ok().and(heap) else {
            tracing::warn!(
                error = ?made.err(),
                bytes = desc.SizeInBytes,
                "alias pool: no heap for its host copies: each gets memory of its own"
            );
            return Err(Why::NoHeap);
        };
        crate::hostmem::heap(crate::hostmem::Pool::AliasPool, &heap);
        // The pool's members are the title's render targets and depth
        // buffers; with a host copy each they are committed and tagged by
        // `crate::resource` (`residency::for_texture_flags`), placed here
        // they take their heap's priority, which is theirs (high) unless
        // turned off (`residency::alias_pool`, CMAC_RESIDENCY_ALIAS_POOL=0).
        if crate::residency::alias_pool() {
            crate::residency::set_heap(&host.device, &heap, crate::residency::Priority::Critical);
        }
        crate::host::name(&heap, || format!("the alias pool {:#x}+{:#x}, heap {n}", range.0, range.1 - range.0));
        held += desc.SizeInBytes;
        heaps.push(heap);
    }
    let own: u64 = ones.iter().map(|o| o.size).sum();
    if !apart.is_empty() {
        tracing::info!(members = apart.len(), mb = apart_bytes >> 20, "alias pool: kept with memory of their own, as they are read late (Ray Reconstruction, raw reflections)");
    }
    COUNT[LAID_OUT].fetch_add(1, Relaxed);
    LAST[0].store(ones.len() as u64, Relaxed);
    LAST[1].store(own, Relaxed);
    LAST[2].store(held, Relaxed);
    // (What largest first alone would have held: MiniXS 429399a, 2026-12-10.)
    if tiled {
        // (A few a run: at info, as vodka says it, for the measures.)
        tracing::info!(
            "alias pool: {:#x}+{:#x} laid out on the host in tiles: {} members of {} with pages under them, {} MB with \
             memory of its own each, {} MB in {} heap(s) (the title's pages: {} MB), members on a tile only where the \
             title has them share a page",
            range.0,
            range.1 - range.0,
            ones.len(),
            members.range(range.0..range.1).count(),
            own >> 20,
            held >> 20,
            heaps.len(),
            (by_page.len() * PAGE) >> 20,
        );
    } else {
        tracing::debug!(
            "alias pool: {:#x}+{:#x} laid out on the host: {} members of {} with pages under them, {} MB with memory of \
             its own each, {} MB in {} heap(s) ({} KB less than largest first alone), members overlapping only where the \
             title has them share a page",
            range.0,
            range.1 - range.0,
            ones.len(),
            members.range(range.0..range.1).count(),
            own >> 20,
            held >> 20,
            heaps.len(),
            largest_first.saturating_sub(held) >> 10,
        );
    }
    let places = ones
        .iter()
        .zip(tile_maps)
        .enumerate()
        .map(|(i, (o, tiles))| (o.address, Place { heap: o.heap, offset: offsets[i], desc: o.desc, tiles }))
        .collect();
    Ok(Layout { range, placement, heaps, places, apart })
}

/// `CMAC_ALIAS_PACK` (on; `0` or `off`: largest first alone, as before
/// 2026-12-10): the alias pool's members are placed in the order, of seven,
/// that takes the least heap ([`pack_alias_heaps`]). MiniXS has no switch.
fn alias_pack() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        !std::env::var("CMAC_ALIAS_PACK").is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off"))
    })
}

/// `CMAC_ALIAS_OVERLAP_LIMIT` (on by default except on an AMD card; `0` or `off` turns it off, `1` on): two
/// alias-pool members overlap on the host by no more than the bytes they have in common on the title's pages,
/// scaled to their host sizes ([`allowed_overlap`]). From larpcity/larp #1816 (hasmangreg, ivorycrayon) via
/// vodka (skuza-oss/vodka, GPL-3.0-or-later) 79a6612, its issue #215; ported 2026-12-11.
fn alias_overlap_limit() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::hwinfo::on_unless_amd("CMAC_ALIAS_OVERLAP_LIMIT"))
}

/// The most host bytes two alias-pool members that have `common` bytes in common on the title's pages may
/// overlap by: those bytes scaled to each one's host size (title `bytes_*` to host `size_*`), the smaller of
/// the two. From vodka 79a6612 (larpcity/larp #1816), 2026-12-11.
fn allowed_overlap(common: u64, bytes_a: u64, size_a: u64, bytes_b: u64, size_b: u64) -> u64 {
    let scaled = |bytes: u64, size: u64| (u128::from(common.min(bytes)) * u128::from(size) / u128::from(bytes.max(1))) as u64;
    scaled(bytes_a, size_a).min(scaled(bytes_b, size_b))
}

/// `CMAC_ALIAS_FLOAT_APART` (on; `0` or `off`: as before): the shoreline pass's two float textures are never
/// given shared host memory where they share only part of their bytes ([`incompatible_float_alias`]). From
/// vodka (skuza-oss/vodka, GPL-3.0-or-later) f66e98a, its pull request #443 (rison1337), which has no switch;
/// 2026-12-11.
fn alias_float_apart() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var("CMAC_ALIAS_FLOAT_APART").is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off"));
        tracing::info!(on, "alias pool: the shoreline's float storage and packed-float target kept apart (CMAC_ALIAS_FLOAT_APART)");
        on
    })
}

/// The bytes two members have in common on the title's pages, from their spans (page, from, to). As vodka
/// f66e98a's `common_bytes` (2026-12-11).
fn common_bytes(a: &[([usize; 2], usize, usize)], b: &[([usize; 2], usize, usize)]) -> u64 {
    let mut total = 0u64;
    for &(pa, a0, a1) in a {
        for &(pb, b0, b1) in b {
            if pa == pb && a1.min(b1) > a0.max(b0) {
                total += (a1.min(b1) - a0.max(b0)) as u64;
            }
        }
    }
    total
}

/// The shoreline pass's pair: an RGBA32F texture with unordered access only and an R11G11B10_FLOAT render
/// target with unordered access, both 2D (vodka f66e98a, PR #443, 2026-12-11).
fn is_shoreline_float_pair(a: &D3D12_RESOURCE_DESC, b: &D3D12_RESOURCE_DESC) -> bool {
    use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS};
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT};
    let (storage, target) = match (a.Format, b.Format) {
        (DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_FORMAT_R11G11B10_FLOAT) => (a, b),
        (DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT) => (b, a),
        _ => return false,
    };
    storage.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && target.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && storage.Flags == D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
        && target.Flags == (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
}

/// The shoreline pass writes an RGBA32F texture (program 691c456b95e4519f) and later samples it
/// (ee153b918d4ef2c9); a packed-float render target lies over part of it on the title's pages. On the host
/// the two have opaque layouts of their own: even matching the title's page offsets left a blue fringe
/// (vodka issue #322). Whether `a` and `b`, with `common` title bytes in common, are such a pair sharing only
/// part of their bytes (vodka f66e98a, PR #443, 2026-12-11).
fn incompatible_float_alias((a, bytes_a): (&D3D12_RESOURCE_DESC, u64), (b, bytes_b): (&D3D12_RESOURCE_DESC, u64), common: u64) -> bool {
    if common >= bytes_a && common >= bytes_b {
        return false;
    }
    is_shoreline_float_pair(a, b)
}

/// In tiles (module comment, "Tiled"): two HDR float targets or storage textures (R11G11B10, RGBA16F,
/// RGBA32F) of different formats that are not the same size, or share only part of their bytes, never share
/// a tile: writes through partly shared tiles left bright fringes on foliage and water (vodka 0.7.7's #729,
/// adwen-007). `common` is asked for only where the two are the same size.
fn incompatible_tiled_2d_pair(
    (a, bytes_a): (&D3D12_RESOURCE_DESC, u64),
    (b, bytes_b): (&D3D12_RESOURCE_DESC, u64),
    common: impl FnOnce() -> u64,
) -> bool {
    use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS};
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT};
    if a.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || b.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || a.Format == b.Format {
        return false;
    }
    let rw = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    let hdr = |d: &D3D12_RESOURCE_DESC| {
        (d.Flags & rw).0 != 0
            && matches!(d.Format, DXGI_FORMAT_R11G11B10_FLOAT | DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R32G32B32A32_FLOAT)
    };
    hdr(a) && hdr(b) && (bytes_a != bytes_b || common() < bytes_a)
}

/// `CMAC_ALIAS_FEWEST_APART` (on unless `0` or `off`): of HDR targets that may not share tiles, the fewest are
/// taken off their pages ([`isolate_tiled_conflicts`]; vodka v0.9.0, which has no switch; 2026-12-22).
fn alias_fewest_apart() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var("CMAC_ALIAS_FEWEST_APART").is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off"));
        tracing::info!(on, "alias pool: of overlapping HDR targets only the clashing one gets tiles of its own (CMAC_ALIAS_FEWEST_APART)");
        on
    })
}

/// Takes the smaller of each pair of `conflicts` (HDR targets that may not share a tile,
/// [`incompatible_tiled_2d_pair`]) off its pages in the tiled heap, and returns how many were. From vodka
/// (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0, 16437d3 (#4803, @yadavsachinX), 2026-12-22.
///
/// `fewest`: the pairs with the larger smaller member first, and none for a member that is off its pages
/// already. In the order of their addresses a texture between a larger and a smaller one was first parted from
/// the smaller one (which lost its pages, with all it shared) and then taken off its own by the larger one, so
/// both had tiles of their own where one was enough. Its row and column in `shares` are cleared with its
/// pages. Not `fewest`: as before.
fn isolate_tiled_conflicts(
    sizes: &[u64],
    conflicts: &mut [(usize, usize)],
    pages_of: &mut [Vec<[usize; 2]>],
    shares: &mut [Vec<bool>],
    fewest: bool,
) -> usize {
    if fewest {
        conflicts.sort_by_key(|&(i, j)| (std::cmp::Reverse(sizes[i].min(sizes[j])), i, j));
    }
    let mut isolated = 0usize;
    for &(i, j) in conflicts.iter() {
        shares[i][j] = false;
        shares[j][i] = false;
        if fewest && (pages_of[i].is_empty() || pages_of[j].is_empty()) {
            continue;
        }
        let smaller = if sizes[i] <= sizes[j] { i } else { j };
        if pages_of[smaller].is_empty() {
            continue;
        }
        pages_of[smaller].clear();
        if fewest {
            for k in 0..shares.len() {
                shares[smaller][k] = false;
                shares[k][smaller] = false;
            }
        }
        isolated += 1;
    }
    isolated
}

/// The layout of a heap of tiles for members of `sizes` (bytes, alignment), the title's pages under each
/// (`pages_of`, in address order, each once) and which share a page (`shares`): each member's offset (of one
/// placed `whole`, else 0), each other one's heap tile for each of its tiles, and the heap's tiles. From vodka
/// 0.7.7 (skuza-oss/vodka, GPL-3.0-or-later; larpcity/larp #5693), 2026-12-19.
///
/// Every heap tile has the members on it, and a member goes on a tile only if it shares a page with every
/// member there: so two members overlap only where the title has them share a page, tile by tile. A heap tile
/// stands for each of the title's pages, ordered first by the pages of the whole members, so that one finds its
/// own pages next to each other; a member in tiles maps its tiles to its pages in address order. The whole
/// members go largest first, each at the lowest offset on its alignment where every tile takes it; then the
/// tiles a member has past its pages (the host's copy larger than the title's), each on the first tile that
/// takes it, new tiles past the end where none does.
///
/// 2026-12-19: that is the layout of `CMAC_ALIAS_EXACT_PAGES=0` alone ([`tile_layout_shared`]). By default
/// ([`alias_exact_pages`]) it is vodka 0.8.0's exact-page layout ([`tile_layout_exact`]).
fn tile_layout(
    sizes: &[(u64, u64)],
    whole: &[bool],
    pages_of: &[Vec<[usize; 2]>],
    shares: &[Vec<bool>],
) -> (Vec<u64>, Vec<Option<Vec<u32>>>, u64) {
    if alias_exact_pages() {
        tile_layout_exact(sizes, whole, pages_of, shares)
    } else {
        tile_layout_shared(sizes, whole, pages_of, shares)
    }
}

/// `CMAC_ALIAS_EXACT_PAGES` (on unless `0`/`off`; vodka 0.8.0 ships it): the tiled alias pool shares a heap
/// tile between two members only where both have the very same page of the title's there
/// ([`tile_layout_exact`]).
fn alias_exact_pages() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        !std::env::var("CMAC_ALIAS_EXACT_PAGES").is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off"))
    })
}

/// The tiled layout as vodka 0.8.0 makes it (skuza-oss/vodka, GPL-3.0-or-later, 613d1d9, its exact-page
/// packing adapted from recompdev/tequila 49973e7 / 56824e2, GPL-3.0; 2026-12-19). [`tile_layout_shared`]
/// let a heap tile hold members that share *a* page, not that page: a member's tile past its pages (the host
/// copy larger than the title's) or over another page could land on a tile another member writes for a page
/// of its own, and each wrote over the other in whole 64 KiB tiles (blocks of wrong texels in shadows and
/// lighting on cards under 10 GiB, where the pool is tiled by default). Here an occupied tile is taken again
/// only for the very same page of the title's, even between two whole members; a member's tiles past its
/// pages, and the pages of a member taken off its pages, get tiles of their own.
fn tile_layout_exact(
    sizes: &[(u64, u64)],
    whole: &[bool],
    pages_of: &[Vec<[usize; 2]>],
    shares: &[Vec<bool>],
) -> (Vec<u64>, Vec<Option<Vec<u32>>>, u64) {
    let tile = PAGE as u64;
    let n = sizes.len();
    let tiles_of = |i: usize| sizes[i].0.div_ceil(tile) as usize;
    // Only whole members need a search for their place. After it, a page's first tile is its tile for the
    // members in tiles.
    let mut index: HashMap<[usize; 2], u32> = HashMap::new();
    let mut on: Vec<Vec<usize>> = Vec::new();
    let mut offsets = vec![0u64; n];
    let mut wholes: Vec<usize> = (0..n).filter(|&i| whole[i]).collect();
    wholes.sort_by_key(|&i| (std::cmp::Reverse(sizes[i].0), i));
    for i in wholes {
        let (count, step) = (tiles_of(i), (sizes[i].1 / tile).max(1) as usize);
        let pages = &pages_of[i];
        let takes = |at: usize| {
            (0..count).all(|k| {
                let t = at + k;
                on.get(t).is_none_or(|there| {
                    there.iter().all(|&j| {
                        // Two tiles without a page are private tails, never a match.
                        let other = t - (offsets[j] / tile) as usize;
                        shares[i][j] && pages.get(k).is_some_and(|p| pages_of[j].get(other) == Some(p))
                    })
                })
            })
        };
        let mut at = 0;
        while !takes(at) {
            at += step;
        }
        if on.len() < at + count {
            on.resize(at + count, Vec::new());
        }
        for k in 0..count {
            on[at + k].push(i);
            if let Some(&page) = pages.get(k) {
                index.entry(page).or_insert((at + k) as u32);
            }
        }
        offsets[i] = at as u64 * tile;
    }
    // Every other page gets a tile of its own, in the order of their names.
    let mut rest = Vec::new();
    for i in (0..n).filter(|&i| !whole[i]) {
        rest.extend(pages_of[i].iter().take(tiles_of(i)).filter(|p| !index.contains_key(*p)).copied());
    }
    rest.sort_unstable();
    rest.dedup();
    let mut top = on.len() as u32;
    for page in rest {
        index.insert(page, top);
        top += 1;
    }
    let mut maps = vec![None; n];
    for i in (0..n).filter(|&i| !whole[i]) {
        let mut map = Vec::with_capacity(tiles_of(i));
        map.extend(pages_of[i].iter().take(tiles_of(i)).map(|p| index[p]));
        while map.len() < tiles_of(i) {
            map.push(top);
            top += 1;
        }
        maps[i] = Some(map);
    }
    (offsets, maps, u64::from(top))
}

/// The tiled layout as vodka 0.7.7 made it (`CMAC_ALIAS_EXACT_PAGES=0`): see [`tile_layout`].
fn tile_layout_shared(
    sizes: &[(u64, u64)],
    whole: &[bool],
    pages_of: &[Vec<[usize; 2]>],
    shares: &[Vec<bool>],
) -> (Vec<u64>, Vec<Option<Vec<u32>>>, u64) {
    let tile = PAGE as u64;
    let n = sizes.len();
    let tiles_of = |i: usize| sizes[i].0.div_ceil(tile) as usize;
    // The members in tiles over each page (a member's pages past its tiles are not its).
    let mut over: HashMap<[usize; 2], Vec<usize>> = HashMap::new();
    for i in (0..n).filter(|&i| !whole[i]) {
        for &page in pages_of[i].iter().take(tiles_of(i)) {
            over.entry(page).or_default().push(i);
        }
    }
    let mut index: HashMap<[usize; 2], u32> = HashMap::new();
    let mut on: Vec<Vec<usize>> = Vec::new();
    let fits = |there: &[usize], i: usize| there.iter().all(|&j| j == i || shares[i][j]);
    let mut offsets = vec![0u64; n];
    let mut wholes: Vec<usize> = (0..n).filter(|&i| whole[i]).collect();
    wholes.sort_by_key(|&i| (std::cmp::Reverse(sizes[i].0), i));
    let empty = Vec::new();
    for i in wholes {
        let (count, step) = (tiles_of(i), (sizes[i].1 / tile).max(1) as usize);
        let pages = &pages_of[i];
        let takes = |at: usize| {
            (0..count).all(|k| {
                let there = on.get(at + k).unwrap_or(&empty);
                let fresh = pages.get(k).filter(|p| !index.contains_key(*p));
                fits(there, i)
                    && fresh.is_none_or(|p| over.get(p).unwrap_or(&empty).iter().all(|&m| !there.contains(&m) && fits(there, m)))
            })
        };
        let mut at = 0;
        while !takes(at) {
            at += step;
        }
        if on.len() < at + count {
            on.resize(at + count, Vec::new());
        }
        for k in 0..count {
            on[at + k].push(i);
            if let Some(&page) = pages.get(k)
                && !index.contains_key(&page)
            {
                index.insert(page, (at + k) as u32);
                on[at + k].extend(over.get(&page).unwrap_or(&empty));
            }
        }
        offsets[i] = at as u64 * tile;
    }
    // Every other page, in the order of their names, on the first tile whose members all share a page with
    // every member over it (a whole one's past its own pages, mostly), else on a new tile.
    let mut rest: Vec<[usize; 2]> = over.keys().filter(|p| !index.contains_key(*p)).copied().collect();
    rest.sort_unstable();
    let whole_tiles = on.len();
    for page in rest {
        let members = &over[&page];
        // (Never a tile a member over it is on already: two of its own tiles would be one.)
        let at = (0..whole_tiles).find(|&t| members.iter().all(|&m| !on[t].contains(&m) && fits(&on[t], m)));
        let at = at.unwrap_or_else(|| {
            on.push(Vec::new());
            on.len() - 1
        });
        index.insert(page, at as u32);
        on[at].extend(members);
    }
    // The tiles of members in tiles over their pages, then past them.
    let mut maps: Vec<Option<Vec<u32>>> = vec![None; n];
    for i in (0..n).filter(|&i| !whole[i]) {
        maps[i] = Some(pages_of[i].iter().take(tiles_of(i)).map(|p| index[p]).collect());
    }
    let takes = |on: &[Vec<usize>], t: usize, i: usize| on.get(t).is_none_or(|there| fits(there, i));
    for i in 0..n {
        let Some(map) = maps[i].as_mut() else { continue };
        let mut t = 0;
        while map.len() < tiles_of(i) {
            if t == on.len() {
                on.push(Vec::new());
            }
            if !on[t].contains(&i) && takes(&on, t, i) {
                on[t].push(i);
                map.push(t as u32);
            }
            t += 1;
        }
    }
    (offsets, maps, on.len() as u64)
}

// The tiled layout's tests: from vodka 0.7.7 (larpcity/larp #5693), 2026-12-19.
#[cfg(test)]
mod tiled_tests {
    use super::*;

    #[test]
    fn the_switch_says_on_or_off_and_leaves_the_rest_to_the_card() {
        use std::ffi::OsStr;
        assert_eq!(tiled_asked_in(Some(OsStr::new("1"))), Some(true));
        assert_eq!(tiled_asked_in(Some(OsStr::new(" ON "))), Some(true));
        assert_eq!(tiled_asked_in(Some(OsStr::new("0"))), Some(false));
        assert_eq!(tiled_asked_in(Some(OsStr::new("off"))), Some(false));
        assert_eq!(tiled_asked_in(Some(OsStr::new("auto"))), None);
        assert_eq!(tiled_asked_in(None), None);
        // Unset: tiles whenever the pool is shared, whatever the card's size.
        assert!(tiled_by_default(true));
        assert!(!tiled_by_default(false));
        assert!(alias_tiled(true, true, D3D12_TILED_RESOURCES_TIER_2.0));
        assert!(!alias_tiled(true, false, D3D12_TILED_RESOURCES_TIER_3.0));
        assert!(!alias_tiled(true, true, D3D12_TILED_RESOURCES_TIER_2.0 - 1));
        assert!(!alias_tiled(false, true, D3D12_TILED_RESOURCES_TIER_3.0));
    }

    #[test]
    fn a_resources_tiles_go_to_the_heap_in_runs() {
        assert_eq!(ranges(&[4, 5, 6, 0, 1, 9]), (vec![4, 0, 9], vec![3, 2, 1]));
        assert_eq!(ranges(&[]), (vec![], vec![]));
        assert_eq!(ranges(&[7, 7]), (vec![7, 7], vec![1, 1]));
        assert_eq!(ranges(&[u32::MAX, 0]), (vec![u32::MAX, 0], vec![1, 1]));
    }

    /// vodka 16437d3 (#4803), 2026-12-22.
    #[test]
    fn isolate_tiled_conflicts_prevents_cascading_detachments_and_clears_shares() {
        // B (0, 8 MiB) clashes with C (1, 4 MiB) and with A (2, 16 MiB). C also shares pages with D (3, 4 MiB),
        // which it may. By address (0, 1) comes before (0, 2).
        let sizes = [8 << 20, 4 << 20, 16 << 20, 4 << 20];
        let pages = || vec![vec![[0, 0], [0, 1]], vec![[0, 0]], vec![[0, 0], [0, 1], [0, 2], [0, 3]], vec![[0, 0]]];
        let all = || (0..4).map(|i| (0..4).map(|j| i != j).collect::<Vec<bool>>()).collect::<Vec<_>>();
        let (mut pages_of, mut shares) = (pages(), all());
        assert_eq!(isolate_tiled_conflicts(&sizes, &mut [(0, 1), (0, 2)], &mut pages_of, &mut shares, true), 1);
        let left: Vec<bool> = pages_of.iter().map(|p| !p.is_empty()).collect();
        assert_eq!(left, [false, true, true, true], "B alone is taken off its pages");
        assert!((0..4).all(|k| !shares[0][k] && !shares[k][0]), "B shares with none");
        assert!(shares[1][3] && shares[3][1], "C and D still share");
        // As before: C loses its pages to B, and then B its own to A.
        let (mut pages_of, mut shares) = (pages(), all());
        assert_eq!(isolate_tiled_conflicts(&sizes, &mut [(0, 1), (0, 2)], &mut pages_of, &mut shares, false), 2);
        assert!(pages_of[0].is_empty() && pages_of[1].is_empty());
    }

    #[test]
    fn a_heap_tile_holds_only_members_that_share_a_page() {
        const T: u64 = PAGE as u64;
        let page = |n: usize| [1, n];
        // 0: placed whole (depth), two tiles over pages 1 and 2. 1: three tiles over page 1 alone; shares
        // with 0. 2: one tile over page 3.
        let sizes = [(2 * T, T), (3 * T, T), (T, T)];
        let whole = [true, false, false];
        let pages_of = vec![vec![page(1), page(2)], vec![page(1)], vec![page(3)]];
        let mut shares = vec![vec![false; 3]; 3];
        shares[0][1] = true;
        shares[1][0] = true;
        let (offsets, maps, top) = tile_layout_shared(&sizes, &whole, &pages_of, &shares);
        assert_eq!(offsets[0], 0);
        assert!(maps[0].is_none());
        assert_eq!(maps[1].as_deref(), Some(&[0, 1, 3][..]));
        assert_eq!(maps[2].as_deref(), Some(&[2][..]));
        assert_eq!(top, 4);
        // vodka 0.8.0's exact pages (613d1d9): member 1 shares only page 1's tile with member 0; its
        // tiles past its page are its own, not member 0's page 2.
        let (offsets, maps, top) = tile_layout_exact(&sizes, &whole, &pages_of, &shares);
        assert_eq!(offsets[0], 0);
        assert!(maps[0].is_none());
        assert_eq!(maps[1].as_deref(), Some(&[0, 3, 4][..]));
        assert_eq!(maps[2].as_deref(), Some(&[2][..]));
        assert_eq!(top, 5);
    }

    #[test]
    fn random_pools_never_put_members_that_share_nothing_on_one_tile() {
        const T: u64 = PAGE as u64;
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for _ in 0..200 {
            let n = 2 + rnd(30) as usize;
            let pool = 4 + rnd(60) as usize;
            let mut sizes = Vec::new();
            let mut whole = Vec::new();
            let mut pages_of: Vec<Vec<[usize; 2]>> = Vec::new();
            for _ in 0..n {
                let count = 1 + rnd(8) as usize;
                let mut its: Vec<[usize; 2]> = Vec::new();
                for _ in 0..count {
                    let page = [0, rnd(pool as u64) as usize];
                    if !its.contains(&page) {
                        its.push(page);
                    }
                }
                let tiles = (its.len() as u64 + rnd(4)).saturating_sub(1).max(1);
                sizes.push((tiles * T, T << rnd(2)));
                whole.push(rnd(4) == 0);
                pages_of.push(its);
            }
            let mut shares = vec![vec![false; n]; n];
            for i in 0..n {
                for j in 0..n {
                    shares[i][j] = i != j && pages_of[i].iter().any(|p| pages_of[j].contains(p));
                }
            }
            for exact in [false, true] {
                let layout = if exact { tile_layout_exact } else { tile_layout_shared };
                let (offsets, maps, top) = layout(&sizes, &whole, &pages_of, &shares);
                let mut on: Vec<Vec<usize>> = vec![Vec::new(); top as usize];
                // (The title's page of each member's tile, for the exact layout's check.)
                let mut page_on: Vec<Vec<Option<[usize; 2]>>> = vec![Vec::new(); top as usize];
                for i in 0..n {
                    if whole[i] {
                        assert!(maps[i].is_none());
                        assert_eq!(offsets[i] % sizes[i].1, 0, "a whole one keeps its alignment");
                        for t in offsets[i] / T..(offsets[i] + sizes[i].0).div_ceil(T) {
                            on[t as usize].push(i);
                            page_on[t as usize].push(pages_of[i].get((t - offsets[i] / T) as usize).copied());
                        }
                    } else {
                        let map = maps[i].as_ref().unwrap();
                        assert_eq!(map.len() as u64, sizes[i].0 / T, "every tile mapped");
                        let mut seen = map.clone();
                        seen.sort_unstable();
                        seen.dedup();
                        assert_eq!(seen.len(), map.len(), "no two of a member's tiles on one heap tile");
                        for (k, &t) in map.iter().enumerate() {
                            on[t as usize].push(i);
                            page_on[t as usize].push(pages_of[i].get(k).copied());
                        }
                    }
                }
                for (there, pages) in on.iter().zip(&page_on) {
                    for &i in there {
                        for &j in there {
                            assert!(i == j || shares[i][j], "members {i} and {j} share no page but a tile");
                        }
                    }
                    if exact && there.len() > 1 {
                        assert!(pages[0].is_some() && pages.iter().all(|p| *p == pages[0]), "a shared tile is one page: {pages:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_reserved_texture_is_made_in_tiles_and_a_buffer_as_it_is() {
        let texture = D3D12_RESOURCE_DESC {
            Dimension: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Alignment: 65536,
            ..Default::default()
        };
        assert_eq!(reserved_desc(&texture).Layout, D3D12_TEXTURE_LAYOUT_64KB_UNDEFINED_SWIZZLE);
        assert_eq!(reserved_desc(&texture).Alignment, 0);
        let buffer = buffer_desc(1 << 16);
        assert_eq!(reserved_desc(&buffer).Layout, buffer.Layout);
    }

    #[test]
    fn hdr_targets_of_other_formats_share_tiles_only_whole() {
        use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS};
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT};
        let hdr16 = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let hdr11 = D3D12_RESOURCE_DESC { Format: DXGI_FORMAT_R11G11B10_FLOAT, Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, ..hdr16 };
        let other = D3D12_RESOURCE_DESC { Format: DXGI_FORMAT_R8G8B8A8_UNORM, ..hdr16 };
        let (full, part) = (4 << 20, 1 << 20);
        assert!(incompatible_tiled_2d_pair((&hdr16, full), (&hdr11, part), || panic!("unequal sizes")));
        assert!(incompatible_tiled_2d_pair((&hdr11, full), (&hdr16, full), || part));
        assert!(!incompatible_tiled_2d_pair((&hdr16, full), (&hdr11, full), || full));
        assert!(!incompatible_tiled_2d_pair((&hdr16, full), (&hdr16, part), || part));
        assert!(!incompatible_tiled_2d_pair((&hdr16, full), (&other, part), || panic!("unneeded page scan")));
    }
}

#[cfg(test)]
#[test]
fn shoreline_float_views_cannot_share_a_partial_allocation() {
    // From vodka f66e98a (PR #443), 2026-12-11.
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_NONE,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT};
    let storage = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let target = D3D12_RESOURCE_DESC {
        Format: DXGI_FORMAT_R11G11B10_FLOAT,
        Flags: storage.Flags | D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ..storage
    };
    let full = 4 << 20;
    let part = 960 << 10;
    assert!(incompatible_float_alias((&storage, full), (&target, part), part));
    assert!(incompatible_float_alias((&target, part), (&storage, full), part));
    assert!(!incompatible_float_alias((&storage, full), (&target, full), full));
    let mask = D3D12_RESOURCE_DESC { Format: DXGI_FORMAT_R8_UNORM, ..target };
    assert!(!incompatible_float_alias((&storage, full), (&mask, part), part));
    let sampled = D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_NONE, ..target };
    assert!(!incompatible_float_alias((&storage, full), (&sampled, part), part));
}

#[cfg(test)]
#[test]
fn common_bytes_count_only_the_same_page() {
    // 2026-12-11: 0x1000 bytes in common on page [0, 1]; nothing on another page.
    let a = [([0, 1], 0x0, 0x2000)];
    let b = [([0, 1], 0x1000, 0x3000), ([0, 2], 0x0, 0x2000)];
    assert_eq!(common_bytes(&a, &b), 0x1000);
    assert_eq!(common_bytes(&a, &[([0, 2], 0x0, 0x2000)]), 0);
}

#[cfg(test)]
#[test]
fn allowed_overlap_scales_common_title_bytes_to_host_size() {
    // From vodka 79a6612 (2026-12-11). 1 MiB in common of a 4 MiB (host 4 MiB) and a 2 MiB (host 3 MiB)
    // member: min(1 MiB, 1.5 MiB).
    assert_eq!(allowed_overlap(1 << 20, 4 << 20, 4 << 20, 2 << 20, 3 << 20), 1 << 20);
    // Nothing in common: no overlap, even where pages are shared.
    assert_eq!(allowed_overlap(0, 4 << 20, 4 << 20, 2 << 20, 2 << 20), 0);
    // All in common: at most the smaller one's host size.
    assert_eq!(allowed_overlap(2 << 20, 4 << 20, 4 << 20, 2 << 20, 2 << 20), 2 << 20);
}

#[cfg(test)]
#[test]
fn the_overlap_limit_moves_a_member_past_one_it_shares_too_little_with() {
    // 2026-12-11: two 1 MiB members that share a page but only 64 KiB of bytes: without a limit the second
    // lies on the first; held to 64 KiB it goes after it.
    const M: u64 = 1 << 20;
    let items = [(M, 0x1_0000, 0, 0x1000), (M, 0x1_0000, 0, 0x2000)];
    let shares = vec![vec![false, true], vec![true, false]];
    let (free, _, _) = pack_alias_heaps_within(&items, &shares, &[], 1, false);
    assert_eq!(free, [0, 0]);
    let allow = vec![vec![0, 0x1_0000], vec![0x1_0000, 0]];
    let (held, _, bytes) = pack_alias_heaps_within(&items, &shares, &allow, 1, true);
    assert_eq!(held, [0, M]);
    assert_eq!(bytes, 2 * M);
}

/// The places of one way of placing `items` (`(size, alignment, heap, tie
/// key)`) in `heaps_n` heaps: in `order`, each at an offset (0, or the end
/// of one placed) where everything placed that it would overlap shares a
/// page with it (`shares`): the lowest such offset, or with `most_shared`
/// the one that leaves the heap's top lowest and then lies over most bytes
/// of those it shares with (which leaves the room nothing shares for those
/// to come). The offsets, what is placed in each heap (from, to, item) and
/// the bytes the heaps take. From MiniXS (Androtim/MiniXS, GPL-3.0-or-later)
/// 429399a (its #545), 2026-12-10; the first way is this tree's as it was.
///
/// 2026-12-11: `allow` (empty: no limit) is the most host bytes each two that share a page may overlap by
/// (`CMAC_ALIAS_OVERLAP_LIMIT`, larpcity/larp #1816 via vodka 79a6612); an offset that would overlap one by
/// more is not taken.
fn pack_one_order(
    items: &[(u64, u64, usize, usize)],
    shares: &[Vec<bool>],
    allow: &[Vec<u64>],
    heaps_n: usize,
    order: &[usize],
    most_shared: bool,
) -> (Vec<u64>, Vec<Vec<(u64, u64, usize)>>, u64) {
    // (Whether `i` may lie over `j` by `overlap` bytes: they share a page, within the limit.)
    let may_share = |i: usize, j: usize, overlap: u64| shares[i][j] && (allow.is_empty() || overlap <= allow[i][j]);
    let mut placed: Vec<Vec<(u64, u64, usize)>> = vec![Vec::new(); heaps_n];
    let mut ends: Vec<Vec<u64>> = vec![vec![0]; heaps_n];
    let mut tops: Vec<u64> = vec![0; heaps_n];
    let mut offsets = vec![0u64; items.len()];
    for &i in order {
        let (size, alignment, heap, _) = items[i];
        let there = &mut placed[heap];
        let at = if !most_shared {
            ends[heap]
                .iter()
                .map(|&end| end.next_multiple_of(alignment))
                .find(|&at| {
                    there.iter().all(|&(from, to, j)| to <= at || from >= at + size || may_share(i, j, to.min(at + size) - from.max(at)))
                })
                .unwrap_or(0)
        } else {
            // (The new top, the bytes shared, the offset.)
            let mut best: Option<(u64, u64, u64)> = None;
            let mut last = u64::MAX;
            for &end in &ends[heap] {
                let at = end.next_multiple_of(alignment);
                if at == last {
                    continue;
                }
                last = at;
                let to_at = at + size;
                let mut shared = 0u64;
                let mut may = true;
                for &(from, to, j) in there.iter() {
                    if to <= at || from >= to_at {
                        continue;
                    }
                    let overlap = to.min(to_at) - from.max(at);
                    if !may_share(i, j, overlap) {
                        may = false;
                        break;
                    }
                    shared += overlap;
                }
                if !may {
                    continue;
                }
                let top = tops[heap].max(to_at);
                if best.is_none_or(|(b_top, b_shared, b_at)| {
                    top < b_top || (top == b_top && (shared > b_shared || (shared == b_shared && at < b_at)))
                }) {
                    best = Some((top, shared, at));
                }
            }
            best.map_or(0, |(_, _, at)| at)
        };
        offsets[i] = at;
        let end = at + size;
        there.push((at, end, i));
        tops[heap] = tops[heap].max(end);
        let ends = &mut ends[heap];
        if let Err(spot) = ends.binary_search(&end) {
            ends.insert(spot, end);
        }
    }
    // (As `lay_out` sizes each heap.)
    let bytes = placed
        .iter()
        .map(|there| {
            let top = there.iter().map(|p| p.1).max().unwrap_or(0).max(PAGE as u64).next_multiple_of(PAGE as u64);
            let alignment = there.iter().map(|p| items[p.2].1).max().unwrap_or(PAGE as u64);
            top.next_multiple_of(alignment)
        })
        .sum();
    (offsets, placed, bytes)
}

/// The places of the alias pool's members ([`pack_one_order`]): largest
/// first at the lowest offset, as before; with `several`, also largest
/// first with the most shared, and by what a member cannot share with
/// (those bytes, or its size times their number) or by how few it shares
/// with, each both ways: the one of the seven whose heaps take the least
/// (the first of them at a tie, so largest first where nothing beats it).
/// Every one places by the same rule, so members overlap only where the
/// title has them share a page whichever is kept. With them, the bytes
/// largest first alone takes. From MiniXS 429399a (its #545), 2026-12-10.
#[cfg(test)]
fn pack_alias_heaps(
    items: &[(u64, u64, usize, usize)],
    shares: &[Vec<bool>],
    heaps_n: usize,
    several: bool,
) -> (Vec<u64>, Vec<Vec<(u64, u64, usize)>>, u64) {
    pack_alias_heaps_within(items, shares, &[], heaps_n, several)
}

/// The places of the alias pool's members as above, with each two members' overlap held to `allow` (empty: no limit; [`pack_one_order`],
/// 2026-12-11, larpcity/larp #1816 via vodka 79a6612).
fn pack_alias_heaps_within(
    items: &[(u64, u64, usize, usize)],
    shares: &[Vec<bool>],
    allow: &[Vec<u64>],
    heaps_n: usize,
    several: bool,
) -> (Vec<u64>, Vec<Vec<(u64, u64, usize)>>, u64) {
    let n = items.len();
    let mut by_size: Vec<usize> = (0..n).collect();
    by_size.sort_by_key(|&i| (std::cmp::Reverse(items[i].0), items[i].3));
    let first = pack_one_order(items, shares, allow, heaps_n, &by_size, false);
    let largest_first = first.2;
    if !several || n <= 2 {
        return (first.0, first.1, largest_first);
    }
    // Of the others in a member's heap: the bytes and the number of those
    // it shares no page with, and the number of those it does.
    let mut apart_bytes = vec![0u64; n];
    let mut apart = vec![0u64; n];
    let mut sharing = vec![0usize; n];
    for i in 0..n {
        for j in 0..n {
            if i == j || items[i].2 != items[j].2 {
                continue;
            }
            if shares[i][j] {
                sharing[i] += 1;
            } else {
                apart_bytes[i] = apart_bytes[i].saturating_add(items[j].0);
                apart[i] += 1;
            }
        }
    }
    let mut by_apart: Vec<usize> = (0..n).collect();
    by_apart.sort_by_key(|&i| (std::cmp::Reverse(apart_bytes[i]), std::cmp::Reverse(items[i].0), items[i].3));
    let mut by_sharing: Vec<usize> = (0..n).collect();
    by_sharing.sort_by_key(|&i| (sharing[i], std::cmp::Reverse(items[i].0), items[i].3));
    let mut by_product: Vec<usize> = (0..n).collect();
    by_product.sort_by_key(|&i| (std::cmp::Reverse(items[i].0.saturating_mul(apart[i] + 1)), items[i].3));
    let mut best = first;
    for (order, most_shared) in
        [(&by_size, true), (&by_apart, false), (&by_apart, true), (&by_sharing, false), (&by_sharing, true), (&by_product, true)]
    {
        let one = pack_one_order(items, shares, allow, heaps_n, order, most_shared);
        if one.2 < best.2 {
            best = one;
        }
    }
    (best.0, best.1, largest_first)
}

/// The size and alignment of a texture of `desc` made castable to `casts`,
/// where there are any and the host has the call that says.
// (`pub(crate)` for `crate::placedrt`, LarpCity #3285 512cfb7a6, 2026-12-12, round 8.)
pub(crate) fn castable_info(host: &crate::host::Host, desc: &D3D12_RESOURCE_DESC, casts: &[u32]) -> Option<(u64, u64)> {
    use windows::Win32::Graphics::Direct3D12::{D3D12_MIP_REGION, D3D12_RESOURCE_DESC1, ID3D12Device12};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
    use windows::core::Interface;
    if casts.is_empty() {
        return None;
    }
    let device: ID3D12Device12 = host.device.cast().ok()?;
    let desc1 = D3D12_RESOURCE_DESC1 {
        Dimension: desc.Dimension,
        Alignment: desc.Alignment,
        Width: desc.Width,
        Height: desc.Height,
        DepthOrArraySize: desc.DepthOrArraySize,
        MipLevels: desc.MipLevels,
        Format: desc.Format,
        SampleDesc: desc.SampleDesc,
        Layout: desc.Layout,
        Flags: desc.Flags,
        SamplerFeedbackMipRegion: D3D12_MIP_REGION::default(),
    };
    let formats: Vec<DXGI_FORMAT> = casts.iter().map(|&f| DXGI_FORMAT(f as i32)).collect();
    let (count, list) = (formats.len() as u32, formats.as_ptr());
    // SAFETY: one description, its one list of `count` formats.
    let info = unsafe { device.GetResourceAllocationInfo3(0, 1, &desc1, Some(&count), Some(&list), None) };
    (info.SizeInBytes != u64::MAX && info.Alignment != 0).then_some((info.SizeInBytes, info.Alignment))
}

/// The diagnostics report's line.
#[cfg(feature = "diagnostics")]
pub(crate) fn report() {
    let c: [u64; COUNTS] = std::array::from_fn(|i| COUNT[i].load(Relaxed));
    let members = state().as_ref().map_or(0, |s| s.members.len());
    tracing::debug!(
        "memory of the alias pool, shared on the host (on: {}): {members} title objects in it now; layouts made {}, the last \
         of {} members, {} MB with memory of its own each, {} MB in its heaps; host copies placed in a heap since the start: \
         {} textures, {} buffers; made with memory of their own: {} not in the layout (made after it), {} of another \
         description than laid out, {} whose placement the host refused (each expected 0); layouts put off because the \
         pages' table was busy {}, heaps refused {}, reserved copies with more tiles than laid out {}",
        u8::from(crate::cardmem::share_pool()),
        c[LAID_OUT],
        LAST[0].load(Relaxed),
        LAST[1].load(Relaxed) >> 20,
        LAST[2].load(Relaxed) >> 20,
        c[PLACED_TEXTURES],
        c[PLACED_BUFFERS],
        c[LATE],
        c[UNLIKE],
        c[REFUSED],
        c[BUSY],
        c[NO_HEAP],
        c[MORE_TILES],
    );
}

// The packer's tests: the first from MiniXS (Androtim/MiniXS,
// GPL-3.0-or-later) 429399a (its #545), the others ours (2026-12-10).
#[cfg(test)]
mod tests {
    use super::{PAGE, pack_alias_heaps};

    /// No two members overlap unless they share, each is at its alignment,
    /// and the offsets are those of what is placed.
    fn check(items: &[(u64, u64, usize, usize)], shares: &[Vec<bool>], offsets: &[u64], placed: &[Vec<(u64, u64, usize)>]) {
        assert_eq!(placed.iter().map(Vec::len).sum::<usize>(), items.len());
        for (heap, there) in placed.iter().enumerate() {
            for &(a_from, a_to, i) in there {
                assert_eq!(items[i].2, heap);
                assert_eq!(offsets[i], a_from);
                assert_eq!(a_to - a_from, items[i].0);
                assert_eq!(a_from % items[i].1, 0);
                for &(b_from, b_to, j) in there {
                    if i != j && a_from < b_to && b_from < a_to {
                        assert!(shares[i][j], "members {i} and {j} overlap and share no page");
                    }
                }
            }
        }
    }

    /// What the heaps of `placed` take, as `lay_out` sizes them.
    fn bytes(items: &[(u64, u64, usize, usize)], placed: &[Vec<(u64, u64, usize)>]) -> u64 {
        placed
            .iter()
            .map(|there| {
                let top = there.iter().map(|p| p.1).max().unwrap_or(0).max(PAGE as u64).next_multiple_of(PAGE as u64);
                top.next_multiple_of(there.iter().map(|p| items[p.2].1).max().unwrap_or(PAGE as u64))
            })
            .sum()
    }

    #[test]
    fn multi_order_packer_respects_sharing_alignment_and_beats_or_matches_greedy() {
        let m = PAGE as u64;
        // Item 0 (4 pages) shares with 1 (3 pages) and 2 (3 pages); 1 and 2 do NOT share.
        // Item 3 (3 pages) shares ONLY with 1; item 4 (3 pages) shares ONLY with 2.
        let items = vec![(4 * m, m, 0, 0x1000), (3 * m, m, 0, 0x2000), (3 * m, m, 0, 0x3000), (3 * m, m, 0, 0x4000), (3 * m, m, 0, 0x5000)];
        let mut shares = vec![vec![false; 5]; 5];
        for (a, b) in [(0, 1), (0, 2), (1, 3), (2, 4), (3, 4)] {
            shares[a][b] = true;
            shares[b][a] = true;
        }
        let (offsets, placed, baseline) = pack_alias_heaps(&items, &shares, 1, true);
        let packed_top = placed[0].iter().map(|p| p.1).max().unwrap_or(0);
        assert!(packed_top <= baseline, "packed {packed_top} exceeded baseline {baseline}");
        check(&items, &shares, &offsets, &placed);
    }

    /// Random pools: whichever order is kept places by the rule, takes no
    /// more than largest first alone, and with the switch off is largest
    /// first alone.
    #[test]
    fn every_order_kept_places_by_the_rule_and_takes_no_more_than_largest_first() {
        let m = PAGE as u64;
        let mut seed = 0x2026_1210_u64;
        let mut next = move |most: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % most
        };
        let mut less = 0;
        for round in 0..400 {
            let n = 1 + next(40) as usize;
            let heaps_n = if round % 3 == 0 { 3 } else { 1 };
            let items: Vec<(u64, u64, usize, usize)> = (0..n)
                .map(|i| {
                    let alignment = if next(4) == 0 { 4 * m } else { m };
                    ((1 + next(64)) * m, alignment, next(heaps_n as u64) as usize, 0x1000 * (i + 1))
                })
                .collect();
            let mut shares = vec![vec![false; n]; n];
            let odds = 2 + next(6);
            for a in 0..n {
                for b in 0..a {
                    let share = next(odds) == 0;
                    shares[a][b] = share;
                    shares[b][a] = share;
                }
            }
            let (alone_offsets, alone_placed, alone) = pack_alias_heaps(&items, &shares, heaps_n, false);
            check(&items, &shares, &alone_offsets, &alone_placed);
            assert_eq!(bytes(&items, &alone_placed), alone);
            let (offsets, placed, largest_first) = pack_alias_heaps(&items, &shares, heaps_n, true);
            check(&items, &shares, &offsets, &placed);
            assert_eq!(largest_first, alone, "the bytes of largest first alone, either way");
            let kept = bytes(&items, &placed);
            assert!(kept <= alone, "round {round}: {kept} bytes kept, {alone} largest first alone");
            if kept == alone {
                assert_eq!(offsets, alone_offsets, "a tie keeps largest first");
            }
            less += usize::from(kept < alone);
        }
        assert!(less > 0, "no pool of 400 was placed in less than largest first alone");
    }

    #[test]
    fn nothing_and_a_single_member_are_placed_at_the_start() {
        let m = PAGE as u64;
        let (offsets, placed, bytes) = pack_alias_heaps(&[], &[], 1, true);
        assert!(offsets.is_empty() && placed[0].is_empty());
        assert_eq!(bytes, m);
        let (offsets, placed, bytes) = pack_alias_heaps(&[(3 * m, m, 0, 0x1000)], &[vec![false]], 3, true);
        assert_eq!(offsets, [0]);
        assert_eq!(placed[0], [(0, 3 * m, 0)]);
        assert_eq!(bytes, 3 * m + 2 * m);
    }
}