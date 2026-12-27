//! risk-3 (the next plan's wave N1, np-n1risk 2026-12-27): the soak mode and its attribution rule.
//!
//! `CMAC_AMD_SOAK` (AMD cards only, off by default) marks a run as a soak: one 15-minute Benchmark
//! flown with `CMAC_D3D12_DRED=hw` before any area-2 or list-shape default is turned on. DRED costs
//! about 0.8 ms a frame [estimate, PLAN.md 4a], so a soak's times are never judged; it answers one
//! question: does the card stay up, and if not, what was it doing.
//!
//! While on, the run keeps (nothing changes in what is recorded or bound):
//! - the last host pipeline whose creation ended (its name and shaders, as `pipeline::blobs` lists
//!   them, and when), from `pipeline::blobs`'s creation guard;
//! - the last shader replacement handed out (hash, stage, when), from `crate::shader_replace`'s
//!   `apply` and `without_translation` (where a replacement is really used, not its lookups);
//! - on a lost card, the pipelines of each list the runtime's breadcrumbs say stopped part way
//!   (`host::removal_data`; with `hw` the runtime keeps no marker texts, so the list's pipelines
//!   are the nearest name it has).
//!
//! On a lost card ([`removal_note`], from `crate::blackbox::failed`): the black box's loss note
//! gets a `soak:` paragraph and the meta `soak.attribution` its verdict word; the log says it.
//! At the black box's stop with no loss: meta `soak.result` = `no device loss over M min`.
//! At its start: meta `soak.mode` (the DRED mode and a warning where it is not `hw`).
//!
//! # The attribution rule (risk-3; R9 and stop rule 5 of PLAN.md section 7)
//!
//! 1. A crash (not a lost card) is matched first against the known title fault (risk-4's
//!    `known title fault:` line in the crash report). A match is the title's, never a switch's.
//!    A host failure that is no lost card (`crate::host` ended the run with no device removal: a
//!    failed create, E_INVALIDARG) gets the verdict `not-a-lost-card`: it names no program, counts
//!    against no switch, and the run's `soak.result` says the run ended on it (no soak pass).
//! 2. A lost card is read from the soak note, in this order ([`attribute`]):
//!    - `in-flight`: the breadcrumbs name a list that stopped part way (at least one of its
//!      commands done; a list queued but never started is not one). The programs of that list
//!      (its pipelines) are the suspects; any of them on a switch's armed list (an overhauled,
//!      replaced or tuned program) goes to that switch's refused list.
//!    - `just-made`: no stopped list, but a pipeline's creation ended within [`RECENT_MS`] of the
//!      loss: that pipeline is the suspect (a first use racing its compile).
//!    - `just-replaced`: as `just-made`, for a replacement handed out within [`RECENT_MS`].
//!    - `no-breadcrumbs`: DRED was not on (`CMAC_D3D12_DRED` unset): nothing can be named; the
//!      soak is flown again with `hw`. It does not count as a soak.
//!    - `unmatched`: breadcrumbs on and nothing named.
//! 3. Every lost card counts against every AMD switch that was on ([`switches_on_in`], listed in
//!    the note), whatever the verdict: two lost cards with a switch on stop that switch (stop rule
//!    5). A named program goes to the refused list at the first loss.
//! 4. A soak passes only as `no device loss over 15 min` with DRED `hw` (meta `soak.result` and
//!    `soak.mode`). A soak with any other DRED mode is no soak.

use std::sync::Mutex;

use super::Switch;

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_SOAK";

static SOAK: Switch = Switch::new(SWITCH);

/// Whether the soak is on (asked and an AMD card).
#[inline]
pub fn on() -> bool {
    SOAK.on()
}

/// How close to the loss a pipeline made or a replacement taken is named as the suspect.
pub const RECENT_MS: u64 = 2_000;

/// The minutes a soak lasts to pass.
pub const SOAK_MINUTES: u64 = 15;

/// `CMAC_D3D12_DRED`'s mode for the rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dred {
    Off,
    /// `CMAC_D3D12_DRED=1`: the layer's notes of every program too.
    Notes,
    /// `CMAC_D3D12_DRED=hw`: the runtime's data alone (the soak's mode).
    Hw,
}

impl Dred {
    pub fn now() -> Self {
        match (crate::host::dred_on(), crate::host::dred_hw_on()) {
            (true, _) => Self::Notes,
            (false, true) => Self::Hw,
            (false, false) => Self::Off,
        }
    }

    pub const fn word(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Notes => "notes",
            Self::Hw => "hw",
        }
    }
}

/// What the run knew at the loss.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub dred: Option<Dred>,
    /// The removal text names a list that stopped part way.
    pub stopped: bool,
    /// The removal text names a page fault.
    pub page_fault: bool,
    /// The last pipeline made: its name, and how long before the loss (ms).
    pub made: Option<(String, u64)>,
    /// The last replacement taken: `hash stage`, and how long before the loss (ms).
    pub replacement: Option<(String, u64)>,
    /// The AMD switches on.
    pub switches: Vec<String>,
}

/// The rule's verdict on a lost card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    InFlight,
    JustMade,
    JustReplaced,
    NoBreadcrumbs,
    Unmatched,
    /// A host failure with no device removal (rule 1): not a lost card.
    NotLostCard,
}

impl Verdict {
    pub const fn word(self) -> &'static str {
        match self {
            Self::InFlight => "in-flight",
            Self::JustMade => "just-made",
            Self::JustReplaced => "just-replaced",
            Self::NoBreadcrumbs => "no-breadcrumbs",
            Self::Unmatched => "unmatched",
            Self::NotLostCard => "not-a-lost-card",
        }
    }

    /// Whether the verdict names a program (which then goes to the refused list).
    pub const fn names_program(self) -> bool {
        matches!(self, Self::InFlight | Self::JustMade | Self::JustReplaced)
    }

    /// Whether the loss counts against the switches on (rule 3: always, for a lost card; never
    /// for a failure that is none, rule 1).
    pub const fn counts_against_switches(self) -> bool {
        !matches!(self, Self::NotLostCard)
    }
}

/// The verdict on a host failure: `removed` whether the card was lost (`crate::host`'s
/// `card_removed`), then the rule over the facts. Pure.
pub fn verdict_for(removed: bool, f: &Facts) -> Verdict {
    if removed { attribute(f) } else { Verdict::NotLostCard }
}

/// The rule (module doc, point 2). Pure.
pub fn attribute(f: &Facts) -> Verdict {
    let recent = |x: &Option<(String, u64)>| x.as_ref().is_some_and(|(_, ms)| *ms <= RECENT_MS);
    if matches!(f.dred, None | Some(Dred::Off)) {
        // (A pipeline made just before still says something, but the soak is no soak without DRED.)
        return Verdict::NoBreadcrumbs;
    }
    if f.stopped {
        Verdict::InFlight
    } else if recent(&f.made) {
        Verdict::JustMade
    } else if recent(&f.replacement) {
        Verdict::JustReplaced
    } else {
        Verdict::Unmatched
    }
}

/// Whether an environment value turns a switch off (an off word, or empty). Pure.
fn off_word(value: &str) -> bool {
    let v = value.trim();
    let v = v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(v).trim();
    v.is_empty() || ["0", "off", "false", "no"].iter().any(|w| v.eq_ignore_ascii_case(w))
}

/// The AMD switches on in `env` (name, value): every `CMAC_AMD_*` set to a value that is not an
/// off word (a list counts as on), and every one of `defaults` left unset. Sorted. Pure.
pub fn switches_on_in(env: &[(String, String)], defaults: &[&str]) -> Vec<String> {
    let mut on: Vec<String> = env
        .iter()
        .filter(|(n, v)| n.starts_with(super::PREFIX) && n != SWITCH && !off_word(v))
        .map(|(n, _)| n.clone())
        .collect();
    for d in defaults {
        if !env.iter().any(|(n, _)| n == d) {
            on.push((*d).to_owned());
        }
    }
    on.sort();
    on.dedup();
    on
}

fn switches_on() -> Vec<String> {
    let env: Vec<(String, String)> = std::env::vars().collect();
    switches_on_in(&env, super::AMD_DEFAULT_ON)
}

/// The text `host::removal_data` writes for each list with commands left (done of count).
const STOPPED_AT: &str = "a list stopped at command ";

/// The facts read from the removal text `what` (as `host::fail_with` writes it): a list that
/// stopped part way (one with at least one command done; `done` 0 is a list queued but never
/// started), and a page fault. Pure.
pub fn read_removal(what: &str) -> (bool, bool) {
    let stopped = what.match_indices(STOPPED_AT).any(|(at, _)| {
        let rest = &what[at + STOPPED_AT.len()..];
        let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        rest[..digits].parse::<u64>().is_ok_and(|done| done > 0)
    });
    (stopped, what.contains("page fault at"))
}

/// The soak paragraph of the loss note. Pure.
pub fn note_text(f: &Facts, v: Verdict) -> String {
    let age = |x: &Option<(String, u64)>| match x {
        Some((name, ms)) => format!("{name} ({ms} ms before)"),
        None => "none".to_owned(),
    };
    format!(
        "soak: verdict {} (dred {}; a list stopped part way: {}; page fault: {}); last pipeline made: {}; \
         last replacement taken: {}; AMD switches on: {}; rule: {} (CMAC_AMD_SOAK, risk-3)",
        v.word(),
        f.dred.map_or("unknown", Dred::word),
        if f.stopped { "yes" } else { "no" },
        if f.page_fault { "yes" } else { "no" },
        age(&f.made),
        age(&f.replacement),
        if f.switches.is_empty() { "none".to_owned() } else { f.switches.join(",") },
        match v {
            Verdict::InFlight => "the stopped list's programs are the suspects; armed ones go to the refused list",
            Verdict::JustMade => "the pipeline just made is the suspect",
            Verdict::JustReplaced => "the replacement just taken is the suspect",
            Verdict::NoBreadcrumbs => "nothing can be named: fly the soak again with CMAC_D3D12_DRED=hw",
            Verdict::Unmatched => "nothing named: counts against every switch on (two stop it)",
            Verdict::NotLostCard => "a host failure with no device removal: not a lost card, counts against no switch",
        },
    )
}

/// The last pipeline made and the last replacement taken, with when (`host::now_us`).
struct Last {
    made: Option<(String, u64)>,
    replacement: Option<(String, u64)>,
}

static LAST: Mutex<Last> = Mutex::new(Last { made: None, replacement: None });

/// A host pipeline's creation ended (`pipeline::blobs`): `what` load or make, `name` its name and
/// shaders. Only while on.
pub(crate) fn made(what: &str, name: &str) {
    let at = crate::host::now_us();
    LAST.lock().unwrap_or_else(|e| e.into_inner()).made = Some((format!("{what} {name}"), at));
}

/// A shader replacement was handed out (`crate::shader_replace`). Only while on.
pub(crate) fn replacement(hash: &str, stage: &str) {
    let at = crate::host::now_us();
    LAST.lock().unwrap_or_else(|e| e.into_inner()).replacement = Some((format!("{hash} {stage}"), at));
}

/// The meta keys.
pub const META_MODE: &str = "soak.mode";
pub const META_RESULT: &str = "soak.result";
pub const META_ATTRIBUTION: &str = "soak.attribution";

/// The run's start (when the black box began), for the minutes of [`before_bb_stop`].
static STARTED_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static LOST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether a run in DRED mode `dred` is a soak at all (rule 4). Pure.
pub const fn is_soak(dred: Dred) -> bool {
    matches!(dred, Dred::Hw)
}

/// Whether a run of `minutes` with no loss passes as a soak (rule 4). Pure.
pub const fn soak_passed(minutes: u64, dred: Dred) -> bool {
    is_soak(dred) && minutes >= SOAK_MINUTES
}

/// Whether a run with no loss passes as a soak; `failed`: it ended on a host failure that was no
/// lost card (rule 1: no pass). Pure.
pub const fn run_passed(minutes: u64, dred: Dred, failed: bool) -> bool {
    !failed && soak_passed(minutes, dred)
}

/// The mode's meta text. Pure.
pub fn mode_text(dred: Dred) -> String {
    match dred {
        _ if is_soak(dred) => format!("on, dred hw ({SOAK_MINUTES} min Benchmark; times not judged)"),
        other => format!("on, dred {} (no soak: a soak flies with CMAC_D3D12_DRED=hw)", other.word()),
    }
}

/// The black box started (`crate::blackbox::start`): while on, `soak.mode`.
pub fn at_bb_start() {
    if !on() {
        return;
    }
    STARTED_US.store(crate::host::now_us(), std::sync::atomic::Ordering::Relaxed);
    let dred = Dred::now();
    let text = mode_text(dred);
    if dred == Dred::Hw {
        tracing::info!("soak: {text} (CMAC_AMD_SOAK)");
    } else {
        tracing::warn!("soak: {text} (CMAC_AMD_SOAK)");
    }
    super::meta(META_MODE, &text);
}

/// The result's meta text with no loss; `failed`: the run ended on a host failure that was no
/// lost card (rule 1: no soak pass, whatever its minutes). Pure.
pub fn result_text(minutes: u64, dred: Dred, failed: bool) -> String {
    let passed = run_passed(minutes, dred, failed);
    format!(
        "no device loss over {minutes} min (dred {}; {})",
        dred.word(),
        if failed {
            "the run ended on a host failure that was not a lost card: not a whole soak"
        } else if passed {
            "a soak passed"
        } else {
            "not a whole soak"
        }
    )
}

/// The run ended on a host failure that was no lost card ([`removal_note`]).
static FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Before the black box's stop: while on and with no loss, `soak.result`.
pub fn before_bb_stop() {
    use std::sync::atomic::Ordering::Relaxed;
    if !on() || LOST.load(Relaxed) {
        return;
    }
    let minutes = crate::host::now_us().saturating_sub(STARTED_US.load(Relaxed)) / 60_000_000;
    let text = result_text(minutes, Dred::now(), FAILED.load(Relaxed));
    tracing::info!("soak: {text} (CMAC_AMD_SOAK)");
    super::meta(META_RESULT, &text);
}

/// The host GPU failed (`crate::blackbox::failed`, `what` the report): while on, the soak
/// paragraph for the note (said in the log, its verdict as meta); `None` while off. Only a lost
/// card (`crate::host::card_removed`) is attributed and marks the run lost; any other failure is
/// `not-a-lost-card` (rule 1).
pub fn removal_note(what: &str) -> Option<String> {
    use std::sync::atomic::Ordering::Relaxed;
    if !on() {
        return None;
    }
    let removed = crate::host::card_removed();
    if removed {
        LOST.store(true, Relaxed);
    } else {
        FAILED.store(true, Relaxed);
    }
    let now = crate::host::now_us();
    let (made, replacement) = {
        let last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let aged = |x: &Option<(String, u64)>| x.as_ref().map(|(n, at)| (n.clone(), now.saturating_sub(*at) / 1000));
        (aged(&last.made), aged(&last.replacement))
    };
    let (stopped, page_fault) = read_removal(what);
    let facts = Facts { dred: Some(Dred::now()), stopped, page_fault, made, replacement, switches: switches_on() };
    let verdict = verdict_for(removed, &facts);
    let text = note_text(&facts, verdict);
    if removed {
        tracing::error!("device removal: {text}");
    } else {
        tracing::error!("host failure (no device removal): {text}");
    }
    super::meta(META_ATTRIBUTION, verdict.word());
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts { dred: Some(Dred::Hw), ..Facts::default() }
    }

    #[test]
    fn breadcrumbs_first_then_the_recent_pipeline_then_the_replacement() {
        let mut f = facts();
        f.stopped = true;
        f.made = Some(("make x".into(), 5));
        assert_eq!(attribute(&f), Verdict::InFlight);
        f.stopped = false;
        assert_eq!(attribute(&f), Verdict::JustMade);
        f.made = Some(("make x".into(), RECENT_MS + 1));
        f.replacement = Some(("abcd compute".into(), RECENT_MS));
        assert_eq!(attribute(&f), Verdict::JustReplaced);
        f.replacement = Some(("abcd compute".into(), RECENT_MS + 1));
        assert_eq!(attribute(&f), Verdict::Unmatched);
    }

    #[test]
    fn without_dred_nothing_is_named() {
        let mut f = facts();
        f.dred = Some(Dred::Off);
        f.stopped = true;
        f.made = Some(("make x".into(), 0));
        assert_eq!(attribute(&f), Verdict::NoBreadcrumbs);
        f.dred = None;
        assert_eq!(attribute(&f), Verdict::NoBreadcrumbs);
        // The layer's notes count as breadcrumbs too.
        f.dred = Some(Dred::Notes);
        assert_eq!(attribute(&f), Verdict::InFlight);
    }

    #[test]
    fn every_loss_counts_and_only_some_name_a_program() {
        for v in [Verdict::InFlight, Verdict::JustMade, Verdict::JustReplaced, Verdict::NoBreadcrumbs, Verdict::Unmatched] {
            assert!(v.counts_against_switches());
        }
        assert!(Verdict::InFlight.names_program() && Verdict::JustMade.names_program() && Verdict::JustReplaced.names_program());
        assert!(!Verdict::Unmatched.names_program() && !Verdict::NoBreadcrumbs.names_program());
    }

    #[test]
    fn the_switches_on_are_set_ones_not_off_and_unset_defaults() {
        let env = |pairs: &[(&str, &str)]| pairs.iter().map(|(n, v)| ((*n).to_owned(), (*v).to_owned())).collect::<Vec<_>>();
        let e = env(&[
            ("CMAC_AMD_A", "1"),
            ("CMAC_AMD_B", "0"),
            ("CMAC_AMD_C", "36f04a4ed0ad1d9b"),
            ("CMAC_AMD_D", " \"off\" "),
            ("CMAC_AMD_DEF2", "0"),
            ("CMAC_AMD_SOAK", "1"),
            ("CMAC_OTHER", "1"),
        ]);
        assert_eq!(switches_on_in(&e, &["CMAC_AMD_DEF1", "CMAC_AMD_DEF2"]), ["CMAC_AMD_A", "CMAC_AMD_C", "CMAC_AMD_DEF1"]);
    }

    #[test]
    fn the_removal_text_is_read_for_a_stopped_list_and_a_fault() {
        assert_eq!(read_removal("x; page fault at 0x1; a list stopped at command 3 of 9 (op 5)"), (true, true));
        assert_eq!(read_removal("x; no breadcrumbs"), (false, false));
    }

    #[test]
    fn a_list_queued_but_never_started_is_no_stopped_list() {
        assert_eq!(read_removal("x; a list stopped at command 0 of 9 (op 5), its pipelines []"), (false, false));
        assert!(read_removal("a list stopped at command 0 of 4 (op 1); a list stopped at command 2 of 9 (op 3)").0);
        assert!(!read_removal("a list stopped at command  of 9").0);
        let mut f = facts();
        f.stopped = read_removal("a list stopped at command 0 of 9 (op 5)").0;
        assert_eq!(attribute(&f), Verdict::Unmatched);
    }

    #[test]
    fn a_host_failure_with_no_removal_is_no_lost_card() {
        let mut f = facts();
        f.stopped = true;
        let v = verdict_for(false, &f);
        assert_eq!(v, Verdict::NotLostCard);
        assert!(!v.counts_against_switches() && !v.names_program());
        assert_eq!(verdict_for(true, &f), Verdict::InFlight);
        // Such a run is no soak pass, however long.
        assert!(!run_passed(SOAK_MINUTES, Dred::Hw, true));
        assert!(run_passed(SOAK_MINUTES, Dred::Hw, false));
    }

    #[test]
    fn a_soak_passes_only_whole_and_with_hw() {
        assert!(soak_passed(15, Dred::Hw));
        assert!(!soak_passed(14, Dred::Hw));
        assert!(!soak_passed(20, Dred::Notes) && !soak_passed(20, Dred::Off));
        assert!(is_soak(Dred::Hw) && !is_soak(Dred::Notes) && !is_soak(Dred::Off));
    }

    #[test]
    fn off_another_card_it_is_off() {
        assert!(!super::super::on_for(true, false));
        super::super::test_card(false, || assert!(!on()));
    }
}
