//! What the builds record with (`plan-dxr-port.md`, phase 5): the
//! list they record on ([`Rec`]: the host list behind a title list, or a
//! test's own), their own card buffers ([`take`]: scratch, decoded inputs,
//! rewritten instances, pooled) and the slots the card writes compacted
//! sizes into ([`SizeSlot`]).
//!
//! The builds use their own scratch, never the title's: the prebuild tells
//! the title 256 bytes of scratch, so its scratch memory costs nothing, and
//! the host's scratch is the size the host's driver asks for.
//!
//! Every buffer here is in the common state between uses: a buffer decays
//! to it when the submission that used it has run, and each use moves it
//! out and back within the work it records (two lists of one submission may
//! each use a buffer of the same pool in turn).

use std::any::Any;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::*;

use super::sparse::{Class, Whole};

/// Where the builds record: a list open for recording, upload memory alive
/// until it is reset, the title buffers' host copies, and what is to be
/// kept or written once it has run.
pub(crate) trait Rec {
    /// The list, in DXR's interface.
    fn list(&self) -> &ID3D12GraphicsCommandList4;
    /// `len` bytes of upload memory on 256 until the list is reset: the card
    /// address and the CPU pointer.
    fn upload(&self, len: u64) -> Option<(u64, *mut u8)>;
    /// The host card address of `len` bytes of title memory at `at`, brought
    /// up to date on the list; `None` without a host copy.
    fn source(&self, at: u64, len: u64) -> Option<u64>;
    /// Keeps `held` alive until the list has run and is reset.
    fn hold(&self, held: Box<dyn Any + Send + Sync>);
    /// Keeps `held` alive until the list has run: with `MUD_RT_HELD_TRIM`
    /// (`super::sparse::held_trim`) let go once the submissions running when
    /// the list is sent have finished ([`release_after_run`]), not when the
    /// list is reset (`crate::host`'s burial lag later); else as [`Rec::hold`].
    /// For what only the list's own work on the card needs: structures it
    /// built or named, tables, work buffers.
    fn hold_until_run(&self, held: Box<dyn Any + Send + Sync>) {
        self.hold(held);
    }
    /// Runs `work` when the list is submitted, in its place among the
    /// list's steps (after the refreshes asked before it); a test's own
    /// list runs nothing.
    fn at_submit(&self, work: Box<dyn Fn() + Send + 'static>) {
        let _ = work;
    }
    /// Writes 8 bytes at the title address `dest` once the list has run:
    /// the slot's value, or `value` without a slot.
    fn write_after(&self, dest: u64, slot: Option<&Arc<SizeSlot>>, value: u64);
    /// Sets `flag` once the list has run and every submission running when
    /// it was sent has finished (a top level built on it may be shown in
    /// view heap slots from then on, phase 6).
    fn after_run(&self, flag: Arc<std::sync::atomic::AtomicBool>);
    /// The host list it records on, as a number a bind on the same list
    /// gives (`crate::host::HostList`'s address; `MUD_RT_BIND_RAN`); 0 for
    /// none (a test's own list).
    fn key(&self) -> usize {
        0
    }
    /// Begins timing `what` on the card ([`timed`]: the work of ours the
    /// measured recordings and the card-cost panel show by name,
    /// `crate::host::HostList::own_begin`); `None` where nothing is timed.
    fn time(&self, what: &'static str) -> Option<u32> {
        let _ = what;
        None
    }
    /// Ends the timing [`Rec::time`] began.
    fn timed(&self, mark: Option<u32>) {
        let _ = mark;
    }
}

/// The names the builds' work is timed under on the card ([`Rec::time`]),
/// by kind: the passes that decode inputs and rewrite instances, the bottom
/// levels built or updated, those rehydrated, the top levels, the copies of
/// positions, the post-build information and the structure copies.
pub(crate) mod timed {
    pub(crate) const PASSES: &str = "host ray tracing: input passes";
    pub(crate) const BOTTOMS: &str = "host ray tracing: bottom levels built or updated";
    pub(crate) const REHYDRATED: &str = "host ray tracing: bottom levels rehydrated";
    pub(crate) const TOPS: &str = "host ray tracing: top levels";
    pub(crate) const POSITIONS: &str = "host ray tracing: copies of positions";
    pub(crate) const POSTBUILD: &str = "host ray tracing: post-build sizes";
    pub(crate) const COPIES: &str = "host ray tracing: structure copies";
    /// Every one, in the order the line says them.
    pub(crate) const ALL: [&str; 7] = [PASSES, BOTTOMS, REHYDRATED, TOPS, POSITIONS, POSTBUILD, COPIES];
}

/// Sets its flag when dropped: given to `crate::host::retire` at a list's
/// submission ([`Rec::after_run`]).
struct Ran(Arc<std::sync::atomic::AtomicBool>);

impl Drop for Ran {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// What [`Rec::hold_until_run`] lets go once the list has run: the
/// submission that must have finished, and the object. Let go on the later
/// thread (`crate::host::later`) by [`release_due`].
static AFTER_RUN: Mutex<Vec<(u64, Box<dyn Any + Send>)>> = Mutex::new(Vec::new());

/// Since the start: objects let go so after their list ran, and the most
/// waiting at once (`MUD_RT_HELD_TRIM`'s line, [`after_run_text`]).
static AFTER_RUN_COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// `held` let go once every submission begun or queued now has finished
/// (`crate::host::retire`'s numbers, without its burial lag): memory a
/// list held for its own work on the card. What it holds goes back the
/// ways it always does (a slab's range at once, the slab, a whole buffer
/// and a block's chunks after their own waits), so nothing in flight is
/// freed and nothing waits on a frame.
pub(crate) fn release_after_run(held: Box<dyn Any + Send>) {
    let (started, _) = crate::host::submissions();
    let due = started + crate::queue::queued();
    let mut waiting = AFTER_RUN.lock().unwrap_or_else(|e| e.into_inner());
    waiting.push((due, held));
    AFTER_RUN_COUNTS[1].fetch_max(waiting.len() as u64, Ordering::Relaxed);
}

/// Lets go of what [`release_after_run`] holds whose submissions have all
/// finished (called at the builder's calls and its line).
pub(crate) fn release_due() {
    let (_, finished) = crate::host::submissions();
    let due: Vec<Box<dyn Any + Send>> = {
        let mut waiting = AFTER_RUN.lock().unwrap_or_else(|e| e.into_inner());
        if waiting.iter().all(|(at, _)| *at > finished) {
            return;
        }
        let (due, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut *waiting).into_iter().partition(|(at, _)| *at <= finished);
        *waiting = rest;
        due.into_iter().map(|(_, held)| held).collect()
    };
    AFTER_RUN_COUNTS[0].fetch_add(due.len() as u64, Ordering::Relaxed);
    crate::host::later(move || drop(due));
}

/// `MUD_RT_HELD_TRIM`'s words for the builds' line: lists' holds let go
/// once run, waiting now and the most at once (empty with the trim off).
pub(crate) fn after_run_text() -> String {
    if !super::sparse::held_trim() {
        return String::new();
    }
    let waiting = AFTER_RUN.lock().unwrap_or_else(|e| e.into_inner()).len();
    format!(
        "; lists' holds let go once run (MUD_RT_HELD_TRIM): {} so far, {waiting} waiting, at most {}",
        AFTER_RUN_COUNTS[0].load(Ordering::Relaxed),
        AFTER_RUN_COUNTS[1].load(Ordering::Relaxed)
    )
}

/// The title's buffers through a [`Rec`], for `super::inputs::geometry`.
pub(crate) struct Via<'a>(pub(crate) &'a dyn Rec);

impl super::inputs::Sources for Via<'_> {
    fn host(&mut self, at: u64, len: u64) -> Option<u64> {
        self.0.source(at, len)
    }
}

/// The host list behind a title list, as the builds record on it.
pub(crate) struct TitleRec<'a> {
    pub(crate) host: &'a crate::host::HostList,
    pub(crate) list: ID3D12GraphicsCommandList4,
}

impl<'a> TitleRec<'a> {
    /// The list `host` in DXR's interface, its held barriers recorded first;
    /// `None` on a device without it.
    pub(crate) fn new(host: &'a crate::host::HostList) -> Option<TitleRec<'a>> {
        use windows::core::Interface;
        let list = (*host.list).cast::<ID3D12GraphicsCommandList4>().ok()?;
        Some(TitleRec { host, list })
    }
}

impl Rec for TitleRec<'_> {
    fn list(&self) -> &ID3D12GraphicsCommandList4 {
        &self.list
    }

    fn upload(&self, len: u64) -> Option<(u64, *mut u8)> {
        self.host.scratch(len)
    }

    fn source(&self, at: u64, len: u64) -> Option<u64> {
        let _timed = super::spent::time(super::spent::Part::Sources);
        let shadow = crate::shadow::find(at, len.max(1))?;
        if shadow.left(at) < len {
            return None;
        }
        #[cfg(feature = "diagnostics")]
        super::bind::claimed_source(at, len);
        shadow.refresh(self.host, at, len);
        Some(shadow.gpu(at))
    }

    fn hold(&self, held: Box<dyn Any + Send + Sync>) {
        self.host.defer_host(move || {
            let _ = &held;
        });
    }

    fn hold_until_run(&self, held: Box<dyn Any + Send + Sync>) {
        if !super::sparse::held_trim() {
            return self.hold(held);
        }
        // (A host list is sent once: `crate::list::detach` hands the title
        // list a fresh one each submission. Never sent: let go at its reset.)
        let held = Mutex::new(Some(held));
        self.host.defer_host(move || {
            if let Some(held) = held.lock().unwrap_or_else(|e| e.into_inner()).take() {
                release_after_run(held);
            }
        });
    }

    fn at_submit(&self, work: Box<dyn Fn() + Send + 'static>) {
        self.host.defer_host(work);
    }

    fn write_after(&self, dest: u64, slot: Option<&Arc<SizeSlot>>, value: u64) {
        let what = match slot {
            Some(slot) => {
                self.hold(Box::new(slot.clone()));
                crate::queue::Written::Mapped(slot.cpu() as usize)
            }
            None => crate::queue::Written::Value(value),
        };
        self.host.defer_write(dest as *mut u8, what, 8);
    }

    fn after_run(&self, flag: Arc<std::sync::atomic::AtomicBool>) {
        self.host.defer_host(move || crate::host::retire(Ran(flag.clone())));
    }

    fn key(&self) -> usize {
        list_key(self.host)
    }

    fn time(&self, what: &'static str) -> Option<u32> {
        self.host.own_begin(what)
    }

    fn timed(&self, mark: Option<u32>) {
        self.host.cost_end(mark);
    }
}

/// The number [`Rec::key`] gives for the host list `list`.
pub(crate) fn list_key(list: &crate::host::HostList) -> usize {
    std::ptr::from_ref(list) as usize
}

// ---- the builds' own buffers ----

/// The smallest buffer the pool makes; others are powers of two.
const SMALLEST: u64 = 64 << 10;
/// Bytes of idle buffers the pool keeps at most.
const KEPT_MOST: u64 = 64 << 20;
/// [`KEPT_MOST`] with `MUD_RT_HELD_TRIM` (`super::sparse::held_trim`).
const KEPT_MOST_TRIMMED: u64 = 16 << 20;

/// The idle bytes kept now ([`KEPT_MOST`], or less with the trim).
fn kept_most() -> u64 {
    if super::sparse::held_trim() { KEPT_MOST_TRIMMED } else { KEPT_MOST }
}

/// The pool: buffers a list may be holding (in use while another holds
/// them too).
static POOL: Mutex<Vec<Arc<Whole>>> = Mutex::new(Vec::new());

/// `MUD_RT_WORK_CHUNKS=1` (2026-12-10, off by default): the builds' buffers
/// are taken in quarter steps of a power of two instead of whole powers
/// ([`size_for`]), and each list carves the inputs and scratch of all its
/// builds from one chunk of each in turn ([`take_for`]), instead of a buffer
/// of each a build. Run R9 held 179 buffers of 189 MB. Off: as before.
pub(crate) fn chunks_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_RT_WORK_CHUNKS"))
}

/// The bytes a buffer of the pool for `len` bytes has: at least
/// [`SMALLEST`], a power of two, or with `quarters` the next of 1.25, 1.5,
/// 1.75 and 2 times the power of two below (a quarter of it at most
/// unused instead of a half).
pub(crate) fn size_for(len: u64, quarters: bool) -> u64 {
    let len = len.max(SMALLEST);
    let power = len.next_power_of_two();
    if !quarters || power == len {
        return power;
    }
    len.next_multiple_of(power / 8)
}

/// The least a list's chunk has ([`take_for`]): its builds' inputs or
/// scratch of a frame mostly fit one.
const CHUNK_LEAST: u64 = 1 << 20;

/// What a chunk of a list's holds ([`take_for`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Use {
    /// Decoded indices and positions, rewritten instances.
    Inputs,
    /// The builds' scratch.
    Scratch,
}

/// Each list's chunk in use for each [`Use`] and how much of it is taken,
/// by (list, use): until the list is reset ([`ListChunks`]).
static LISTS: Mutex<Option<std::collections::HashMap<(usize, Use), (Arc<Whole>, u64)>>> = Mutex::new(None);

/// Held by a list that has chunks ([`take_for`]): its entries go when it is
/// reset (every submission of it has run), and the chunks with them, once
/// the list's own holds of them are gone too.
struct ListChunks(usize);

impl Drop for ListChunks {
    fn drop(&mut self) {
        let mut lists = LISTS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(map) = lists.as_mut() {
            map.retain(|(key, _), _| *key != self.0);
        }
    }
}

/// `len` bytes for `what` of a build on `rec`'s list: a buffer and the
/// offset in it (on 256). With [`chunks_on`] a range of the list's chunk
/// for `what` (a new chunk where it has no room: [`CHUNK_LEAST`] at least);
/// else, or for a record of no host list, a buffer of its own at 0
/// ([`take`]). The caller holds the buffer on the list.
pub(crate) fn take_for(rec: &dyn Rec, device: &ID3D12Device, what: Use, len: u64) -> Option<(Arc<Whole>, u64)> {
    take_reusing(rec, device, what, len, chunks_on(), reuse_on())
}

/// `MUD_RT_WORK_REUSE` (on unless `0`, A/B-able with `MUD_AB`; 2026-12-12):
/// a builder call's work buffers (decoded inputs, scratch), once its builds
/// are recorded, may be taken again by a later builder call on the same
/// host list ([`done_with`], [`take_for`]), instead of each call taking
/// buffers of its own that the list holds until it is reset. On one list the
/// card runs the calls in order, and each use moves the buffer out of the
/// common state and back (`super::builds`' record: the builds' scratch
/// UNORDERED_ACCESS to COMMON, the inputs NON_PIXEL_SHADER_RESOURCE to
/// COMMON, then a barrier on every unordered access), so the later call's
/// transition out of the common state waits for the earlier builds: the
/// same bytes built, never two builds in one buffer at once. Each call's
/// passes already began with a barrier on every unordered access, so no
/// work waits that did not. The loading's rehydrations (hundreds of calls a
/// second) held their own scratch each: the ledger's structure buffers
/// peaked at 1.7-2.2 GB in every run of 2026-12-12, 0.9-1.4 GB over the
/// slabs and work buffers seen seconds later. `0`: a buffer each call, as
/// before. Not with `MUD_RT_WORK_CHUNKS` (its calls share chunks already).
pub(crate) fn reuse_on() -> bool {
    if let Some(on) = crate::ab::pick("MUD_RT_WORK_REUSE") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // (off by default again since 2026-12-12 evening (the user: only what they tested and approved stays on);
    // on by default since 2026-12-13 (the user's fast drive with the memory set: no collapse; the user: make what we have right now default); `0` or `off` turns it off.)
    *ON.get_or_init(|| reuse_of(std::env::var("MUD_RT_WORK_REUSE").ok().as_deref()))
}

/// [`reuse_on`] for the variable's text: on unless `0` or `off`. Pure.
fn reuse_of(value: Option<&str>) -> bool {
    crate::switch::on_unless_off(value)
}

/// Which of the free buffers of `sizes` bytes a use of `len` bytes takes
/// ([`reuse_on`]): the smallest that holds it; `None` where none does. Pure.
pub(crate) fn reusable(sizes: &[u64], len: u64) -> Option<usize> {
    sizes.iter().enumerate().filter(|&(_, &bytes)| bytes >= len.max(1)).min_by_key(|&(_, &bytes)| bytes).map(|(i, _)| i)
}

/// Which list [`REUSABLE`] files `rec`'s buffers under: the D3D12 list
/// itself, not [`Rec::key`]. The key is where the title list keeps its host
/// list, and a submission moves the host list out and puts a fresh one in
/// its place (`crate::list::detach`): under the key the fresh list would
/// take buffers the sent one may still be running with. A D3D12 list is
/// recorded again only after its reset, once its submissions have run, and
/// the reset drops its holds (its [`ListToken`] with them).
fn list_id(rec: &dyn Rec) -> usize {
    use windows::core::{IUnknown, Interface};
    // (As IUnknown: the one pointer COM keeps for an object whatever it
    // was asked as.)
    rec.list().cast::<IUnknown>().map_or_else(|_| rec.list().as_raw() as usize, |u| u.as_raw() as usize)
}

/// Held by a host list that has given buffers back ([`done_with`]): its
/// entry of [`REUSABLE`] goes when the list is reset (dropped with its
/// holds); an entry whose token is gone is never taken from.
struct ListToken(usize);

impl Drop for ListToken {
    fn drop(&mut self) {
        let mut lists = REUSABLE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(map) = lists.as_mut()
            && map.get(&self.0).is_some_and(|e| e.token.strong_count() == 0)
        {
            map.remove(&self.0);
        }
    }
}

/// A host list's buffers its recorded builds are done with, and its token.
struct Reusable {
    token: std::sync::Weak<ListToken>,
    free: Vec<Arc<Whole>>,
}

/// [`Reusable`] by D3D12 list ([`list_id`]).
static REUSABLE: Mutex<Option<std::collections::HashMap<usize, Reusable>>> = Mutex::new(None);

/// Since the start ([`reuse_on`]): work buffers taken again on their list,
/// and the bytes the pool would have given them anew.
static REUSED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// [`REUSED`]: buffers reused, bytes not made.
pub(crate) fn reused() -> (u64, u64) {
    (REUSED[0].load(Ordering::Relaxed), REUSED[1].load(Ordering::Relaxed))
}

/// `buffer`, taken by [`take_for`] for a builder call on `rec`'s list whose
/// every use of it is recorded (the buffer back in the common state), may be
/// taken by a later call on the same list ([`reuse_on`]). The list still
/// holds it until it has run. Nothing with the switch off, with
/// `MUD_RT_WORK_CHUNKS` or on a record of no host list.
pub(crate) fn done_with(rec: &dyn Rec, buffer: &Arc<Whole>) {
    give_back(rec, buffer, chunks_on(), reuse_on());
}

/// [`done_with`] with the switches.
fn give_back(rec: &dyn Rec, buffer: &Arc<Whole>, chunks: bool, reuse: bool) {
    if chunks || !reuse || rec.key() == 0 {
        return;
    }
    let id = list_id(rec);
    let mut lists = REUSABLE.lock().unwrap_or_else(|e| e.into_inner());
    let map = lists.get_or_insert_with(Default::default);
    let fresh = map.get(&id).is_none_or(|e| e.token.strong_count() == 0);
    if fresh {
        let token = Arc::new(ListToken(id));
        map.insert(id, Reusable { token: Arc::downgrade(&token), free: Vec::new() });
        drop(lists);
        // (Its drop takes the lock: held with it let go.)
        rec.hold(Box::new(token));
        lists = REUSABLE.lock().unwrap_or_else(|e| e.into_inner());
    }
    if let Some(entry) = lists.as_mut().and_then(|m| m.get_mut(&id))
        && !entry.free.iter().any(|w| Arc::ptr_eq(w, buffer))
    {
        entry.free.push(buffer.clone());
    }
}

/// [`take_for`] with the switches `chunks` ([`chunks_on`]) and `reuse`: with
/// `reuse` (and `chunks` off, on a host list) a buffer this list's earlier
/// builds are done with first ([`reuse_on`]).
fn take_reusing(rec: &dyn Rec, device: &ID3D12Device, what: Use, len: u64, chunks: bool, reuse: bool) -> Option<(Arc<Whole>, u64)> {
    let key = rec.key();
    if !chunks && reuse && key != 0 {
        let id = list_id(rec);
        let mut lists = REUSABLE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = lists.as_mut().and_then(|m| m.get_mut(&id)).filter(|e| e.token.strong_count() > 0) {
            let sizes: Vec<u64> = entry.free.iter().map(|w| w.bytes()).collect();
            if let Some(i) = reusable(&sizes, len) {
                let buffer = entry.free.swap_remove(i);
                REUSED[0].fetch_add(1, Ordering::Relaxed);
                REUSED[1].fetch_add(size_for(len, super::sparse::held_trim()), Ordering::Relaxed);
                return Some((buffer, 0));
            }
        }
    }
    if !chunks || key == 0 {
        return take(device, len).map(|w| (w, 0));
    }
    let len = len.max(1).next_multiple_of(256);
    let mut lists = LISTS.lock().unwrap_or_else(|e| e.into_inner());
    let map = lists.get_or_insert_with(Default::default);
    if let Some((chunk, used)) = map.get_mut(&(key, what))
        && *used + len <= chunk.bytes()
    {
        let at = *used;
        *used += len;
        return Some((chunk.clone(), at));
    }
    let first = !map.keys().any(|(k, _)| *k == key);
    let chunk = take(device, len.max(CHUNK_LEAST))?;
    map.insert((key, what), (chunk.clone(), len));
    drop(lists);
    if first {
        rec.hold(Box::new(ListChunks(key)));
    }
    Some((chunk, 0))
}

/// A buffer of ours of at least `len` bytes on the card, in the common
/// state, that no list holds; the pool's if one is free, else made.
pub(crate) fn take(device: &ID3D12Device, len: u64) -> Option<Arc<Whole>> {
    // (`MUD_RT_HELD_TRIM`: quarter steps too, a quarter unused at most.)
    let size = size_for(len, chunks_on() || super::sparse::held_trim());
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(free) = pool.iter().find(|w| w.bytes() >= size && w.bytes() < 2 * size && Arc::strong_count(w) == 1) {
        return Some(free.clone());
    }
    let made = Arc::new(Whole::new(device, size, D3D12_RESOURCE_STATE_COMMON, Class::Work)?);
    crate::host::name(made.resource(), || format!("host ray tracing: work {size:#x}"));
    pool.push(made.clone());
    trim_pool(&mut pool);
    Some(made)
}

/// Idle buffers of `pool` past [`KEPT_MOST`] go, the largest first (released
/// once the submissions running have finished: `Whole`'s drop).
fn trim_pool(pool: &mut Vec<Arc<Whole>>) {
    let idle: u64 = pool.iter().filter(|w| Arc::strong_count(w) == 1).map(|w| w.bytes()).sum();
    let kept = kept_most();
    if idle > kept {
        pool.sort_by_key(|w| std::cmp::Reverse(w.bytes()));
        let mut over = idle - kept;
        pool.retain(|w| {
            if over > 0 && Arc::strong_count(w) == 1 {
                over = over.saturating_sub(w.bytes());
                return false;
            }
            true
        });
    }
}

/// `MUD_RT_WORK_TRIM` (on unless `0`, 2026-12-10): the idle work buffers
/// past [`KEPT_MOST`] go at each recorder line too ([`trim`]), not only when
/// a new buffer is made. The loading's thousands of rehydrations left 273
/// buffers of 795 MB in run R18, kept for good once the world needed none
/// anew. `0`: as before.
pub(crate) fn trim_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var_os("MUD_RT_WORK_TRIM").is_some_and(|v| v == "0"))
}

/// The idle buffers past [`KEPT_MOST`] go ([`trim_on`]; the builds' recorder
/// line calls it).
pub(crate) fn trim() {
    if trim_on() {
        trim_pool(&mut POOL.lock().unwrap_or_else(|e| e.into_inner()));
    }
}

/// The pool's buffers and their bytes, for the recorder line.
pub(crate) fn pooled() -> (u64, u64) {
    let pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    (pool.len() as u64, pool.iter().map(|w| w.bytes()).sum())
}

/// The pool's bytes, and of them the idle buffers' (no list holds them):
/// `MUD_RT_STRUCT_USAGE`'s holders (`super::builds`).
pub(crate) fn pool_bytes() -> (u64, u64) {
    let pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    let idle = pool.iter().filter(|w| Arc::strong_count(w) == 1).map(|w| w.bytes()).sum();
    (pool.iter().map(|w| w.bytes()).sum(), idle)
}

/// Moves `resource` between two states on `list`.
pub(crate) fn barrier(list: &ID3D12GraphicsCommandList4, resources: &[&ID3D12Resource], before: D3D12_RESOURCE_STATES, after: D3D12_RESOURCE_STATES) {
    if resources.is_empty() {
        return;
    }
    let barriers: Vec<D3D12_RESOURCE_BARRIER> = resources.iter().map(|r| crate::host::transition(r, before, after)).collect();
    // SAFETY: an open list; the resources outlive the list's run (held).
    unsafe { list.ResourceBarrier(&barriers) };
}

/// A barrier on every unordered access before it against every one after
/// (structures are written and read as unordered access).
pub(crate) fn uav_barrier(list: &ID3D12GraphicsCommandList4) {
    let barrier = D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 { UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }) },
    };
    // SAFETY: an open list.
    unsafe { list.ResourceBarrier(&[barrier]) };
}

// ---- compacted sizes ----

/// Slots a page of them holds.
const PAGE_SLOTS: usize = 8192;

/// A page of slots: a buffer the CPU maps and the card writes.
struct Page {
    resource: ID3D12Resource,
    cpu: usize,
    gpu: u64,
}

// SAFETY: D3D12 objects are free-threaded; the mapping lives as the buffer.
unsafe impl Send for Page {}
// SAFETY: as above.
unsafe impl Sync for Page {}

/// The pages, and the slots free in them.
struct Slots {
    pages: Vec<Arc<Page>>,
    free: Vec<(usize, usize)>,
}

static SLOTS: Mutex<Slots> = Mutex::new(Slots { pages: Vec::new(), free: Vec::new() });

/// Slots handed out and alive.
static SLOTS_ALIVE: AtomicU64 = AtomicU64::new(0);

/// Eight bytes the card writes a structure's post-build information into
/// (its compacted size), which the CPU reads once the list has run. The slot
/// goes back to its page when the last holder drops it.
pub(crate) struct SizeSlot {
    page: Arc<Page>,
    index: usize,
}

impl SizeSlot {
    /// A free slot, set to 0; a new page of slots where none is free.
    pub(crate) fn new() -> Option<Arc<SizeSlot>> {
        let mut s = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
        if s.free.is_empty() {
            let host = crate::host::host()?;
            let (resource, cpu) = host.later_shared_buffer((PAGE_SLOTS * 8) as u64)?;
            crate::host::name(&resource, || "host ray tracing: compacted sizes".to_owned());
            // SAFETY: a live buffer.
            let gpu = unsafe { resource.GetGPUVirtualAddress() };
            let page = s.pages.len();
            s.pages.push(Arc::new(Page { resource, cpu: cpu as usize, gpu }));
            s.free.extend((0..PAGE_SLOTS).rev().map(|i| (page, i)));
        }
        let (page, index) = s.free.pop()?;
        let slot = SizeSlot { page: s.pages[page].clone(), index };
        // SAFETY: the slot's eight bytes of the mapped page.
        unsafe { (slot.cpu() as *mut u64).write_volatile(0) };
        SLOTS_ALIVE.fetch_add(1, Ordering::Relaxed);
        Some(Arc::new(slot))
    }

    /// Its card address (in the page, on 8).
    pub(crate) fn gpu(&self) -> u64 {
        self.page.gpu + 8 * self.index as u64
    }

    /// Its CPU address.
    pub(crate) fn cpu(&self) -> *const u64 {
        (self.page.cpu + 8 * self.index) as *const u64
    }

    /// The page's buffer (for its barriers).
    pub(crate) fn resource(&self) -> &ID3D12Resource {
        &self.page.resource
    }

    /// What the card wrote (0 until the list that writes it has run).
    pub(crate) fn value(&self) -> u64 {
        // SAFETY: the slot's eight bytes of the mapped page.
        unsafe { self.cpu().read_volatile() }
    }
}

impl Drop for SizeSlot {
    fn drop(&mut self) {
        let mut s = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
        let page = s.pages.iter().position(|p| Arc::ptr_eq(p, &self.page)).unwrap_or(usize::MAX);
        if page != usize::MAX {
            s.free.push((page, self.index));
        }
        SLOTS_ALIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Size slots alive.
pub(crate) fn slots_alive() -> u64 {
    SLOTS_ALIVE.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt::testing::{Card, TestRec};

    /// `MUD_RT_WORK_REUSE`: on by default since 2026-12-13 (the user's fast
    /// drive with the memory set: no collapse; the user: make what we have
    /// right now default); `0` or `off` turns it off.
    #[test]
    fn work_reuse_is_on_unless_zero_or_off() {
        assert!(reuse_of(None) && reuse_of(Some("1")));
        assert!(!reuse_of(Some("0")) && !reuse_of(Some(" off ")));
    }

    /// A test's record that says it is on a host list (`key`), as a title
    /// list's record does.
    struct Keyed<'a>(TestRec<'a>, usize);

    impl Rec for Keyed<'_> {
        fn list(&self) -> &ID3D12GraphicsCommandList4 {
            self.0.list()
        }
        fn upload(&self, len: u64) -> Option<(u64, *mut u8)> {
            self.0.upload(len)
        }
        fn source(&self, at: u64, len: u64) -> Option<u64> {
            self.0.source(at, len)
        }
        fn hold(&self, held: Box<dyn Any + Send + Sync>) {
            self.0.hold(held);
        }
        fn write_after(&self, dest: u64, slot: Option<&Arc<SizeSlot>>, value: u64) {
            self.0.write_after(dest, slot, value);
        }
        fn after_run(&self, flag: Arc<std::sync::atomic::AtomicBool>) {
            self.0.after_run(flag);
        }
        fn key(&self) -> usize {
            self.1
        }
    }

    /// A record on a D3D12 list of its own (never run), said to be on a
    /// host list: another list than a test card's.
    struct OtherList {
        list: ID3D12GraphicsCommandList4,
        _allocator: ID3D12CommandAllocator,
        held: std::cell::RefCell<Vec<Box<dyn Any + Send + Sync>>>,
    }

    impl OtherList {
        fn new(device: &ID3D12Device) -> Option<OtherList> {
            use windows::core::Interface;
            // SAFETY: plain object creation.
            unsafe {
                let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).ok()?;
                let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).ok()?;
                list.Close().ok()?;
                Some(OtherList { list: list.cast().ok()?, _allocator: allocator, held: Default::default() })
            }
        }
    }

    impl Rec for OtherList {
        fn list(&self) -> &ID3D12GraphicsCommandList4 {
            &self.list
        }
        fn upload(&self, _: u64) -> Option<(u64, *mut u8)> {
            None
        }
        fn source(&self, _: u64, _: u64) -> Option<u64> {
            None
        }
        fn hold(&self, held: Box<dyn Any + Send + Sync>) {
            self.held.borrow_mut().push(held);
        }
        fn write_after(&self, _: u64, _: Option<&Arc<SizeSlot>>, _: u64) {}
        fn after_run(&self, _: Arc<std::sync::atomic::AtomicBool>) {}
        fn key(&self) -> usize {
            0x4000_0011
        }
    }

    /// `MUD_RT_WORK_CHUNKS`' sizes: powers of two, or quarter steps of the
    /// power below.
    #[test]
    fn work_buffers_are_sized_in_quarter_steps() {
        assert_eq!(size_for(1, false), SMALLEST);
        assert_eq!(size_for(100 << 10, false), 128 << 10);
        assert_eq!(size_for(100 << 10, true), 112 << 10, "1.75 x 64 KiB");
        assert_eq!(size_for(65 << 10, true), 80 << 10, "1.25 x 64 KiB");
        assert_eq!(size_for(128 << 10, true), 128 << 10, "a power stays");
        assert_eq!(size_for(5 << 20, true), 5 << 20, "1.25 x 4 MiB");
    }

    /// `MUD_RT_WORK_REUSE`'s pick: the smallest free buffer that holds the
    /// use, none where none does.
    #[test]
    fn a_reused_buffer_is_the_smallest_that_holds_it() {
        assert_eq!(reusable(&[], 1), None, "nothing free");
        assert_eq!(reusable(&[64 << 10, 1 << 20, 256 << 10], 100 << 10), Some(2), "256 KiB: the smallest of those over 100 KiB");
        assert_eq!(reusable(&[64 << 10, 1 << 20], 1 << 20), Some(1), "exactly its size");
        assert_eq!(reusable(&[64 << 10, 128 << 10], 129 << 10), None, "none holds it: a new one is taken");
        assert_eq!(reusable(&[64 << 10], 0), Some(0), "an empty use takes any");
    }

    /// `MUD_RT_WORK_REUSE`: a buffer a list's builder call is done with is
    /// taken again by a later call on the same list (the smallest that holds
    /// it, once), never by another list, nor once the list is reset (its
    /// holds dropped); with the switch off or with `MUD_RT_WORK_CHUNKS`, or
    /// on a record of no host list, nothing is given back.
    #[test]
    fn a_lists_done_buffers_are_taken_again_on_that_list_only() {
        let Some(card) = Card::new() else { return };
        // (A second list of its own: a second `Card` would wait on the first's
        // serial lock.)
        let other = OtherList::new(&card.device).expect("a second list");
        let rec = Keyed(TestRec::new(&card, Vec::new()), 0x4000_0011);
        let (scratch, _) = take_reusing(&rec, &card.device, Use::Scratch, 300 << 10, false, true).expect("a buffer");
        let (inputs, _) = take_reusing(&rec, &card.device, Use::Inputs, 40 << 10, false, true).expect("a buffer");
        assert!(!Arc::ptr_eq(&scratch, &inputs), "nothing given back yet: two buffers");
        give_back(&rec, &scratch, false, true);
        give_back(&rec, &inputs, false, true);
        give_back(&rec, &inputs, false, true);
        // A later call on the same list: the smallest that holds each use.
        let (a, at) = take_reusing(&rec, &card.device, Use::Inputs, 10 << 10, false, true).expect("a buffer");
        assert!(Arc::ptr_eq(&a, &inputs) && at == 0, "the small one, given back once");
        let (b, _) = take_reusing(&rec, &card.device, Use::Scratch, 20 << 10, false, true).expect("a buffer");
        assert!(Arc::ptr_eq(&b, &scratch), "then the larger one");
        let (c, _) = take_reusing(&rec, &card.device, Use::Scratch, 20 << 10, false, true).expect("a buffer");
        assert!(!Arc::ptr_eq(&c, &scratch) && !Arc::ptr_eq(&c, &inputs), "each taken once: a new one");
        give_back(&rec, &scratch, false, true);
        // Another list never takes it.
        let (d, _) = take_reusing(&other, &card.device, Use::Scratch, 20 << 10, false, true).expect("a buffer");
        assert!(!Arc::ptr_eq(&d, &scratch), "another list's buffer is not taken");
        // Off, with chunks, or a record of no list: none given back or taken.
        let plain = TestRec::new(&card, Vec::new());
        for (r, chunks, reuse) in [(&rec as &dyn Rec, false, false), (&rec as &dyn Rec, true, true), (&plain as &dyn Rec, false, true)] {
            let free = |id| REUSABLE.lock().unwrap().as_ref().and_then(|m| m.get(&id)).map_or(0, |e| e.free.len());
            let before = free(list_id(&rec));
            give_back(r, &c, chunks, reuse);
            assert_eq!(free(list_id(&rec)), before, "nothing given back");
        }
        // The list reset (its holds dropped): its entry goes, nothing reused.
        let id = list_id(&rec);
        assert!(REUSABLE.lock().unwrap().as_ref().is_some_and(|m| m.contains_key(&id)));
        rec.0.held.borrow_mut().clear();
        assert!(!REUSABLE.lock().unwrap().as_ref().is_some_and(|m| m.contains_key(&id)), "the entry goes with the reset");
        let (e, _) = take_reusing(&rec, &card.device, Use::Scratch, 20 << 10, false, true).expect("a buffer");
        assert!(!Arc::ptr_eq(&e, &scratch), "nothing reused after the reset");
    }

    /// `MUD_RT_WORK_CHUNKS`: a list's builds take ranges of one chunk for each
    /// use, on 256, a new chunk where it has no room; the list's chunks go
    /// when it is reset (its holds dropped). A record of no list takes a
    /// buffer of its own each time.
    #[test]
    fn a_lists_builds_share_its_chunks() {
        let Some(card) = Card::new() else { return };
        let rec = Keyed(TestRec::new(&card, Vec::new()), 0x4000_0001);
        let (a, at_a) = take_reusing(&rec, &card.device, Use::Inputs, 1000, true, false).expect("a chunk");
        let (b, at_b) = take_reusing(&rec, &card.device, Use::Inputs, 300, true, false).expect("the same chunk");
        assert!(Arc::ptr_eq(&a, &b), "one chunk for the list's inputs");
        assert_eq!((at_a, at_b), (0, 1024), "ranges on 256 one after the other");
        assert!(a.bytes() >= CHUNK_LEAST);
        let (s, at_s) = take_reusing(&rec, &card.device, Use::Scratch, 256, true, false).expect("a scratch chunk");
        assert!(!Arc::ptr_eq(&a, &s) && at_s == 0, "scratch in a chunk of its own");
        let (c, at_c) = take_reusing(&rec, &card.device, Use::Inputs, CHUNK_LEAST, true, false).expect("a new chunk");
        assert!(!Arc::ptr_eq(&a, &c) && at_c == 0, "no room left: a new chunk");
        // The list reset: its holds go, and its chunks with them.
        let key = rec.1;
        let held = |key: usize| LISTS.lock().unwrap().as_ref().is_some_and(|m| m.keys().any(|k| k.0 == key));
        assert!(held(key));
        rec.0.held.borrow_mut().clear();
        assert!(!held(key), "the list's chunks are let go at its reset");
        // Off, or no list: a buffer each.
        let plain = TestRec::new(&card, Vec::new());
        let (x, at_x) = take_reusing(&plain, &card.device, Use::Inputs, 1000, true, false).expect("a buffer");
        let (y, _) = take_reusing(&rec, &card.device, Use::Inputs, 1000, false, false).expect("a buffer");
        assert!(at_x == 0 && !Arc::ptr_eq(&x, &y));
    }
}
