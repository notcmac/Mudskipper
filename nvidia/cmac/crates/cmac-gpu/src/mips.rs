//! Streamed mip levels held on the card only, under handles.
//!
//! The title's mip streaming kept the address of a range of its memory in a
//! texture's memory field (+0x18) and in a job entry, read the levels' bytes
//! into that range and made its views at the address. Its functions that did
//! so are replaced whole (`apps/cmac` `mips.rs`) and ask this module for a
//! handle where they asked the pager for a range: the levels' bytes pass
//! through a buffer of this module's for the time of their read, are detiled
//! into upload memory and copied into a host texture, and the title's views
//! of the texture are host views of the handle's texture.
//!
//! A mip handle is one range of the title's: a level set the title loads whole
//! into a range of its own ([`Kind::Whole`]: one handle per load), or a
//! texture's in-place memory from its first in-place residency to its
//! release ([`Kind::InPlace`]: the handle stays while the level set changes
//! under it, [`set_levels`]). A piece of a range is named by its offset from
//! the value the title's memory field held for the range; nothing is added
//! to a handle.
//!
//! Every function here may be called on any thread and takes no lock of the
//! title's; none calls into the title. The title's mip functions call them
//! on the stream tick's thread under `g_tex_mip_lock`, the view writers on
//! whatever thread makes or views a texture.
//!
//! **Handles.** Bit 62 ([`HANDLE`]), a generation of 16 bits and an index of
//! 24 bits (bits 24-39 and 0-23); the bits between are 0, as a view's
//! record carries the 40 below them where a placed view has its address
//! (`crate::descriptor` `MIP`). An index goes back to the end of a queue at
//! its handle's release and its generation moves on (never to 0), so a
//! handle used after its release names no record (counted), and generation
//! 0 names none ever: a value of another shape is recorded so.
//!
//! **Changes.** A handle's level set changes only through a change: the
//! hand-out's (the levels from `first`), or one [`set_levels`] opens. Each
//! has a host texture of its own (`crate::texevents::Hosted`, made by the
//! first that needs it) of the levels from its first on, and the new levels
//! (those the handle did not hold before it: all of a hand-out's). A read
//! of the change ([`read_into`]) gets a buffer of the read's size; when all
//! its bytes have landed, the levels of the change whose bytes lie whole in
//! it (by the class layout's offsets, slice after slice) are detiled into
//! upload memory and their uploads into the change's texture queued, on the
//! thread that landed the last bytes. A change is complete when it was
//! [`issued`] and all its buffers are detiled, and the changes of a handle
//! complete in the order they were opened (the first waits for none; a
//! later one for the one before): at completion the levels it keeps are
//! copied on the card from the texture the handle shows (the one before
//! it), its texture becomes the handle's (the registry's entry at the
//! handle, `crate::texevents::handle_shows`), and the slots showing the
//! handle are made again at the next drain, after its copies.
//!
//! A texture per change, where the console mapped pages into one range: a
//! host texture whose levels come and go in place would be a reserved
//! (tiled) one, which Direct3D 12 guarantees at this layer's floor only for
//! a single 2D texture (an array or cube with a full chain needs tier 4, a
//! volume tier 3; vkd3d-proton refuses the same). One path serves every
//! kind. The bytes are detiled on the CPU: detiling on the card would save
//! the CPU's second pass over them, not the buffer.
//!
//! **Completion.** A buffer's bytes land in pieces (a read is cut into
//! requests that finish on several workers in any order): each request
//! that names memory in a buffer says so when it ends ([`landed`], with the
//! bytes of its destination), and the buffer is complete when every byte of
//! it has landed. A byte two requests bring (requests that overlap, or one
//! said twice) counts once, and is said: the sizes said adding up to the
//! buffer's is no completion, as bytes no request has written yet would be
//! detiled. The storage queue writes a request's status entry after that
//! call, so a change is complete, and its copies queued, before the title's
//! poll can see its reads done.
//!
//! **Order.** The uploads, card copies and exchanges are one list in the
//! order they were queued (`Host::texture_send`, ahead of the submission's
//! lists): a change's uploads come before its completion, which comes after
//! the completion of the change before it, so a card copy follows its
//! source's uploads. Until the drain that sends a new texture's copies, a
//! making of a slot showing the handle finds the texture before it
//! (`crate::texevents::handle_shows`), whose copies are ahead of every list
//! sent since; a slot made again is held on its old texture until the
//! new one's copies run before every list that can read it
//! (`crate::texevents::hold`).
//!
//! **Locks.** One lock over the handles and their buffers, taken before the
//! registry's and the upload queue's, never under either. The detiling runs
//! with no lock; what it made is queued under the handles' lock, with the
//! completion that may follow.
//!
//! **Release.** The record goes, and the entry with it
//! (`crate::texevents::handle_released`): the slots showing its texture keep
//! it until their lists have finished (`crate::texevents::linger`), and the
//! texture is retired when no list, slot or queued copy holds it
//! (`crate::host::retire`). Buffers of a released handle are kept until
//! their bytes have landed, and dropped then.
//!
//! A buffer's memory is not dropped with the buffer: what holds it is the
//! buffer (until every byte has landed) and each storage request that names
//! memory in it, from the request's enqueue, where its destination is asked
//! ([`destination`], a [`Hold`]), to its end ([`landed`], or the request
//! dropped unrun). It is freed with the last of them, so a request still to
//! start or still writing never writes memory that is gone, whatever the
//! bytes said landed; and while a request holds it no other buffer is made
//! at its address, so a request's end names its own buffer.
//!
//! **Kept textures.** A mip handle's texture is named by its content
//! ([`Name`]): the hash of its mip file's path (the file record's +36), the
//! texinfo's index in that file, and the first title level it holds; what
//! names the bytes of a level set for the whole run.
//! Not the file's index or the texinfo's address (reused
//! after an unregister), not the texture's key alone (two files may hold
//! it). The name has no kind: a level's texels on the card are the same
//! whichever read brought them, whole or in place, shifted or not (the
//! host texture of a description and first level is one shape,
//! `crate::texevents::handle_shape`; the kind and `shifted` change only
//! where the read's bytes lie, which the detiling undoes). That is a
//! premise, checked by `CMAC_KEPT_CHECK` ([`kept_check`]).
//!
//! The store ([`Store`], under the handles' lock) indexes every complete
//! such texture on the card by its name, with its users: the handles that
//! show it and the open changes that took it. A texture enters it when a
//! change that made it completes with every piece of its levels in it (its
//! own reads and the card copies of the levels it keeps, from a texture
//! that was whole too); one of a name whose texture a handle shows already
//! is shown, not indexed, and retired as before. A texture whose users are
//! gone is kept (the kept side): where it was retired before, at its
//! handle's release and when a completed change puts another texture in
//! its place. One the host never made is not kept; one the title's CPU
//! reads (`cpu_read`) is never named. Loaded handles have no name.
//!
//! Where a change is opened ([`hand_out`], [`set_levels`]) the store is
//! asked for the name at the change's first level. Found (shown, or kept:
//! the kept one goes back to the shown side), the change takes that
//! texture as a user: no buffer, no read, no detiling, no upload, no card
//! copy, and it is complete when it is [`issued`] (in its turn among the
//! handle's changes, as a drop in place is). The front end asks
//! ([`wants_reads`]) and makes no storage read for such a change; the
//! job's stamp, lists and the pool's count stay the title's. Not found, the
//! change is as before.
//!
//! The order that makes a found texture safe to show: a texture is in the
//! store only once the change that made it completed, and that change
//! queued every op that writes the texture (its uploads, the card copies
//! into it) before its own exchange, under the queue's lock; nothing writes
//! a texture after that. The found change's exchange is queued after them,
//! so the drain sends the texture's copies (if they are still queued: a
//! texture shown, or kept, before its first drain) ahead of the exchange
//! and of the slots it makes again; the texture's `sent` is its first
//! drain's, kept (`crate::texevents::Hosted::set_sent`), so a slot made
//! to show a texture drained long ago is not held, and one drained in the
//! same submission is held until that submission's lists are behind it, as
//! any new texture. A texture shown by two handles is two registry entries
//! of one `Hosted` (`crate::texevents::handle_shows`): the `Arc` is the
//! card resource and its drain state, shared; what is per entry (its
//! slots, their holds and lingers) is the registry's, by handle.
//!
//! **The limit.** The kept textures are a cache of the card's budget
//! (`crate::cardmem`): they may hold what the target leaves. While the
//! card's use is far under the target nothing is dropped, and the host
//! textures' heaps grow as they fill (`crate::texheap`). Near it they stop
//! growing, and the kept side is dropped least recently kept first until
//! the heaps' free space is the budget's reserve and what the use is past
//! the target less the reserve: `free >= use + reserve - target`, so that
//! what is in use and not free space fits under the target with the
//! reserve, which the next textures take. With the use past the target
//! from other pools that asks for more free space than the reserve, down
//! to nothing kept: a heap all of whose textures went is given back to the
//! system by the allocator. The measure is the heaps' free space and not
//! the system's figure alone, because a dropped texture's piece goes back
//! to its heap and the heap stays while a texture is in it: the memory in
//! use does not fall at once, and dropping while it is above a limit
//! emptied the store (in a driven run with a limit of 15 GB, 3.4 GB of kept
//! textures went in six seconds with the use unchanged, and nothing was
//! kept after). Looked
//! at once a frame, where a texture is kept or a submission is sent
//! ([`submission`]); the bytes dropped count as free until their textures
//! can have gone. Nothing a user holds is dropped. The title's pool count never holds a kept texture: the release
//! counts as before.
//!
//! **Loaded handles.** A third kind beside the two above: a loaded
//! texture's (one whose place constructor is `tex_init_loaded_q`, replaced
//! whole in the front end), from its place to its release. Its bytes come
//! with its resource's physical chunk, read into the arena before the place,
//! so the handle is handed out with them ([`hand_out_loaded`]): they are
//! detiled there, on the placing thread, by the full layout of the
//! description, its upload queued with the handle's exchange, and the handle
//! is complete at once and never changes its level set (the mip handles'
//! calls refuse it, counted). Its views are the handle's as for the other
//! kinds. Its texture rests in the shader-read and copy-source states
//! (`crate::texevents::Hosted::for_loaded`): a view and a copy out of it
//! both read it there with no move.
//!
//! The handle lives while the texture's memory field or a resource object
//! of the layer's names it: the field by the front end's word
//! ([`field_names`]: once `tex_create_d3d_resource` returned, and at the
//! replaced `tex_release`), an object from its making at the handle
//! ([`object_asked`], `crate::resource` `at_handle`: its texture is the
//! handle's, which a list moves for a use its resting state does not hold
//! and back before it closes, `HostList::own_use`) to its last Release
//! ([`object_gone`]). One that nothing names when the field is first said
//! is released there, counted.
//!
//! A CPU reader's image of a level ([`level_image`]) is made when it
//! asks, since which textures are read is known only then: from the
//! upload memory while the upload has not gone to the queue, else by a copy
//! on the card into a read-back buffer that the asking thread waits for. A
//! texture with an object is refused there (said): its state between lists
//! is the title's lists' to change.
//!
//! The arena pages that hold nothing but loaded textures' bytes are given
//! up at the end of the place ([`placed_pages`], `crate::streamed::placed`):
//! the ranges handed out on the placing thread are noted until then.
//!
//! **Premises.** What the design takes from the title and could be wrong is
//! counted and said once per kind in every build, with the counts in the
//! periodic line ([`line`]): a handle not known, or used after its release;
//! a view or object of another description than the handle's; bytes
//! landing past a buffer, at a handle, or twice in a buffer (requests that
//! overlap); a buffer never completed (a view naming levels whose
//! reads have not landed, a release with reads still to land, a read that
//! failed); a level's place in the layout disagreeing with a read's or a
//! loaded texture's bytes or size; a read with no change open; a handle of
//! one kind used as the other; an object at a loaded handle in a layout
//! that writes, or mapped; a texture view or object in a resource's chunk
//! of the streaming arena;
//! a CPU reader's texture with an object; a level not read back; pages the
//! system would not take back; of the kept textures: a mip texture with no
//! name; a name found with another description than the change's (the name
//! does not name one texture); a read made for a change answered from the
//! store; levels detiled again that differ from what filled the found
//! texture (`CMAC_KEPT_CHECK`); no budget reported for the card.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::*;

use crate::descriptor::View;
use crate::texevents::{Hosted, Shape};

pub(crate) mod readpool;

/// The bit every handle has set and no address has.
pub const HANDLE: u64 = 1 << 62;

/// Whether `value`, read where the title keeps a texture's memory, is a
/// handle (of this module's making or not: [`view`] and the others count one
/// they do not know).
pub const fn is_handle(value: u64) -> bool {
    value & HANDLE != 0
}

/// Bits of a handle's index, and of its generation above it.
const INDEX_BITS: u32 = 24;
const GENERATION_BITS: u32 = 16;
/// The bits of a handle a view's record carries (`crate::descriptor`).
pub(crate) const RECORD_BITS: u32 = INDEX_BITS + GENERATION_BITS;
const RECORD_MASK: u64 = (1 << RECORD_BITS) - 1;

fn handle_of(index: u32, generation: u16) -> u64 {
    HANDLE | u64::from(generation) << INDEX_BITS | u64::from(index)
}

/// The index and generation of `value`, if it has a handle's shape.
fn parts(value: u64) -> Option<(u32, u16)> {
    if !is_handle(value) || value & !(HANDLE | RECORD_MASK) != 0 {
        return None;
    }
    Some(((value & ((1 << INDEX_BITS) - 1)) as u32, (value >> INDEX_BITS) as u16))
}

/// The bits a view's record carries for `value` (a handle where a view's
/// address was): a value of another shape is recorded with generation 0,
/// which no handle has.
pub(crate) fn to_record(value: u64) -> u64 {
    match parts(value) {
        Some(_) => value & RECORD_MASK,
        None => value & ((1 << INDEX_BITS) - 1),
    }
}

/// The handle a view's record names by [`to_record`]'s bits.
pub(crate) fn from_record(bits: u64) -> u64 {
    HANDLE | bits & RECORD_MASK
}

/// What a handle stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A level set read whole into a range of its own (the title's fresh
    /// range): the levels from `first` on, laid out from offset 0.
    Whole,
    /// A texture's in-place memory: every level at its place in the full
    /// layout, per slice, of which the levels from `first` on are resident.
    InPlace,
}

/// A range the title asks for.
#[derive(Clone, Copy, Debug)]
pub struct Range {
    pub kind: Kind,
    /// The title's texinfo (its address: a name for the diagnostics).
    pub texinfo: usize,
    /// The class's key (the class table entry's first qword).
    pub class: u64,
    /// The console description of the class's full texture, as the title's
    /// `tex_desc_to_d3d_desc_thunk(class + 8, bind 8, allow_swizzle 1)`
    /// writes it and as the title's views of the texture carry it.
    pub desc: [u32; 14],
    /// The first title level (of `desc`'s levels) the range will hold when
    /// its reads have landed.
    pub first: u32,
    /// The bytes the title asked its allocator for.
    pub size: u64,
    /// The title's CPU reads this texture's finest level
    /// ([`cpu_image`]): a plain image of level 0 is kept when it is detiled.
    pub cpu_read: bool,
    /// A whole range whose bytes are the image of the description shifted
    /// to start at `first` (width and height halved `first` times, `first`
    /// levels fewer), not a prefix of the full description's image: the
    /// title's cube view of a whole range (`desc_rewrite_texture_srv_mip_range`
    /// 0x144ECC6C6), whose faces lie one such image apart.
    pub shifted: bool,
    /// What names its content but the first level ([`Name`]); none where
    /// the front end found no file record for the texinfo.
    pub content: Option<Content>,
}

/// A mip texture's content but its first level: the hash of its mip file's
/// path (the file record's +36) and the texinfo's index in that file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Content {
    pub path: u32,
    pub index: u32,
}

/// What names a mip handle's texture: its content and the first title level
/// it holds (module comment, "Kept textures").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Name {
    path: u32,
    index: u32,
    first: u32,
}

impl Name {
    /// As words, for the speed plan's kept-store counters (`crate::amd_speed::mips`, p17-a1).
    fn words(self) -> crate::amd_speed::mips::Name {
        [self.path, self.index, self.first]
    }
}

/// With [`kept_check`]: a hash of the detiled bytes of each (level, slice)
/// piece of a texture, with the kind and `shifted` of the handle whose read
/// brought it.
type Hashes = BTreeMap<(u32, u32), (u64, Kind, bool)>;

/// A change of a handle's level set ([`hand_out`], [`set_levels`]).
struct Change {
    /// Its number in the handle's changes.
    id: u64,
    /// The first title level the handle holds once it is complete.
    first: u32,
    /// The title levels it brings, `[from, to)`: those the handle did not
    /// hold before it (none for a drop).
    new: (u32, u32),
    /// The texture of its levels; none where the layout library does not
    /// know the description, or the host makes no such texture.
    shape: Option<Arc<Shape>>,
    hosted: Option<Arc<Hosted>>,
    /// Its buffers not yet landed and detiled.
    open: u32,
    issued: bool,
    /// The new levels' pieces detiled from its buffers: one mask per slice,
    /// a bit for each level detiled ([`PieceMasks`]).
    done: PieceMasks,
    /// The name of its texture, if the handle's content has one.
    name: Option<Name>,
    /// Its texture was found in the store ([`Store::find`]): the change is
    /// one of its users and reads nothing (but with [`kept_check`]); with
    /// the texture's hashes.
    found: bool,
    found_hashes: Option<Arc<Hashes>>,
    /// With [`kept_check`]: the hashes of the pieces its reads brought.
    hashes: Hashes,
}

/// A handle's record.
struct Record {
    range: Range,
    /// `range.desc` as the views' descriptions are compared
    /// (`crate::resource::placed_desc_key`).
    key: [u32; 14],
    /// The texture the handle shows (the registry's entry at the handle):
    /// its first title level, shape and texture. None before the first
    /// change is complete.
    shown: Option<(u32, Arc<Shape>, Arc<Hosted>)>,
    /// The name under which the store has the texture shown, if it is the
    /// store's (the handle is one of its users); whether it holds every
    /// piece of its levels; with [`kept_check`], its pieces' hashes.
    shown_name: Option<Name>,
    shown_whole: bool,
    shown_hashes: Option<Arc<Hashes>>,
    /// The first level of the last change opened.
    target: u32,
    /// Changes not complete, oldest first.
    changes: VecDeque<Change>,
    next_change: u64,
    /// With `range.cpu_read`: level 0's slices detiled so far, and the
    /// image once they all are.
    cpu_slices: BTreeMap<u32, Vec<u8>>,
    cpu_image: Option<CpuImage>,
    /// A loaded handle's own ([`hand_out_loaded`]); none for a mip handle.
    /// A loaded handle's `range` is its texture as one load: the texture
    /// object for the texinfo, no class, kind [`Kind::Whole`] from level 0,
    /// its bytes' size; it has no changes, and shows its one texture from
    /// its hand-out on.
    loaded: Option<Box<Loading>>,
}

/// A transient buffer: the destination of one read of a handle.
struct Buffer {
    handle: u64,
    /// The change it was asked for; none: its bytes are dropped (a handle
    /// not known, or with no change open).
    change: Option<u64>,
    /// Its place in the range's image (from the value of the memory field).
    offset: u64,
    /// Its bytes: the map's reference, given up when every byte has landed
    /// (module comment, "Release").
    memory: Arc<Memory>,
    /// The pieces said landed ([`landed`]): disjoint ranges from its start,
    /// start to end, those that meet or touch joined; the bytes they cover;
    /// whether a request into it failed.
    landed: BTreeMap<usize, usize>,
    covered: usize,
    failed: bool,
    /// With [`kept_check`], a read of a change answered from the store:
    /// what its bytes are compared with.
    check: Option<Box<Check>>,
}

/// A transient buffer's bytes, freed with the last reference to them: the
/// map's, and one per storage request that names memory in them, from the
/// request's enqueue to its end ([`Hold`]).
struct Memory {
    at: *mut u8,
    len: usize,
    /// The bytes are a block of `readpool`'s, which takes it back.
    pooled: bool,
}

// SAFETY: plain heap memory, written by the storage workers through their
// requests' destinations (each request its own bytes) and read by the
// detiling once every byte has landed.
unsafe impl Send for Memory {}
unsafe impl Sync for Memory {}

impl Memory {
    /// `len` zeroed bytes.
    fn zeroed(len: usize) -> Arc<Memory> {
        let at = Box::into_raw(vec![0u8; len].into_boxed_slice()).cast::<u8>();
        Arc::new(Memory { at, len, pooled: false })
    }

    /// The bytes, to read.
    ///
    /// # Safety
    /// Every byte has landed: no request writes them but one that brings
    /// bytes already landed again (said, [`OUTSIDE`]).
    unsafe fn bytes(&self) -> &[u8] {
        // SAFETY: `zeroed`'s allocation, live while `self` is; the caller's.
        unsafe { std::slice::from_raw_parts(self.at, self.len) }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        if self.pooled {
            return readpool::give_back(self.at, self.len);
        }
        // SAFETY: the box `zeroed` made, freed only here.
        drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(self.at, self.len)) });
    }
}

/// What a storage request whose destination lies in a transient buffer
/// holds, from its enqueue ([`destination`]) to its end ([`landed`], or the
/// request dropped unrun): the buffer's memory, and the bytes of it the
/// request writes, `[from, from + len)` from its start.
pub struct Hold {
    memory: Arc<Memory>,
    from: usize,
    len: usize,
}

/// A read made only for [`kept_check`]: the found texture and what filled
/// it, and what the read brings had the change not been found.
struct Check {
    name: Name,
    key: [u32; 14],
    kind: Kind,
    shifted: bool,
    first: u32,
    new: (u32, u32),
    shape: Arc<Shape>,
    hosted: Arc<Hosted>,
    expected: Option<Arc<Hashes>>,
}

/// An index of handles: its next handle's generation and its record.
struct Slot {
    generation: u16,
    record: Option<Record>,
}

#[derive(Default)]
struct Mips {
    slots: Vec<Slot>,
    free: VecDeque<u32>,
    /// By the address of their bytes.
    buffers: BTreeMap<usize, Buffer>,
    store: Store,
    /// When nearly empty texture heaps are looked at again (`compact.rs`, 2026-12-25).
    compaction: compact::Compaction,
}

static MIPS: Mutex<Option<Mips>> = Mutex::new(None);

fn with_mips<R>(f: impl FnOnce(&mut Mips) -> R) -> R {
    let mut g = MIPS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Mips::default))
}

/// Buffers registered and not landed: with none, a request's destination
/// is title memory, with no look at the map ([`destination`]).
static BUFFERS: AtomicU64 = AtomicU64::new(0);

/// What a drain puts on the queue for the handles (`Host::texture_send`),
/// in the order queued.
pub(crate) enum Op {
    /// Detiled levels into a change's texture: per subresource, the
    /// footprint of its bytes in `buffer`.
    Upload { into: Arc<Hosted>, buffer: ID3D12Resource, copies: Vec<(u32, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)> },
    /// Raw tiled bytes detiled by compute into a copy-ready footprint
    /// (`CMAC_GPU_DETILE`, `crate::detile_gpu`; vodka 682ed12, GPL-3.0-or-later,
    /// after LarpCity's #5479; 2026-12-11).
    GpuUpload { into: Arc<Hosted>, subresource: u32, prepared: crate::detile_gpu::Prepared },
    /// Levels a change keeps, from the texture the handle showed into the
    /// change's: (source subresource, destination subresource).
    Copy { from: Arc<Hosted>, into: Arc<Hosted>, subresources: Vec<(u32, u32)> },
    /// `hosted` is the handle's texture from now on: the copies before
    /// this go ahead of the submission whose drain has it, and the slots
    /// showing the handle are made again after them.
    Shows { handle: u64, hosted: Arc<Hosted> },
}
// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for Op {}

static OPS: Mutex<Vec<Op>> = Mutex::new(Vec::new());

fn queue(ops: impl IntoIterator<Item = Op>) {
    OPS.lock().unwrap_or_else(|e| e.into_inner()).extend(ops);
}

/// What waits for the submission about to start, in order.
pub(crate) fn take() -> Vec<Op> {
    let mut queued = OPS.lock().unwrap_or_else(|e| e.into_inner());
    // p09-a1: with CMAC_AMD_MIP_BUDGET on an AMD card, a list over its byte or piece budget is cut
    // right after a `Shows`, the rest left queued in order (`crate::amd_speed::mips::budget`).
    // Off: one cached read, the whole queue taken as before.
    if let Some(at) = crate::amd_speed::mips::budget::cut(&queued) {
        let rest = queued.split_off(at);
        return std::mem::replace(&mut *queued, rest);
    }
    std::mem::take(&mut *queued)
}

/// The record of `handle`, or the premise its use breaks: not of a
/// handle's shape or never handed out ([`UNKNOWN`]), released ([`STALE`]).
fn record(m: &mut Mips, handle: u64) -> Result<&mut Record, usize> {
    record_in(&mut m.slots, handle)
}

/// [`record`], in the handles' slots alone (beside the store).
fn record_in(slots: &mut [Slot], handle: u64) -> Result<&mut Record, usize> {
    let (index, generation) = parts(handle).ok_or(UNKNOWN)?;
    let slot = slots.get_mut(index as usize).ok_or(UNKNOWN)?;
    if generation == 0 {
        return Err(UNKNOWN);
    }
    if slot.generation != generation {
        return Err(STALE);
    }
    slot.record.as_mut().ok_or(STALE)
}

/// Opens a change of `r` to the levels from `first` on, bringing `new`:
/// with the store's texture of its name if it has one (no read), else a
/// texture of its own.
fn open_change(store: &mut Store, r: &mut Record, first: u32, new: (u32, u32)) {
    let shape = crate::texevents::handle_shape(&r.key, first);
    let name = r.range.content.filter(|_| !r.range.cpu_read).map(|c| Name { path: c.path, index: c.index, first });
    let found = match (&shape, name) {
        (Some(_), Some(name)) => store.find(name, &r.key, r.range.texinfo),
        _ => None,
    };
    let (hosted, found, found_hashes) = match found {
        Some((hosted, hashes)) => (Some(hosted), true, hashes),
        None => (shape.as_deref().and_then(Hosted::for_handle), false, None),
    };
    if shape.is_none() {
        premise(PLACE, || {
            format!(
                "the layout library knows no console layout of texinfo {:#x}'s description (class {:#x}): its levels \
                 are not uploaded",
                r.range.texinfo, r.range.class
            )
        });
    }
    let id = r.next_change;
    r.next_change += 1;
    r.target = first;
    r.changes.push_back(Change {
        id,
        first,
        new,
        shape,
        hosted,
        open: 0,
        issued: false,
        done: PieceMasks::new(),
        name,
        found,
        found_hashes,
        hashes: Hashes::new(),
    });
}

/// The levels of `r`'s description.
fn levels_of(r: &Record) -> u32 {
    crate::texevents::handle_shape(&r.key, 0).map_or(0, |s| s.layout().desc.mips)
}

/// A handle for `range`, with a host texture of its levels being filled: the
/// change is open until [`issued`]. Never 0.
pub fn hand_out(range: &Range) -> u64 {
    add(if range.kind == Kind::Whole { HANDED_WHOLE } else { HANDED_IN_PLACE }, 1);
    let key = crate::resource::placed_desc_key(&range.desc);
    if range.content.is_none() && !range.cpu_read {
        let texinfo = range.texinfo;
        premise(KEPT_UNNAMED, || format!("texinfo {texinfo:#x} handed out with no name: its textures are not kept"));
    }
    let mut record = Record {
        range: *range,
        key,
        shown: None,
        shown_name: None,
        shown_whole: false,
        shown_hashes: None,
        target: range.first,
        changes: VecDeque::new(),
        next_change: 0,
        cpu_slices: BTreeMap::new(),
        cpu_image: None,
        loaded: None,
    };
    let mips = levels_of(&record);
    with_mips(|m| {
        open_change(&mut m.store, &mut record, range.first, (range.first, mips.max(range.first)));
        insert(m, record)
    })
}

/// `record` under a handle of its own: [`HANDLE`] (no record's) when every
/// index is in use.
fn insert(m: &mut Mips, record: Record) -> u64 {
    let index = match m.free.pop_front() {
        Some(i) => i,
        None if m.slots.len() < 1 << INDEX_BITS => {
            m.slots.push(Slot { generation: 1, record: None });
            m.slots.len() as u32 - 1
        }
        None => {
            premise(UNKNOWN, || "every handle index is in use: a handle of no record is handed out".into());
            let_go(&mut m.store, &record);
            return HANDLE;
        }
    };
    let slot = &mut m.slots[index as usize];
    slot.record = Some(record);
    handle_of(index, slot.generation)
}

/// The record of a mip handle, or the premise its use breaks ([`record`]'s,
/// or [`OTHER_KIND`] for a loaded handle).
fn mip_record(m: &mut Mips, handle: u64) -> Result<&mut Record, usize> {
    record(m, handle).and_then(|r| if r.loaded.is_some() { Err(OTHER_KIND) } else { Ok(r) })
}

/// `handle`'s record goes and its index is free: a handle used from now on
/// names no record. Its registry entry leaves with it
/// (`crate::texevents::handle_released`, under the handles' lock: a change
/// that completes on a worker finds the record gone, and shows nothing at
/// the handle again).
fn free(m: &mut Mips, handle: u64) {
    let Some((index, _)) = parts(handle) else { return };
    let Some(slot) = m.slots.get_mut(index as usize) else { return };
    slot.record = None;
    slot.generation = slot.generation.wrapping_add(1).max(1);
    m.free.push_back(index);
    crate::texevents::handle_released(handle);
    // The speed plan's colour ramp cache (sc-everything-10): its answers are old now. Writes
    // only with CMAC_AMD_RAMP_FAST set.
    crate::amd_speed::mips::ramp::bump();
}

/// The in-place handle's level set becomes the levels from `first` on
/// (fewer than it holds: a growth, whose new levels' reads follow; more: a
/// drop, with no read). The change is open until [`issued`]; the handle
/// shows its levels as before until the change is complete. A change may be
/// opened while an earlier one of the handle still waits for its reads: they
/// complete in the order they were opened.
pub fn set_levels(handle: u64, first: u32) {
    with_mips(|m| {
        if let Err(kind) = mip_record(m, handle).map(|_| ()) {
            return premise(kind, || format!("set_levels({handle:#x}, {first})"));
        }
        let Ok(r) = record_in(&mut m.slots, handle) else { return };
        let before = r.target;
        add(if first < before { GROWN } else { SHRUNK }, 1);
        open_change(&mut m.store, r, first, (first, before.max(first)));
    });
}

/// Whether the front end makes the storage reads of the handle's open
/// change: not for one whose texture was found in the store (but with
/// [`kept_check`], which reads it to compare). A handle not known reads, as
/// before ([`read_into`] counts it).
pub fn wants_reads(handle: u64) -> bool {
    with_mips(|m| match mip_record(m, handle) {
        Ok(r) => kept_check() || !r.changes.back().is_some_and(|c| !c.issued && c.found),
        Err(_) => true,
    })
}

/// The front end made no read of `len` bytes for a change answered from
/// the store (counted).
pub fn not_read(len: u64) {
    add(READS_SAVED, 1);
    add(READ_BYTES_SAVED, len);
}

/// The destination of one read of the handle's open change: real memory of
/// `len` bytes, for the bytes the title's memory held from `offset` (from
/// the value of the memory field) on. The title's read is issued with this
/// address; the bytes that land in it are this module's. Never null: for a
/// handle not known, or with no open change, the bytes are dropped when they
/// have landed (counted, said once).
pub fn read_into(handle: u64, offset: u64, len: u64) -> *mut u8 {
    if len == 0 {
        return std::ptr::NonNull::<u8>::dangling().as_ptr();
    }
    add(READS, 1);
    add(READ_BYTES, len);
    // From LarpCity (larpcity/larp, GPL-3.0) #6276 134918fa5 (Yahia Kemari): the read's memory made before the mip table's lock,
    // so no thread waits on megabytes being zeroed under it (2026-12-12, round 8).
    // Made (and zeroed) before the lock: every way through below keeps it,
    // and zeroing megabytes under `MIPS` held up the other threads.
    // (2026-12-22, `CMAC_MIPS_READ_POOL`: an earlier read's, where one is kept.)
    let memory = readpool::memory(len as usize);
    with_mips(move |m| {
        let mut check = None;
        let change = match mip_record(m, handle) {
            Err(kind) => {
                premise(kind, || format!("read_into({handle:#x}, {offset:#x}, {len:#x})"));
                None
            }
            Ok(r) => {
                if offset.saturating_add(len) > r.range.size {
                    let size = r.range.size;
                    premise(PLACE, || {
                        format!("a read {offset:#x}+{len:#x} of handle {handle:#x} runs past its range of {size:#x} bytes")
                    });
                }
                let (key, kind, shifted) = (r.key, r.range.kind, r.range.shifted);
                match r.changes.back_mut().filter(|c| !c.issued) {
                    // A change answered from the store: read only for the
                    // check, which the change does not wait for.
                    Some(c) if c.found => {
                        if let (true, Some(name), Some(shape), Some(hosted)) =
                            (kept_check(), c.name, c.shape.clone(), c.hosted.clone())
                        {
                            check = Some(Box::new(Check {
                                name,
                                key,
                                kind,
                                shifted,
                                first: c.first,
                                new: c.new,
                                shape,
                                hosted,
                                expected: c.found_hashes.clone(),
                            }));
                        } else {
                            premise(KEPT_READ, || {
                                format!("read_into({handle:#x}, {offset:#x}, {len:#x}) of a change answered from the store")
                            });
                        }
                        None
                    }
                    Some(c) => {
                        c.open += 1;
                        Some(c.id)
                    }
                    None => {
                        premise(NO_CHANGE, || format!("read_into({handle:#x}, {offset:#x}, {len:#x}) with no change open"));
                        None
                    }
                }
            }
        };
        let at = memory.at;
        m.buffers.insert(
            at as usize,
            Buffer { handle, change, offset, memory, landed: BTreeMap::new(), covered: 0, failed: false, check },
        );
        BUFFERS.fetch_add(1, Relaxed);
        at
    })
}

/// Every read of the handle's open change has been asked for
/// ([`read_into`]): the change is complete when they have all landed, at
/// once if there is none.
pub fn issued(handle: u64) {
    with_mips(|m| {
        if let Err(kind) = mip_record(m, handle).map(|_| ()) {
            return premise(kind, || format!("issued({handle:#x})"));
        }
        let Ok(r) = record_in(&mut m.slots, handle) else { return };
        match r.changes.iter_mut().rev().find(|c| !c.issued) {
            Some(c) => c.issued = true,
            None => return premise(NO_CHANGE, || format!("issued({handle:#x}) with no change open")),
        }
        advance(&mut m.store, handle, r);
    });
}

/// Whether a read into the handle is still to land (the title's question
/// before it releases or drops: `tex_mip_release_ready_q`,
/// `tex_mip_drop_ready_q` are true when this is false).
pub fn reads_pending(handle: u64) -> bool {
    with_mips(|m| match mip_record(m, handle) {
        Ok(r) => r.changes.iter().any(|c| c.open > 0),
        Err(kind) => {
            premise(kind, || format!("reads_pending({handle:#x})"));
            false
        }
    })
}

/// The handle is the title's no longer. Its texture is freed when no
/// submission in flight can read it and no slot shows it.
pub fn release(handle: u64) {
    with_mips(|m| {
        let pending = match mip_record(m, handle) {
            Ok(r) => r.changes.iter().any(|c| c.open > 0),
            Err(kind) => return premise(kind, || format!("release({handle:#x})")),
        };
        if pending {
            premise(UNLANDED, || format!("handle {handle:#x} released with reads still to land (dropped as they land)"));
        }
        add(RELEASED, 1);
        if let Ok(r) = record_in(&mut m.slots, handle) {
            let_go(&mut m.store, r);
        }
        free(m, handle);
    });
}

/// The store's textures `r` uses (its found changes', the one it shows) are
/// let go: those no other user holds are kept ([`Store::release`]).
fn let_go(store: &mut Store, r: &Record) {
    for c in r.changes.iter().filter(|c| c.found) {
        if let (Some(name), Some(hosted)) = (c.name, &c.hosted) {
            store.release(name, hosted);
        }
    }
    if let (Some(name), Some((_, _, hosted))) = (r.shown_name, &r.shown) {
        store.release(name, hosted);
    }
}

/// The title's view write for a texture whose memory field is a handle: the
/// arguments of the console's device method 0x230 as the title's view writer
/// built them (`resource` the texture's description, `desc` the view's, with
/// the handle where the address was: words 10 and 11), and the slot. The
/// slot is made at the next submission after the texture's copies; a handle
/// with no texture yet, or not known, gets a null slot.
///
/// # Safety
/// `resource` and `desc` are readable for the call; `slot` is a descriptor
/// slot the title owns, or 0.
pub unsafe extern "system" fn view(resource: *const [u32; 14], desc: *const [u32; 16], slot: u64) {
    if resource.is_null() || desc.is_null() {
        premise(UNKNOWN, || "a view of a handle with no description".into());
        return;
    }
    // SAFETY: the caller's descriptions.
    let (resource, desc) = unsafe { (resource.read_unaligned(), desc.read_unaligned()) };
    view_of(&resource, &desc, slot, false);
}

/// [`view`], also for device method 0x230 called with a handle
/// (`via_device`: a view writer the front end does not replace; counted).
pub(crate) fn view_of(resource: &[u32; 14], desc: &[u32; 16], slot: u64, via_device: bool) {
    let _zone = cmac_tracy::zone_fine!("mips: a view of a handle");
    let handle = u64::from(desc[10]) | u64::from(desc[11]) << 32;
    add(if via_device { VIEWS_DEVICE } else { VIEWS }, 1);
    let first = crate::resource::first_mip(desc);
    with_mips(|m| match record(m, handle) {
        Err(kind) => premise(kind, || format!("a view of {handle:#x} at slot {slot:#x}")),
        Ok(r) => {
            if crate::resource::placed_desc_key(resource) != r.key {
                let (texinfo, class) = (r.range.texinfo, r.range.class);
                premise(OTHER_DESC, || {
                    format!(
                        "a view of handle {handle:#x} (texinfo {texinfo:#x}, class {class:#x}) with description \
                         {resource:x?}, not the handle's {:x?}",
                        r.key
                    )
                });
            }
            // Levels below those shown that a change still on its way
            // brings: the title swapped them in before their reads landed.
            if let Some((shown, ..)) = r.shown
                && first < shown
                && r.changes.iter().any(|c| c.first <= first)
            {
                premise(UNLANDED, || {
                    format!("a view of handle {handle:#x} from level {first}, whose reads have not all landed (shown from {shown})")
                });
            }
        }
    });
    if slot != 0 {
        crate::descriptor::write_mip_view(slot, View::Placed(false, *resource, *desc));
    }
}


/// Where a storage request's destination `[at, at + len)` lies.
pub enum Destination {
    /// In title memory (none of this module's).
    Title,
    /// Inside a transient buffer ([`read_into`]): written there, in the
    /// memory the hold keeps until the request has ended ([`landed`]).
    Buffer(Hold),
    /// At a handle, or partly inside a buffer: no memory to write (counted,
    /// said once).
    Refused,
}

/// Where the storage queue writes a request's bytes, asked when the request
/// is enqueued and kept with it to its end (`cmac_hle` dstorage
/// `enqueue_request`, `into_destination`, [`landed`]): from then on the
/// request names the memory, so a buffer's memory is held from then on.
pub fn destination(at: usize, len: usize) -> Destination {
    if is_handle(at as u64) {
        premise(OUTSIDE, || format!("a read names {at:#x}+{len:#x}: a handle, as its destination"));
        return Destination::Refused;
    }
    if BUFFERS.load(Relaxed) == 0 {
        return Destination::Title;
    }
    let end = at.saturating_add(len);
    let found = with_mips(|m| {
        let before = m.buffers.range(..=at).next_back().filter(|&(&a, b)| a + b.memory.len > at);
        let after = m.buffers.range(at..end).next().filter(|&(&a, _)| a > at);
        match (before, after) {
            (Some((&a, b)), None) if end <= a + b.memory.len => {
                Some(Destination::Buffer(Hold { memory: b.memory.clone(), from: at - a, len }))
            }
            (None, None) => Some(Destination::Title),
            _ => None,
        }
    });
    found.unwrap_or_else(|| {
        premise(OUTSIDE, || format!("a read into {at:#x}+{len:#x} runs past a mip handle's buffer"));
        Destination::Refused
    })
}

/// Adds `[from, to)` to `landed` (a buffer's pieces landed: disjoint ranges,
/// start to end), joined with those it meets or touches: the bytes it adds
/// to those covered, and whether it meets bytes already landed.
fn cover(landed: &mut BTreeMap<usize, usize>, from: usize, to: usize) -> (usize, bool) {
    let joined: Vec<(usize, usize)> =
        landed.range(..=to).rev().take_while(|&(_, &end)| end >= from).map(|(&s, &e)| (s, e)).collect();
    let (mut start, mut end, mut before, mut twice) = (from, to, 0, false);
    for (s, e) in joined {
        landed.remove(&s);
        twice |= s < to && e > from;
        before += e - s;
        start = start.min(s);
        end = end.max(e);
    }
    landed.insert(start, end);
    (end - start - before, twice)
}

/// A storage request into `into` ended, `ok` or failed (`cmac_hle`
/// dstorage, on the worker, before the status entry after it is written).
/// If that lies in a transient buffer, the bytes it names are landed; the
/// buffer whose every byte has then landed is detiled here and its uploads
/// queued, and the changes this completes are completed here. The request's
/// hold on the buffer's memory goes at the end.
pub fn landed(into: Destination, ok: bool) {
    let Destination::Buffer(hold) = into else { return };
    if hold.len == 0 {
        return;
    }
    // The buffer, once all its bytes have landed, with what its change
    // needs for the detiling (or, a read for the check, the found texture).
    enum Work {
        Change { id: u64, shape: Arc<Shape>, hosted: Arc<Hosted>, new: (u32, u32), cpu: CpuWork, image: Image, origin: (Kind, bool) },
        Check(Box<Check>, Image),
    }
    type Image = Option<(Option<cmac_formats::texture::Layout>, u32)>;
    let complete = with_mips(|m| {
        // The hold keeps the memory, so no other buffer starts at its
        // address: the entry there, if any, is the hold's buffer. None: every
        // byte of it had landed before, all this request's among them.
        let start = hold.memory.at as usize;
        let (from, len) = (hold.from, hold.len);
        let Some(b) = m.buffers.get_mut(&start) else {
            premise(OUTSIDE, || {
                format!("a request of {len:#x} bytes at {from:#x} of a buffer at {start:#x} landed after all its bytes had")
            });
            return None;
        };
        let size = b.memory.len;
        if from + len > size {
            // (Not by `destination`, which refuses it: its bytes are not
            // counted.)
            let handle = b.handle;
            premise(OUTSIDE, || {
                format!("a request of {len:#x} bytes at {from:#x} of handle {handle:#x}'s buffer of {size:#x} runs past it")
            });
            return None;
        }
        let (added, twice) = cover(&mut b.landed, from, from + len);
        b.covered += added;
        b.failed |= !ok;
        if twice {
            let handle = b.handle;
            premise(OUTSIDE, || {
                format!(
                    "a request of {len:#x} bytes at {from:#x} of handle {handle:#x}'s buffer of {size:#x} brings bytes \
                     that had landed (requests that overlap): counted once"
                )
            });
        }
        if b.covered < size {
            return None;
        }
        let mut b = m.buffers.remove(&start)?;
        BUFFERS.fetch_sub(1, Relaxed);
        let handle = b.handle;
        if b.failed {
            premise(UNLANDED, || format!("a read into handle {handle:#x}'s buffer failed: its levels are not uploaded"));
        }
        // A read for the check alone: compared whether the handle lives or
        // not, with no change to wait for it.
        if let Some(check) = b.check.take() {
            if b.failed {
                return None;
            }
            let image = (check.shifted && check.first > 0).then(|| (shifted_layout(&check.key, check.first), check.first));
            return Some((b, Work::Check(check, image)));
        }
        let Ok(r) = record_in(&mut m.slots, handle) else { return None };
        let id = b.change?;
        // Rev 7, 2026-12-15: snapshot the need for the first CPU image
        // independently of whether this handle may use the GPU detiler.
        let cpu = CpuWork::new(r.range.cpu_read, r.cpu_image.is_some(), crate::rev7::stream());
        let origin = (r.range.kind, r.range.shifted);
        let at = r.changes.iter().position(|c| c.id == id)?;
        let c = &r.changes[at];
        if let (Some(shape), Some(hosted), false) = (c.shape.clone(), c.hosted.clone(), b.failed) {
            let image = (r.range.shifted && c.first > 0).then(|| (shifted_layout(&r.key, c.first), c.first));
            // The levels detiled from it: the change's, or every level it
            // holds where the read can repair the texture ([`read_levels`];
            // vodka 65c272d, GPL-3.0-or-later, 2026-12-22).
            let new = if full_read_repair() { read_levels(r, c, &shape, b.offset, b.memory.len) } else { c.new };
            return Some((b, Work::Change { id, shape, hosted, new, cpu, image, origin }));
        }
        // (Nothing to detile: the change goes on without it.)
        r.changes[at].open -= 1;
        advance(&mut m.store, handle, r);
        None
    });
    let Some((b, work)) = complete else { return };
    let handle = b.handle;
    let shifted_image = |image: Image| match image {
        Some((Some(layout), first)) => Some((layout, first)),
        Some((None, first)) => {
            premise(PLACE, || {
                format!(
                    "the layout library knows no console layout of handle {handle:#x}'s description shifted to level \
                     {first}: its read is detiled by the full one"
                )
            });
            None
        }
        None => None,
    };
    // SAFETY: every byte of it has landed.
    let bytes = unsafe { b.memory.bytes() };
    let (id, d, shape, new, origin) = match work {
        Work::Check(check, image) => {
            let image = shifted_image(image);
            // (Never on the card: its pieces are hashed. 2026-12-11.)
            let d = detile(&check.shape, &check.hosted, check.new, b.offset, bytes, false, image.as_ref(), DETILED_BYTES, true, false);
            // (Its upload is not queued: the found texture stays as it is.)
            compare(&check, handle, &d.hashes);
            return;
        }
        Work::Change { id, shape, hosted, new, cpu, image, origin } => {
            let image = shifted_image(image);
            // (A streamed change may be detiled on the card, `CMAC_GPU_DETILE`:
            // vodka 682ed12, 2026-12-11.)
            // (Its CPU rearranging timed where streaming is measured, the learning plan's
            // Phase 0, AMD only: [`take_detile_ns`]. 2026-12-23.)
            let t0 = crate::blackbox::storage::active().then(std::time::Instant::now);
            let d = detile(&shape, &hosted, new, b.offset, bytes, cpu.image, image.as_ref(), DETILED_BYTES, kept_check(), cpu.gpu);
            if let Some(t0) = t0 {
                DETILE_NS.set(DETILE_NS.get() + t0.elapsed().as_nanos() as u64);
            }
            // (Its texture made here, on the thread that read it and with no lock held, rather than by the
            // submission that copies into it: [`precreate`], 2026-12-22.)
            if (d.upload.is_some() || !d.gpu.is_empty()) && precreate() {
                let _ = hosted.texture(crate::texevents::Maker::Thread);
            }
            (id, d, shape, new, origin)
        }
    };
    if d.misplaced {
        let (offset, size) = (b.offset, b.memory.len);
        premise(PLACE, || {
            format!(
                "a read {offset:#x}+{size:#x} of handle {handle:#x} does not hold whole the levels {}..{} it brings where \
                 the layout puts them (size {:#x}, slice size {:#x}, {} slices, {:?}, thick {}, {} samples): what it \
                 does not hold whole is not uploaded",
                new.0,
                new.1,
                shape.layout().size,
                shape.layout().slice_size,
                shape.layout().slices,
                shape.layout().desc.dimension,
                shape.layout().thick,
                shape.layout().desc.samples,
            )
        });
    }
    // The buffer goes here, its bytes in upload memory: the map's reference
    // to its memory with it, which the memory outlives while a request still
    // holds it.
    drop(b);
    with_mips(|m| {
        let Ok(r) = record_in(&mut m.slots, handle) else {
            // The handle was released while its read was detiled: nothing of
            // it is queued, and nothing counted as uploaded. The pieces
            // prepared for the card go with it (counted, 2026-12-22).
            crate::detile_gpu::tally::add(crate::detile_gpu::tally::Count::Released, d.gpu.len() as u64);
            return;
        };
        // Queued under the handles' lock, before a completion it allows.
        if let Some(upload) = d.upload {
            queue([upload]);
        }
        // The pieces detiled on the card, behind it (vodka 682ed12, 2026-12-11).
        queue(d.gpu);
        // 2026-12-15: another worker may have completed the image while
        // this read was detiling. Leave uploads and completion updates alone.
        let stream = crate::rev7::stream();
        commit_cpu_slices(
            r.range.cpu_read, &mut r.cpu_image, &mut r.cpu_slices, d.cpu, stream,
            |slices| cpu_image_of(slices, &shape, stream),
        );
        let Some(c) = r.changes.iter_mut().find(|c| c.id == id) else { return };
        // (`new` is the change's own levels unless the read was taken for a
        // repair, [`read_levels`]: then it brings them all once they are all
        // there. vodka 65c272d, 2026-12-22.)
        record_pieces(c, new, shape.layout().slices, d.done);
        c.hashes.extend(d.hashes.into_iter().map(|(piece, hash)| (piece, (hash, origin.0, origin.1))));
        c.open -= 1;
        advance(&mut m.store, handle, r);
    });
}

/// Whether a read of an in-place texture's whole image repairs what the
/// handle shows ([`read_levels`]): `CMAC_FULL_READ_REPAIR`, on unless `0` or
/// `off` (read once). Off: a read is detiled for the levels its change
/// brings and no others, as before 2026-12-22.
fn full_read_repair() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        let on = cmac_core::switch::on_unless_off("CMAC_FULL_READ_REPAIR");
        tracing::info!(
            on,
            "mips: a read of an in-place texture's whole image repairs an incomplete texture \
             (CMAC_FULL_READ_REPAIR; on unless 0 or off)"
        );
        on
    });
    *ON
}

/// The levels to detile from a read of `len` bytes at `offset` of the image
/// of `r`, for its change `c` (of `shape`): the levels the change brings,
/// or every level it holds, `(c.first, the description's levels)`.
///
/// A growth brings its new levels and keeps the others by a card copy from
/// the texture the handle shows ([`complete`]). That texture may lack pieces
/// of them: a first upload a read of which failed or found no upload memory
/// is shown all the same, with its texture not whole, and every growth after
/// it copied the hole on, for as long as the handle lived. A read that holds
/// the whole image has those levels' bytes too, so it is detiled for all of
/// them, and the change then keeps nothing ([`record_pieces`]): no card copy,
/// a whole texture, which enters the store.
///
/// Only an in-place 2D texture's read of the image from its start to its end
/// can do this (not a shifted image, a volume, a change answered from the
/// store, or a change that keeps nothing), and only where the kept levels
/// cannot be relied on: the texture shown is not whole, it starts past the
/// levels this change keeps (a change before it showed nothing), or a change
/// before this one is still on its way and may end with pieces missing.
///
/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 65c272d, in v0.8.0 and
/// v0.8.1, "Repair incomplete streamed textures on a complete 2D read", a
/// port of skuza-oss/vodka#4020 by @Htaie: the texture not whole as a reason
/// (that commit), with the function it is a part of, which was vodka's
/// already (the other two reasons; cmac had none of it). 2026-12-22.
fn read_levels(r: &Record, c: &Change, shape: &Shape, offset: u64, len: usize) -> (u32, u32) {
    let layout = shape.layout();
    if offset == 0
        && len as u64 >= layout.size
        && r.range.kind == Kind::InPlace
        && !r.range.shifted
        && !c.found
        && c.new.0 < c.new.1
        && c.new.1 < layout.desc.mips
        && layout.desc.dimension == cmac_formats::texture::Dimension::Tex2d
        // (Not whole also where a drain left a write of it out,
        // [`shown_holds_all`]: 2026-12-22.)
        && (!shown_holds_all(r)
            || r.shown.as_ref().is_none_or(|(base, ..)| *base > c.new.1)
            || r.changes.front().is_some_and(|front| front.id != c.id))
    {
        return (c.first, layout.desc.mips);
    }
    c.new
}

/// Whether the texture `r` shows holds every piece of its levels, as far as
/// the handles can know: whole by its changes' count ([`complete`]), made by
/// the host, and with no copy into it left out of a drain.
///
/// The count alone was taken for it before 2026-12-22, and the count is made
/// where a write is queued, not where it is recorded: a drain leaves out the
/// uploads into a texture the host could not make, and the card copy of kept
/// levels out of one (`Host::mips_send`), and told nobody. The growth after
/// such a texture then copied nothing into a texture counted whole, which
/// entered the store and was shown again from there with no read. Here the
/// drain's word is taken with the count (`Hosted::unmade`,
/// `Hosted::left_out`): such a texture's levels are not relied on
/// ([`complete`], [`read_levels`], [`Store::find`]).
fn shown_holds_all(r: &Record) -> bool {
    r.shown_whole && r.shown.as_ref().is_none_or(|(_, _, hosted)| !hosted.unmade() && !hosted.left_out())
}

/// The pieces detiled from a read taken for the levels `new`
/// ([`read_levels`]) are the change's. Where `new` is more than the change
/// brings (a repair), the change brings them all once every piece of them, of
/// each of `slices` slices, is there; until then it brings its own and keeps
/// the others from the texture shown, as before: a read of the whole image
/// is not enough if a piece of it was not detiled. From vodka 65c272d
/// (GPL-3.0-or-later; `record_pieces` there), 2026-12-22.
fn record_pieces(c: &mut Change, new: (u32, u32), slices: u32, pieces: impl IntoIterator<Item = (u32, u32)>) {
    mark_pieces(&mut c.done, pieces);
    if new.1 > c.new.1 && missing_in_range(&c.done, new, slices) == 0 {
        c.new = new;
    }
}

#[cfg(test)]
mod repair_tests;
// The kept textures the trimmer by age lets go (LARP More Better v0.8.1, 2026-12-22).
mod trimmed;
pub(crate) use trimmed::{trim_let_go, trim_offer};
// Nearly empty texture heaps, packed (Darner bfa34126, 6eeac56c, 2026-12-25).
mod compact;
#[cfg(test)]
mod compact_tests;
pub(crate) use compact::minute as heaps_minute;

/// A change's detiled pieces: one mask per slice, a bit for each level
/// (layouts have at most 16 levels; a volume uses slice 0). From vodka
/// 0.8.0 a39824e, after skuza-oss/vodka#2764 by fantastic-candy
/// (GPL-3.0-or-later), in place of a `BTreeSet` of (level, slice) with a
/// node per piece (2026-12-19).
type PieceMasks = Vec<u16>;

/// The most slices a mask is kept for: D3D12's array size limit. A piece
/// of a slice past it is no slice of a layout, and grows nothing.
const MASK_SLICES: usize = 2048;

fn mark_pieces(done: &mut PieceMasks, pieces: impl IntoIterator<Item = (u32, u32)>) {
    for (level, slice) in pieces {
        let Some(bit) = 1u16.checked_shl(level) else { continue };
        let slice = slice as usize;
        if slice >= MASK_SLICES {
            continue;
        }
        if slice >= done.len() {
            done.resize(slice + 1, 0);
        }
        done[slice] |= bit;
    }
}

/// The levels `start..end` as bits. An end of 16 or more takes the top bit
/// in without wrapping.
fn level_mask((start, end): (u32, u32)) -> u16 {
    let from = |level| u16::MAX.checked_shl(level).unwrap_or(0);
    from(start) & !from(end)
}

/// The pieces of levels `levels` over `slices` slices that `done` lacks.
fn missing_in_range(done: &[u16], levels: (u32, u32), slices: u32) -> usize {
    let mask = level_mask(levels);
    let expected = mask.count_ones() as usize * slices as usize;
    let present: usize = done.iter().take(slices as usize).map(|bits| (bits & mask).count_ones() as usize).sum();
    expected - present
}

#[cfg(test)]
mod piece_mask_tests {
    use super::*;

    /// The masks count what a set of (level, slice) counts, over gaps,
    /// repeats, level 15, levels past 15 and 2048 slices.
    #[test]
    fn masks_count_missing_pieces_as_a_set_does() {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % n) as u32
        };
        for _ in 0..200 {
            let slices = [1, 4, 6, 2048][next(4) as usize];
            let (mut masks, mut set) = (PieceMasks::new(), BTreeSet::new());
            for _ in 0..next(300) {
                let piece = (next(18), next(slices as u64 + 2));
                mark_pieces(&mut masks, [piece]);
                set.insert(piece);
            }
            let start = next(16);
            let end = start + next(18 - start as u64);
            let mips = end.min(16);
            let want = (start..mips)
                .flat_map(|level| (0..slices).map(move |slice| (level, slice)))
                .filter(|p| !set.contains(p))
                .count();
            assert_eq!(missing_in_range(&masks, (start, mips), slices), want, "{start}..{mips} x {slices}");
        }
        assert_eq!(level_mask((15, 16)), 0x8000);
        assert_eq!(level_mask((0, 16)), u16::MAX);
        assert_eq!(level_mask((3, 3)), 0);
        let mut far = PieceMasks::new();
        mark_pieces(&mut far, [(0, 5000), (16, 0)]);
        assert!(far.is_empty());
    }
}

/// `D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT`.
const PLACEMENT: u64 = 512;

/// What a buffer's detiling made.
struct Detiled {
    upload: Option<Op>,
    /// The pieces detiled on the card (`Op::GpuUpload`, `CMAC_GPU_DETILE`;
    /// vodka 682ed12, GPL-3.0-or-later, 2026-12-11).
    gpu: Vec<Op>,
    /// The upload memory's mapping, from the start of its buffer (the
    /// footprints' offsets are from there): null with no upload.
    base: *const u8,
    /// The pieces detiled, (level, slice).
    done: Vec<(u32, u32)>,
    /// A level the change brings lies partly in the buffer, or none whole.
    misplaced: bool,
    /// Level 0's slices as plain images, for [`cpu_image`].
    cpu: Vec<(u32, Vec<u8>)>,
    /// Asked for ([`kept_check`]): a hash of each piece detiled, (level,
    /// slice).
    hashes: Vec<((u32, u32), u64)>,
}

/// A hash of a piece detiled into upload memory at `data` (its footprint's
/// offset from there): the bytes of its rows, not the rows' padding.
///
/// # Safety
/// `data` holds the footprint.
unsafe fn piece_hash(data: *const u8, f: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT, rows: u32, row_bytes: u64) -> u64 {
    let mut h = blake3::Hasher::new();
    let (rows, pitch) = (rows as usize, f.Footprint.RowPitch as usize);
    for row in 0..f.Footprint.Depth as usize * rows {
        // SAFETY: the caller's.
        h.update(unsafe { std::slice::from_raw_parts(data.add(f.Offset as usize + row * pitch), row_bytes as usize) });
    }
    let bytes = h.finalize();
    u64::from_le_bytes(bytes.as_bytes()[..8].try_into().expect("eight bytes"))
}

/// The console layout of the description `key` shifted to start at level
/// `first`, as the title shifts it (`desc_rewrite_texture_srv_mip_range`
/// 0x144ECC6C6: the width and the height shifted right by `first`, `first`
/// levels fewer).
fn shifted_layout(key: &[u32; 14], first: u32) -> Option<cmac_formats::texture::Layout> {
    let mut k = *key;
    let width = ((u64::from(k[5]) << 32) | u64::from(k[4])) >> (first & 0x3F);
    k[4] = width as u32;
    k[5] = (width >> 32) as u32;
    k[6] >>= first & 0x1F;
    let levels = ((k[7] >> 16) as u16).wrapping_sub(first as u16);
    k[7] = (k[7] & 0xFFFF) | (u32::from(levels) << 16);
    crate::resource::placed_layout(&k)
}

/// Where the layout puts level `level` of slice `slice` in the range's
/// image: `[start, end)`.
fn place(layout: &cmac_formats::texture::Layout, level: u32, slice: u32) -> (u64, u64) {
    let m = &layout.mips[level as usize];
    let start = u64::from(slice) * layout.slice_size + m.offset;
    let extent = match m.tail {
        Some(_) => layout.alignment,
        None => u64::from(m.pitch) * u64::from(m.rows) * u64::from(layout.desc.element_bytes),
    };
    (start, start + extent)
}

/// The subresource of `hosted` (of `shape`) that holds title level `level`
/// of slice `slice`, if it holds it.
fn subresource(shape: &Shape, hosted: &Hosted, level: u32, slice: u32) -> Option<u32> {
    let (base, held) = shape.levels();
    if level < held.max(base) {
        return None;
    }
    let d = hosted.desc();
    let mips = u32::from(d.MipLevels).max(1);
    let slices = if d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D { 1 } else { u32::from(d.DepthOrArraySize).max(1) };
    (level - base < mips && slice < slices).then_some(slice * mips + level - base)
}

// Rev 6, 2026-12-15: retain only values returned by the one-subresource
// query, never textures, owners, descriptor slots or command lists.
mod footprints;

/// The footprint of subresource `sub` of a texture of description `d`, its
/// rows, the bytes of a row with no padding, and its bytes.
fn footprint(d: &D3D12_RESOURCE_DESC, sub: u32) -> Option<footprints::Value> {
    if crate::rev5::streaming() {
        return footprints::get(d, sub, || query_footprint(d, sub));
    }
    query_footprint(d, sub)
}

fn query_footprint(d: &D3D12_RESOURCE_DESC, sub: u32) -> Option<footprints::Value> {
    // (A test asks with no host, and `crate::host::host` would make the
    // device for it: none there, 2026-12-22.)
    #[cfg(test)]
    let host = crate::host::host_if_initialized()?;
    #[cfg(not(test))]
    let host = crate::host::host()?;
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let (mut rows, mut row_bytes, mut bytes) = (0u32, 0u64, 0u64);
    // SAFETY: outputs for one subresource.
    unsafe {
        host.device.GetCopyableFootprints(
            d,
            sub,
            1,
            0,
            Some(&mut footprint),
            Some(&mut rows),
            Some(&mut row_bytes),
            Some(&mut bytes),
        );
    }
    (bytes != u64::MAX && bytes > 0).then_some((footprint, rows, row_bytes, bytes))
}

/// `layout` with the levels `pieces` names of slice `slice` placed where they
/// lie in a buffer that holds the range's image from `offset`, `len` bytes:
/// one slice of the buffer's size, those levels at their offsets in it (the
/// others at 0, never detiled from it). Its detiling of a level reads the
/// level's bytes where the full layout's would read them in the image.
fn relocated(
    layout: &cmac_formats::texture::Layout,
    slice: u32,
    offset: u64,
    len: u64,
    pieces: &[(u32, u32)],
    shift: u32,
) -> cmac_formats::texture::Layout {
    let mut r = layout.clone();
    r.slices = 1;
    r.slice_size = len;
    r.size = len;
    for (level, m) in r.mips.iter_mut().enumerate() {
        m.offset = if pieces.contains(&(level as u32 + shift, slice)) { place(layout, level as u32, slice).0 - offset } else { 0 };
    }
    r
}

/// Detiles the levels of `new` whose bytes lie whole in a buffer holding the
/// range's image from `offset` (`bytes`) into upload memory, as uploads into
/// `hosted`, of `shape`. A buffer that holds the whole image is detiled by
/// the layout as it is, whatever its kind (a volume's one level set, read
/// whole). A buffer that holds a part of it is cut by the levels' places,
/// for which the layout's slices must be the title's: one after the other,
/// every level of a slice in it (not 3D, thick or several samples).
///
/// `image`: the layout the range's bytes are in and the title level its
/// level 0 is, where that is not the texture's own ([`Range::shifted`]).
/// The bytes detiled are counted in `count`. With `hashes`, each piece
/// detiled is hashed ([`Detiled::hashes`]).
///
/// With `gpu` (2026-12-11, vodka 682ed12 after LarpCity's #5479,
/// `CMAC_GPU_DETILE`): a piece the compute pass can detile
/// (`crate::detile_gpu::supports`) is queued as [`Op::GpuUpload`] with its
/// tiled bytes, unless the title reads the level on its CPU or the pieces are
/// hashed; the rest is detiled here as before.
#[allow(clippy::too_many_arguments)]
fn detile(
    shape: &Shape,
    hosted: &Arc<Hosted>,
    new: (u32, u32),
    offset: u64,
    bytes: &[u8],
    cpu: bool,
    image: Option<&(cmac_formats::texture::Layout, u32)>,
    count: usize,
    hashes: bool,
    gpu: bool,
) -> Detiled {
    let _zone = cmac_tracy::zone!("mips: detile a read");
    let mut d = Detiled {
        upload: None,
        gpu: Vec::new(),
        base: std::ptr::null(),
        done: Vec::new(),
        misplaced: false,
        cpu: Vec::new(),
        hashes: Vec::new(),
    };
    let (layout, shift) = match image {
        Some((layout, shift)) => (layout, *shift),
        None => (shape.layout(), 0),
    };
    let three_d = layout.desc.dimension == cmac_formats::texture::Dimension::Tex3d;
    let len = bytes.len() as u64;
    let end = offset + len;
    let whole = offset == 0 && len >= layout.size;
    if !whole && (layout.thick || three_d || layout.desc.samples != 1) {
        d.misplaced = true;
        return d;
    }
    let slices = if three_d { 1 } else { layout.slices };
    let mut pieces = Vec::new();
    for level in new.0.max(shift)..new.1.min(layout.desc.mips + shift) {
        for slice in 0..slices {
            if whole {
                pieces.push((level, slice));
                continue;
            }
            let (a, b) = place(layout, level - shift, slice);
            if a >= offset && b <= end {
                pieces.push((level, slice));
            } else if a < end && b > offset {
                d.misplaced = true;
            }
        }
    }
    if pieces.is_empty() {
        d.misplaced = true;
        return d;
    }
    // Each piece's footprint in the upload memory, from its start.
    let mut parts = Vec::with_capacity(pieces.len());
    let mut total = 0u64;
    for &(level, slice) in &pieces {
        let Some(sub) = subresource(shape, hosted, level, slice) else {
            d.misplaced = true;
            continue;
        };
        let Some((mut f, rows, row_bytes, n)) = footprint(hosted.desc(), sub) else {
            d.misplaced = true;
            continue;
        };
        total = total.next_multiple_of(PLACEMENT);
        f.Offset = total;
        total += n;
        parts.push((level, slice, sub, f, rows, row_bytes, n));
    }
    if parts.is_empty() {
        return d;
    }
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 682ed12, after LarpCity's
    // #5479 (2026-12-11): loaded textures keep CPU pointers into their upload
    // buffer, and a streamed change needs them only for CPU reads or kept
    // textures' hashes. Every other eligible piece is detiled by compute; a
    // piece whose preparation declines (the switch off, no pass, no room in
    // the scratch arenas) stays here and is detiled by the CPU as before.
    let mut cpu_parts = Vec::new();
    // Rev 5 streamed uploads, 2026-12-15: retain diagnostics only for an
    // eligible GPU request that failed. Ordinary runs allocate no samples.
    let mut misses = Vec::new();
    // The speed plan's CPU detile reasons (p15-a1; counted only with `CMAC_AMD_W0_COUNTERS` on an
    // AMD card): `why` is set where a piece leaves for the CPU and read by nothing else.
    use crate::amd_speed::mips::Why;
    let w0_on = crate::amd_speed::w0::on();
    for (level, slice, sub, f, rows, row_bytes, n) in parts {
        let mut why = Why::Declined;
        let source = (|| {
            if !gpu || cpu || hashes {
                why = Why::not_asked(hashes, cpu);
                return None;
            }
            let m = &layout.mips[(level - shift) as usize];
            if rows != m.height || row_bytes != u64::from(m.width) * u64::from(layout.desc.element_bytes) || f.Footprint.Depth != 1 {
                why = Why::Shape;
                return None;
            }
            why = Why::Range;
            let (start, end) = place(layout, level - shift, slice);
            let start = usize::try_from(start.checked_sub(offset)?).ok()?;
            let end = usize::try_from(end.checked_sub(offset)?).ok()?;
            let source = bytes.get(start..end)?;
            why = Why::Declined;
            let mut miss = None;
            let prepared = crate::detile_gpu::prepare(layout, level - shift, source, f, n, &mut miss);
            if let Some(mut miss) = miss {
                miss.source = source.len() as u64;
                misses.push((level, slice, miss));
            }
            prepared
        })();
        if let Some(prepared) = source {
            d.done.push((level, slice));
            add(count, u64::from(f.Footprint.RowPitch) * u64::from(rows) * u64::from(f.Footprint.Depth));
            d.gpu.push(Op::GpuUpload { into: hosted.clone(), subresource: sub, prepared });
            crate::amd_speed::mips::to_card(w0_on, n);
        } else {
            crate::amd_speed::mips::to_cpu(w0_on, why, n, || crate::amd_speed::mips::declined(layout, level - shift));
            cpu_parts.push((level, slice, sub, f, rows, row_bytes, n));
        }
    }
    if cpu_parts.is_empty() {
        return d;
    }
    // (The CPU's pieces laid out again from the start of their memory.)
    total = 0;
    for p in &mut cpu_parts {
        total = total.next_multiple_of(PLACEMENT);
        p.3.Offset = total;
        total += p.6;
    }
    let parts = cpu_parts;
    // (p15-a1: the CPU's detile time, with the counters on alone.)
    let cpu_began = crate::amd_speed::mips::cpu_began(w0_on);
    let Some((buffer, at, data)) = crate::texevents::upload_memory(total) else {
        // 2026-12-15: distinguish failed CPU staging from zero conversion time.
        for (_, _, miss) in misses {
            miss.report();
        }
        add(NO_UPLOAD, 1);
        return d;
    };
    let mut copies = Vec::with_capacity(parts.len());
    let slices: BTreeSet<u32> = parts.iter().map(|p| p.1).collect();
    for slice in slices {
        // (The title's slice in the layout as it is; the one slice of a
        // relocated one.)
        // Whole reads already use the full layout. Borrow it instead of
        // cloning its mip metadata once per array/cube slice.
        let relocated_layout;
        let (r, in_layout) = if whole {
            (layout, slice)
        } else {
            relocated_layout = relocated(layout, slice, offset, len, &pieces, shift);
            (&relocated_layout, 0)
        };
        // (Each piece's bytes as a seventh field: vodka 682ed12, 2026-12-11.)
        let these: Vec<&(u32, u32, u32, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, u32, u64, u64)> =
            parts.iter().filter(|p| p.1 == slice).collect();
        // Level 0 the title's CPU reads is detiled once, into its tight CPU
        // image, and that copied into the upload rows (vodka 0.8.1, 3377e4e).
        let mut cpu_image = None;
        let mut detile_parts: Vec<crate::texture::Part> = Vec::with_capacity(these.len());
        for &&(mip, _, _, footprint, rows, row_bytes, n) in &these {
            let part = crate::texture::Part { mip: mip - shift, slice: in_layout, footprint, rows };
            if cpu && mip == 0 && shift == 0 && cpu_image.is_none() {
                // SAFETY: the upload memory holds `n` bytes at this part's
                // offset, which no other part overlaps.
                let upload = unsafe {
                    std::slice::from_raw_parts_mut(data.add(footprint.Offset as usize).cast::<std::mem::MaybeUninit<u8>>(), n as usize)
                };
                cpu_image = cpu_mip0(r, bytes, &part, row_bytes, upload);
                if cpu_image.is_some() {
                    continue;
                }
            }
            detile_parts.push(part);
        }
        // 2026-12-15: a single slice can mix fallbacks with CPU-only mips.
        // Trace the former separately in the same order, stopping at the
        // first conversion error just as detile_into does for a batch.
        let converted = if detile_parts.is_empty() {
            true
        } else if misses.is_empty() {
            crate::texture::detile_into(r, bytes, data, &detile_parts)
        } else {
            detile_parts.iter().all(|part| {
                let convert = || crate::texture::detile_into(r, bytes, data, std::slice::from_ref(part));
                let key = (part.mip + shift, slice);
                match misses.iter_mut().find(|m| (m.0, m.1) == key) {
                    Some((_, _, miss)) => miss.time(convert),
                    None => convert(),
                }
            })
        };
        if !converted {
            add(NOT_DETILED, 1);
            continue;
        }
        for &&(level, slice, sub, f, rows, row_bytes, _) in &these {
            d.done.push((level, slice));
            if hashes {
                // SAFETY: the upload memory holds the footprint, written by
                // the detiling just now.
                d.hashes.push(((level, slice), unsafe { piece_hash(data, &f, rows, row_bytes) }));
            }
            add(count, u64::from(f.Footprint.RowPitch) * u64::from(rows) * u64::from(f.Footprint.Depth));
            if count == DETILED_BYTES {
                add(CPU_DETILED_BYTES, u64::from(f.Footprint.RowPitch) * u64::from(rows) * u64::from(f.Footprint.Depth));
            }
            let mut f = f;
            f.Offset += at;
            copies.push((sub, f));
        }
        // The title's CPU reads level 0: a plain image of it, tight rows
        // (published only once every level of the slice converted).
        if let Some(image) = cpu_image {
            d.cpu.push((slice, image));
        } else if cpu && these.iter().any(|p| p.0 == 0) {
            let m = &layout.mips[0];
            let row_bytes = m.width as usize * layout.desc.element_bytes as usize;
            let mut image = vec![0u8; row_bytes * m.height as usize];
            let slice_bytes = image.len();
            if r.detile(bytes, 0, in_layout, &mut image, row_bytes, slice_bytes).is_ok() {
                d.cpu.push((slice, image));
            }
        }
    }
    crate::amd_speed::mips::cpu_took(cpu_began);
    // 2026-12-15: report attempted conversions and any skipped after an error.
    for (_, _, miss) in misses {
        miss.report();
    }
    if !copies.is_empty() {
        d.upload = Some(Op::Upload { into: hosted.clone(), buffer, copies });
        d.base = data.wrapping_sub(at as usize).cast_const();
    }
    d
}

/// A CPU reader needs tight element rows (block rows for BC): level 0 is
/// detiled once into cached memory, and the same rows are copied into the
/// upload footprint. Volumes, multisampled and other footprints take the
/// usual path (`None`). From vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later)
/// 3377e4e, after EmanuelErnesto's larp-more-better#219 (GPL-3.0-or-later).
fn cpu_mip0(
    layout: &cmac_formats::texture::Layout,
    tiled: &[u8],
    part: &crate::texture::Part,
    row_bytes: u64,
    upload: &mut [std::mem::MaybeUninit<u8>],
) -> Option<Vec<u8>> {
    let m = layout.mips.first()?;
    let f = part.footprint.Footprint;
    let pitch = f.RowPitch as usize;
    let row = m.width as usize * layout.desc.element_bytes as usize;
    if layout.desc.dimension == cmac_formats::texture::Dimension::Tex3d
        || layout.desc.samples != 1
        || f.Depth != 1
        || part.rows != m.height
        || row_bytes != row as u64
        || pitch < row
        || m.height == 0
        || row == 0
    {
        return None;
    }
    // A copyable footprint need not include padding after its last row.
    let rows = m.height as usize;
    let span = (rows - 1).checked_mul(pitch)?.checked_add(row)?;
    let dst = upload.get_mut(..span)?;
    let len = row.checked_mul(rows)?;
    let mut image = vec![0; len];
    layout.detile(tiled, 0, part.slice, &mut image, row, len).ok()?;
    for (i, src) in image.chunks_exact(row).enumerate() {
        let out = &mut dst[i * pitch..i * pitch + row];
        // SAFETY: `out` and `src` are both `row` bytes and do not overlap.
        unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), out.as_mut_ptr().cast::<u8>(), row) };
    }
    Some(image)
}

// Rev 7, 2026-12-15: adapted from vodka (skuza-oss/vodka, GPL-3.0-or-later)
// #1703, 50929d9, 1d57b5b and 4ea394e. A published CPU image is immutable.
// CMAC also uses the CPU-read flag to exclude the GPU path. Keep that
// exclusion even after the image is complete, including later mip changes.
struct CpuWork {
    image: bool,
    gpu: bool,
}

impl CpuWork {
    fn new(read: bool, published: bool, stream: bool) -> Self {
        Self { image: read && !(stream && published), gpu: !read }
    }
}

/// 2026-12-15: check again under the mip record lock, before inserting
/// even one late slice. No coverage, hash or completion order depends on it.
fn commit_cpu_slices(
    read: bool,
    image: &mut Option<CpuImage>,
    slices: &mut BTreeMap<u32, Vec<u8>>,
    incoming: Vec<(u32, Vec<u8>)>,
    stream: bool,
    finish: impl FnOnce(&mut BTreeMap<u32, Vec<u8>>) -> Option<CpuImage>,
) {
    if stream && (!read || image.is_some()) {
        return;
    }
    for (slice, bytes) in incoming {
        slices.insert(slice, bytes);
    }
    if read && image.is_none() {
        *image = finish(slices);
    }
}

/// 2026-12-15: preserve slice order and reuse the first vector. A single
/// slice needs no intermediate allocation before conversion to Arc.
fn join_cpu_slices(mut slices: BTreeMap<u32, Vec<u8>>) -> Vec<u8> {
    let Some((_, mut out)) = slices.pop_first() else { return Vec::new() };
    out.reserve_exact(slices.values().map(Vec::len).sum());
    for slice in slices.into_values() {
        out.extend_from_slice(&slice);
    }
    out
}

/// The plain image of level 0 of `shape`'s layout once each slice was detiled.
fn cpu_image_of(slices: &mut BTreeMap<u32, Vec<u8>>, shape: &Shape, stream: bool) -> Option<CpuImage> {
    let layout = shape.layout();
    if (slices.len() as u32) < layout.slices {
        return None;
    }
    let m = layout.mips.first()?;
    let slices = std::mem::take(slices);
    let bytes: Vec<u8> = if stream { join_cpu_slices(slices) } else { slices.into_values().flatten().collect() };
    Some(CpuImage {
        bytes: bytes.into(),
        width: layout.desc.width,
        height: layout.desc.height,
        depth: layout.slices,
        row_bytes: m.width * layout.desc.element_bytes,
        rows: m.height,
    })
}

#[cfg(test)]
mod cpu_image_tests {
    use super::*;

    // 2026-12-15: skipping the redundant CPU image cannot move a
    // CPU-readable texture to the GPU or interfere with a normal upload.
    #[test]
    fn published_cpu_image_never_changes_gpu_eligibility() {
        for stream in [false, true] {
            for published in [false, true] {
                let cpu = CpuWork::new(true, published, stream);
                assert_eq!(cpu.image, !(stream && published));
                assert!(!cpu.gpu);
                let gpu = CpuWork::new(false, published, stream);
                assert!(gpu.gpu && !gpu.image);
            }
        }
    }

    // 2026-12-15: finish out of order and let a second worker return
    // after publication. Only the first complete result may survive.
    #[test]
    fn late_slice_cannot_reopen_or_replace_the_first_cpu_image() {
        let mut slices = BTreeMap::new();
        let mut image = None;
        let finish = |slices: &mut BTreeMap<u32, Vec<u8>>| {
            (slices.len() == 2).then(|| CpuImage {
                bytes: join_cpu_slices(std::mem::take(slices)).into(),
                width: 2, height: 1, depth: 2, row_bytes: 2, rows: 1,
            })
        };
        commit_cpu_slices(false, &mut image, &mut slices, vec![(0, vec![7])], true, |_| panic!("CPU disabled"));
        assert!(slices.is_empty());
        commit_cpu_slices(true, &mut image, &mut slices, vec![(1, vec![3, 4])], true, finish);
        assert!(image.is_none());
        commit_cpu_slices(true, &mut image, &mut slices, vec![(0, vec![1, 2])], true, finish);
        let held = image.as_ref().unwrap().bytes.clone();
        commit_cpu_slices(true, &mut image, &mut slices, vec![(0, vec![9])], true, |_| panic!("late publish"));
        assert!(slices.is_empty());
        assert!(Arc::ptr_eq(&held, &image.unwrap().bytes));
        assert_eq!(&*held, &[1, 2, 3, 4]);
    }

    #[test]
    fn single_slice_reuses_its_storage_and_empty_is_safe() {
        let one = vec![1, 2, 3];
        let at = one.as_ptr();
        let joined = join_cpu_slices(BTreeMap::from([(0, one)]));
        assert_eq!(joined.as_ptr(), at);
        assert_eq!(joined, [1, 2, 3]);
        assert!(join_cpu_slices(BTreeMap::new()).is_empty());
    }
}

/// Completes `r`'s changes that are complete, oldest first: each only once
/// the one before it is.
fn advance(store: &mut Store, handle: u64, r: &mut Record) {
    advance_with(store, handle, r, exchange);
}

/// [`advance`], with what shows a completed change's texture at the handle
/// after its ops: [`exchange`], or a test's own, which has no registry and
/// no drain (as vodka's `advance_with`, 2026-12-22).
fn advance_with(
    store: &mut Store,
    handle: u64,
    r: &mut Record,
    mut show: impl FnMut(u64, &Record, u32, Arc<Shape>, Arc<Hosted>, Vec<Op>),
) {
    while r.changes.front().is_some_and(|c| c.issued && c.open == 0) {
        let Some(c) = r.changes.pop_front() else { break };
        complete(store, handle, r, c, &mut show);
    }
}

/// The change `c` of `handle` is complete: the levels it keeps are copied on
/// the card from the texture the handle shows into its own, which the
/// handle shows from now on, and the drain makes the slots showing the
/// handle again after those copies. Its texture enters the store if it
/// holds every piece of its levels; the texture shown before is let go
/// ([`Store::release`]). A change found in the store shows its texture with
/// no copy (module comment, "Kept textures": the order). `show`:
/// [`exchange`] ([`advance_with`]).
fn complete(
    store: &mut Store,
    handle: u64,
    r: &mut Record,
    c: Change,
    show: &mut impl FnMut(u64, &Record, u32, Arc<Shape>, Arc<Hosted>, Vec<Op>),
) {
    let (Some(shape), Some(hosted)) = (c.shape, c.hosted) else { return };
    if c.found {
        let Some(name) = c.name else { return };
        // The texture it shows already: the change's hold is let go.
        if r.shown.as_ref().is_some_and(|(_, _, h)| Arc::ptr_eq(h, &hosted)) {
            store.release(name, &hosted);
            return;
        }
        show(handle, r, c.first, shape.clone(), hosted.clone(), Vec::new());
        if let (Some(old_name), Some((_, _, old))) = (r.shown_name, &r.shown) {
            store.release(old_name, old);
        }
        r.shown = Some((c.first, shape, hosted));
        (r.shown_name, r.shown_whole, r.shown_hashes) = (Some(name), true, c.found_hashes);
        return;
    }
    let layout = shape.layout();
    let slices = if layout.desc.dimension == cmac_formats::texture::Dimension::Tex3d { 1 } else { layout.slices };
    let missing = missing_in_range(&c.done, (c.new.0, c.new.1.min(layout.desc.mips)), slices);
    if missing > 0 {
        premise(PLACE, || {
            format!(
                "handle {handle:#x}: {missing} of the (level, slice) pieces of levels {}..{} it brings were in no read \
                 whole: not uploaded",
                c.new.0, c.new.1
            )
        });
    }
    // The levels it holds already, with nothing brought: no change.
    if c.new.0 == c.new.1 && r.shown.as_ref().is_some_and(|(first, ..)| *first == c.first) {
        return;
    }
    // Whether it will hold every piece of its levels, and their hashes.
    let mut whole = missing == 0;
    let mut hashes = c.hashes;
    let mut ops = Vec::new();
    let kept: Vec<u32> = (c.first..layout.desc.mips).filter(|l| !(c.new.0..c.new.1).contains(l)).collect();
    if !kept.is_empty() {
        match &r.shown {
            Some((_, old_shape, old)) => {
                // (Whole by its count, and by the drains' word:
                // [`shown_holds_all`], 2026-12-22.)
                whole &= shown_holds_all(r);
                let mut subresources = Vec::new();
                let mut lacking = 0;
                let mut bytes = 0;
                // 2026-12-15: preserved levels are copied by subresource.
                // Their byte count only feeds the diagnostic counter, whose
                // add() is a no-op in a normal build.
                let count_bytes = cfg!(feature = "diagnostics") || !crate::rev5::streaming();
                for &level in &kept {
                    for slice in 0..slices {
                        match (subresource(old_shape, old, level, slice), subresource(&shape, &hosted, level, slice)) {
                            (Some(from), Some(to)) => {
                                subresources.push((from, to));
                                if count_bytes {
                                    bytes += footprint(hosted.desc(), to).map_or(0, |f| f.3);
                                }
                                if let Some(&h) = r.shown_hashes.as_ref().and_then(|h| h.get(&(level, slice))) {
                                    hashes.insert((level, slice), h);
                                }
                            }
                            _ => lacking += 1,
                        }
                    }
                }
                if lacking > 0 {
                    whole = false;
                    premise(PLACE, || format!("handle {handle:#x}: {lacking} pieces of the levels it keeps are not in its texture"));
                }
                add(CARD_COPIES, subresources.len() as u64);
                add(CARD_BYTES, bytes);
                if !subresources.is_empty() {
                    ops.push(Op::Copy { from: old.clone(), into: hosted.clone(), subresources });
                }
            }
            None => {
                whole = false;
                premise(PLACE, || {
                    format!("handle {handle:#x} keeps levels {kept:?} it never held (its first change brought none): not uploaded")
                });
            }
        }
    }
    show(handle, r, c.first, shape.clone(), hosted.clone(), ops);
    let hashes = kept_check().then(|| Arc::new(hashes));
    let indexed = match c.name {
        Some(name) if whole => store.enter(name, r.key, &hosted, hashes.clone()).then_some(name),
        _ => None,
    };
    if let (Some(old_name), Some((_, _, old))) = (r.shown_name, &r.shown) {
        store.release(old_name, old);
    }
    r.shown = Some((c.first, shape, hosted));
    (r.shown_name, r.shown_whole, r.shown_hashes) = (indexed, whole, hashes);
}

/// `hosted` (of `shape`, from title level `first`) is `handle`'s texture
/// from now on, after `ops`: the registry's entry and the ops under the
/// queue's lock, so a drain takes both or neither (its making of the
/// handle's slots finds the new entry). A texture no drain has sent waits
/// behind the handle's entry until the drain that takes these ops has
/// sent them (`crate::texevents::handle_shows`, `handle_sent`): that drain
/// finds it waiting, as the registry has it before the ops are queued.
fn exchange(handle: u64, r: &Record, first: u32, shape: Arc<Shape>, hosted: Arc<Hosted>, mut ops: Vec<Op>) {
    ops.push(Op::Shows { handle, hosted: hosted.clone() });
    add(EXCHANGED, 1);
    let mut queued = OPS.lock().unwrap_or_else(|e| e.into_inner());
    crate::texevents::handle_shows(handle, r.key, first, shape, hosted);
    queued.extend(ops);
}

/// A plain image of a texture's level ([`cpu_image`]: level 0;
/// [`level_image`]: the level asked for): tight rows (of blocks for a
/// block-compressed format), slices in order.
#[derive(Clone, Debug)]
pub struct CpuImage {
    pub bytes: std::sync::Arc<[u8]>,
    /// The level's width and height in texels, and its depth (a volume's)
    /// or slices.
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    /// The bytes of one row (of blocks) in `bytes`, and the rows of a slice.
    pub row_bytes: u32,
    pub rows: u32,
}

/// The plain image of level 0 kept for a handle handed out with
/// [`Range::cpu_read`]; none while level 0 has not been detiled for it.
pub fn cpu_image(handle: u64) -> Option<CpuImage> {
    with_mips(|m| match mip_record(m, handle) {
        Ok(r) => r.cpu_image.clone(),
        Err(kind) => {
            premise(kind, || format!("cpu_image({handle:#x})"));
            None
        }
    })
}

// ---------------------------------------------------------------------------
// Kept textures (module comment).

/// Frames after a drop when its bytes are taken to be free space of the
/// heaps by the allocator's own count: the slots that showed the texture keep it for up to
/// `crate::texevents`' two frames of linger, and its memory goes when the
/// submissions running at the drop have finished (`crate::host::retire`).
const GOING_FRAMES: u64 = 3;

/// A texture of the store.
struct Stored {
    hosted: Arc<Hosted>,
    /// The description it is of: a name found with another is not taken.
    key: [u32; 14],
    /// The handles that show it and the open changes that took it; none:
    /// kept, at `since` in [`Store::kept`], of `bytes`.
    users: u32,
    since: u64,
    bytes: u64,
    /// When it became kept (`crate::host::moment`), for the trimmer by age
    /// (`crate::cardmem::trim`), and whether that let a texture of the name
    /// go before and it was asked for again. 2026-12-22.
    kept_at: u64,
    back: bool,
    /// With [`kept_check`]: its pieces' hashes.
    hashes: Option<Arc<Hashes>>,
}

/// Every complete mip texture on the card by its name (module comment,
/// "Kept textures"). Under the handles' lock.
#[derive(Default)]
struct Store {
    by_name: HashMap<Name, Stored>,
    /// The kept side, least recently kept first: by when, the name.
    kept: BTreeMap<u64, Name>,
    tick: u64,
    kept_bytes: u64,
    /// Bytes dropped that the system may count still: submissions started
    /// and the frame at the drop, the bytes.
    going: VecDeque<(u64, u64, u64)>,
    /// The frame of the last look at the card's memory ([`Store::trim`]),
    /// and with `CMAC_KEPT_FOLLOW` the look's number (2026-12-22).
    looked: u64,
    looked_at: u64,
    /// The names the trimmer by age let go, for its count of what was asked
    /// for again (`trimmed.rs`, 2026-12-22).
    trimmed: trimmed::Names,
    /// The most kept, as found at that look ([`kept_limit`]); none: as the
    /// budget leaves (2026-12-07).
    limit: Option<u64>,
}

impl Store {
    /// The texture of `name` for a change of a handle of description `key`
    /// (texinfo `texinfo`, for the premise), now one of its users, with its
    /// hashes; none: not on the card (counted).
    fn find(&mut self, name: Name, key: &[u32; 14], texinfo: usize) -> Option<(Arc<Hosted>, Option<Arc<Hashes>>)> {
        let Some(s) = self.by_name.get_mut(&name) else {
            add(NOT_FOUND, 1);
            crate::amd_speed::mips::missed(name.words());
            self.trimmed.asked(name);
            return None;
        };
        if s.key != *key {
            let other = s.key;
            premise(KEPT_OTHER_DESC, || {
                format!("{name:?} (texinfo {texinfo:#x}) asked for with description {key:x?}; the store's is of {other:x?}")
            });
            add(NOT_FOUND, 1);
            crate::amd_speed::mips::missed(name.words());
            return None;
        }
        // (Nor one a drain left a copy out of: counted whole when it entered,
        // with levels never written, `Hosted::left_out`. The change reads its
        // levels and makes a texture of its own, as for one never made.
        // 2026-12-22.)
        if s.hosted.unmade() || s.hosted.left_out() {
            add(NOT_FOUND, 1);
            crate::amd_speed::mips::missed(name.words());
            return None;
        }
        if s.users == 0 {
            self.kept.remove(&s.since);
            self.kept_bytes = self.kept_bytes.saturating_sub(s.bytes);
            add(FROM_KEPT, 1);
        } else {
            add(FROM_SHOWN, 1);
        }
        s.users += 1;
        Some((s.hosted.clone(), s.hashes.clone()))
    }

    /// `hosted`, a complete texture of `name` that a handle shows from now
    /// on, made by a change that was not found: the store's, with that
    /// handle its user, unless a texture of the name has users already (it
    /// was read again while another was on its way: shown, not indexed). A
    /// kept one of the name is dropped for it.
    fn enter(&mut self, name: Name, key: [u32; 14], hosted: &Arc<Hosted>, hashes: Option<Arc<Hashes>>) -> bool {
        if let Some(s) = self.by_name.get(&name) {
            if s.users > 0 {
                add(NOT_INDEXED, 1);
                return false;
            }
            self.kept.remove(&s.since);
            self.kept_bytes = self.kept_bytes.saturating_sub(s.bytes);
            add(SUPERSEDED, 1);
        }
        let back = self.trimmed.made(name);
        crate::amd_speed::mips::entered(name.words());
        self.by_name.insert(name, Stored { hosted: hosted.clone(), key, users: 1, since: 0, bytes: 0, kept_at: 0, back, hashes });
        true
    }

    /// One user of `name`'s texture `hosted` lets it go (a handle released,
    /// another texture shown in its place, a found change discarded). With
    /// none left it is kept, if the host made it; else it leaves the store.
    fn release(&mut self, name: Name, hosted: &Arc<Hosted>) {
        let Some(s) = self.by_name.get_mut(&name).filter(|s| Arc::ptr_eq(&s.hosted, hosted)) else { return };
        s.users = s.users.saturating_sub(1);
        if s.users > 0 {
            return;
        }
        // (Nor is one kept that a drain left a copy out of: [`Store::find`]
        // gives it to nobody. 2026-12-22.)
        let Some(bytes) = s.hosted.bytes().filter(|_| !s.hosted.left_out()) else {
            self.by_name.remove(&name);
            return;
        };
        self.tick += 1;
        (s.since, s.bytes, s.kept_at) = (self.tick, bytes, crate::host::moment());
        self.kept.insert(self.tick, name);
        self.kept_bytes += bytes;
        add(KEPT_ENTERED, 1);
        self.trim();
    }

    /// Drops kept textures, least recently kept first, until the host
    /// textures' heaps have the free space the card's budget asks for
    /// (module comment, "The limit"; the bytes dropped whose textures may
    /// not have gone yet count as free). With no budget reported, nothing
    /// is kept. The card is queried once a frame. The ceiling is enforced
    /// at every keep because a frame can release tens of textures.
    fn trim(&mut self) {
        if self.kept.is_empty() {
            return;
        }
        let frame = crate::frame::current();
        // With `CMAC_KEPT_FOLLOW` a new look inside a long frame (a load) counts as a new frame does
        // (vodka v0.9.0 7b6aca2, skuza-oss/vodka, GPL-3.0-or-later; 2026-12-22).
        let follow = crate::cardmem::kept_follow();
        if self.looked == frame && (!follow || self.looked_at == crate::cardmem::sample_id()) {
            // A ceiling holds at every keep: a frame keeps tens of textures
            // (LarpCity upstream #1256, 2026-12-07; none unless asked).
            self.trim_to_limit(frame);
            return;
        }
        self.looked = frame;
        let finished = crate::host::finished();
        self.going.retain(|&(started, at, _)| finished < started || frame < at + GOING_FRAMES);
        let figures = crate::cardmem::figures();
        // (Read after the figures: a look this asking took is the one held to.)
        self.looked_at = crate::cardmem::sample_id();
        let Some(f) = (if follow { crate::cardmem::pressure_figures(figures) } else { figures }) else {
            premise(KEPT_NO_BUDGET, || {
                "the system reports no budget for the card's memory: nothing is kept, or up to CMAC_KEPT_MIPS_MB if set"
                    .into()
            });
            self.limit = kept_cap();
            self.trim_to_limit(frame);
            return;
        };
        // Not less frame generation's burst room: charged here too it drains textures that can be used
        // again before the ordinary margin is reached (vodka v0.9.0 efeaa2a, #4993; 2026-12-22).
        let target = if follow { f.base_target() } else { f.target() };
        // The speed plan's p17-a4: on an AMD card of 20 GB or more, with CMAC_AMD_KEPT_MIPS_DEFAULT,
        // a larger ceiling where CMAC_KEPT_MIPS_MB is not set (off: `None`, the ceiling as before).
        // np-keptlive: with CMAC_AMD_KEPT_MIPS_LIVE (AMD only) that ceiling gives way to the old one
        // while the room (the free budget and the heaps' holes) is short (`amd_speed::mips::kept_live`;
        // off: as given). Where CMAC_KEPT_MIPS_MB wins it only says, once, that it is not acting.
        let cap = match kept_cap() {
            Some(asked) => {
                crate::amd_speed::mips::kept_live::note_idle(true);
                Some(asked)
            }
            None => crate::amd_speed::mips::kept_live::ceiling(
                crate::amd_speed::mips::kept_default::cap(ceiling_asked()),
                || crate::amd_speed::mips::kept_live::Room {
                    free: target.saturating_sub(f.used).saturating_sub(f.reserve()),
                    holes: free_block_bytes(
                        credits_holes(crate::host::host().map_or(0, |h| h.adapter_memory())),
                        crate::texheap::bytes,
                    )
                    .unwrap_or(0),
                },
                || kept_limit(target, None, ceiling_asked()),
            ),
        };
        // (2.2.5 merge, 2026-12-28: the near-budget ceiling, `kept_limit_near`, on every card but AMD's,
        // whose ceiling is the speed plan's above and gives way by its own room test.)
        let limit = kept_limit(target, cap, ceiling_asked());
        self.limit = if crate::amd_speed::amd() {
            limit
        } else {
            kept_limit_near(limit, f.used > crate::pager::hold::line(f.budget))
        };
        self.trim_to_limit(frame);
        let finished = crate::host::finished();
        self.going.retain(|&(started, at, _)| finished < started || frame < at + GOING_FRAMES);
        let going: u64 = self.going.iter().map(|g| g.2).sum();
        let asked = f.used.saturating_add(f.reserve()).saturating_sub(target);
        if asked == 0 {
            return;
        }
        // 2026-12-19: the heaps' holes count as free only where [`credits_holes`] (larp-more-better
        // v0.7.0 through recompdev/tequila f4227ff; `CMAC_KEPT_HOLES`).
        let dedicated = crate::host::host().map_or(0, |h| h.adapter_memory());
        let Some(holes) = free_block_bytes(credits_holes(dedicated), crate::texheap::bytes) else { return };
        let mut free = holes + going;
        while free < asked {
            let Some(bytes) = self.drop_oldest(frame, crate::amd_speed::mips::Cause::Budget) else { break };
            free += bytes;
        }
    }

    /// Drops the least recently kept until the store is within its ceiling
    /// ([`kept_limit`]); nothing without one (2026-12-07).
    fn trim_to_limit(&mut self, frame: u64) {
        let Some(limit) = self.limit else { return };
        while self.kept_bytes > limit {
            if self.drop_oldest(frame, crate::amd_speed::mips::Cause::Limit).is_none() {
                break;
            }
        }
    }

    /// The least recently kept texture leaves the store for `cause`
    /// (counted): its bytes, none with nothing kept.
    fn drop_oldest(&mut self, frame: u64, cause: crate::amd_speed::mips::Cause) -> Option<u64> {
        let (_, name) = self.kept.pop_first()?;
        self.leave(name, frame, cause).map(|s| s.bytes)
    }

    /// The kept textures that lie in `heaps` leave the store (`compact.rs`;
    /// Darner bfa34126, 2026-12-25, and the next with it).
    fn drop_from(&mut self, frame: u64, heaps: &[u64]) {
        let there: Vec<u64> = self
            .kept
            .iter()
            .filter(|(_, name)| self.by_name.get(name).is_some_and(|s| heaps.contains(&s.hosted.heap())))
            .map(|(&since, _)| since)
            .collect();
        for since in there {
            if let Some(name) = self.kept.remove(&since) {
                self.leave(name, frame, crate::amd_speed::mips::Cause::Budget);
            }
        }
    }

    /// Takes the heaps that hold a kept texture out of `heaps`.
    fn leave_kept(&self, heaps: &mut Vec<u64>) {
        let with: BTreeSet<u64> =
            self.kept.values().filter_map(|name| self.by_name.get(name)).map(|s| s.hosted.heap()).collect();
        heaps.retain(|heap| !with.contains(heap));
    }

    /// Kept texture `name`, out of [`Store::kept`] already, leaves the store
    /// (counted). (Out of [`Store::drop_oldest`] for `trimmed.rs`, 2026-12-22.)
    /// `cause` is for the speed plan's split of the drops (p17-a1; counted
    /// only with `CMAC_AMD_W0_COUNTERS` on an AMD card).
    fn leave(&mut self, name: Name, frame: u64, cause: crate::amd_speed::mips::Cause) -> Option<Stored> {
        let s = self.by_name.remove(&name)?;
        crate::amd_speed::mips::dropped(cause, name.words(), s.bytes);
        self.kept_bytes = self.kept_bytes.saturating_sub(s.bytes);
        self.going.push_back((crate::host::started(), frame, s.bytes));
        add(DROPPED, 1);
        add(DROPPED_BYTES, s.bytes);
        crate::cardmem::add(crate::cardmem::KEPT_DROPPED, 1);
        crate::cardmem::add(crate::cardmem::KEPT_DROPPED_BYTES, s.bytes);
        Some(s)
    }
}

/// The most the store of kept mip levels holds, for a card memory target of
/// `target` bytes: `cap` (`CMAC_KEPT_MIPS_MB`) where set; else, with
/// `ceiling` (`CMAC_KEPT_MIPS_CEILING=1`), a twenty-fourth of the target,
/// 128 to 512 MiB; else none, and only the card's budget trims it, as
/// before. Ported 2026-12-07 from LarpCity upstream #1256 (by way of
/// dingus-schmingus 17c6f84, GPL-3.0-or-later), where the ceiling is the
/// default: on 8 to 12 GB cards the store grew to the budget's edge, since
/// the heaps' free space counts holes no texture fits. On by default since
/// 2026-12-09, as in cmac: a friend's 8 GB card held 1.1 to 1.5 GB of kept
/// levels with its memory full (cmac's ceiling there: 300 MB), and the user
/// asked for cmac's own where nothing speaks against it. Mudskipper keeps no
/// mip levels, so it has no twin.
///
/// Under a target of 6 GiB it is a forty-eighth, 64 to 128 MiB, so that levels nobody uses do not crowd a
/// 6 GB card. From Darner 5353ce58 (GPL-3.0-or-later), 2026-12-25.
fn kept_limit(target: u64, cap: Option<u64>, ceiling: bool) -> Option<u64> {
    cap.or_else(|| {
        ceiling.then(|| match target {
            t if t < 6 << 30 => (t / 48).clamp(64 << 20, 128 << 20),
            t => (t / 24).clamp(128 << 20, 512 << 20),
        })
    })
}

/// The most kept while the card is about to go over its budget.
const KEPT_NEAR: u64 = 128 << 20;

/// [`kept_limit`] with the card about to go over what Windows allows it (`near`, `crate::pager::hold::line`):
/// from there on the title's own pool gives way, and levels nobody shows go before levels it shows. Not all
/// of them: with the store drained an 8 GB card had three times the hitches ([`credits_holes`]). 2026-12-26.
fn kept_limit_near(limit: Option<u64>, near: bool) -> Option<u64> {
    if near { Some(limit.map_or(KEPT_NEAR, |l| l.min(KEPT_NEAR))) } else { limit }
}

#[cfg(test)]
mod kept_near_tests {
    use super::{KEPT_NEAR, kept_limit, kept_limit_near};

    #[test]
    fn levels_nobody_shows_go_before_the_pool_does() {
        let own = kept_limit(10_700 << 20, None, true);
        assert_eq!(own, Some((10_700 << 20) / 24));
        assert_eq!(kept_limit_near(own, false), own);
        assert_eq!(kept_limit_near(own, true), Some(KEPT_NEAR));
        // A lower limit stays, and a store with none gets one only there.
        assert_eq!(kept_limit_near(Some(64 << 20), true), Some(64 << 20));
        assert_eq!(kept_limit_near(None, false), None);
        assert_eq!(kept_limit_near(None, true), Some(KEPT_NEAR));
    }
}

/// `CMAC_MIPS_PRECREATE` (on unless `0`, `off`, `false` or `no`): the host texture of a mip handle or a
/// loaded texture is made by the thread that detiled its bytes, with no lock held, and is there when the
/// next submission records the copies into it (`Host::mips_send`). Off, that submission makes each one,
/// on the thread the frame waits for, as before. From LARP More Better v0.8.1 (commit 82a3657,
/// GPL-3.0-or-later), `crates/larp-gpu/src/mips.rs` `LARP_MIPS_PRECREATE`, with its default; 2026-12-22.
fn precreate() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = parse_precreate(std::env::var("CMAC_MIPS_PRECREATE").ok().as_deref());
        tracing::info!(on, "streamed textures: made by the thread that read them, before the submission that fills them (CMAC_MIPS_PRECREATE)");
        on
    })
}

fn parse_precreate(value: Option<&str>) -> bool {
    value.is_none_or(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// `CMAC_KEPT_MIPS_MB=<MiB>` ([`kept_limit`]); not set or not a number: none.
fn kept_cap() -> Option<u64> {
    static CAP: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| parse_kept_cap(std::env::var("CMAC_KEPT_MIPS_MB").ok().as_deref()))
}

fn parse_kept_cap(value: Option<&str>) -> Option<u64> {
    let mb = value?.trim().parse::<u64>().ok()?;
    Some(mb.min(1 << 20) << 20)
}

/// The ceiling ([`kept_limit`]): on unless `CMAC_KEPT_MIPS_CEILING=0`
/// (cmac's default since #1256; on here since 2026-12-09, it was asked for
/// by `=1` before).
fn ceiling_asked() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| ceiling_on(std::env::var_os("CMAC_KEPT_MIPS_CEILING").as_deref()))
}

/// Whether a `CMAC_KEPT_MIPS_CEILING` value leaves the ceiling on: all but
/// `0` (2026-12-09).
fn ceiling_on(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_none_or(|v| v.to_str().is_none_or(|s| s.trim() != "0"))
}

/// Cards with at least this much memory (16 GB parts, which report a little under 16 GiB)
/// credit the holes in the host textures' heaps as free when over budget, as before.
const HOLES_CREDIT_VRAM: u64 = 15 << 30;

/// Whether the holes in the host textures' heaps count as free when the card is over budget
/// ([`Store::trim`]). A hole in a heap still in use lowers no use the budget sees, so on an 8
/// to 12 GiB card crediting it left the card over budget with kept levels still held (the
/// vehicles' textures thrashed at 10.5-13.0 of 10.3 GB). With no adapter size known, the holes
/// are credited, as before.
///
/// On every card since 2026-12-22: vodka (v0.9.0, GPL-3.0-or-later) had the rule by card size too,
/// measured it on an 8 GB card (2d46a58, 3c50204: 4% fewer frames and three times the hitches, the
/// kept textures drained) and turned the credit back on for all.
/// `CMAC_KEPT_HOLES` (read once): unset, `1`/`on` credits them on every card,
/// `0`/`off` on none, `auto` goes by the card, as before that day. 2026-12-19, from larp-more-better v0.7.0
/// (GPL-3.0-or-later) through recompdev/tequila f4227ff (GPL-3.0), which ships it on.
fn credits_holes(dedicated: u64) -> bool {
    static ASKED: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    let asked = *ASKED.get_or_init(|| {
        match cmac_core::switch::word("CMAC_KEPT_HOLES", &["1", "on", "0", "off", "auto"]) {
            Some("auto") => None,
            Some("0" | "off") => Some(false),
            _ => Some(true),
        }
    });
    asked.unwrap_or_else(|| credits_holes_by_card(dedicated))
}

/// [`credits_holes`] with `auto`: on a card of 15 GiB or more, or of no known size.
fn credits_holes_by_card(dedicated: u64) -> bool {
    dedicated == 0 || dedicated >= HOLES_CREDIT_VRAM
}

/// The free bytes of the host textures' heaps credited against the budget: their holes where
/// `holes`, else none (only the bytes on their way out count). `None`: no figures.
fn free_block_bytes(holes: bool, bytes: impl FnOnce() -> Option<[u64; 2]>) -> Option<u64> {
    if holes { bytes().map(|[heaps, taken]| heaps.saturating_sub(taken)) } else { bytes().map(|_| 0) }
}

#[cfg(test)]
mod holes_tests {
    use super::{credits_holes_by_card, free_block_bytes};

    // After larp-more-better v0.7.0 / recompdev/tequila f4227ff (GPL-3.0).
    #[test]
    fn holes_are_credited_only_on_large_or_unknown_cards() {
        let gib = 1u64 << 30;
        assert!(credits_holes_by_card(0));
        assert!(credits_holes_by_card(16 * gib - (8 << 20)));
        assert!(!credits_holes_by_card(12 * gib - (8 << 20)));
        assert!(!credits_holes_by_card(8 * gib));
        let heaps = || Some([512u64 << 20, 448 << 20]);
        assert_eq!(free_block_bytes(true, heaps), Some(64 << 20));
        assert_eq!(free_block_bytes(false, heaps), Some(0));
        assert_eq!(free_block_bytes(true, || None), None);
        assert_eq!(free_block_bytes(false, || None), None);
    }
}

#[cfg(test)]
mod kept_limit_tests {
    use super::{ceiling_on, kept_limit, parse_kept_cap, parse_precreate};

    /// The source's test of its switch (LARP More Better v0.8.1, 2026-12-22).
    #[test]
    fn textures_are_made_early_unless_switched_off() {
        for on in [None, Some("1"), Some("true"), Some("")] {
            assert!(parse_precreate(on), "{on:?}");
        }
        for off in [Some("0"), Some(" false "), Some("OFF"), Some("no")] {
            assert!(!parse_precreate(off), "{off:?}");
        }
    }

    /// The ceiling is on unless `CMAC_KEPT_MIPS_CEILING=0` (cmac's default,
    /// here since 2026-12-09).
    #[test]
    fn the_ceiling_is_on_unless_turned_off() {
        use std::ffi::OsStr;
        assert!(ceiling_on(None));
        assert!(ceiling_on(Some(OsStr::new("1"))));
        assert!(ceiling_on(Some(OsStr::new(""))));
        assert!(!ceiling_on(Some(OsStr::new("0"))));
        assert!(!ceiling_on(Some(OsStr::new(" 0 "))));
    }

    /// (2026-12-07.) None when turned off; the ceiling scales with the
    /// target within 128 to 512 MiB; a number set wins.
    #[test]
    fn the_ceiling_is_asked_for_and_scales_with_the_target() {
        assert_eq!(kept_limit(7680 << 20, None, false), None);
        assert_eq!(kept_limit(0, None, true), Some(64 << 20));
        assert_eq!(kept_limit(4006 << 20, None, true), Some((4006 << 20) / 48));
        assert_eq!(kept_limit(6 << 30, None, true), Some(256 << 20));
        assert_eq!(kept_limit(7680 << 20, None, true), Some(320 << 20));
        assert_eq!(kept_limit(u64::MAX, None, true), Some(512 << 20));
        assert_eq!(kept_limit(7680 << 20, Some(0), false), Some(0));
        assert_eq!(kept_limit(7680 << 20, Some(1024 << 20), true), Some(1024 << 20));
        assert_eq!(parse_kept_cap(Some(" 512 ")), Some(512 << 20));
        assert_eq!(parse_kept_cap(Some("x")), None);
        assert_eq!(parse_kept_cap(None), None);
        assert_eq!(parse_kept_cap(Some("18446744073709551615")), Some(1 << 40));
    }
}

/// The bytes of the kept textures (`crate::hostmem`'s line), under the
/// handles' lock.
pub(crate) fn kept_bytes() -> u64 {
    with_mips(|m| m.store.kept_bytes)
}

/// The latest title frame checked by a submission, plus one. Zero means
/// no submission has checked the store yet.
static SUBMISSION_TRIMMED: AtomicU64 = AtomicU64::new(0);

/// Check the store at the first submission of each title frame. New kept
/// textures enforce the same limit in `Store::release`. The caller holds
/// the host submission lock, so repeated submissions take the fast path.
pub(crate) fn submission() {
    if SUBMISSION_TRIMMED.load(Relaxed) <= crate::frame::current() {
        trim_store_for_submission(&MIPS, &SUBMISSION_TRIMMED, crate::frame::current, Store::trim);
    }
    // And a pass over the nearly empty texture heaps when one is due
    // (`CMAC_COMPACT_TEXTURES`, 2026-12-25).
    compact::submission();
}

fn trim_store_for_submission(
    mips: &Mutex<Option<Mips>>,
    trimmed: &AtomicU64,
    frame: impl FnOnce() -> u64,
    trim: impl FnOnce(&mut Store),
) {
    // A thread that reads levels in has the handles, for milliseconds at a time while driving
    // (Yotikz 4.4, 1f1711e, GPL-3.0-or-later, measured up to 23.6 ms of waiting here): the look is
    // then made at one of the next submissions, of which a frame has about ten, and waited for
    // only once TRIM_MISSES were missed in a row (2026-12-26).
    static MISSED: AtomicU64 = AtomicU64::new(0);
    let mut mips = match mips.try_lock() {
        Ok(mips) => mips,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) if MISSED.fetch_add(1, Relaxed) < TRIM_MISSES => return,
        Err(std::sync::TryLockError::WouldBlock) => mips.lock().unwrap_or_else(|e| e.into_inner()),
    };
    MISSED.store(0, Relaxed);
    // The frame may have advanced while we waited for the store.
    let checked = frame() + 1;
    if trimmed.load(Relaxed) < checked {
        trim(&mut mips.get_or_insert_with(Mips::default).store);
        trimmed.store(checked, Relaxed);
    }
}

/// How many submissions in a row may find the handles taken before one waits for them
/// ([`trim_store_for_submission`]): about three frames' worth.
const TRIM_MISSES: u64 = 32;

#[test]
fn a_submission_does_not_wait_for_the_mip_handles_until_it_missed_them_often() {
    let mips = Mutex::new(None);
    let trimmed = AtomicU64::new(0);
    let held = mips.lock().unwrap();
    let mut looks = 0;
    for _ in 0..TRIM_MISSES / 2 {
        trim_store_for_submission(&mips, &trimmed, || 1, |_| looks += 1);
    }
    assert_eq!((looks, trimmed.load(Relaxed)), (0, 0));
    drop(held);
    trim_store_for_submission(&mips, &trimmed, || 1, |_| looks += 1);
    assert_eq!((looks, trimmed.load(Relaxed)), (1, 2));
}

#[test]
fn mip_submissions_in_the_same_title_frame_skip_rechecking_the_store() {
    let mips = Mutex::new(None);
    let trimmed = AtomicU64::new(0);
    let mut checks = 0;
    for frame in [0, 0, 0, 1, 1, 3, 2, 3] {
        trim_store_for_submission(&mips, &trimmed, || frame, |_| checks += 1);
    }
    assert_eq!(checks, 3);
}

#[test]
fn concurrent_mip_submissions_recheck_under_the_store_lock() {
    let mips = Mutex::new(None);
    let trimmed = AtomicU64::new(0);
    let frame = AtomicU64::new(0);
    let checks = AtomicU64::new(0);
    let ready = std::sync::Barrier::new(3);
    let wait = std::sync::Barrier::new(3);

    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                // Both callers miss the fast path in frame zero.
                assert!(trimmed.load(Relaxed) <= frame.load(Relaxed));
                ready.wait();
                wait.wait();
                trim_store_for_submission(&mips, &trimmed, || frame.load(Relaxed), |_| {
                    checks.fetch_add(1, Relaxed);
                });
            });
        }
        ready.wait();
        frame.store(1, Relaxed);
        wait.wait();
    });

    assert_eq!(checks.load(Relaxed), 1);
    assert_eq!(trimmed.load(Relaxed), 2);
}

/// Diagnostics builds with `CMAC_KEPT_CHECK=1` (read once): a change
/// answered from the store is still read and detiled as before, and the
/// hash of each piece it detiles is compared with the hash of what filled
/// the found texture there ([`Stored::hashes`], made at its fill and
/// carried through the card copies of the levels a change keeps). The
/// found texture is the one shown all the same.
fn kept_check() -> bool {
    #[cfg(feature = "diagnostics")]
    {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        // LarpCity #5850 (RedactedMule, b44b6c9ed): the value is read with the spaces around it gone
        // (cmd keeps one after `set X=1 && ...`) (2026-12-12).
        *ON.get_or_init(|| std::env::var_os("CMAC_KEPT_CHECK").is_some_and(|v| v.to_str().is_some_and(|s| s.trim() == "1")))
    }
    #[cfg(not(feature = "diagnostics"))]
    false
}

/// How many differences [`compare`] says, each with its piece.
const DIFFERENCES_SAID: u64 = 8;
static DIFFERENCES: AtomicU64 = AtomicU64::new(0);

/// The pieces a read for the check detiled (`hashes`) against what filled
/// the found texture: counted compared and different, the first few said.
fn compare(check: &Check, handle: u64, hashes: &[((u32, u32), u64)]) {
    for &((level, slice), hash) in hashes {
        let Some(&(expected, kind, shifted)) = check.expected.as_ref().and_then(|e| e.get(&(level, slice))) else {
            add(CHECK_UNCOMPARED, 1);
            continue;
        };
        add(CHECK_COMPARED, 1);
        if expected == hash {
            continue;
        }
        add(CHECK_DIFFERENT, 1);
        let what = || {
            format!(
                "{:?}: level {level} slice {slice} read by handle {handle:#x} ({:?}, shifted {}) differs from what filled \
                 the found texture there (read by a handle {kind:?}, shifted {shifted})",
                check.name, check.kind, check.shifted
            )
        };
        if DIFFERENCES.fetch_add(1, Relaxed) < DIFFERENCES_SAID {
            tracing::debug!("kept mip textures: the check: {}", what());
        }
        premise(KEPT_DIFFERENT, what);
    }
}

// ---------------------------------------------------------------------------
// Loaded handles.

/// A loaded texture at its place (`tex_init_loaded_q`, replaced whole in
/// the front end): what [`hand_out_loaded`] takes.
#[derive(Clone, Copy, Debug)]
pub struct Loaded {
    /// The title's texture object (its address: a name for the
    /// diagnostics).
    pub texture: usize,
    /// The console description as it stands when the title creates the
    /// texture's resource (the level count cut to what its bytes hold).
    pub desc: [u32; 14],
    /// The texture's bytes in title memory, whole there (a resource's
    /// chunks are read before its place), and their size.
    pub memory: usize,
    pub size: u64,
    /// Maximum prefix the title's CPU row reader can address for this width.
    pub row_prefix_len: usize,
}

/// A loaded handle's own part of its record.
struct Loading {
    /// The texture's memory field names the handle ([`field_names`]), and
    /// whether the front end has said so once (before that the handle lives
    /// whatever names it: the title is creating its resource).
    field: bool,
    told: bool,
    /// The layer's resource objects at the handle that live
    /// (`crate::resource` `at_handle`).
    objects: u32,
    /// Original bytes, including tile padding that no GPU readback can supply.
    /// Discarded when a resource object can start changing the texture.
    row_prefix: Option<Arc<[u8]>>,
    /// Its upload while the drain has not sent it ([`sent`]): where
    /// [`level_image`] reads its levels; and whether the drain has sent its
    /// upload and exchange (its texture is in its resting state from then).
    unsent: Option<Unsent>,
    sent: bool,
    /// The texture it showed until the drain has sent the copy of it that it
    /// shows now (`compact.rs` `show_moved`): where [`level_image`] reads its
    /// levels meanwhile (Darner bfa34126, 2026-12-25).
    moved_from: Option<Arc<Hosted>>,
}

/// A loaded handle's upload memory, kept until its upload is on the queue.
struct Unsent {
    /// Keeps the memory mapped.
    buffer: ID3D12Resource,
    /// The mapping's start: the footprints' offsets are from there.
    base: *const u8,
    copies: Vec<(u32, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)>,
}
// SAFETY: detiling finishes before publication. The upload allocation is
// dedicated or cut from an append-only arena, and the card only reads it.
unsafe impl Send for Unsent {}

thread_local! {
    /// The loaded textures handed out on this thread since its last place
    /// ended ([`placed_pages`]): handle, memory, bytes.
    static NOTES: std::cell::RefCell<Vec<(u64, usize, usize)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A handle for loaded texture `l`, its texture complete at once: the bytes
/// at `l.memory` are detiled here, on the calling thread, into upload
/// memory by the full layout of `l.desc` (the levels and places the texture
/// events take for the description, `crate::texevents::handle_shape`), and
/// their upload is queued for the next submission's drain; the handle shows
/// that texture from now on, and its level set never changes. The texture
/// rests in the shader-read and copy-source states
/// (`crate::texevents::Hosted::for_loaded`). Its range is noted for this
/// thread's place ([`placed_pages`]). Never 0.
pub fn hand_out_loaded(l: &Loaded) -> u64 {
    let _zone = cmac_tracy::zone!("mips: a loaded texture handed out");
    add(LOADED_HANDED, 1);
    let key = crate::resource::placed_desc_key(&l.desc);
    let shape = crate::texevents::handle_shape(&key, 0);
    let hosted = shape.as_deref().and_then(Hosted::for_loaded);
    let texture = l.texture;
    let bytes: &[u8] = if l.memory == 0 || l.size == 0 {
        &[]
    } else {
        // SAFETY: the title's storage read filled this range before placement.
        unsafe { std::slice::from_raw_parts(l.memory as *const u8, l.size as usize) }
    };
    let prefix_len = l.row_prefix_len.min(bytes.len());
    let row_prefix = (prefix_len != 0).then(|| Arc::from(&bytes[..prefix_len]));
    let range = Range {
        kind: Kind::Whole,
        texinfo: l.texture,
        class: 0,
        desc: l.desc,
        first: 0,
        size: l.size,
        cpu_read: false,
        shifted: false,
        content: None,
    };
    let mut record = Record {
        range,
        key,
        shown: None,
        shown_name: None,
        shown_whole: false,
        shown_hashes: None,
        target: 0,
        changes: VecDeque::new(),
        next_change: 0,
        cpu_slices: BTreeMap::new(),
        cpu_image: None,
        loaded: Some(Box::new(Loading { field: false, told: false, objects: 0, row_prefix, unsent: None, sent: false, moved_from: None })),
    };
    let mut ops = Vec::new();
    match (&shape, &hosted) {
        (Some(shape), Some(hosted)) if !bytes.is_empty() => {
            let mips = shape.layout().desc.mips;
            // (Loaded textures keep CPU pointers into their upload: never on the card.
    // vodka 682ed12, 2026-12-11.)
    let d = detile(shape, hosted, (0, mips), 0, bytes, false, None, LOADED_BYTES, false, false);
            if d.upload.is_some() && precreate() {
                let _ = hosted.texture(crate::texevents::Maker::Thread);
            }
            let layout = shape.layout();
            let slices = if layout.desc.dimension == cmac_formats::texture::Dimension::Tex3d { 1 } else { layout.slices };
            let missing = (mips * slices) as usize - d.done.len().min((mips * slices) as usize);
            if d.misplaced || missing > 0 {
                premise(PLACE, || {
                    format!(
                        "loaded texture {texture:#x}: {missing} of its (level, slice) pieces are not in its {:#x} bytes \
                         where the layout puts them (size {:#x}): not uploaded",
                        l.size, layout.size
                    )
                });
            }
            if let Some(Op::Upload { buffer, copies, .. }) = &d.upload
                && let Some(loading) = record.loaded.as_mut()
            {
                loading.unsent = Some(Unsent { buffer: buffer.clone(), base: d.base, copies: copies.clone() });
            }
            ops.extend(d.upload);
            ops.push(Op::Shows { handle: 0, hosted: hosted.clone() });
            record.shown = Some((0, shape.clone(), hosted.clone()));
        }
        _ => premise(PLACE, || {
            format!(
                "the layout library knows no console layout of loaded texture {texture:#x}'s description, or it has \
                 no bytes: it is not uploaded"
            )
        }),
    }
    let handle = with_mips(|m| {
        let handle = insert(m, record);
        if handle == HANDLE {
            return handle;
        }
        // The entry and the ops under the queue's lock, as at a change's
        // completion: a drain takes both or neither.
        if let (Some(shape), Some(hosted)) = (&shape, &hosted)
            && let Some(Op::Shows { handle: h, .. }) = ops.last_mut()
        {
            *h = handle;
            let mut queued = OPS.lock().unwrap_or_else(|e| e.into_inner());
            crate::texevents::handle_shows(handle, key, 0, shape.clone(), hosted.clone());
            queued.extend(ops);
        }
        handle
    });
    if handle != HANDLE {
        NOTES.with(|n| n.borrow_mut().push((handle, l.memory, l.size as usize)));
    }
    handle
}

/// Whether `handle` is a loaded handle that lives.
pub fn is_loaded(handle: u64) -> bool {
    with_mips(|m| record(m, handle).is_ok_and(|r| r.loaded.is_some()))
}

/// Whether the texture's memory field names loaded handle `handle`: true
/// when `tex_create_d3d_resource` has returned and kept it there, false
/// when it has not (it kept 0, or took a committed way) and from the
/// replaced `tex_release`. The handle is released when neither the field
/// nor an object of the layer's names it any more; one that nothing names
/// when the front end first says is counted. Idempotent; a handle of the
/// other kind, or one not known, is left alone.
pub fn field_names(handle: u64, names: bool) {
    with_mips(|m| {
        let Ok(r) = record(m, handle) else { return };
        let Some(l) = r.loaded.as_mut() else { return };
        let first = !l.told;
        l.told = true;
        l.field = names;
        if l.field || l.objects > 0 {
            return;
        }
        if first {
            add(UNNAMED, 1);
        }
        add(LOADED_RELEASED, 1);
        free(m, handle);
    });
}

/// The answer to an object asked for at a handle (`crate::resource`
/// `create_at_address`, device method 0x428).
pub(crate) enum AtHandle {
    /// A mip handle, or one not known: success with no object, as before.
    Mip,
    /// A loaded handle: an object whose texture is this one, in this
    /// resting state (a host resource state).
    Loaded(ID3D12Resource, u32),
    /// Refused (said).
    Refused,
}

/// An object of description `words` in initial layout `layout` (the title's
/// barrier layout) asked for at `handle`. At a loaded handle the object
/// names the handle from here until [`object_gone`] (also when its texture
/// cannot be made: then it is gone here).
pub(crate) fn object_asked(handle: u64, words: &[u32; 14], layout: u32) -> AtHandle {
    let hosted = with_mips(|m| {
        let r = match record(m, handle) {
            Ok(r) => r,
            Err(kind) => {
                add(OBJECTS_ASKED, 1);
                premise(kind, || format!("a resource object asked for at {handle:#x}"));
                return Err(AtHandle::Mip);
            }
        };
        if r.loaded.is_none() {
            add(OBJECTS_ASKED, 1);
            return Err(AtHandle::Mip);
        }
        let texinfo = r.range.texinfo;
        // The description's layout word (11) names how the memory at the
        // address is tiled. The title leaves it 0 where the place named
        // one, in the place's own tracked path (`tex_create_d3d_resource`,
        // its description made with no swizzle allowed, 0x14193E066) and in
        // the promotion of a placed texture
        // (`tex_ensure_d3d_resource_at_address` 0x1456F7FC0): the object is
        // of the same texels, which the handle's texture holds detiled, so
        // a 0 there is the handle's own.
        let mut asked = crate::resource::placed_desc_key(words);
        if asked[11] == 0 {
            asked[11] = r.key[11];
        }
        if asked != r.key {
            premise(OTHER_DESC, || {
                format!(
                    "a resource object asked for at loaded handle {handle:#x} (texture {texinfo:#x}) with description \
                     {words:x?}, not the handle's {:x?}: refused",
                    r.key
                )
            });
            return Err(AtHandle::Refused);
        }
        // The layouts that write: render target, unordered access, depth
        // write, copy and resolve destination, and the queue-specific
        // unordered access and copy destination ones.
        const WRITES: [u32; 9] = [2, 3, 4, 8, 10, 20, 23, 26, 29];
        if WRITES.contains(&layout) {
            premise(LAYOUT, || {
                format!(
                    "a resource object asked for at loaded handle {handle:#x} (texture {texinfo:#x}) in layout {layout}, \
                     which writes"
                )
            });
        }
        let Some((_, _, hosted)) = r.shown.clone() else {
            premise(PLACE, || format!("a resource object asked for at loaded handle {handle:#x}, which has no texture: refused"));
            return Err(AtHandle::Refused);
        };
        if let Some(l) = r.loaded.as_mut() {
            l.objects += 1;
        }
        Ok(hosted)
    });
    let hosted = match hosted {
        Ok(hosted) => hosted,
        Err(answer) => return answer,
    };
    // Made outside the handles' lock (the object names the handle already,
    // so it lives meanwhile).
    match hosted.texture(crate::texevents::Maker::Slot) {
        Some(texture) => {
            // The reference acquired above pins the record. Invalidate before
            // publishing the object, even if it starts in a read-only layout.
            with_mips(|m| {
                if let Ok(r) = record(m, handle)
                    && let Some(l) = r.loaded.as_mut()
                {
                    l.row_prefix = None;
                }
            });
            add(OBJECTS_MADE, 1);
            AtHandle::Loaded(texture.clone(), hosted.rest().0 as u32)
        }
        None => {
            premise(PLACE, || format!("a resource object asked for at loaded handle {handle:#x}, whose texture the host did not make: refused"));
            object_gone(handle);
            AtHandle::Refused
        }
    }
}

/// The layer's object at loaded handle `handle` is gone (the title's last
/// Release landed, or the object was refused): it names the handle no
/// more.
pub(crate) fn object_gone(handle: u64) {
    with_mips(|m| {
        let Ok(r) = record(m, handle) else { return };
        let Some(l) = r.loaded.as_mut() else { return };
        l.objects = l.objects.saturating_sub(1);
        if !l.told || l.field || l.objects > 0 {
            return;
        }
        add(LOADED_RELEASED, 1);
        free(m, handle);
    });
}

/// The title mapped the layer's object at loaded handle `handle`: it is
/// given the handle, which faults where it is used as an address.
pub(crate) fn object_mapped(handle: u64) {
    premise(MAPPED, || format!("the resource object at loaded handle {handle:#x} was mapped: given the handle"));
}

/// A texture view (`view`) or object of the title's, of description `desc`,
/// at `address` in the streaming arena. A resource's texture there is a
/// loaded texture, at its handle; the title's kind-3 external allocations
/// are in the arena too and hold textures of their own at their address
/// (the video planes, the composed sets, the render targets made in them),
/// which no place
/// covers. So the premise is broken by a texture in a resource's physical
/// chunk: one already placed (a streamed final range,
/// `crate::streamed::placed`), or one this thread's place is making, which
/// is known only at its end ([`placed_arena_textures`]): the texture is
/// noted for this thread until then.
pub(crate) fn arena_texture(address: u64, view: bool, desc: &[u32; 14]) {
    if crate::finals::in_class(crate::finals::Class::Streamed, address as usize) {
        in_chunk(address, view, desc);
        return;
    }
    ARENA_NOTES.with(|n| {
        let mut n = n.borrow_mut();
        if n.len() == ARENA_NOTED {
            n.pop_front();
        }
        n.push_back((address, view, *desc));
    });
}

/// At the end of a place on this thread (`crate::streamed::placed`, with
/// the place's physical chunks): the arena textures noted on this thread
/// since its last place that lie in one of them break the premise; the
/// notes go, whatever they were.
pub(crate) fn placed_arena_textures(chunks: &[(usize, usize)]) {
    let notes = ARENA_NOTES.with(|n| std::mem::take(&mut *n.borrow_mut()));
    for (address, view, desc) in notes {
        let at = address as usize;
        if chunks.iter().any(|&(c, n)| at >= c && at - c < n) {
            in_chunk(address, view, &desc);
        }
    }
}

/// A texture of the title's in a resource's chunk ([`arena_texture`]).
/// Beside the premise's count, each kind and description is said the first
/// time it is seen, so a run names what the title makes there (the first
/// [`ARENA_SAID`] of them).
fn in_chunk(address: u64, view: bool, desc: &[u32; 14]) {
    let kind = if view { "view" } else { "object" };
    premise(ARENA, || format!("a texture {kind} at {address:#x}, in a resource's chunk, of description {desc:x?}"));
    let mut seen = ARENA_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.len() < ARENA_SAID && seen.insert((view, *desc)) {
        tracing::debug!(
            "mip handles: a texture {kind} in a resource's chunk of a description not seen there before \
             (number {} of at most {ARENA_SAID} said): at {address:#x}, description {desc:x?}",
            seen.len()
        );
    }
}

/// How many distinct textures in a resource's chunk [`in_chunk`] says.
const ARENA_SAID: usize = 64;
static ARENA_SEEN: Mutex<BTreeSet<(bool, [u32; 14])>> = Mutex::new(BTreeSet::new());

/// The arena textures a thread notes at most until its next place ends:
/// the oldest go first (a thread that never places, a view writer, holds
/// no more).
const ARENA_NOTED: usize = 256;

thread_local! {
    /// The arena textures not in a placed chunk made on this thread since
    /// its last place ended ([`arena_texture`]): address, view, description.
    static ARENA_NOTES: std::cell::RefCell<VecDeque<(u64, bool, [u32; 14])>> =
        const { std::cell::RefCell::new(VecDeque::new()) };
}

/// The drain sent the uploads queued ahead of `handle`'s exchange
/// (`Host::mips_send`, after its list is on the graphics queue): a loaded
/// handle's levels are read on the card from here on ([`level_image`]),
/// and its upload memory goes.
pub(crate) fn sent(handle: u64) {
    with_mips(|m| {
        if let Ok(r) = record(m, handle)
            && let Some(l) = r.loaded.as_mut()
        {
            l.unsent = None;
            l.moved_from = None;
            l.sent = true;
        }
    });
}

/// A reader's plain image of title level `level` of loaded handle
/// `handle`'s texture: tight rows (of blocks), slices in order. From its
/// upload memory while the drain has not sent its upload; else copied on
/// the card into a read-back buffer by a list of the layer's own on the
/// graphics queue, behind the upload, with a fence of its own, which this
/// thread waits for (`Host::read_now`). The texture is in its resting
/// state, which a copy reads, as no list moves a texture with no object.
/// None, with the premise said: not a live loaded handle, a texture with a
/// resource object (its state is the title's lists'), a level not held.
pub fn level_image(handle: u64, level: u32) -> Option<CpuImage> {
    let _zone = cmac_tracy::zone!("mips: a loaded level's image");
    enum Got {
        Upload(ID3D12Resource, *const u8, Plan),
        Card(Arc<Hosted>, Plan),
    }
    let got = with_mips(|m| {
        let r = match record(m, handle) {
            Ok(r) => r,
            Err(kind) => {
                premise(kind, || format!("level_image({handle:#x}, {level})"));
                return None;
            }
        };
        let texinfo = r.range.texinfo;
        let Some(l) = r.loaded.as_ref() else {
            premise(OTHER_KIND, || format!("level_image({handle:#x}, {level}) of a mip handle"));
            return None;
        };
        if l.objects > 0 {
            premise(READ_OBJECT, || {
                format!("level {level} of loaded texture {texinfo:#x} (handle {handle:#x}) asked for: it has a resource object")
            });
            return None;
        }
        let Some((_, shape, hosted)) = r.shown.clone() else {
            premise(NOT_READ, || format!("level {level} of loaded handle {handle:#x} asked for: it has no texture"));
            return None;
        };
        let Some(mut plan) = plan(&shape, &hosted, level) else {
            premise(NOT_READ, || format!("level {level} of loaded handle {handle:#x} asked for: it does not hold it"));
            return None;
        };
        match &l.unsent {
            Some(u) => {
                if let Err(sub) = upload_footprints(&mut plan.parts, &u.copies) {
                    premise(NOT_READ, || {
                        format!("level {level} of loaded handle {handle:#x} asked for: subresource {sub} was not detiled")
                    });
                    return None;
                }
                Some(Got::Upload(u.buffer.clone(), u.base, plan))
            }
            None if l.sent => Some(Got::Card(l.moved_from.clone().unwrap_or(hosted), plan)),
            None => {
                premise(NOT_READ, || format!("level {level} of loaded handle {handle:#x} asked for: it had no upload memory"));
                None
            }
        }
    })?;
    let (hosted, plan) = match got {
        Got::Upload(buffer, base, plan) => {
            // SAFETY: the cloned resource keeps the mapping alive even if
            // the handle is sent or released. The footprints name an
            // immutable upload cut; the drain can read it concurrently.
            // Read with streaming loads under `CMAC_UPLOAD_READ_STREAM` (larpcity/larp #4969, 2026-12-12).
            let bytes = unsafe { tight_upload(base, &plan.parts, plan.rows, plan.row_bytes) };
            drop(buffer);
            add(IMAGES_UPLOAD, 1);
            return Some(plan.image(bytes));
        }
        Got::Card(hosted, plan) => (hosted, plan),
    };
    let began = std::time::Instant::now();
    let read = crate::host::host()
        .zip(hosted.made())
        .and_then(|(host, texture)| host.read_now(texture, &plan.parts, plan.total));
    add(WAIT_US, began.elapsed().as_micros() as u64);
    let Some(bytes) = read else {
        premise(NOT_READ, || format!("level {level} of loaded handle {handle:#x} could not be read back from the card"));
        return None;
    };
    add(IMAGES_CARD, 1);
    // SAFETY: the read-back buffer's bytes hold each footprint.
    let bytes = unsafe { tight(bytes.as_ptr(), &plan.parts, plan.rows, plan.row_bytes) };
    Some(plan.image(bytes))
}

/// Share the original row prefix if it covers the request (or the entire
/// placement, for a short texture). A resource object permanently invalidates
/// this snapshot even after its last Release. Readers keep their own reference.
pub fn placed_row_prefix(handle: u64, len: usize) -> Option<Arc<[u8]>> {
    with_mips(|m| {
        let r = record(m, handle).ok()?;
        let bytes = r.loaded.as_ref()?.row_prefix.as_ref()?;
        (bytes.len() >= len.min(r.range.size as usize)).then(|| bytes.clone())
    })
}

/// The first `len` bytes of loaded handle `handle`'s memory as the title
/// placed them (fewer where the texture is smaller), for title code that
/// reads a texture's memory itself, with no layout object (`apps/cmac`
/// `mips.rs` `rows_from_memory`): the plain images ([`level_image`]) of the
/// levels that begin there, each put back by the layout the bytes came in
/// (`cmac_formats::texture::Layout::tile`). What the layout leaves
/// between levels is zero. None, with the premise said: not a live loaded
/// handle, a level's image not to be had, a layout with no address for an
/// element.
pub fn memory_start(handle: u64, len: usize) -> Option<Vec<u8>> {
    let _zone = cmac_tracy::zone!("mips: a loaded texture's memory rebuilt");
    let layout = with_mips(|m| match record(m, handle) {
        Ok(r) if r.loaded.is_some() => r.shown.as_ref().map(|(_, shape, _)| shape.layout().clone()),
        _ => None,
    });
    let Some(layout) = layout else {
        premise(NOT_READ, || format!("the memory of loaded handle {handle:#x} asked for: it has no texture"));
        return None;
    };
    let len = len.min(layout.size as usize);
    let three_d = layout.desc.dimension == cmac_formats::texture::Dimension::Tex3d;
    let slices = if three_d { 1 } else { layout.slices };
    let mut tiled = vec![0u8; layout.size as usize];
    for level in 0..layout.desc.mips.min(layout.mips.len() as u32) {
        let mut image = None;
        for slice in 0..slices {
            if place(&layout, level, slice).0 >= len as u64 {
                continue;
            }
            if image.is_none() {
                image = Some(level_image(handle, level)?);
            }
            let i = image.as_ref()?;
            let slice_bytes = i.row_bytes as usize * i.rows as usize;
            let rows = if three_d { i.bytes.get(..) } else { i.bytes.get(slice as usize * slice_bytes..) };
            let put = rows.map(|rows| layout.tile(&mut tiled, level, slice, rows, i.row_bytes as usize, slice_bytes));
            if !matches!(put, Some(Ok(()))) {
                premise(NOT_READ, || {
                    format!("the memory of loaded handle {handle:#x} asked for: level {level} of slice {slice} is not put back by its layout ({put:?})")
                });
                return None;
            }
        }
    }
    tiled.truncate(len);
    Some(tiled)
}

/// A level's subresources, one per slice, and their footprints packed in a
/// read-back buffer of `total` bytes; the rows of each depth slice of a
/// subresource and the bytes of a row with no padding; the level's size.
struct Plan {
    parts: Vec<(u32, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)>,
    total: u64,
    rows: u32,
    row_bytes: u32,
    width: u32,
    height: u32,
    depth: u32,
}

impl Plan {
    fn image(&self, bytes: Vec<u8>) -> CpuImage {
        CpuImage {
            bytes: bytes.into(),
            width: self.width,
            height: self.height,
            depth: self.depth,
            row_bytes: self.row_bytes,
            rows: self.rows,
        }
    }
}

/// The [`Plan`] of title level `level` of `hosted` (of `shape`).
fn plan(shape: &Shape, hosted: &Hosted, level: u32) -> Option<Plan> {
    let host = crate::host::host()?;
    let d = hosted.desc();
    let three_d = d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D;
    let slices = if three_d { 1 } else { u32::from(d.DepthOrArraySize).max(1) };
    let (base, _) = shape.levels();
    let mut parts = Vec::with_capacity(slices as usize);
    let (mut total, mut rows, mut row_bytes) = (0u64, 0u32, 0u64);
    for slice in 0..slices {
        let sub = subresource(shape, hosted, level, slice)?;
        let mut f = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut bytes = 0u64;
        total = total.next_multiple_of(PLACEMENT);
        // SAFETY: outputs for one subresource.
        unsafe {
            host.device.GetCopyableFootprints(d, sub, 1, total, Some(&mut f), Some(&mut rows), Some(&mut row_bytes), Some(&mut bytes));
        }
        if bytes == u64::MAX || bytes == 0 {
            return None;
        }
        total += bytes;
        parts.push((sub, f));
    }
    let host_level = level.checked_sub(base)?;
    let depth = if three_d { (u32::from(d.DepthOrArraySize) >> host_level).max(1) } else { slices };
    Some(Plan {
        parts,
        total,
        rows,
        row_bytes: u32::try_from(row_bytes).ok()?,
        width: u32::try_from((d.Width >> host_level).max(1)).ok()?,
        height: (d.Height >> host_level).max(1),
        depth,
    })
}

/// Substitute the detiler's offsets and pitches without changing slice order.
fn upload_footprints(
    parts: &mut [(u32, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)],
    copies: &[(u32, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)],
) -> Result<(), u32> {
    for (sub, footprint) in parts {
        *footprint = copies.iter().find(|c| c.0 == *sub).ok_or(*sub)?.1;
    }
    Ok(())
}

/// The pieces `parts` (footprints from `base`) as one plain image: per
/// piece, per depth slice, `rows` rows of `row_bytes`.
///
/// # Safety
/// `base` holds every footprint.
unsafe fn tight(base: *const u8, parts: &[(u32, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)], rows: u32, row_bytes: u32) -> Vec<u8> {
    // SAFETY: the caller's footprints. (Through `tight_rows` since larpcity/larp #4969, 2026-12-12.)
    unsafe { tight_rows(base, parts, rows, row_bytes, Vec::extend_from_slice) }
}

/// `CMAC_UPLOAD_READ_STREAM` (off; `1` or `on`: [`tight_upload`] reads with AVX2 streaming loads). From
/// larpcity/larp's open pull request #4969 (owsware, branch `perf/mip-upload-wc`, GPL-3.0-or-later),
/// ported 2026-12-12 for the CMAC Engine: an unsent loaded mip the title reads is read straight from its
/// write-combined upload memory, where ordinary loads are slow (a 206 ms read inside a 238 ms present gap
/// in the pull request's trace). The same bytes either way, so the picture does not change. Off because the
/// pull request is not merged upstream and its gain is not measured here. Not tied to a card maker.
fn upload_read_stream() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("CMAC_UPLOAD_READ_STREAM")
            .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"));
        if on {
            tracing::info!("mips: unsent levels are read from upload memory with streaming loads (CMAC_UPLOAD_READ_STREAM)");
        }
        on
    })
}

/// [`tight`] over an unsent level's upload memory: with [`upload_read_stream`], AVX2 streaming loads where
/// every row starts on 32 bytes. From larpcity/larp #4969 (owsware, GPL-3.0-or-later), 2026-12-12.
///
/// # Safety
/// `base` holds every footprint as in [`tight`].
unsafe fn tight_upload(base: *const u8, parts: &[(u32, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)], rows: u32, row_bytes: u32) -> Vec<u8> {
    // SAFETY: the caller's footprints.
    unsafe { tight_upload_with(upload_read_stream(), base, parts, rows, row_bytes) }
}

/// [`tight_upload`] with the switch given (the source's test runs it on). 2026-12-12.
///
/// # Safety
/// `base` holds every footprint as in [`tight`].
unsafe fn tight_upload_with(
    stream: bool,
    base: *const u8,
    parts: &[(u32, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)],
    rows: u32,
    row_bytes: u32,
) -> Vec<u8> {
    #[cfg(target_arch = "x86_64")]
    if stream
        && row_bytes >= 32
        && std::arch::is_x86_feature_detected!("avx2")
        && parts.iter().all(|(_, f)| {
            base.wrapping_add(f.Offset as usize).addr().is_multiple_of(32) && f.Footprint.RowPitch.is_multiple_of(32)
        })
    {
        // SAFETY: AVX2 is available and each row starts at a 32-byte boundary.
        return unsafe { tight_upload_avx2(base, parts, rows, row_bytes) };
    }
    // SAFETY: the caller's footprints.
    unsafe { tight(base, parts, rows, row_bytes) }
}

/// The streaming-load copy of [`tight_upload`] (larpcity/larp #4969, owsware, GPL-3.0-or-later; 2026-12-12).
///
/// # Safety
/// AVX2 is available; `base` holds every footprint and each row starts on 32 bytes.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn tight_upload_avx2(base: *const u8, parts: &[(u32, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)], rows: u32, row_bytes: u32) -> Vec<u8> {
    use std::arch::x86_64::{_mm_mfence, _mm256_storeu_si256, _mm256_stream_load_si256};
    // SAFETY: the caller supplies live, aligned rows. Reserve the current row before
    // writing it; each complete vector and the scalar tail stay within the row.
    unsafe {
        let out = tight_rows(base, parts, rows, row_bytes, |out, from| {
            let n = from.len();
            let end = n - n % 32;
            let src = from.as_ptr();
            out.reserve(n);
            let dst = out.spare_capacity_mut().as_mut_ptr().cast::<u8>();
            for at in (0..end).step_by(32) {
                _mm256_storeu_si256(dst.add(at).cast(), _mm256_stream_load_si256(src.add(at).cast()));
            }
            std::ptr::copy_nonoverlapping(src.add(end), dst.add(end), n - end);
            out.set_len(out.len() + n);
        });
        _mm_mfence();
        out
    }
}

/// As in [`tight`]; `append` writes one row of exactly `from.len()` bytes. (Split out of `tight` by
/// larpcity/larp #4969, 2026-12-12.)
///
/// # Safety
/// `base` holds every footprint.
unsafe fn tight_rows(
    base: *const u8,
    parts: &[(u32, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)],
    rows: u32,
    row_bytes: u32,
    mut append: impl FnMut(&mut Vec<u8>, &[u8]),
) -> Vec<u8> {
    let (rows, row_bytes) = (rows as usize, row_bytes as usize);
    let mut out = Vec::with_capacity(parts.iter().map(|(_, f)| f.Footprint.Depth as usize * rows * row_bytes).sum());
    for (_, f) in parts {
        let pitch = f.Footprint.RowPitch as usize;
        for row in 0..f.Footprint.Depth as usize * rows {
            // SAFETY: the caller's.
            let from = unsafe { std::slice::from_raw_parts(base.add(f.Offset as usize + row * pitch), row_bytes) };
            append(&mut out, from);
        }
    }
    out
}

/// The source's test of the streaming read (larpcity/larp #4969, owsware, GPL-3.0-or-later; 2026-12-12),
/// run with the switch on and off: the same bytes in the same order, row padding left out.
#[cfg(test)]
mod upload_row_tests {
    use super::*;

    #[test]
    fn upload_rows_keep_slice_order_and_exclude_padding() {
        #[repr(align(32))]
        struct Mapped([u8; 512]);
        let mapped = Mapped(std::array::from_fn(|i| (i ^ (i >> 4)) as u8));
        for (offset, pitch) in [(32, 64), (33, 64), (32, 65)] {
            let footprint = |at| D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: at as u64,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT { RowPitch: pitch as u32, Depth: 2, ..Default::default() },
            };
            let parts = [(5, footprint(256 + offset)), (1, footprint(offset))];
            for width in [31, 32, 49] {
                for stream in [true, false] {
                    // SAFETY: both footprints hold two rows wholly inside the mapping.
                    let got = unsafe { tight_upload_with(stream, mapped.0.as_ptr(), &parts, 1, width as u32) };
                    let expected: Vec<_> = [256 + offset, 256 + offset + pitch, offset, offset + pitch]
                        .into_iter()
                        .flat_map(|at| mapped.0[at..at + width].iter().copied())
                        .collect();
                    assert_eq!(got, expected, "offset={offset}, pitch={pitch}, width={width}, stream={stream}");
                }
            }
        }
    }
}

#[cfg(test)]
mod upload_image_tests {
    use super::*;

    #[test]
    fn unsent_image_uses_upload_footprints_in_level_order() {
        let footprint = |offset, pitch| D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
            Offset: offset,
            Footprint: D3D12_SUBRESOURCE_FOOTPRINT { RowPitch: pitch, Depth: 1, ..Default::default() },
        };
        let mut level = [(2, footprint(0, 2)), (6, footprint(4, 2))];
        let copies = [(6, footprint(0, 3)), (2, footprint(8, 4))];
        upload_footprints(&mut level, &copies).unwrap();

        let mapped = [21, 22, 0, 23, 24, 0, 0, 0, 11, 12, 0, 0, 13, 14];
        // SAFETY: both remapped footprints are within `mapped`.
        let image = unsafe { tight(mapped.as_ptr(), &level, 2, 2) };
        assert_eq!(image, [11, 12, 13, 14, 21, 22, 23, 24]);
        assert_eq!(upload_footprints(&mut level, &copies[..1]), Err(2));
    }
}

/// At the end of a place on this thread (`crate::streamed::placed`, with
/// the place's chunks, title addresses and bytes): the 4 KiB pages of the
/// streaming arena that lie wholly inside the ranges of the loaded
/// textures handed out on this thread since its last place, ranges that
/// touch taken as one, sorted and apart. A range is taken only while its
/// handle lives and when it lies inside one of the chunks and the arena;
/// the thread's notes go here whatever they were.
pub(crate) fn placed_pages(chunks: &[(usize, usize)]) -> Vec<(usize, usize)> {
    const SMALL: usize = 4096;
    let notes = NOTES.with(|n| std::mem::take(&mut *n.borrow_mut()));
    if notes.is_empty() {
        return Vec::new();
    }
    let live: Vec<bool> = with_mips(|m| notes.iter().map(|&(h, ..)| record(m, h).is_ok_and(|r| r.loaded.is_some())).collect());
    let mut ranges = Vec::with_capacity(notes.len());
    for (&(_, at, len), live) in notes.iter().zip(live) {
        if !crate::pager::in_arena(at, len.max(1)) {
            add(OUTSIDE_ARENA, 1);
            add(OUTSIDE_BYTES, len as u64);
            continue;
        }
        if !live || !chunks.iter().any(|&(c, n)| at >= c && at + len <= c + n) {
            add(NOTES_UNUSED, 1);
            continue;
        }
        ranges.push((at, at + len));
    }
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (a, b) in ranges {
        match merged.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    let noted: usize = merged.iter().map(|&(a, b)| b - a).sum();
    let pages: Vec<(usize, usize)> = merged
        .into_iter()
        .filter_map(|(a, b)| {
            let (a, b) = (a.next_multiple_of(SMALL), b / SMALL * SMALL);
            (a < b).then_some((a, b))
        })
        .collect();
    let given: usize = pages.iter().map(|&(a, b)| b - a).sum();
    add(SHARED_BYTES, (noted - given) as u64);
    pages
}

/// Bytes of loaded textures' pages given up since the start ([`given_up`]),
/// in every build.
static GIVEN_UP: AtomicU64 = AtomicU64::new(0);

/// The pages [`placed_pages`] gave were given up to the system: `discarded`
/// bytes by `DiscardVirtualMemory`, `reset` by `MEM_RESET`, `refused` by
/// neither (said once).
pub(crate) fn given_up(discarded: u64, reset: u64, refused: u64) {
    GIVEN_UP.fetch_add(discarded + reset, Relaxed);
    add(DISCARDED_BYTES, discarded);
    add(RESET_BYTES, reset);
    if refused > 0 {
        premise(NOT_GIVEN, || format!("{refused:#x} bytes of loaded textures' pages the system would not take back"));
    }
}

/// [`GIVEN_UP`].
pub(crate) fn given_up_bytes() -> u64 {
    GIVEN_UP.load(Relaxed)
}

/// The premises ([`premise`]): a handle not known (not of a handle's
/// shape, or never handed out); used after its release; a view or object
/// of another description than the handle's; bytes landing past a
/// buffer, at a handle, or twice in a buffer (requests that overlap); a
/// buffer never completed; a level's place in the layout disagreeing with a read
/// or a loaded texture's bytes; a read or issue with no change open; a
/// handle of one kind used as the other; an object at a loaded handle in a
/// layout that writes; a loaded handle's object mapped; a texture view or
/// object in the streaming arena; a CPU reader's texture with an object; a
/// level not read back; pages the system would not take back; of the kept
/// textures (module comment): a mip texture with no name; a name found
/// with another description; a read of a change answered from the store; a
/// piece detiled again that differs from what filled the found texture; no
/// budget reported for the card.
const UNKNOWN: usize = 0;
const STALE: usize = 1;
const OTHER_DESC: usize = 2;
const OUTSIDE: usize = 3;
const UNLANDED: usize = 4;
const PLACE: usize = 5;
const NO_CHANGE: usize = 6;
const OTHER_KIND: usize = 7;
const LAYOUT: usize = 8;
const MAPPED: usize = 9;
const ARENA: usize = 10;
const READ_OBJECT: usize = 11;
const NOT_READ: usize = 12;
const NOT_GIVEN: usize = 13;
const KEPT_UNNAMED: usize = 14;
const KEPT_OTHER_DESC: usize = 15;
const KEPT_READ: usize = 16;
const KEPT_DIFFERENT: usize = 17;
const KEPT_NO_BUDGET: usize = 18;
const PREMISES: usize = 19;
const PREMISE_NAMES: [&str; PREMISES] = [
    "a handle not known",
    "a handle used after its release",
    "a view or an object of another description than the handle's",
    "bytes landing past a transient buffer, at a handle, or twice in a buffer",
    "a buffer never completed (a view of levels whose reads have not landed, a release with reads to land, a failed read)",
    "a level's place in the layout disagreeing with a read's or a loaded texture's bytes or size",
    "a read or an issue with no change open",
    "a handle of one kind used as the other (a mip handle's call with a loaded handle, or the reverse)",
    "a resource object at a loaded handle asked for in a layout that writes",
    "a loaded handle's resource object mapped",
    "a texture view or object in a resource's chunk of the streaming arena (must be none: loaded textures are at their handles)",
    "a CPU reader's loaded texture with a resource object (its state is the title's lists')",
    "a loaded texture's level not read back",
    "loaded textures' pages the system would not take back",
    "a mip texture with no name (no file record for its texinfo, or the texinfo before its file's table): never kept",
    "a name found in the store with another description than the change's (the name does not name one texture)",
    "a read made for a change answered from the store",
    "a piece of a found texture detiled again differs from what filled it (CMAC_KEPT_CHECK; expected 0)",
    "no budget reported for the card's memory (nothing is kept)",
];
/// Since the start, in every build.
static WRONG: [AtomicU64; PREMISES] = [const { AtomicU64::new(0) }; PREMISES];

/// A premise of the design found wrong: counted, said once per kind (with
/// `what`), in every build.
fn premise(kind: usize, what: impl FnOnce() -> String) {
    if WRONG[kind].fetch_add(1, Relaxed) == 0 {
        tracing::warn!(
            "mip handles: a premise is wrong: {}: {} (said once; counted in the line \"mip handles: premises\")",
            PREMISE_NAMES[kind],
            what()
        );
    }
}

// Per-frame counts (diagnostics builds).
const HANDED_WHOLE: usize = 0;
const HANDED_IN_PLACE: usize = 1;
const GROWN: usize = 2;
const SHRUNK: usize = 3;
const RELEASED: usize = 4;
const READS: usize = 5;
const READ_BYTES: usize = 6;
const DETILED_BYTES: usize = 7;
const CARD_COPIES: usize = 8;
const CARD_BYTES: usize = 9;
const VIEWS: usize = 10;
const VIEWS_DEVICE: usize = 11;
const EXCHANGED: usize = 12;
const SLOTS_REMADE: usize = 13;
const OBJECTS_ASKED: usize = 14;
const NO_UPLOAD: usize = 15;
const NOT_DETILED: usize = 16;
const LOADED_HANDED: usize = 17;
const LOADED_RELEASED: usize = 18;
const LOADED_BYTES: usize = 19;
const UNNAMED: usize = 20;
const OBJECTS_MADE: usize = 21;
const IMAGES_UPLOAD: usize = 22;
const IMAGES_CARD: usize = 23;
const WAIT_US: usize = 24;
const DISCARDED_BYTES: usize = 25;
const RESET_BYTES: usize = 26;
const SHARED_BYTES: usize = 27;
const OUTSIDE_ARENA: usize = 28;
const OUTSIDE_BYTES: usize = 29;
const NOTES_UNUSED: usize = 30;
const FROM_SHOWN: usize = 31;
const FROM_KEPT: usize = 32;
const NOT_FOUND: usize = 33;
const READS_SAVED: usize = 34;
const READ_BYTES_SAVED: usize = 35;
const KEPT_ENTERED: usize = 36;
const DROPPED: usize = 37;
const DROPPED_BYTES: usize = 38;
const SUPERSEDED: usize = 39;
const NOT_INDEXED: usize = 40;
const CHECK_COMPARED: usize = 41;
const CHECK_DIFFERENT: usize = 42;
const CHECK_UNCOMPARED: usize = 43;
/// The streamed bytes rearranged on the CPU (a part of [`DETILED_BYTES`]).
const CPU_DETILED_BYTES: usize = 44;
const COUNTS: usize = 45;

/// The release subset of the counts (the learning plan's Phase 0, 2026-12-23), monotonic, in
/// every build but counted only where streaming is measured (`blackbox::storage::active`, AMD
/// only): [`release_counts`] in this order.
const RELEASE_OF: [usize; 8] =
    [READS, READ_BYTES, DETILED_BYTES, NOT_DETILED, NO_UPLOAD, CARD_COPIES, CARD_BYTES, CPU_DETILED_BYTES];
static RELEASE: [AtomicU64; RELEASE_OF.len()] = [const { AtomicU64::new(0) }; RELEASE_OF.len()];

/// The place of count `i` in [`RELEASE`], if it is one.
#[inline]
const fn release_slot(i: usize) -> Option<usize> {
    let mut k = 0;
    while k < RELEASE_OF.len() {
        if RELEASE_OF[k] == i {
            return Some(k);
        }
        k += 1;
    }
    None
}

/// The release subset since the start: mip reads (the title's `read_into` calls), their
/// bytes, bytes made ready for the card (rearranged here or on the card), reads not
/// rearranged, reads with no upload memory, card copies, their bytes, bytes rearranged on the
/// CPU. All 0 where streaming is not measured.
pub fn release_counts() -> [u64; 8] {
    RELEASE.each_ref().map(|a| a.load(Relaxed))
}

thread_local! {
    /// The CPU rearranging of the streamed reads this thread landed, ns, since the last
    /// [`take_detile_ns`] (Phase 0, where streaming is measured).
    static DETILE_NS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The ns this thread spent rearranging in [`landed`] since the last call, emptied: cmac-hle's
/// storage worker moves them from the landing to the rearranging in its phase clock. A2
/// reuses this timer.
pub fn take_detile_ns() -> u64 {
    DETILE_NS.replace(0)
}

static FRAME: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

#[inline]
fn add(i: usize, n: u64) {
    #[cfg(feature = "diagnostics")]
    FRAME[i].fetch_add(n, Relaxed);
    #[cfg(not(feature = "diagnostics"))]
    let _ = &FRAME;
    if let Some(k) = release_slot(i)
        && crate::blackbox::storage::active()
    {
        RELEASE[k].fetch_add(n, Relaxed);
    }
    // In every build: the kept store's counts, for the session watch's
    // flicker line ([`watched`]). 2026-12-22.
    if let Some(count) = watched(i) {
        crate::flickerwatch::add(count, n);
    }
}

/// The count of `crate::flickerwatch` that count `i` of the handles' is said
/// by in every build: what the kept store found, did not find and dropped.
/// (Each caller names its count, so this is decided where [`add`] is built.)
#[inline]
const fn watched(i: usize) -> Option<crate::flickerwatch::Count> {
    use crate::flickerwatch::Count;
    match i {
        FROM_KEPT => Some(Count::KeptFromKept),
        FROM_SHOWN => Some(Count::KeptFromShown),
        NOT_FOUND => Some(Count::KeptNotFound),
        DROPPED => Some(Count::KeptDropped),
        SUPERSEDED => Some(Count::KeptSuperseded),
        NOT_INDEXED => Some(Count::KeptNotIndexed),
        _ => None,
    }
}

/// The premises found wrong since the start, of every kind ([`premise`]):
/// for the session watch's flicker line. 2026-12-22.
pub(crate) fn premises_wrong() -> u64 {
    WRONG.iter().map(|w| w.load(Relaxed)).sum()
}

#[cfg(test)]
mod watched_tests {
    use super::*;
    use crate::flickerwatch::{Count, get};

    #[test]
    fn the_kept_stores_counts_are_said_in_every_build_and_no_other() {
        let all = [
            (FROM_KEPT, Count::KeptFromKept),
            (FROM_SHOWN, Count::KeptFromShown),
            (NOT_FOUND, Count::KeptNotFound),
            (DROPPED, Count::KeptDropped),
            (SUPERSEDED, Count::KeptSuperseded),
            (NOT_INDEXED, Count::KeptNotIndexed),
        ];
        for i in 0..COUNTS {
            let want = all.iter().find(|(n, _)| *n == i).map(|(_, c)| *c);
            assert_eq!(watched(i), want, "count {i}");
        }
        // And a count of the store's reaches the watch's (other tests of
        // this module may count there too: at least what was added here).
        let before = get(Count::KeptSuperseded);
        add(SUPERSEDED, 3);
        assert!(get(Count::KeptSuperseded) >= before + 3);
    }
}

/// The drain made `n` slots showing a handle again (`Host::texture_send`).
pub(crate) fn remade(n: u64) {
    add(SLOTS_REMADE, n);
}

/// The periodic line, beside the allocator's (`crate::host`): in a
/// diagnostics build the handles' counts per frame; in every build the
/// premises found wrong since the start, when one of the counts moved since
/// the line last said them.
pub(crate) fn line(frames: f64) {
    #[cfg(feature = "diagnostics")]
    {
        let c: [f64; COUNTS] = std::array::from_fn(|i| FRAME[i].swap(0, Relaxed) as f64 / frames);
        let mb = |i: usize| c[i] / 1e6;
        if c.iter().any(|&n| n > 0.0) {
            let (live, buffers) = with_mips(|m| (m.slots.iter().filter(|s| s.record.is_some()).count(), m.buffers.len()));
            tracing::debug!(
                "mip handles per frame: handed out {:.2} whole, {:.2} in place; level sets grown {:.2}, shrunk {:.2}; \
                 released {:.2}; reads into transient buffers {:.2}, {:.2} MB; detiled {:.2} MB (reads with no upload \
                 memory {:.2}, slices not detiled {:.2}); card copies {:.1} subresources, {:.2} MB; views of handles \
                 {:.1}, through device 0x230 {:.2}; textures exchanged {:.2}, slots made again {:.1}; resource \
                 objects asked for at a handle {:.2}; now {live} handles, {buffers} buffers waiting for bytes",
                c[HANDED_WHOLE],
                c[HANDED_IN_PLACE],
                c[GROWN],
                c[SHRUNK],
                c[RELEASED],
                c[READS],
                mb(READ_BYTES),
                mb(DETILED_BYTES),
                c[NO_UPLOAD],
                c[NOT_DETILED],
                c[CARD_COPIES],
                mb(CARD_BYTES),
                c[VIEWS],
                c[VIEWS_DEVICE],
                c[EXCHANGED],
                c[SLOTS_REMADE],
                c[OBJECTS_ASKED],
            );
            let images = c[IMAGES_CARD].max(f64::MIN_POSITIVE);
            tracing::debug!(
                "loaded handles per frame: handed out {:.2}, released {:.2} ({:.2} named by nothing when made); detiled at the place {:.2} MB; resource objects made at a handle {:.2}; level images from upload memory {:.2}, read back from the card {:.2} (waited {:.3} ms each); pages given up {:.3} MB (discarded {:.3}, reset {:.3}); texture bytes on shared pages {:.3} MB; textures outside the arena {:.2} ({:.3} MB); noted textures not taken (released, or outside the place's chunks) {:.2}",
                c[LOADED_HANDED],
                c[LOADED_RELEASED],
                c[UNNAMED],
                mb(LOADED_BYTES),
                c[OBJECTS_MADE],
                c[IMAGES_UPLOAD],
                c[IMAGES_CARD],
                c[WAIT_US] / 1e3 / images,
                mb(DISCARDED_BYTES) + mb(RESET_BYTES),
                mb(DISCARDED_BYTES),
                mb(RESET_BYTES),
                mb(SHARED_BYTES),
                c[OUTSIDE_ARENA],
                mb(OUTSIDE_BYTES),
                c[NOTES_UNUSED],
            );
        }
        let (kept, kept_bytes, stored) = with_mips(|m| (m.store.kept.len(), m.store.kept_bytes, m.store.by_name.len()));
        let found = [FROM_SHOWN, FROM_KEPT, NOT_FOUND, KEPT_ENTERED, DROPPED, CHECK_COMPARED, CHECK_UNCOMPARED];
        if kept > 0 || found.iter().any(|&i| c[i] > 0.0) {
            let card = crate::cardmem::figures().map_or("not reported".to_owned(), |f| {
                let heaps = crate::texheap::bytes().map_or(String::new(), |[heaps, taken]| {
                    format!(
                        "; the host textures' heaps: {} MB, {} MB of them free ({} MB asked free by the budget now)",
                        heaps >> 20,
                        heaps.saturating_sub(taken) >> 20,
                        (f.used + f.reserve()).saturating_sub(f.target()) >> 20
                    )
                });
                format!(
                    "{} MB in use against a target of {} MB (a budget of {} MB, the reserve {} MB){heaps}",
                    f.used >> 20,
                    f.target() >> 20,
                    f.budget >> 20,
                    f.reserve() >> 20
                )
            });
            tracing::debug!(
                "kept mip textures per frame: changes answered from a shown texture {:.2}, from a kept one {:.2}, not \
                 found {:.2}; reads not made {:.2}, {:.2} MB; textures kept {:.2}, dropped for the limit {:.2} ({:.2} \
                 MB), kept ones replaced by a new texture of their name {:.2}, new textures of a name shown elsewhere \
                 (not indexed) {:.2}; the check: pieces compared {:.1}, different {:.2} (expected 0), with nothing to \
                 compare {:.1}; now {kept} kept textures, {:.1} MB, {} shown; the card: {card}",
                c[FROM_SHOWN],
                c[FROM_KEPT],
                c[NOT_FOUND],
                c[READS_SAVED],
                mb(READ_BYTES_SAVED),
                c[KEPT_ENTERED],
                c[DROPPED],
                mb(DROPPED_BYTES),
                c[SUPERSEDED],
                c[NOT_INDEXED],
                c[CHECK_COMPARED],
                c[CHECK_DIFFERENT],
                c[CHECK_UNCOMPARED],
                kept_bytes as f64 / 1e6,
                stored - kept,
            );
        }
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = frames;
    // Said when a count moved since the line last said them: the counts
    // only rise, so their sum tells.
    static SAID: AtomicU64 = AtomicU64::new(0);
    let wrong: [u64; PREMISES] = std::array::from_fn(|i| WRONG[i].load(Relaxed));
    let sum: u64 = wrong.iter().sum();
    if sum != SAID.swap(sum, Relaxed) {
        let all: Vec<String> =
            wrong.iter().zip(PREMISE_NAMES).filter(|(n, _)| **n > 0).map(|(n, name)| format!("{name} {n}")).collect();
        tracing::warn!("mip handles: premises found wrong since the start (each said once): {}", all.join("; "));
    }
}
