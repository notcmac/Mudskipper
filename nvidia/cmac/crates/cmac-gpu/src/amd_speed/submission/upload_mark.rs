//! sc-barriers-04 (F0044; speed plan section 3, 2026-12-26): the copy queue's wait for the upload
//! mark (`host::prelude`, `UploadMark`), counted, and scoped to the buffers it guards on AMD by
//! one switch, `CMAC_AMD_UPLOAD_MARK_SCOPED`.
//!
//! Today [read in code, `host/prelude.rs`]: with `CMAC_PRELUDE_UPLOADS` (Plain by default, on
//! every card), small uploads go on the graphics queue in a submission's own call, and the
//! graphics fence value behind them is the mark. Before the next drain goes to the copy queue,
//! which runs beside the graphics queue, `Host::copies_behind_uploads` tells the copy queue to
//! wait for the last mark, whatever that drain writes. What the mark guards is write-after-write:
//! a buffer the graphics queue wrote ahead of a submission, written again by the copy queue. The
//! copy queue's sources are upload memory and the zeros, which no upload writes, and the copy
//! queue never waited for the graphics queue's reads before the preludes came (with
//! `CMAC_PRELUDE_UPLOADS=0` there is no such wait at all), so no read is guarded by it.
//!
//! Switch on (an AMD card, vendor 0x1002, and `Mode::Plain` only; `all` keeps the full wait):
//! `record_ahead` keeps the destinations it wrote since the last mark, `marked` files them under
//! the mark's value, and the copy queue waits only for the newest mark one of whose buffers the
//! drain writes or reads (reads too, to be safe beyond today's sources). A drain that touches
//! none of them waits for nothing. The fed heap's uploads match every fed heap copy (buffers
//! placed over its heap alias it). Where the tracked marks do not reach the last mark sent, the
//! full wait is kept.
//!
//! Off, and on every other card: the wait is placed exactly as before, for every drain
//! ([`choose`] with `scoped` false; the test `off_and_on_nvidia_the_wait_is_kept_for_every_copy`).
//!
//! Counted with [`w0::on`] (`CMAC_AMD_W0_COUNTERS` on an AMD card) or the switch on. Each window
//! (`host::copylane::window`): black-box event 858 `amd.upload_mark` ([`payload`]) and the log
//! line "upload mark waits: placed P, reached R, scoped-skipped S a frame ..." ([`text`]).

use super::super::w0::{self, Counter};
use std::sync::Mutex;

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_UPLOAD_MARK_SCOPED";

/// The lane's black-box code for the window (`amd.upload_mark`).
pub const CODE: u16 = 858;

static SCOPED: super::super::Switch = super::super::Switch::new(SWITCH);

/// Whether the switch is on (set, and an AMD card).
#[inline]
pub fn on() -> bool {
    SCOPED.on()
}

/// Whether the counts are kept: the counters, or the switch on (both AMD only).
#[inline]
fn counting() -> bool {
    w0::on() || on()
}

/// A copy of a drain as the scope sees it: destination, source (raw pointers) and whether it is
/// a fed heap copy.
pub type Touch = (usize, usize, bool);

/// The buffers written ahead of the submissions under one mark.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    /// The graphics fence value of the mark (0 while pending).
    pub value: u64,
    /// The destinations, sorted, once each.
    pub buffers: Vec<usize>,
    /// A fed heap upload is among them.
    pub heap: bool,
    /// Uploads were held whose buffers were not told (`hold_uploads` with no [`recorded`] ahead of
    /// it, the heap scatter): the mark guards every buffer.
    pub all: bool,
}

impl Entry {
    fn touches(&self, drain: &[Touch]) -> bool {
        drain.iter().any(|&(to, from, heap)| {
            self.all || (heap && self.heap) || self.buffers.binary_search(&to).is_ok() || self.buffers.binary_search(&from).is_ok()
        })
    }
}

/// The scope's state: the marks not yet waited for (oldest first) and the buffers since the last.
#[derive(Default)]
struct State {
    marks: Vec<Entry>,
    pending: Entry,
    /// [`recorded`] was called since the last [`held`].
    told: bool,
}

static STATE: Mutex<State> = Mutex::new(State { marks: Vec::new(), pending: Entry { value: 0, buffers: Vec::new(), heap: false, all: false }, told: false });

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the copy queue does for a drain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// As before: wait for the last mark sent (unless reached).
    Full,
    /// Wait for this older mark only (unless reached).
    Upto(u64),
    /// No tracked mark guards a buffer of the drain: no wait.
    Skip,
}

/// The choice for a drain, pure. `scoped`: the switch on and Plain mode; `sent`: the last mark
/// sent; `done`: the graphics fence's completed value; `marks`: the tracked marks not waited for.
pub fn choose(scoped: bool, sent: u64, done: u64, marks: &[Entry], drain: &[Touch]) -> Choice {
    if !scoped || done >= sent {
        return Choice::Full;
    }
    // (Every mark above `done` must be tracked, else the full wait.)
    if marks.last().is_none_or(|m| m.value != sent) {
        return Choice::Full;
    }
    match marks.iter().rev().find(|m| m.value > done && m.touches(drain)) {
        Some(m) if m.value == sent => Choice::Full,
        Some(m) => Choice::Upto(m.value),
        None => Choice::Skip,
    }
}

/// `record_ahead`: the destinations written ahead of a submission (switch on only).
pub fn recorded(buffers: impl IntoIterator<Item = (usize, bool)>) {
    let mut s = state();
    s.told = true;
    for (to, heap) in buffers {
        if let Err(at) = s.pending.buffers.binary_search(&to) {
            s.pending.buffers.insert(at, to);
        }
        s.pending.heap |= heap;
    }
}

/// `Host::hold_uploads` (switch on only): an upload list is held for the call. One whose buffers
/// [`recorded`] did not tell first makes the next mark guard every buffer.
pub fn held() {
    let mut s = state();
    if !std::mem::take(&mut s.told) {
        s.pending.all = true;
    }
}

/// `prelude::marked`: the uploads since the last mark are behind `value`. Counted; filed only
/// with the switch on.
pub fn marked(value: u64) {
    MARKS.add_if(counting(), 1);
    if !on() {
        return;
    }
    let mut s = state();
    let mut entry = std::mem::take(&mut s.pending);
    entry.value = value;
    TRACKED.add_if(counting(), entry.buffers.len() as u64);
    match s.marks.last_mut() {
        // (`UploadMark::sent` keeps the highest: an older value joins the newest mark.)
        Some(last) if last.value >= value => {
            for to in entry.buffers {
                if let Err(at) = last.buffers.binary_search(&to) {
                    last.buffers.insert(at, to);
                }
            }
            last.heap |= entry.heap;
            last.all |= entry.all;
        }
        _ => s.marks.push(entry),
    }
    let n = s.marks.len() as u64;
    MOST.fetch_max(n, std::sync::atomic::Ordering::Relaxed);
}

/// The scoped choice for `drain` (switch on, Plain mode), the marks reached by `done` dropped.
pub fn decide(sent: u64, done: u64, drain: &[Touch]) -> Choice {
    let mut s = state();
    s.marks.retain(|m| m.value > done);
    choose(true, sent, done, &s.marks, drain)
}

/// The copy queue is behind `value` now: the marks up to it are dropped.
pub fn waited(value: u64) {
    if on() {
        state().marks.retain(|m| m.value > value);
    }
}

/// How a drain's wait went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// A `Wait` on the copy queue was placed.
    Placed,
    /// The graphics queue had reached the mark: no wait.
    Reached,
    /// The scope found no guarded buffer: no wait.
    Skipped,
}

/// Counts a drain's outcome; `older`: the scope waited for an older mark than the last.
pub fn count(outcome: Outcome, older: bool) {
    let on = counting();
    match outcome {
        Outcome::Placed => PLACED.add_if(on, 1),
        Outcome::Reached => REACHED.add_if(on, 1),
        Outcome::Skipped => SKIPPED.add_if(on, 1),
    }
    OLDER.add_if(on && older, 1);
}

static PLACED: Counter = Counter::new();
static REACHED: Counter = Counter::new();
static SKIPPED: Counter = Counter::new();
static OLDER: Counter = Counter::new();
static MARKS: Counter = Counter::new();
static TRACKED: Counter = Counter::new();
static MOST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Event 858's words, ×10 a frame in 16 bits each:
/// p0 = placed | reached <<16 | scoped-skipped <<32 | scoped waits for an older mark <<48;
/// p1 = marks sent | buffers tracked under marks <<16 (switch on); p2 = most marks outstanding
/// (raw); p3 = 1 switch on, 0 off. `aux`: the window's frames.
pub fn payload(c: [u64; 6], most: u64, frames: f64, on: bool) -> [u64; 4] {
    let frames = frames.max(1.0);
    let x10 = |n: u64| ((n as f64 / frames * 10.0).round() as u64).min(0xFFFF);
    [
        x10(c[0]) | x10(c[1]) << 16 | x10(c[2]) << 32 | x10(c[3]) << 48,
        x10(c[4]) | x10(c[5]) << 16,
        most,
        u64::from(on),
    ]
}

/// The window's log line.
pub fn text(c: [u64; 6], most: u64, frames: f64, on: bool) -> String {
    let frames = frames.max(1.0);
    let a = |n: u64| n as f64 / frames;
    format!(
        "upload mark waits: placed {:.1}, reached {:.1}, scoped-skipped {:.1} a frame ({:.1} for an older mark); \
         marks {:.1} a frame, {:.1} buffers tracked, most {most} outstanding; {SWITCH} {} (sc-barriers-04)",
        a(c[0]),
        a(c[1]),
        a(c[2]),
        a(c[3]),
        a(c[4]),
        a(c[5]),
        if on { "on" } else { "off" },
    )
}

/// `host::copylane::window`, each window: the event and the line, then the counts start again.
/// Nothing unless [`w0::on`] or the switch, or when nothing was counted.
pub fn window(frames: f64) {
    if !counting() {
        return;
    }
    let c = [PLACED.take(), REACHED.take(), SKIPPED.take(), OLDER.take(), MARKS.take(), TRACKED.take()];
    let most = MOST.swap(0, std::sync::atomic::Ordering::Relaxed);
    if c.iter().all(|&n| n == 0) {
        return;
    }
    let on = on();
    let aux = frames.max(1.0).min(f64::from(mudskipper_blackbox::AUX_FRAMES)) as u16;
    super::super::event(CODE, aux, payload(c, most, frames, on));
    tracing::info!("{}", text(c, most, frames, on));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(value: u64, buffers: &[usize], heap: bool) -> Entry {
        Entry { value, buffers: buffers.iter().copied().collect(), heap, all: false }
    }

    /// NVIDIA (any card but 0x1002) and the switch off: the Plain path's wait is placed for every
    /// copy as before, whatever it writes.
    #[test]
    fn off_and_on_nvidia_the_wait_is_kept_for_every_copy() {
        crate::amd_speed::test_card(false, || {
            assert!(!on());
            assert!(!counting());
        });
        assert!(!crate::amd_speed::on_for(true, false));
        let marks = [entry(7, &[1], false), entry(9, &[2], false)];
        for drain in [&[(5, 100, false)][..], &[(1, 100, false)], &[(2, 100, true)], &[]] {
            assert_eq!(choose(false, 9, 0, &marks, drain), Choice::Full, "{drain:?}");
            assert_eq!(choose(false, 9, 0, &[], drain), Choice::Full, "{drain:?}");
        }
    }

    #[test]
    fn on_the_copy_queue_waits_only_for_a_mark_that_guards_its_buffers() {
        let marks = [entry(7, &[1, 4], false), entry(9, &[2], true)];
        // Disjoint: no wait.
        assert_eq!(choose(true, 9, 0, &marks, &[(5, 100, false)]), Choice::Skip);
        // The older mark's buffer, as destination or source.
        assert_eq!(choose(true, 9, 0, &marks, &[(4, 100, false)]), Choice::Upto(7));
        assert_eq!(choose(true, 9, 0, &marks, &[(5, 1, false)]), Choice::Upto(7));
        // The last mark's buffer, or any fed heap copy against a heap mark: the full wait.
        assert_eq!(choose(true, 9, 0, &marks, &[(4, 100, false), (2, 100, false)]), Choice::Full);
        assert_eq!(choose(true, 9, 0, &marks, &[(6, 100, true)]), Choice::Full);
        // A reached mark guards nothing.
        assert_eq!(choose(true, 9, 7, &marks, &[(4, 100, false)]), Choice::Skip);
        // All reached: as before (no wait is placed there either).
        assert_eq!(choose(true, 9, 9, &marks, &[(5, 100, false)]), Choice::Full);
        // An untracked last mark: the full wait.
        assert_eq!(choose(true, 11, 0, &marks, &[(5, 100, false)]), Choice::Full);
        assert_eq!(choose(true, 9, 0, &[], &[(5, 100, false)]), Choice::Full);
        // A hold whose buffers were not told (the heap scatter) guards every buffer.
        let untold = [Entry { all: true, ..entry(7, &[], false) }, entry(9, &[2], false)];
        assert_eq!(choose(true, 9, 0, &untold, &[(5, 100, false)]), Choice::Upto(7));
    }

    #[test]
    fn the_window_reads_a_frame() {
        let c = [300, 600, 900, 30, 300, 1200];
        let p = payload(c, 3, 300.0, true);
        assert_eq!(p, [10 | 20 << 16 | 30 << 32 | 1 << 48, 10 | 40 << 16, 3, 1]);
        assert_eq!(payload([0; 6], 0, 0.0, false), [0, 0, 0, 0]);
        let line = text(c, 3, 300.0, false);
        assert!(line.starts_with("upload mark waits: placed 1.0, reached 2.0, scoped-skipped 3.0 a frame"), "{line}");
        assert!(line.contains("CMAC_AMD_UPLOAD_MARK_SCOPED off"), "{line}");
    }
}
