//! One home for every page (the memory redesign's first steps, 2026-12-09):
//! which title memory the landing of shader writes and the compare after the
//! lists are spent on (`MUD_HOME_CENSUS=1`, counts only), and what shaders
//! write in the title's buffers made for its GPU to write left on the card
//! (`MUD_HOME_GPU=1`, by `crate::wcheap`'s rule). Both off by default.
//!
//! **The census.** Every piece landed (`crate::land::piece`), every range
//! compared on the card after the lists and every run of pieces hashed again
//! after a send (`Host::card_before`) is counted by where it lies:
//! - the memory, by the title's reservation: the render-target pool, the
//!   write-combined heap, a coherent heap, below 4 GiB (the 32-bit graphics
//!   heap), other write-combined memory, the rest;
//! - the buffer the title created there (`gbuf_create_resource`, told by
//!   `crate::wcheap::registering` whatever `MUD_FINALS` says), by what it was
//!   made as: a readback object (the readback mark), a ring member, an
//!   unordered-access buffer, a copy destination, another bind, or no
//!   creation seen (memory outside the title's buffers, or a buffer made
//!   another way); and whether `MUD_HOME_GPU`'s rule holds for it;
//!
//! and the copies that took the most are named (address, bytes, buffer or
//! window, memory, bind and flags). Every ten seconds a line, per frame, in
//! the log and the recording (F2), with the CPU sides that copies only the
//! GPU uses keep in the PC's memory (nothing reads them).
//!
//! **Shader writes left on the card** (`MUD_HOME_GPU=1`): a buffer the
//! title creates in its write-combined heap with the unordered-access or a
//! copy-destination bind, allocating its memory, that is not a readback
//! object and not a ring member (but the members of the rings larp's reading
//! takes: `crate::wcheap`'s rule), is claimed ([`claim`]) from its creation
//! to its release. Its copy (`crate::shadow::Shadow`, `home_gpu`) is
//! refreshed from title memory as any copy is (the write watch, the guards:
//! the title's CPU does write such buffers, outside its write locks too), but
//! what shaders write in it is never declared, so never hashed, compared,
//! fetched or landed: the GPU-to-CPU way alone is left out. (The first form,
//! 2026-12-09 morning, made such copies `gpu_only`, as `MUD_FINALS` takes
//! them: no refresh, whole sends only at write locks. The player's car came
//! out lime green: the title writes those buffers outside its locks.)
//!
//! What it assumes: the title's CPU does not read what shaders wrote there
//! (title memory never gets it). And where the title writes a 4 KiB part the
//! card's shaders also write, the refresh sends the part whole, the title's
//! older bytes over what the card wrote beside its own
//! (`MUD_HOME_GPU=2`: only the dwords the title changed go up,
//! `Shadow::keep_stores`; that misses a write of the value already there).
//!
//! When it applies: a buffer is claimed as it is created, while the switch
//! is given (or named by a diagnostics build's `MUD_AB`); whether a claimed
//! copy's shader writes are left out is asked as they are declared, so
//! `MUD_AB` turns it on and off phase by phase for every claimed copy. A
//! copy turned back on lands from its next declared write on; what its
//! shaders wrote before that lands when the compare finds the piece changed
//! again.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, RwLock};

/// Whether the title's CPU reads claimed buffers (`MUD_HOME_READPROBE`).
mod probe;

// ----- The switches -----

/// `MUD_HOME_CENSUS=1`: the census (counts only; off by default).
pub(crate) fn census_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("MUD_HOME_CENSUS").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!(
                "home census (MUD_HOME_CENSUS=1): what is landed, compared and hashed, by the memory and the title's buffer \
                 it lies in, a line every ten seconds"
            );
        }
        on
    })
}

/// `MUD_HOME_GPU` as given at launch: 0 off, 1 on, 2 on with only the
/// dwords the title changed sent up. 2 by default since 2026-12-09 (`=0`
/// off): standing still at native 1440p it took the frame from 23.4 to
/// 19.7 ms (42.8 to 50.8 fps), landed pieces from 399 to 0 a frame and
/// compares from 4,119 to 75 pieces; the read probe saw the title's code
/// read none of those buffers in two minutes (919 writes, sent up), and the
/// player and car looked as without it (1 made the car lime green: whole
/// parts sent over the card's writes; 1, reworked, a black picture).
fn gpu_given() -> u8 {
    static GIVEN: OnceLock<u8> = OnceLock::new();
    *GIVEN.get_or_init(|| {
        let given = match std::env::var("MUD_HOME_GPU").as_deref().map(str::trim) {
            Ok("0") => 0,
            Ok("1") => 1,
            _ => 2,
        };
        if given > 0 {
            tracing::info!(
                given,
                "shader writes left on the card (MUD_HOME_GPU): in buffers the title makes for its GPU to write, never \
                 compared or landed; the title's writes go up as to any copy (2: only the dwords it changed)"
            );
        }
        given
    })
}

/// `MUD_HOME_GPU=1` or `2` as given at launch.
fn gpu_asked() -> bool {
    gpu_given() > 0
}

/// `MUD_HOME_GPU=2`: of a claimed copy in the card's memory only the dwords
/// the title changed go up (`crate::shadow::Shadow::keep_stores`).
pub(crate) fn dwords_only() -> bool {
    gpu_given() == 2
}

/// `MUD_AB`'s number for `MUD_HOME_GPU`, if it names it (diagnostics).
#[cfg(feature = "diagnostics")]
fn gpu_bit() -> Option<u32> {
    static BIT: OnceLock<Option<u32>> = OnceLock::new();
    *BIT.get_or_init(|| crate::ab::bit("MUD_HOME_GPU"))
}

/// Whether claimed copies' shader writes are left on the card now
/// (diagnostics builds: as `MUD_AB` says, if it names it).
pub(crate) fn gpu_now() -> bool {
    #[cfg(feature = "diagnostics")]
    {
        if let Some(bit) = gpu_bit() {
            return crate::ab::on(bit);
        }
    }
    gpu_asked()
}

/// Whether `MUD_HOME_GPU` claims buffers in this run: given, or named by
/// `MUD_AB`.
pub(crate) fn gpu_wanted() -> bool {
    #[cfg(feature = "diagnostics")]
    {
        if gpu_bit().is_some() {
            return true;
        }
    }
    gpu_asked()
}

/// `MUD_HOME_GPU_WIDE=1` (off by default): the claim's rule also takes
/// unordered-access buffers outside the write-combined heap (memory the
/// title gives the creation, not a coherent heap's), with the same
/// exclusions (readback objects, ring members, kinds caught read): in the
/// run of 2026-12-09 evening the compare after the lists that stayed with
/// `MUD_HOME_GPU=2` was two such buffers' (flags 0x1c80), 75 pieces a frame
/// that landed nothing, and its lists cost the card about 2 ms a frame.
/// On by default since 2026-12-09 (`=0` off): with it, standing still at
/// native 1440p, compares 75 -> 0 pieces a frame, the card's gaps between
/// lists 6.4 -> 4.0 ms, the title's code read none of those buffers (875
/// writes, sent up) and the picture was right.
fn wide_asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("MUD_HOME_GPU_WIDE").map_or(true, |v| v.trim() != "0");
        if on {
            tracing::info!("MUD_HOME_GPU_WIDE=1: unordered-access buffers outside the write-combined heap claimed too");
        }
        on
    })
}

/// `MUD_AB`'s number for `MUD_HOME_GPU_WIDE`, if it names it (diagnostics).
#[cfg(feature = "diagnostics")]
fn wide_bit() -> Option<u32> {
    static BIT: OnceLock<Option<u32>> = OnceLock::new();
    *BIT.get_or_init(|| crate::ab::bit("MUD_HOME_GPU_WIDE"))
}

/// Whether claims made by [`wide_asked`]'s rule leave their shader writes
/// on the card now (diagnostics builds: as `MUD_AB` says, if it names it).
pub(crate) fn wide_now() -> bool {
    #[cfg(feature = "diagnostics")]
    {
        if let Some(bit) = wide_bit() {
            return crate::ab::on(bit);
        }
    }
    wide_asked()
}

/// Whether buffers outside the write-combined heap are claimed in this run
/// (given, or named by `MUD_AB`).
pub(crate) fn wide_wanted() -> bool {
    #[cfg(feature = "diagnostics")]
    {
        if wide_bit().is_some() {
            return true;
        }
    }
    wide_asked()
}

/// Whether either switch needs the title's creations told
/// (`crate::wcheap::detours_wanted`).
pub(crate) fn wanted() -> bool {
    census_on() || gpu_wanted()
}

// ----- What the title created -----

/// What the title created a buffer as.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    /// The readback mark (bit 2 of the GPU's kind, `(mem_flags >> 3) & 2`).
    Readback = 0,
    /// Made inside `gbuf_ring_fill`.
    Ring,
    /// The unordered-access bind (0x80).
    Unordered,
    /// A copy-destination bind (0x104, 0x108).
    CopyDest,
    /// Any other bind.
    OtherBind,
    /// No creation of the title's seen there.
    Unseen,
}

const KINDS: usize = 6;
const KIND_NAMES: [&str; KINDS] =
    ["readback objects", "ring members", "unordered access", "copy destinations", "other binds", "no creation seen"];

/// What a creation with these bind flags and mem_flags made (`ring`: inside
/// `gbuf_ring_fill`).
pub(crate) fn kind_of(bind: u16, mem_flags: u16, ring: bool) -> Kind {
    if (mem_flags >> 3) & 2 != 0 {
        Kind::Readback
    } else if ring {
        Kind::Ring
    } else if bind & 0x80 != 0 {
        Kind::Unordered
    } else if bind == 0x104 || bind == 0x108 {
        Kind::CopyDest
    } else {
        Kind::OtherBind
    }
}

/// A buffer the title created.
#[derive(Clone, Copy, Debug)]
struct Made {
    end: usize,
    kind: Kind,
    bind: u16,
    mem_flags: u16,
    /// `MUD_HOME_GPU`'s rule holds for it.
    rule: bool,
    /// It was taken (the GPU's alone: `MUD_HOME_GPU`, `MUD_FINALS`, or a
    /// readback object).
    taken: bool,
}

/// The title's buffers by start, while the census is on; they never overlap
/// (a creation over another's memory replaces it).
static MADE: RwLock<BTreeMap<usize, Made>> = RwLock::new(BTreeMap::new());
static ANY_MADE: AtomicBool = AtomicBool::new(false);
/// At most so many are kept (a release never seen would pile up): past it
/// the map starts again.
const MADE_MOST: usize = 1 << 20;

/// The title created a buffer at `[start, start + len)` (`crate::wcheap`):
/// bind flags, mem_flags, whether it is a ring member, whether the take's
/// rule holds, whether it was taken.
pub(crate) fn created(start: usize, len: usize, bind: u16, mem_flags: u16, ring: bool, rule: bool, taken: bool) {
    if !census_on() {
        return;
    }
    note_made(start, len, Made { end: start.saturating_add(len), kind: kind_of(bind, mem_flags, ring), bind, mem_flags, rule, taken });
}

fn note_made(start: usize, len: usize, made: Made) {
    if len == 0 {
        return;
    }
    let mut map = MADE.write().unwrap_or_else(|e| e.into_inner());
    if map.len() >= MADE_MOST {
        map.clear();
    }
    let before = map.range(..start).next_back().filter(|(_, m)| m.end > start).map(|(&s, _)| s);
    let over: Vec<usize> = before.into_iter().chain(map.range(start..made.end).map(|(&s, _)| s)).collect();
    for s in over {
        map.remove(&s);
    }
    map.insert(start, made);
    ANY_MADE.store(true, Relaxed);
}

/// The title released the buffer at `start` (or its creation failed).
pub(crate) fn released(start: usize) {
    if !ANY_MADE.load(Relaxed) {
        return;
    }
    MADE.write().unwrap_or_else(|e| e.into_inner()).remove(&start);
}

/// The buffer the title created that holds `at`, with its start.
fn made_at(at: usize) -> Option<(usize, Made)> {
    if !ANY_MADE.load(Relaxed) {
        return None;
    }
    MADE.read().unwrap_or_else(|e| e.into_inner()).range(..=at).next_back().filter(|(_, m)| m.end > at).map(|(&s, &m)| (s, m))
}

// ----- Claimed buffers (`MUD_HOME_GPU`) -----

/// A buffer whose shader writes stay on the card: its end, bind flags and
/// mem_flags (for the line).
#[derive(Clone, Copy, Debug)]
struct Claim {
    end: usize,
    bind: u16,
    mem_flags: u16,
    /// Claimed by `MUD_HOME_GPU_WIDE`'s rule ([`wide_now`]).
    wide: bool,
}

/// Claimed buffers by start; they never overlap.
static CLAIMS: RwLock<BTreeMap<usize, Claim>> = RwLock::new(BTreeMap::new());
static ANY_CLAIM: AtomicBool = AtomicBool::new(false);
/// Claimed now, and their bytes.
static CLAIMED_NOW: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The claims sharing a byte with `[from, to)`, by start.
fn claims_meeting(map: &BTreeMap<usize, Claim>, from: usize, to: usize) -> Vec<usize> {
    let before = map.range(..from).next_back().filter(|(_, c)| c.end > from).map(|(&s, _)| s);
    before.into_iter().chain(map.range(from..to).map(|(&s, _)| s)).collect()
}

/// Takes the claims at `starts` out of `map`, with their ranges.
fn unclaimed(map: &mut BTreeMap<usize, Claim>, starts: Vec<usize>) -> Vec<(usize, usize)> {
    let mut gone = Vec::new();
    for start in starts {
        if let Some(c) = map.remove(&start) {
            CLAIMED_NOW[0].fetch_sub(1, Relaxed);
            CLAIMED_NOW[1].fetch_sub((c.end - start) as u64, Relaxed);
            GPU[UNCLAIMS].fetch_add(1, Relaxed);
            gone.push((start, c.end));
        }
    }
    gone
}

/// Copies made under a claim that ended go (the memory may hold another
/// buffer next); the read probe gives its pages back first.
fn let_go(gone: Vec<(usize, usize)>) {
    for (start, end) in gone {
        probe::forget(start, end);
        crate::shadow::let_go_home(start as u64, end as u64);
    }
}

/// What a buffer the title's CPU was caught reading was made with (bind
/// flags, mem_flags, bytes): such buffers are not claimed for the rest of the
/// run (`MUD_HOME_GPU_EXEMPT_READ=1`, [`exempt`]).
static EXEMPT: Mutex<Vec<(u16, u16, usize)>> = Mutex::new(Vec::new());
/// Since the start: buffers left unclaimed as read by the title, creations
/// not claimed for being of such a kind; read locks the title took on
/// claimed buffers.
static EXEMPTED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The claim of the buffer at `start` ends because the title's CPU read it
/// (the read probe, or a read lock): its copy keeps its bytes and lands what
/// shaders write from its next declared write on, and buffers of its kind
/// are not claimed again.
pub(crate) fn exempt(start: usize) {
    let gone = {
        let mut map = CLAIMS.write().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = map.get(&start) {
            let kind = (c.bind, c.mem_flags, c.end - start);
            let mut exempt = EXEMPT.lock().unwrap_or_else(|e| e.into_inner());
            if !exempt.contains(&kind) {
                exempt.push(kind);
            }
        }
        unclaimed(&mut map, vec![start])
    };
    for (start, end) in gone {
        EXEMPTED[0].fetch_add(1, Relaxed);
        probe::forget(start, end);
        crate::shadow::home_ended(start as u64, end as u64);
        tracing::info!(
            start = format_args!("{start:#x}"),
            len = end - start,
            "HOME: a buffer the title's CPU reads stays an ordinary copy, and its kind is not claimed again \
             (MUD_HOME_GPU_EXEMPT_READ)"
        );
    }
}

/// For the read probe's line: the kinds left unclaimed.
fn exempt_text() -> String {
    let kinds = EXEMPT.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if kinds.is_empty() {
        return String::new();
    }
    let named: Vec<String> =
        kinds.iter().take(12).map(|&(bind, flags, len)| format!("bind {bind:#x} flags {flags:#x} {len:#x} bytes")).collect();
    format!(
        " ({} kinds: {}; creations of them not claimed since {})",
        kinds.len(),
        named.join(", "),
        EXEMPTED[1].load(Relaxed)
    )
}

/// The title took a read lock on the buffer at `memory`: if it is claimed,
/// the title reads it (counted; with `MUD_HOME_GPU_EXEMPT_READ=1` its claim
/// ends, [`exempt`]).
pub(crate) fn read_locked(memory: usize) {
    if !ANY_CLAIM.load(Relaxed) || claim_at(memory).is_none() {
        return;
    }
    EXEMPTED[2].fetch_add(1, Relaxed);
    probe::read_locked();
    if probe::exempt_on() {
        exempt(memory);
    }
}

/// The kernel (or a copy of ours it makes) is to write `[at, at + len)` of
/// title memory (`crate::watch`): the read probe opens its pages there.
pub(crate) fn kernel_writes(at: usize, len: usize) {
    probe::opening(at, len);
}

/// Whether `at` lies in a claimed buffer, whose shader writes stay on the card
/// (diagnostics: `crate::descriptor::host`'s `MUD_BLANK_READS`, for textures
/// read from that memory).
#[cfg(feature = "diagnostics")]
pub(crate) fn claimed_at(at: usize) -> bool {
    claim_holding(at).is_some()
}

/// The claim holding `at`, if any: start, end, bind flags, mem_flags.
fn claim_holding(at: usize) -> Option<(usize, usize, u16, u16)> {
    if !ANY_CLAIM.load(Relaxed) {
        return None;
    }
    CLAIMS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .range(..=at)
        .next_back()
        .filter(|(_, c)| c.end > at)
        .map(|(&s, c)| (s, c.end, c.bind, c.mem_flags))
}

/// The title created the buffer `[start, start + len)` with these bind flags
/// and mem_flags, and `crate::wcheap`'s rule holds for it: what its shaders
/// write stays on the card (`MUD_HOME_GPU`). A claim over the same memory
/// whose release was not seen ends. False if any of it is the render-target
/// pool's (only the GPU's already), or a buffer of its kind was caught read
/// by the title (`MUD_HOME_GPU_EXEMPT_READ=1`). `wide`: claimed by
/// `MUD_HOME_GPU_WIDE`'s rule (outside the write-combined heap).
pub(crate) fn claim(start: usize, len: usize, bind: u16, mem_flags: u16, wide: bool) -> bool {
    let end = start.saturating_add(len);
    if len == 0 || crate::watch::gpu_only(start, end) {
        return false;
    }
    if probe::exempt_on() && EXEMPT.lock().unwrap_or_else(|e| e.into_inner()).contains(&(bind, mem_flags, len)) {
        EXEMPTED[1].fetch_add(1, Relaxed);
        return false;
    }
    let gone = {
        let mut map = CLAIMS.write().unwrap_or_else(|e| e.into_inner());
        let over = claims_meeting(&map, start, end);
        let gone = unclaimed(&mut map, over);
        map.insert(start, Claim { end, bind, mem_flags, wide });
        ANY_CLAIM.store(true, Relaxed);
        CLAIMED_NOW[0].fetch_add(1, Relaxed);
        CLAIMED_NOW[1].fetch_add(len as u64, Relaxed);
        GPU[CLAIMS_MADE].fetch_add(1, Relaxed);
        gone
    };
    let_go(gone);
    probe::queue(start, end);
    true
}

/// The buffer at `start` was released (or its creation failed): its claim,
/// if any, ends.
pub(crate) fn unclaim(start: usize) {
    if !ANY_CLAIM.load(Relaxed) {
        return;
    }
    let gone = unclaimed(&mut CLAIMS.write().unwrap_or_else(|e| e.into_inner()), vec![start]);
    let_go(gone);
}

/// The title created a buffer over `[start, start + len)` that is not
/// claimed: claims there (whose release was not seen) end.
pub(crate) fn unclaim_meeting(start: usize, len: usize) {
    if !ANY_CLAIM.load(Relaxed) {
        return;
    }
    let gone = {
        let mut map = CLAIMS.write().unwrap_or_else(|e| e.into_inner());
        let over = claims_meeting(&map, start, start.saturating_add(len.max(1)));
        unclaimed(&mut map, over)
    };
    let_go(gone);
}

/// Whether the buffer `[start, end)` is claimed, exactly (for its copy:
/// `crate::shadow::Shadow`): `Some(wide)`, whether by
/// `MUD_HOME_GPU_WIDE`'s rule.
pub(crate) fn claimed_exact(start: usize, end: usize) -> Option<bool> {
    if !ANY_CLAIM.load(Relaxed) {
        return None;
    }
    CLAIMS.read().unwrap_or_else(|e| e.into_inner()).get(&start).filter(|c| c.end == end).map(|c| c.wide)
}

// ----- Claimed memory read other ways (Test 32) -----
//
// With `MUD_HOME_GPU=0` the user found the reflections right (Test 32,
// play-1796943711: "really good, no issues at all"; with 2 off-screen
// pop-in and black mush). What shaders write in a claimed buffer is on the
// card only: whatever reads that memory another way than through the
// buffer's own copy gets the title's bytes (zeros or old ones): a texture
// the title places there (uploaded from title memory), a window or an exact
// copy over it, a page of the by-address arenas, the host's ray tracing
// reading its descriptions on the CPU.

/// `MUD_HOME_READS=1` (off by default; release builds too): our reads of
/// title memory that meet a claimed buffer are counted by where in our code
/// they are made (`crate::host::copy_mapped`, `read_into`, `read_there`),
/// a claimed copy's own refresh left out ([`own_refresh`]); a line every ten
/// seconds ([`reads_line`]).
pub(crate) fn reads_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| reads_of(std::env::var("MUD_HOME_READS").ok().as_deref()))
}

/// [`reads_on`]'s switch as set: on only for `1`.
fn reads_of(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

/// `MUD_HOME_READ_ENDS` (on by default since 2026-12-11; `0`: off; `MUD_AB`
/// can pick it): a claimed buffer whose title memory we read other than
/// through its own copy ([`read_seen`]: a window or an exact copy over it, a
/// by-address page, a texture's upload, the host's ray tracing on the CPU)
/// stops being claimed, and what its shaders wrote while it was is landed
/// whole ([`end_for_readers`]). Such a reader took the title's bytes, which
/// never had the shaders' (Test 32: the reflections were right only with
/// `MUD_HOME_GPU=0`). With it, Test 33 (play-1796947322, release, with
/// `MUD_HOME_READS=1`): the reflections good, 42.9 fps and 1% lows of 26
/// against 40-41 and 23-25 for the default before and 35.0 and 20 for
/// `MUD_HOME_GPU=0`; 4,601 claims ended (the census's places:
/// `shadow.rs`'s refreshes of other copies over them, `host/place.rs`),
/// 3,172 copies landed whole (65.9 MB).
pub(crate) fn read_ends() -> bool {
    if let Some(on) = crate::ab::pick("MUD_HOME_READ_ENDS") {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| read_ends_of(std::env::var("MUD_HOME_READ_ENDS").ok().as_deref()))
}

/// [`read_ends`]'s switch as set: on unless `0`.
fn read_ends_of(value: Option<&str>) -> bool {
    value.is_none_or(|v| v.trim() != "0")
}

/// Whether our reads of title memory are looked at ([`read_seen`]): for the
/// count ([`reads_on`]) or to end claims ([`read_ends`]).
pub(crate) fn reads_wanted() -> bool {
    reads_on() || read_ends()
}

thread_local! {
    /// This thread is refreshing a claimed buffer's own copy ([`own_refresh`]).
    static OWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether this thread is in [`own_refresh`].
pub(crate) fn in_own() -> bool {
    OWN.with(std::cell::Cell::get)
}

/// `f`, a claimed copy's own refresh reading title memory: not one of the
/// reads [`read_seen`] counts.
pub(crate) fn own_refresh<R>(f: impl FnOnce() -> R) -> R {
    let was = OWN.with(|o| o.replace(true));
    let out = f();
    OWN.with(|o| o.set(was));
    out
}

/// Per place in our code: reads, bytes of them in claimed buffers, and up
/// to four of the claims met (start, bytes, bind flags, mem_flags).
type Reads = HashMap<&'static std::panic::Location<'static>, (u64, u64, Vec<(usize, usize, u16, u16)>)>;
static READS: Mutex<Option<Reads>> = Mutex::new(None);

/// Our read of title memory `[at, at + len)`, made at `site`
/// ([`reads_on`]): noted if it meets a claimed buffer.
pub(crate) fn read_seen(at: usize, len: usize, site: &'static std::panic::Location<'static>) {
    if !ANY_CLAIM.load(Relaxed) || len == 0 || OWN.with(std::cell::Cell::get) {
        return;
    }
    let met: Vec<(usize, usize, u16, u16)> = {
        let map = CLAIMS.read().unwrap_or_else(|e| e.into_inner());
        claims_meeting(&map, at, at.saturating_add(len)).into_iter().filter_map(|s| map.get(&s).map(|c| (s, c.end, c.bind, c.mem_flags))).collect()
    };
    if met.is_empty() {
        return;
    }
    let starts: Vec<usize> = met.iter().map(|c| c.0).collect();
    // (The census only with `MUD_HOME_READS`: no map, no lock without.)
    if reads_on() {
        note_read(at, len, site, met);
    }
    if read_ends() {
        let ended = end_for_readers(starts, site);
        ENDED_READ.fetch_add(ended, Relaxed);
    }
}

/// [`read_seen`]'s census ([`reads_on`]): the read at `site` of
/// `[at, at + len)`, which met the claims `met`.
fn note_read(at: usize, len: usize, site: &'static std::panic::Location<'static>, met: Vec<(usize, usize, u16, u16)>) {
    let bytes: u64 = met.iter().map(|&(s, e, _, _)| (e.min(at + len) - s.max(at)) as u64).sum();
    let mut reads = READS.lock().unwrap_or_else(|e| e.into_inner());
    let entry = reads.get_or_insert_with(HashMap::new).entry(site).or_insert((0, 0, Vec::new()));
    entry.0 += 1;
    entry.1 += bytes;
    for (s, e, bind, flags) in met {
        if entry.2.len() < 4 && !entry.2.iter().any(|c| c.0 == s) {
            entry.2.push((s, e - s, bind, flags));
        }
    }
}

/// Since the start: claims ended as we read their memory another way
/// ([`read_ends`]).
static ENDED_READ: AtomicU64 = AtomicU64::new(0);

/// The claims at `starts` end for a reader of their title memory (`why`):
/// their copies keep their bytes, land what their shaders write from their
/// next declared write on, and land what those wrote while claimed whole at
/// the relay's next landing (`crate::shadow::land_whole`). How many ended.
fn end_for_readers(starts: Vec<usize>, why: impl std::fmt::Display) -> u64 {
    let gone = {
        let mut map = CLAIMS.write().unwrap_or_else(|e| e.into_inner());
        unclaimed(&mut map, starts)
    };
    let ended = gone.len() as u64;
    // (Each one with the census, `MUD_HOME_READS`; else the first few,
    // then the line's count: thousands end in a drive.)
    static SAID: AtomicU64 = AtomicU64::new(0);
    for (s, e) in gone {
        probe::forget(s, e);
        crate::shadow::home_ended(s as u64, e as u64);
        crate::shadow::land_whole(s as u64, e as u64);
        if reads_on() || SAID.fetch_add(1, Relaxed) < 8 {
            tracing::info!(start = format_args!("{s:#x}"), len = e - s, %why, "HOME: a claim ends: its memory is read another way than by its own copy");
        }
    }
    ended
}

/// Since the start: textures the title placed over claimed memory, their
/// bytes in claims; claims ended for them (`MUD_HOME_PLACED`).
static PLACED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// `MUD_HOME_PLACED=1` (off by default; `MUD_AB` can pick it): a texture the
/// title places in memory a claimed buffer holds ends that claim
/// ([`texture_placed`]): its copy keeps its bytes and lands what shaders
/// write from its next declared write on, as when the title's CPU reads it
/// ([`exempt`]), and what they wrote while it was claimed is landed whole
/// at the relay's next landing (`crate::shadow::land_whole`; needs
/// `MUD_RELAY`). shortcut: the texture's first upload may come before that
/// landing; it is refreshed when the landing writes its memory.
fn placed_ends() -> bool {
    if let Some(on) = crate::ab::pick("MUD_HOME_PLACED") {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| reads_of(std::env::var("MUD_HOME_PLACED").ok().as_deref()))
}

/// The title placed a texture in its memory `[start, start + len)` (called
/// where the texture is made): counted where it meets claimed buffers, and
/// with [`placed_ends`] their claims end. Called by
/// `crate::resource::create_at_address`, for every texture there.
pub(crate) fn texture_placed(start: usize, len: usize) {
    if !ANY_CLAIM.load(Relaxed) || len == 0 {
        return;
    }
    let end = start.saturating_add(len);
    let met: Vec<(usize, usize)> = {
        let map = CLAIMS.read().unwrap_or_else(|e| e.into_inner());
        claims_meeting(&map, start, end).into_iter().filter_map(|s| map.get(&s).map(|c| (s, c.end))).collect()
    };
    if met.is_empty() {
        return;
    }
    PLACED[0].fetch_add(1, Relaxed);
    PLACED[1].fetch_add(met.iter().map(|&(s, e)| (e.min(end) - s.max(start)) as u64).sum(), Relaxed);
    if !placed_ends() {
        return;
    }
    let why = format_args!("a texture placed at {start:#x}+{len:#x} (MUD_HOME_PLACED)").to_string();
    let ended = end_for_readers(met.iter().map(|&(s, _)| s).collect(), why);
    PLACED[2].fetch_add(ended, Relaxed);
}

/// [`reads_on`]'s and [`texture_placed`]'s line, then the counts begin anew
/// (the textures' since the start).
fn reads_line(frames: f64) -> String {
    let reads = READS.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    let mut sites: Vec<_> = reads.into_iter().collect();
    sites.sort_by_key(|(_, (_, bytes, _))| std::cmp::Reverse(*bytes));
    let named: Vec<String> = sites
        .iter()
        .take(12)
        .map(|(site, (n, bytes, claims))| {
            let file = site.file().rsplit(['/', '\\']).next().unwrap_or(site.file());
            let claims: Vec<String> =
                claims.iter().map(|&(s, len, bind, flags)| format!("{s:#x}+{len:#x} bind {bind:#x} flags {flags:#x}")).collect();
            format!("{file}:{} {:.1} reads {:.2} MB a frame (claims {})", site.line(), *n as f64 / frames, mb(*bytes as f64) / frames, claims.join(", "))
        })
        .collect();
    format!(
        "HOME: claimed buffers' title memory read by us other than by their own copy (MUD_HOME_READS), per frame, by where: {}; \
         textures placed over claimed memory since the start {} ({:.1} MB in claims), claims ended for them {} (MUD_HOME_PLACED), \
         claims ended as read another way {} (MUD_HOME_READ_ENDS), copies landed whole after their claim ended {} ({:.1} MB)",
        if named.is_empty() { "none".into() } else { named.join("; ") },
        PLACED[0].load(Relaxed),
        mb(PLACED[1].load(Relaxed) as f64),
        PLACED[2].load(Relaxed),
        ENDED_READ.load(Relaxed),
        crate::shadow::LANDED_WHOLE[0].load(Relaxed),
        mb(crate::shadow::LANDED_WHOLE[1].load(Relaxed) as f64),
    )
}

/// The claims now by memory ([`PLACE_NAMES`]): how many and their bytes,
/// and of them by `MUD_HOME_GPU_WIDE`'s rule.
fn claims_by_place() -> [[u64; 3]; PLACES] {
    let claims: Vec<(usize, usize, bool)> = CLAIMS.read().unwrap_or_else(|e| e.into_inner()).iter().map(|(&s, c)| (s, c.end, c.wide)).collect();
    let mut out = [[0u64; 3]; PLACES];
    for (start, end, wide) in claims {
        let p = place_of(start);
        out[p][0] += 1;
        out[p][1] += (end - start) as u64;
        out[p][2] += u64::from(wide);
    }
    out
}

/// The claim at `start`, for the line.
fn claim_at(start: usize) -> Option<Claim> {
    if !ANY_CLAIM.load(Relaxed) {
        return None;
    }
    CLAIMS.read().unwrap_or_else(|e| e.into_inner()).get(&start).copied()
}

// ----- Where memory lies -----

const PLACES: usize = 6;
const PLACE_NAMES: [&str; PLACES] = [
    "the render-target pool",
    "the write-combined heap",
    "coherent heaps",
    "below 4 GiB (the 32-bit graphics heap)",
    "other write-combined memory",
    "other memory",
];

/// The render-target pool's reservations (told whatever `MUD_GPU_ONLY`
/// says). shortcut: never forgotten; the title reserves it once.
static POOLS: RwLock<Vec<(usize, usize)>> = RwLock::new(Vec::new());
static ANY_POOL: AtomicBool = AtomicBool::new(false);

/// The title reserved `[at, at + len)` for its render-target pool
/// (`crate::watch::title_memory_gpu_only`).
pub(crate) fn alias_pool(at: usize, len: usize) {
    if len == 0 {
        return;
    }
    let mut pools = POOLS.write().unwrap_or_else(|e| e.into_inner());
    if !pools.contains(&(at, len)) {
        pools.push((at, len));
    }
    ANY_POOL.store(true, Relaxed);
}

/// Which of [`PLACE_NAMES`] `at` lies in.
fn place_of(at: usize) -> usize {
    let in_pool = ANY_POOL.load(Relaxed)
        && POOLS.read().unwrap_or_else(|e| e.into_inner()).iter().any(|&(base, n)| base <= at && at - base < n);
    if in_pool {
        0
    } else if crate::wcheap::in_heap(at) {
        1
    } else if crate::reservations::in_coherent(at, 0) {
        2
    } else if at < 1 << 32 {
        3
    } else if crate::watch::write_combined(at, at + 1) {
        4
    } else {
        5
    }
}

// ----- The counts -----

/// Per memory and kind, since the last line: pieces landed, their bytes,
/// bytes of their 4 KiB pages with a new byte, bytes stored into title
/// memory; ranges compared after the lists, their pieces; pieces hashed again
/// after a send.
const LANDED: usize = 0;
const LANDED_BYTES: usize = 1;
const NEW_BYTES: usize = 2;
const STORED: usize = 3;
const COMPARED: usize = 4;
const COMPARED_PIECES: usize = 5;
const HASHED: usize = 6;
const COUNTS: usize = 7;

static TALLY: [[[AtomicU64; COUNTS]; KINDS]; PLACES] =
    [const { [const { [const { AtomicU64::new(0) }; COUNTS] }; KINDS] }; PLACES];
/// The same, summed where `MUD_HOME_GPU`'s rule holds.
static RULE: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

/// A copy, as the counts name it: its title address and bytes, and whether
/// it is a window of memory outside buffers.
pub(crate) type CopyName = ((u64, u64), bool);

/// What one copy took since the last line.
#[derive(Default, Clone, Copy)]
struct Top {
    counts: [u64; COUNTS],
    window: bool,
}

static TOPS: Mutex<Option<HashMap<(u64, u64), Top>>> = Mutex::new(None);
/// At most so many copies are told apart between two lines.
const TOPS_MOST: usize = 1 << 16;

fn tally(at: usize, copy: Option<CopyName>, add: &[(usize, u64)]) {
    let place = place_of(at);
    let made = made_at(at);
    let kind = made.map_or(Kind::Unseen, |(_, m)| m.kind) as usize;
    for &(which, n) in add {
        TALLY[place][kind][which].fetch_add(n, Relaxed);
        if made.is_some_and(|(_, m)| m.rule) {
            RULE[which].fetch_add(n, Relaxed);
        }
    }
    if let Some((span, window)) = copy {
        let mut tops = TOPS.lock().unwrap_or_else(|e| e.into_inner());
        let tops = tops.get_or_insert_with(HashMap::new);
        if tops.len() < TOPS_MOST || tops.contains_key(&span) {
            let top = tops.entry(span).or_default();
            top.window = window;
            for &(which, n) in add {
                top.counts[which] += n;
            }
        }
    }
}

/// A piece of `len` bytes at title address `at` was landed (fetched and
/// merged, `crate::land::piece`): `new_pages` of its 4 KiB pages held a new
/// byte, `stored` bytes went into title memory.
pub(crate) fn landed(at: usize, len: usize, copy: Option<CopyName>, new_pages: u64, stored: u64) {
    if !census_on() {
        return;
    }
    tally(at, copy, &[(LANDED, 1), (LANDED_BYTES, len as u64), (NEW_BYTES, new_pages * 4096), (STORED, stored)]);
}

/// A range declared at title address `at` of `copy` is compared after the
/// lists: `pieces` pieces of 64 KiB hashed and looked at.
pub(crate) fn compared(at: usize, copy: CopyName, pieces: u32) {
    if !census_on() {
        return;
    }
    tally(at, Some(copy), &[(COMPARED, 1), (COMPARED_PIECES, u64::from(pieces))]);
}

/// `pieces` pieces of `copy` were sent up and are hashed again.
pub(crate) fn hashed(copy: CopyName, pieces: u64) {
    if !census_on() || pieces == 0 {
        return;
    }
    tally(copy.0.0 as usize, Some(copy), &[(HASHED, pieces)]);
}

/// Since the last line: shader-write ranges left undeclared (claimed copies,
/// and buffers the GPU has alone), their bytes, their pieces of 64 KiB;
/// whole sends of the title bytes of buffers the GPU has alone, their bytes;
/// takes made and given back; claims made and ended; the title's bytes
/// refreshed into claimed copies, and the refreshes that copied any.
static GPU: [AtomicU64; 11] = [const { AtomicU64::new(0) }; 11];
const UNDECLARED: usize = 0;
const UNDECLARED_BYTES: usize = 1;
const UNDECLARED_PIECES: usize = 2;
const WHOLE_SENDS: usize = 3;
const WHOLE_BYTES: usize = 4;
const TAKES: usize = 5;
const UNTAKES: usize = 6;
const CLAIMS_MADE: usize = 7;
const UNCLAIMS: usize = 8;
const REFRESHED_BYTES: usize = 9;
const REFRESHES: usize = 10;

/// Shaders write `len` bytes of a claimed copy or a buffer the GPU has
/// alone: not declared, so not hashed, compared, fetched or landed
/// (`crate::shadow::Shadow::gpu_writes`).
pub(crate) fn undeclared(len: u64) {
    GPU[UNDECLARED].fetch_add(1, Relaxed);
    GPU[UNDECLARED_BYTES].fetch_add(len, Relaxed);
    GPU[UNDECLARED_PIECES].fetch_add(len.div_ceil(64 << 10).max(1), Relaxed);
}

/// The whole title bytes of a buffer the GPU has alone went up (its
/// creation's initial data, a write lock's close): `bytes`.
pub(crate) fn sent_whole(bytes: u64) {
    GPU[WHOLE_SENDS].fetch_add(1, Relaxed);
    GPU[WHOLE_BYTES].fetch_add(bytes, Relaxed);
}

/// A buffer was taken as the GPU's (`taken`), or given back.
pub(crate) fn take_changed(taken: bool) {
    GPU[if taken { TAKES } else { UNTAKES }].fetch_add(1, Relaxed);
}

/// Bytes of the title's refreshed into claimed copies since the last line,
/// by copy (title address, bytes).
static REFRESHED: Mutex<Option<HashMap<(u64, u64), u64>>> = Mutex::new(None);

/// A refresh copied `bytes` the title wrote into the claimed copy `copy`
/// (`crate::shadow::Shadow::update`): the title's CPU writes the buffer.
pub(crate) fn refreshed(copy: CopyName, bytes: usize) {
    GPU[REFRESHED_BYTES].fetch_add(bytes as u64, Relaxed);
    GPU[REFRESHES].fetch_add(1, Relaxed);
    let mut map = REFRESHED.lock().unwrap_or_else(|e| e.into_inner());
    let map = map.get_or_insert_with(HashMap::new);
    if map.len() < TOPS_MOST || map.contains_key(&copy.0) {
        *map.entry(copy.0).or_default() += bytes as u64;
    }
}

// ----- The lines -----

/// Frames counted since the last line (by the frame-rate line's own count).
static FRAMES: Mutex<f64> = Mutex::new(0.0);

/// For the frame-rate line, which covers `frames` frames: every ten
/// seconds or so, the lines (log and recording).
pub(crate) fn tick(frames: f64) {
    if !census_on() && !gpu_wanted() {
        return;
    }
    // Each tick: the read probe's faults looked at, its pages made
    // no-access (`MUD_HOME_READPROBE`).
    probe::tick();
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    static LAST: AtomicU64 = AtomicU64::new(0);
    let frames = {
        let mut counted = FRAMES.lock().unwrap_or_else(|e| e.into_inner());
        *counted += frames;
        let secs = START.get_or_init(std::time::Instant::now).elapsed().as_secs();
        let last = LAST.load(Relaxed);
        if secs < last + 10 || LAST.compare_exchange(last, secs, Relaxed, Relaxed).is_err() {
            return;
        }
        std::mem::take(&mut *counted).max(1.0)
    };
    if census_on() {
        let text = census_line(frames);
        tracing::info!("{text}");
        crate::overlay::recording_line(&text);
    }
    if gpu_wanted() {
        let text = gpu_line(frames);
        tracing::info!("{text}");
        crate::overlay::recording_line(&text);
    }
    if probe::on() {
        let text = probe::line();
        tracing::info!("{text}");
        crate::overlay::recording_line(&text);
    }
    if reads_on() || PLACED[0].load(Relaxed) > 0 {
        let text = reads_line(frames);
        tracing::info!("{text}");
        crate::overlay::recording_line(&text);
    }
}

fn mb(bytes: f64) -> f64 {
    bytes / (1 << 20) as f64
}

/// "pieces, MB fetched/new/stored" of a landing count.
fn landed_text(c: &[f64; COUNTS]) -> String {
    format!("{:.0} pieces {:.1}/{:.1}/{:.2} MB", c[LANDED], mb(c[LANDED_BYTES]), mb(c[NEW_BYTES]), mb(c[STORED]))
}

/// The census line: the counts since the last one, per frame.
fn census_line(frames: f64) -> String {
    let mut by: [[[f64; COUNTS]; KINDS]; PLACES] = [[[0.0; COUNTS]; KINDS]; PLACES];
    for (p, kinds) in TALLY.iter().enumerate() {
        for (k, counts) in kinds.iter().enumerate() {
            for (i, c) in counts.iter().enumerate() {
                by[p][k][i] = c.swap(0, Relaxed) as f64 / frames;
            }
        }
    }
    let rule: [f64; COUNTS] = std::array::from_fn(|i| RULE[i].swap(0, Relaxed) as f64 / frames);
    let tops: HashMap<(u64, u64), Top> = TOPS.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    census_text(frames, &by, &rule, tops, crate::shadow::gpu_only_sides())
}

/// [`census_line`] from its counts (per frame) and the copies' (in all).
fn census_text(
    frames: f64,
    by: &[[[f64; COUNTS]; KINDS]; PLACES],
    rule: &[f64; COUNTS],
    tops: HashMap<(u64, u64), Top>,
    sides: [u64; 6],
) -> String {
    let sum = |f: &dyn Fn(usize, usize) -> bool| -> [f64; COUNTS] {
        std::array::from_fn(|i| (0..PLACES).flat_map(|p| (0..KINDS).map(move |k| (p, k))).filter(|&(p, k)| f(p, k)).map(|(p, k)| by[p][k][i]).sum())
    };
    let all = sum(&|_, _| true);
    let places: Vec<[f64; COUNTS]> = (0..PLACES).map(|p| sum(&|q, _| q == p)).collect();
    let kinds: Vec<[f64; COUNTS]> = (0..KINDS).map(|k| sum(&|_, l| l == k)).collect();
    let parts = |rows: &[[f64; COUNTS]], names: &[&str], what: &dyn Fn(&[f64; COUNTS]) -> Option<String>| -> String {
        let listed: Vec<String> =
            rows.iter().zip(names).filter_map(|(c, name)| what(c).map(|t| format!("{name} {t}"))).collect();
        if listed.is_empty() { "none".into() } else { listed.join(", ") }
    };
    let landing = |c: &[f64; COUNTS]| (c[LANDED] > 0.0).then(|| landed_text(c));
    let comparing =
        |c: &[f64; COUNTS]| (c[COMPARED] > 0.0).then(|| format!("{:.0} ranges {:.0} pieces", c[COMPARED], c[COMPARED_PIECES]));
    let hashing = |c: &[f64; COUNTS]| (c[HASHED] > 0.0).then(|| format!("{:.0} pieces", c[HASHED]));
    // The copies that took the most: by bytes stored, then fetched, then
    // pieces compared.
    let mut tops: Vec<((u64, u64), Top)> = tops.into_iter().collect();
    tops.sort_by(|a, b| {
        let key = |t: &Top| (t.counts[STORED], t.counts[LANDED_BYTES], t.counts[COMPARED_PIECES], t.counts[HASHED]);
        key(&b.1).cmp(&key(&a.1)).then(a.0.cmp(&b.0))
    });
    let named: Vec<String> = tops
        .iter()
        .take(8)
        .map(|&((start, len), top)| {
            let c: [f64; COUNTS] = std::array::from_fn(|i| top.counts[i] as f64 / frames);
            let made = match made_at(start as usize) {
                Some((at, m)) => format!(
                    "{}, made at {at:#x} bind {:#x} flags {:#x}, the rule {}, {}",
                    KIND_NAMES[m.kind as usize],
                    m.bind,
                    m.mem_flags,
                    if m.rule { "holds" } else { "does not hold" },
                    if m.taken { "taken or claimed" } else { "neither taken nor claimed" }
                ),
                None => KIND_NAMES[Kind::Unseen as usize].into(),
            };
            format!(
                "{start:#x}+{len:#x} ({}, {}; {made}): landed {}, compared {:.0} pieces, hashed {:.0}",
                if top.window { "a window" } else { "a buffer" },
                PLACE_NAMES[place_of(start as usize)],
                landed_text(&c),
                c[COMPARED_PIECES],
                c[HASHED],
            )
        })
        .collect();
    let piece_mb = |pieces: f64| mb(pieces * (64 << 10) as f64);
    format!(
        "HOME census (MUD_HOME_CENSUS) per frame over {frames:.0} frames: landed {} (pieces of 64 KiB, MB fetched/in 4 KiB \
         pages with a new byte/stored), of it where MUD_HOME_GPU's rule holds {}; by memory: {}; by the title's buffer: {}. \
         Compared after the lists {:.0} ranges {:.0} pieces ({:.1} MB), of them where the rule holds {:.0} pieces; by memory: \
         {}; by the title's buffer: {}. Hashed again after sends {:.0} pieces ({:.1} MB), where the rule holds {:.0}; by the \
         title's buffer: {}. The copies that took the most: {}. CPU sides of copies only the GPU uses (the PC's memory \
         nothing reads), now: the render-target pool's {} ({:.0} MB), buffers the GPU has alone {} ({:.0} MB), whose hash \
         buffers would take {:.0} MB of the card's",
        landed_text(&all),
        landed_text(rule),
        parts(&places, &PLACE_NAMES, &landing),
        parts(&kinds, &KIND_NAMES, &landing),
        all[COMPARED],
        all[COMPARED_PIECES],
        piece_mb(all[COMPARED_PIECES]),
        rule[COMPARED_PIECES],
        parts(&places, &PLACE_NAMES, &comparing),
        parts(&kinds, &KIND_NAMES, &comparing),
        all[HASHED],
        piece_mb(all[HASHED]),
        rule[HASHED],
        parts(&kinds, &KIND_NAMES, &hashing),
        if named.is_empty() { "none".into() } else { named.join("; ") },
        sides[0],
        mb(sides[1] as f64),
        sides[2],
        mb(sides[3] as f64),
        mb(sides[5] as f64),
    )
}

/// The `MUD_HOME_GPU` line: what it holds now, and per frame what it left
/// out since the last one.
fn gpu_line(frames: f64) -> String {
    let g: [u64; 11] = std::array::from_fn(|i| GPU[i].swap(0, Relaxed));
    let refreshed: HashMap<(u64, u64), u64> = REFRESHED.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    let mut most: Vec<((u64, u64), u64, Option<Claim>)> =
        refreshed.into_iter().map(|(span, bytes)| (span, bytes, claim_at(span.0 as usize))).collect();
    most.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let named: Vec<String> = most
        .iter()
        .take(8)
        .map(|&((start, len), bytes, claim)| {
            let made = claim.map_or_else(
                || "its claim ended".to_owned(),
                |c| format!("bind {:#x} flags {:#x}", c.bind, c.mem_flags),
            );
            format!("{start:#x}+{len:#x} ({made}) {:.3} MB", mb(bytes as f64 / frames))
        })
        .collect();
    let (taken, taken_bytes) = crate::wcheap::taken_now();
    let text = gpu_text(
        frames,
        &g,
        [
            CLAIMED_NOW[0].load(Relaxed),
            CLAIMED_NOW[1].load(Relaxed),
            taken,
            taken_bytes,
            crate::wcheap::read_locks_taken(),
            EXEMPTED[2].load(Relaxed),
            EXEMPTED[0].load(Relaxed),
        ],
        &named,
        &places_text(&claims_by_place()),
    );
    format!(
        "{text}; since the start, claims ended as their memory was read another way {} (MUD_HOME_READ_ENDS), copies landed whole after their claim ended {} ({:.1} MB)",
        ENDED_READ.load(Relaxed),
        crate::shadow::LANDED_WHOLE[0].load(Relaxed),
        mb(crate::shadow::LANDED_WHOLE[1].load(Relaxed) as f64),
    )
}

/// The claims by memory, for [`gpu_text`].
fn places_text(by: &[[u64; 3]; PLACES]) -> String {
    let listed: Vec<String> = by
        .iter()
        .zip(PLACE_NAMES)
        .filter(|(c, _)| c[0] > 0)
        .map(|(c, name)| format!("{name} {} ({:.1} MB, {} by the wide rule)", c[0], mb(c[1] as f64), c[2]))
        .collect();
    if listed.is_empty() { "none".to_owned() } else { listed.join(", ") }
}

/// [`gpu_line`] from its counts: `g` since the last line, `now` (claimed
/// now and their bytes, taken now and their bytes, read locks on taken
/// buffers since the start, read locks on claimed buffers since the start,
/// claims ended as read by the title since the start), the copies refreshed
/// most, and the claims by memory.
fn gpu_text(frames: f64, g: &[u64; 11], now: [u64; 7], named: &[String], places: &str) -> String {
    let per = |n: u64| n as f64 / frames;
    format!(
        "HOME gpu (MUD_HOME_GPU{}, shader writes left on the card {} now; MUD_HOME_GPU_WIDE {}): buffers claimed now {} ({:.1} \
         MB; by memory: {places}), claimed {} and \
         ended {} since the last line; read locks the title took on claimed buffers since the start {}, claims ended as read \
         by the title {} (MUD_HOME_GPU_EXEMPT_READ{}); per frame: shader-write ranges left undeclared {:.1} ({:.1} MB, {:.0} \
         pieces of 64 KiB not hashed, compared, fetched or landed); the title's writes refreshed into claimed copies {:.2} MB \
         in {:.1} refreshes, the most: {}. Buffers the GPU has alone (readback objects, MUD_FINALS') now {} ({:.1} MB), taken \
         {} and given back {}, per frame their whole sends {:.2} ({:.2} MB); read locks the title took on them since the start \
         {} (must be 0){}",
        if dwords_only() { "=2: only the dwords the title changed go up" } else { "" },
        if gpu_now() { "on" } else { "off" },
        if !wide_wanted() {
            "off"
        } else if wide_now() {
            "on"
        } else {
            "off now"
        },
        now[0],
        mb(now[1] as f64),
        g[CLAIMS_MADE],
        g[UNCLAIMS],
        now[5],
        now[6],
        if probe::exempt_on() { "=1" } else { " off" },
        per(g[UNDECLARED]),
        mb(per(g[UNDECLARED_BYTES])),
        per(g[UNDECLARED_PIECES]),
        mb(per(g[REFRESHED_BYTES])),
        per(g[REFRESHES]),
        if named.is_empty() { "none".to_owned() } else { named.join(", ") },
        now[2],
        mb(now[3] as f64),
        g[TAKES],
        g[UNTAKES],
        per(g[WHOLE_SENDS]),
        mb(per(g[WHOLE_BYTES])),
        now[4],
        if crate::wcheap::creations_seen() == 0 { "; no creation of the title's told yet (its hooks not placed?)" } else { "" },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (Addresses of their own: the claims are the process's.)
    #[test]
    fn claims_end_at_their_release_and_under_another_creation() {
        const AT: usize = 0x7d30_0000_0000;
        assert!(claim(AT, 0x1000, 0x80, 4, false));
        assert_eq!(claimed_exact(AT, AT + 0x1000), Some(false));
        assert!(claimed_exact(AT, AT + 0x800).is_none(), "exactly the buffer");
        // Another claim over part of it (by the wide rule): the first ends.
        assert!(claim(AT + 0x800, 0x1000, 0x104, 4, true));
        assert!(claimed_exact(AT, AT + 0x1000).is_none());
        assert_eq!(claimed_exact(AT + 0x800, AT + 0x1800), Some(true));
        assert_eq!(claim_at(AT + 0x800).map(|c| c.bind), Some(0x104));
        // A creation not claimed over it.
        unclaim_meeting(AT + 0x900, 0x10);
        assert!(claimed_exact(AT + 0x800, AT + 0x1800).is_none());
        // A release.
        assert!(claim(AT, 0x100, 0x80, 4, false));
        unclaim(AT);
        assert!(claimed_exact(AT, AT + 0x100).is_none());
    }

    /// `MUD_HOME_READS`: what a read that met a claimed buffer met is
    /// counted by where it was made; a texture placed over claimed memory is
    /// counted. `MUD_HOME_READ_ENDS` (on by default): a read another way
    /// ends the claim, the claimed copy's own refresh and a read outside it
    /// do not.
    #[test]
    fn reads_of_claimed_memory_end_its_claim_but_its_own_refresh() {
        const AT: usize = 0x7d40_0000_0000;
        assert!(claim(AT, 0x2000, 0x80, 4, false));
        let site = std::panic::Location::caller();
        // The census: a read of the claim's first 0x100 bytes.
        note_read(AT - 0x100, 0x200, site, vec![(AT, AT + 0x2000, 0x80, 4)]);
        let reads = READS.lock().unwrap().as_ref().and_then(|r| r.get(site).cloned());
        let (n, bytes, claims) = reads.expect("counted");
        assert_eq!((n, bytes), (1, 0x100));
        assert_eq!(claims, [(AT, 0x2000, 0x80, 4)]);
        let before = PLACED[0].load(Relaxed);
        texture_placed(AT + 0x1000, 0x4000);
        assert_eq!(PLACED[0].load(Relaxed), before + 1);
        // Its own copy's refresh, and a read outside it: claimed still.
        own_refresh(|| read_seen(AT, 0x1000, site));
        read_seen(AT + 0x3000, 0x100, site);
        assert!(claimed_exact(AT, AT + 0x2000).is_some());
        // A read another way.
        if read_ends() {
            read_seen(AT + 0x10, 0x10, site);
        } else {
            assert_eq!(end_for_readers(vec![AT], "a test"), 1);
        }
        assert!(claimed_exact(AT, AT + 0x2000).is_none());
        assert_eq!(end_for_readers(vec![AT], "a test"), 0, "ended once");
        assert!(reads_of(Some("1")) && reads_of(Some(" 1")) && !reads_of(None) && !reads_of(Some("0")));
        assert!(read_ends_of(None) && read_ends_of(Some("1")) && !read_ends_of(Some("0")) && !read_ends_of(Some(" 0")));
    }

    #[test]
    fn the_gpu_line_says_what_was_left_out_and_refreshed() {
        let mut g = [0u64; 11];
        g[UNDECLARED] = 20;
        g[UNDECLARED_BYTES] = 20 << 20;
        g[UNDECLARED_PIECES] = 320;
        g[REFRESHED_BYTES] = 4 << 20;
        g[REFRESHES] = 8;
        g[CLAIMS_MADE] = 3;
        let named = ["0x10+0x20 (bind 0x80 flags 0x4) 1.000 MB".to_owned()];
        let mut by = [[0u64; 3]; PLACES];
        by[1] = [4, 8 << 20, 0];
        by[5] = [1, 2 << 20, 1];
        let places = places_text(&by);
        assert_eq!(places, "the write-combined heap 4 (8.0 MB, 0 by the wide rule), other memory 1 (2.0 MB, 1 by the wide rule)");
        let text = gpu_text(2.0, &g, [5, 10 << 20, 1, 1 << 20, 0, 4, 2], &named, &places);
        assert!(text.contains("read locks the title took on claimed buffers since the start 4, claims ended as read by the title 2"), "{text}");
        assert!(text.contains("buffers claimed now 5 (10.0 MB; by memory: the write-combined heap 4"), "{text}");
        assert!(text.contains("claimed 3 and ended 0"), "{text}");
        assert!(text.contains("left undeclared 10.0 (10.0 MB, 160 pieces"), "{text}");
        assert!(text.contains("refreshed into claimed copies 2.00 MB in 4.0 refreshes, the most: 0x10+0x20 (bind 0x80"), "{text}");
        assert!(text.contains("now 1 (1.0 MB), taken 0 and given back 0"), "{text}");
    }

    #[test]
    fn creations_are_told_by_their_bind_and_mark() {
        assert_eq!(kind_of(0x80, 4, false), Kind::Unordered);
        assert_eq!(kind_of(0x104, 4, false), Kind::CopyDest);
        assert_eq!(kind_of(0x108, 4, false), Kind::CopyDest);
        assert_eq!(kind_of(0x8, 4, false), Kind::OtherBind);
        assert_eq!(kind_of(0x80, 4, true), Kind::Ring);
        // The readback mark wins over the ring and the bind.
        assert_eq!(kind_of(0x80, 4 | (2 << 3), true), Kind::Readback);
    }

    /// (Addresses of their own: the map is the process's.)
    #[test]
    fn a_creation_over_another_replaces_it_and_a_release_ends_it() {
        const AT: usize = 0x7d10_0000_0000;
        let made = |end, kind| Made { end, kind, bind: 0x80, mem_flags: 4, rule: true, taken: false };
        note_made(AT, 0x1000, made(AT + 0x1000, Kind::Unordered));
        assert_eq!(made_at(AT + 0xFFF).map(|(s, m)| (s, m.kind)), Some((AT, Kind::Unordered)));
        assert!(made_at(AT + 0x1000).is_none());
        // Another over its second half: the first is gone.
        note_made(AT + 0x800, 0x1000, made(AT + 0x1800, Kind::CopyDest));
        assert!(made_at(AT).is_none());
        assert_eq!(made_at(AT + 0x900).map(|(s, m)| (s, m.kind)), Some((AT + 0x800, Kind::CopyDest)));
        released(AT + 0x800);
        assert!(made_at(AT + 0x900).is_none());
    }

    #[test]
    fn the_line_names_what_was_landed_and_where() {
        const AT: usize = 0x7d20_0000_0000;
        note_made(AT, 0x10_0000, Made { end: AT + 0x10_0000, kind: Kind::Unordered, bind: 0x80, mem_flags: 4, rule: true, taken: false });
        let mut by = [[[0.0; COUNTS]; KINDS]; PLACES];
        by[5][Kind::Unordered as usize][LANDED] = 3.0;
        by[5][Kind::Unordered as usize][LANDED_BYTES] = (3 << 16) as f64;
        by[5][Kind::Unordered as usize][COMPARED] = 1.0;
        by[5][Kind::Unordered as usize][COMPARED_PIECES] = 4.0;
        let mut rule = [0.0; COUNTS];
        rule[LANDED] = 3.0;
        let mut top = Top::default();
        top.counts[LANDED] = 6;
        top.counts[STORED] = 1 << 20;
        let tops = HashMap::from([((AT as u64, 0x10_0000), top)]);
        let text = census_text(2.0, &by, &rule, tops, [1, 1 << 20, 2, 2 << 20, 0, 0]);
        assert!(text.contains("landed 3 pieces 0.2/0.0/0.00 MB"), "{text}");
        assert!(text.contains("by memory: other memory 3 pieces"), "{text}");
        assert!(text.contains("by the title's buffer: unordered access 3 pieces"), "{text}");
        assert!(text.contains("Compared after the lists 1 ranges 4 pieces"), "{text}");
        assert!(text.contains(&format!("{AT:#x}+0x100000 (a buffer, other memory; unordered access, made at {AT:#x} bind 0x80")), "{text}");
        assert!(text.contains("landed 3 pieces 0.0/0.0/0.50 MB"), "{text}");
        assert!(text.contains("the render-target pool's 1 (1 MB), buffers the GPU has alone 2 (2 MB)"), "{text}");
        released(AT);
    }
}
