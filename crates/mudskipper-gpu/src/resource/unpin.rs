//! Old host copies that only descriptor slots keep (`MUD_UNPIN_OLD_COPIES`: on
//! by default since 2026-12-10; `0`: off).
//!
//! A slot keeps the host resource it views (`descriptor::host::HostHeap`'s
//! `kept`): shaders index heaps directly, and a freed resource read through a
//! slot is a page fault. A host copy replaced by another (moved into a fuller
//! block by the repacking, made again with other levels) or of a texture the
//! title released stays alive while any slot still names it, and with it its
//! piece of a block of textures. The texture pass makes a slot show the new
//! copy only when it reaches the slot: one nothing draws through holds the
//! old copy for good. In the run of 2026-12-10 (M6) 97 of 102 blocks under
//! half full stayed for such bytes, and the blocks held 3.2 GB of holes.
//!
//! Here the old copies are noted ([`noted`]) and, once noted for
//! [`AFTER_MS`], a pass over the heap's slots ([`pass`], a part each second,
//! `descriptor::host::HostHeap::unpin_old`) makes a slot that still names one
//! show the texture's current copy where it has one (no gray), makes it due
//! for the texture pass where it has none, and makes it null only where the
//! title released the texture. A copy is forgotten here when its resource
//! goes (a notifier the resource holds, [`Gone`]): an address noted is never
//! taken for a new resource made at it.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// A copy replaced by another of the same texture.
pub(crate) const REPLACED: u8 = 1;
/// A copy of a texture the title released.
pub(crate) const RELEASED: u8 = 2;
/// Set beside [`REPLACED`] or [`RELEASED`] in what [`due`] hands over: the
/// copy lies in a block of textures under half full now, one only such old
/// copies may keep from going back to the system (`MUD_POOL_REPACK`'s "bytes
/// no copy it looks at holds"). With [`catch_up`] such copies come due
/// after [`SPARSE_AFTER_MS`], not [`AFTER_MS`]. (The descriptor side masks
/// it off, `why & 0x7f`.)
pub(crate) const SPARSE: u8 = 0x80;

/// How long a copy is noted before its slots are looked at: the texture pass
/// may reach them first.
const AFTER_MS: u64 = 5_000;

/// [`AFTER_MS`] for a copy in a block under half full ([`SPARSE`]): in the
/// user's drive 3 of 2026-12-11 (play-1797003031, traffic) 107 of 108 such
/// blocks stayed for bytes only old copies kept, 3.3 GB of holes about them,
/// with 4,000 to 5,000 old copies waiting at a time.
const SPARSE_AFTER_MS: u64 = 1_000;

/// `MUD_UNPIN_CATCHUP` (on by default since 2026-12-11; `0`: off; `MUD_AB`
/// can pick it in every build), for both sides: here the copies in blocks
/// under half full come due after [`SPARSE_AFTER_MS`] (without it, after
/// [`AFTER_MS`] as the rest), and the descriptor side
/// (`descriptor::host`'s `unpin_catchup`) walks a quarter of the heap a look
/// while [`SPARSE`] copies wait.
///
/// Why on: in the user's drive A of 2026-12-11 (play-1797010810, RT on,
/// traffic, the card at 95 % of a budget of 20 GB) the phase without it at
/// the end left 3,285 old copies (384 MB) in blocks under half full, and 85
/// of 97 such blocks could not be emptied; the only blocks given back in
/// numbers (72, 2.3 GB in 20 s) came with it and the holes' rule on. In the
/// walk N5 (play-1797007531) the old copies in such blocks were 0 MB with it
/// against up to 17 MB, with no cost seen.
pub(crate) fn catch_up() -> bool {
    crate::toggled!("MUD_UNPIN_CATCHUP")
}

/// Whether old copies are unpinned (`MUD_UNPIN_OLD_COPIES`; on by default;
/// `0`: off). Measured 2026-12-10 (release, RT off, standing still, 150 s),
/// M7 against M6: holes in the blocks of textures 926 MB against 3,183;
/// 10,009 old copies noted and 9,935 gone, 9 slots made to show the current
/// copy; 47.7 fps.
/// In the user's Test 7 (a drive, host ray tracing on, play-1796885402) with
/// the rest of the memory set: the frame rate's median 36.8 against Test 6's
/// 32.3, 76 hitch lines against 548; the user: "texture detail looked nice,
/// black objects and road segments were heavily reduced".
pub(crate) fn on() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("MUD_UNPIN_OLD_COPIES") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_UNPIN_OLD_COPIES").is_none_or(|v| v != "0"))
}

/// An old copy noted ([`OLD`]).
#[derive(Clone, Copy)]
struct Old {
    /// [`REPLACED`] or [`RELEASED`].
    why: u8,
    /// When noted (ms).
    at: u64,
    /// Its bytes.
    bytes: u64,
    /// The block of textures it lies in (none: memory of its own).
    block: Option<usize>,
}

/// The old copies by their resource's address as a COM object.
static OLD: LazyLock<Mutex<HashMap<usize, Old>>> = LazyLock::new(Default::default);

/// Since the start: copies noted, forgotten as their resource went; slots
/// remade with the current copy, made due, made null; slots of other kinds
/// left as they are.
pub(crate) static COUNTS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

fn old() -> std::sync::MutexGuard<'static, HashMap<usize, Old>> {
    OLD.lock().unwrap_or_else(|e| e.into_inner())
}

/// Host copy `copy` is no title texture's current copy any more (`why`:
/// [`REPLACED`], [`RELEASED`]).
pub(crate) fn noted(copy: &super::HostTexture, why: u8) {
    if !on() {
        return;
    }
    let texture: &ID3D12Resource = &copy.texture;
    let at = texture.as_raw() as usize;
    let block = crate::pool::block_of(texture);
    {
        let mut old = old();
        if let Some(entry) = old.get_mut(&at) {
            entry.why = entry.why.max(why);
            return;
        }
        old.insert(at, Old { why, at: crate::host::now_ms(), bytes: copy.bytes, block });
    }
    COUNTS[0].fetch_add(1, Relaxed);
    // Forgotten when the resource goes.
    let object = Box::into_raw(Box::new(Gone { methods: &GONE.0, references: AtomicU32::new(1), texture: at }));
    // SAFETY: a COM object of ours (query, add, release); the resource holds a
    // reference until it goes, and ours is let go after.
    unsafe {
        let unknown = IUnknown::from_raw(object.cast());
        if texture.SetPrivateDataInterface(&KEY, &unknown).is_err() {
            old().remove(&at);
        }
    }
}

/// The copies noted at least [`AFTER_MS`] ago, or with [`catch_up`]
/// [`SPARSE_AFTER_MS`] for those in a block under half full now; and why,
/// with [`SPARSE`] set for those.
fn due() -> HashMap<usize, u8> {
    let now = crate::host::now_ms();
    let sparse = sparse_blocks();
    due_of(&old(), now, catch_up(), sparse)
}

/// Which blocks of textures are under half full now, by block number.
fn sparse_blocks() -> impl Fn(usize) -> bool {
    let live = crate::pool::live_by_block();
    let half = crate::pool::block_bytes() / 2;
    move |b| live.get(b).is_some_and(|&l| l > 0 && l < half)
}

/// [`due`] of `old` at `now`, `sparse` telling a block under half full;
/// `quick`: [`catch_up`].
fn due_of(old: &HashMap<usize, Old>, now: u64, quick: bool, sparse: impl Fn(usize) -> bool) -> HashMap<usize, u8> {
    old.iter()
        .filter_map(|(&k, v)| {
            let flag = if v.block.is_some_and(&sparse) { SPARSE } else { 0 };
            let after = if quick && flag != 0 { SPARSE_AFTER_MS } else { AFTER_MS };
            (now >= v.at + after).then_some((k, v.why | flag))
        })
        .collect()
}

/// Once a second (`crate::resource::let_go_idle`): a part of the heap's
/// slots looked at for the old copies they keep.
pub(crate) fn pass() {
    if !on() {
        return;
    }
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    let last = LAST.load(Relaxed);
    if now < last + 1_000 || LAST.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let old = due();
    if old.is_empty() {
        return;
    }
    let frame = crate::frame::current();
    if let Some([_, remade, due, nulled, other]) = crate::descriptor::with_view_heap(|h| h.unpin_old(&old, frame)) {
        COUNTS[2].fetch_add(remade, Relaxed);
        COUNTS[3].fetch_add(due, Relaxed);
        COUNTS[4].fetch_add(nulled, Relaxed);
        COUNTS[5].fetch_add(other, Relaxed);
    }
}

/// How long a texture's current copy is kept from the sweep for an old copy
/// of it that slots still keep ([`waits_for_slots`]): this pass's longest
/// way round (5 s noted, then a sixteenth of the heap a second) with room.
pub(crate) const SUCCESSOR_KEPT_MS: u64 = 30_000;

/// Since the start: copies the sweep kept by [`waits_for_slots`], and their
/// bytes.
pub(crate) static SUCCESSORS_KEPT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Whether `copy`, a texture's old copy that is alive still, waits for this
/// pass to make its slots show the texture's current copy (noted less than
/// [`SUCCESSOR_KEPT_MS`] ago): the sweep keeps that current copy until then
/// (`crate::resource::let_go_idle`, 2026-12-13).
///
/// Why: a copy the repacking moved on the card (`MUD_REPACK_COPY`) is put in
/// use with no slot naming it yet, while the old one's slots keep that one
/// alive. The texture was unused for 2 s at least (the moves take only
/// such), so the sweep found the new copy idle and held by nothing, and let
/// it go at once (in the emergency tier of `MUD_VRAM_TIERS`, 2 s idle); with
/// no current copy left this pass could only make the old one's slots due
/// for the texture pass, which never reaches a slot nothing draws through:
/// the old copy kept its block under half full for good. In the standing run
/// play-1797181394 (`MUD_POOL_HOLES=1`) 4,334 moves were put in use, 2,163
/// slots were made to show a current copy, and 1,720 old copies (28 MB) lay
/// in blocks under half full for the last minute, made due about a thousand
/// times a second: 51 of 54 such blocks could not be emptied for "bytes no
/// copy it looks at holds", 37 of them held no copy the sweep sees, 1.2 GB of
/// holes, and no block was given back.
pub(crate) fn waits_for_slots(copy: &ID3D12Resource) -> bool {
    if !on() {
        return false;
    }
    let noted = old().get(&(copy.as_raw() as usize)).map(|o| o.at);
    waits_of(noted, crate::host::now_ms())
}

/// [`waits_for_slots`] for an old copy noted at `noted` (ms; `None`: not
/// noted), at `now`. Pure.
fn waits_of(noted: Option<u64>, now: u64) -> bool {
    noted.is_some_and(|at| now < at.saturating_add(SUCCESSOR_KEPT_MS))
}

/// The old copies noted now that lie in blocks of textures under half full,
/// and their bytes (the holes' line, `crate::pool::holes_tick`).
pub(crate) fn in_sparse_blocks() -> [u64; 2] {
    if !on() {
        return [0; 2];
    }
    let sparse = sparse_blocks();
    let [_, _, n, bytes] = held_now(&old(), sparse);
    [n, bytes]
}

/// For the line of the card's memory by owner (`crate::vram`).
pub(crate) fn line() -> String {
    let c: [u64; 6] = std::array::from_fn(|i| COUNTS[i].load(Relaxed));
    let sparse = sparse_blocks();
    let [n, bytes, in_sparse, sparse_bytes] = held_now(&old(), sparse);
    let mb = |b: u64| b >> 20;
    format!(
        "; old copies only slots keep (MUD_UNPIN_OLD_COPIES {}): {} noted now ({} MB; {} of them {} MB in blocks of textures \
         under half full, due after {} s, the rest after {} s), since the start {} noted and {} gone, slots made \
         to show the current copy {}, made due {}, made null (the title released the texture) {}, of other kinds left {}",
        if on() { "on" } else { "off" },
        n,
        mb(bytes),
        in_sparse,
        mb(sparse_bytes),
        (if catch_up() { SPARSE_AFTER_MS } else { AFTER_MS }) / 1000,
        AFTER_MS / 1000,
        c[0],
        c[1],
        c[2],
        c[3],
        c[4],
        c[5],
    )
}

/// The old copies noted now in `old`: how many, their bytes; of them those
/// in a block `sparse` tells under half full, and their bytes.
fn held_now(old: &HashMap<usize, Old>, sparse: impl Fn(usize) -> bool) -> [u64; 4] {
    old.values().fold([0; 4], |[n, b, sn, sb], v| {
        let s = v.block.is_some_and(&sparse);
        [n + 1, b + v.bytes, sn + u64::from(s), sb + if s { v.bytes } else { 0 }]
    })
}

/// The private data key of [`Gone`].
const KEY: GUID = GUID::from_u128(0x2b9d_51f4_7c6e_4a83_b0d1_4e8f_93a2_6c15);

/// Held by an old copy's resource: its last release forgets the copy.
#[repr(C)]
struct Gone {
    methods: &'static [*const (); 3],
    references: AtomicU32,
    texture: usize,
}

struct Methods([*const (); 3]);
// SAFETY: function addresses only.
unsafe impl Sync for Methods {}

static GONE: Methods = Methods([query as *const (), add_ref as *const (), release as *const ()]);

unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: COM's arguments.
    unsafe {
        if out.is_null() {
            return HRESULT(0x8000_4003_u32 as i32);
        }
        if iid.as_ref().is_some_and(|iid| *iid == IUnknown::IID) {
            add_ref(this);
            *out = this;
            return HRESULT(0);
        }
        *out = std::ptr::null_mut();
    }
    HRESULT(0x8000_4002_u32 as i32)
}

unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
    // SAFETY: one of ours, alive while a reference to it is.
    unsafe { (*this.cast::<Gone>()).references.fetch_add(1, Relaxed) + 1 }
}

unsafe extern "system" fn release(this: *mut c_void) -> u32 {
    // SAFETY: as above; the last reference frees the box it was made as.
    unsafe {
        let left = (*this.cast::<Gone>()).references.fetch_sub(1, std::sync::atomic::Ordering::AcqRel) - 1;
        if left == 0 {
            let gone = Box::from_raw(this.cast::<Gone>());
            if old().remove(&gone.texture).is_some() {
                COUNTS[1].fetch_add(1, Relaxed);
            }
        }
        left
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A copy in a block under half full has [`SPARSE`] set, and with
    /// [`catch_up`] comes due after a second; one elsewhere, or of memory of
    /// its own, after five without it; and the line's counts tell the two
    /// apart.
    #[test]
    fn old_copies_in_sparse_blocks_come_due_first() {
        let old: HashMap<usize, Old> = [
            (1, Old { why: REPLACED, at: 0, bytes: 3 << 20, block: Some(7) }),
            (2, Old { why: RELEASED, at: 0, bytes: 5 << 20, block: Some(8) }),
            (3, Old { why: REPLACED, at: 0, bytes: 1 << 20, block: None }),
        ]
        .into();
        let sparse = |b: usize| b == 7;
        assert!(due_of(&old, 2_000, false, sparse).is_empty(), "without the catch-up, five seconds for all");
        assert_eq!(due_of(&old, 5_000, false, sparse).get(&1), Some(&(REPLACED | SPARSE)));
        let at_two = due_of(&old, 2_000, true, sparse);
        assert_eq!(at_two.len(), 1);
        assert_eq!(at_two.get(&1), Some(&(REPLACED | SPARSE)));
        assert_eq!(at_two[&1] & 0x7f, REPLACED, "the descriptor side masks the flag off");
        let at_five = due_of(&old, 5_000, true, sparse);
        assert_eq!(at_five.len(), 3);
        assert_eq!(at_five.get(&2), Some(&RELEASED));
        assert_eq!(at_five.get(&3), Some(&REPLACED));
        assert_eq!(held_now(&old, sparse), [3, 9 << 20, 1, 3 << 20]);
    }

    /// 2026-12-13: a texture's current copy is kept from the sweep while an
    /// old copy of it noted here waits for its slots, for at most
    /// [`SUCCESSOR_KEPT_MS`]; one not noted keeps nothing.
    #[test]
    fn a_new_copy_waits_for_its_old_ones_slots_a_while() {
        assert!(!waits_of(None, 1_000), "not noted: the sweep goes by its own rules");
        assert!(waits_of(Some(1_000), 1_000));
        assert!(waits_of(Some(1_000), 1_000 + SUCCESSOR_KEPT_MS - 1));
        assert!(!waits_of(Some(1_000), 1_000 + SUCCESSOR_KEPT_MS), "not for good: a slot kept on purpose holds it");
    }
}
