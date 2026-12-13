//! Mip streaming's functions that name memory, replaced whole, with the
//! layer's allocator in the pager's place (`MUD_PAGER`, on by default;
//! placed with the pager's entry points by `crate::pager`, all or none; with
//! without `MUD_PAGER=1`, nothing here runs).
//!
//! Ported from larp (the larp tree beside Mudskipper, `nvidia/larp`,
//! `apps/larp/src/mips.rs`, GPL-3.0-or-later): its transcriptions of the six
//! functions, branch for branch from the title's decompilation and
//! disassembly, with only the lines that named memory changed. The title
//! kept the address of a range of its pager's window where a texture's
//! levels lived (the texture's memory field +0x18, a job entry's +8), read
//! the levels into it, mapped and unmapped its pages and gave it back. In
//! larp the range is a handle that is no memory (its levels live on the
//! card); here it is a range of the allocator's arena
//! (`mudskipper_hle::pager::mip_hand_out`), real memory, and the title's own
//! view writers, address getter and readers serve it as on the console.
//! So the other nine of larp's mip replacements are not needed.
//!
//! What the arena does where the title mapped and unmapped:
//! - a whole set's range is committed when it is handed out (its read comes
//!   at once); an in-place range page by page, before each read into it
//!   (where the title mapped the new levels' pages, pager op 2);
//! - a drop in place keeps the dropped levels' pages until the range goes
//!   back (the title unmapped them, op 5): the RAM test watches the line's
//!   "arena committed" for it;
//! - a range goes back whole; one a DirectStorage read still writes rests
//!   until the read lands.
//!
//! The handle is the range's start, with nothing added: the title's reads
//! go to it plus the level's offset, the texture is made at it, and every
//! lookup takes the range that holds an address (one the title rounded or
//! offset still finds its range). The pool's count is the title's, with
//! larp's one difference: a small range (a rounded size that is not a
//! multiple of 64 KiB) is counted at its size where the console counted the
//! bucket blocks it lay in.
//!
//! Notation: `cur` the levels an entry holds now (qword 0 bits 0-2), `w` the
//! levels it wants (bits 61-63), `n` the class's count of levels that reload
//! whole (class dword +4 bits 24-26), `E` the class's level entries (dword +4
//! bits 0-2, one more when the class key is 0x10000000 or above); a count of
//! `k` levels starts at entry `E - k`. Branch labels are the title's addresses.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};

use mudskipper_game::hooks::Function;
use mudskipper_hle::pager;

/// The table of the build and where the image is.
struct At {
    m: &'static mudskipper_game::mips::Mips,
    base: usize,
}

static AT: OnceLock<At> = OnceLock::new();

fn at() -> &'static At {
    AT.get().expect("set before the replacements are placed")
}

/// The table of the build and the image's base, for the replacements; call
/// before they are placed.
pub fn set(m: &'static mudskipper_game::mips::Mips, base: usize) {
    let _ = AT.set(At { m, base });
}

/// The six replacements: the title's function and the one in its place.
pub fn replacements(m: &'static mudskipper_game::mips::Mips) -> [(&'static str, &'static Function, usize); 6] {
    [
        ("tex_mip_residency_update_q", &m.residency_update, residency_update as *const () as usize),
        ("tex_mip_release_levels_q", &m.release_levels, release_levels as *const () as usize),
        ("tex_mip_release_ready_q", &m.release_ready, release_ready as *const () as usize),
        ("tex_mip_drop_ready_q", &m.drop_ready, drop_ready as *const () as usize),
        ("tex_mip_swap_in_levels", &m.swap_in, swap_in as *const () as usize),
        ("tex_mip_slot_free_memory_q", &m.slot_free_memory, slot_free_memory as *const () as usize),
    ]
}

/// The job entry's texinfo bits.
const TEXINFO: u64 = 0x1FFF_FFFF_FFFF_FFF8;

/// A value of `T` at `at` (title memory, any alignment).
///
/// # Safety
/// `at` is readable for `T`.
unsafe fn get<T: Copy>(at: usize) -> T {
    unsafe { (at as *const T).read_unaligned() }
}

/// # Safety
/// `at` is writable for `T`.
unsafe fn put<T>(at: usize, value: T) {
    unsafe { (at as *mut T).write_unaligned(value) }
}

/// A block handed to title code by address, as the title's own stack
/// blocks: 16-byte aligned, zeroed.
#[repr(C, align(16))]
struct Block<const N: usize>([u8; N]);

impl<const N: usize> Block<N> {
    fn new() -> Self {
        Self([0; N])
    }
    fn at(&self) -> usize {
        self.0.as_ptr() as usize
    }
    fn u64(&mut self, offset: usize, value: u64) {
        self.0[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }
}

/// The title's calls. Every argument goes as a full register or stack slot.
impl At {
    fn f(&self, rva: usize) -> usize {
        self.base + rva
    }
    fn g(&self, rva: usize) -> usize {
        self.base + rva
    }
    /// # Safety
    /// `rva` is a title function of no argument.
    unsafe fn call0(&self, rva: usize) -> u64 {
        // SAFETY: by the caller.
        let f: extern "system" fn() -> u64 = unsafe { std::mem::transmute(self.f(rva)) };
        f()
    }
    /// # Safety
    /// `rva` is a title function of these arguments.
    unsafe fn call1(&self, rva: usize, a: u64) -> u64 {
        // SAFETY: by the caller.
        let f: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(self.f(rva)) };
        f(a)
    }
    /// # Safety
    /// As [`At::call1`].
    unsafe fn call2(&self, rva: usize, a: u64, b: u64) -> u64 {
        // SAFETY: by the caller.
        let f: extern "system" fn(u64, u64) -> u64 = unsafe { std::mem::transmute(self.f(rva)) };
        f(a, b)
    }
    /// # Safety
    /// As [`At::call1`].
    unsafe fn call3(&self, rva: usize, a: u64, b: u64, c: u64) -> u64 {
        // SAFETY: by the caller.
        let f: extern "system" fn(u64, u64, u64) -> u64 = unsafe { std::mem::transmute(self.f(rva)) };
        f(a, b, c)
    }

    fn pool_release(&self, bytes: u64) {
        // SAFETY: `xmem_stream_pool_release(bytes)`.
        unsafe { self.call1(self.m.calls.pool_release, bytes) };
    }
    fn round_size(&self, bytes: u32) -> u32 {
        // SAFETY: `xmem_mip_round_alloc_size(bytes) -> bytes`.
        unsafe { self.call1(self.m.calls.round_size, u64::from(bytes)) as u32 }
    }
    fn name_hash(&self, texinfo: usize) -> u64 {
        // SAFETY: `tex_mip_texinfo_name_hash(texinfo)`.
        unsafe { self.call1(self.m.calls.name_hash, texinfo as u64) }
    }
    /// `xmem_stream_read_to_address_q` of level entry `entry` (from `extra`
    /// bytes into it) of the texinfo's file into `destination`.
    fn read(&self, texinfo: usize, entry: u32, extra: u32, destination: u64, size: u32) {
        let c = &self.m.calls;
        // SAFETY: the title's texinfo; `tex_mip_file_offset_q(texinfo, entry)`,
        // `tex_mip_file_object_q(file index)` (byte +4), then the read of
        // (file, offset, destination, destination offset, size).
        unsafe {
            let offset = self.call2(c.file_offset, texinfo as u64, u64::from(entry)).wrapping_add(u64::from(extra));
            let file = self.call1(c.file_object, u64::from(get::<u8>(texinfo + 4)));
            let f: extern "system" fn(u64, u64, u64, u64, u64) -> u64 = std::mem::transmute(self.f(c.read));
            f(file, offset, destination, 0, u64::from(size));
        }
    }
    /// [`At::read`] of level entry `entry` (from `extra` bytes into it) into
    /// `handle`'s range at `offset`, `size` bytes, its pages committed first
    /// (where the title mapped them). A read whose pages cannot be committed
    /// is not made (said by the allocator, counted on its line): the level
    /// stays as it was, as larp's reads the layer answered.
    fn read_for(&self, handle: u64, texinfo: usize, entry: u32, extra: u32, offset: u32, size: u32) {
        if pager::mip_commit(handle, u64::from(offset), u64::from(size)) {
            self.read(texinfo, entry, extra, handle.wrapping_add(u64::from(offset)), size);
        } else {
            warn(Warn::NotCommitted, || format!("a read into {handle:#x}+{offset:#x} ({size:#x} bytes) not made: its pages are not committed"));
        }
    }
    fn take_storage(&self, texture: u64, from: u64) {
        // SAFETY: `tex_take_storage_or_release_deferred_q(texture, from)`.
        unsafe { self.call2(self.m.calls.take_storage, texture, from) };
    }
    fn release_ref(&self, texture: u64) {
        // SAFETY: `tex_release_ref(texture)`.
        unsafe { self.call1(self.m.calls.release_ref, texture) };
    }
    fn set_min_mip(&self, texture: u64, first: u32) {
        // SAFETY: `desc_texture_srv_set_min_mip(texture, 2, first)`.
        unsafe { self.call3(self.m.calls.set_min_mip, texture, 2, u64::from(first)) };
    }
    fn slot_set_min_mip(&self, texinfo: usize, first: u32) {
        // SAFETY: `tex_mip_slot_srv_set_min_mip(slot index, first)`.
        unsafe { self.call2(self.m.calls.slot_set_min_mip, u64::from(get::<u16>(texinfo + 6)), u64::from(first)) };
    }
    /// `tex_create_thunk(owner, desc, cpu 1, mapping 2, placement, bind 8,
    /// gpu 0, clear, packed 0, existing 0)`, placed at `address` with a view
    /// of `view_size` bytes, as both mip sites build it.
    fn create_texture(&self, owner: u64, class: Class, address: u64, view_size: u64) -> u64 {
        let mut placement = Block::<48>::new();
        placement.u64(0x10, address);
        placement.u64(0x18, view_size);
        let clear = Block::<16>::new();
        // SAFETY: the title's function of ten arguments; the blocks live
        // through the call.
        unsafe {
            let f: extern "system" fn(u64, u64, u64, u64, u64, u64, u64, u64, u64, u64) -> u64 =
                std::mem::transmute(self.f(self.m.calls.create_texture));
            f(owner, class.desc() as u64, 1, 2, placement.at() as u64, 8, 0, clear.at() as u64, 0, 0)
        }
    }
    fn class(&self, texinfo: usize) -> Class {
        // SAFETY: the title's texinfo.
        let key = unsafe { get::<u32>(texinfo) };
        Class(self.g(self.m.globals.classes) + 56 * (key as usize & 0xFFF))
    }
    fn slot(&self, texinfo: usize) -> Slot {
        // SAFETY: the title's slot array (a pointer to it) and texinfo.
        unsafe { Slot(get::<usize>(self.g(self.m.globals.slots)) + 16 * usize::from(get::<u16>(texinfo + 6))) }
    }
}

/// A class table entry (56 bytes).
#[derive(Clone, Copy)]
struct Class(usize);

impl Class {
    fn word(self, offset: usize) -> u16 {
        // SAFETY: inside the title's class entry.
        unsafe { get(self.0 + offset) }
    }
    fn key(self) -> u32 {
        // SAFETY: as above.
        unsafe { get(self.0) }
    }
    fn d1(self) -> u32 {
        // SAFETY: as above.
        unsafe { get(self.0 + 4) }
    }
    fn n(self) -> u32 {
        n_of(self.d1())
    }
    /// Description flag 0x8000000: the view of a whole swap moves at the
    /// release, not at the swap-in.
    fn late_view(self) -> bool {
        self.d1() & 0x800_0000 != 0
    }
    /// `E`: the class's level entries.
    fn entries(self) -> u32 {
        entries_of(self.key(), self.d1())
    }
    /// The entry where a count of `k` levels starts.
    fn first(self, k: u32) -> u32 {
        self.entries().wrapping_sub(k)
    }
    /// The level entry's offset and pages in the full layout (4 KiB units).
    fn offset(self, entry: u32) -> u16 {
        self.word(24 + 2 * entry as usize)
    }
    fn pages(self, entry: u32) -> u16 {
        self.word(32 + 2 * entry as usize)
    }
    fn slices(self) -> u16 {
        self.word(40)
    }
    fn stride(self) -> u16 {
        self.word(42)
    }
    /// The full texture's bytes (+44) and the in-place base (+48).
    fn size(self) -> u32 {
        // SAFETY: inside the class entry.
        unsafe { get(self.0 + 44) }
    }
    fn base(self) -> u16 {
        self.word(48)
    }
    fn desc(self) -> usize {
        self.0 + 8
    }
}

/// `n`: a class's count of levels that reload whole (dword +4 bits 24-26).
fn n_of(d1: u32) -> u32 {
    (d1 >> 24) & 7
}

/// `E`: a class's level entries (dword +4 bits 0-2, one more when the key is
/// 0x10000000 or above).
fn entries_of(key: u32, d1: u32) -> u32 {
    (d1 & 7) + u32::from(key >= 0x1000_0000)
}

/// A mip slot (16 bytes): +0 the texture, +8 a dword, +11 the loads
/// pending, +12 the levels requested, +14 the levels resident.
#[derive(Clone, Copy)]
struct Slot(usize);

impl Slot {
    fn texture(self) -> u64 {
        // SAFETY: the title's slot.
        unsafe { get(self.0) }
    }
    fn set_texture(self, texture: u64) {
        // SAFETY: as above.
        unsafe { put(self.0, texture) }
    }
    fn dword8(self) -> u32 {
        // SAFETY: as above.
        unsafe { get(self.0 + 8) }
    }
    fn pending(self) -> &'static AtomicU8 {
        // SAFETY: the title's byte, which it changes with locked
        // instructions.
        unsafe { &*((self.0 + 11) as *const AtomicU8) }
    }
    fn requested(self) -> u8 {
        // SAFETY: as above.
        unsafe { get(self.0 + 12) }
    }
    fn set_requested(self, levels: u32) {
        // SAFETY: as above.
        unsafe { put(self.0 + 12, levels as u8) }
    }
    fn resident(self) -> u8 {
        // SAFETY: as above.
        unsafe { get(self.0 + 14) }
    }
    fn set_resident(self, levels: u32) {
        // SAFETY: as above.
        unsafe { put(self.0 + 14, levels as u8) }
    }
    /// The first level the view shows: of min(requested, resident) levels,
    /// 15 (the coarsest only) for none.
    fn shown(self, class: Class) -> u32 {
        let levels = self.requested().min(self.resident());
        if levels != 0 { class.first(u32::from(levels)) } else { 15 }
    }
}

/// A job entry (16 bytes): the levels and the texinfo, then the memory.
#[derive(Clone, Copy)]
struct Entry(usize);

impl Entry {
    fn levels(self) -> u64 {
        // SAFETY: the title's job entry.
        unsafe { get(self.0) }
    }
    fn texinfo(self) -> usize {
        (self.levels() & TEXINFO) as usize
    }
    fn cur(self) -> u32 {
        cur_of(self.levels())
    }
    fn wanted(self) -> u32 {
        wanted_of(self.levels())
    }
    fn memory(self) -> u64 {
        // SAFETY: as above.
        unsafe { get(self.0 + 8) }
    }
    fn set_memory(self, memory: u64) {
        // SAFETY: as above.
        unsafe { put(self.0 + 8, memory) }
    }
}

/// `cur` and `w` of an entry's levels qword.
fn cur_of(levels: u64) -> u32 {
    (levels & 7) as u32
}

fn wanted_of(levels: u64) -> u32 {
    (levels >> 61) as u32
}

/// A texture's memory field.
fn memory(texture: u64) -> u64 {
    // SAFETY: the title's texture.
    unsafe { get(texture as usize + 0x18) }
}

fn set_memory(texture: u64, value: u64) {
    // SAFETY: the title's texture.
    unsafe { put(texture as usize + 0x18, value) }
}

/// What a premise of these replacements that turns out wrong looks like;
/// each said once (a release build prints them).
#[derive(Clone, Copy)]
enum Warn {
    /// A value the title gives back, or asks about, as a range is not one.
    NotHandle,
    /// A small range given back with no size counted for it, or at another
    /// size than it was counted at.
    SmallCount,
    /// A read whose pages could not be committed.
    NotCommitted,
}

static WARNED: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];

fn warn(kind: Warn, what: impl FnOnce() -> String) {
    if !WARNED[kind as usize].swap(true, Ordering::Relaxed) {
        tracing::warn!("pager mips (MUD_PAGER): {}", what());
    }
}

/// A branch of the title's function that is not transcribed (each named
/// where it stands): one its callers cannot reach, or one where the title
/// itself stops at a breakpoint. Said, then the process stops.
fn unreached(address: u64, what: &str) -> ! {
    tracing::error!("pager mips (MUD_PAGER): the title's branch at {address:#x} was reached ({what}), which is not transcribed; stopping");
    std::process::abort()
}

/// The size each small whole range was counted at.
static SMALL: LazyLock<Mutex<HashMap<u64, u32>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// The title's test at a release: a rounded size that is not a multiple
/// of 64 KiB is a small range (`(u16)size != 0`).
fn small(size: u32) -> bool {
    size as u16 != 0
}

/// Whether `handle` is in a live mip range.
fn is_handle(handle: u64) -> bool {
    pager::mip_range(handle).is_some()
}

/// What a range is for: a level set read whole into a range of its own (the
/// title's fresh range, committed at once), or a texture's in-place memory
/// (every level at its place in the full layout; committed as read).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Whole,
    InPlace,
}

/// A range of `size` bytes asked for: its start. The arena is twice the
/// title's window, which the title's own budget keeps its ranges within;
/// one with no room for it is a broken premise the title has no way out of
/// (its texture would be made at no memory): said, then the process stops.
fn hand_out(kind: Kind, size: u32) -> u64 {
    match pager::mip_hand_out(u64::from(size), kind == Kind::Whole) {
        Some(at) => at,
        None => {
            let what = format!("a mip range of {size:#x} bytes has no room in the arena; stopping");
            println!("pager: {what} (MUD_PAGER)");
            tracing::error!("pager mips (MUD_PAGER): {what}");
            std::process::abort()
        }
    }
}

/// A whole range of `size` (rounded) bytes, counted: a small one at its
/// size into `counter`.
fn hand_out_whole(size: u32, counter: &mut i32) -> u64 {
    let handle = hand_out(Kind::Whole, size);
    if small(size) {
        SMALL.lock().unwrap_or_else(|e| e.into_inner()).insert(handle, size);
        *counter = counter.wrapping_add(size as i32);
    }
    handle
}

/// Releases `handle`, a whole range the title gives back at `size`
/// (rounded) bytes: the bytes it was counted at if it is small, None if
/// not.
fn release_whole(handle: u64, size: u32) -> Option<u32> {
    if !is_handle(handle) {
        warn(Warn::NotHandle, || format!("a whole range given back is no mip range ({handle:#x})"));
        return None;
    }
    let counted = SMALL.lock().unwrap_or_else(|e| e.into_inner()).remove(&handle);
    pager::mip_release(handle);
    match counted {
        Some(bytes) if bytes != size => {
            warn(Warn::SmallCount, || format!("a small range given back at {size:#x} bytes was counted at {bytes:#x}"));
            Some(bytes)
        }
        Some(bytes) => Some(bytes),
        None if small(size) => {
            warn(Warn::SmallCount, || format!("a small range given back at {size:#x} bytes was not counted"));
            Some(size)
        }
        None => None,
    }
}

/// Releases an in-place range.
fn release_in_place(handle: u64) {
    if !is_handle(handle) {
        warn(Warn::NotHandle, || format!("an in-place range given back is no mip range ({handle:#x})"));
        return;
    }
    pager::mip_release(handle);
}

/// The in-place range `handle` holds the levels from some entry on now: its
/// pages are committed as its reads come, and a drop keeps them until the
/// range goes back, so only the range itself is checked.
fn levels_changed(handle: u64) {
    if !is_handle(handle) {
        warn(Warn::NotHandle, || format!("an in-place texture's memory is no mip range ({handle:#x})"));
    }
}

/// In place of `tex_mip_residency_update_q(job) -> issued seq` 0x140122CE0,
/// with `tex_mip_drop_levels_q`, `tex_mip_commit_levels_q` and
/// `tex_mip_create_texture_fresh_range_q`, which only it calls: the job's
/// drops, then its loads, then the count and the job moved to the reading
/// list, stamped with the reader's issued sequence.
extern "system" fn residency_update(job: u64) -> u64 {
    let t = at();
    let job = job as usize;
    let mut counter: i32 = 0;
    // SAFETY: the title's job, its ring and entries, its lists; under the
    // title's lock.
    unsafe {
        let (read_at, write_at) = (get::<u32>(job + 0x68), get::<u32>(job + 0x6C));
        if write_at != read_at {
            let ring = get::<usize>(job + 0x60);
            let (capacity, entries) = (get::<u32>(ring + 0x10), get::<usize>(ring));
            let mut i = read_at;
            loop {
                let entry = Entry(entries + 16 * i as usize);
                let levels = entry.levels();
                // 0x140122D5C: drops (cur > w) to none, or of an in-place set.
                if (levels & 7) as u8 > (levels >> 61) as u8 {
                    let texinfo = entry.texinfo();
                    if levels < 1 << 61 || u64::from(t.class(texinfo).n()) < levels >> 61 {
                        drop_levels(t, texinfo, entry, &mut counter);
                    }
                }
                i += 1;
                if i == capacity {
                    i = 0;
                }
                if write_at == i {
                    break;
                }
            }
        }
        let out = get::<i32>(job + 0x7C);
        if out < 0 {
            // 0x140122DBB
            t.pool_release(out.wrapping_mul(-65536) as i64 as u64);
        }
        let mut i = get::<u32>(job + 0x68);
        let write_at = get::<u32>(job + 0x6C);
        if write_at != i {
            let ring = get::<usize>(job + 0x60);
            let (capacity, entries) = (get::<u32>(ring + 0x10), get::<usize>(ring));
            loop {
                let entry = Entry(entries + 16 * i as usize);
                let texinfo = entry.texinfo();
                let class = t.class(texinfo);
                let (cur, w, n) = (entry.cur(), entry.wanted(), class.n());
                if cur >= w {
                    // 0x140122E98: a drop to a coarser whole set (or the
                    // same): one read of the set into a new whole range.
                    if w >= 1 && n >= w {
                        let first = class.first(w);
                        let bytes = u32::from(class.pages(first)) << 12;
                        let size = t.round_size(bytes);
                        let handle = hand_out_whole(size, &mut counter);
                        entry.set_memory(handle);
                        // 0x140122F1B
                        t.read_for(handle, texinfo, first, 0, 0, bytes);
                        t.slot(texinfo).set_requested(entry.wanted());
                    }
                } else {
                    if cur == 0 {
                        let texture = if n >= w {
                            // 0x140123043: the first residency, whole.
                            let size = t.round_size(u32::from(class.pages(class.first(w))) << 12);
                            fresh_range(t, texinfo, size, class.size(), &mut counter)
                        } else {
                            // 0x140122F52: the first residency, in place.
                            // The title placed the texture at its range plus
                            // class+48; nothing is added to a range's start
                            // (larp's reading: the reads' offsets are from
                            // the memory field).
                            let hash = t.name_hash(texinfo);
                            let handle = hand_out(Kind::InPlace, class.size());
                            let view = u64::from(class.size().wrapping_sub(u32::from(class.base())));
                            // 0x140122FF3
                            t.create_texture(hash, class, handle, view)
                        };
                        if texture == 0 {
                            unreached(0x1_4012_3060, "tex_create gave no texture for a mip slot");
                        }
                        entry.set_memory(texture);
                    } else if n >= w {
                        // 0x140123015: whole -> whole.
                        let size = t.round_size(u32::from(class.pages(class.first(w))) << 12);
                        let handle = hand_out_whole(size, &mut counter);
                        entry.set_memory(handle);
                    } else if n >= cur {
                        // 0x140122E62: whole -> in place.
                        let handle = hand_out(Kind::InPlace, class.size());
                        entry.set_memory(handle);
                    }
                    // 0x14012306D (in place -> in place: the memory as it is).
                    commit_levels(t, entry.texinfo(), entry);
                }
                i += 1;
                if i == capacity {
                    i = 0;
                }
                if write_at == i {
                    break;
                }
            }
        }
        // 0x14012308B
        let pages_in = get::<i32>(job + 0x78);
        t.pool_release((i64::from(pages_in.wrapping_shl(16))).wrapping_sub(i64::from(counter)) as u64);
        put::<u64>(job + 0x58, u64::MAX);
        let pending = t.g(t.m.globals.jobs_pending);
        put::<usize>(pending, get::<usize>(get::<usize>(pending)));
        put::<usize>(job, 0);
        let reading = t.g(t.m.globals.jobs_reading);
        let tail = t.g(t.m.globals.jobs_reading_tail);
        let last = if get::<usize>(reading) != 0 { get::<usize>(tail) } else { reading };
        put::<usize>(last, job);
        put::<usize>(tail, job);
        let seq = t.call0(t.m.calls.issued_seq);
        put::<u64>(job + 0x58, seq);
        seq
    }
}

/// `tex_mip_create_texture_fresh_range_q(texinfo, size, view size,
/// &counter)` 0x145204D60: a whole range of `size` bytes, and the texture
/// placed at it with a view of `view` bytes (`size` when 0). The title's
/// allocation could fail and give no texture; a range here never does.
fn fresh_range(t: &At, texinfo: usize, size: u32, view: u32, counter: &mut i32) -> u64 {
    let class = t.class(texinfo);
    let hash = t.name_hash(texinfo);
    let handle = hand_out_whole(size, counter);
    let view = if view != 0 { view } else { size };
    // 0x145204E12
    t.create_texture(hash, class, handle, u64::from(view))
}

/// The slot takes the job's new texture (the residency update's, at
/// `memory`): its storage moves into the slot's texture if it has one,
/// else it becomes the slot's texture.
fn slot_takes(t: &At, slot: Slot, memory: u64) {
    if slot.texture() != 0 {
        t.take_storage(slot.texture(), memory);
    } else {
        slot.set_texture(memory);
        slot.set_resident(0);
    }
}

/// `tex_mip_commit_levels_q(texinfo, entry)` 0x1443C4850: the reads of the
/// job's new levels. A whole set: one read of it into the whole range. In
/// place: per new level entry (one read of them all for a single slice).
/// The title's mapping of the new levels' pages (pager op 2, per slice) is
/// the commit before each read ([`At::read_for`]).
fn commit_levels(t: &At, texinfo: usize, entry: Entry) {
    let slot = t.slot(texinfo);
    let (cur, w) = (entry.cur(), entry.wanted());
    if cur == 0 && w == 0 {
        // 0x1443C48CF
        slot.set_texture(entry.memory());
        slot.set_resident(0);
        return;
    }
    let class = t.class(texinfo);
    let n = class.n();
    if n >= w {
        // 0x1443C48DF: the whole set into the whole range.
        let memory = entry.memory();
        let handle = if memory == 0 {
            // 0x1443C490B
            self::memory(slot.texture())
        } else if cur != 0 {
            memory
        } else {
            // The first residency: the range is the new texture's memory.
            let handle = self::memory(memory);
            slot_takes(t, slot, memory);
            handle
        };
        let first = class.first(entry.wanted());
        let bytes = u32::from(class.pages(first)) << 12;
        // 0x1443C4BD8
        t.read_for(handle, texinfo, first, 0, 0, bytes);
        return;
    }
    let (handle, held) = if cur == 0 {
        // 0x1443C48F5: the first residency, in place.
        slot_takes(t, slot, entry.memory());
        (self::memory(slot.texture()), 0)
    } else if n < cur {
        // 0x1443C4945: in place -> in place, the slot texture's range grows.
        let handle = self::memory(slot.texture());
        levels_changed(handle);
        (handle, cur)
    } else {
        // 0x1443C48C1: whole -> in place, every level into the new range.
        (entry.memory(), 0)
    };
    // 0x1443C4962
    let next = class.first(held + 1);
    let start = if held == 0 { 0 } else { class.offset(next) };
    let slices = class.slices();
    if slices != 0 {
        let to = u32::from(class.offset(next)) << 12;
        let last = class.first(w);
        let bytes = u32::from(class.pages(last).wrapping_add(class.offset(last)).wrapping_sub(start)) << 12;
        if slices == 1 {
            // 0x1443C4A7F: the new levels in one read.
            t.read_for(handle, texinfo, next, 0, to, bytes);
            return;
        }
    }
    if (held as u8) < (w as u8) {
        let mut k = held;
        loop {
            k += 1;
            let at = class.first(k);
            // SAFETY: the title's texinfo; `tex_mip_class_level_bytes(its
            // first dword, level entry)`.
            let level = unsafe { t.call2(t.m.calls.level_bytes, u64::from(get::<u32>(texinfo)), u64::from(at)) } as u32;
            if slices != 0 {
                let part = level & 0xFFF_0000;
                let mut from = 0u32;
                for slice in 0..u32::from(slices) {
                    let to = u32::from(class.offset(at)).wrapping_add(slice.wrapping_mul(u32::from(class.stride()))) << 12;
                    // 0x1443C4B41
                    t.read_for(handle, texinfo, at, from, to, part);
                    from = from.wrapping_add(part);
                }
            }
            if k == w {
                break;
            }
        }
    }
}

/// `tex_mip_drop_levels_q(texinfo, entry, &counter)` 0x1443C4D90: a drop
/// to no level gives the slot texture's range back and releases or empties
/// the texture; a drop in place keeps the range (the title unmapped the
/// dropped levels' pages, pager op 5 per slice; here they stay committed
/// until the range goes back).
fn drop_levels(t: &At, texinfo: usize, entry: Entry, counter: &mut i32) {
    let slot = t.slot(texinfo);
    let (cur, w) = (entry.cur(), entry.wanted());
    if cur == 0 && w == 0 {
        // 0x1443C4F03
        if slot.dword8() == 0 && slot.texture() != 0 {
            t.release_ref(slot.texture());
            slot.set_texture(0);
            slot.set_resident(0);
        }
        return;
    }
    let class = t.class(texinfo);
    let n = class.n();
    let keep = if n >= cur {
        // 0x1443C4F1E: a whole set dropped. The residency update calls the
        // drop only for w == 0 or n < w, so with n >= cur > w, w is 0.
        if w != 0 {
            unreached(0x1_443C_4F4E, "a whole set dropped to some levels");
        }
        let size = t.round_size(u32::from(class.pages(class.first(cur))) << 12);
        // 0x1443C4F49: `tex_mip_free_fresh_range_q`.
        let texture = slot.texture();
        if let Some(bytes) = release_whole(self::memory(texture), size) {
            *counter = counter.wrapping_sub(bytes as i32);
        }
        set_memory(texture, 0);
        entry.memory() != 0 || slot.dword8() != 0
    } else if w == 0 {
        // 0x1443C4EC9: in place, to none.
        let (dword8, memory) = (slot.dword8(), entry.memory());
        free_texture_va(slot.texture());
        memory != 0 || dword8 != 0
    } else {
        // 0x1443C4F6D: in place, to fewer.
        levels_changed(self::memory(slot.texture()));
        if u32::from(slot.resident()) > w {
            slot.set_resident(w);
        }
        return;
    };
    if keep {
        // 0x1443C4F88
        t.take_storage(slot.texture(), 0);
        t.set_min_mip(slot.texture(), 0);
    } else {
        // 0x1443C4F5F
        t.release_ref(slot.texture());
        slot.set_texture(0);
    }
    slot.set_resident(0);
}

/// `tex_mip_free_texture_va_q(texture)` 0x14041DB90: an in-place texture's
/// range released and its memory field cleared (the title gave the range's
/// address space back), with no count.
fn free_texture_va(texture: u64) {
    let handle = memory(texture);
    if handle != 0 {
        release_in_place(handle);
        set_memory(texture, 0);
    }
}

/// In place of `tex_mip_release_levels_q(texinfo, entry)` 0x140121C70: a
/// job whose memory changed gives the old memory back (entry +8) after its
/// swap-in; the slot's counters and view as the title's.
extern "system" fn release_levels(texinfo: u64, entry: u64) -> u64 {
    let t = at();
    let (texinfo, entry) = (texinfo as usize, Entry(entry as usize));
    let cur = entry.cur();
    if cur == 0 {
        return 0;
    }
    let w = entry.wanted();
    let slot = t.slot(texinfo);
    let class = t.class(texinfo);
    let n = class.n();
    if n >= cur {
        // 0x140121D40: the old whole range.
        slot.set_requested(w);
        slot.pending().fetch_sub(1, Ordering::SeqCst);
        if slot.pending().load(Ordering::SeqCst) == 0 {
            slot.set_resident(entry.wanted());
            let first = slot.shown(class);
            if class.late_view() {
                // 0x140121E9A
                t.set_min_mip(slot.texture(), first);
            } else {
                // 0x140121E82
                t.slot_set_min_mip(texinfo, first);
            }
        }
        let size = t.round_size(u32::from(class.pages(class.first(entry.cur()))) << 12);
        // 0x140121EE7: `xmem_mip_free_gpu_only`; 0x140121F02 the count.
        if let Some(bytes) = release_whole(entry.memory(), size).or((!small(size)).then_some(size))
            && bytes != 0
        {
            t.pool_release(u64::from(bytes));
        }
    } else if n >= w {
        // 0x140121CD4: the old in-place memory (in place -> whole).
        slot.set_requested(w);
        slot.pending().fetch_sub(1, Ordering::SeqCst);
        if slot.pending().load(Ordering::SeqCst) == 0 {
            slot.set_resident(entry.wanted());
            // 0x140121DF5
            t.slot_set_min_mip(texinfo, slot.shown(class));
        }
        let at = class.first(entry.cur());
        let bytes = ((u32::from(class.offset(at)) + u32::from(class.pages(at))) << 12).wrapping_add(0xFFFF) & 0x3FFF_0000;
        // 0x140121E56, 0x140121E62: the unmap and the address space's free.
        release_in_place(entry.memory());
        // 0x140121E73
        t.pool_release(u64::from(bytes));
    }
    0
}

/// In place of `tex_mip_release_ready_q(class key, levels, old memory)`
/// 0x144FD2620: whether the old memory of a releasing job has no read
/// still to land (the title asked whether its pages were I/O-pinned).
extern "system" fn release_ready(key: u64, levels: u64, old: u64) -> u64 {
    let t = at();
    let cur = cur_of(levels);
    if cur == 0 {
        return 1;
    }
    let class = Class(t.g(t.m.globals.classes) + 56 * (key as usize & 0xFFF));
    let n = class.n();
    if n < cur && u64::from(n) < levels >> 61 {
        return 1;
    }
    // 0x144FD2697
    if !is_handle(old) {
        warn(Warn::NotHandle, || format!("a releasing job's old memory is no mip range ({old:#x})"));
        return 1;
    }
    u64::from(!pager::mip_reads_pending(old))
}

/// In place of `tex_mip_drop_ready_q(texinfo, levels)` 0x144FD26E0:
/// whether the slot texture's range has no read still to land (the title
/// asked whether the dropped levels' pages were I/O-pinned).
extern "system" fn drop_ready(texinfo: u64, levels: u64) -> u64 {
    let t = at();
    let texinfo = texinfo as usize;
    let (cur, w) = (cur_of(levels), wanted_of(levels));
    if cur == 0 && w == 0 {
        return 1;
    }
    let class = t.class(texinfo);
    if class.n() < cur {
        // 0x144FD2783
        if class.slices() == 0 {
            return 1;
        }
    } else if w != 0 {
        // 0x144FD272C
        return 1;
    }
    // 0x144FD2818, 0x144FD2762
    let handle = memory(t.slot(texinfo).texture());
    if !is_handle(handle) {
        warn(Warn::NotHandle, || format!("a dropping texture's memory is no mip range ({handle:#x})"));
        return 1;
    }
    u64::from(!pager::mip_reads_pending(handle))
}

/// In place of `tex_mip_swap_in_levels(texinfo, entry)` 0x1443C4BF0: the
/// slot texture takes the job's levels. A whole set or a switch to a whole
/// set: the texture's memory becomes the job's range and the job keeps the
/// old one for its release (the title rounded an old in-place address down
/// to 64 KiB; a range's start is kept as it is). The view as the title's.
extern "system" fn swap_in(texinfo: u64, entry: u64) -> u64 {
    // (`MUD_LEVEL_MOVE_KEEP`: the move told to the GPU side before the
    // slot is written, as the loader's hook at the title's own function
    // tells it without the pager; a load when off.)
    #[cfg(windows)]
    mudskipper_hle::level_move_entered(texinfo, entry);
    swap_levels(at(), texinfo as usize, Entry(entry as usize));
    0
}

/// The body of `tex_mip_swap_in_levels`.
fn swap_levels(t: &At, texinfo: usize, entry: Entry) {
    let slot = t.slot(texinfo);
    let texture = slot.texture();
    if texture == 0 {
        return;
    }
    let (cur, w) = (entry.cur(), entry.wanted());
    let class = t.class(texinfo);
    let n = class.n();
    if cur != 0 && (n >= cur || n >= w) {
        let old = memory(texture);
        let pitch = if n >= cur {
            // 0x1443C4C78
            let bytes = if n >= w {
                u32::from(class.pages(class.first(w))) << 12
            } else {
                class.size().wrapping_sub(u32::from(class.base()))
            };
            bytes >> 10
        } else {
            // 0x1443C4C9C
            4 * u32::from(class.pages(class.first(w)))
        };
        set_memory(texture, entry.memory());
        // SAFETY: the title's texture: the word +0xC and the dword +8.
        unsafe {
            let at = texture as usize;
            put::<u16>(at + 0xC, get::<u16>(at + 0xC) & 0xF000 | 0x400);
            put::<u32>(at + 8, pitch);
        }
        entry.set_memory(old);
        slot.pending().fetch_add(1, Ordering::SeqCst);
    } else {
        // 0x1443C4C52: the first residency, or in place -> in place.
        if slot.pending().load(Ordering::SeqCst) == 0 {
            slot.set_resident(entry.wanted());
        }
        entry.set_memory(0);
        slot.set_requested(entry.wanted());
    }
    // 0x1443C4D1E
    if !class.late_view() || entry.memory() == 0 {
        // 0x1443C4D8B
        t.set_min_mip(slot.texture(), slot.shown(class));
    }
}

/// In place of `tex_mip_slot_free_memory_q(texinfo, &slot.texture) ->
/// texture` 0x14516B5D0, with `tex_mip_free_fresh_range_q`: the slot
/// texture's range released and the count given back (a small range at
/// its size), the slot returned to the free list.
extern "system" fn slot_free_memory(texinfo: u64, at_texture: u64) -> u64 {
    let t = at();
    let texinfo = texinfo as usize;
    // SAFETY: the title's slot field.
    let texture = unsafe { get::<u64>(at_texture as usize) };
    if memory(texture) != 0 {
        let class = t.class(texinfo);
        // SAFETY: the title's texinfo.
        let index = unsafe { get::<u16>(texinfo + 6) };
        let slot = t.slot(texinfo);
        let requested = u32::from(slot.requested());
        let in_place = if requested != 0 { class.n() < requested } else { class.n() == 0 };
        if in_place {
            // 0x14516B649
            free_texture_va(texture);
        } else {
            // SAFETY: the title's texinfo; `tex_mip_slot_requested_bytes_q(its
            // first dword, slot index)`.
            let bytes =
                unsafe { t.call2(t.m.calls.requested_bytes, u64::from(get::<u32>(texinfo)), u64::from(index)) } as u32;
            let size = t.round_size(bytes);
            // 0x14516B682: `tex_mip_free_fresh_range_q`, of the slot's texture.
            let owner = slot.texture();
            let given = release_whole(memory(owner), size).or((!small(size)).then_some(size));
            set_memory(owner, 0);
            if let Some(bytes) = given
                && bytes != 0
            {
                // 0x14516B69D
                t.pool_release(u64::from(bytes));
            }
        }
    }
    // SAFETY: as above; `tex_mip_slot_push_free_q(texinfo)`.
    unsafe {
        put::<u64>(at_texture as usize, 0);
        t.call1(t.m.calls.push_free, texinfo as u64);
    }
    texture
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_and_a_class_read_their_bits() {
        // cur 3, w 5, a texinfo between.
        let levels = (5u64 << 61) | 0x1234_5678_9ABC_DEF0 | 3;
        assert_eq!((cur_of(levels), wanted_of(levels)), (3, 5));
        assert_eq!(levels & TEXINFO, 0x1234_5678_9ABC_DEF0);
        // n 4 (bits 24-26), E 6 from the low bits, one more for a high key.
        let d1 = (4 << 24) | 0x800_0000 | 6;
        assert_eq!(n_of(d1), 4);
        assert_eq!(entries_of(0x0FFF_FFFF, d1), 6);
        assert_eq!(entries_of(0x1000_0000, d1), 7);
    }

    #[test]
    fn a_class_and_a_slot_read_the_titles_layout() {
        let mut class = [0u8; 56];
        class[0..4].copy_from_slice(&0x1000_0001u32.to_le_bytes());
        class[4..8].copy_from_slice(&((2u32 << 24) | 0x800_0000 | 4).to_le_bytes());
        // Entry 3: offset 0x10, 0x20 pages; 2 slices of stride 0x40; 0x50000
        // bytes, base 0x100.
        class[24 + 6..24 + 8].copy_from_slice(&0x10u16.to_le_bytes());
        class[32 + 6..32 + 8].copy_from_slice(&0x20u16.to_le_bytes());
        class[40..42].copy_from_slice(&2u16.to_le_bytes());
        class[42..44].copy_from_slice(&0x40u16.to_le_bytes());
        class[44..48].copy_from_slice(&0x5_0000u32.to_le_bytes());
        class[48..50].copy_from_slice(&0x100u16.to_le_bytes());
        let c = Class(class.as_ptr() as usize);
        assert_eq!((c.n(), c.entries(), c.first(2)), (2, 5, 3));
        assert!(c.late_view());
        assert_eq!((c.offset(3), c.pages(3), c.slices(), c.stride()), (0x10, 0x20, 2, 0x40));
        assert_eq!((c.size(), c.base(), c.desc()), (0x5_0000, 0x100, class.as_ptr() as usize + 8));
        // A slot that asked for 2 levels and holds 3 shows from entry 3; none
        // held shows the coarsest only.
        let mut slot = [0u8; 16];
        slot[12] = 2;
        slot[14] = 3;
        let s = Slot(slot.as_mut_ptr() as usize);
        assert_eq!(s.shown(c), 3);
        s.set_resident(0);
        assert_eq!(s.shown(c), 15);
        s.pending().fetch_add(2, Ordering::SeqCst);
        assert_eq!(slot[11], 2);
    }

    #[test]
    fn a_small_range_is_one_whose_rounded_size_is_not_whole_pages() {
        assert!(small(0x1000) && small(0x1_1000));
        assert!(!small(0x1_0000) && !small(0x40_0000));
    }
}
