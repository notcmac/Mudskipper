//! The line's overlap with the title (the fps plan's phases 1.1 and 2.1,
//! 2026-12-14).
//!
//! - `MUD_PRESENT_EARLY` (`auto` by default, `0` or `off` turns it off;
//!   on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good)): the title's present returns a little before its frame is sent
//!   ([`super::Lane::wait_presents_early`]).
//!   New: `auto` sizes how early to the title's lead-in ([`budget_now`]):
//!   since 2026-12-14 (round 2) the time from its release at a present until
//!   our line, having stood at nothing, is given its next work ([`LeadIn`];
//!   its first submission comes at once and is a small one), and `MUD_AB`
//!   can flip it while the title runs. In the heavy traffic of the
//!   drives of 2026-12-13 (recordings 184827 and 200246) the line stood 5.4
//!   ms a frame at nothing between a present and the title's first
//!   submission of the next frame, while the title stood 12-14 ms at its
//!   present: the frame was the lead-in, plus the line's 20.4 ms, plus its
//!   waits and its present. Each frame's line of the F2 recording says how
//!   long before its sending the title was let go, when its first
//!   submission came and when its lead-in ended ([`frame_text`]).
//! - `MUD_UNFOLD_EARLY` (on by default, `0` or `off` turns it off;
//!   A/B-able; on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good)): a translated
//!   submission's parts (`super::jobs_of`, its lists' host sides taken,
//!   `crate::list::detach`) are made by the translating thread that ends its
//!   last list ([`Unfolded`]), not by the line at its turn: 1.3-1.45 ms of
//!   the line's thread a frame in those drives. What the line does with the
//!   parts, and in what order, is unchanged: they wait in the submission's
//!   entry for its turn.
//!
//! The console's flip rule (R1) and an early present: after its flip wait
//! for frame F-2 or F-3 the title takes that frame's per-frame blocks for
//! the next one, in place, and our card reads them in place. A title let go
//! early begins its next frame sooner, so the guard ([`super::Work::early_safe`])
//! lets it go early only once our card has run the present of the frame
//! before the one being sent (with `MUD_FLIP_ON_CARD` or this switch armed
//! the presents' card values are noted, `crate::frame::flip::card_ran`);
//! without that note the release is counted as not checked. The title is
//! never let go early while an earlier frame of its is still in the line.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

/// How early the title may be let go at its present.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Budget {
    /// At most this many microseconds of the line's work left before the
    /// present.
    Fixed(u64),
    /// Sized to the title's lead-in ([`auto_budget`]).
    Auto,
}

/// The least and the most `auto` asks for (microseconds). (2026-12-14, round
/// 2: up to 8 ms, the most a number may ask. The guard lets the title go
/// early only once our card has run the present of the frame before the one
/// being sent, so how early does not touch the flip rule; the releases it
/// holds are counted. In the drive of 2026-12-14 00:28 the line stood 6.6-7.6
/// ms a frame at nothing in heavy traffic.)
pub(super) const AUTO_LEAST_US: u64 = 2_000;
pub(super) const AUTO_MOST_US: u64 = 8_000;

/// `MUD_PRESENT_EARLY`'s text: unset, empty, `auto` or `on`,
/// [`Budget::Auto`] (`auto` on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good));
/// `1`, 2 ms; another number, that many ms (at most 8); `0`, `off`, a
/// number at or below 0 or any other word: off.
pub(super) fn budget_of(value: Option<&str>) -> Option<Budget> {
    let value = value.map_or("", str::trim);
    if value.is_empty() || value.eq_ignore_ascii_case("auto") || value.eq_ignore_ascii_case("on") {
        return Some(Budget::Auto);
    }
    if value == "1" {
        return Some(Budget::Fixed(2_000));
    }
    let ms: f64 = value.parse().ok()?;
    if ms.is_nan() || ms <= 0.0 {
        return None;
    }
    Some(Budget::Fixed((ms.min(8.0) * 1000.0) as u64))
}

/// What the run asked: the budget the variable names, and the switch's bit
/// in `MUD_AB` (its on phases use the variable's budget, `auto` where it
/// names none).
struct Asked {
    budget: Option<Budget>,
    bit: Option<u32>,
}

fn asked() -> &'static Asked {
    static ASKED: OnceLock<Asked> = OnceLock::new();
    ASKED.get_or_init(|| {
        let asked = Asked {
            budget: budget_of(std::env::var("MUD_PRESENT_EARLY").ok().as_deref()),
            bit: crate::ab::bit("MUD_PRESENT_EARLY"),
        };
        if asked.budget.is_some() || asked.bit.is_some() {
            tracing::info!(
                budget = ?asked.budget,
                ab = asked.bit.is_some(),
                "the title's present returns once its frame is nearly sent (MUD_PRESENT_EARLY; auto: sized to the title's lead-in, the time our line stands at nothing after the title's release until its next work comes, {}-{} ms)",
                AUTO_LEAST_US / 1000,
                AUTO_MOST_US / 1000
            );
        }
        asked
    })
}

/// Whether the switch is on or `MUD_AB` may turn it on: the lead-in, the
/// line's present and its submissions are measured. (One load when off.)
pub(super) fn armed() -> bool {
    let a = asked();
    a.budget.is_some() || a.bit.is_some()
}

/// The budget now, in microseconds; `None`: off now.
pub(super) fn budget_now() -> Option<u64> {
    let a = asked();
    let budget = match a.bit {
        Some(bit) if crate::ab::on(bit) => a.budget.unwrap_or(Budget::Auto),
        Some(_) => return None,
        None => a.budget?,
    };
    Some(match budget {
        Budget::Fixed(us) => us,
        Budget::Auto => auto_budget(LEAD_US.load(Relaxed), PRESENT_US.load(Relaxed)),
    })
}

/// Whether the budget now is `auto`'s.
fn auto_now() -> bool {
    let a = asked();
    a.budget.unwrap_or(Budget::Auto) == Budget::Auto
}

/// `auto`: the line's work left before the present when the title is let
/// go, so that the line's last work and its present (`present_us`) end about
/// when the title's next work comes (`lead_us` after its release), within
/// [`AUTO_LEAST_US`] and [`AUTO_MOST_US`]; the least before the lead-in is
/// known.
pub(super) fn auto_budget(lead_us: u64, present_us: u64) -> u64 {
    if lead_us == 0 {
        return AUTO_LEAST_US;
    }
    lead_us.saturating_sub(present_us).clamp(AUTO_LEAST_US, AUTO_MOST_US)
}

/// The title's lead-in lately ([`LeadIn`]; microseconds, an average of 1/16
/// weight a sample; 0: none yet), what the line's present took, and (for the
/// frame-rate line only) the time from a release to the title's first
/// submission, whatever it was: what round 1 took for the lead-in.
static LEAD_US: AtomicU64 = AtomicU64::new(0);
static PRESENT_US: AtomicU64 = AtomicU64::new(0);
static FIRST_US: AtomicU64 = AtomicU64::new(0);

/// The longest lead-in taken into [`LEAD_US`]: one of a load screen or a
/// hitch says nothing of the next frame.
const LEAD_MOST_US: u64 = 30_000;

/// `cell`'s average moved by `sample` at 1/16 weight (the first sample as it
/// is).
pub(super) fn average(cell: &AtomicU64, sample: u64) {
    let old = cell.load(Relaxed);
    let new = if old == 0 { sample } else { (old * 15 + sample) / 16 };
    cell.store(new.max(1), Relaxed);
}

/// The first ask of the time (the epoch of [`now_us`] and [`us_at`]).
fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

/// Microseconds since the first ask (never 0).
fn now_us() -> u64 {
    us_at(Instant::now())
}

/// `at` in microseconds since the first ask (never 0; one before it, 1).
fn us_at(at: Instant) -> u64 {
    (at.saturating_duration_since(epoch()).as_micros() as u64).max(1)
}

/// When the title was last let go at a present ([`now_us`]; 0: its next
/// submission came since), for its first submission after it ([`FIRST_US`]).
static RELEASED_AT: AtomicU64 = AtomicU64::new(0);

/// Per frame of the recording (taken by [`frame_text`]): presents let go
/// early and the microseconds from then until each was sent; first
/// submissions after a release and their microseconds; early releases held
/// by the guard; lead-ins the line waited through and their microseconds;
/// lead-ins covered.
static FRAME: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
const F_RELEASED: usize = 0;
const F_BEFORE_SENT: usize = 1;
const F_FIRSTS: usize = 2;
const F_FIRST_US: usize = 3;
const F_HELD: usize = 4;
const F_LEADS: usize = 5;
const F_LEAD_US: usize = 6;
const F_COVERED: usize = 7;

/// Since the last frame-rate line: early releases held by the guard (our
/// card had not run the frame before), let go without the card's word, not
/// tried for an earlier frame still in the line, and presents the title made
/// while the frame it was let go early from was still in the line.
pub(super) static GUARD: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
pub(super) const G_HELD: usize = 0;
pub(super) const G_UNCHECKED: usize = 1;
pub(super) const G_OLDER: usize = 2;
pub(super) const G_OUTRAN: usize = 3;

/// Since the last frame-rate line: lead-ins the line waited through, and
/// those it covered ([`Lead`]).
static LEADS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The guard counted `what` (`G_*`).
pub(super) fn guard(what: usize) {
    GUARD[what].fetch_add(1, Relaxed);
    if what == G_HELD {
        FRAME[F_HELD].fetch_add(1, Relaxed);
    }
    if what == G_OUTRAN {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            tracing::warn!(
                "MUD_PRESENT_EARLY: the title presented again while the frame it was let go early from was still in our line (counted in the frame-rate line)"
            );
        });
    }
}

// ---------------------------------------------------------------------------
// The title's lead-in (2026-12-14, round 2)

/// The least stretch at nothing after a release (microseconds) that is the
/// title's lead-in; a shorter one is a submission that came at once.
const MIN_STAND_US: u64 = 300;

/// The line's work on the next frame's submissions (microseconds) after
/// which a lead-in the line did not wait through was covered.
const WORK_CLOSE_US: u64 = 2_000;

/// How a lead-in ended ([`LeadIn`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lead {
    /// The line stood at nothing after the release and was given the title's
    /// next work this many microseconds after it.
    Waited(u64),
    /// The line never stood at nothing for long before the title's next
    /// work: the lead-in was at most what the line still had of the frame
    /// when the title was let go (microseconds; 0 when it was let go once the
    /// frame was sent), and the line's present.
    Covered(u64),
}

/// The title's lead-in as the line sees it (2026-12-14, round 2).
///
/// Round 1 took it as the time from the title's release at a present to its
/// next submission. In the drive of 2026-12-14 00:28-00:34 that read 0.32 to
/// 0.84 ms lately ("the title's lead-in lately"), and auto stayed at its
/// least, 2 ms, while the line stood 6.6-7.6 ms a frame at nothing in heavy
/// traffic: in 83-94 % of the frames the title's first submission came less
/// than 0.05 ms after its release ("first submission +0.0 ms after release"
/// in the frame's line), a small one ahead of its frame's work, which came
/// ms later. An average of mostly zeros.
///
/// Now the lead-in ends when the line, having stood at nothing for at least
/// [`MIN_STAND_US`] since the release (one stretch, across wakes that
/// brought it nothing to do), is given the title's next work: a submission
/// that comes at once, before the line stood that long, does not end it. If
/// the line works [`WORK_CLOSE_US`] of the next frame's submissions first,
/// or the title presents again, it was covered: the line never waited for
/// the title. Pure: the times are the caller's (microseconds, never 0).
#[derive(Debug, Default)]
pub(super) struct LeadIn {
    /// When the title was let go (0: no lead-in open).
    released: u64,
    /// Let go before its frame was sent, which it is not yet: the line's
    /// work until then is that frame's, not the next one's.
    unsent: bool,
    /// What the line still had of the frame at the release: the budget then
    /// until the frame is sent, then at most the time it took.
    ahead: u64,
    /// The start of the line's stand at nothing now (0: none).
    nothing_from: u64,
    /// The line's work on the next frame's submissions since the release.
    worked: u64,
}

impl LeadIn {
    pub(super) const fn new() -> Self {
        Self { released: 0, unsent: false, ahead: 0, nothing_from: 0, worked: 0 }
    }

    /// The title was let go at `now`, `early` with that budget before its
    /// frame was sent (`None`: once it was sent). A lead-in still open, the
    /// one before, was covered.
    pub(super) fn release(&mut self, now: u64, early: Option<u64>) -> Option<Lead> {
        let before = (self.released != 0).then(|| self.covered());
        self.released = now.max(1);
        self.unsent = early.is_some();
        self.ahead = early.unwrap_or(0);
        self.worked = 0;
        before
    }

    fn covered(&mut self) -> Lead {
        self.released = 0;
        Lead::Covered(self.ahead)
    }

    /// The frame the title was let go early from was sent `before_us` after
    /// its release.
    pub(super) fn sent(&mut self, before_us: u64) {
        if self.released != 0 && self.unsent {
            self.unsent = false;
            self.ahead = self.ahead.min(before_us);
        }
    }

    /// The line worked `us` on a submission.
    pub(super) fn ran(&mut self, us: u64) -> Option<Lead> {
        if self.released == 0 || self.unsent {
            return None;
        }
        self.worked = self.worked.saturating_add(us);
        (self.worked >= WORK_CLOSE_US).then(|| self.covered())
    }

    /// The line stood at nothing from `from` to `to`, and was then given
    /// work (`got_work`) or woken with nothing to do (a fence signalled at
    /// once, a drain): the stand goes on.
    pub(super) fn stood(&mut self, from: u64, to: u64, got_work: bool) -> Option<Lead> {
        let from = if self.nothing_from != 0 { self.nothing_from.min(from) } else { from };
        if !got_work {
            self.nothing_from = from;
            return None;
        }
        self.nothing_from = 0;
        if self.released == 0 || to <= self.released || to - from.max(self.released) < MIN_STAND_US {
            return None;
        }
        let lead = to - self.released;
        self.released = 0;
        Some(Lead::Waited(lead))
    }
}

/// The lead-in now (only while the switch is armed).
static LEAD_IN: Mutex<LeadIn> = Mutex::new(LeadIn::new());

fn lead_in() -> MutexGuard<'static, LeadIn> {
    LEAD_IN.lock().unwrap_or_else(|e| e.into_inner())
}

/// A lead-in ended: counted, and taken into [`LEAD_US`] (one covered as
/// what was left of the frame and the line's present: `auto` keeps the
/// budget it had, or less).
fn took(lead: Option<Lead>) {
    let sample = match lead {
        None => return,
        Some(Lead::Waited(us)) => {
            LEADS[0].fetch_add(1, Relaxed);
            FRAME[F_LEADS].fetch_add(1, Relaxed);
            FRAME[F_LEAD_US].fetch_add(us, Relaxed);
            us
        }
        Some(Lead::Covered(ahead)) => {
            LEADS[1].fetch_add(1, Relaxed);
            FRAME[F_COVERED].fetch_add(1, Relaxed);
            ahead.saturating_add(PRESENT_US.load(Relaxed))
        }
    };
    if sample <= LEAD_MOST_US {
        average(&LEAD_US, sample);
    }
}

/// The title's present returned ([`super::present`]): its lead-in begins;
/// `early`, the budget it was let go early by (`None`: once its frame was
/// sent).
pub(super) fn released(early: Option<u64>) {
    if armed() {
        let now = now_us();
        RELEASED_AT.store(now, Relaxed);
        let ended = lead_in().release(now, early);
        took(ended);
    }
}

/// The title submits ([`super::submit`]): its first submission since its
/// release, whatever it is (for the frame-rate line and the recording; not
/// the lead-in).
pub(super) fn submitted() {
    if !armed() || RELEASED_AT.load(Relaxed) == 0 {
        return;
    }
    let at = RELEASED_AT.swap(0, Relaxed);
    if at == 0 {
        return;
    }
    let first = now_us().saturating_sub(at);
    FRAME[F_FIRSTS].fetch_add(1, Relaxed);
    FRAME[F_FIRST_US].fetch_add(first, Relaxed);
    if first <= LEAD_MOST_US {
        average(&FIRST_US, first);
    }
}

/// The line's thread stood at nothing (its line empty) since `since`, and
/// now has work (`got_work`) or was woken with nothing to do.
pub(super) fn line_stood(since: Instant, got_work: bool) {
    if armed() {
        let ended = lead_in().stood(us_at(since), now_us(), got_work);
        took(ended);
    }
}

/// The line's thread worked `us` on a submission.
pub(super) fn line_ran(us: u64) {
    if armed() {
        let ended = lead_in().ran(us);
        took(ended);
    }
}

/// The line's present took `us` (choosing and sending it).
pub(super) fn present_took(us: u64) {
    average(&PRESENT_US, us);
}

/// A present let go early was sent, `gained_us` after the title was let go.
pub(super) fn sent(gained_us: u64) {
    FRAME[F_RELEASED].fetch_add(1, Relaxed);
    FRAME[F_BEFORE_SENT].fetch_add(gained_us, Relaxed);
    lead_in().sent(gained_us);
}

/// The lead-in, the line's present and the first submission after a release
/// lately, ms (for the frame-rate line).
pub(super) fn estimates_ms() -> (f64, f64, f64) {
    let ms = |a: &AtomicU64| a.load(Relaxed) as f64 / 1000.0;
    (ms(&LEAD_US), ms(&PRESENT_US), ms(&FIRST_US))
}

/// The words of a frame's line of the F2 recording (`crate::overlay::record`)
/// while the switch is armed: the budget now, how long before its sending
/// the title was let go, how long after its release its first submission
/// came, the lead-ins that ended in the frame (the line waited through them
/// until so long after the release, or covered them), early releases the
/// guard held. Taken: the next frame's begin at 0.
pub(super) fn frame_text() -> Option<String> {
    if !armed() {
        return None;
    }
    let f = FRAME.each_ref().map(|a| a.swap(0, Relaxed));
    Some(frame_words(budget_now(), auto_now(), f))
}

/// [`frame_text`]'s words for `budget` (microseconds; `None`: off now) and
/// the frame's counts `f` (as [`FRAME`]).
fn frame_words(budget: Option<u64>, auto: bool, f: [u64; 8]) -> String {
    let mut parts = vec![match budget {
        Some(us) => format!("early {:.1} ms{}", us as f64 / 1000.0, if auto { " (auto)" } else { "" }),
        None => "early off".to_owned(),
    }];
    if f[F_RELEASED] > 0 {
        parts.push(format!("released {:.1} ms before sent", f[F_BEFORE_SENT] as f64 / 1000.0 / f[F_RELEASED] as f64));
    }
    if f[F_FIRSTS] > 0 {
        parts.push(format!("first submission +{:.1} ms after release", f[F_FIRST_US] as f64 / 1000.0 / f[F_FIRSTS] as f64));
    }
    if f[F_LEADS] > 0 {
        parts.push(format!("lead-in +{:.1} ms after release", f[F_LEAD_US] as f64 / 1000.0 / f[F_LEADS] as f64));
    }
    if f[F_COVERED] > 0 {
        parts.push("lead-in covered".to_owned());
    }
    if f[F_HELD] > 0 {
        parts.push("held for the card".to_owned());
    }
    parts.join(" · ")
}

// ---------------------------------------------------------------------------
// MUD_UNFOLD_EARLY

/// Whether a translated submission's parts are made by the thread that ends
/// its translation (`MUD_UNFOLD_EARLY`; on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good);
/// `0` or `off` turns it off; with `MUD_AB` naming it, on and off while
/// the title runs).
pub(super) fn unfold_on() -> bool {
    match unfold_bit() {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// Whether the switch is on or `MUD_AB` may turn it on: submissions get an
/// [`Unfolded`] to be filled. (One load when off.)
pub(super) fn unfold_armed() -> bool {
    !matches!(unfold_bit(), Ok(false))
}

fn unfold_bit() -> &'static Result<bool, u32> {
    static BIT: OnceLock<Result<bool, u32>> = OnceLock::new();
    BIT.get_or_init(|| {
        let bit = match crate::ab::bit("MUD_UNFOLD_EARLY") {
            Some(bit) => Err(bit),
            None => Ok(unfold_wanted(std::env::var("MUD_UNFOLD_EARLY").ok().as_deref())),
        };
        if bit != Ok(false) {
            tracing::info!(
                ab = bit.is_err(),
                "a translated submission's parts are made by the thread that ends its translation, not by our line at its turn (MUD_UNFOLD_EARLY)"
            );
        }
        bit
    })
}

/// `MUD_UNFOLD_EARLY`'s text: on unset, off for `0` or `off`
/// ([`crate::switch::on_unless_off`]; on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good)). Pure.
fn unfold_wanted(value: Option<&str>) -> bool {
    crate::switch::on_unless_off(value)
}

/// Since the last frame-rate line: submissions whose parts were made early,
/// the microseconds that took, those the line took so, those it made itself
/// (it came first), and those not made early by why: a thread not one of
/// the translating ones, `MUD_SUBMIT_PREP` on, `MUD_COMPUTE_QUEUE` on.
pub(super) static UNFOLDS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];
pub(super) const U_MADE: usize = 0;
pub(super) const U_MADE_US: usize = 1;
pub(super) const U_TAKEN: usize = 2;
pub(super) const U_LINE: usize = 3;
pub(super) const U_NOT_TRANSLATOR: usize = 4;
pub(super) const U_PREP: usize = 5;
pub(super) const U_QUEUES: usize = 6;

/// A submission's parts, made ahead of its turn or not.
enum Slot<J> {
    /// Nobody has begun them.
    Open,
    /// A translating thread is making them.
    Making,
    /// Made; the line takes them at the submission's turn.
    Made(Vec<J>),
    /// The line makes them itself (it came first), or took them.
    Line,
}

/// The parts of one submission (`MUD_UNFOLD_EARLY`): made by whoever comes
/// first, the thread that ends the submission's translation
/// ([`Unfolded::make`]) or the line at its turn ([`Unfolded::claim`] then
/// [`Unfolded::take`]); never both, and the line never takes them before
/// the submission's turn, so the order of the line is the title's.
pub(super) struct Unfolded<J> {
    slot: Mutex<Slot<J>>,
    made: Condvar,
}

impl<J> Unfolded<J> {
    pub(super) fn new() -> Self {
        Self { slot: Mutex::new(Slot::Open), made: Condvar::new() }
    }

    fn lock(&self) -> MutexGuard<'_, Slot<J>> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Makes the parts with `make` unless the line came first: whether it
    /// did. (If `make` panics the line makes them; what it took is gone.)
    pub(super) fn make(&self, make: impl FnOnce() -> Vec<J>) -> bool {
        {
            let mut slot = self.lock();
            if !matches!(*slot, Slot::Open) {
                return false;
            }
            *slot = Slot::Making;
        }
        /// Gives the slot to the line if the making does not end.
        struct Unwind<'a, J>(&'a Unfolded<J>, bool);
        impl<J> Drop for Unwind<'_, J> {
            fn drop(&mut self) {
                if !self.1 {
                    *self.0.lock() = Slot::Line;
                    self.0.made.notify_all();
                }
            }
        }
        let mut unwind = Unwind(self, false);
        let parts = make();
        *self.lock() = Slot::Made(parts);
        unwind.1 = true;
        drop(unwind);
        self.made.notify_all();
        true
    }

    /// The line, at the submission's turn and not under its own lock: from
    /// now on nobody else makes the parts. Waits while a thread makes them.
    pub(super) fn claim(&self) {
        let mut slot = self.lock();
        loop {
            match *slot {
                Slot::Open => {
                    *slot = Slot::Line;
                    return;
                }
                Slot::Making => slot = self.made.wait(slot).unwrap_or_else(|e| e.into_inner()),
                Slot::Made(_) | Slot::Line => return,
            }
        }
    }

    /// The parts made early, if they were (after [`Unfolded::claim`]: never
    /// waits); `None`: the line makes them.
    pub(super) fn take(&self) -> Option<Vec<J>> {
        let mut slot = self.lock();
        match std::mem::replace(&mut *slot, Slot::Line) {
            Slot::Made(parts) => Some(parts),
            Slot::Making => {
                // (Not after a claim; as a claim would.)
                *slot = Slot::Making;
                while matches!(*slot, Slot::Making) {
                    slot = self.made.wait(slot).unwrap_or_else(|e| e.into_inner());
                }
                match std::mem::replace(&mut *slot, Slot::Line) {
                    Slot::Made(parts) => Some(parts),
                    _ => None,
                }
            }
            Slot::Open | Slot::Line => None,
        }
    }
}

/// For the frame-rate line: what `MUD_PRESENT_EARLY`'s guard and `auto`
/// and `MUD_UNFOLD_EARLY` did (nothing when neither is armed).
pub(super) fn line(frames: f64) {
    let per = |n: u64| n as f64 / frames.max(1e-9);
    if armed() {
        let g = GUARD.each_ref().map(|a| a.swap(0, Relaxed));
        let (lead, present, first) = estimates_ms();
        let leads = LEADS.each_ref().map(|a| a.swap(0, Relaxed));
        tracing::info!(
            "the title's present let go early (MUD_PRESENT_EARLY {}): the title's lead-in lately {lead:.2} ms (per frame, lead-ins \
             the line stood at nothing through {:.2}, covered {:.2}; its first submission after a release, whatever it was, \
             {first:.2} ms lately), the line's present {present:.2} ms, the budget now {}; per frame, early releases held until our \
             card had run the frame before {:.2}, let go without the card's word (MUD_FLIP_ON_CARD's notes missing) {:.2}, not \
             tried for an earlier frame still in the line {:.2}; presents made while the frame let go early was still in the line \
             {:.2}",
            if budget_now().is_some() { "on" } else { "off" },
            per(leads[0]),
            per(leads[1]),
            budget_now().map_or("off".to_owned(), |us| format!("{:.1} ms", us as f64 / 1000.0)),
            per(g[G_HELD]),
            per(g[G_UNCHECKED]),
            per(g[G_OLDER]),
            per(g[G_OUTRAN]),
        );
    }
    if unfold_armed() {
        let u = UNFOLDS.each_ref().map(|a| a.swap(0, Relaxed));
        tracing::info!(
            "translated submissions unfolded early (MUD_UNFOLD_EARLY {}), per frame: {:.1} by the thread that ended their \
             translation in {:.2} ms, {:.1} of them taken by the line so, {:.1} made by the line at their turn; not made early: on \
             another thread {:.1}, MUD_SUBMIT_PREP on {:.1}, MUD_COMPUTE_QUEUE on {:.1}",
            if unfold_on() { "on" } else { "off" },
            per(u[U_MADE]),
            u[U_MADE_US] as f64 / 1000.0 / frames.max(1e-9),
            per(u[U_TAKEN]),
            per(u[U_LINE]),
            per(u[U_NOT_TRANSLATOR]),
            per(u[U_PREP]),
            per(u[U_QUEUES]),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// `MUD_PRESENT_EARLY`'s text and `auto`'s budget.
    #[test]
    fn present_early_reads_auto_and_sizes_it_to_the_lead_in() {
        assert_eq!(budget_of(Some("0")), None);
        assert_eq!(budget_of(Some("off")), None);
        assert_eq!(budget_of(Some(" OFF ")), None);
        assert_eq!(budget_of(Some("-1")), None);
        assert_eq!(budget_of(Some("1")), Some(Budget::Fixed(2000)), "on: 2 ms");
        assert_eq!(budget_of(Some("3")), Some(Budget::Fixed(3000)));
        assert_eq!(budget_of(Some("1.5")), Some(Budget::Fixed(1500)));
        assert_eq!(budget_of(Some("40")), Some(Budget::Fixed(8000)), "at most 8 ms");
        assert_eq!(budget_of(Some(" auto ")), Some(Budget::Auto));
        assert_eq!(budget_of(Some("AUTO")), Some(Budget::Auto));
        // Nothing measured yet: the least.
        assert_eq!(auto_budget(0, 0), AUTO_LEAST_US);
        // The drives' lead-in, 5.4 ms, less the line's present, 1.9 ms.
        assert_eq!(auto_budget(5_400, 1_900), 3_500);
        // Within the bounds.
        assert_eq!(auto_budget(1_000, 0), AUTO_LEAST_US);
        assert_eq!(auto_budget(3_000, 2_500), AUTO_LEAST_US);
        assert_eq!(auto_budget(22_000, 1_900), AUTO_MOST_US);
        assert_eq!(AUTO_MOST_US, 8_000, "as far as a number may ask");
        assert_eq!(auto_budget(7_600, 200), 7_400, "the heavy traffic of 2026-12-14 00:28");
    }

    /// `MUD_PRESENT_EARLY` and `MUD_UNFOLD_EARLY` on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good):
    /// unset (or empty) `auto` and on; `0` or `off` off.
    #[test]
    fn present_early_and_unfold_early_are_on_by_default() {
        assert_eq!(budget_of(None), Some(Budget::Auto), "unset: auto");
        assert_eq!(budget_of(Some("")), Some(Budget::Auto));
        assert_eq!(budget_of(Some(" on ")), Some(Budget::Auto));
        assert_eq!(budget_of(Some("0")), None);
        assert_eq!(budget_of(Some("off")), None);
        assert!(unfold_wanted(None), "unset: on");
        assert!(unfold_wanted(Some("1")) && unfold_wanted(Some("")));
        assert!(!unfold_wanted(Some("0")) && !unfold_wanted(Some(" off ")));
    }

    /// The lead-in of a frame as the drive of 2026-12-14 00:28 had it, early
    /// release off: the present sent, the title let go, its first submission
    /// (a small one) 30 us later, the line on it 150 us, then at nothing until
    /// the frame's work 5.4 ms after the release. Round 1 read 0.03 ms.
    #[test]
    fn the_lead_in_is_the_lines_stand_at_nothing_not_the_first_submission() {
        let mut l = LeadIn::new();
        // The line stands at nothing from 1_000 (the present sent); the title
        // is let go at 1_020; its small submission at 1_050.
        assert_eq!(l.release(1_020, None), None);
        assert_eq!(l.stood(1_000, 1_050, true), None, "30 us after the release: not the lead-in");
        assert_eq!(l.ran(150), None);
        // At nothing from 1_200 to 6_420: the frame's work came.
        assert_eq!(l.stood(1_200, 6_420, true), Some(Lead::Waited(5_400)));
        // Once only: the stands of the rest of the frame are not it.
        assert_eq!(l.stood(7_000, 9_000, true), None);
        assert_eq!(l.release(30_000, None), None, "nothing open: nothing covered");
    }

    /// Wakes that brought nothing (a fence signalled at once) do not cut the
    /// stand in two.
    #[test]
    fn a_stand_goes_on_across_wakes_with_nothing_to_do() {
        let mut l = LeadIn::new();
        l.release(1_000, None);
        assert_eq!(l.stood(1_000, 1_100, false), None);
        assert_eq!(l.stood(1_100, 1_250, false), None);
        // 250 us of nothing in all, then a submission: still short.
        assert_eq!(l.stood(1_250, 1_250, true), None);
        l.ran(100);
        assert_eq!(l.stood(1_350, 1_500, false), None);
        assert_eq!(l.stood(1_500, 4_350, true), Some(Lead::Waited(3_350)));
    }

    /// Let go early: the line's work until the frame is sent is that frame's;
    /// a lead-in the line never waited through was covered, at most what was
    /// left of the frame (the budget, or less once it was sent sooner); and
    /// one still open at the next present was covered too.
    #[test]
    fn a_lead_in_the_line_never_waited_through_was_covered() {
        let mut l = LeadIn::new();
        l.release(10_000, Some(3_500));
        // The frame's last submissions: not the next frame's.
        assert_eq!(l.ran(1_500), None);
        assert_eq!(l.ran(1_500), None);
        l.sent(2_800);
        // The next frame's work came at once: 2 ms of it without a stand.
        assert_eq!(l.stood(12_800, 12_900, true), None, "100 us: short");
        assert_eq!(l.ran(1_200), None);
        assert_eq!(l.ran(900), Some(Lead::Covered(2_800)));
        assert_eq!(l.ran(5_000), None, "once");
        // Let go once its frame was sent, and the title presented again
        // with nothing waited through: covered, nothing left of the frame.
        assert_eq!(l.release(40_000, None), None);
        assert_eq!(l.release(60_000, Some(2_000)), Some(Lead::Covered(0)));
        // Let go early and waited through: from the release, the frame's
        // last work and present in it.
        l.sent(3_000);
        assert_eq!(l.stood(63_400, 66_100, true), Some(Lead::Waited(6_100)));
    }

    /// `auto` on what the lead-ins say: one waited through sizes the budget
    /// to it less the present; covered ones keep it (or lower it).
    #[test]
    fn auto_follows_the_lead_ins() {
        let present = 200;
        let waited = 7_400u64;
        assert_eq!(auto_budget(waited, present), 7_200);
        // Covered at a budget of 4 ms: the lead-in at most 4 ms and the
        // present; the budget stays.
        assert_eq!(auto_budget(4_000 + present, present), 4_000);
        // Covered with nothing left (let go once sent): the least.
        assert_eq!(auto_budget(present, present), AUTO_LEAST_US);
    }

    /// The running average: the first sample as it is, then 1/16 a sample.
    #[test]
    fn the_average_moves_a_sixteenth_a_sample() {
        let cell = AtomicU64::new(0);
        average(&cell, 4_000);
        assert_eq!(cell.load(Relaxed), 4_000);
        average(&cell, 20_000);
        assert_eq!(cell.load(Relaxed), 5_000);
        for _ in 0..200 {
            average(&cell, 2_000);
        }
        assert!((2_000..2_020).contains(&cell.load(Relaxed)));
    }

    /// The words of a frame's line.
    #[test]
    fn a_frames_words_say_the_release_and_the_lead_in() {
        let mut f = [0u64; 8];
        assert_eq!(frame_words(None, true, f), "early off");
        f[F_RELEASED] = 1;
        f[F_BEFORE_SENT] = 4_700;
        f[F_FIRSTS] = 1;
        f[F_FIRST_US] = 30;
        f[F_LEADS] = 1;
        f[F_LEAD_US] = 5_400;
        assert_eq!(
            frame_words(Some(3_500), true, f),
            "early 3.5 ms (auto) · released 4.7 ms before sent · first submission +0.0 ms after release · lead-in +5.4 ms after release"
        );
        f[F_LEADS] = 0;
        f[F_COVERED] = 1;
        f[F_HELD] = 2;
        assert_eq!(
            frame_words(Some(2_000), false, f),
            "early 2.0 ms · released 4.7 ms before sent · first submission +0.0 ms after release · lead-in covered · held for the card"
        );
    }

    /// Made early: the line takes those parts and makes none; the line
    /// first: the thread that ends the translation makes none.
    #[test]
    fn parts_are_made_once_by_whoever_comes_first() {
        let u: Unfolded<&str> = Unfolded::new();
        assert!(u.make(|| vec!["a", "b"]));
        assert!(!u.make(|| panic!("made twice")), "once only");
        u.claim();
        assert_eq!(u.take(), Some(vec!["a", "b"]));
        assert_eq!(u.take(), None, "taken once");
        let u: Unfolded<&str> = Unfolded::new();
        u.claim();
        assert!(!u.make(|| panic!("the line came first")));
        assert_eq!(u.take(), None);
    }

    /// The line's claim waits while a thread makes the parts, and then takes
    /// what it made.
    #[test]
    fn a_claim_waits_for_parts_being_made() {
        let u: Arc<Unfolded<u32>> = Arc::new(Unfolded::new());
        let (began, go) = (Arc::new(std::sync::Barrier::new(2)), Arc::new(std::sync::Barrier::new(2)));
        let maker = {
            let (u, began, go) = (u.clone(), began.clone(), go.clone());
            std::thread::spawn(move || {
                u.make(|| {
                    began.wait();
                    go.wait();
                    vec![7]
                })
            })
        };
        began.wait();
        let claimer = {
            let u = u.clone();
            std::thread::spawn(move || {
                u.claim();
                u.take()
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(!claimer.is_finished(), "the claim waits while the parts are made");
        go.wait();
        assert!(maker.join().unwrap());
        assert_eq!(claimer.join().unwrap(), Some(vec![7]));
    }

    /// A making that panics leaves the parts to the line, which does not wait
    /// for good.
    #[test]
    fn a_making_that_panics_leaves_them_to_the_line() {
        let u: Arc<Unfolded<u32>> = Arc::new(Unfolded::new());
        let maker = {
            let u = u.clone();
            std::thread::spawn(move || u.make(|| panic!("a making that fails")))
        };
        assert!(maker.join().is_err());
        u.claim();
        assert_eq!(u.take(), None);
    }
}
