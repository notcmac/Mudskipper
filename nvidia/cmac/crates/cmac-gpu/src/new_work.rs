//! The learning library and the self-tuning shaders (2026-12-23, the learning plan's §0b and
//! §2.2): one place that answers "is this part on in this run, and why". Every part, the
//! translator's key code and the black box read it; nothing else reads the parts' switches.
//!
//! The parts, each with one switch, the same name on every card: the automatic group-memory
//! trim (`CMAC_LDS_AUTO_TRIM`), the learning library (`CMAC_LIBRARY`, with its loading ahead,
//! `CMAC_LIBRARY_PREFETCH`), the learned constants (`CMAC_CONST_LEARN`), the self-tuning
//! shaders (`CMAC_TUNE`) and their pixel programs (`CMAC_TUNE_DRAWS`, the plan's §5b).
//!
//! Who decides, in order:
//! 0. the launcher's master toggle "Adaptive Engine" (`CMAC_ADAPTIVE`, 2026-12-23): `0` turns
//!    every part off and wins over everything ([`Why::AdaptiveOff`]); `1` on a card that is not
//!    AMD's acts as `CMAC_NVIDIA_NEW_WORK`; `1` on an AMD card and unset change nothing;
//! 1. the part's own switch, given in the environment (its row in F1 or the launcher puts it
//!    there);
//! 2. its group's row (`cmac-hle` `settings::groups`), when the player turned the group off;
//! 3. the held-back list of the card's maker: `NOT_YET_ON_AMD` on an AMD card (a part waits
//!    there until its gate passed), `NOT_YET_ON_NVIDIA` on every other card (until a tester
//!    tried it there); `CMAC_AMD_NEW_WORK=1` / `CMAC_NVIDIA_NEW_WORK=1` put the maker's list on;
//! 4. else on.
//!
//! The lists are `settings::groups`' own (one place to delete a line when a gate passes): it
//! hands them here ([`use_lists`]) and writes nothing into the environment for these parts on
//! any card, so another card's environment stays as the release before had it and the black
//! box's reason is "not AMD", not "switch". Before the lists are handed over (a test, a tool
//! that does not read the settings) every part counts as held on every card: off.
//!
//! Resolved once at the host device ([`resolve_at_host`], `crate::host` right after the
//! translator is told the vendor, before any translation is keyed), and by the command line's
//! translation without a device. The library opens before the device: [`on_before_host`] asks
//! the same rule with the card [`crate::hwinfo::amd_card`] finds then.
//!
//! Cache: NONE. This file is no translator source; the translator gets the bits from here.
//!
//! The switches and their plans (`AGENTS.md`: "promote it to default or remove it"):
//! - `CMAC_LIBRARY` (`1` / `0` / `nodetiled`): AMD default after Gate A; `nodetiled` removed at
//!   2.4 if unused. `CMAC_LIBRARY_PREFETCH` (`1` / `0`): held with the library; removed at 2.4
//!   if unused.
//! - `CMAC_TUNE` (`0` / `saved` / `1` / `session`): `1` the AMD default after Gate B; stays (the
//!   player's three words; `session` is the launcher's handshake). `nosearch` (testers: `1`
//!   without the rewrite search, the plan's §6c, [`tune_search_off`]) is removed two releases
//!   after the search is on by default with no `BAD` reports.
//! - `CMAC_CONST_LEARN` (`1` / `0`): AMD default after Gate C; folded into `CMAC_TUNE` once both
//!   makers have it on.
//! - `CMAC_TUNE_DRAWS` (`1` / `0`): the self-tuning's pixel programs (§5b); nothing without
//!   `CMAC_TUNE` (then off, "missing what it needs"). Held on both makers until Gate B-px; folded
//!   into `CMAC_TUNE` (removed) once it is on by default on both makers. On an AMD card "Tune my
//!   PC" (`CMAC_TUNE=session`) turns it on by itself ([`Why::Session`], 2026-12-24): the session
//!   is the only mode that checks and duels pixel programs at all, and its flights are the
//!   standing proof Gate B-px waits for. Typed by hand (`0` or `1`) it wins; its group's row off
//!   keeps it off; quiet play (`1`, `saved`) never gets it by this rule. On every other card it
//!   is on only typed by hand: neither the session, `CMAC_NVIDIA_NEW_WORK` nor "Adaptive Engine"
//!   on puts it on there until it was tried there.
//! - `CMAC_LDS_AUTO_TRIM` (`1` / `0`): AMD default after the standing check; removed (the pass
//!   always runs) after two releases with no trim report.
//! - `CMAC_NVIDIA_NEW_WORK` (`1` / unset): ignored on an AMD card; removed when
//!   `NOT_YET_ON_NVIDIA` is empty.
//! - `CMAC_ADAPTIVE` (`1` / `0` / unset): the launcher's "Adaptive Engine" master toggle (on by
//!   default on Radeon, off on other cards). It stays: it is the player's switch for the whole.

use std::ffi::OsString;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering::Relaxed};

/// The switch that puts the held-back list of an AMD card on (`settings::groups::AMD_ALL`).
pub const AMD_ALL: &str = "CMAC_AMD_NEW_WORK";
/// The switch that puts the held-back list of every other card on
/// (`settings::groups::NVIDIA_ALL`). Ignored on an AMD card.
pub const NVIDIA_ALL: &str = "CMAC_NVIDIA_NEW_WORK";
/// The launcher's master toggle "Adaptive Engine" (`settings::groups::ADAPTIVE`): `0` every part
/// off ([`Why::AdaptiveOff`]); `1` on a card that is not AMD's as [`NVIDIA_ALL`]; else nothing.
pub const ADAPTIVE: &str = "CMAC_ADAPTIVE";

/// A part of the learning-and-tuning work. Its number is its bit in [`bits`] (the translator's
/// order: C2, A, C1, B).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Part {
    /// C2: the automatic group-memory trim (a translator pass for every program).
    LdsTrim = 0,
    /// A: the learning library (the streamed data's store learns, evicts, maps areas).
    Library = 1,
    /// C1: learned constants (per program; brings B's machinery with it, without B's knobs).
    ConstLearn = 2,
    /// B: the self-tuning shaders (per program).
    Tune = 3,
    /// A4: the library's loading ahead, a sub-part of [`Part::Library`]: never on without it.
    LibraryPrefetch = 4,
    /// B's pixel programs (§5b, B2g-B4g): graphics siblings, their checks and duels. Its own
    /// switch until Gate B-px (Q15), and never on without [`Part::Tune`].
    TuneDraws = 5,
}

impl Part {
    /// The parts with a switch of their own in `settings::groups::TABLE` and the held-back lists.
    pub const ALL: [Part; 5] = [Part::LdsTrim, Part::Library, Part::ConstLearn, Part::Tune, Part::TuneDraws];
    /// Every part, the sub-parts too.
    pub const EVERY: [Part; 6] = [Part::LdsTrim, Part::Library, Part::ConstLearn, Part::Tune, Part::LibraryPrefetch, Part::TuneDraws];

    /// Its switch.
    pub const fn switch(self) -> &'static str {
        match self {
            Part::LdsTrim => "CMAC_LDS_AUTO_TRIM",
            Part::Library => "CMAC_LIBRARY",
            Part::ConstLearn => "CMAC_CONST_LEARN",
            Part::Tune => "CMAC_TUNE",
            Part::LibraryPrefetch => "CMAC_LIBRARY_PREFETCH",
            Part::TuneDraws => "CMAC_TUNE_DRAWS",
        }
    }

    /// Its bit in [`bits`].
    pub const fn bit(self) -> u8 {
        1 << self as u8
    }

    /// The words its switch takes (`cmac_core::switch::word`): the usual on and off words, and
    /// the part's own. Any other value is ignored with a warning: the part keeps its default.
    const fn words(self) -> &'static [&'static str] {
        match self {
            Part::Library => &["1", "on", "true", "yes", "0", "off", "false", "no", "nodetiled"],
            Part::Tune => &["1", "on", "true", "yes", "0", "off", "false", "no", "saved", "session", "nosearch"],
            _ => SWITCH_WORDS,
        }
    }

    /// The part whose own switch is `name` (the five of [`Part::ALL`]).
    pub fn of_switch(name: &str) -> Option<Part> {
        Part::ALL.into_iter().find(|p| p.switch() == name)
    }
}

const SWITCH_WORDS: &[&str] = &["1", "on", "true", "yes", "0", "off", "false", "no"];
/// A part's reason in [`Decided::why`] and [`WHY`]: 4 bits (codes 0-9).
const WHY_BITS: u32 = 0b1111;
const WHY_WIDTH: u32 = 4;
const OFF_WORDS: [&str; 4] = ["0", "off", "false", "no"];

/// Why a part came out on or off. The code is the black box's (`learn_why`, event 860).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Why {
    /// Not resolved yet.
    NotRead = 0,
    /// Held: the card is not AMD's, and the part is in `NOT_YET_ON_NVIDIA`.
    NotAmd = 1,
    /// A switch said so: the part's own, its group's row, or `CMAC_AMD_NEW_WORK` on an AMD card.
    Switch = 2,
    /// The card's default: on, the part is in no held-back list of this card's maker.
    Default = 3,
    /// `CMAC_NVIDIA_NEW_WORK` put it on, on a card that is not AMD's.
    NvidiaAll = 4,
    /// Off after crashes (the tuning's safety, B8).
    OffAfterCrashes = 5,
    /// Off: it needs what is missing (an unknown game build, or C1 without B's machinery).
    Missing = 6,
    /// Held: an AMD card, and the part is in `NOT_YET_ON_AMD` until its gate passed.
    AwaitingGate = 7,
    /// Off: the launcher's "Adaptive Engine" is off (`CMAC_ADAPTIVE=0`), which wins over
    /// everything. (Event 860's why fields are 3 bits: there it is 2 "switch" with `shader_opt`
    /// bit 60 set, [`shader_opt_bits`].)
    AdaptiveOff = 8,
    /// On by "Tune my PC" (`CMAC_TUNE_DRAWS` only, AMD only): `CMAC_TUNE=session` with nothing
    /// typed for the pixel tuning. (Event 860's 3-bit why: 2 "switch" with `shader_opt` bit 62.)
    Session = 9,
}

impl Why {
    fn of_code(code: u8) -> Why {
        [
            Why::NotRead,
            Why::NotAmd,
            Why::Switch,
            Why::Default,
            Why::NvidiaAll,
            Why::OffAfterCrashes,
            Why::Missing,
            Why::AwaitingGate,
            Why::AdaptiveOff,
            Why::Session,
        ]
        .get(usize::from(code & WHY_BITS as u8))
        .copied()
        .unwrap_or(Why::NotRead)
    }

    /// Its words in the log.
    pub const fn words(self) -> &'static str {
        match self {
            Why::NotRead => "not read",
            Why::NotAmd => "not AMD",
            Why::Switch => "switch",
            Why::Default => "default",
            Why::NvidiaAll => "CMAC_NVIDIA_NEW_WORK",
            Why::OffAfterCrashes => "off after crashes",
            Why::Missing => "missing what it needs",
            Why::AwaitingGate => "awaiting its gate",
            Why::AdaptiveOff => "Adaptive Engine off",
            Why::Session => "on by the Tune my PC session",
        }
    }
}

/// The rule, pure. `value`: what the part's own switch (or its group's row) says, `None` where
/// nothing does; `all`: the card maker's "all" switch is on; `held`: the part is in the card
/// maker's held-back list; `amd`: the card is AMD's.
pub fn resolve(value: Option<bool>, all: bool, held: bool, amd: bool) -> (bool, Why) {
    match (value, held, amd) {
        (Some(on), ..) => (on, Why::Switch),
        (None, false, _) => (true, Why::Default),
        (None, true, true) if all => (true, Why::Switch),
        (None, true, true) => (false, Why::AwaitingGate),
        (None, true, false) if all => (true, Why::NvidiaAll),
        (None, true, false) => (false, Why::NotAmd),
    }
}

/// The lists as `settings::groups` handed them over, by part bit: held on an AMD card (bits
/// 0-7), held on another card (8-15), the part's group turned off (16-23); bit 31: handed over.
static LISTS: AtomicU32 = AtomicU32::new(0);
const HANDED: u32 = 1 << 31;

/// From `settings::groups` (its `apply`, and the command line's translation): the held-back
/// lists, and whether a part's group is off. Before this, every part is held on every card.
pub fn use_lists(not_yet_on_amd: &[&str], not_yet_on_nvidia: &[&str], group_off: impl Fn(&str) -> bool) {
    LISTS.store(lists_word(not_yet_on_amd, not_yet_on_nvidia, group_off), Relaxed);
}

fn lists_word(amd: &[&str], other: &[&str], group_off: impl Fn(&str) -> bool) -> u32 {
    let mask = |has: &dyn Fn(&str) -> bool| Part::ALL.iter().filter(|p| has(p.switch())).fold(0u32, |m, p| m | u32::from(p.bit()));
    HANDED | mask(&|s| amd.contains(&s)) | mask(&|s| other.contains(&s)) << 8 | mask(&group_off) << 16
}

/// What one resolution decided.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Decided {
    /// By [`Part::bit`].
    on: u8,
    /// 4 bits a part ([`WHY_WIDTH`]), by its number.
    why: u32,
    /// `CMAC_TUNE`'s word: 0 not read or off, 1 `saved`, 2 `1` (or on by default), 3 `session`.
    tune_mode: u8,
    /// `CMAC_NVIDIA_NEW_WORK` was on (recorded on every card; it acts only on another than AMD's).
    nvidia_all: bool,
    /// `CMAC_ADAPTIVE=0`: every part off, whatever else was given.
    adaptive_off: bool,
    /// `CMAC_TUNE=nosearch`: the tuning as `1`, without the rewrite search (§6c).
    search_off: bool,
    /// `CMAC_ADAPTIVE=1` given (on another card than AMD's it acts as [`NVIDIA_ALL`]: the
    /// black box tells the toggle from `CMAC_NVIDIA_NEW_WORK` by it).
    adaptive_on: bool,
    /// 2026-12-28 (to-do item 10): the tuning on as `saved` by the AMD default
    /// (`mudskipper_menu::amd_defaults`), nothing typed for it.
    saved_default: bool,
}

impl Decided {
    fn why(self, part: Part) -> Why {
        Why::of_code((self.why >> (WHY_WIDTH * part as u32) & WHY_BITS) as u8)
    }
}

/// The rule over this run's switches: `env` reads a variable, `lists` is [`LISTS`]' word.
fn decide(amd: bool, lists: u32, env: &dyn Fn(&str) -> Option<OsString>) -> Decided {
    let lists = if lists & HANDED == 0 { HANDED | 0xff | 0xff << 8 } else { lists };
    let held_mask = if amd { lists as u8 } else { (lists >> 8) as u8 };
    let group_off = (lists >> 16) as u8;
    let said = |part: Part| cmac_core::switch::word_in(part.switch(), env(part.switch()).as_deref(), part.words());
    let on_word = |name: &str| {
        cmac_core::switch::word_in(name, env(name).as_deref(), SWITCH_WORDS).is_some_and(|w| !OFF_WORDS.iter().any(|o| o.eq_ignore_ascii_case(w)))
    };
    // The launcher's master toggle: `0` wins over everything; `1` on another card than AMD's is
    // that card's "all" switch.
    let adaptive = cmac_core::switch::word_in(ADAPTIVE, env(ADAPTIVE).as_deref(), SWITCH_WORDS).map(|w| !OFF_WORDS.iter().any(|o| o.eq_ignore_ascii_case(w)));
    let all = on_word(if amd { AMD_ALL } else { NVIDIA_ALL }) || (!amd && adaptive == Some(true));
    let mut d = Decided { on: 0, why: 0, tune_mode: 0, nvidia_all: on_word(NVIDIA_ALL), adaptive_off: adaptive == Some(false), search_off: false, adaptive_on: adaptive == Some(true), saved_default: false };
    let set = |d: &mut Decided, part: Part, (on, why): (bool, Why)| {
        d.on |= if on { part.bit() } else { 0 };
        d.why |= (why as u32) << (WHY_WIDTH * part as u32);
    };
    if d.adaptive_off {
        for part in Part::EVERY {
            set(&mut d, part, (false, Why::AdaptiveOff));
        }
        return d;
    }
    for part in Part::ALL {
        let value = said(part).map(|w| !OFF_WORDS.iter().any(|o| o.eq_ignore_ascii_case(w)));
        let value = value.or((group_off & part.bit() != 0).then_some(false));
        // (The pixel tuning never ran on another card than AMD's: that card's "all" switch and
        // "Adaptive Engine" on leave it held there; only its own switch typed puts it on.)
        let all = all && (amd || part != Part::TuneDraws);
        set(&mut d, part, resolve(value, all, held_mask & part.bit() != 0, amd));
    }
    // The loading ahead: only with the library, and off by its own switch.
    let library = (d.on & Part::Library.bit() != 0, d.why(Part::Library));
    let prefetch = match said(Part::LibraryPrefetch) {
        Some(w) if library.0 && OFF_WORDS.iter().any(|o| o.eq_ignore_ascii_case(w)) => (false, Why::Switch),
        _ => library,
    };
    set(&mut d, Part::LibraryPrefetch, prefetch);
    // 2026-12-28 (to-do item 10): on an AMD card with the tuning only held by the card's list
    // (nothing typed, its group's row not off), play uses the saved "Tune my PC" winners
    // (`saved`) where `mudskipper_menu::amd_defaults` says so (its one default line, off for now;
    // `CMAC_AMD_TUNE_SAVED` 0/1 wins). Any other card, or anything typed: as before.
    let saved_default = amd
        && d.why(Part::Tune) == Why::AwaitingGate
        && mudskipper_menu::amd_defaults::tune_saved_in_play(
            env(mudskipper_menu::amd_defaults::TUNE_SAVED_SWITCH).as_deref().and_then(|v| v.to_str()),
        );
    if saved_default {
        let at = WHY_WIDTH * Part::Tune as u32;
        d.on |= Part::Tune.bit();
        d.why = d.why & !(WHY_BITS << at) | (Why::Default as u32) << at;
        d.saved_default = true;
    }
    if d.on & Part::Tune.bit() != 0 {
        d.tune_mode = match said(Part::Tune) {
            _ if saved_default => 1,
            Some(w) if w.eq_ignore_ascii_case("saved") => 1,
            Some(w) if w.eq_ignore_ascii_case("session") => 3,
            _ => 2,
        };
        d.search_off = said(Part::Tune).is_some_and(|w| w.eq_ignore_ascii_case("nosearch"));
    }
    // "Tune my PC" on an AMD card takes pixel programs too (2026-12-24): only where the pixel
    // tuning is still held by the card's list (nothing typed, its group's row not off), so a
    // typed `0` or `1` and the group's row win, and once its gate passed nothing changes.
    if amd && d.tune_mode == 3 && d.why(Part::TuneDraws) == Why::AwaitingGate {
        let at = WHY_WIDTH * Part::TuneDraws as u32;
        d.on |= Part::TuneDraws.bit();
        d.why = d.why & !(WHY_BITS << at) | (Why::Session as u32) << at;
    }
    // The pixel programs: nothing without the tuning (why 6, "missing what it needs").
    if d.on & Part::TuneDraws.bit() != 0 && d.on & Part::Tune.bit() == 0 {
        let at = WHY_WIDTH * Part::TuneDraws as u32;
        d.on &= !Part::TuneDraws.bit();
        d.why = d.why & !(WHY_BITS << at) | (Why::Missing as u32) << at;
    }
    d
}

fn env_var(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}

/// The parts that are on, by [`Part::bit`]; bit 7: resolved.
static ON: AtomicU8 = AtomicU8::new(0);
const RESOLVED: u8 = 1 << 7;
/// The reasons (4 bits a part, bits 0-23), the tuning's mode (bits 24-25), `CMAC_NVIDIA_NEW_WORK`
/// (bit 26), the host's card AMD's (bit 27), `CMAC_ADAPTIVE=0` (bit 28), `CMAC_TUNE=nosearch`
/// (bit 29), `CMAC_ADAPTIVE=1` (bit 30).
static WHY: AtomicU32 = AtomicU32::new(0);
/// What [`on_before_host`] saw of the card: 0 not asked, 1 not AMD's, 2 AMD's.
static PRE_HOST: AtomicU8 = AtomicU8::new(0);
/// Places in [`WHY`] after the six reasons.
const MODE_AT: u32 = 6 * WHY_WIDTH;
const NVIDIA_ALL_AT: u32 = MODE_AT + 2;
const AMD_AT: u32 = NVIDIA_ALL_AT + 1;
const ADAPTIVE_OFF_AT: u32 = AMD_AT + 1;
const SEARCH_OFF_AT: u32 = ADAPTIVE_OFF_AT + 1;
const ADAPTIVE_ON_AT: u32 = SEARCH_OFF_AT + 1;
/// 2026-12-28 (to-do item 10): the tuning on as `saved` by the AMD default (bit 31).
const SAVED_DEFAULT_AT: u32 = ADAPTIVE_ON_AT + 1;

fn store(d: Decided, amd: bool) {
    let word = d.why | u32::from(d.tune_mode & 3) << MODE_AT | u32::from(d.nvidia_all) << NVIDIA_ALL_AT | u32::from(amd) << AMD_AT | u32::from(d.adaptive_off) << ADAPTIVE_OFF_AT
        | u32::from(d.search_off) << SEARCH_OFF_AT | u32::from(d.adaptive_on) << ADAPTIVE_ON_AT | u32::from(d.saved_default) << SAVED_DEFAULT_AT;
    WHY.store(word, Relaxed);
    ON.store(d.on | RESOLVED, Relaxed);
}

/// Resolves every part for this run's card (`amd`: the host device's adapter is AMD's), once
/// the host device is made and before any translation is keyed; the command line's translation
/// calls it with the card it finds. A later call (a device made after a translation without
/// one) decides again by the same rule.
pub fn resolve_at_host(amd: bool) {
    let d = decide(amd, LISTS.load(Relaxed), &env_var);
    store(d, amd);
    if LISTS.load(Relaxed) & HANDED == 0 {
        tracing::warn!("learning parts resolved before the settings handed over their lists: all held off");
    }
    let parts: Vec<String> = Part::EVERY
        .iter()
        .map(|&p| format!("{}={}({})", p.switch(), if d.on & p.bit() != 0 { "on" } else { "off" }, d.why(p).words()))
        .collect();
    let adaptive = adaptive_words(d);
    tracing::info!(card = if amd { "amd" } else { "other" }, adaptive, "learning parts: {}", parts.join(" "));
    if amd {
        tracing::info!("learning parts: saved tuning in play (AMD default, {}): {}", mudskipper_menu::amd_defaults::TUNE_SAVED_SWITCH, saved_default_words(d));
    }
}

/// The AMD saved-tuning default's word for the log and the meta `amd.tune_saved` (to-do item 10).
fn saved_default_words(d: Decided) -> &'static str {
    if d.saved_default {
        "on: CMAC_TUNE=saved by default"
    } else if d.why(Part::Tune) == Why::AwaitingGate {
        "off (the default or CMAC_AMD_TUNE_SAVED=0)"
    } else {
        "not used: CMAC_TUNE decided otherwise (typed, its group, Adaptive Engine or CMAC_AMD_NEW_WORK)"
    }
}

/// 2026-12-28 (to-do item 10): whether this run's tuning is `saved` by the AMD default (false
/// until resolved, and on every other card).
pub fn tune_saved_default() -> bool {
    ON.load(Relaxed) & RESOLVED != 0 && WHY.load(Relaxed) >> SAVED_DEFAULT_AT & 1 != 0
}

/// `CMAC_ADAPTIVE` as given, for the log: `off`, `on`, or `unset` (no value, or a word it does
/// not take).
fn adaptive_words(d: Decided) -> &'static str {
    match (d.adaptive_off, d.adaptive_on) {
        (true, _) => "off",
        (_, true) => "on",
        _ => "unset",
    }
}

/// [`resolve_at_host`] once, where nothing resolved yet: for a path that keys translations and
/// may run without the host device (the cache pack's identity, asked once the host is made).
pub fn ensure_resolved(amd: impl FnOnce() -> bool) {
    if ON.load(Relaxed) & RESOLVED == 0 {
        resolve_at_host(amd());
    }
}

/// Whether `part` is on, before the host device is made (the library opens before it): the
/// same rule as [`resolve_at_host`], with the card [`crate::hwinfo::amd_card`] finds then.
/// Once resolved at the host, the host's answer.
pub fn on_before_host(part: Part) -> bool {
    before_host(part, crate::hwinfo::amd_card, LISTS.load(Relaxed), &env_var)
}

fn before_host(part: Part, amd: impl FnOnce() -> bool, lists: u32, env: &dyn Fn(&str) -> Option<OsString>) -> bool {
    if ON.load(Relaxed) & RESOLVED != 0 {
        return on(part);
    }
    let amd = amd();
    PRE_HOST.store(1 + u8::from(amd), Relaxed);
    decide(amd, lists, env).on & part.bit() != 0
}

/// Whether `part` is on in this run: one relaxed load. Off until resolved.
#[inline]
pub fn on(part: Part) -> bool {
    ON.load(Relaxed) & part.bit() != 0
}

/// The parts that are on, by [`Part::bit`] (bit 7 clear): for the translator's keys and the
/// black box. 0 until resolved.
pub fn bits() -> u8 {
    ON.load(Relaxed) & !RESOLVED
}

/// Why `part` is on or off ([`Why::NotRead`] until resolved).
pub fn why(part: Part) -> Why {
    if ON.load(Relaxed) & RESOLVED == 0 {
        return Why::NotRead;
    }
    Why::of_code((WHY.load(Relaxed) >> (WHY_WIDTH * part as u32) & WHY_BITS) as u8)
}

/// Whether the launcher's "Adaptive Engine" is off in this run (`CMAC_ADAPTIVE=0`; false until
/// resolved).
pub fn adaptive_off() -> bool {
    ON.load(Relaxed) & RESOLVED != 0 && WHY.load(Relaxed) >> ADAPTIVE_OFF_AT & 1 != 0
}

/// `CMAC_TUNE=nosearch` in this run: the tuning works as with `1`, the rewrite search (§6c,
/// `crate::tune::search`) does not (false until resolved).
pub fn tune_search_off() -> bool {
    ON.load(Relaxed) & RESOLVED != 0 && WHY.load(Relaxed) >> SEARCH_OFF_AT & 1 != 0
}

/// The tuning's machinery (B's siblings, checks, duels, saved choices) runs: with the tuning
/// on, and with the learned constants on (they bring it in without B's knobs).
pub fn tune_machinery() -> bool {
    on(Part::Tune) || on(Part::ConstLearn)
}

/// The tuning takes pixel programs too (`CMAC_TUNE_DRAWS`, §5b): never without [`Part::Tune`].
/// One relaxed load; false on every card until Gate B-px.
#[inline]
pub fn tune_draws() -> bool {
    let on = ON.load(Relaxed);
    on & Part::TuneDraws.bit() != 0 && on & Part::Tune.bit() != 0
}

/// Turns `part` off for the rest of the run, with the reason (`OffAfterCrashes` or `Missing`):
/// for a part the translator does not key ([`Part::Library`], [`Part::LibraryPrefetch`],
/// [`Part::Tune`]'s run-time side), or before any translation is keyed.
pub fn turn_off(part: Part, why: Why) {
    debug_assert!(matches!(why, Why::OffAfterCrashes | Why::Missing), "{why:?}");
    let shift = WHY_WIDTH * part as u32;
    let _ = WHY.fetch_update(Relaxed, Relaxed, |w| Some(w & !(WHY_BITS << shift) | (why as u32) << shift));
    ON.fetch_and(!part.bit(), Relaxed);
    if part == Part::Library {
        turn_off(Part::LibraryPrefetch, why);
    }
    if part == Part::Tune {
        turn_off(Part::TuneDraws, why);
    }
}

/// The tuning lowered its own mode for the rest of the run (`crate::tune`: its files could not
/// be written, a newer build's file, another card maker, off after bad ends): event 860's bits
/// 54-55 say the mode it runs in, never more than `CMAC_TUNE` asked for (review waves 0-2,
/// tune/mod.rs:934). `mode`: 0 off, 1 saved, 2 quiet tuning, 3 "Tune my PC".
/// The pixel tuning the session turned on ([`Why::Session`]) goes with the session: lowered
/// below "Tune my PC", it is off for the rest of the run (why 6, "missing what it needs").
pub fn lower_tune_mode(mode: u8) {
    let _ = WHY.fetch_update(Relaxed, Relaxed, |w| {
        let now = (w >> MODE_AT & 3) as u8;
        Some(w & !(3 << MODE_AT) | u32::from(now.min(mode & 3)) << MODE_AT)
    });
    if mode & 3 < 3 && why(Part::TuneDraws) == Why::Session {
        turn_off(Part::TuneDraws, Why::Missing);
    }
}

// ---- The black box (event 860 `shader_opt`, the learning plan's §7). The positions are the
// black box's (`mudskipper-blackbox` `detect::submit_shape`); a test below pins them.

/// The parts' bits of event 860's word `p[2]`: B on (41) and why (42-44), C2 on (45) and why
/// (46-48), C1 on (49) and why (50-52), `CMAC_NVIDIA_NEW_WORK` (53), the tuning's mode (54-55),
/// the pixel tuning on (56) and why (57-59, `CMAC_TUNE_DRAWS`, §5b), the launcher's "Adaptive
/// Engine" off (60, the plan's reserved bit: `CMAC_ADAPTIVE=0`), given on (61), and the pixel
/// tuning on by "Tune my PC" (62, [`Why::Session`]: its why field then reads 2).
/// On another card than AMD's with everything off, every why is 1 ("not AMD"). The why fields
/// are 3 bits: [`Why::AdaptiveOff`] (8) is written there as 2 ("switch"), with bit 60 saying which.
pub fn shader_opt_bits() -> u64 {
    let word = WHY.load(Relaxed);
    let code = |p: Part| match why(p) {
        Why::AdaptiveOff | Why::Session => Why::Switch as u8,
        w => w as u8,
    };
    let part = |p: Part, at: u32| u64::from(on(p)) << at | u64::from(code(p) & 7) << (at + 1);
    part(Part::Tune, 41)
        | part(Part::LdsTrim, 45)
        | part(Part::ConstLearn, 49)
        | part(Part::TuneDraws, 56)
        | u64::from(word >> NVIDIA_ALL_AT & 1) << 53
        | u64::from(word >> MODE_AT & 3) << 54
        | u64::from(adaptive_off()) << SHADER_OPT_ADAPTIVE_OFF
        | u64::from(word >> ADAPTIVE_ON_AT & 1) << SHADER_OPT_ADAPTIVE_ON
        | u64::from(why(Part::TuneDraws) == Why::Session) << SHADER_OPT_DRAWS_BY_SESSION
}

/// Event 860 `shader_opt`'s bit for the pixel tuning on by "Tune my PC" ([`Why::Session`],
/// 2026-12-24): with it, bits 57-59's why 2 is the session, not a switch typed.
pub const SHADER_OPT_DRAWS_BY_SESSION: u32 = 62;

/// Event 860 `shader_opt`'s bit for the launcher's "Adaptive Engine" given on (`CMAC_ADAPTIVE=1`):
/// with it, a part's why 4 on another card than AMD's is the toggle, not `CMAC_NVIDIA_NEW_WORK`.
pub const SHADER_OPT_ADAPTIVE_ON: u32 = 61;

/// Event 860 `shader_opt`'s bit for the launcher's "Adaptive Engine" off (`CMAC_ADAPTIVE=0`).
pub const SHADER_OPT_ADAPTIVE_OFF: u32 = 60;

/// The parts' bits of event 860's `live` word: the library on (12), its loading ahead on (13),
/// its PC-layout copy on (14, its own lane's; 0 here), the card the settings start saw AMD's
/// (15, from [`on_before_host`]).
pub fn live_bits() -> u32 {
    u32::from(on(Part::Library)) << 12 | u32::from(on(Part::LibraryPrefetch)) << 13 | u32::from(PRE_HOST.load(Relaxed) == 2) << 15
}

/// Which of [`live_bits`] were read, for event 860's `known` word: the library and its loading
/// ahead once resolved (12, 13), the card the settings start saw once asked (15). The PC-layout
/// copy (14) is its own lane's.
pub fn known_bits() -> u32 {
    let resolved = if ON.load(Relaxed) & RESOLVED != 0 { 1 << 12 | 1 << 13 } else { 0 };
    resolved | u32::from(PRE_HOST.load(Relaxed) != 0) << 15
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// The tests that touch this file's statics, one at a time.
    static ONE: Mutex<()> = Mutex::new(());

    /// (2026-12-28: `CMAC_AMD_TUNE_SAVED` reads `0` unless given, so these tests hold whichever
    /// way the AMD saved-tuning default line is set; its own test gives it.)
    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let mut map: HashMap<String, OsString> = pairs.iter().map(|(k, v)| ((*k).to_owned(), OsString::from(v))).collect();
        map.entry(mudskipper_menu::amd_defaults::TUNE_SAVED_SWITCH.to_owned()).or_insert_with(|| OsString::from("0"));
        move |name| map.get(name).cloned()
    }

    const AMD_LIST: &[&str] = &["CMAC_LDS_AUTO_TRIM", "CMAC_LIBRARY", "CMAC_CONST_LEARN", "CMAC_TUNE", "CMAC_TUNE_DRAWS"];
    const NV_LIST: &[&str] = &["CMAC_LDS_AUTO_TRIM", "CMAC_LIBRARY", "CMAC_CONST_LEARN", "CMAC_TUNE", "CMAC_TUNE_DRAWS"];

    fn lists() -> u32 {
        lists_word(AMD_LIST, NV_LIST, |_| false)
    }

    /// 2026-12-28 (to-do item 10): saved "Tune my PC" winners in play on an AMD card by its own
    /// default (`mudskipper_menu::amd_defaults`), only where the card's list alone holds the tuning.
    #[test]
    fn saved_tuning_in_play_is_amds_default_only() {
        use mudskipper_menu::amd_defaults::{TUNE_SAVED_IN_PLAY, TUNE_SAVED_SWITCH};
        let on = &[(TUNE_SAVED_SWITCH, "1")][..];
        let d = decide(true, lists(), &env_of(on));
        assert_eq!((d.on & Part::Tune.bit() != 0, d.why(Part::Tune), d.tune_mode, d.saved_default), (true, Why::Default, 1, true));
        assert_eq!(d.on & Part::TuneDraws.bit(), 0, "never the pixel tuning");
        assert_eq!(d.why(Part::TuneDraws), Why::AwaitingGate);
        let off = decide(true, lists(), &env_of(&[(TUNE_SAVED_SWITCH, "0")]));
        assert_eq!((off.on & Part::Tune.bit(), off.why(Part::Tune), off.tune_mode, off.saved_default), (0, Why::AwaitingGate, 0, false));
        let unset = decide(true, lists(), &|_: &str| None);
        assert_eq!(unset.saved_default, TUNE_SAVED_IN_PLAY, "the one default line");
        // Another card: as before, whatever the switch says.
        assert_eq!(decide(false, lists(), &env_of(on)), decide(false, lists(), &env_of(&[])));
        // Anything typed or decided for the tuning wins.
        let typed = |pairs: &[(&str, &str)]| decide(true, lists(), &env_of(&[pairs, on].concat()));
        assert_eq!((typed(&[("CMAC_TUNE", "0")]).on & Part::Tune.bit(), typed(&[("CMAC_TUNE", "0")]).saved_default), (0, false));
        assert_eq!((typed(&[("CMAC_TUNE", "session")]).tune_mode, typed(&[("CMAC_TUNE", "session")]).saved_default), (3, false));
        assert_eq!((typed(&[("CMAC_TUNE", "1")]).tune_mode, typed(&[(AMD_ALL, "1")]).tune_mode), (2, 2));
        assert_eq!(typed(&[(ADAPTIVE, "0")]).on, 0);
        let group_off = decide(true, lists_word(AMD_LIST, NV_LIST, |s| s == "CMAC_TUNE"), &env_of(on));
        assert_eq!((group_off.on & Part::Tune.bit(), group_off.saved_default), (0, false));
        assert!(!saved_default_words(d).is_empty() && saved_default_words(off) != saved_default_words(d));
    }

    /// T7: the rule's table.
    #[test]
    fn the_rule_given_wins_then_the_list_then_on() {
        for amd in [false, true] {
            for all in [false, true] {
                for held in [false, true] {
                    assert_eq!(resolve(Some(true), all, held, amd), (true, Why::Switch));
                    assert_eq!(resolve(Some(false), all, held, amd), (false, Why::Switch), "given wins over the all switch");
                }
                assert_eq!(resolve(None, all, false, amd), (true, Why::Default));
            }
        }
        assert_eq!(resolve(None, false, true, true), (false, Why::AwaitingGate));
        assert_eq!(resolve(None, true, true, true), (true, Why::Switch));
        assert_eq!(resolve(None, false, true, false), (false, Why::NotAmd));
        assert_eq!(resolve(None, true, true, false), (true, Why::NvidiaAll));
    }

    /// T7: over the switches: unset is off on both makers while the parts are listed; `1` on,
    /// `0` off, blank unset; the "all" switch acts on its own maker only.
    #[test]
    fn the_switches_on_both_makers() {
        let none = env_of(&[]);
        for amd in [false, true] {
            let d = decide(amd, lists(), &none);
            assert_eq!(d.on, 0, "amd={amd}: every part held");
            let held = if amd { Why::AwaitingGate } else { Why::NotAmd };
            assert!(Part::EVERY.iter().all(|&p| d.why(p) == held), "amd={amd}: {d:?}");
            assert_eq!(d.tune_mode, 0);
            let d = decide(amd, lists(), &env_of(&[("CMAC_TUNE", "1"), ("CMAC_LIBRARY", "0"), ("CMAC_LDS_AUTO_TRIM", " ")]));
            assert_eq!(d.on, Part::Tune.bit(), "amd={amd}");
            assert_eq!((d.why(Part::Tune), d.why(Part::Library), d.why(Part::LdsTrim)), (Why::Switch, Why::Switch, held), "blank is unset");
            assert_eq!(d.tune_mode, 2);
        }
        // The all switches.
        let nv_all = env_of(&[(NVIDIA_ALL, "1")]);
        let on_nv = decide(false, lists(), &nv_all);
        assert_eq!(on_nv.on, 0b01_1111, "every part but the pixel tuning, never tried there");
        assert!(Part::EVERY.iter().filter(|&&p| p != Part::TuneDraws).all(|&p| on_nv.why(p) == Why::NvidiaAll));
        assert_eq!(on_nv.why(Part::TuneDraws), Why::NotAmd);
        assert!(on_nv.nvidia_all);
        let on_amd = decide(true, lists(), &nv_all);
        assert_eq!(on_amd.on, 0, "CMAC_NVIDIA_NEW_WORK is ignored on an AMD card");
        assert!(on_amd.nvidia_all, "but recorded");
        assert_eq!(decide(true, lists(), &env_of(&[(AMD_ALL, "1")])).on, 0b11_1111);
        assert_eq!(decide(false, lists(), &env_of(&[(AMD_ALL, "1")])).on, 0, "CMAC_AMD_NEW_WORK is AMD's");
        let given = decide(false, lists(), &env_of(&[(NVIDIA_ALL, "1"), ("CMAC_TUNE", "0")]));
        assert_eq!((given.on & Part::Tune.bit(), given.why(Part::Tune)), (0, Why::Switch), "a switch given by itself wins");
        // Off the list (a gate passed): on by default; the group's row turns it off.
        let passed = lists_word(&AMD_LIST[1..], NV_LIST, |_| false);
        assert_eq!(decide(true, passed, &none).on, Part::LdsTrim.bit());
        assert_eq!(decide(true, passed, &none).why(Part::LdsTrim), Why::Default);
        assert_eq!(decide(false, passed, &none).on, 0, "still held on another card");
        let group_off = lists_word(&AMD_LIST[1..], NV_LIST, |s| s == "CMAC_LDS_AUTO_TRIM");
        assert_eq!(decide(true, group_off, &none).on, 0);
        assert_eq!(decide(true, group_off, &none).why(Part::LdsTrim), Why::Switch);
        assert_eq!(decide(true, group_off, &env_of(&[("CMAC_LDS_AUTO_TRIM", "1")])).on, Part::LdsTrim.bit(), "its own switch wins over the group");
        // Lists never handed over: held on every card.
        assert_eq!(decide(true, 0, &none).on, 0);
        assert_eq!(decide(true, 0, &none).why(Part::Tune), Why::AwaitingGate);
        assert_eq!(decide(true, 0, &env_of(&[("CMAC_TUNE", "saved")])).tune_mode, 1);
        assert_eq!(decide(true, 0, &env_of(&[("CMAC_TUNE", "session")])).tune_mode, 3);
        // `nosearch`: the tuning as `1`, the rewrite search off.
        let ns = decide(true, 0, &env_of(&[("CMAC_TUNE", "nosearch")]));
        assert_eq!((ns.on & Part::Tune.bit() != 0, ns.tune_mode, ns.search_off), (true, 2, true));
        assert!(!decide(true, 0, &env_of(&[("CMAC_TUNE", "1")])).search_off);
        assert_eq!(decide(true, 0, &env_of(&[("CMAC_TUNE", "bogus")])).on, 0, "an unknown word keeps the default");
    }

    /// The loading ahead follows the library, and its own `0` turns it off alone.
    #[test]
    fn the_loading_ahead_needs_the_library() {
        let lib = env_of(&[("CMAC_LIBRARY", "1"), ("CMAC_LIBRARY_PREFETCH", "0")]);
        let d = decide(true, lists(), &lib);
        assert_eq!(d.on, Part::Library.bit());
        assert_eq!(d.why(Part::LibraryPrefetch), Why::Switch);
        let d = decide(true, lists(), &env_of(&[("CMAC_LIBRARY_PREFETCH", "1")]));
        assert_eq!(d.on, 0, "never without the library");
        assert_eq!(decide(true, lists(), &env_of(&[("CMAC_LIBRARY", "nodetiled")])).on, Part::Library.bit() | Part::LibraryPrefetch.bit());
    }

    /// T7: a card told wrong before the device fails safe both ways, and both entry points
    /// share the rule.
    #[test]
    fn both_entry_points_share_the_rule_and_a_wrong_card_fails_safe() {
        let _one = ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        ON.store(0, Relaxed);
        let none = env_of(&[]);
        for amd in [false, true] {
            for (env, list) in [(env_of(&[]), lists()), (env_of(&[("CMAC_LIBRARY", "1")]), lists()), (env_of(&[]), 0)] {
                let want = decide(amd, list, &env).on & Part::Library.bit() != 0;
                assert_eq!(before_host(Part::Library, || amd, list, &env), want);
            }
        }
        // The settings saw an AMD card, the host is another maker's (and the other way): with
        // nothing given, held on both, so nothing goes on that was not tried.
        assert!(!before_host(Part::Library, || true, lists(), &none));
        assert!(!before_host(Part::Library, || false, lists(), &none));
        assert_eq!(PRE_HOST.load(Relaxed), 1);
        // Once resolved at the host, the host's answer.
        store(decide(false, lists(), &env_of(&[("CMAC_LIBRARY", "1")])), false);
        assert!(before_host(Part::Library, || panic!("not asked once resolved"), 0, &none));
        ON.store(0, Relaxed);
    }

    /// `on`, `bits`, `why`, `ensure_resolved`, `turn_off` and the black box's bits (§7).
    #[test]
    fn the_run_state_and_the_black_box_bits() {
        let _one = ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        ON.store(0, Relaxed);
        WHY.store(0, Relaxed);
        assert_eq!((bits(), why(Part::Tune), shader_opt_bits()), (0, Why::NotRead, 0));
        // Another card's run with everything off: why 1 in every why field (review C §4.4).
        store(decide(false, lists(), &env_of(&[])), false);
        assert_eq!(bits(), 0);
        let nv = shader_opt_bits();
        assert_eq!(nv, 1 << 42 | 1 << 46 | 1 << 50 | 1 << 57);
        assert_eq!(live_bits() & !(1 << 15), 0);
        // An AMD run with the tuning on (`session`) and the trim's group off.
        let env = env_of(&[("CMAC_TUNE", "session"), (NVIDIA_ALL, "1")]);
        store(decide(true, lists_word(AMD_LIST, NV_LIST, |s| s == "CMAC_LDS_AUTO_TRIM"), &env), true);
        assert!(on(Part::Tune) && !on(Part::LdsTrim) && tune_machinery());
        assert_eq!(bits(), Part::Tune.bit() | Part::TuneDraws.bit(), "the session takes the pixel programs");
        let amd = shader_opt_bits();
        assert_eq!(amd >> 41 & 1, 1, "B on");
        assert_eq!(amd >> 42 & 7, Why::Switch as u64);
        assert_eq!(amd >> 45 & 1, 0, "C2 off");
        assert_eq!(amd >> 46 & 7, Why::Switch as u64, "its group");
        assert_eq!(amd >> 50 & 7, Why::AwaitingGate as u64);
        assert_eq!(amd >> 53 & 1, 1, "CMAC_NVIDIA_NEW_WORK recorded");
        assert_eq!(amd >> 54 & 3, 3, "session");
        assert_eq!(amd >> 56 & 1, 1, "the pixel tuning on");
        assert_eq!(amd >> 57 & 7, Why::Switch as u64, "why 2 in the 3-bit field");
        assert_eq!(amd >> SHADER_OPT_DRAWS_BY_SESSION & 1, 1, "and bit 62: by the session");
        assert_eq!(amd >> 60 & 3, 0, "60-61 the toggle's");
        assert_eq!(amd >> 63, 0, "63 not ours");
        // Resolved already: `ensure_resolved` asks nothing.
        ensure_resolved(|| panic!("not asked"));
        // Off after crashes.
        store(decide(true, lists(), &env_of(&[("CMAC_LIBRARY", "1")])), true);
        assert_eq!(live_bits() & 0x7000, 0x3000);
        turn_off(Part::Library, Why::OffAfterCrashes);
        assert_eq!((on(Part::Library), on(Part::LibraryPrefetch)), (false, false));
        assert_eq!(why(Part::Library), Why::OffAfterCrashes);
        assert_eq!(why(Part::LibraryPrefetch), Why::OffAfterCrashes);
        ON.store(0, Relaxed);
        WHY.store(0, Relaxed);
    }

    /// Review waves 0-2, tune/mod.rs:934: the tuning lowering its mode shows in event 860's bits
    /// 54-55, and never raises them.
    #[test]
    fn the_tuning_lowers_its_mode_bits() {
        let _one = ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        store(decide(true, lists(), &env_of(&[("CMAC_TUNE", "1")])), true);
        assert_eq!(shader_opt_bits() >> 54 & 3, 2);
        lower_tune_mode(3);
        assert_eq!(shader_opt_bits() >> 54 & 3, 2, "never raised");
        lower_tune_mode(1);
        assert_eq!(shader_opt_bits() >> 54 & 3, 1, "saved choices only");
        assert!(on(Part::Tune), "the part itself stays on");
        lower_tune_mode(0);
        assert_eq!(shader_opt_bits() >> 54 & 3, 0);
        ON.store(0, Relaxed);
        WHY.store(0, Relaxed);
    }

    /// The launcher's "Adaptive Engine" (`CMAC_ADAPTIVE`): `0` turns every part off with why 8,
    /// over every other switch, on both makers; `1` on another card than AMD's is that card's
    /// "all" switch; `1` on an AMD card and unset change nothing.
    #[test]
    fn the_adaptive_engine_master_toggle() {
        let passed = lists_word(&[], NV_LIST, |_| false);
        for amd in [false, true] {
            for list in [lists(), passed] {
                let env = env_of(&[(ADAPTIVE, "0"), ("CMAC_TUNE", "1"), ("CMAC_LIBRARY", "1"), (AMD_ALL, "1"), (NVIDIA_ALL, "1")]);
                let d = decide(amd, list, &env);
                assert_eq!(d.on, 0, "amd={amd}: 0 wins over everything");
                assert!(d.adaptive_off);
                assert!(Part::EVERY.iter().all(|&p| d.why(p) == Why::AdaptiveOff), "amd={amd}: {d:?}");
                assert_eq!(d.tune_mode, 0);
                // `1` on AMD and unset: exactly as without it.
                for given in [&[(ADAPTIVE, "1")][..], &[(ADAPTIVE, " ")][..]] {
                    if amd {
                        // (Only the toggle's own record differs: `adaptive_on`, black box bit 61.)
                        assert_eq!(Decided { adaptive_on: false, ..decide(amd, list, &env_of(given)) }, decide(amd, list, &env_of(&[])), "{given:?}");
                    }
                }
            }
        }
        // `1` on another card: as CMAC_NVIDIA_NEW_WORK (the parts' why 4), never on AMD's.
        let on_nv = decide(false, lists(), &env_of(&[(ADAPTIVE, "1")]));
        assert_eq!(on_nv.on, 0b01_1111, "the pixel tuning stays held there");
        assert!(Part::EVERY.iter().filter(|&&p| p != Part::TuneDraws).all(|&p| on_nv.why(p) == Why::NvidiaAll));
        assert_eq!(on_nv.why(Part::TuneDraws), Why::NotAmd);
        assert_eq!(decide(true, lists(), &env_of(&[(ADAPTIVE, "1")])).on, 0, "held on AMD until each gate");
        // A part's own `0` still wins under the toggle on.
        let one_off = decide(false, lists(), &env_of(&[(ADAPTIVE, "1"), ("CMAC_TUNE", "0")]));
        assert_eq!((one_off.on & Part::Tune.bit(), one_off.why(Part::Tune)), (0, Why::Switch));
        // The run state and event 860: why 2 in the 3-bit fields, bit 60 set.
        let _one = ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        store(decide(true, lists(), &env_of(&[(ADAPTIVE, "0")])), true);
        assert!(adaptive_off());
        assert_eq!(why(Part::Tune), Why::AdaptiveOff);
        let opt = shader_opt_bits();
        assert_eq!(opt >> SHADER_OPT_ADAPTIVE_OFF & 1, 1);
        assert_eq!((opt >> 42 & 7, opt >> 46 & 7, opt >> 50 & 7), (2, 2, 2));
        assert_eq!(opt & (1 << 41 | 1 << 45 | 1 << 49), 0);
        assert_eq!(opt >> 56 & 0b1111, 2 << 1, "56-59 are the pixel tuning's: off, why 2");
        store(decide(true, lists(), &env_of(&[])), true);
        assert!(!adaptive_off());
        assert_eq!(shader_opt_bits() >> SHADER_OPT_ADAPTIVE_OFF, 0);
        // Review waves 0-2 (new_work.rs:246): the toggle given on is recorded apart from
        // `CMAC_NVIDIA_NEW_WORK` (bit 53 clear, bit 61 set), and the log tells it from unset.
        let toggle = decide(false, lists(), &env_of(&[(ADAPTIVE, "1")]));
        assert!(toggle.adaptive_on && !toggle.nvidia_all);
        assert_eq!(adaptive_words(toggle), "on");
        assert_eq!(adaptive_words(decide(false, lists(), &env_of(&[]))), "unset");
        assert_eq!(adaptive_words(decide(false, lists(), &env_of(&[(ADAPTIVE, "0")]))), "off");
        store(toggle, false);
        let opt = shader_opt_bits();
        assert_eq!((opt >> 53 & 1, opt >> SHADER_OPT_ADAPTIVE_ON & 1), (0, 1));
        assert_eq!(opt >> 42 & 7, Why::NvidiaAll as u64);
        store(decide(false, lists(), &env_of(&[(NVIDIA_ALL, "1")])), false);
        assert_eq!(shader_opt_bits() >> SHADER_OPT_ADAPTIVE_ON & 1, 0, "the maker's switch alone");
        ON.store(0, Relaxed);
        WHY.store(0, Relaxed);
    }

    /// Review waves 0-2 (shape.rs:137): event 860's `known` says which library bits were read.
    #[test]
    fn the_library_bits_are_known_once_resolved() {
        let _one = ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        ON.store(0, Relaxed);
        PRE_HOST.store(0, Relaxed);
        assert_eq!(known_bits(), 0);
        store(decide(true, lists(), &env_of(&[])), true);
        assert_eq!(known_bits(), 1 << 12 | 1 << 13);
        assert_eq!(live_bits(), 0, "read and off");
        PRE_HOST.store(2, Relaxed);
        assert_eq!(known_bits(), 1 << 12 | 1 << 13 | 1 << 15);
        assert_eq!(live_bits(), 1 << 15);
        ON.store(0, Relaxed);
        WHY.store(0, Relaxed);
        PRE_HOST.store(0, Relaxed);
    }

    /// `CMAC_TUNE_DRAWS` (§5b): held on both makers, nothing without `CMAC_TUNE` (why 6), on
    /// with it; the run-time turn-off of the tuning takes it too.
    #[test]
    fn the_pixel_tuning_needs_the_tuning() {
        let none = env_of(&[]);
        for amd in [false, true] {
            let held = if amd { Why::AwaitingGate } else { Why::NotAmd };
            assert_eq!(decide(amd, lists(), &none).why(Part::TuneDraws), held, "amd={amd}");
            let alone = decide(amd, lists(), &env_of(&[("CMAC_TUNE_DRAWS", "1")]));
            assert_eq!((alone.on, alone.why(Part::TuneDraws)), (0, Why::Missing), "amd={amd}: never without the tuning");
            let both = decide(amd, lists(), &env_of(&[("CMAC_TUNE_DRAWS", "1"), ("CMAC_TUNE", "session")]));
            assert_eq!(both.on, Part::Tune.bit() | Part::TuneDraws.bit(), "amd={amd}");
            assert_eq!((both.why(Part::TuneDraws), both.tune_mode), (Why::Switch, 3));
            let tune_only = decide(amd, lists(), &env_of(&[("CMAC_TUNE", "1")]));
            assert_eq!(tune_only.on, Part::Tune.bit(), "amd={amd}: the pixel tuning has its own switch (Q15)");
        }
        let _one = ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        store(decide(true, lists(), &env_of(&[("CMAC_TUNE_DRAWS", "1"), ("CMAC_TUNE", "1")])), true);
        assert!(tune_draws());
        let opt = shader_opt_bits();
        assert_eq!((opt >> 56 & 1, opt >> 57 & 7), (1, Why::Switch as u64));
        assert_eq!(opt >> 54 & 3, 2, "the mode's bits did not move");
        turn_off(Part::Tune, Why::OffAfterCrashes);
        assert!(!tune_draws() && !on(Part::TuneDraws));
        assert_eq!(why(Part::TuneDraws), Why::OffAfterCrashes);
        store(decide(true, lists(), &none), true);
        assert!(!tune_draws());
        ON.store(0, Relaxed);
        WHY.store(0, Relaxed);
    }

    /// "Tune my PC" takes the pixel programs on an AMD card only (2026-12-24): with nothing
    /// typed it turns `CMAC_TUNE_DRAWS` on (why 9, event 860's why 2 with bit 62); a typed `0`,
    /// the group's row and "Adaptive Engine" off win; quiet play and every other card, whatever
    /// "all" switch is on, keep it off; lowering the mode below the session takes it away.
    #[test]
    fn the_session_takes_draws_on_amd_only() {
        let session = |extra: &[(&'static str, &'static str)], amd: bool, list: u32| {
            let mut env: Vec<(&str, &str)> = vec![("CMAC_TUNE", "session")];
            env.extend_from_slice(extra);
            decide(amd, list, &env_of(&env))
        };
        let d = session(&[], true, lists());
        assert_eq!(d.on, Part::Tune.bit() | Part::TuneDraws.bit());
        assert_eq!((d.why(Part::TuneDraws), d.tune_mode), (Why::Session, 3));
        // Typed wins, both ways.
        let off = session(&[("CMAC_TUNE_DRAWS", "0")], true, lists());
        assert_eq!((off.on, off.why(Part::TuneDraws)), (Part::Tune.bit(), Why::Switch), "a typed 0 wins");
        assert_eq!(session(&[("CMAC_TUNE_DRAWS", "1")], true, lists()).why(Part::TuneDraws), Why::Switch, "typed: said so");
        // The group's row off (Speed, which holds the pixel tuning's line) keeps it off.
        let group = lists_word(AMD_LIST, NV_LIST, |s| s == "CMAC_TUNE_DRAWS");
        assert_eq!(session(&[], true, group).on & Part::TuneDraws.bit(), 0);
        // "Adaptive Engine" off: nothing.
        assert_eq!(session(&[(ADAPTIVE, "0")], true, lists()).on, 0);
        // Quiet play and saved choices: never by this rule.
        for word in ["1", "saved", "nosearch"] {
            let d = decide(true, lists(), &env_of(&[("CMAC_TUNE", word)]));
            assert_eq!((d.on & Part::TuneDraws.bit(), d.why(Part::TuneDraws)), (0, Why::AwaitingGate), "CMAC_TUNE={word}");
        }
        // Defaults: nothing on, on either maker.
        assert_eq!(decide(true, lists(), &env_of(&[])).on, 0);
        // Another card: the session, its "all" switch and the toggle leave it held.
        for extra in [&[][..], &[(NVIDIA_ALL, "1")][..], &[(ADAPTIVE, "1")][..], &[(NVIDIA_ALL, "1"), (ADAPTIVE, "1")][..]] {
            let d = session(extra, false, lists());
            assert_eq!((d.on & Part::TuneDraws.bit(), d.why(Part::TuneDraws)), (0, Why::NotAmd), "{extra:?}");
            assert!(d.on & Part::Tune.bit() != 0, "{extra:?}: the tuning itself as before");
        }
        // A gate passed (off the AMD list): on by default, not by the session.
        let passed = lists_word(&AMD_LIST[..4], NV_LIST, |_| false);
        assert_eq!(session(&[], true, passed).why(Part::TuneDraws), Why::Default);
        // The run state: event 860 says "by the session"; a lowered mode takes it away.
        let _one = ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        store(session(&[], true, lists()), true);
        assert!(tune_draws());
        let opt = shader_opt_bits();
        assert_eq!((opt >> 56 & 1, opt >> 57 & 7, opt >> SHADER_OPT_DRAWS_BY_SESSION & 1), (1, 2, 1));
        lower_tune_mode(3);
        assert!(tune_draws(), "still the session");
        lower_tune_mode(2);
        assert!(!tune_draws());
        assert_eq!(why(Part::TuneDraws), Why::Missing);
        assert_eq!(shader_opt_bits() >> SHADER_OPT_DRAWS_BY_SESSION & 1, 0);
        // Typed: bit 62 clear, and a lowered mode leaves the typed switch alone (the arming
        // still needs the session, `tune::check::draws::may_arm`).
        store(session(&[("CMAC_TUNE_DRAWS", "1")], true, lists()), true);
        assert_eq!(shader_opt_bits() >> SHADER_OPT_DRAWS_BY_SESSION & 1, 0);
        lower_tune_mode(2);
        assert!(tune_draws());
        ON.store(0, Relaxed);
        WHY.store(0, Relaxed);
    }

    /// The codes are the black box's; a part's bit is its number.
    #[test]
    fn the_codes_are_pinned() {
        let codes = [Why::NotRead, Why::NotAmd, Why::Switch, Why::Default, Why::NvidiaAll, Why::OffAfterCrashes, Why::Missing, Why::AwaitingGate, Why::AdaptiveOff, Why::Session];
        for (n, why) in codes.into_iter().enumerate() {
            assert_eq!((why as usize, Why::of_code(n as u8)), (n, why));
        }
        assert_eq!(Part::EVERY.map(|p| p.bit()), [1, 2, 4, 8, 16, 32]);
        assert!(Part::ALL.iter().all(|p| Part::of_switch(p.switch()) == Some(*p)));
        assert_eq!(Part::of_switch("CMAC_LIBRARY_PREFETCH"), None, "a sub-part has no row of its own");
    }
}
