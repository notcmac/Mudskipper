//! The AMD speed plan's `mips` lane (`research/speed-plan/exec/lanes.md` section 4, row 6):
//! its black-box codes 817-824 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! **p17-a1 (2026-12-26): the kept mip textures' drops by cause.** The kept store
//! (`crate::mips` `Store`) drops a kept texture for one of three causes: its ceiling
//! (`trim_to_limit`, `CMAC_KEPT_MIPS_MB` / the ceiling of 128-512 MiB), the card's budget (the
//! budget loop of `Store::trim`) or the trimmer by age (`crate::cardmem::trim`,
//! `mips/trimmed.rs`). The flicker line said them as one count, `dropped`. With
//! `CMAC_AMD_W0_COUNTERS` on an AMD card this module counts:
//! - the drops by cause, with their bytes;
//! - the textures dropped for the ceiling whose name a change asked for again (read, detiled and
//!   uploaded again: what a larger ceiling would have answered from the card), with their bytes;
//! - the repeat reads: changes the store had nothing for whose name had a complete texture in
//!   the store before in this session (the title's storage reads of the same level set again,
//!   whatever dropped it).
//!
//! They are said as fields at the end of the session watch's flicker line (once a minute,
//! `crate::flickerwatch::minute`) and as three black-box events a minute. Off (the switch unset,
//! or any card not AMD's) nothing is counted, no lock is taken, the line is byte for byte as it
//! was and no event is recorded. Nothing here changes what is drawn, kept or dropped.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use super::w0;

// p15-a1: the mip handles' lists and the CPU's detiles (its own module comment).
// (`Host::mips_send`'s two calls wait on the registry's host.rs hook: until then only the detile
// counts are called.)
#[cfg_attr(not(test), allow(dead_code))]
mod sends;
// p17-a4: the AMD default for the kept mip textures' ceiling (its own module comment).
pub(crate) mod kept_default;
// np-keptlive: the default's ceiling live by the card's room (its own module comment).
pub(crate) mod kept_live;
// np-keptlive: a test-only filler of the card's memory for its proof flight (its own module comment).
pub(crate) mod vram_fill;
// sc-everything-10: the colour ramp's CPU samples and its cache (its own module comment).
pub mod ramp;
// sc-gpu-01: per-monitor DPI awareness for the process, AMD only (its own module comment).
pub mod dpi;
// p15-a3: card detile pieces grouped without the trial bundle (its own module comment).
pub(crate) mod detile_group;
// p09-a1 (= p15-a2): a byte and piece budget for each mip handles' list (its own module comment).
pub(crate) mod budget;
// sc-streaming-07: the filled-levels watch with fewer memory looks (its own module comment).
pub(crate) mod filled;
#[allow(unused_imports)]
pub(crate) use sends::{EV_CPU_DETILE, EV_CPU_DETILE_WHY, EV_LIST_KINDS, EV_LIST_LONG, EV_LISTS, list_began, list_sent};
pub(crate) use sends::{Why, cpu_began, cpu_took, declined, to_card, to_cpu};

/// `amd.w0.kept_drops`: the kept mip textures dropped since the start, by cause. Words: for the
/// ceiling, for the budget, by age, all three. aux 0.
pub const EV_KEPT_DROPS: u16 = 817;
/// `amd.w0.kept_drop_bytes`: their bytes, by cause. Words: for the ceiling, for the budget, by
/// age, all three. aux 0.
pub const EV_KEPT_DROP_BYTES: u16 = 818;
/// `amd.w0.kept_asked_again`: words: textures dropped for the ceiling then asked for again,
/// their bytes, repeat reads (a name the store held before), names remembered
/// (`pack_u32x2(dropped for the ceiling, held before)`). aux: the times a record was emptied
/// at its bound (15 bits, saturating).
pub const EV_KEPT_ASKED_AGAIN: u16 = 819;

// The registry's spares given to this lane's items that had no code (817-824 all used), named at the
// hook pass (2026-12-26). Each is recorded where its meta is set, under the same switch.
/// p17-a4 `amd.kept_mips_default` (spare 715), once: aux the choice (1 no ceiling asked, 2 the card
/// under the least, 3 the default set); words: the ceiling set (bytes, 0 none), the card's own
/// memory, the least card memory the default takes, 0.
pub const EV_KEPT_DEFAULT: u16 = 715;
/// sc-everything-10 `amd.ramp_samples` (spare 716), once a minute with the counters: aux 1 with the
/// cache on; words: samples, cache hits, the minute's frames, the generation.
pub const EV_RAMP_SAMPLES: u16 = 716;
/// sc-gpu-01 `amd.dpi_aware` (spare 717), once: aux 1 set, 2 refused; words: the awareness before
/// (0 unaware, 1 system, 2 per-monitor, 3 not known), the effective DPI, the scaling %, the error.
pub const EV_DPI_AWARE: u16 = 717;
/// p15-a3 `amd.detile_grouped` (spare 718), once a minute while on (totals): groups, pieces,
/// `pack_u32x2(most in a group, alone)`, groups refused by the overlap check. aux 0.
pub const EV_DETILE_GROUPED: u16 = 718;
/// p09-a1 `amd.mip_budget_cut` (spare 719), once a minute while on (totals): lists cut, ops moved,
/// bytes moved, `pack_u32x2(shows moved, sent whole)`. aux 0.
pub const EV_MIP_BUDGET_CUT: u16 = 719;
/// sc-streaming-07 `amd.filled_watch` (spare 737), once a minute with the counters: aux 1 with the
/// fast watch on; words: `pack_u32x2(passes, entries)`, probes, `pack_u32x2(µs, slowest pass
/// µs)`, `pack_u32x2(read tests, blocks asked)`.
pub const EV_FILLED_WATCH: u16 = 737;

/// The most names remembered as dropped for the ceiling; one more empties the record (counted).
const MOST_DROPPED: usize = 1 << 16;
/// The most names remembered as held by the store before; one more empties the record (counted).
const MOST_HELD: usize = 1 << 18;

/// Why a kept texture left the store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cause {
    /// The store's ceiling (`Store::trim_to_limit`).
    Limit,
    /// The card's budget (`Store::trim`'s loop).
    Budget,
    /// The trimmer by age (`mips/trimmed.rs`).
    Age,
}

/// A kept texture's name as words (`crate::mips::Name`: path hash, texinfo index, first level).
pub(crate) type Name = [u32; 3];

/// The counts since the start, in the order the line and the events say them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Counts {
    drops: [u64; 3],
    drop_bytes: [u64; 3],
    again: u64,
    again_bytes: u64,
    repeat: u64,
}

/// What the counters keep (behind one lock, taken only while [`w0::on`]).
#[derive(Default)]
struct Tally {
    now: Counts,
    /// The counts at the last line, for its changes.
    last: Counts,
    /// The names dropped for the ceiling and not asked for since, with their bytes.
    dropped: HashMap<Name, u64>,
    /// The names that had a complete texture in the store.
    held: HashSet<Name>,
    /// The times a record was emptied at its bound.
    emptied: u64,
}

impl Tally {
    fn dropped(&mut self, cause: Cause, name: Name, bytes: u64) {
        let i = cause as usize;
        self.now.drops[i] += 1;
        self.now.drop_bytes[i] += bytes;
        if cause == Cause::Limit {
            if self.dropped.len() >= MOST_DROPPED && !self.dropped.contains_key(&name) {
                self.dropped.clear();
                self.emptied += 1;
            }
            self.dropped.insert(name, bytes);
        }
    }

    fn entered(&mut self, name: Name) {
        if self.held.len() >= MOST_HELD && !self.held.contains(&name) {
            self.held.clear();
            self.emptied += 1;
        }
        self.held.insert(name);
    }

    fn missed(&mut self, name: Name) {
        if let Some(bytes) = self.dropped.remove(&name) {
            self.now.again += 1;
            self.now.again_bytes += bytes;
        }
        if self.held.contains(&name) {
            self.now.repeat += 1;
        }
    }

    /// The fields for the flicker line: totals with their change since the last line.
    fn fields(&self) -> String {
        let (n, l) = (&self.now, &self.last);
        let mb = |b: u64| b as f64 / (1u64 << 20) as f64;
        format!(
            "; kept mip textures dropped by cause ({}): for the ceiling {}, {:.1} MB; for the budget {}, {:.1} MB; \
             by age {}, {:.1} MB; dropped for the ceiling then asked for again {}, {:.1} MB; repeat reads of a name \
             the store held before {}",
            w0::SWITCH,
            said(l.drops[0], n.drops[0]),
            mb(n.drop_bytes[0]),
            said(l.drops[1], n.drops[1]),
            mb(n.drop_bytes[1]),
            said(l.drops[2], n.drops[2]),
            mb(n.drop_bytes[2]),
            said(l.again, n.again),
            mb(n.again_bytes),
            said(l.repeat, n.repeat),
        )
    }

    /// The three events' words and aux.
    fn events(&self) -> [(u16, u16, [u64; 4]); 3] {
        let n = &self.now;
        let sum = |a: [u64; 3]| a.iter().sum::<u64>();
        let names = mudskipper_blackbox::payload::pack_u32x2(self.dropped.len() as u64, self.held.len() as u64);
        [
            (EV_KEPT_DROPS, 0, [n.drops[0], n.drops[1], n.drops[2], sum(n.drops)]),
            (EV_KEPT_DROP_BYTES, 0, [n.drop_bytes[0], n.drop_bytes[1], n.drop_bytes[2], sum(n.drop_bytes)]),
            (EV_KEPT_ASKED_AGAIN, self.emptied.min(0x7fff) as u16, [n.again, n.again_bytes, n.repeat, names]),
        ]
    }
}

/// `now` with its change since `last`, where there is one (as the flicker line says its counts).
fn said(last: u64, now: u64) -> String {
    if now == last { now.to_string() } else { format!("{now} ({:+})", now as i64 - last as i64) }
}

static TALLY: Mutex<Option<Tally>> = Mutex::new(None);

fn with(f: impl FnOnce(&mut Tally)) {
    let mut t = TALLY.lock().unwrap_or_else(|e| e.into_inner());
    f(t.get_or_insert_with(Tally::default));
}

/// `crate::mips` `Store::leave`: a kept texture `name` of `bytes` left the store for `cause`.
#[inline]
pub(crate) fn dropped(cause: Cause, name: Name, bytes: u64) {
    if w0::on() {
        with(|t| t.dropped(cause, name, bytes));
    }
}

/// `crate::mips` `Store::enter`: a complete texture of `name` entered the store.
#[inline]
pub(crate) fn entered(name: Name) {
    if w0::on() {
        with(|t| t.entered(name));
    }
}

/// `crate::mips` `Store::find`: a change the store had nothing for asked for `name` (it is read).
#[inline]
pub(crate) fn missed(name: Name) {
    if w0::on() {
        with(|t| t.missed(name));
    }
}

/// `crate::flickerwatch::minute`: with the counters on, adds this lane's fields to the flicker
/// `line` and records the three events; off, `line` is left as it is and nothing is recorded.
pub(crate) fn minute(line: &mut String) {
    // sc-gpu-01's meta, once the black box runs (not a field of the line; off: one atomic load).
    dpi::note();
    minute_if(w0::on(), line);
    // p15-a3's fields, last, only while CMAC_AMD_DETILE_GROUP is on (off: one cached read).
    detile_group::minute(line);
    // p09-a1's fields, after p15-a3's, only while CMAC_AMD_MIP_BUDGET is on (off: one cached read).
    budget::minute(line);
}

fn minute_if(on: bool, line: &mut String) {
    if !on {
        return;
    }
    // The tally's lock is let go before the black box is written, so it stays a leaf lock (the
    // kept store takes it under its own; nothing else is taken under it).
    let events = {
        let mut t = TALLY.lock().unwrap_or_else(|e| e.into_inner());
        let t = t.get_or_insert_with(Tally::default);
        line.push_str(&t.fields());
        let events = t.events();
        t.last = t.now;
        events
    };
    for (code, aux, p) in events {
        super::event(code, aux, p);
    }
    // p15-a1's fields and events, after the kept-drop fields.
    sends::minute(line);
    // sc-everything-10's fields, after p15-a1's.
    ramp::minute(line);
    // sc-streaming-07's fields, after sc-everything-10's.
    filled::minute(line);
}

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none yet.
pub fn card_rows(_frames: f64, _rows: &mut Vec<super::CardRow>) {}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Name = [1, 2, 3];
    const B: Name = [4, 5, 6];

    #[test]
    fn off_and_on_another_card_nothing_counts_and_the_line_is_as_it_was() {
        for amd in [false, true] {
            super::super::test_card(amd, || {
                // The switch is never set in tests: off on either card.
                assert!(!w0::on());
                dropped(Cause::Limit, A, 10);
                entered(A);
                missed(A);
                let mut line = "session watch: flicker counters, ...; about 1 frames".to_owned();
                let before = line.clone();
                minute(&mut line);
                assert_eq!(line, before, "off: the flicker line is byte for byte as it was");
            });
        }
        assert!(TALLY.lock().unwrap_or_else(|e| e.into_inner()).is_none(), "off: no tally was made");
        let mut line = String::from("x");
        minute_if(false, &mut line);
        assert_eq!(line, "x");
    }

    #[test]
    fn drops_are_split_by_cause_with_their_bytes() {
        let mut t = Tally::default();
        t.dropped(Cause::Limit, A, 1 << 20);
        t.dropped(Cause::Budget, B, 3 << 20);
        t.dropped(Cause::Age, [7, 8, 9], 5);
        t.dropped(Cause::Limit, [9, 9, 9], 1 << 20);
        assert_eq!(t.now.drops, [2, 1, 1]);
        assert_eq!(t.now.drop_bytes, [2 << 20, 3 << 20, 5]);
        let [d, b, _] = t.events();
        assert_eq!(d, (EV_KEPT_DROPS, 0, [2, 1, 1, 4]));
        assert_eq!(b.2[3], (5 << 20) + 5);
    }

    #[test]
    fn only_a_drop_for_the_ceiling_asked_for_again_counts_as_asked_again() {
        let mut t = Tally::default();
        t.dropped(Cause::Limit, A, 100);
        t.dropped(Cause::Budget, B, 200);
        t.missed(B);
        assert_eq!(t.now.again, 0, "dropped for the budget: not the ceiling's");
        t.missed(A);
        t.missed(A);
        assert_eq!((t.now.again, t.now.again_bytes), (1, 100), "counted once, at the first ask");
        assert_eq!(t.now.repeat, 0, "neither name had entered the store");
    }

    #[test]
    fn a_repeat_read_is_a_miss_of_a_name_the_store_held() {
        let mut t = Tally::default();
        t.missed(A);
        assert_eq!(t.now.repeat, 0);
        t.entered(A);
        t.missed(A);
        t.missed(A);
        t.missed(B);
        assert_eq!(t.now.repeat, 2);
    }

    #[test]
    fn the_records_are_bounded() {
        let mut t = Tally::default();
        for i in 0..MOST_DROPPED as u32 + 1 {
            t.dropped(Cause::Limit, [i, 0, 0], 1);
        }
        assert_eq!((t.dropped.len(), t.emptied), (1, 1));
        for i in 0..MOST_HELD as u32 + 1 {
            t.entered([i, 1, 0]);
        }
        assert_eq!((t.held.len(), t.emptied), (1, 2));
        assert_eq!(t.events()[2].1, 2);
    }

    #[test]
    fn the_fields_say_totals_and_changes_since_the_last_line() {
        let mut t = Tally::default();
        t.dropped(Cause::Limit, A, 2 << 20);
        t.entered(B);
        t.missed(A);
        t.missed(B);
        let f = t.fields();
        assert!(f.starts_with("; kept mip textures dropped by cause (CMAC_AMD_W0_COUNTERS): for the ceiling 1 (+1), 2.0 MB;"), "{f}");
        assert!(f.contains("for the budget 0, 0.0 MB; by age 0, 0.0 MB;"), "{f}");
        assert!(f.contains("then asked for again 1 (+1), 2.0 MB;"), "{f}");
        assert!(f.ends_with("repeat reads of a name the store held before 1 (+1)"), "{f}");
        t.last = t.now;
        assert!(t.fields().contains("for the ceiling 1, 2.0 MB;"));
    }
}
