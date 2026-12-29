//! Upload memory for bytes the CPU sends to buffers in the card's memory.
//! A user cuts a piece of `n` bytes, writes the bytes into it, and queues a
//! copy out of it; the submission that takes the copy marks the piece taken
//! by its number. Pieces are cut from arenas of [`ARENA`] bytes, and an arena
//! is cut from again once nothing waits in it and the highest submission
//! that took a piece of it has finished. A piece of more than
//! [`ARENA_PIECE_MOST`] bytes is an upload buffer of its own, which the
//! caller retires once its copy is on a queue.
//! Rev 6, 2026-12-15: before growing a burst, the streaming trial may
//! append to never-used space in an older, still queued arena. Resetting
//! any arena always requires all pieces taken and their fences complete.
//!
//! Each user keeps its own [`Staging`] behind its own lock (the buffer
//! objects' uploads, `crate::shadow`; the fed heap, `crate::heapfeed`): the
//! arenas are cut and marked taken only under it. A piece is its upload's
//! alone from its cut until the submission that takes it has finished, and
//! a user may write it with the lock let go, if its takes wait for that
//! write (`crate::shadow`'s closes, 2026-12-22; `crate::heapfeed`'s
//! writers).
//!
//! The lock protects the arenas; the host's call that makes upload memory is
//! made with no lock held, since the submitting thread waits for the users'
//! locks. So [`Staging::cut`] never makes memory: where no arena has room
//! and none is free, or the piece is a buffer of its own, it says what is
//! wanted ([`Want`]). The user lets its lock go, has it made
//! ([`Want::make`]), takes the lock again and cuts the piece from what was
//! made ([`Staging::cut_with`]). An arena made by a thread that another
//! thread's arena overtook meanwhile is a spare. Idle spares go back
//! after the load ([`Staging::trim`]).
//!
//! What the users keep for it: a later copy of a place holds later bytes,
//! whichever threads make them. A piece's cut and its copy's queueing are
//! one section of the user's lock, and its bytes are read in that section
//! too, or after it with the copies of one place read one after another
//! (`crate::shadow`, `close_off_lock`).

use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{D3D12_RANGE, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON, ID3D12Resource};

use crate::host::host;

/// Bytes of an upload arena.
pub(crate) const ARENA: u64 = 16 << 20;
/// An upload of more than this gets a buffer of its own.
const ARENA_PIECE_MOST: u64 = 4 << 20;
const IDLE_MS: u64 = 5_000;
/// The same while the PC's memory is not short ([`Staging::trim`]).
const HELD_IDLE_MS: u64 = 60_000;

/// Upload memory cut for one upload: the CPU writes the piece, and the
/// copy of the submission that takes it reads it.
pub(crate) struct Piece {
    pub(crate) buffer: ID3D12Resource,
    /// Where the piece begins in `buffer`.
    pub(crate) offset: u64,
    /// Where the CPU writes it (`buffer`'s mapping at `offset`).
    pub(crate) data: *mut u8,
    /// The arena it was cut from; none for a buffer of its own.
    pub(crate) arena: Option<usize>,
}

/// One arena of upload memory.
struct Arena {
    buffer: ID3D12Resource,
    data: *mut u8,
    /// Bytes cut since it was last (re)started.
    used: u64,
    usage: Usage,
}

#[derive(Default)]
struct Usage {
    /// Pieces cut and not yet taken by a submission.
    waiting: u32,
    /// The highest submission that took a piece of it: it is used again
    /// once that one has finished and nothing waits in it.
    sent_in: u64,
    idle_since: Option<u64>,
}

impl Usage {
    fn reusable(&self, finished: u64) -> bool {
        self.waiting == 0 && self.sent_in <= finished
    }

    fn expired(&mut self, finished: u64, now: u64, idle_ms: u64) -> bool {
        self.reusable(finished) && now.saturating_sub(*self.idle_since.get_or_insert(now)) >= idle_ms
    }
}

/// 2026-12-15: prefer the smallest tail that will hold the entire cut.
/// Only extend an existing pending batch, never an arena known to have
/// an unfinished submission. Neither condition permits a rewind.
fn queued_tail<'a>(
    arenas: impl Iterator<Item = (usize, u64, &'a Usage)>,
    piece: u64,
    finished: u64,
) -> Option<usize> {
    arenas
        .filter(|&(_, used, usage)| {
            usage.waiting > 0 && usage.sent_in <= finished && ARENA.checked_sub(used).is_some_and(|tail| tail >= piece)
        })
        .max_by_key(|&(_, used, _)| used)
        .map(|(i, _, _)| i)
}

/// A user's arenas.
pub(crate) struct Staging {
    // Keep indices stable while queued pieces still refer to them.
    arenas: Vec<Option<Arena>>,
    /// The arena pieces are cut from now.
    current: Option<usize>,
    /// The name its arenas are given on the host.
    name: &'static str,
    /// Told of every upload buffer made: whether an arena, and its bytes.
    made: fn(bool, u64),
}

// SAFETY: the arenas' bookkeeping is the holder's of the `Staging` (each
// user keeps it behind its own lock), and each piece of their mappings is
// written by its one upload alone, under that lock or with it let go, and
// never while the arena is reused (it is not while the piece waits); D3D12
// objects are free-threaded.
unsafe impl Send for Staging {}

impl Staging {
    /// No arenas yet. `name`: what its arenas are called on the host;
    /// `made`: told of each upload buffer made (whether an arena, bytes).
    pub(crate) const fn new(name: &'static str, made: fn(bool, u64)) -> Staging {
        Staging { arenas: Vec::new(), current: None, name, made }
    }

    /// Upload memory for `len` bytes: from an arena, or a buffer of its own
    /// over [`ARENA_PIECE_MOST`]. Makes nothing: where that takes upload
    /// memory not yet made, what is wanted, which the caller makes with its
    /// lock let go and cuts from with [`Staging::cut_with`].
    pub(crate) fn cut(&mut self, len: u64) -> Result<Piece, Want> {
        let (name, made) = (self.name, self.made);
        let want = |own| Want { len, own, name, made };
        if len > ARENA_PIECE_MOST {
            return Err(want(true));
        }
        let piece = len.max(1).next_multiple_of(16);
        if !self.has_room(piece) && !self.resume(piece, crate::host::finished(), crate::rev5::streaming()) {
            return Err(want(false));
        }
        Ok(self.cut_current(piece))
    }

    /// Rev 6, 2026-12-15: a retired arena always wins. Only check tails
    /// on the slow path that otherwise requests another 16 MiB buffer.
    /// The caller still holds the user's lock through cut_current.
    fn resume(&mut self, piece: u64, finished: u64, streaming: bool) -> bool {
        let free = self
            .arenas
            .iter()
            .position(|a| a.as_ref().is_some_and(|a| a.usage.reusable(finished)));
        let i = if let Some(i) = free {
            self.arenas[i].as_mut().unwrap().used = 0;
            i
        } else if streaming {
            let candidates = self.arenas.iter().enumerate()
                .filter_map(|(i, a)| a.as_ref().map(|a| (i, a.used, &a.usage)));
            let Some(i) = queued_tail(candidates, piece, finished) else { return false };
            // Existing queued offsets are immutable. Leave used untouched.
            i
        } else {
            return false;
        };
        self.current = Some(i);
        true
    }

    /// Upload memory for `len` bytes from `made` (a [`Want`]'s, made with
    /// no lock held): a buffer of its own is the piece; an arena is added
    /// to the arenas, becomes the current one if that has no room for the
    /// piece, and the piece is cut from the current one. `Err(made)`, with
    /// nothing changed, where `made` cannot hold the piece (an arena for a
    /// piece over [`ARENA_PIECE_MOST`], a buffer of its own shorter than
    /// `len`): never for the `len` of the [`Want`] it was made for. The
    /// caller drops it with its lock let go.
    pub(crate) fn cut_with(&mut self, len: u64, made: Made) -> Result<Piece, Made> {
        if made.own {
            if made.len < len {
                return Err(made);
            }
            return Ok(Piece { buffer: made.buffer.take(), offset: 0, data: made.data, arena: None });
        }
        if len > ARENA_PIECE_MOST {
            return Err(made);
        }
        let arena = Some(Arena { buffer: made.buffer.take(), data: made.data, used: 0, usage: Usage::default() });
        let i = self.arenas.iter().position(Option::is_none).unwrap_or(self.arenas.len());
        if i == self.arenas.len() {
            self.arenas.push(arena);
        } else {
            self.arenas[i] = arena;
        }
        let piece = len.max(1).next_multiple_of(16);
        if !self.has_room(piece) {
            self.current = Some(i);
        }
        Ok(self.cut_current(piece))
    }

    /// [`Staging::cut_with`] of `made` where there is some and it holds the
    /// piece, else [`Staging::cut`]. What of `made` is not used stays in it,
    /// for the caller to drop with its lock let go.
    pub(crate) fn cut_from(&mut self, len: u64, made: &mut Option<Made>) -> Result<Piece, Want> {
        match made.take().map(|m| self.cut_with(len, m)) {
            Some(Ok(piece)) => Ok(piece),
            Some(Err(m)) => {
                *made = Some(m);
                self.cut(len)
            }
            None => self.cut(len),
        }
    }

    fn has_room(&self, piece: u64) -> bool {
        self.current.is_some_and(|i| self.arenas[i].as_ref().unwrap().used + piece <= ARENA)
    }

    /// A piece of `piece` bytes (on 16) from the current arena, which has
    /// room for it.
    fn cut_current(&mut self, piece: u64) -> Piece {
        let i = self.current.expect("an arena with room is current");
        let a = self.arenas[i].as_mut().unwrap();
        let at = a.used;
        a.used += piece;
        a.usage.waiting += 1;
        a.usage.idle_since = None;
        // SAFETY: inside the arena's mapping (`ARENA` bytes).
        Piece { buffer: a.buffer.clone(), offset: at, data: unsafe { a.data.add(at as usize) }, arena: Some(i) }
    }

    /// A piece cut from arena `arena` (a [`Piece`]'s) is taken by
    /// submission `number`: the arena is used again once that one has
    /// finished. Nothing for a buffer of its own.
    pub(crate) fn taken(&mut self, arena: Option<usize>, number: u64) {
        if let Some(i) = arena {
            let usage = &mut self.arenas[i].as_mut().unwrap().usage;
            usage.waiting = usage.waiting.saturating_sub(1);
            usage.sent_in = usage.sent_in.max(number);
        }
    }

    /// Takes spare arenas no upload has used for a while. Keep the current
    /// arena ready for the next cut. The caller drops the returned buffers
    /// outside its lock.
    ///
    /// 2026-12-29: while the PC's memory is not short one spare stays and the others go after a
    /// minute (`CMAC_KEEP_EMPTY_HEAPS`, as the heaps of placed buffers). The driver can hold every
    /// thread up for 200 ms to destroy one, the uploads that waited meanwhile need it again, and
    /// five seconds later it was idle once more.
    pub(crate) fn trim(&mut self, finished: u64, now: u64) -> Vec<ID3D12Resource> {
        let holds = crate::heaps::keep_empties_on() && !crate::commit::pressed();
        let (kept, idle_ms) = if holds { (1, HELD_IDLE_MS) } else { (0, IDLE_MS) };
        self.trim_after(finished, now, kept, idle_ms)
    }

    /// [`Staging::trim`] of the spares idle for `idle_ms`, but for `kept` of them.
    fn trim_after(&mut self, finished: u64, now: u64, mut kept: usize, idle_ms: u64) -> Vec<ID3D12Resource> {
        let mut released = Vec::new();
        for (i, slot) in self.arenas.iter_mut().enumerate() {
            if Some(i) != self.current && slot.as_mut().is_some_and(|a| a.usage.expired(finished, now, idle_ms)) {
                if kept > 0 {
                    kept -= 1;
                    continue;
                }
                released.push(slot.take().unwrap().buffer);
            }
        }
        released
    }
}

/// Upload memory a [`Staging::cut`] wants made: an arena, or a buffer of
/// its own of `len` bytes.
pub(crate) struct Want {
    len: u64,
    own: bool,
    name: &'static str,
    made: fn(bool, u64),
}

/// Allocates CPU-written, GPU-read staging memory.
///
/// Under Wine/Proton (`on_card == true`) while local card memory stays within
/// the placeable budget (`within_budget() == true`, i.e. `cardmem::may_place`,
/// `<= 80%` of the active local VRAM budget), prefers a card-mapped buffer
/// (`D3D12_HEAP_TYPE_GPU_UPLOAD` / ReBAR, matching `host::scratch_buffer` and
/// `descriptor::host`) and falls back to a standard `UPLOAD` buffer when
/// unavailable or out of VRAM. In vkd3d-proton (`libs/vkd3d/memory.c`), once
/// any buffer is allocated on `GPU_UPLOAD_HEAP`, automatic `UPLOAD -> ReBAR`
/// promotion is disabled (`has_used_gpu_upload_heap = 1`) and subsequent
/// `UPLOAD` allocations lose `VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT`; requesting
/// `card_mapped_buffer` directly keeps write-only staging arenas in ReBAR VRAM
/// instead of stranding upload reads across PCIe, while the `cardmem::may_place`
/// guard keeps VRAM-constrained (e.g. 8 GiB) adapters on host `UPLOAD` memory
/// once local usage nears budget.
///
/// On native Windows by [`on_card`].
fn allocate_staging<T>(
    on_card: bool,
    within_budget: impl FnOnce() -> bool,
    try_card: impl FnOnce() -> Option<T>,
    try_upload: impl FnOnce() -> Option<T>,
) -> Option<T> {
    if on_card && within_budget() {
        try_card().or_else(try_upload)
    } else {
        try_upload()
    }
}

/// What upload memory is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Use {
    /// An arena ([`Staging`]): used again and again.
    Arena,
    /// A buffer for one upload.
    Own,
    /// The streamed geometry's (`crate::pieces`): filled once from the front.
    Stream,
}

/// What `CMAC_STAGING_BAR` asks for: the upload memory that lies in the
/// card's memory the CPU maps.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Asked {
    Nothing,
    Arenas,
    Everything,
}

/// `None`: not said.
fn on_card_asked(value: Option<&str>) -> Option<Asked> {
    match value?.trim().to_ascii_lowercase().as_str() {
        "0" | "off" | "false" | "no" => Some(Asked::Nothing),
        "arenas" => Some(Asked::Arenas),
        "1" | "on" | "true" | "yes" => Some(Asked::Everything),
        _ => None,
    }
}

/// Whether upload memory for `what` lies in the card's memory: as `asked`,
/// else under Wine all but the streams, and on an NVIDIA card whose driver
/// makes `GPU_UPLOAD` heaps (`nvidia`) the arenas.
///
/// The driver keeps upload heaps in the card's memory by itself where it can,
/// but not in a process that makes `GPU_UPLOAD` heaps of its own, as ours does
/// (the lists' scratch memory, the title's heap, buffer objects). Then every
/// upload crosses the bus as a copy at the front of a submission, and the card's
/// cores wait for it. City flight, RTX 5070 Ti on PCIe 5.0 x16, 2026-12-25: 0.22 to
/// 0.29 ms a frame for 13 MB from the PC's memory, 0.05 ms from the card's; 58.0
/// frames a second against 57.5 (3 and 4 flights in turn). The streams stay in the
/// PC's memory: made anew on the card each time they held 59 to 85 frames a minute
/// over 25 ms, and used again (reference count 1, 16 MB each) still 12 to 19
/// against 2 to 9, for no more frames a second.
fn lies_on_card(what: Use, asked: Option<Asked>, wine: bool, nvidia: bool) -> bool {
    match asked {
        Some(Asked::Nothing) => false,
        Some(Asked::Arenas) => what == Use::Arena,
        Some(Asked::Everything) => true,
        None if wine => what != Use::Stream,
        None => nvidia && what == Use::Arena,
    }
}

/// [`lies_on_card`] on this PC.
fn on_card(host: &crate::host::Host, what: Use) -> bool {
    static KNOWN: OnceLock<(Option<Asked>, bool, bool)> = OnceLock::new();
    let &(asked, wine, nvidia) = KNOWN.get_or_init(|| {
        let asked = on_card_asked(std::env::var("CMAC_STAGING_BAR").ok().as_deref());
        let wine = crate::host::on_wine();
        let nvidia = !wine && host.is_discrete_nvidia() && host.gpu_upload_heaps();
        tracing::info!(?asked, wine, nvidia, "upload memory in the card's memory the CPU maps (CMAC_STAGING_BAR)");
        (asked, wine, nvidia)
    });
    lies_on_card(what, asked, wine, nvidia)
}

/// `bytes` of the card's memory the CPU maps, for upload memory: a piece of a
/// heap of ours where that can be, which costs no allocation of the kernel's.
/// Not zeroed.
fn card_memory(host: &crate::host::Host, bytes: u64) -> Option<(ID3D12Resource, *mut u8)> {
    if host.gpu_upload_heaps()
        && let Some(buffer) = crate::heaps::buffer(
            &host.device,
            crate::heaps::Kind::CardMapped,
            crate::hostmem::Pool::Upload,
            bytes,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_FLAG_NONE,
        )
    {
        let nothing_read = D3D12_RANGE::default();
        let mut data = std::ptr::null_mut();
        // SAFETY: a live buffer in a heap the CPU maps, mapped for as long as it lives.
        let mapped = unsafe { buffer.Map(0, Some(&raw const nothing_read), Some(&mut data)) };
        if mapped.is_ok() && !data.is_null() {
            crate::host::note_buffer("upload, placed on the card", &buffer, bytes);
            return Some((buffer, data.cast()));
        }
    }
    host.card_mapped_buffer(crate::hostmem::Pool::Upload, bytes)
}

/// `bytes` of memory the CPU writes and the card copies from, and never the
/// CPU reads: in the card's memory where [`on_card`] says so for `what`, the
/// host has such memory and it is not short of it, else upload memory.
pub(crate) fn upload_memory(host: &crate::host::Host, bytes: u64, what: Use) -> Option<(ID3D12Resource, *mut u8)> {
    allocate_staging(
        on_card(host, what),
        || crate::cardmem::may_place(bytes),
        || card_memory(host, bytes),
        || host.upload_buffer(crate::hostmem::Pool::Upload, bytes),
    )
}

impl Want {
    /// The length asked for where this is a buffer of its own.
    pub(crate) fn own_len(&self) -> Option<u64> {
        self.own.then_some(self.len)
    }

    /// The same with another length.
    pub(crate) fn with_len(mut self, len: u64) -> Self {
        self.len = len;
        self
    }

    /// [`Want::make`] for a close, which must keep the bytes now, before the
    /// title uses the memory again: if a whole arena could not be made, a
    /// buffer of its own for just this piece is tried, still with no lock
    /// held. Without it the close's bytes never go up and the copy on the
    /// card keeps the old ones until the next close.
    pub(crate) fn make_for_close(self) -> Option<Made> {
        self.make_for_close_with(Want::make)
    }

    fn make_for_close_with<T>(self, mut make: impl FnMut(Self) -> Option<T>) -> Option<T> {
        if self.own {
            return make(self);
        }
        let dedicated = Self { own: true, ..self };
        make(self).or_else(|| make(dedicated))
    }

    /// Makes it on the host, with no lock of the user's held (the host's
    /// call may wait). `None` if the host made no upload buffer.
    pub(crate) fn make(self) -> Option<Made> {
        let host = host()?;
        let bytes = if self.own { self.len } else { ARENA };
        let (buffer, data) = upload_memory(host, bytes, if self.own { Use::Own } else { Use::Arena })?;
        if !self.own {
            let name = self.name;
            crate::host::name(&buffer, || name.into());
        }
        (self.made)(!self.own, bytes);
        Some(Made { buffer: Fresh(Some(buffer), bytes), data, own: self.own, len: bytes })
    }
}

/// Upload memory made for a [`Want`], for [`Staging::cut_with`].
pub(crate) struct Made {
    buffer: Fresh,
    data: *mut u8,
    own: bool,
    len: u64,
}

impl Made {
    /// A buffer of its own used again: `len` bytes mapped at `data`.
    pub(crate) fn own_buffer(buffer: ID3D12Resource, data: *mut u8, len: u64) -> Self {
        Self { buffer: Fresh(Some(buffer), len), data, own: true, len }
    }
}

/// A buffer just made (and its bytes), until a piece is cut from it. One that
/// is not needed after all, another thread having made its own meanwhile, goes
/// on the release thread (`crate::releases`, 2026-12-22): its maker holds no
/// lock here, but other threads are just then making theirs.
struct Fresh(Option<ID3D12Resource>, u64);

impl Fresh {
    fn take(mut self) -> ID3D12Resource {
        self.0.take().expect("a fresh buffer is taken once")
    }
}

impl Drop for Fresh {
    fn drop(&mut self) {
        if let Some(buffer) = self.0.take() {
            crate::releases::release_one(buffer, self.1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spare_waits_for_every_piece_and_its_last_submission() {
        let mut usage = Usage { waiting: 1, sent_in: 12, idle_since: None };
        assert!(!usage.expired(12, 0, IDLE_MS));
        assert!(!usage.expired(12, IDLE_MS, IDLE_MS));
        usage.waiting = 0;
        usage.sent_in = 14;
        assert!(!usage.expired(13, 2 * IDLE_MS, IDLE_MS));
        let idle_since = 3 * IDLE_MS;
        assert!(!usage.expired(14, idle_since, IDLE_MS));
        assert!(!usage.expired(14, idle_since + IDLE_MS - 1, IDLE_MS));
        assert!(usage.expired(14, idle_since + IDLE_MS, IDLE_MS));
        assert!(!usage.expired(14, idle_since + IDLE_MS, HELD_IDLE_MS));
    }

    /// Rev 6, 2026-12-15: an exact tail from an active batch wins over
    /// a larger one. Exclude live fences, idle slots and invalid extents.
    #[test]
    fn queued_tails_consider_only_wholly_unused_space_after_prior_fences() {
        let pending = Usage { waiting: 1, sent_in: 3, idle_since: None };
        let live = Usage { waiting: 2, sent_in: 7, idle_since: None };
        let idle = Usage::default();
        let slots = [
            (0, ARENA - 512, &pending),
            (1, ARENA - 128, &live),
            (2, ARENA - 256, &pending),
            (3, ARENA - 16, &idle),
            (4, ARENA + 16, &pending),
        ];
        let best = |piece, finished| queued_tail(slots.iter().copied(), piece, finished);
        assert_eq!(best(128, 2), None);
        assert_eq!(best(128, 3), Some(2));
        assert_eq!(best(128, 7), Some(1));
        assert_eq!(best(256, 7), Some(2));
        assert_eq!(best(272, 7), Some(0));
        assert_eq!(best(528, 7), None);
    }

    /// 2026-12-15: replay a pending burst against two live mappings.
    /// Verify the untouched offset, the last piece and the final fence.
    #[test]
    #[ignore = "requires D3D12 upload buffers"]
    fn queued_tail_appends_without_recycling_a_single_live_byte() {
        let mut staging = Staging::new("test upload", |_, _| {});
        let make = || Want { len: ARENA_PIECE_MOST, own: false, name: "test upload", made: |_, _| {} }.make().unwrap();
        let first = staging.cut_with(4 << 20, make()).ok().unwrap();
        for size in [4 << 20, 4 << 20, 3 << 20] {
            assert_eq!(staging.cut(size).ok().unwrap().arena, first.arena);
        }
        let next = staging.cut_with(4 << 20, make()).ok().unwrap();
        for _ in 0..3 {
            assert_eq!(staging.cut(4 << 20).ok().unwrap().arena, next.arena);
        }
        assert_ne!(first.arena, next.arena);
        assert!(!staging.resume(1 << 20, 0, false));
        assert!(!staging.resume(2 << 20, 0, true));
        assert!(staging.resume(1 << 20, 0, true));
        let tail = staging.cut_current(1 << 20);
        assert_eq!((tail.arena, tail.offset), (first.arena, 15 << 20));
        assert_eq!(tail.buffer, first.buffer);
        for _ in 0..4 {
            staging.taken(first.arena, 11);
        }
        assert!(!staging.resume(16, 11, true));
        staging.taken(tail.arena, 12);
        assert!(!staging.resume(16, 11, true));
        assert!(staging.resume(16, 12, true));
        let recycled = staging.cut_current(16);
        assert_eq!((recycled.arena, recycled.offset), (first.arena, 0));
    }

    #[test]
    fn a_close_tries_just_its_own_piece_when_no_arena_can_be_made() {
        let want = |len, own| Want { len, own, name: "test upload", made: |_, _| {} };
        // The arena is made: nothing else is asked for.
        let mut asked = Vec::new();
        let got = want(4096, false).make_for_close_with(|w| {
            asked.push((w.own, w.len));
            Some(w.own)
        });
        assert_eq!((got, asked), (Some(false), vec![(false, 4096)]));
        // Refused: the piece alone, of the same length.
        let mut asked = Vec::new();
        let got = want(4096, false).make_for_close_with(|w| {
            asked.push((w.own, w.len));
            w.own.then_some(true)
        });
        assert_eq!((got, asked), (Some(true), vec![(false, 4096), (true, 4096)]));
        // A piece that is a buffer of its own already is asked for once.
        let mut asked = 0;
        let got: Option<()> = want(ARENA_PIECE_MOST + 1, true).make_for_close_with(|w| {
            assert!(w.own);
            asked += 1;
            None
        });
        assert_eq!((got, asked), (None, 1));
    }

    #[test]
    fn the_switch_says_where_upload_memory_lies_or_nothing() {
        assert_eq!(on_card_asked(None), None);
        assert_eq!(on_card_asked(Some("")), None);
        assert_eq!(on_card_asked(Some("card")), None);
        assert_eq!(on_card_asked(Some(" 1 ")), Some(Asked::Everything));
        assert_eq!(on_card_asked(Some("On")), Some(Asked::Everything));
        assert_eq!(on_card_asked(Some("arenas")), Some(Asked::Arenas));
        assert_eq!(on_card_asked(Some("0")), Some(Asked::Nothing));
        assert_eq!(on_card_asked(Some("off")), Some(Asked::Nothing));
    }

    #[test]
    fn what_is_used_again_lies_on_an_nvidia_card() {
        let uses = |asked, wine, nvidia| [Use::Arena, Use::Stream, Use::Own].map(|what| lies_on_card(what, asked, wine, nvidia));
        assert_eq!(uses(None, false, true), [true, false, false]);
        // Another card under Windows, or no such heaps: as before.
        assert_eq!(uses(None, false, false), [false; 3]);
        assert_eq!(uses(None, true, false), [true, false, true]);
        for (wine, nvidia) in [(false, true), (false, false), (true, false)] {
            assert_eq!(uses(Some(Asked::Nothing), wine, nvidia), [false; 3]);
            assert_eq!(uses(Some(Asked::Arenas), wine, nvidia), [true, false, false]);
            assert_eq!(uses(Some(Asked::Everything), wine, nvidia), [true; 3]);
        }
    }

    #[test]
    fn allocate_staging_gates_card_mapped_on_wine_budget_and_falls_back_to_upload() {
        let mut fallback_called = false;
        let got = allocate_staging(
            true,
            || true,
            || Some("card_mapped"),
            || {
                fallback_called = true;
                Some("upload")
            },
        );
        assert_eq!(got, Some("card_mapped"));
        assert!(!fallback_called, "fallback must not run when card-mapped allocation succeeds");

        let got = allocate_staging(true, || true, || None, || Some("upload"));
        assert_eq!(got, Some("upload"));

        let got: Option<&str> = allocate_staging(true, || true, || None, || None);
        assert_eq!(got, None);

        // Over local VRAM budget under Wine: must skip card-mapped and stay on host UPLOAD.
        let mut card_called = false;
        let got = allocate_staging(
            true,
            || false,
            || {
                card_called = true;
                Some("card_mapped")
            },
            || Some("upload"),
        );
        assert_eq!(got, Some("upload"));
        assert!(!card_called, "over-budget Wine path must not try card-mapped allocation");

        // Native Windows: must neither query the Wine budget gate nor try card-mapped.
        let mut budget_called = false;
        let mut card_called = false;
        let got = allocate_staging(
            false,
            || {
                budget_called = true;
                true
            },
            || {
                card_called = true;
                Some("card_mapped")
            },
            || Some("upload"),
        );
        assert_eq!(got, Some("upload"));
        assert!(!budget_called, "native Windows path must not query the Wine budget gate");
        assert!(!card_called, "native Windows path must not try card-mapped allocation");
    }

    #[test]
    #[ignore = "requires D3D12 upload buffers"]
    fn trimming_a_spare_preserves_the_indices_of_queued_uploads() {
        let mut staging = Staging::new("test upload", |_, _| {});
        let make = || Want { len: ARENA_PIECE_MOST, own: false, name: "test upload", made: |_, _| {} }.make().unwrap();
        let first = staging.cut_with(ARENA_PIECE_MOST, make()).ok().unwrap();
        for _ in 1..ARENA / ARENA_PIECE_MOST {
            let piece = staging.cut(ARENA_PIECE_MOST).ok().unwrap();
            staging.taken(piece.arena, 7);
        }
        let active = staging.cut_with(ARENA_PIECE_MOST, make()).ok().unwrap();
        assert_eq!(first.arena, Some(0));
        assert_eq!(active.arena, Some(1));

        assert!(staging.trim_after(7, IDLE_MS, 0, IDLE_MS).is_empty());
        staging.taken(first.arena, 8);
        assert!(staging.trim_after(7, IDLE_MS * 2, 0, IDLE_MS).is_empty());
        assert!(staging.trim_after(8, IDLE_MS * 3, 0, IDLE_MS).is_empty());
        assert!(staging.trim_after(8, IDLE_MS * 4, 1, IDLE_MS).is_empty(), "one stays while memory has room");
        let released = staging.trim_after(8, IDLE_MS * 4, 0, IDLE_MS);
        assert_eq!(released.as_slice(), &[first.buffer]);
        assert!(staging.arenas[0].is_none());
        staging.taken(active.arena, 9);
        let _ = staging.cut_with(ARENA_PIECE_MOST, make()).ok().unwrap();
        assert_eq!(staging.arenas.len(), 2);
        assert_eq!(staging.arenas[1].as_ref().unwrap().usage.sent_in, 9);
    }
}
