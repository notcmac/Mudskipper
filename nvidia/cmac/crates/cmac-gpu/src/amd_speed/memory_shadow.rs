//! The AMD speed plan's `memory-shadow` lane (`research/speed-plan/exec/lanes.md` section 4, row 7):
//! its black-box codes 825-832 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! Codes used so far: 825 `amd.lazy_merge_scratch` (sc-memory-12), 826 `amd.host_copy_queries`
//! (sc-memory-08), 827 `amd.texture_at_cache` (sc-memory-02), 828 `amd.placed_extent`
//! (sc-memory-01), 829 `amd.readback_hash` (sc-memory-11), 830 `amd.probe_early_stop`
//! (sc-memory-07).

use super::w0::Counter;

/// sc-memory-12 (2026-12-26): `Shadow::merge_under_writes` takes its page-sized scratch, into
/// which title memory is read, only when the first stale page comes. Off (and on every other
/// card), it is zeroed before `crate::watch::writes_into` can still say "not known" and return,
/// as before.
pub static LAZY_MERGE_SCRATCH: super::Switch = super::Switch::new("CMAC_AMD_LAZY_MERGE_SCRATCH");

/// Black-box code of the merge-scratch line: words calls, allocated, frames, 0; aux the frames.
pub const CODE_LAZY_MERGE_SCRATCH: u16 = 825;

/// Merges that reached the scratch, with [`LAZY_MERGE_SCRATCH`] on (W0 counters).
static MERGE_CALLS: Counter = Counter::new();
/// Of those, the merges that allocated it (a stale page came).
static MERGE_ALLOCATED: Counter = Counter::new();

/// The page-sized scratch of one `Shadow::merge_under_writes` call. Its bytes are the same on
/// both paths: zeroed when taken, then read into page by page.
pub(crate) struct MergeScratch {
    page: Vec<u8>,
    len: usize,
}

impl MergeScratch {
    /// The scratch of `len` bytes, as [`LAZY_MERGE_SCRATCH`] asks.
    pub(crate) fn new(len: usize) -> Self {
        Self::for_switch(LAZY_MERGE_SCRATCH.on(), len)
    }

    /// Off: allocated and zeroed now (the old path, nothing counted). On: when first used.
    fn for_switch(lazy: bool, len: usize) -> Self {
        if !lazy {
            return Self { page: vec![0u8; len], len };
        }
        MERGE_CALLS.add(1);
        Self { page: Vec::new(), len }
    }

    /// Its first `n` bytes, allocated (zeroed) on the first call of the lazy path.
    pub(crate) fn page(&mut self, n: usize) -> &mut [u8] {
        if self.page.len() != self.len {
            MERGE_ALLOCATED.add(1);
            self.page = vec![0u8; self.len];
        }
        &mut self.page[..n]
    }
}

/// The merge-scratch line ("merge scratch: calls C, allocated A") and its black-box event, while
/// [`LAZY_MERGE_SCRATCH`] and the W0 counters are on; nothing otherwise.
fn note_merge_scratch(frames: f64) {
    if !(LAZY_MERGE_SCRATCH.on() && super::w0::on()) {
        return;
    }
    let (calls, allocated) = (MERGE_CALLS.take(), MERGE_ALLOCATED.take());
    let frames_n = frames.max(0.0) as u64;
    tracing::info!(target: "amd.lazy_merge_scratch", "merge scratch: calls {calls}, allocated {allocated} ({frames_n} frames)");
    let aux = frames_n.min(u64::from(mudskipper_blackbox::AUX_FRAMES)) as u16;
    super::event(CODE_LAZY_MERGE_SCRATCH, aux, [calls, allocated, frames_n, 0]);
}

/// sc-memory-08 (2026-12-26): a host copy's creation asks the device less. Its plane count comes
/// from a table filled once per DXGI format (`CheckFeatureSupport(FORMAT_INFO)` the first time),
/// and a committed copy's byte count is the one `crate::hostmem::committed` already asked
/// `GetResourceAllocationInfo` for, with the same description on the same device. Placed, pooled
/// and own-heap copies still ask (`host_bytes`), so the bytes counted for them stay as they were.
/// Off (and on every other card), every query runs as before.
pub static HOST_COPY_QUERIES: super::Switch = super::Switch::new("CMAC_AMD_HOST_COPY_QUERIES");

/// Black-box code of the host-copy query line: words copies made, format queries saved, size
/// queries saved, frames; aux the frames.
pub const CODE_HOST_COPY_QUERIES: u16 = 826;

/// Host copies made with [`HOST_COPY_QUERIES`] on (W0 counters).
static COPIES: Counter = Counter::new();
/// Plane-count queries the table answered instead.
static FORMAT_SAVED: Counter = Counter::new();
/// Size queries answered by `crate::hostmem::committed`'s count instead.
static SIZE_SAVED: Counter = Counter::new();

/// Plane counts by DXGI format (0: not asked yet), for [`HOST_COPY_QUERIES`].
pub(crate) struct Planes([std::sync::atomic::AtomicU8; 256]);

impl Planes {
    pub(crate) const fn new() -> Self {
        Self([const { std::sync::atomic::AtomicU8::new(0) }; 256])
    }

    /// The plane count of `format` (at least 1). `ask` is the device's answer, `None` where the
    /// query could not be made (then 1, as before, and nothing kept). With `cached` off, `ask`
    /// runs every time and the table is not touched (the old path).
    fn count(&self, cached: bool, format: i32, ask: impl FnOnce() -> Option<u8>) -> u32 {
        use std::sync::atomic::Ordering::Relaxed;
        let slot = usize::try_from(format).ok().and_then(|f| self.0.get(f));
        if cached && let Some(slot) = slot {
            let kept = slot.load(Relaxed);
            if kept != 0 {
                FORMAT_SAVED.add(1);
                return u32::from(kept);
            }
            let asked = ask();
            if let Some(n) = asked {
                slot.store(n.max(1), Relaxed);
            }
            return u32::from(asked.unwrap_or(1)).max(1);
        }
        u32::from(ask().unwrap_or(1)).max(1)
    }
}

/// The table [`plane_count`] keeps (one host device a process).
static PLANES: Planes = Planes::new();

/// A host copy's plane count of `format` ([`Planes::count`] on the process's table), cached while
/// [`HOST_COPY_QUERIES`] is on.
pub(crate) fn plane_count(format: i32, ask: impl FnOnce() -> Option<u8>) -> u32 {
    PLANES.count(HOST_COPY_QUERIES.on(), format, ask)
}

/// A host copy's bytes: `committed`, the count `crate::hostmem::committed` took for it, while
/// [`HOST_COPY_QUERIES`] is on and it has one; else `ask` (`GetResourceAllocationInfo`), as before.
pub(crate) fn host_copy_bytes(committed: Option<u64>, ask: impl FnOnce() -> u64) -> u64 {
    bytes_for(HOST_COPY_QUERIES.on(), committed, ask)
}

fn bytes_for(on: bool, committed: Option<u64>, ask: impl FnOnce() -> u64) -> u64 {
    if !on {
        return ask();
    }
    COPIES.add(1);
    match committed {
        Some(bytes) => {
            SIZE_SAVED.add(1);
            bytes
        }
        None => ask(),
    }
}

/// The host-copy query line ("host copies made N, format queries saved F, size queries saved S")
/// and its black-box event, while [`HOST_COPY_QUERIES`] and the W0 counters are on; nothing
/// otherwise.
fn note_host_copy_queries(frames: f64) {
    if !(HOST_COPY_QUERIES.on() && super::w0::on()) {
        return;
    }
    let (copies, format, size) = (COPIES.take(), FORMAT_SAVED.take(), SIZE_SAVED.take());
    let frames_n = frames.max(0.0) as u64;
    tracing::info!(
        target: "amd.host_copy_queries",
        "host copies made {copies}, format queries saved {format}, size queries saved {size} ({frames_n} frames)"
    );
    let aux = frames_n.min(u64::from(mudskipper_blackbox::AUX_FRAMES)) as u16;
    super::event(CODE_HOST_COPY_QUERIES, aux, [copies, format, size, frames_n]);
}

/// sc-memory-02 (2026-12-26): the per-thread cache of `crate::resource::texture_at`, with its hit
/// fixed to do what the shared table's hit does (a remapped texture in use is no longer remapped, a
/// reused one is counted, one touch, one frame read). `CMAC_TEXTURE_AT_CACHE` alone still takes the
/// old cache, as before. Off (and on every other card), the table is asked every time, as before.
pub static TEXTURE_AT_CACHE: super::Switch = super::Switch::new("CMAC_AMD_TEXTURE_AT_CACHE");

/// Black-box code of the texture_at cache line: words hits, misses, epoch bumps, placed again;
/// aux the frames.
pub const CODE_TEXTURE_AT_CACHE: u16 = 827;

/// Cache hits, misses (the table asked), and epoch bumps that emptied a thread's cache (W0).
static AT_HITS: Counter = Counter::new();
static AT_MISSES: Counter = Counter::new();
static AT_EPOCH_BUMPS: Counter = Counter::new();
/// `placed_figures` "again" at the last line, for its rise since.
static AT_AGAIN_SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(crate) fn texture_at_hit() {
    AT_HITS.add(1);
}

pub(crate) fn texture_at_miss() {
    AT_MISSES.add(1);
}

pub(crate) fn texture_at_epoch_bump() {
    AT_EPOCH_BUMPS.add(1);
}

/// The texture_at cache line ("texture_at cache: hits H, misses M, epoch bumps E, placed again A")
/// and its black-box event, while [`TEXTURE_AT_CACHE`] and the W0 counters are on; nothing
/// otherwise. A: textures made anew where one had just left, since the last line.
fn note_texture_at_cache(frames: f64) {
    if !(TEXTURE_AT_CACHE.on() && super::w0::on()) {
        return;
    }
    let (hits, misses, bumps) = (AT_HITS.take(), AT_MISSES.take(), AT_EPOCH_BUMPS.take());
    let again_now = crate::resource::placed_figures()[5];
    let again = again_now.saturating_sub(AT_AGAIN_SEEN.swap(again_now, std::sync::atomic::Ordering::Relaxed));
    let frames_n = frames.max(0.0) as u64;
    tracing::info!(
        target: "amd.texture_at_cache",
        "texture_at cache: hits {hits}, misses {misses}, epoch bumps {bumps}, placed again {again} ({frames_n} frames)"
    );
    let aux = frames_n.min(u64::from(mudskipper_blackbox::AUX_FRAMES)) as u16;
    super::event(CODE_TEXTURE_AT_CACHE, aux, [hits, misses, bumps, again]);
}

/// sc-memory-01 (2026-12-26): a placed texture's extent, in `crate::resource`'s remap scan
/// (`placed_memory_remapped`) and in the sweep's bounds rebuild after an eviction, is the byte
/// count its table record kept when it was made (`PlacedRecord::bytes`), not rebuilt from its
/// description's layout each time. Both are `placed_bytes(desc)` of the same immutable key, a
/// pure function of it, so the values are the same. Off (and on every other card), the
/// `CMAC_REV5=streaming` choice decides alone, as before.
pub static PLACED_EXTENT: super::Switch = super::Switch::new("CMAC_AMD_PLACED_EXTENT");

/// Black-box code of the placed-extent line: words extents reused, bounds rebuilds, sweep
/// rebuild us, remap scan us; aux the frames.
pub const CODE_PLACED_EXTENT: u16 = 828;

/// Extents taken from the records with [`PLACED_EXTENT`] on (W0 counters).
static EXTENTS_REUSED: Counter = Counter::new();
/// Bounds rebuilds after an eviction, and the microseconds they and the remap scans took.
static BOUNDS_REBUILDS: Counter = Counter::new();
static SWEEP_US: Counter = Counter::new();
static REMAP_US: Counter = Counter::new();

/// Whether a placed-extent pass reuses the records' bytes: `rev5` (the `CMAC_REV5=streaming`
/// trial, as before) or [`PLACED_EXTENT`].
pub(crate) fn placed_extent_reuse(rev5: bool) -> bool {
    reuse_for(rev5, PLACED_EXTENT.on())
}

fn reuse_for(rev5: bool, on: bool) -> bool {
    rev5 || on
}

/// A clock for one placed-extent pass, started only while [`PLACED_EXTENT`] and the W0 counters
/// are on (else no clock is read).
pub(crate) fn placed_extent_clock() -> Option<std::time::Instant> {
    (PLACED_EXTENT.on() && super::w0::on()).then(std::time::Instant::now)
}

/// The end of a remap scan that took `reused` extents from the records.
pub(crate) fn placed_remap_done(clock: Option<std::time::Instant>, reused: u64) {
    if let Some(at) = clock {
        EXTENTS_REUSED.add(reused);
        REMAP_US.add(at.elapsed().as_micros() as u64);
    }
}

/// The end of a sweep's bounds rebuild that took `reused` extents from the records.
pub(crate) fn placed_rebuild_done(clock: Option<std::time::Instant>, reused: u64) {
    if let Some(at) = clock {
        EXTENTS_REUSED.add(reused);
        BOUNDS_REBUILDS.add(1);
        SWEEP_US.add(at.elapsed().as_micros() as u64);
    }
}

/// The placed-extent line ("placed extent: reused R, rebuilt-bounds skipped 0 (rebuilt B), sweep
/// us U, remap us M") and its black-box event, while [`PLACED_EXTENT`] and the W0 counters are on;
/// nothing otherwise. "Skipped" stays 0: the plan's optional step (keep stale bounds after an
/// eviction) is not built, as a stale, larger `PLACED_MAX_BYTES` would widen every later remap
/// scan under the table lock, and the exact rebuild with reused bytes is one pass of loads.
fn note_placed_extent(frames: f64) {
    if !(PLACED_EXTENT.on() && super::w0::on()) {
        return;
    }
    let (reused, rebuilds) = (EXTENTS_REUSED.take(), BOUNDS_REBUILDS.take());
    let (sweep_us, remap_us) = (SWEEP_US.take(), REMAP_US.take());
    let frames_n = frames.max(0.0) as u64;
    tracing::info!(
        target: "amd.placed_extent",
        "placed extent: reused {reused}, rebuilt-bounds skipped 0 (rebuilt {rebuilds}), sweep us {sweep_us}, remap us {remap_us} ({frames_n} frames)"
    );
    let aux = frames_n.min(u64::from(mudskipper_blackbox::AUX_FRAMES)) as u16;
    super::event(CODE_PLACED_EXTENT, aux, [reused, rebuilds, sweep_us, remap_us]);
}

/// sc-memory-11 (2026-12-26): a readback object's landing (`crate::copyback::readbacks::land`)
/// whose joined ranges cover the whole object, `[0, len)`, and whose write into title memory went
/// through whole, takes the hash the layer leaves there from the mapped read-back bytes it just
/// wrote, before the unmap. Title memory then holds exactly those bytes, so the hash is the same,
/// and the re-read of title memory into a scratch (`title_hash`: a `read_title` copy of `len`
/// bytes, then the hash) is skipped. A partial landing, a failed write, or the switch off (and
/// every other card) re-reads title memory, as before. The other half of the plan row (an
/// in-place `title_hash` at a lock's close) is not built: it would have to keep `crate::safecopy`'s
/// readable-page guard, which the scratch copy is.
pub static READBACK_HASH: super::Switch = super::Switch::new("CMAC_AMD_READBACK_HASH");

/// Black-box code of the readback-hash line: words landings, whole-landing hashes, re-reads
/// skipped, the largest object landed (bytes); aux the frames.
pub const CODE_READBACK_HASH: u16 = 829;

/// Landings seen with [`READBACK_HASH`] on (W0 counters), and their objects' bytes.
static RB_LANDINGS: Counter = Counter::new();
static RB_LANDING_BYTES: Counter = Counter::new();
/// Of them, the landings covering the whole object, and those whose re-read was skipped (the
/// whole write went through) with the bytes not re-read.
static RB_WHOLE: Counter = Counter::new();
static RB_SKIPPED: Counter = Counter::new();
static RB_SKIPPED_BYTES: Counter = Counter::new();
/// The largest object landed since the last line (bytes; only written while counting).
static RB_LARGEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether a landing of `ranges` (sorted and joined, `crate::shadow::joined`, as offsets in the
/// object) takes its hash from the mapped bytes: [`READBACK_HASH`] on and the ranges `[0, len)`.
pub(crate) fn readback_whole(ranges: &[(usize, usize)], len: usize) -> bool {
    whole_for(READBACK_HASH.on(), ranges, len)
}

/// Joined ranges touch into one, so a whole landing is the one range `(0, len)`.
fn whole_for(on: bool, ranges: &[(usize, usize)], len: usize) -> bool {
    on && len > 0 && ranges == [(0, len)]
}

/// The hash a whole landing leaves, of the object's mapped bytes as just written: the same hash
/// `title_hash` takes of title memory holding them (`blake3` of the object's `len` bytes).
pub(crate) fn mapped_hash(bytes: &[u8]) -> [u8; 32] {
    *blake3::hash(bytes).as_bytes()
}

/// A landing of an object of `len` bytes: `whole` from [`readback_whole`], `skipped` when its
/// re-read was skipped. Counts only with [`READBACK_HASH`] and the W0 counters on.
pub(crate) fn readback_landed(len: usize, whole: bool, skipped: bool) {
    if !(READBACK_HASH.on() && super::w0::on()) {
        return;
    }
    let len = len as u64;
    RB_LANDINGS.add(1);
    RB_LANDING_BYTES.add(len);
    RB_LARGEST.fetch_max(len, std::sync::atomic::Ordering::Relaxed);
    if whole {
        RB_WHOLE.add(1);
    }
    if skipped {
        RB_SKIPPED.add(1);
        RB_SKIPPED_BYTES.add(len);
    }
}

/// The readback-hash line ("readback objects: sizes ..., whole-landing hashes H, re-reads skipped
/// S") and its black-box event, while [`READBACK_HASH`] and the W0 counters are on; nothing
/// otherwise.
fn note_readback_hash(frames: f64) {
    if !(READBACK_HASH.on() && super::w0::on()) {
        return;
    }
    let (landings, bytes) = (RB_LANDINGS.take(), RB_LANDING_BYTES.take());
    let (whole, skipped, skipped_bytes) = (RB_WHOLE.take(), RB_SKIPPED.take(), RB_SKIPPED_BYTES.take());
    let largest = RB_LARGEST.swap(0, std::sync::atomic::Ordering::Relaxed);
    let mean = bytes.checked_div(landings).unwrap_or(0);
    let frames_n = frames.max(0.0) as u64;
    tracing::info!(
        target: "amd.readback_hash",
        "readback objects: sizes mean {mean} B, largest {largest} B ({landings} landings, {bytes} B), whole-landing hashes {whole}, re-reads skipped {skipped} ({skipped_bytes} B) ({frames_n} frames)"
    );
    let aux = frames_n.min(u64::from(mudskipper_blackbox::AUX_FRAMES)) as u16;
    super::event(CODE_READBACK_HASH, aux, [landings, whole, skipped, largest]);
}

/// sc-memory-07 (2026-12-26): the unchanged-bytes probe of a buffer object's close
/// (`crate::shadow::unchanged`, `CMAC_UNLOCK_SKIP_UNCHANGED`) stops at the first whole chunk whose
/// running hash differs from the one the copy's newest upload left there, instead of reading the
/// whole object before the miss is known (the close then reads it again, into upload memory). The
/// chunk hashes are kept with the whole hash when an upload hashes its bytes on the way up. A hit
/// still needs the whole hash to match, as before; a stop is a miss, which the whole hash finds
/// too (bar a collision, where it would have skipped an upload the bytes needed), so what goes up
/// is the same. Objects under one chunk (24 KiB) cannot stop early. Off (and on every other
/// card), no chunk hash is kept or compared.
pub static PROBE_EARLY_STOP: super::Switch = super::Switch::new("CMAC_AMD_PROBE_EARLY_STOP");

/// Black-box code of the unchanged-probe line: words misses, miss bytes (read by the probe on its
/// misses), early-stopped, probe us; aux the frames.
pub const CODE_PROBE_EARLY_STOP: u16 = 830;

/// Probes that missed, the bytes they read, of them those stopped early, and every probe's
/// microseconds (W0 counters; counted with the switch off too: step 1 of the row).
static PROBE_MISSES: Counter = Counter::new();
static PROBE_MISS_BYTES: Counter = Counter::new();
static PROBE_STOPPED: Counter = Counter::new();
static PROBE_US: Counter = Counter::new();

/// A clock for one probe, started only while the W0 counters are on (else no clock is read).
pub(crate) fn probe_clock() -> Option<std::time::Instant> {
    super::w0::on().then(std::time::Instant::now)
}

/// The end of a probe started at `clock`: a miss (`hit` false) that read `read` bytes, `stopped`
/// before the end of the object. Nothing without a clock.
pub(crate) fn probe_done(clock: Option<std::time::Instant>, hit: bool, read: u64, stopped: bool) {
    let Some(at) = clock else { return };
    PROBE_US.add(at.elapsed().as_micros() as u64);
    if !hit {
        PROBE_MISSES.add(1);
        PROBE_MISS_BYTES.add(read);
    }
    if stopped {
        PROBE_STOPPED.add(1);
    }
}

/// The unchanged-probe line ("unchanged probe: misses M, miss bytes B, early-stopped E, us U")
/// and its black-box event, while the W0 counters are on; nothing otherwise.
fn note_probe_early_stop(frames: f64) {
    if !super::w0::on() {
        return;
    }
    let (misses, miss_bytes) = (PROBE_MISSES.take(), PROBE_MISS_BYTES.take());
    let (stopped, us) = (PROBE_STOPPED.take(), PROBE_US.take());
    let frames_n = frames.max(0.0) as u64;
    let early = if PROBE_EARLY_STOP.on() { "on" } else { "off" };
    tracing::info!(
        target: "amd.probe_early_stop",
        "unchanged probe: misses {misses}, miss bytes {miss_bytes}, early-stopped {stopped}, us {us} ({frames_n} frames, early stop {early})"
    );
    let aux = frames_n.min(u64::from(mudskipper_blackbox::AUX_FRAMES)) as u16;
    super::event(CODE_PROBE_EARLY_STOP, aux, [misses, miss_bytes, stopped, us]);
}

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none yet (its
/// lines are CPU counts, logged here at the same cadence).
pub fn card_rows(frames: f64, _rows: &mut Vec<super::CardRow>) {
    note_merge_scratch(frames);
    note_host_copy_queries(frames);
    note_texture_at_cache(frames);
    note_placed_extent(frames);
    note_readback_hash(frames);
    note_probe_early_stop(frames);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_scratch_off_is_the_old_zeroed_page() {
        let mut s = MergeScratch::for_switch(false, 64 << 10);
        assert_eq!(s.page.len(), 64 << 10, "off: allocated before any page, as before");
        assert!(s.page.iter().all(|&b| b == 0));
        let p = s.page(100).as_ptr();
        assert_eq!(s.page(100).as_ptr(), p, "off: never reallocated");
    }

    #[test]
    fn merge_scratch_lazy_gives_the_same_bytes() {
        let mut lazy = MergeScratch::for_switch(true, 4096);
        assert!(lazy.page.is_empty(), "on: nothing until the first stale page");
        let mut old = MergeScratch::for_switch(false, 4096);
        assert_eq!(lazy.page(4096), old.page(4096));
        lazy.page(10).copy_from_slice(&[7; 10]);
        old.page(10).copy_from_slice(&[7; 10]);
        // Reused, not reallocated, after the first page, like the old one.
        assert_eq!(lazy.page(4096), old.page(4096));
    }

    #[test]
    fn switch_off_on_other_cards() {
        use super::super::{on_for, test_card};
        assert!(!on_for(true, false), "asked on another card: off");
        assert!(!on_for(false, true));
        assert!(on_for(true, true));
        // Unset in tests: off on any card, so the old scratch is taken.
        test_card(false, || assert!(!LAZY_MERGE_SCRATCH.on()));
        test_card(true, || assert!(!LAZY_MERGE_SCRATCH.on()));
    }

    #[test]
    fn no_line_while_off() {
        // Off: no counts are taken (nothing counted) and no event is written.
        super::super::test_card(false, || note_merge_scratch(60.0));
        assert_eq!(MERGE_CALLS.get(), 0);
        assert_eq!(MERGE_ALLOCATED.get(), 0);
    }

    #[test]
    fn host_copy_queries_off_asks_every_time() {
        let planes = Planes::new();
        let mut asked = 0;
        for _ in 0..3 {
            let n = planes.count(false, 45, || {
                asked += 1;
                Some(2)
            });
            assert_eq!(n, 2);
        }
        assert_eq!(asked, 3, "off: the device is asked for every copy, as before");
        assert!(planes.0.iter().all(|s| s.load(std::sync::atomic::Ordering::Relaxed) == 0), "off: no table");
        assert_eq!(planes.count(false, 45, || None), 1, "a refused query is one plane, as before");
        assert_eq!(planes.count(false, 45, || Some(0)), 1);
        let mut sized = 0;
        let bytes = bytes_for(false, Some(7), || {
            sized += 1;
            9
        });
        assert_eq!(bytes, 9, "off: hostmem's count is not used");
        assert_eq!(sized, 1);
    }

    #[test]
    fn host_copy_queries_on_gives_the_same_answers() {
        let planes = Planes::new();
        let mut asked = 0;
        for _ in 0..3 {
            let n = planes.count(true, 45, || {
                asked += 1;
                Some(2)
            });
            assert_eq!(n, 2);
        }
        assert_eq!(asked, 1, "on: asked once per format");
        // A refused query is kept for nobody: asked again next time.
        assert_eq!(planes.count(true, 10, || None), 1);
        assert_eq!(planes.count(true, 10, || Some(1)), 1);
        // Out of the table: asked every time.
        assert_eq!(planes.count(true, 1 << 20, || Some(3)), 3);
        assert_eq!(planes.count(true, -1, || Some(2)), 2);
        // Committed copies take hostmem's count; others still ask.
        assert_eq!(bytes_for(true, Some(9), || unreachable!()), 9);
        assert_eq!(bytes_for(true, None, || 11), 11);
    }

    #[test]
    fn host_copy_queries_off_on_other_cards() {
        use super::super::test_card;
        // Unset in tests: off on any card, so the old queries run.
        test_card(false, || assert!(!HOST_COPY_QUERIES.on()));
        test_card(true, || assert!(!HOST_COPY_QUERIES.on()));
        test_card(false, || {
            let mut asked = 0;
            let bytes = host_copy_bytes(Some(5), || {
                asked += 1;
                8
            });
            assert_eq!(bytes, 8);
            assert_eq!(asked, 1);
            let mut planes = 0;
            let n = plane_count(45, || {
                planes += 1;
                Some(2)
            });
            assert_eq!((n, planes), (2, 1));
            note_host_copy_queries(60.0);
        });
    }

    #[test]
    fn texture_at_cache_off_on_other_cards() {
        use super::super::test_card;
        // Unset in tests: off on any card, so texture_at asks the table as before; no line.
        test_card(false, || assert!(!TEXTURE_AT_CACHE.on()));
        test_card(true, || assert!(!TEXTURE_AT_CACHE.on()));
        test_card(false, || note_texture_at_cache(60.0));
        assert_eq!(AT_AGAIN_SEEN.load(std::sync::atomic::Ordering::Relaxed), 0, "off: nothing read");
    }

    #[test]
    fn placed_extent_off_keeps_the_rev5_choice() {
        use super::super::test_card;
        assert!(!reuse_for(false, false), "off, no trial: rebuilt, as before");
        assert!(reuse_for(true, false), "the CMAC_REV5 trial still reuses, as before");
        assert!(reuse_for(false, true));
        // Unset in tests: off on any card; no clock, nothing counted, no line.
        for amd in [false, true] {
            test_card(amd, || {
                assert!(!PLACED_EXTENT.on());
                assert!(!placed_extent_reuse(false));
                assert!(placed_extent_reuse(true));
                assert!(placed_extent_clock().is_none());
                placed_remap_done(None, 5);
                placed_rebuild_done(None, 5);
                note_placed_extent(60.0);
            });
        }
        assert_eq!(EXTENTS_REUSED.get(), 0);
        assert_eq!(BOUNDS_REBUILDS.get(), 0);
        assert_eq!(SWEEP_US.get() + REMAP_US.get(), 0);
    }

    #[test]
    fn readback_hash_whole_only_when_on_and_covering() {
        assert!(whole_for(true, &[(0, 64)], 64));
        assert!(!whole_for(false, &[(0, 64)], 64), "off: never whole, the title re-read stays");
        assert!(!whole_for(true, &[(0, 32)], 64), "a part: re-read");
        assert!(!whole_for(true, &[(0, 32), (40, 64)], 64), "a gap: re-read");
        assert!(!whole_for(true, &[(8, 64)], 64));
        assert!(!whole_for(true, &[], 0));
    }

    #[test]
    fn readback_hash_off_on_other_cards() {
        use super::super::test_card;
        // Unset in tests: off on any card; never whole, nothing counted, no line.
        for amd in [false, true] {
            test_card(amd, || {
                assert!(!READBACK_HASH.on());
                assert!(!readback_whole(&[(0, 64)], 64));
                readback_landed(64, true, true);
                note_readback_hash(60.0);
            });
        }
        assert_eq!(RB_LANDINGS.get() + RB_WHOLE.get() + RB_SKIPPED.get(), 0);
        assert_eq!(RB_LARGEST.load(std::sync::atomic::Ordering::Relaxed), 0);
    }

    #[test]
    fn probe_early_stop_off_on_other_cards() {
        use super::super::test_card;
        // Unset in tests: off on any card (no chunk hash kept or compared); no clock, no line.
        for amd in [false, true] {
            test_card(amd, || {
                assert!(!PROBE_EARLY_STOP.on());
                assert!(probe_clock().is_none());
                probe_done(None, false, 99, true);
                note_probe_early_stop(60.0);
            });
        }
        assert_eq!(PROBE_MISSES.get() + PROBE_MISS_BYTES.get() + PROBE_STOPPED.get() + PROBE_US.get(), 0);
    }
}
