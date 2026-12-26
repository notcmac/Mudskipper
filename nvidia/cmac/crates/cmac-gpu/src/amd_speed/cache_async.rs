//! The AMD speed plan's `cache-async` lane (`research/speed-plan/exec/lanes.md` section 4, row 12):
//! its black-box codes 742-749 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! Codes used so far:
//! - 742 `amd.catalog_save` (sc-barriers-16): one shader-catalog append. aux 1 = the unlocked
//!   save (`CMAC_AMD_SAVE_UNLOCKED`), 0 = today's save timed under `CMAC_AMD_W0_COUNTERS`;
//!   words: shaders written, µs the container locks were held, µs of the file's `sync_data`
//!   (0 on the locked save: it runs inside the held time), bytes written.
//! - 743 `amd.cache_nosync` (sc-barriers-20): the shader cache writes entries without a flush
//!   (`CMAC_AMD_CACHE_NOSYNC`), each with a checksum mark a later process checks. aux 0 = turned
//!   on (at the host), 1 = every 256 writes, 2 = a check failed; words: entries written without
//!   a flush, marked entries found whole, marked entries found damaged (made again), 0.
//! - 744 `amd.blob_queue` (sc-barriers-19): the pipeline blob writer's counts, under
//!   `CMAC_AMD_W0_COUNTERS`. aux 0 = a save of the lists, 1 = the engine's end, 2 = a preparation
//!   pass's end, 3 = the diagnostics report; words: entries queued, written, left, most at once.
//!   Its runner half (`CMAC_AMD_BENCH_DRAIN`, Play's passes before the Benchmark flights) is the
//!   launcher's (`apps/mudskipper/src/launcher/cmac/bench_drain.rs`).

use std::time::{Duration, Instant};

use super::{Switch, w0};

/// sc-barriers-20: the shader cache (`cmac_pipeline::Cache`) publishes a translated entry
/// without `sync_all`, and checks a checksum mark beside it in a later process
/// (`Cache::set_unsynced`). The plan's proposed name `CMAC_CACHE_NOSYNC`, with the plan's prefix.
pub const CACHE_NOSYNC: &str = "CMAC_AMD_CACHE_NOSYNC";

/// `amd.cache_nosync` (sc-barriers-20).
pub const CACHE_NOSYNC_CODE: u16 = 743;

static NOSYNC: Switch = Switch::new(CACHE_NOSYNC);

/// sc-barriers-20, at the host's making (`host.rs`, beside `set_host_amd`): turns the shader
/// cache's unflushed writes on, on an AMD card with `CMAC_AMD_CACHE_NOSYNC` set. Otherwise
/// nothing at all: the cache keeps today's flush before every publish and writes no mark.
pub fn on_host(is_amd: bool) {
    if !nosync_for(NOSYNC.asked(), is_amd) {
        return;
    }
    cmac_pipeline::Cache::set_unsynced(report_nosync);
    note_nosync(NoSync::Started, cmac_pipeline::Cache::unsynced_counts());
}

/// Whether the shader cache writes without a flush: asked and an AMD card. Pure.
pub(crate) const fn nosync_for(asked: bool, amd: bool) -> bool {
    super::on_for(asked, amd)
}

/// Why `amd.cache_nosync` is recorded (its aux).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoSync {
    Started = 0,
    Counts = 1,
    Failed = 2,
}

/// The cache's report (every 256 writes, and on each failed check): a failed check where the fail
/// count grew since the last report.
fn report_nosync(counts: cmac_pipeline::Unsynced) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LAST_FAILS: AtomicU64 = AtomicU64::new(0);
    let before = LAST_FAILS.swap(counts.fails, Ordering::Relaxed);
    note_nosync(nosync_why(before, counts.fails), counts);
}

/// A failed check where the fail count grew, else the periodic counts. Pure.
pub(crate) const fn nosync_why(fails_before: u64, fails: u64) -> NoSync {
    if fails > fails_before { NoSync::Failed } else { NoSync::Counts }
}

/// The event's aux and words.
pub(crate) fn nosync_words(why: NoSync, c: cmac_pipeline::Unsynced) -> (u16, [u64; 4]) {
    (why as u16, [c.writes, c.verified, c.fails, 0])
}

/// The log line the plan row names.
pub(crate) fn nosync_line(c: cmac_pipeline::Unsynced) -> String {
    format!(
        "shader cache: writes {}, checksum fails {} (whole {}, no flush: {CACHE_NOSYNC})",
        c.writes, c.fails, c.verified
    )
}

fn note_nosync(why: NoSync, counts: cmac_pipeline::Unsynced) {
    let (aux, p) = nosync_words(why, counts);
    super::event(CACHE_NOSYNC_CODE, aux, p);
    tracing::info!("{}", nosync_line(counts));
}

/// sc-barriers-16: the shader catalog's append (`pipeline::created::append_shaders`) holds each
/// shader's container lock only to copy its bytes, not over the write and the `sync_data`.
pub const SAVE_UNLOCKED: &str = "CMAC_AMD_SAVE_UNLOCKED";

/// `amd.catalog_save` (sc-barriers-16).
pub const CATALOG_SAVE: u16 = 742;

static UNLOCKED: Switch = Switch::new(SAVE_UNLOCKED);

/// Whether the shader catalog's append runs without the container locks (sc-barriers-16): AMD
/// card and `CMAC_AMD_SAVE_UNLOCKED` set. Off by default and on every other card.
pub fn save_unlocked() -> bool {
    UNLOCKED.on()
}

/// For today's (locked) append: a start time only with the W0 counters on (AMD), else nothing.
pub fn locked_timer() -> Option<Instant> {
    w0::on().then(Instant::now)
}

/// Today's (locked) append ended: with [`locked_timer`]'s start, records how long the locks were
/// held (the whole write and sync). Nothing without a start.
pub fn note_locked(since: Option<Instant>, shaders: usize, bytes: u64) {
    if let Some(since) = since {
        note(Save { unlocked: false, shaders, held: since.elapsed(), sync: Duration::ZERO, bytes });
    }
}

/// The unlocked append ended (only called with [`save_unlocked`] on).
pub fn note_unlocked(shaders: usize, held: Duration, sync: Duration, bytes: u64) {
    note(Save { unlocked: true, shaders, held, sync, bytes });
}

/// One catalog append's figures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Save {
    pub unlocked: bool,
    pub shaders: usize,
    pub held: Duration,
    pub sync: Duration,
    pub bytes: u64,
}

impl Save {
    /// The black-box event's aux and words.
    pub(crate) fn words(&self) -> (u16, [u64; 4]) {
        let us = |d: Duration| u64::try_from(d.as_micros()).unwrap_or(u64::MAX);
        (u16::from(self.unlocked), [self.shaders as u64, us(self.held), us(self.sync), self.bytes])
    }

    /// The log line the plan row names.
    pub(crate) fn line(&self) -> String {
        let (_, [n, held, sync, bytes]) = self.words();
        if self.unlocked {
            format!("catalog save: shaders {n}, locks held {held} µs, sync {sync} µs, bytes {bytes}")
        } else {
            format!("catalog save (locked): shaders {n}, locks held {held} µs (write and sync inside), bytes {bytes}")
        }
    }
}

fn note(save: Save) {
    let (aux, p) = save.words();
    super::event(CATALOG_SAVE, aux, p);
    tracing::info!("{}", save.line());
}

/// `amd.blob_queue` (sc-barriers-19): the pipeline blob writer's queue (`pipeline::blobs`).
pub const BLOB_QUEUE_CODE: u16 = 744;

/// Where the blob writer's counts were taken (the event's aux).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlobAt {
    /// A save of the lists (at most every 20 s while entries are written): on an end by force,
    /// the last of these is what the black box has.
    Save = 0,
    /// The engine's own end (`blobs::end`, after its 2 s wait).
    End = 1,
    /// The end of a preparation pass (`blobs::finish_preload`, acknowledged by the writer).
    Preparation = 2,
    /// The diagnostics report.
    Report = 3,
}

/// The blob writer's counts since the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BlobQueue {
    /// Entries given to the writer.
    pub queued: u64,
    /// Entries it wrote.
    pub written: u64,
    /// Entries given and not written yet.
    pub left: u64,
    /// The most not written at once.
    pub peak: u64,
}

/// sc-barriers-19: records the blob writer's counts `at` (event 744 and its line), with the W0
/// counters on (an AMD card and `CMAC_AMD_W0_COUNTERS`). Otherwise nothing: `counts` is not
/// even called, so the writer's path is today's.
pub fn note_blob_queue(at: BlobAt, counts: impl FnOnce() -> BlobQueue) {
    if !w0::on() {
        return;
    }
    let q = counts();
    let (aux, p) = blob_words(at, q);
    super::event(BLOB_QUEUE_CODE, aux, p);
    tracing::info!("{}", blob_line(at, q));
}

/// The event's aux and words: queued, written, left, peak.
pub(crate) const fn blob_words(at: BlobAt, q: BlobQueue) -> (u16, [u64; 4]) {
    (at as u16, [q.queued, q.written, q.left, q.peak])
}

/// The log line the plan row names.
pub(crate) fn blob_line(at: BlobAt, q: BlobQueue) -> String {
    let when = match at {
        BlobAt::End => "left at end",
        BlobAt::Preparation => "left at the preparation's end",
        BlobAt::Save | BlobAt::Report => "left now",
    };
    format!("blob writer: queued {}, written {}, {when} {} (most at once {})", q.queued, q.written, q.left, q.peak)
}

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none yet.
pub fn card_rows(_frames: f64, _rows: &mut Vec<super::CardRow>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_unlocked_is_off_on_other_cards_and_unset() {
        // Another card: off whatever is asked.
        assert!(!super::super::test_card(false, save_unlocked));
        assert!(!super::super::on_for(true, false));
        // Unset (the tests do not set it): off on AMD too.
        if std::env::var_os(SAVE_UNLOCKED).is_none() {
            assert!(!super::super::test_card(true, save_unlocked));
        }
    }

    #[test]
    fn locked_timer_is_none_without_w0() {
        if std::env::var_os(w0::SWITCH).is_none() {
            assert!(locked_timer().is_none());
            // Nothing recorded, nothing logged.
            note_locked(None, 3, 30);
        }
    }

    #[test]
    fn cache_nosync_is_off_on_other_cards_and_unset() {
        // Another card: off whatever is asked, and the host's call leaves the cache as it is.
        assert!(!nosync_for(true, false));
        assert!(!nosync_for(false, true));
        assert!(nosync_for(true, true));
        if std::env::var_os(CACHE_NOSYNC).is_none() {
            on_host(false);
            on_host(true);
            assert!(!cmac_pipeline::Cache::unsynced(), "unset: today's flushed writes, no mark");
            assert_eq!(cmac_pipeline::Cache::unsynced_counts(), cmac_pipeline::Unsynced::default());
        }
    }

    #[test]
    fn cache_nosync_words_and_line() {
        let c = cmac_pipeline::Unsynced { writes: 512, verified: 30, fails: 2 };
        assert_eq!(nosync_words(NoSync::Counts, c), (1, [512, 30, 2, 0]));
        assert_eq!(nosync_words(NoSync::Started, c).0, 0);
        assert_eq!(nosync_words(NoSync::Failed, c).0, 2);
        assert_eq!(nosync_line(c), "shader cache: writes 512, checksum fails 2 (whole 30, no flush: CMAC_AMD_CACHE_NOSYNC)");
        assert_eq!(nosync_why(1, 2), NoSync::Failed);
        assert_eq!(nosync_why(2, 2), NoSync::Counts);
        assert!(super::super::plan_code(CACHE_NOSYNC_CODE));
    }

    #[test]
    fn blob_queue_is_nothing_without_w0() {
        // Off (another card, or the counters unset): the counts are never read, nothing recorded.
        if std::env::var_os(w0::SWITCH).is_none() {
            let mut read = false;
            note_blob_queue(BlobAt::End, || {
                read = true;
                BlobQueue::default()
            });
            assert!(!read, "off: the writer's counts are not even read");
        }
        assert!(!super::super::on_for(true, false));
    }

    #[test]
    fn blob_queue_words_and_line() {
        let q = BlobQueue { queued: 900, written: 850, left: 50, peak: 400 };
        assert_eq!(blob_words(BlobAt::End, q), (1, [900, 850, 50, 400]));
        assert_eq!(blob_words(BlobAt::Save, q).0, 0);
        assert_eq!(blob_words(BlobAt::Preparation, q).0, 2);
        assert_eq!(blob_words(BlobAt::Report, q).0, 3);
        assert_eq!(blob_line(BlobAt::End, q), "blob writer: queued 900, written 850, left at end 50 (most at once 400)");
        assert!(blob_line(BlobAt::Save, q).contains("left now 50"));
        assert!(super::super::plan_code(BLOB_QUEUE_CODE));
    }

    #[test]
    fn save_words_and_line() {
        let s = Save {
            unlocked: true,
            shaders: 4,
            held: Duration::from_micros(12),
            sync: Duration::from_micros(3400),
            bytes: 9000,
        };
        assert_eq!(s.words(), (1, [4, 12, 3400, 9000]));
        assert_eq!(s.line(), "catalog save: shaders 4, locks held 12 µs, sync 3400 µs, bytes 9000");
        let l = Save { unlocked: false, sync: Duration::ZERO, ..s };
        assert_eq!(l.words().0, 0);
        assert!(l.line().starts_with("catalog save (locked): shaders 4, locks held 12 µs"));
    }
}
