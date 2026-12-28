//! Counts for the hunt of the long-play flicker (whole objects black, blue or
//! a random colour, more of them the longer a session runs), counted in every
//! build and said with the session watch's line a minute
//! (`crate::sessionwatch`). 2026-12-22.
//!
//! Nothing here changes what is drawn, and nothing here is read by a shader,
//! a pipeline or a key: the counts are relaxed adds at places that are either
//! rare (a view made null, an ask for slots refused, a kept texture found) or
//! taken once per ask for slots (two stores). The line is for one purpose: a
//! picture of a soak run that shows the fault can be laid beside the minute
//! it was taken in, and every way the layer knows of to leave a view empty or
//! stale either moved in that minute or did not.
//!
//! What is counted, by candidate:
//!
//! - **dynamic view slots** (`crate::descriptor::host` `HostHeap::dynamic`):
//!   the free slots after the last ask, the least since the last line, the
//!   asks refused by size, and the asks left with nothing (an ask of one, or
//!   an ask whose smaller ask was refused too: what asked is not made, and a
//!   draw that needed it is dropped);
//! - **placed texture views made null** (`make_event_found`, the placed arm
//!   of `make`): by why. A null view reads 0 in every channel: black, and
//!   alpha 0. Counted at the making, whoever asked for it: the title's write
//!   of a slot no draw reads yet counts too (a mip handle's creation view is
//!   made null at every handle), so these follow streaming and are no fault
//!   by themselves;
//! - **placed texture views made before their texture's first copy**: the
//!   view is right once the drain ahead of its list has run; the count says
//!   how much streaming the minute had;
//! - **title slots past the host heap's end** (`make_from`): they read the
//!   null slot;
//! - **staged views** (`crate::descriptor::stage`): makings the host refused,
//!   and views made at a list's single slot because no staged slot was free.
//!   A staged making is asked for by a draw's list at a bind and asked again
//!   at the next while it is refused: a placed texture's count here that
//!   climbs by thousands a minute is a draw reading a null texture view in
//!   every frame, which is what a black object standing still would be;
//! - **kept mip textures** (`crate::mips` `Store`): changes answered from the
//!   store with no read (found kept, found shown), not found, dropped,
//!   superseded, not indexed. A texture found is shown without its bytes
//!   being read again: the count says how often the picture rests on that;
//! - **the mip handles' premises found wrong** (`crate::mips`), all kinds;
//! - **frames and draws since the start**, with the minute each passed
//!   2^30, 2^31 and 2^32: a fault that begins at a count shows as a step at
//!   one of them.
//!
//! Draws dropped by path are counted in `crate::draw` ([`Count::DrawLists`]
//! and the three after it, at the place where the draw is given up, once a
//! draw; in since the merge of 2026-12-22), and the line says them only once
//! one has moved.

use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

/// What is counted (module comment).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Count {
    /// An ask for 64 dynamic slots or more refused (a bundle's batch, the
    /// run of title memory's copies).
    SlotsRefusedBatch,
    /// An ask for 2 to 63 refused (a bundle's own count, a list's 16).
    SlotsRefusedRun,
    /// An ask for one refused (a list's single, a root view's table).
    SlotsRefusedOne,
    /// An ask left with nothing: of one, or after its larger ask was refused.
    SlotsUnmade,
    /// A placed texture view made null: no entry at its address.
    PlacedNoEntry,
    /// The entry there is of another description.
    PlacedOtherDesc,
    /// The view names address 0.
    PlacedNoMemory,
    /// A mip handle's view before its texture (its creation view).
    PlacedCreation,
    /// The host has no texture for the entry, or refuses the view.
    PlacedRefused,
    /// Made, its texture's first copy not drained yet (not null).
    PlacedNotFilled,
    /// At an object's memory: no resource made there.
    ObjectNoResource,
    /// At an object's memory: the resource has no host texture.
    ObjectNoHost,
    /// At an object's memory: the host refuses the view.
    ObjectRefused,
    /// A title slot at or past the host heap's title slots, not made.
    PastEnd,
    /// A staged view of a placed texture the host refused.
    StagedRefusedTexture,
    /// A staged view of anything else the host refused.
    StagedRefusedOther,
    /// A view of per-frame memory made at a list's single slot: no staged
    /// slot was free.
    StagedNoSlot,
    /// A change answered from the kept store: its texture was kept.
    KeptFromKept,
    /// The same, its texture was shown by another handle.
    KeptFromShown,
    /// A change the store had nothing for: read and detiled.
    KeptNotFound,
    /// A kept texture dropped (the store's limit, the card's budget).
    KeptDropped,
    /// A kept texture replaced by one read again.
    KeptSuperseded,
    /// A texture read again while another of its name had users.
    KeptNotIndexed,
    /// A draw dropped: its tables' lists could not be made.
    DrawLists,
    /// A draw dropped: no run of slots for its bundle of promoted views.
    DrawBundle,
    /// A draw dropped: no slot for its root view's table.
    DrawRootView,
    /// A draw dropped for another reason the layer says once.
    DrawOther,
}

const COUNTS: usize = Count::DrawOther as usize + 1;

/// The names of the counts, in the order of [`Count`], as the start line
/// says them.
const NAMES: [&str; COUNTS] = [
    "asks for 64 view slots or more refused",
    "asks for 2 to 63 view slots refused",
    "asks for one view slot refused",
    "asks for view slots left with nothing",
    "placed texture views made null: no entry",
    "another description",
    "no memory",
    "a creation view",
    "refused by the host",
    "placed texture views made before their texture's first copy",
    "views at an object's memory made null: no resource",
    "no host texture",
    "refused by the host",
    "title slots past the host heap's end",
    "staged views refused: of placed textures",
    "of others",
    "views with no staged slot free",
    "kept mip textures found kept",
    "found shown",
    "not found",
    "dropped",
    "superseded",
    "not indexed",
    "draws dropped: lists not made",
    "no run of slots for a bundle",
    "no slot for a root view",
    "another reason",
];

/// The counts since the start.
pub(crate) struct Tally([AtomicU64; COUNTS]);

impl Tally {
    pub(crate) const fn new() -> Self {
        Self([const { AtomicU64::new(0) }; COUNTS])
    }

    pub(crate) fn add(&self, count: Count, n: u64) {
        self.0[count as usize].fetch_add(n, Relaxed);
    }

    fn read(&self) -> [u64; COUNTS] {
        std::array::from_fn(|i| self.0[i].load(Relaxed))
    }
}

static TALLY: Tally = Tally::new();

/// Counts `n` of `count`.
#[inline]
pub(crate) fn add(count: Count, n: u64) {
    TALLY.add(count, n);
}

/// The count of `count` since the start (the tests of what counts).
#[cfg(test)]
pub(crate) fn get(count: Count) -> u64 {
    TALLY.0[count as usize].load(Relaxed)
}

/// The free dynamic slots after the last ask, and the least since the last
/// line ([`u32::MAX`]: no ask since).
static SLOTS_FREE: AtomicU32 = AtomicU32::new(u32::MAX);
static SLOTS_LEAST: AtomicU32 = AtomicU32::new(u32::MAX);

thread_local! {
    /// The size of an ask for dynamic slots this thread had refused, with no
    /// ask served since (0: none).
    static REFUSED_BEFORE: Cell<u32> = const { Cell::new(0) };
}

/// An ask for `n` dynamic slots was served and left `free` of them.
#[inline]
pub(crate) fn slots_served(free: u32) {
    SLOTS_FREE.store(free, Relaxed);
    SLOTS_LEAST.fetch_min(free, Relaxed);
    REFUSED_BEFORE.with(|r| {
        if r.get() != 0 {
            r.set(0);
        }
    });
}

/// An ask for `n` dynamic slots was refused with `free` of them free.
/// Whether what asked is left with nothing by it ([`unmade_by`]): counted,
/// and the caller says so.
pub(crate) fn slots_refused(n: u32, free: u32) -> bool {
    SLOTS_FREE.store(free, Relaxed);
    SLOTS_LEAST.fetch_min(free, Relaxed);
    add(refused_size(n), 1);
    let unmade = REFUSED_BEFORE.with(|r| {
        let (unmade, next) = unmade_by(r.get(), n);
        r.set(next);
        unmade
    });
    if unmade {
        add(Count::SlotsUnmade, 1);
    }
    unmade
}

/// The count an ask for `n` slots refused adds to.
fn refused_size(n: u32) -> Count {
    match n {
        0 | 1 => Count::SlotsRefusedOne,
        2..=63 => Count::SlotsRefusedRun,
        _ => Count::SlotsRefusedBatch,
    }
}

/// Whether an ask for `n` slots refused leaves what asked with nothing, on
/// a thread whose last refused ask with none served since was `before` (0:
/// none), and what that is from now on.
///
/// Every taker asks at most twice, the larger first (`crate::draw`: a
/// bundle 64 or its own count if that is more or slots are short, then its own count; a list's
/// singles 16, then one; a root view's table one). So an ask of one refused
/// is final, and so is the second refusal in a row on a thread; a first
/// refusal of more than one may be followed by a smaller ask that is
/// served, and is not counted until that one is refused too.
fn unmade_by(before: u32, n: u32) -> (bool, u32) {
    if n <= 1 || before != 0 { (true, 0) } else { (false, n) }
}

/// Frames and draws since the start, and when each passed a power of two.
#[derive(Default)]
struct Totals {
    secs: f64,
    frames: f64,
    draws: f64,
    /// The minute frames, then draws, passed 2^30, 2^31 and 2^32.
    passed: [[Option<f64>; 3]; 2],
}

const POWERS: [(f64, &str); 3] = [(1_073_741_824.0, "2^30"), (2_147_483_648.0, "2^31"), (4_294_967_296.0, "2^32")];

impl Totals {
    /// A second's sample: `secs` long, at `fps` frames a second and `draws`
    /// draws a frame.
    fn feed(&mut self, secs: f64, fps: f64, draws: f64) {
        if !(secs.is_finite() && fps.is_finite() && draws.is_finite()) || secs <= 0.0 || fps < 0.0 || draws < 0.0 {
            return;
        }
        self.secs += secs;
        let frames = fps * secs;
        self.frames += frames;
        self.draws += frames * draws;
        let minute = self.secs / 60.0;
        for (which, total) in [self.frames, self.draws].into_iter().enumerate() {
            for (i, (power, _)) in POWERS.iter().enumerate() {
                if total >= *power && self.passed[which][i].is_none() {
                    self.passed[which][i] = Some(minute);
                }
            }
        }
    }

    /// What the line says of them.
    fn said(&self) -> String {
        let passed = |which: usize| -> String {
            let at: Vec<String> = POWERS
                .iter()
                .enumerate()
                .filter_map(|(i, (_, name))| self.passed[which][i].map(|m| format!("{name} at minute {m:.1}")))
                .collect();
            if at.is_empty() { String::new() } else { format!(" (passed {})", at.join(", ")) }
        };
        format!(
            "about {:.0} frames{} and {:.0} draws{} in {:.1} minutes of frames",
            self.frames,
            passed(0),
            self.draws,
            passed(1),
            self.secs / 60.0
        )
    }
}

static TOTALS: Mutex<Totals> = Mutex::new(Totals { secs: 0.0, frames: 0.0, draws: 0.0, passed: [[None; 3]; 2] });

/// Once a second, from the session watch: the second's length, frame rate
/// and draws a frame.
pub(crate) fn second(secs: f64, fps: f64, draws: f64) {
    TOTALS.lock().unwrap_or_else(|e| e.into_inner()).feed(secs, fps, draws);
}

/// `now` with its change since `last`, where there is one.
fn said(last: u64, now: u64) -> String {
    if now == last { now.to_string() } else { format!("{now} ({:+})", now as i64 - last as i64) }
}

/// A slot count as the line says it: `none asked` for [`u32::MAX`].
fn slots(n: u32) -> String {
    if n == u32::MAX { "none asked".to_owned() } else { n.to_string() }
}

/// The line for the counts `now` with their changes since `last`, the free
/// dynamic slots and the least since the last line, the premises found
/// wrong (`last`, `now`), the staged slots in use of how many, and the totals.
fn line(
    last: &[u64; COUNTS],
    now: &[u64; COUNTS],
    free: u32,
    least: u32,
    premises: (u64, u64),
    staged: (u32, u32),
    totals: &str,
) -> String {
    let of = |count: Count| said(last[count as usize], now[count as usize]);
    let draws = [Count::DrawLists, Count::DrawBundle, Count::DrawRootView, Count::DrawOther];
    // (Counted in `crate::draw` once it has the count points: said from the
    // first that moves, so a 0 is never said of what nothing counts.)
    let dropped = if draws.iter().all(|c| now[*c as usize] == 0) {
        String::new()
    } else {
        format!(
            "; draws dropped: lists not made {}, no run of slots for a bundle {}, no slot for a root view {}, another \
             reason {}",
            of(Count::DrawLists),
            of(Count::DrawBundle),
            of(Count::DrawRootView),
            of(Count::DrawOther)
        )
    };
    format!(
        "session watch: flicker counters, since the start with the change since the last line (expected 0: asks \
         left with nothing, title slots past the end, premises; the others follow streaming and \
         load, and a step in the minute of a wrong picture is what to look for): dynamic view slots free {}, \
         least since the last line {}; asks \
         refused: for 64 or more {}, for 2 to 63 {}, for one {}; asks left with nothing, what asked is not made \
         {}{dropped}; placed texture views made null: no entry {}, another description {}, no memory {}, a creation \
         view {}, refused by the host {}; at an object's memory: no resource {}, no host texture {}, refused {}; \
         title slots past the host heap's end {}; staged views refused: of placed textures {}, of others {}; views \
         with no staged slot free {}; staged slots in use {} of {}; mip handles' premises found wrong {}; streaming: \
         placed texture views made \
         before their texture's first copy {}; kept mip textures: found kept {}, found shown {}, not found {}, \
         dropped {}, superseded {}, not indexed {}; {totals}",
        slots(free),
        slots(least),
        of(Count::SlotsRefusedBatch),
        of(Count::SlotsRefusedRun),
        of(Count::SlotsRefusedOne),
        of(Count::SlotsUnmade),
        of(Count::PlacedNoEntry),
        of(Count::PlacedOtherDesc),
        of(Count::PlacedNoMemory),
        of(Count::PlacedCreation),
        of(Count::PlacedRefused),
        of(Count::ObjectNoResource),
        of(Count::ObjectNoHost),
        of(Count::ObjectRefused),
        of(Count::PastEnd),
        of(Count::StagedRefusedTexture),
        of(Count::StagedRefusedOther),
        of(Count::StagedNoSlot),
        staged.0,
        staged.1,
        said(premises.0, premises.1),
        of(Count::PlacedNotFilled),
        of(Count::KeptFromKept),
        of(Count::KeptFromShown),
        of(Count::KeptNotFound),
        of(Count::KeptDropped),
        of(Count::KeptSuperseded),
        of(Count::KeptNotIndexed),
    )
}

/// The line to write with the session watch's minute line ([`line`]); the
/// counts it says are kept for the next, and the least free slots begin
/// again.
pub(crate) fn minute() -> String {
    static LAST: Mutex<([u64; COUNTS], u64)> = Mutex::new(([0; COUNTS], 0));
    let now = TALLY.read();
    let premises = crate::mips::premises_wrong();
    let free = SLOTS_FREE.load(Relaxed);
    let least = SLOTS_LEAST.swap(u32::MAX, Relaxed);
    let totals = TOTALS.lock().unwrap_or_else(|e| e.into_inner()).said();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let mut line = line(&last.0, &now, free, least, (last.1, premises), crate::descriptor::stage::in_use(), &totals);
    *last = (now, premises);
    // The speed plan's kept-drop fields (p17-a1): only with `CMAC_AMD_W0_COUNTERS` on an AMD card.
    crate::amd_speed::mips::minute(&mut line);
    line
}

/// The line written once, at the session watch's first second: which counts
/// this build has, so a log says whether a line that is missing was never
/// there.
pub(crate) fn start_line() -> String {
    format!(
        "session watch: flicker counters in this build ({} counts, one line a minute beside the memory line; \
         CMAC_SESSION_WATCH=0 turns both off): dynamic view slots free and least free; {}; mip handles' premises \
         found wrong; frames and draws since the start with the minute each passed 2^30, 2^31 and 2^32. The draws \
         dropped are said only from the first one counted; the first drop of each kind is also a `draw: dropped` \
         line",
        COUNTS,
        NAMES.join("; ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(of: &[(Count, u64)]) -> [u64; COUNTS] {
        let tally = Tally::new();
        for &(count, n) in of {
            tally.add(count, n);
        }
        tally.read()
    }

    const ALL: [Count; COUNTS] = [
        Count::SlotsRefusedBatch,
        Count::SlotsRefusedRun,
        Count::SlotsRefusedOne,
        Count::SlotsUnmade,
        Count::PlacedNoEntry,
        Count::PlacedOtherDesc,
        Count::PlacedNoMemory,
        Count::PlacedCreation,
        Count::PlacedRefused,
        Count::PlacedNotFilled,
        Count::ObjectNoResource,
        Count::ObjectNoHost,
        Count::ObjectRefused,
        Count::PastEnd,
        Count::StagedRefusedTexture,
        Count::StagedRefusedOther,
        Count::StagedNoSlot,
        Count::KeptFromKept,
        Count::KeptFromShown,
        Count::KeptNotFound,
        Count::KeptDropped,
        Count::KeptSuperseded,
        Count::KeptNotIndexed,
        Count::DrawLists,
        Count::DrawBundle,
        Count::DrawRootView,
        Count::DrawOther,
    ];

    #[test]
    fn every_count_has_its_own_place_and_a_name() {
        for (i, count) in ALL.into_iter().enumerate() {
            assert_eq!(count as usize, i, "{count:?}");
            assert!(!NAMES[i].is_empty(), "{count:?}");
        }
        // The start line names every one.
        let start = start_line();
        for name in NAMES {
            assert!(start.contains(name), "{name}");
        }
        assert!(start.contains(&format!("({COUNTS} counts")), "{start}");
    }

    #[test]
    fn every_count_is_said_by_the_line_at_its_own_place() {
        // Each count alone at a value no other has: the line says it once
        // with its change, and no other count says that value.
        for (i, count) in ALL.into_iter().enumerate() {
            let value = 7000 + i as u64;
            let l = line(&[0; COUNTS], &counts(&[(count, value)]), 5, 4, (0, 0), (0, 0), "totals");
            assert_eq!(l.matches(&format!("{value} (+{value})")).count(), 1, "{count:?}: {l}");
        }
    }

    #[test]
    fn a_bundle_served_by_its_smaller_ask_is_not_counted_as_unmade() {
        // The owner's session of 2026-12-22 14:58: an ask for 64 refused
        // once, the bundle's own count served. Nothing was left unmade.
        let (unmade, before) = unmade_by(0, 64);
        assert!(!unmade);
        assert_eq!(before, 64);
        // Its own count refused too: the bundle is not made, counted once.
        assert_eq!(unmade_by(before, 20), (true, 0));
        // A list's singles: 16 refused, then one refused.
        let (unmade, before) = unmade_by(0, 16);
        assert!(!unmade);
        assert_eq!(unmade_by(before, 1), (true, 0));
        // A root view's table asks for one and has no smaller ask.
        assert_eq!(unmade_by(0, 1), (true, 0));
        // A bundle of 64 views or more asks for its own count twice.
        let (unmade, before) = unmade_by(0, 80);
        assert!(!unmade);
        assert_eq!(unmade_by(before, 80), (true, 0));
    }

    #[test]
    fn refusals_are_counted_by_the_size_asked_for() {
        assert_eq!(refused_size(1), Count::SlotsRefusedOne);
        assert_eq!(refused_size(2), Count::SlotsRefusedRun);
        assert_eq!(refused_size(16), Count::SlotsRefusedRun);
        assert_eq!(refused_size(63), Count::SlotsRefusedRun);
        assert_eq!(refused_size(64), Count::SlotsRefusedBatch);
        assert_eq!(refused_size(1024), Count::SlotsRefusedBatch);
    }

    #[test]
    fn a_served_ask_ends_the_refusal_before_it_on_its_thread() {
        // (The thread's own state and the shared counts: each test thread
        // has its own cell, and the counts are compared by their change.)
        let unmade = get(Count::SlotsUnmade);
        let batch = get(Count::SlotsRefusedBatch);
        assert!(!slots_refused(64, 40));
        slots_served(20);
        // Served since: the next refusal of a batch is a first one again.
        assert!(!slots_refused(64, 20));
        assert!(slots_refused(12, 20));
        assert!(get(Count::SlotsRefusedBatch) >= batch + 2);
        assert!(get(Count::SlotsUnmade) >= unmade + 1);
    }

    #[test]
    fn the_line_says_free_slots_changes_premises_and_totals() {
        let last = counts(&[(Count::KeptFromKept, 10), (Count::PlacedNotFilled, 3)]);
        let now = counts(&[
            (Count::KeptFromKept, 25),
            (Count::PlacedNotFilled, 3),
            (Count::SlotsRefusedBatch, 1),
            (Count::PlacedNoEntry, 2),
        ]);
        let l = line(&last, &now, 93_000, 71_500, (0, 4), (52_000, 196_608), "about 9 frames and 90 draws in 0.1 minutes of frames");
        assert!(l.contains("dynamic view slots free 93000, least since the last line 71500;"), "{l}");
        assert!(l.contains("asks refused: for 64 or more 1 (+1), for 2 to 63 0, for one 0;"), "{l}");
        assert!(l.contains("asks left with nothing, what asked is not made 0;"), "{l}");
        assert!(l.contains("placed texture views made null: no entry 2 (+2), another description 0,"), "{l}");
        assert!(l.contains("; staged slots in use 52000 of 196608; mip handles' premises found wrong 4 (+4);"), "{l}");
        assert!(l.contains("before their texture's first copy 3;"), "{l}");
        assert!(l.contains("kept mip textures: found kept 25 (+15), found shown 0,"), "{l}");
        assert!(l.ends_with("; about 9 frames and 90 draws in 0.1 minutes of frames"), "{l}");
        // No draw was counted as dropped: the line says nothing of them
        // (silence is not "none": `crate::draw` has no count point yet).
        assert!(!l.contains("draws dropped"), "{l}");
        // One counted: all four are said.
        let l = line(&now, &counts(&[(Count::DrawBundle, 2)]), 1, 1, (4, 4), (0, 0), "t");
        assert!(l.contains("draws dropped: lists not made 0, no run of slots for a bundle 2 (+2), no slot for a root view 0,"), "{l}");
        // No ask for slots since the last line.
        let l = line(&now, &now, u32::MAX, u32::MAX, (4, 4), (0, 0), "t");
        assert!(l.contains("dynamic view slots free none asked, least since the last line none asked;"), "{l}");
        assert!(l.contains("mip handles' premises found wrong 4;"), "{l}");
    }

    #[test]
    fn the_totals_say_the_minute_a_power_of_two_was_passed() {
        let mut t = Totals::default();
        // 60 frames a second of 8,000 draws, 480,000 draws a second: 2^30
        // draws in the 2,237th second (minute 37.3), 2^31 in the 4,474th
        // (minute 74.6).
        for _ in 0..2_000 {
            t.feed(1.0, 60.0, 8_000.0);
        }
        assert_eq!(t.passed, [[None; 3]; 2]);
        assert!(t.said().starts_with("about 120000 frames and 960000000 draws in 33.3 minutes"), "{}", t.said());
        for _ in 0..3_000 {
            t.feed(1.0, 60.0, 8_000.0);
        }
        let [frames, draws] = t.passed;
        assert_eq!(frames, [None; 3]);
        let at = |m: Option<f64>| (m.expect("passed") * 10.0).round() / 10.0;
        assert_eq!(at(draws[0]), 37.3);
        assert_eq!(at(draws[1]), 74.6);
        assert_eq!(draws[2], None);
        let said = t.said();
        assert!(said.contains("draws (passed 2^30 at minute 37.3, 2^31 at minute 74.6)"), "{said}");
        assert!(said.contains("about 300000 frames and "), "{said}");
        // A sample that is no number, or of no time, counts nothing.
        let before = (t.frames, t.draws, t.secs);
        t.feed(f64::NAN, 60.0, 8_000.0);
        t.feed(0.0, 60.0, 8_000.0);
        t.feed(1.0, -1.0, 8_000.0);
        assert_eq!((t.frames, t.draws, t.secs), before);
    }
}
