//! risk-2 remainder (the next plan's wave N1, np-n1risk 2026-12-27; `n1/risk-2.md` 5a and 5b):
//! which outputs the B3 twin compares are read back by the title's CPU, and which programs write
//! read-back memory, checked or refused.
//!
//! B3 already copies every UAV a dispatch binds, or refuses the whole check [read in code,
//! risk-2.md point 1]. What was missing is visibility: whether a check covered a read-back output
//! (the E3 class: pose and camera results the CPU reads 2-3 frames later), and whether a program
//! that writes read-back memory was ever checked at all. With `CMAC_AMD_READBACK_WRITERS` (AMD cards
//! only, off by default; diagnostic, nothing recorded or bound changes, no key moves):
//! - each check's outputs carry a read-back bit (a buffer whose host copy is a readback object, or a
//!   texture the CPU reads, `copyback::buffers`), as a mask on the check;
//! - each check that came back counts as a read-back compare when the mask is not 0, and as
//!   read-back differed when a read-back output differed;
//! - each program a bind ran while a shader write to read-back memory was noted is tallied as a
//!   read-back writer, with its checks and its refusals by reason;
//! - the limit: a shader write is noted for read-back *buffers* at every bind (`shadow`'s
//!   `gpu_writes`), but for a read-back *texture* (one the CPU reads, `copyback::buffers::kept_for`)
//!   only where a check's outputs found it (`draw/check.rs`, the check's finish): a program that
//!   writes such a texture and is never checked up to its outputs is not seen as a writer. The
//!   writers line and meta `readback.scope` say so;
//! - a full table ([`MOST_PROGRAMS`]) gives up a refused-only row for a writer; a write with no row
//!   left is counted as dropped, and any dropped write keeps a lever's default from standing;
//! - every 5 s with the tuning's minute (and at the black box's stop): the line `read-back
//!   outputs: compares N, differ D` (or `none bound`) and `read-back writers: <program> writes W,
//!   checked C (read-back compares R, differed D), refused {why: n}`; meta `readback.compares` and
//!   `readback.writers` with the same text.
//!
//! The tightened G7 gate (PLAN.md 4b, risk-2): "every checked hot program word for word, **and
//! every program the black box names as a read-back writer in the flight is checked, or named with
//! its refusal; a refused read-back writer blocks that lever's default (picdiff cannot stand in for
//! it, E3)**". [`gate`] is that rule over the tally.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::Mutex;

use super::Switch;

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_READBACK_WRITERS";

static WRITERS: Switch = Switch::new(SWITCH);

/// Whether the read-back tally is on (asked and an AMD card).
#[inline]
pub fn on() -> bool {
    WRITERS.on()
}

/// A read-back writer's tally.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Writer {
    /// Shader writes to read-back memory noted while the program was bound.
    pub writes: u64,
    /// Its checks that came back.
    pub checked: u64,
    /// Of them, those with a read-back output compared, and those where one differed.
    pub readback_compares: u64,
    pub readback_differed: u64,
    /// Its checks refused, by reason (`Unchecked`'s name).
    pub refused: BTreeMap<&'static str, u64>,
}

/// The tally: programs by container hash (0: a write with no bind of a program around it).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub writers: BTreeMap<u64, Writer>,
    /// Checks that came back with a read-back output, and those where one differed (any program).
    pub compares: u64,
    pub differed: u64,
    /// Writes of programs that found no row (the table full of writers): any blocks the default.
    pub dropped: u64,
}

/// The programs a table keeps (a few hundred at most [estimate, risk-2.md 5b]).
pub const MOST_PROGRAMS: usize = 1024;

impl Tally {
    pub const fn new() -> Self {
        Self { writers: BTreeMap::new(), compares: 0, differed: 0, dropped: 0 }
    }

    fn writer(&mut self, program: u64) -> Option<&mut Writer> {
        if !self.writers.contains_key(&program) && self.writers.len() >= MOST_PROGRAMS {
            return None;
        }
        Some(self.writers.entry(program).or_default())
    }

    /// A shader write of `program` to read-back memory. With the table full, a row that holds only
    /// refusals (no write) gives way to it; with none such, the write is counted as dropped.
    pub fn wrote(&mut self, program: u64) {
        if !self.writers.contains_key(&program) && self.writers.len() >= MOST_PROGRAMS {
            match self.writers.iter().find(|(_, w)| w.writes == 0).map(|(p, _)| *p) {
                Some(spare) => {
                    self.writers.remove(&spare);
                }
                None => {
                    self.dropped += 1;
                    return;
                }
            }
        }
        if let Some(w) = self.writer(program) {
            w.writes += 1;
        }
    }

    /// A check of `program` came back with read-back mask `mask`; `differed`: a read-back output
    /// differed. Counted for a writer only if it is one; the compares for any program.
    pub fn checked(&mut self, program: u64, mask: u8, differed: bool) {
        let rb = mask != 0;
        self.compares += u64::from(rb);
        self.differed += u64::from(rb && differed);
        if let Some(w) = self.writers.get_mut(&program) {
            w.checked += 1;
            w.readback_compares += u64::from(rb);
            w.readback_differed += u64::from(rb && differed);
        }
    }

    /// A check of `program` was refused for `why`. Kept for any program: it may write read-back
    /// memory later in the flight.
    pub fn refused(&mut self, program: u64, why: &'static str) {
        if let Some(w) = self.writer(program) {
            *w.refused.entry(why).or_default() += 1;
        }
    }
}

/// What the tightened G7 says of one read-back writer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    /// Checked, and no read-back output differed.
    Checked,
    /// A read-back output differed: the lever is out (stop rule 1).
    Differed,
    /// Never checked, only refused: blocks the lever's default (named with its refusal).
    RefusedOnly,
    /// Neither checked nor refused in the flight: blocks the default until a flight checks it.
    Unchecked,
}

/// The tightened G7 over one writer (module doc). Pure.
pub fn gate(w: &Writer) -> Gate {
    if w.readback_differed > 0 {
        Gate::Differed
    } else if w.checked > 0 {
        Gate::Checked
    } else if !w.refused.is_empty() {
        Gate::RefusedOnly
    } else {
        Gate::Unchecked
    }
}

/// Whether a lever's default may stand over these writers (only `Checked` ones, and no write
/// dropped from a full table). Pure.
pub fn default_may_stand(t: &Tally) -> bool {
    t.dropped == 0
        && t.writers.iter().filter(|(p, w)| **p != 0 && w.writes > 0).all(|(_, w)| gate(w) == Gate::Checked)
}

/// The read-back mask of a check: bit `k` where output `k` is read back. Pure.
pub fn mask(readback: impl IntoIterator<Item = bool>) -> u8 {
    readback.into_iter().enumerate().take(8).fold(0u8, |m, (k, rb)| m | (u8::from(rb) << k))
}

/// Whether an output in `mask` differed (`differing`, one per output). Pure.
pub fn readback_differed(mask: u8, differing: impl IntoIterator<Item = bool>) -> bool {
    differing.into_iter().enumerate().take(8).any(|(k, d)| d && mask & (1 << k) != 0)
}

/// The compares line. Pure.
pub fn compares_text(t: &Tally) -> String {
    if t.compares == 0 {
        "read-back outputs: none bound in a check that came back".to_owned()
    } else {
        format!("read-back outputs: compares {}, differ {}", t.compares, t.differed)
    }
}

/// The writers line (the most writes first, at most `most`). Pure.
pub fn writers_text(t: &Tally, most: usize) -> String {
    let mut rows: Vec<(&u64, &Writer)> = t.writers.iter().filter(|(_, w)| w.writes > 0).collect();
    let dropped = if t.dropped == 0 { String::new() } else { format!(" (dropped writes {}: the table was full)", t.dropped) };
    if rows.is_empty() {
        return format!("read-back writers: none{dropped}");
    }
    rows.sort_by(|a, b| b.1.writes.cmp(&a.1.writes).then(a.0.cmp(b.0)));
    let parts: Vec<String> = rows
        .iter()
        .take(most)
        .map(|(p, w)| {
            format!(
                "{} writes {}, checked {} (read-back compares {}, differed {}), refused {:?}, G7 {:?}",
                if **p == 0 { "(no program bound)".to_owned() } else { format!("{p:016x}") },
                w.writes,
                w.checked,
                w.readback_compares,
                w.readback_differed,
                w.refused,
                gate(w)
            )
        })
        .collect();
    format!("read-back writers ({}){dropped}: {}", rows.len(), parts.join("; "))
}

static TALLY: Mutex<Tally> = Mutex::new(Tally::new());

thread_local! {
    /// The program whose bind is running on this thread (0: none), while on.
    static BINDING: Cell<u64> = const { Cell::new(0) };
}

/// While a bind of `program` runs on this thread: the guard clears it again.
pub(crate) struct Binding(u64);

impl Drop for Binding {
    fn drop(&mut self) {
        BINDING.set(self.0);
    }
}

/// A bind of `program` begins on this thread (only while on).
pub(crate) fn binding(program: u64) -> Binding {
    Binding(BINDING.replace(program))
}

/// A shader write to read-back memory was noted (`shadow::Shadow::gpu_writes`; only while on).
pub(crate) fn wrote() {
    let program = BINDING.get();
    TALLY.lock().unwrap_or_else(|e| e.into_inner()).wrote(program);
}

/// A check's outputs hold a texture the title's CPU reads (`draw/check.rs`; only while on): the
/// program is a read-back writer (module doc: the one place a texture write is seen).
pub(crate) fn wrote_texture(program: u64) {
    TALLY.lock().unwrap_or_else(|e| e.into_inner()).wrote(program);
}

/// What the tally sees (module doc, the limit).
pub const SCOPE: &str = "buffers at every bind; textures only where a check's outputs found them";

/// A check came back (`tune::check::poll`; only while on).
pub(crate) fn checked(program: u64, mask: u8, differed: bool) {
    TALLY.lock().unwrap_or_else(|e| e.into_inner()).checked(program, mask, differed);
}

/// A check was refused (`draw/check.rs`; only while on).
pub(crate) fn refused(program: u64, why: &'static str) {
    TALLY.lock().unwrap_or_else(|e| e.into_inner()).refused(program, why);
}

/// The writers a line names.
const LINE_WRITERS: usize = 16;

/// The tuning's minute or the black box's stop: the two lines and the metas, while on.
pub fn say() {
    if !on() {
        return;
    }
    let t = TALLY.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let compares = compares_text(&t);
    let writers = writers_text(&t, LINE_WRITERS);
    tracing::info!("{compares} ({SWITCH})");
    tracing::info!("{writers} (G7: a refused or unchecked read-back writer blocks a lever's default; seen: {SCOPE}; {SWITCH})");
    super::meta("readback.compares", &compares);
    super::meta("readback.writers", &writers);
    super::meta("readback.scope", SCOPE);
    super::meta("readback.default_may_stand", if default_may_stand(&t) { "yes" } else { "no" });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mask_and_its_differences() {
        assert_eq!(mask([false, true, false, true]), 0b1010);
        assert_eq!(mask([true; 10]), 0xff);
        assert!(readback_differed(0b10, [false, true]));
        assert!(!readback_differed(0b10, [true, false]));
        assert!(!readback_differed(0, [true, true]));
    }

    #[test]
    fn checks_count_for_writers_and_compares_for_all() {
        let mut t = Tally::new();
        t.wrote(7);
        t.wrote(7);
        t.checked(7, 0b1, false);
        t.checked(7, 0b1, true);
        t.checked(9, 0b10, false);
        t.checked(9, 0, true);
        assert_eq!(t.compares, 3);
        assert_eq!(t.differed, 1);
        let w = &t.writers[&7];
        assert_eq!((w.writes, w.checked, w.readback_compares, w.readback_differed), (2, 2, 2, 1));
        // A program that never wrote read-back memory is not a writer.
        assert!(!t.writers.contains_key(&9));
    }

    #[test]
    fn the_tightened_g7() {
        let mut w = Writer { writes: 1, ..Writer::default() };
        assert_eq!(gate(&w), Gate::Unchecked);
        w.refused.insert("ByAddress", 2);
        assert_eq!(gate(&w), Gate::RefusedOnly);
        w.checked = 1;
        assert_eq!(gate(&w), Gate::Checked);
        w.readback_differed = 1;
        assert_eq!(gate(&w), Gate::Differed);

        let mut t = Tally::new();
        t.wrote(1);
        t.checked(1, 1, false);
        assert!(default_may_stand(&t));
        t.wrote(2);
        t.refused(2, "TooBig");
        assert!(!default_may_stand(&t), "a refused read-back writer blocks the default");
        // A write with no program bound names no lever.
        let mut u = Tally::new();
        u.wrote(0);
        assert!(default_may_stand(&u));
    }

    #[test]
    fn a_refusal_before_any_write_is_kept() {
        let mut t = Tally::new();
        t.refused(5, "Other");
        t.wrote(5);
        assert_eq!(gate(&t.writers[&5]), Gate::RefusedOnly);
    }

    #[test]
    fn the_table_is_bounded_and_a_dropped_write_blocks_the_default() {
        let mut t = Tally::new();
        for p in 1..=(MOST_PROGRAMS as u64 + 10) {
            t.wrote(p);
            t.checked(p, 1, false);
        }
        assert_eq!(t.writers.len(), MOST_PROGRAMS);
        assert_eq!(t.dropped, 10);
        assert!(!default_may_stand(&t), "a writer the table could not keep counts as unchecked");
    }

    #[test]
    fn refusals_of_programs_that_never_write_give_way_to_a_writer() {
        let mut t = Tally::new();
        for p in 1..=(MOST_PROGRAMS as u64) {
            t.refused(p, "Other");
        }
        assert_eq!(t.writers.len(), MOST_PROGRAMS);
        let writer = MOST_PROGRAMS as u64 + 1;
        t.wrote(writer);
        assert_eq!(t.dropped, 0);
        assert_eq!(t.writers.len(), MOST_PROGRAMS);
        assert_eq!(gate(&t.writers[&writer]), Gate::Unchecked);
        assert!(!default_may_stand(&t), "the unchecked writer blocks the default");
    }

    #[test]
    fn a_binding_is_cleared_when_its_guard_goes() {
        {
            let _outer = binding(3);
            {
                let _inner = binding(4);
                assert_eq!(BINDING.get(), 4);
            }
            assert_eq!(BINDING.get(), 3);
        }
        assert_eq!(BINDING.get(), 0);
    }

    #[test]
    fn off_another_card_it_is_off() {
        super::super::test_card(false, || assert!(!on()));
    }
}
