//! What survives a change since `tuning.bin` was written (the learning plan's §5 B5 identity
//! rules, design-b5b6b8 §1.3), and the DXIL rule that judges a translator change per variant.
//! Pure: every function takes the decoded file and gives it back changed.
//!
//! | Changed | What happens |
//! |---|---|
//! | the card (vendor, device, subsystem, revision) | the file starts empty |
//! | the driver | every proof back to `Checking` with no compares (a duel won and its timing dropped too); a crash becomes a suspect; an ABI refusal stays; the "off after bad ends" mark is cleared |
//! | the game's build | proofs back to `Checking`, keeping 150 compares (a duel won and its timing dropped); bad marks stay |
//! | the translator or the knob version | nothing at open (the DXIL rule, at [`made`]); the "off after bad ends" mark is cleared (a new engine build) |
//!
//! Cache: NONE.

use super::Verdict;
use super::VariantId;
use super::file::{Card, FLAG_OFF_AFTER_BAD_ENDS, Header, Tuning, VARIANT_DORMANT, VARIANT_DUEL_WON, VariantRec};

/// Compares a proof keeps over a new game build (it needs 50 fresh ones from the new inputs).
pub(crate) const KEPT_OVER_GAME: u32 = 150;
/// Runs a dormant record is kept unused.
pub(crate) const DORMANT_RUNS: u32 = 8;
/// `BadRefused` details.
pub(crate) const REFUSED_ABI: u32 = 1;
pub(crate) const REFUSED_NOT_MADE: u32 = 2;
pub(crate) const REFUSED_BUDGET: u32 = 3;
/// B3 cannot check its program (wave 3).
pub(crate) const REFUSED_NOT_CHECKABLE: u32 = 4;

/// This run's identity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Identity {
    pub card: Card,
    pub game: [u8; 32],
    pub translator: [u8; 32],
    pub knobs_version: u32,
}

impl Identity {
    /// The low 64 bits of BLAKE3 over the identity's fields (events 866 and 869).
    pub(crate) fn hash64(&self) -> u64 {
        let mut h = blake3::Hasher::new();
        h.update(b"cmac tuning identity 1");
        for v in [self.card.vendor, self.card.device, self.card.subsys, self.card.revision, self.knobs_version] {
            h.update(&v.to_le_bytes());
        }
        h.update(&self.card.driver.to_le_bytes());
        h.update(&self.game);
        h.update(&self.translator);
        let b = h.finalize();
        u64::from_le_bytes(b.as_bytes()[..8].try_into().unwrap_or_default())
    }
}

/// What [`carry`] did, for event 869 and the log.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Carried {
    /// Another card (or a file with no card): started empty.
    pub new_card: bool,
    pub new_driver: bool,
    pub new_game: bool,
    /// The translator or the knob version changed.
    pub new_engine: bool,
    /// Proofs kept as they were, proofs sent back to checking.
    pub choices_kept: u32,
    pub choices_dropped: u32,
    /// Bad marks kept, bad marks lifted.
    pub bad_kept: u32,
    pub bad_dropped: u32,
}

impl Carried {
    pub(crate) fn changed(&self) -> bool {
        self.new_card || self.new_driver || self.new_game || self.new_engine
    }
}

fn is_proof(s: Verdict) -> bool {
    matches!(s, Verdict::Passed | Verdict::Won | Verdict::Adopted | Verdict::CheckedThisRun | Verdict::Lost | Verdict::DroppedWholeFrame)
}

/// The rules of the module's table over `t`, then `t`'s header takes `now`.
pub(crate) fn carry(t: &mut Tuning, now: &Identity) -> Carried {
    let mut c = Carried::default();
    let old = t.header;
    if old.card.vendor == 0 || !old.card.same_card(&now.card) {
        c.new_card = true;
        c.choices_dropped = t.variants.iter().filter(|v| is_proof(v.state)).count() as u32;
        c.bad_dropped = t.variants.iter().filter(|v| v.state.is_bad()).count() as u32;
        *t = Tuning { header: header_of(now, Header::default()), ..Tuning::default() };
        return c;
    }
    c.new_driver = old.card.driver != now.card.driver;
    c.new_game = old.game != now.game;
    c.new_engine = old.translator != now.translator || old.knobs_version != now.knobs_version;
    for v in &mut t.variants {
        let before = v.state;
        if c.new_driver {
            match v.state {
                Verdict::BadCrashed => {
                    v.state = Verdict::Untried;
                    v.suspect = 1;
                }
                Verdict::BadRefused if v.detail == REFUSED_ABI => {}
                Verdict::Untried => {}
                _ => {
                    v.state = Verdict::Checking;
                    v.compares = 0;
                    v.scenes = 0;
                    v.runs = 0;
                    v.detail = 0;
                }
            }
        } else if c.new_game && is_proof(v.state) {
            v.state = Verdict::Checking;
            v.compares = v.compares.min(KEPT_OVER_GAME);
        }
        if (c.new_driver || c.new_game) && !v.state.is_bad() {
            // The duel is part of the proof: a win and its timing under the old driver or build
            // are not carried (review waves 0-2, carry.rs:104).
            v.flags &= !VARIANT_DUEL_WON;
            (v.orig_ns, v.var_ns, v.mad_ns, v.duel_frames) = (0, 0, 0, 0);
        }
        if is_proof(before) {
            if v.state == before { c.choices_kept += 1 } else { c.choices_dropped += 1 }
        } else if before.is_bad() {
            if v.state == before { c.bad_kept += 1 } else { c.bad_dropped += 1 }
        }
    }
    let mut h = header_of(now, old);
    if c.new_driver || c.new_engine {
        h.flags &= !FLAG_OFF_AFTER_BAD_ENDS;
        h.bad_ends = 0;
    }
    t.header = h;
    c
}

fn header_of(now: &Identity, old: Header) -> Header {
    Header { card: now.card, game: now.game, translator: now.translator, knobs_version: now.knobs_version, ..old }
}

/// What B2 may do with a variant it made: run the original, the sibling as the choice, or the
/// sibling under test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Use {
    Original,
    Sibling,
    UnderTest,
}

/// The DXIL rule, at B2's making of a sibling: the record of `(program, variant)` stands when
/// both hashes are its own; otherwise it goes dormant and a fresh `Untried` record with the
/// new hashes takes its place (a dormant record with these hashes comes back). Gives the
/// index of the live record in `t.variants`.
pub(crate) fn made(t: &mut Tuning, program: u64, variant: VariantId, orig: [u8; 16], var: [u8; 16], run: u32) -> usize {
    let same = |v: &VariantRec| v.program == program && v.variant == variant;
    let live = t.variants.iter().position(|v| same(v) && !v.dormant());
    if let Some(i) = live
        && t.variants[i].orig_dxil == [0; 16]
        && t.variants[i].dxil == [0; 16]
    {
        // A placeholder made before its code was known (a crash in its first making judged, a
        // run that asked for it and did not make it): its marks stand for this code.
        t.variants[i].orig_dxil = orig;
        t.variants[i].dxil = var;
    }
    if let Some(i) = live
        && t.variants[i].orig_dxil == orig
        && t.variants[i].dxil == var
    {
        t.variants[i].not_made = 0;
        t.variants[i].last_run = run;
        return i;
    }
    if let Some(i) = live {
        t.variants[i].flags |= VARIANT_DORMANT;
    }
    if let Some(i) = t.variants.iter().position(|v| same(v) && v.dormant() && v.orig_dxil == orig && v.dxil == var) {
        let v = &mut t.variants[i];
        v.flags &= !VARIANT_DORMANT;
        v.last_run = run;
        v.not_made = 0;
        return i;
    }
    let mut fresh = VariantRec::new(program, variant, orig, var);
    fresh.last_run = run;
    if let Some(i) = live {
        // The pack's mark goes with the variant, not with its code.
        fresh.flags |= t.variants[i].flags & super::file::VARIANT_FROM_PACK;
    }
    t.variants.push(fresh);
    t.variants.len() - 1
}

/// Drops dormant records unused for [`DORMANT_RUNS`] runs, and programs the hot listing has
/// not named for as many (a game update or a scene never visited again: review waves 0-2,
/// mod.rs:536). Their variants stay (an adopted one is still used where it runs).
pub(crate) fn age(t: &mut Tuning, run: u32) -> usize {
    let before = t.variants.len() + t.programs.len();
    t.variants.retain(|v| !(v.dormant() && run.saturating_sub(v.last_run) >= DORMANT_RUNS));
    t.programs.retain(|p| run.saturating_sub(p.last_seen_run) < DORMANT_RUNS);
    before - t.variants.len() - t.programs.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> Identity {
        Identity {
            card: Card { vendor: 0x1002, device: 0x744c, subsys: 1, revision: 0xc8, driver: 100 },
            game: [1; 32],
            translator: [2; 32],
            knobs_version: 1,
        }
    }

    fn file(states: &[(Verdict, u32)]) -> Tuning {
        let mut t = Tuning { header: header_of(&id(), Header::default()), ..Tuning::default() };
        for (i, &(s, detail)) in states.iter().enumerate() {
            let mut v = VariantRec::new(7, VariantId { knobs: i as u32 + 1, ..VariantId::default() }, [1; 16], [2; 16]);
            v.state = s;
            v.detail = detail;
            v.compares = 400;
            v.scenes = 5;
            v.runs = 3;
            t.variants.push(v);
        }
        t
    }

    #[test]
    fn carry_rules_follow_the_table() {
        let all = [
            (Verdict::Adopted, 0),
            (Verdict::Won, 0),
            (Verdict::Passed, 0),
            (Verdict::BadDifferent, 64),
            (Verdict::BadCrashed, 1),
            (Verdict::BadRefused, REFUSED_ABI),
            (Verdict::Untried, 0),
        ];
        // Nothing changed: kept.
        let mut t = file(&all);
        let c = carry(&mut t, &id());
        assert!(!c.changed());
        assert_eq!(t, file(&all));
        assert_eq!((c.choices_kept, c.bad_kept), (3, 3));
        // Another card: empty.
        let mut t = file(&all);
        let other = Identity { card: Card { device: 0x73bf, ..id().card }, ..id() };
        let c = carry(&mut t, &other);
        assert!(c.new_card && t.variants.is_empty() && t.header.card == other.card);
        // A file with no card yet (made empty) is "another card" too.
        let mut t = Tuning::default();
        assert!(carry(&mut t, &id()).new_card);
        // A new driver.
        let mut t = file(&all);
        t.header.flags = FLAG_OFF_AFTER_BAD_ENDS;
        t.header.bad_ends = 2;
        let now = Identity { card: Card { driver: 101, ..id().card }, ..id() };
        let c = carry(&mut t, &now);
        assert!(c.new_driver);
        let s: Vec<Verdict> = t.variants.iter().map(|v| v.state).collect();
        use Verdict::*;
        assert_eq!(s, [Checking, Checking, Checking, Checking, Untried, BadRefused, Untried]);
        assert_eq!(t.variants[0].compares, 0);
        assert_eq!(t.variants[4].suspect, 1, "a crash becomes a suspect");
        assert_eq!((t.header.flags & FLAG_OFF_AFTER_BAD_ENDS, t.header.bad_ends), (0, 0), "a new driver clears the off mark");
        assert_eq!(t.header.card.driver, 101);
        // A new game build: proofs back to checking with 150 compares; bad marks stay.
        let mut t = file(&all);
        let c = carry(&mut t, &Identity { game: [9; 32], ..id() });
        assert!(c.new_game && !c.new_driver);
        let s: Vec<Verdict> = t.variants.iter().map(|v| v.state).collect();
        assert_eq!(s, [Checking, Checking, Checking, BadDifferent, BadCrashed, BadRefused, Untried]);
        assert_eq!(t.variants[0].compares, KEPT_OVER_GAME);
        // A new translator: nothing at open, but the off mark is cleared.
        let mut t = file(&all);
        t.header.flags = FLAG_OFF_AFTER_BAD_ENDS;
        let c = carry(&mut t, &Identity { translator: [3; 32], ..id() });
        assert!(c.new_engine);
        assert_eq!(t.variants, file(&all).variants);
        assert_eq!(t.header.flags & FLAG_OFF_AFTER_BAD_ENDS, 0);
    }

    #[test]
    fn the_dxil_rule_keeps_a_verdict_only_for_identical_code() {
        let mut t = file(&[(Verdict::Adopted, 0)]);
        let v = t.variants[0].variant;
        // The same code: it stands.
        assert_eq!(made(&mut t, 7, v, [1; 16], [2; 16], 4), 0);
        assert_eq!(t.variants[0].state, Verdict::Adopted);
        // The variant's code changed: dormant, and a fresh record.
        let i = made(&mut t, 7, v, [1; 16], [5; 16], 5);
        assert_eq!(i, 1);
        assert!(t.variants[0].dormant());
        assert_eq!(t.variants[1].state, Verdict::Untried);
        // The original's code changed too: the fresh one goes dormant in turn.
        let i = made(&mut t, 7, v, [6; 16], [5; 16], 6);
        assert_eq!(i, 2);
        // Back to the first code (a switch turned off again): the old verdict comes back.
        let i = made(&mut t, 7, v, [1; 16], [2; 16], 7);
        assert_eq!(i, 0);
        assert_eq!((t.variants[0].state, t.variants[0].dormant()), (Verdict::Adopted, false));
        assert!(t.variants[2].dormant());
    }

    /// Review waves 0-2, live.rs:181 / mod.rs:834: a placeholder (no code yet) keeps its marks
    /// when the variant is made: it takes the code's hashes instead of going dormant.
    #[test]
    fn a_placeholder_takes_the_code_of_its_first_making() {
        let v = VariantId { knobs: 3, ..VariantId::default() };
        let mut t = Tuning::default();
        let mut p = VariantRec::new(7, v, [0; 16], [0; 16]);
        p.suspect = 1;
        p.not_made = 1;
        t.variants.push(p);
        assert_eq!(made(&mut t, 7, v, [1; 16], [2; 16], 3), 0);
        let r = t.variants[0];
        assert_eq!((t.variants.len(), r.suspect, r.not_made, r.orig_dxil, r.dxil, r.dormant()), (1, 1, 0, [1; 16], [2; 16], false));
    }

    #[test]
    fn dormant_records_age_out_after_8_runs() {
        let mut t = file(&[(Verdict::Adopted, 0), (Verdict::Lost, 0)]);
        t.variants[0].flags |= VARIANT_DORMANT;
        t.variants[0].last_run = 2;
        t.variants[1].last_run = 2;
        assert_eq!(age(&mut t, 9), 0);
        assert_eq!(age(&mut t, 10), 1);
        assert_eq!(t.variants.len(), 1);
        assert_eq!(t.variants[0].state, Verdict::Lost, "a live record never ages out");
    }

    /// Review waves 0-2, mod.rs:536: a program the listing stopped naming ages out; its
    /// variants stay.
    #[test]
    fn programs_not_listed_for_8_runs_age_out() {
        use super::super::file::ProgramRec;
        let mut t = file(&[(Verdict::Adopted, 0)]);
        t.programs = vec![ProgramRec { program: 7, last_seen_run: 2, ..ProgramRec::default() }, ProgramRec { program: 8, last_seen_run: 9, ..ProgramRec::default() }];
        assert_eq!(age(&mut t, 9), 0);
        assert_eq!(age(&mut t, 10), 1);
        assert_eq!((t.programs.len(), t.programs[0].program, t.variants.len()), (1, 8, 1));
    }

    /// Review waves 0-2, carry.rs:104: a duel won under the old driver or game build is not
    /// carried: the variant duels again.
    #[test]
    fn a_duel_win_is_not_carried_over_a_new_driver_or_game() {
        for now in [Identity { card: Card { driver: 101, ..id().card }, ..id() }, Identity { game: [9; 32], ..id() }] {
            let mut t = file(&[(Verdict::Checking, 0), (Verdict::BadRefused, REFUSED_ABI)]);
            for v in &mut t.variants {
                v.flags |= VARIANT_DUEL_WON;
                (v.orig_ns, v.var_ns, v.mad_ns, v.duel_frames) = (1000, 900, 10, 600);
            }
            carry(&mut t, &now);
            let v = t.variants[0];
            assert_eq!((v.flags & VARIANT_DUEL_WON, v.orig_ns, v.var_ns, v.mad_ns, v.duel_frames), (0, 0, 0, 0, 0));
            assert_ne!(t.variants[1].flags & VARIANT_DUEL_WON, 0, "a bad record is left as it was");
        }
        // Nothing changed: kept.
        let mut t = file(&[(Verdict::Checking, 0)]);
        t.variants[0].flags |= VARIANT_DUEL_WON;
        carry(&mut t, &id());
        assert_ne!(t.variants[0].flags & VARIANT_DUEL_WON, 0);
    }
}
