//! The next plan's translator overhaul harness (`research/next-plan/PLAN.md` section 4a, scale-2;
//! wave N1, 2026-12-27): the per-program cache key the area-2 rewrites (register pressure, the
//! N2 and N3 builds) plug into, so a rewrite re-keys only the programs it is armed for and a
//! player's other kept translations stay theirs.
//!
//! - The armed list ([`Setting`], `CMAC_AMD_OVERHAUL`): program hashes as the logs write them
//!   (`39f0e9aeb156a61c`, 16 hex digits, `0x` allowed, separated by commas, semicolons or spaces).
//!   An on word alone (`1`, `on`) arms the AMD default list ([`DEFAULT_ARMED`]) on any AMD card;
//!   an off word arms nothing; unset, the default list is armed on an RDNA 3 card alone (risk-1,
//!   [`super::host_rdna3`]). An AMD host only, always ([`super::host_amd`]): on any other card
//!   nothing is armed, whatever is set, and no key moves.
//! - [`overhaul_key_for`]: the overhaul's part of an armed program's key (its tag, the overhaul's
//!   code, [`crate::overhaul_code`]: [`FILES`] and every `overhaul` region in the translator's
//!   sources, so a transform's hook edited re-keys the armed programs; the program and its
//!   transforms, [`transforms_for`]); `None` for every program not
//!   armed. Fed into that program's own rules digest alone ([`feed`], from
//!   `by_hash::rules_digest_with_scoped`, in a `new-work-begin overhaul` region, which no stock,
//!   sibling, feature or part digest takes).
//! - The transforms: each program's row of [`TRANSFORMS`] (its defaults) and the hand transforms
//!   switched on ([`HAND`]). A build adds its transform's name to a program's row here and its
//!   lowering hook in its own `overhaul` region (a file of its own goes in [`FILES`]); the name and
//!   that code then re-key the armed programs alone.
//! - Since 2026-12-27 (C11 judge, `research/next-plan/c11/result.md`): [`DEFAULT_ARMED`] holds
//!   the programs that won their flights and [`TRANSFORMS`] their rows (dk-1's shared bounds on
//!   17af, 15c3 and 4cde; pipe-3's loop caps on 15c3). A hand switch set to an off word takes its
//!   transform out of every row ([`hand_off`]: `CMAC_AMD_SHARED_BOUNDS=0`, `CMAC_AMD_LOOP_CAPS=0`,
//!   the all-off flight's words); set to an on word it runs in every armed program, as before.
//!
//! This file is in no translation's key itself (`crate::amd_speed_sources`): an edit to it moves
//! only the keys of armed programs, through [`overhaul_key_for`]. `tests/overhaul_stock.rs` pins
//! that with nothing armed no key moves, on either maker.
//!
//! Black box: the first key of each armed program is told to `cmac-gpu` ([`set_note`],
//! [`OverhaulNote`]), which logs "translator overhaul: ..." and keeps the meta `amd.overhaul`.
//!
//! 2026-12-27 (the next plan's scale-7 and scale-8, wave N1):
//! - The rollout rungs (`PLAN.md` 4c, [`Rung`]): rung 1 one program named, rungs 2-3 a list named
//!   (in the value, or in a file the value names as `@<path>`: hashes separated as in the value or
//!   by line ends, `#` starts a comment), rung 4 the AMD default table ([`DEFAULT_ARMED`], RDNA 3
//!   alone unless asked). `cmac-gpu` says the rung in its start line, the meta and event 938.
//! - The fallback ([`fall_back`]): a program the driver refused a pipeline for is disarmed for
//!   the rest of the process, so its next translation is stock, under the stock key
//!   (`cmac-gpu`'s `amd_speed::overhaul_fallback`, event 933). [`listed`] still says the setting
//!   named it.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// The switch: the armed list (an AMD host only).
pub const SWITCH: &str = "CMAC_AMD_OVERHAUL";

/// The AMD default list (the rollout's rung 4, `PLAN.md` 4c): armed when [`SWITCH`] is unset on an
/// RDNA 3 card, or set to an on word on any AMD card (sorted). Since 2026-12-27 (C11): the programs
/// whose [`TRANSFORMS`] rows won their flights; 1cd9 is not one (dk-1 failed its RGA gate, SGPR
/// 100 -> 102), nor 982f (loop caps neutral). Since 2026-12-28 (the translator plan's phase 3
/// bundle, made the AMD default after the user's picture look of its flights): the bundle's eleven
/// programs, the three of C11 among them.
pub const DEFAULT_ARMED: &[u64] =
    &[P_15C3, P_17AF, P_2DC3, P_4653, P_4CDE, P_64EA, P_940C, P_B58E, P_CCB2, P_F0C9, P_F22A];

/// 15c3, a pixel program: dk-1 flat (exact), loop caps -0.001 to -0.005 ms (C11 s2, s3, virage).
const P_15C3: u64 = 0x15c3_4c90_6ac8_b908;
/// 17af, a compute program: dk-1 (360 reads shared, RGA VALU -10.6 %); not loop caps (slower on
/// the card in C11: 0.126 -> 0.148 ms in its heavy windows).
const P_17AF: u64 = 0x17af_15c4_015c_b4b6;
/// 4cde, a pixel program: dk-1 -0.005 / -0.018 ms (C11 s2, s3).
const P_4CDE: u64 = 0x4cde_9067_81d9_b043;
/// The phase 3 bundle's other programs (2026-12-28): shared bounds and the list fold, as its
/// flights ran them (`CMAC_AMD_SHARED_BOUNDS=1`, `CMAC_AMD_XR1_LIST_FOLD=1`).
const P_2DC3: u64 = 0x2dc3_64df_5d32_78b8;
const P_4653: u64 = 0x4653_9424_133f_9b74;
const P_64EA: u64 = 0x64ea_0f34_28db_6a24;
const P_940C: u64 = 0x940c_2635_dc13_12f4;
const P_B58E: u64 = 0xb58e_b3ca_6ee4_6427;
const P_CCB2: u64 = 0xccb2_ef0f_6122_3a15;
const P_F0C9: u64 = 0xf0c9_1b4d_2578_f5bf;
const P_F22A: u64 = 0xf22a_76fc_b967_ee59;

/// The phase 3 bundle's row (2026-12-28): what its two hand switches added to every armed program.
const SB_LF: &[&str] = &[SHARED_BOUNDS, LIST_FOLD];

/// Each program's transforms, by name (its key names them in this order): the defaults an armed
/// program takes with no hand switch set (C11, 2026-12-27). 15c3 carries both; the two were not
/// flown together (both exact by design; `research/next-plan/c11/result.md` section 3). Since
/// 2026-12-28 (phase 3 bundle): every row also holds the list fold, in the order the bundle's hand
/// switches gave its keys (the row, then [`HAND`]'s order), so the default keys and translations
/// are the bundle's; `CMAC_AMD_SHARED_BOUNDS=0` or `CMAC_AMD_XR1_LIST_FOLD=0` takes one out.
pub const TRANSFORMS: &[(u64, &[&str])] = &[
    (P_15C3, &[SHARED_BOUNDS, LOOP_CAPS, LIST_FOLD]),
    (P_17AF, SB_LF),
    (P_2DC3, SB_LF),
    (P_4653, SB_LF),
    (P_4CDE, SB_LF),
    (P_64EA, SB_LF),
    (P_940C, SB_LF),
    (P_B58E, SB_LF),
    (P_CCB2, SB_LF),
    (P_F0C9, SB_LF),
    (P_F22A, SB_LF),
];

/// The next plan's emul-2 (a) (wave N2, 2026-12-27): the view-shift wrap test as a compare,
/// `off >u ~shift` in place of `(off + shift) <u shift` (`overhaul_xlate`). The same truth for
/// every pair of 32-bit values, so the translation computes the same; the card keeps it on the
/// scalar unit (n0\emul-2.md).
pub const SCALAR_WRAP: &str = "scalar_wrap";

/// The transforms a flight switches on by hand (wave N2, 2026-12-27), each with its own switch,
/// off unless set: one taken only in an armed program ([`armed`]), whose key names it
/// ([`transforms_now`]), so a program not armed keeps its key and its translation.
pub const HAND: &[(&str, &str)] = &[
    (SCALAR_WRAP, "CMAC_AMD_SCALAR_WRAP"),
    (SHARED_BOUNDS, "CMAC_AMD_SHARED_BOUNDS"),
    (LOOP_CAPS, "CMAC_AMD_LOOP_CAPS"),
    (LIST_FOLD, "CMAC_AMD_XR1_LIST_FOLD"),
    (LIST_COPY, "CMAC_AMD_XR2_LIST_FOLD"),
];

/// The translator-efficiency plan's round 1, lane "scalar" P2 (2026-12-28,
/// `CMAC_AMD_XR1_LIST_FOLD`): a view table's list word at a fixed offset is read at
/// `((u >> 5) << 2) + ((K >> 5) << 2)` in place of `((u + K) >> 5) << 2` (`u` the table's
/// user-data word, `K` the console's constant offset), so the table's part is made once and each
/// list read takes an immediate offset. The same dword of `t252` for every `u` the host writes (a
/// multiple of 32 below 2^26; `cmac-gpu` checks each word while the switch is on) and every `K` the
/// lowering takes (`overhaul_xlate::list_fold_applies`). A hand transform: in armed programs
/// alone; since 2026-12-28 (phase 3 bundle) in every [`TRANSFORMS`] row, `=0` takes it out.
pub const LIST_FOLD: &str = "list_fold";

/// The translator plan's round 2 item 6b (2026-12-29, `CMAC_AMD_XR2_LIST_FOLD`): [`LIST_FOLD`]
/// also where the load's base is a scalar copy of the table's user-data word (`s_mov_b32 sN,
/// s<word>`, the console code's 64-bit address pair of a second table: cbuffer row 1 `.y` in
/// 34fb, 28 reads, ~85 SALU [estimate, research/translator/phase3/h34fb.md]). The same bits as the
/// word, so the same dword of `t252` for every word the host writes, by the round-1 proof
/// (`overhaul_xlate`). A hand transform, unset on an AMD RDNA 3 card on since 2026-12-29 (waste
/// hunt defaults on for amd, `super::AMD_DEFAULT_ON_RDNA3`; `=0` off); it runs only beside [`LIST_FOLD`]
/// ([`runnable`] keeps it out of a key whose transforms lack the fold), in armed programs alone.
pub const LIST_COPY: &str = "list_fold_copy";

/// The next plan's dk-1 (wave N3, `PLAN.md` 2f, 2026-12-27): one bound for all raw reads of one
/// view. A read through a raw view that begins `shift` bytes early, at an offset that may pass
/// 2^32 with the shift added, is `umin(off, 0x7fff_ffc0 - shift) + shift` (the bound made once
/// for the view, two instructions a read) in place of
/// `umin(select((off + shift) <u shift, off, off + shift), 0x7fff_ffc0)` (four). The same byte
/// for every offset while the view begins at most `0x7fff_ffc0` bytes early, which the
/// lowering's own bound on the shift proves (`CONSTANTS_REACH`, or 12); a read whose shift it
/// cannot bound so is left as it was (`overhaul_xlate`, `shared_bound_applies`).
///
/// A hand transform runs in every armed program. Its N3 gate (`research/next-plan/n3/dk1.md`)
/// passed on 17af, 4cde and 15c3 and failed on 1cd9 (pixel SGPRs 102 > 100): with the switch
/// set to an on word, keep 1cd9 out of `CMAC_AMD_OVERHAUL`'s list. Promoted 2026-12-27 (C11
/// KEEP): [`TRANSFORMS`] rows for the three that passed; unset, it runs there alone, and
/// `CMAC_AMD_SHARED_BOUNDS=0` takes it out of them.
pub const SHARED_BOUNDS: &str = "shared_bounds";

/// The next plan's pipe-3 (wave N3, 2026-12-27): the single-exit cap form (`overhaul_caps`): a loop
/// whose back edge is unconditional and whose only way out is its header's test has its cap tested
/// on that way out, not at the back edge, so the loop has one exit. Promoted 2026-12-27 (C11): a
/// [`TRANSFORMS`] row for 15c3 alone (17af was slower on the card; 1cd9 and 982f neutral);
/// `CMAC_AMD_LOOP_CAPS=0` takes it out.
pub const LOOP_CAPS: &str = "loop_caps";

/// [`HAND`]'s switches, read once each (in [`HAND`]'s order).
static HAND_SWITCHES: [super::Switch; 5] = [
    super::Switch::new(HAND[0].1),
    super::Switch::new(HAND[1].1),
    super::Switch::new(HAND[2].1),
    super::Switch::new(HAND[3].1),
    super::Switch::new(HAND[4].1),
];

#[cfg(test)]
thread_local! {
    /// A test's hand transforms switched on, on this thread (else the environment's).
    static TEST_HAND: std::cell::RefCell<Option<Vec<&'static str>>> = const { std::cell::RefCell::new(None) };
    /// A test's hand transforms set to an off word, on this thread (else the environment's).
    static TEST_HAND_OFF: std::cell::RefCell<Option<Vec<&'static str>>> = const { std::cell::RefCell::new(None) };
    /// The transform notes told on this thread (tests read them back).
    static TOLD_HERE: std::cell::RefCell<Vec<TransformNote>> = const { std::cell::RefCell::new(Vec::new()) };
}

thread_local! {
    /// The program [`feed`] last made a key for on this thread, and the transforms that key named
    /// (none: not armed then). Where the translation being made is that program, a transform runs
    /// only if this names it ([`takes`]), so a stock key never holds a transformed translation.
    static KEYED_HERE: std::cell::RefCell<(u64, Vec<&'static str>)> = const { std::cell::RefCell::new((0, Vec::new())) };
}

/// For tests: runs `f` with the hand transforms `on` switched on (the others off), on this thread.
#[cfg(test)]
pub(crate) fn test_hand<R>(on: &[&'static str], f: impl FnOnce() -> R) -> R {
    let was = TEST_HAND.replace(Some(on.to_vec()));
    let r = f();
    TEST_HAND.replace(was);
    r
}

/// For tests: runs `f` with the hand transforms `off` set to an off word, on this thread.
#[cfg(test)]
pub(crate) fn test_hand_off<R>(off: &[&'static str], f: impl FnOnce() -> R) -> R {
    let was = TEST_HAND_OFF.replace(Some(off.to_vec()));
    let r = f();
    TEST_HAND_OFF.replace(was);
    r
}

/// For tests: the transform notes told on this thread since the last call.
#[cfg(test)]
pub(crate) fn test_take_told() -> Vec<TransformNote> {
    TOLD_HERE.with_borrow_mut(std::mem::take)
}

/// The hand transforms set to an off word in this process (by name, [`HAND`]'s order): taken out
/// of every program's [`TRANSFORMS`] row (the defaults' off words, 2026-12-27). Whatever the host:
/// off AMD nothing is armed anyway.
pub fn hand_off() -> Vec<&'static str> {
    #[cfg(test)]
    if let Some(off) = TEST_HAND_OFF.with_borrow(|t| t.clone()) {
        return HAND.iter().map(|h| h.0).filter(|n| off.contains(n)).collect();
    }
    HAND.iter().zip(&HAND_SWITCHES).filter(|(_, s)| s.set_off()).map(|(h, _)| h.0).collect()
}

/// `table` without the transforms `off` names (pure).
pub fn table_without(table: &[&'static str], off: &[&'static str]) -> Vec<&'static str> {
    table.iter().copied().filter(|t| !off.contains(t)).collect()
}

/// The hand transforms switched on in this process (by name, [`HAND`]'s order). The switch's own
/// rule: an on word AND an AMD host.
pub fn hand_on() -> Vec<&'static str> {
    #[cfg(test)]
    if let Some(on) = TEST_HAND.with_borrow(|t| t.clone()) {
        return HAND.iter().map(|h| h.0).filter(|n| on.contains(n) && super::host_amd()).collect();
    }
    HAND.iter().zip(&HAND_SWITCHES).filter(|(_, s)| s.on()).map(|(h, _)| h.0).collect()
}

/// `table` (the program's row of [`TRANSFORMS`]) and then `hand` (the hand transforms on), each
/// name once (pure).
pub fn transforms_with(table: &[&'static str], hand: &[&'static str]) -> Vec<&'static str> {
    let mut all: Vec<&'static str> = table.to_vec();
    for h in hand {
        if !all.contains(h) {
            all.push(h);
        }
    }
    all
}

/// The transforms of `hash` in this process: its row of [`TRANSFORMS`] without those switched off
/// ([`hand_off`]), then the hand transforms switched on, but those the run cannot take
/// ([`runnable`]). They take effect only in an armed program.
pub fn transforms_now(hash: u64) -> Vec<&'static str> {
    // (2026-12-28, to-do 11 K3: inside a tuned scope with the overhaul knob, its set alone, in
    // place of the row and the hand switches; AMD only, `tune::overhaul_here`)
    if let Some(tuned) = crate::emit::tune::overhaul_here(hash) {
        return runnable(tuned, super::super::loop_report());
    }
    // (2026-12-29, round 2 item 2: a program `CMAC_AMD_XR2_SCALAR` takes and no row names gets its
    // row from it, [`row_now`].)
    let table = table_without(row_now(hash), &hand_off());
    runnable(transforms_with(&table, &hand_on()), super::super::loop_report())
}

/// `all` without the transforms a run with the loop report on (`CMAC_LOOP_REPORT`, a diagnostics
/// build's) does not take: [`LOOP_CAPS`] (the report's own cap block stands at the back edge), so
/// a key never names a transform its translation lacks (pure). (2026-12-29, round 2 item 6b: nor
/// [`LIST_COPY`] without [`LIST_FOLD`], which it extends: alone it rewrites nothing.)
pub fn runnable(mut all: Vec<&'static str>, loop_report: bool) -> Vec<&'static str> {
    if loop_report {
        all.retain(|&t| t != LOOP_CAPS);
    }
    if !all.contains(&LIST_FOLD) {
        all.retain(|&t| t != LIST_COPY);
    }
    all
}

/// Whether the translation being made on this thread (`by_hash::current_hash`) takes `name`.
/// Where a key was made for it on this thread (a cached translation: the key is made just before),
/// what that key named ([`KEYED_HERE`]); where none was (no cache, the offline translate: no key
/// holds the result), the program armed now with `name` among its transforms.
pub fn takes(name: &str) -> bool {
    let hash = crate::emit::by_hash::current_hash();
    if hash == 0 {
        return false;
    }
    // (2026-12-28, to-do 11 K3: a tuned scope's knob first; its key never touches [`KEYED_HERE`],
    // so a stock translation after it takes the stock set)
    if crate::emit::tune::overhaul_here(hash).is_some() {
        return transforms_now(hash).contains(&name);
    }
    KEYED_HERE.with_borrow(|(h, t)| if *h == hash { t.contains(&name) } else { armed(hash) && transforms_now(hash).contains(&name) })
}

/// For tests: runs `f` as if [`feed`] had keyed `hash` with `transforms` on this thread, inside
/// `hash`'s translation.
#[cfg(test)]
pub(crate) fn test_keyed<R>(hash: u64, transforms: &[&'static str], f: impl FnOnce() -> R) -> R {
    let was = KEYED_HERE.replace((hash, transforms.to_vec()));
    let r = {
        let _h = crate::emit::by_hash::enter_hash(hash);
        f()
    };
    KEYED_HERE.replace(was);
    r
}

// ---- the transforms' black box (told to `cmac-gpu`) ----

/// A transform that ran in a program's translation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransformNote {
    pub program: u64,
    pub transform: &'static str,
    /// The sites it rewrote in this translation.
    pub sites: u32,
    /// The sites it found and left (a form it does not rewrite).
    pub left: u32,
}

static TRANSFORM_NOTE: OnceLock<fn(&TransformNote)> = OnceLock::new();
/// Translations a hand transform ran in, and the sites it rewrote, in this process.
static TRANSFORM_RUNS: AtomicU64 = AtomicU64::new(0);
static TRANSFORM_SITES: AtomicU64 = AtomicU64::new(0);

/// Who is told of each transform run (`cmac-gpu`: the log and the meta). Once.
pub fn set_transform_note(note: fn(&TransformNote)) {
    let _ = TRANSFORM_NOTE.set(note);
}

/// Tells of a transform run (the transforms call it).
pub fn told(n: &TransformNote) {
    #[cfg(test)]
    TOLD_HERE.with_borrow_mut(|t| t.push(*n));
    TRANSFORM_RUNS.fetch_add(1, Relaxed);
    TRANSFORM_SITES.fetch_add(u64::from(n.sites), Relaxed);
    if let Some(note) = TRANSFORM_NOTE.get() {
        note(n);
    }
}

/// (Translations a hand transform ran in, sites rewritten) so far in this process.
pub fn transform_totals() -> (u64, u64) {
    (TRANSFORM_RUNS.load(Relaxed), TRANSFORM_SITES.load(Relaxed))
}

/// The rules digest's tag of an armed program ("AMDOVH" 1).
const TAG: u64 = 0x414d_444f_5648_0001;

/// What [`SWITCH`] says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Setting {
    /// Unset: [`DEFAULT_ARMED`] on an RDNA 3 card, nothing on any other.
    Unset,
    /// An off word: nothing.
    Off,
    /// An on word alone: [`DEFAULT_ARMED`] on any AMD card.
    Default,
    /// The programs named.
    Programs(Vec<u64>),
}

/// The words that, alone, arm [`DEFAULT_ARMED`] by hand.
const ON_WORDS: [&str; 4] = ["1", "on", "true", "yes"];

/// One program hash as the logs write it (16 hex digits, `0x` allowed).
fn hash_of(word: &str) -> Option<u64> {
    let hex = word.strip_prefix("0x").or_else(|| word.strip_prefix("0X")).unwrap_or(word);
    (hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| u64::from_str_radix(hex, 16).ok()).flatten()
}

/// [`SWITCH`]'s value (`None`: unset) as a [`Setting`], and the words it could not read (pure).
/// A value with no program hash and an unread word arms nothing. Words are separated by commas,
/// semicolons, spaces, tabs or line ends; `#` starts a comment to the end of its line.
pub fn parse(value: Option<&str>) -> (Setting, Vec<String>) {
    let Some(value) = value else { return (Setting::Unset, Vec::new()) };
    if !super::value_on(Some(value)) {
        return (Setting::Off, Vec::new());
    }
    let words: Vec<&str> = value
        .lines()
        .map(|line| line.split('#').next().unwrap_or(""))
        .flat_map(|line| line.split([',', ';', ' ', '\t', '\r']))
        .filter(|w| !w.is_empty())
        .collect();
    let programs: Vec<u64> = words.iter().filter_map(|w| hash_of(w)).collect();
    let unread: Vec<String> = words.iter().filter(|w| hash_of(w).is_none()).map(|w| (*w).to_owned()).collect();
    match (programs.is_empty(), unread.as_slice()) {
        (false, _) => (Setting::Programs(programs), unread),
        (true, [one]) if ON_WORDS.contains(&one.to_ascii_lowercase().as_str()) => (Setting::Default, Vec::new()),
        (true, _) => (Setting::Off, unread),
    }
}

/// [`parse`], where a value `@<path>` names a file of the list (scale-8's rungs 2-3, a list too
/// long for the environment): `read` gives the file's text. A file that cannot be read, or that
/// names no program, arms nothing; one not read says so as an unread word.
pub fn parse_with(value: Option<&str>, read: impl FnOnce(&str) -> Result<String, String>) -> (Setting, Vec<String>) {
    let Some(path) = value.map(str::trim).and_then(|v| v.strip_prefix('@')) else { return parse(value) };
    match read(path) {
        Ok(text) => match parse(Some(&text)) {
            // (An empty or all-comment file, or an on word in it: nothing armed, never the default list.)
            (Setting::Programs(list), unread) => (Setting::Programs(list), unread),
            (_, unread) => (Setting::Off, unread),
        },
        Err(why) => (Setting::Off, vec![format!("@{path} (not read: {why})")]),
    }
}

/// The rollout rung a setting stands at on a host (`PLAN.md` 4c; scale-8), from the programs it
/// arms there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rung {
    /// Nothing armed: stock everywhere.
    None,
    /// Rung 1: one program named by hand.
    One,
    /// Rungs 2-3: a list named by hand (the hot programs past G3-G7, or every program of C past
    /// G3-G6; the list's own file says which).
    List,
    /// Rung 4: the AMD default table ([`DEFAULT_ARMED`]).
    Table,
}

impl Rung {
    /// The rung of `setting` on a host that is AMD's (`amd`) and RDNA 3 (`rdna3`) or not (pure).
    pub fn of(setting: &Setting, amd: bool, rdna3: bool) -> Self {
        match (setting, armed_list(setting, amd, rdna3).len()) {
            (_, 0) => Self::None,
            (Setting::Programs(_), 1) => Self::One,
            (Setting::Programs(_), _) => Self::List,
            (Setting::Unset | Setting::Default | Setting::Off, _) => Self::Table,
        }
    }

    /// The number in the start line, the meta and event 938's aux: 0, 1, 2 (rungs 2-3) or 4.
    pub const fn code(self) -> u16 {
        match self {
            Self::None => 0,
            Self::One => 1,
            Self::List => 2,
            Self::Table => 4,
        }
    }

    /// Its words.
    pub const fn words(self) -> &'static str {
        match self {
            Self::None => "no rung (nothing armed)",
            Self::One => "rung 1 (one program named)",
            Self::List => "rungs 2-3 (a list named)",
            Self::Table => "rung 4 (the AMD default table)",
        }
    }
}

/// The programs armed by `setting` on a host that is AMD's (`amd`) and RDNA 3 (`rdna3`) or not
/// (pure). Nothing on another card, whatever is set.
pub fn armed_list(setting: &Setting, amd: bool, rdna3: bool) -> &[u64] {
    if !amd {
        return &[];
    }
    match setting {
        Setting::Unset if rdna3 => DEFAULT_ARMED,
        Setting::Unset | Setting::Off => &[],
        Setting::Default => DEFAULT_ARMED,
        Setting::Programs(list) => list,
    }
}

/// Whether `hash` is armed by `setting` on such a host (pure).
pub fn armed_for(setting: &Setting, amd: bool, rdna3: bool, hash: u64) -> bool {
    hash != 0 && armed_list(setting, amd, rdna3).contains(&hash)
}

/// The transforms of `hash` (pure): none for a program [`TRANSFORMS`] does not name.
pub fn transforms_for(hash: u64) -> &'static [&'static str] {
    TRANSFORMS.iter().find(|(h, _)| *h == hash).map_or(&[], |(_, t)| t)
}

/// The overhaul's own files, hashed whole into its code ([`crate::overhaul_code`]): this one, and
/// each transform's own file when a later build adds one.
pub const FILES: &[&str] =
    &[include_str!("overhaul.rs"), include_str!("overhaul_xlate.rs"), include_str!("overhaul_caps.rs")];

/// The overhaul's part of `hash`'s key with the program armed (`armed`) or not: its tag, the
/// overhaul's code ([`crate::overhaul_code`]: [`FILES`] and every `overhaul` region's hook in the
/// translator's sources), the program and its transforms; `None` when not armed.
pub fn key_for(armed: bool, hash: u64) -> Option<[u8; 32]> {
    key_with(armed, hash, crate::overhaul_code())
}

/// [`key_for`] with `code` as the overhaul's code; the transforms are [`transforms_now`]'s.
pub fn key_with(armed: bool, hash: u64, code: &[u8; 32]) -> Option<[u8; 32]> {
    if !armed {
        return None;
    }
    key_of(hash, code, &transforms_now(hash))
}

/// An armed program's key with `code` as the overhaul's code and `transforms` as its transforms
/// (pure). With no hand transform on, the key of [`TRANSFORMS`]'s row, as before.
pub fn key_of(hash: u64, code: &[u8; 32], transforms: &[&str]) -> Option<[u8; 32]> {
    let mut h = blake3::Hasher::new();
    h.update(&TAG.to_le_bytes());
    h.update(code);
    h.update(&hash.to_le_bytes());
    h.update(&(transforms.len() as u64).to_le_bytes());
    for t in transforms {
        h.update(&(t.len() as u64).to_le_bytes());
        h.update(t.as_bytes());
    }
    Some(*h.finalize().as_bytes())
}

#[cfg(test)]
thread_local! {
    /// A test's setting on this thread (else the environment's).
    static TEST_SETTING: std::cell::RefCell<Option<Setting>> = const { std::cell::RefCell::new(None) };
}

/// For tests: runs `f` with [`SWITCH`] as `setting`, on this thread.
#[cfg(test)]
pub(crate) fn test_setting<R>(setting: Setting, f: impl FnOnce() -> R) -> R {
    let was = TEST_SETTING.replace(Some(setting));
    let r = f();
    TEST_SETTING.replace(was);
    r
}

/// [`SWITCH`] as this process's environment sets it (read once) and the words it could not read.
pub fn setting() -> &'static (Setting, Vec<String>) {
    static READ: OnceLock<(Setting, Vec<String>)> = OnceLock::new();
    READ.get_or_init(|| {
        parse_with(std::env::var(SWITCH).ok().as_deref(), |path| std::fs::read_to_string(path).map_err(|e| e.to_string()))
    })
}

/// Whether the setting names `hash` in this process (the setting, the host's maker and
/// generation), or [`XR2_SCALAR`] takes it (2026-12-29), whether or not it fell back since
/// ([`fall_back`]).
pub fn listed(hash: u64) -> bool {
    set_listed(hash) || xr2_scalar().form(hash).is_some()
}

/// Whether [`SWITCH`]'s setting alone names `hash` in this process (the host's maker and
/// generation; [`XR2_SCALAR`] aside).
fn set_listed(hash: u64) -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_SETTING.with_borrow(|s| s.as_ref().map(|s| armed_for(s, super::host_amd(), super::host_rdna3(), hash))) {
        return on;
    }
    armed_for(&setting().0, super::host_amd(), super::host_rdna3(), hash)
}

/// Whether `hash` is armed in this process: [`listed`] and not fallen back ([`fall_back`]).
pub fn armed(hash: u64) -> bool {
    listed(hash) && !fell_back(hash)
}

/// The programs armed in this process (for the host's log line): the setting's, then those
/// [`XR2_SCALAR`] names past them (its `all` names none here: every program, said apart).
pub fn armed_now() -> Vec<u64> {
    let mut armed = armed_list(&setting().0, super::host_amd(), super::host_rdna3()).to_vec();
    if let Xr2Scalar::Programs(list) = xr2_scalar() {
        armed.extend(list.iter().map(|p| p.0).filter(|h| !armed.contains(h)).collect::<Vec<_>>());
    }
    armed
}

// ---- the translator plan's round 2, item 2 (2026-12-29): P2 and P3 past the default list ----
//
// `CMAC_AMD_XR2_SCALAR` arms the list fold ([`LIST_FOLD`], P2) and the shared bounds
// ([`SHARED_BOUNDS`], P3) in programs past [`DEFAULT_ARMED`]: the programs it names (or every
// program, `all`) are armed as by [`SWITCH`] and take [`SB_LF`] (or the form named) where
// [`TRANSFORMS`] has no row for them; a program with a row keeps its row. AMD only; unset, the on
// word on an AMD RDNA 3 card since 2026-12-29 (waste hunt defaults on for amd), else off
// ([`parse_xr2_scalar`]); whatever [`SWITCH`] says, the programs it names are armed besides (a
// switch of its own, set by hand). Exact by the two transforms' own proofs, which hold for every
// program (`overhaul_xlate`: the fold for every table word the host writes, checked by `cmac-gpu`
// while it runs; the shared bound for every offset of a view whose shift the lowering bounds to
// `0x7fff_ffc0`, a read it cannot bound left as it was). Keyed as every armed program is (its
// transforms named in [`key_of`]); a program it does not take keeps its key. `CMAC_AMD_XR1_LIST_FOLD=0`
// or `CMAC_AMD_SHARED_BOUNDS=0` still takes its transform out ([`hand_off`]).

/// The round 2 widening switch.
pub const XR2_SCALAR: &str = "CMAC_AMD_XR2_SCALAR";

/// Form bit: the list fold ([`LIST_FOLD`]).
pub const XR2_LF: u8 = 1;
/// Form bit: the shared bounds ([`SHARED_BOUNDS`]).
pub const XR2_SB: u8 = 2;

/// The programs an on word alone arms with [`XR2_SCALAR`] (2026-12-29, round 2 item 2's RGA gate,
/// gfx1100): each with its form, and each a clean G5 pass, on every form of it a run makes (plain,
/// quad, the forced tuned sibling): fewer instructions, and VGPRs, VGPR allocation, SGPRs and scratch
/// not higher in any form. Not one of them is in [`DEFAULT_ARMED`]. 271a, 43e2, 48e7, 59b1 and a9a0
/// take the list fold alone: with the shared bounds too their SGPRs rise (271a 86 -> 102, 43e2
/// 90 -> 102, 48e7 tuned 92 -> 94, 59b1 46 -> 48, a9a0 tuned 90 -> 100; with the list fold alone
/// none rises), so `lf+sb` for them is a G5 exception only the user can grant: name them by hand.
/// 1cd9 (`lf+sb`): SGPR plain 100 -> 94, quad 100 -> 94, tuned 96 -> 96. 8cb2 (`lf`): SGPR plain
/// 99 -> 99, tuned 103 -> 103. Left out: 8bbc and 915e (fewer instructions, more VALU: name them by
/// hand), fd46 / 6d7f / 488b / 7c64 (no change), and four pixel programs RGA cannot make a pipeline
/// of (not counted).
pub const XR2_SCALAR_LIST: &str = "\
    1cd9bc634417a981=lf+sb,\
    17e736204a05a105=lf+sb,\
    271a87c54ac648a5=lf,\
    34fb51b8a0312e82=lf,\
    36f04a4ed0ad1d9b=lf+sb,\
    43e24028d4a1faef=lf,\
    48e74d16cbfa45e3=lf,\
    577248728544d74b=lf+sb,\
    59b1ba494f18c894=lf,\
    60aa3af524b8e3d4=lf+sb,\
    659fe9cae59dbd88=lf,\
    7115e46a79c78f98=lf,\
    89069e131eabee03=lf,\
    8cb27ccf2d50c606=lf,\
    982f3cccd5c04294=lf,\
    9938c251a313fe28=lf,\
    a3d1a26ad0c8c2cd=lf,\
    a9a0b814cd938ec0=lf";

/// What [`XR2_SCALAR`] says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Xr2Scalar {
    /// Unset, an off word, a word it cannot read, or another maker's card.
    Off,
    /// `all`: every program, both transforms.
    All,
    /// These programs, each with its form bits (sorted, no repeats).
    Programs(Vec<(u64, u8)>),
}

impl Xr2Scalar {
    /// The form bits for `hash` (none: not taken).
    pub fn form(&self, hash: u64) -> Option<u8> {
        match self {
            Self::Off => None,
            _ if hash == 0 => None,
            Self::All => Some(XR2_LF | XR2_SB),
            Self::Programs(list) => list.binary_search_by_key(&hash, |p| p.0).ok().map(|i| list[i].1),
        }
    }

    /// Whether any program takes the list fold (the host then checks its table words).
    pub fn any_list_fold(&self) -> bool {
        match self {
            Self::Off => false,
            Self::All => true,
            Self::Programs(list) => list.iter().any(|p| p.1 & XR2_LF != 0),
        }
    }
}

/// A form's words: `lf`, `sb`, `lf+sb` (both when left out), pure.
fn xr2_form_of(word: &str) -> Option<u8> {
    let mut form = 0;
    for w in word.split('+') {
        form |= match w.trim().to_ascii_lowercase().as_str() {
            "lf" => XR2_LF,
            "sb" => XR2_SB,
            _ => return None,
        };
    }
    (form != 0).then_some(form)
}

/// [`XR2_SCALAR`]'s value (`None`: unset) as an [`Xr2Scalar`] (pure): an off word or unset,
/// [`Xr2Scalar::Off`]; `all`, every program; an on word alone, [`XR2_SCALAR_LIST`]; else program
/// hashes (16 hex digits, `0x` allowed) apart by commas, semicolons or spaces, each with
/// `=lf`, `=sb` or `=lf+sb` (both when left out). Any word it cannot read turns it off.
pub fn parse_xr2_scalar(value: Option<&str>) -> Xr2Scalar {
    let Some(v) = value.map(str::trim) else { return Xr2Scalar::Off };
    if !super::value_on(Some(v)) {
        return Xr2Scalar::Off;
    }
    if v.eq_ignore_ascii_case("all") {
        return Xr2Scalar::All;
    }
    if ON_WORDS.contains(&v.to_ascii_lowercase().as_str()) {
        return if XR2_SCALAR_LIST.is_empty() { Xr2Scalar::Off } else { parse_xr2_scalar(Some(XR2_SCALAR_LIST)) };
    }
    let mut list: Vec<(u64, u8)> = Vec::new();
    for word in v.split([',', ';', ' ', '\t', '\r', '\n']).filter(|w| !w.is_empty()) {
        let (hash, form) = match word.split_once('=') {
            Some((h, f)) => (h, xr2_form_of(f)),
            None => (word, Some(XR2_LF | XR2_SB)),
        };
        match (hash_of(hash), form) {
            (Some(h), Some(f)) if h != 0 => {
                if !list.iter().any(|p| p.0 == h) {
                    list.push((h, f));
                }
            }
            _ => return Xr2Scalar::Off,
        }
    }
    list.sort_unstable_by_key(|p| p.0);
    if list.is_empty() { Xr2Scalar::Off } else { Xr2Scalar::Programs(list) }
}

#[cfg(test)]
thread_local! {
    /// A test's [`XR2_SCALAR`] on this thread (else off).
    static TEST_XR2: std::cell::RefCell<Option<Xr2Scalar>> = const { std::cell::RefCell::new(None) };
}

/// For tests: runs `f` with [`XR2_SCALAR`] as `x`, on this thread (the host still decides).
#[cfg(test)]
pub(crate) fn test_xr2<R>(x: Xr2Scalar, f: impl FnOnce() -> R) -> R {
    let was = TEST_XR2.replace(Some(x));
    let r = f();
    TEST_XR2.replace(was);
    r
}

/// [`XR2_SCALAR`] as this process has it: the environment's (read once), on an AMD host alone
/// ([`super::host_amd`], asked each call); [`Xr2Scalar::Off`] on any other card. Unset on an AMD
/// RDNA 3 card, the on word ([`XR2_SCALAR_LIST`]: `super::AMD_DEFAULT_VALUES_RDNA3`, 2026-12-29,
/// waste hunt defaults on for amd), one parse per answer as the phase 3 switches read theirs.
pub fn xr2_scalar() -> &'static Xr2Scalar {
    static OFF: Xr2Scalar = Xr2Scalar::Off;
    if !super::host_amd() {
        return &OFF;
    }
    #[cfg(test)]
    {
        TEST_XR2.with_borrow(|t| t.clone()).map_or(&OFF, |x| Box::leak(Box::new(x)))
    }
    #[cfg(not(test))]
    {
        static READ: [OnceLock<Xr2Scalar>; 2] = [const { OnceLock::new() }; 2];
        let default = super::default_value(XR2_SCALAR);
        READ[usize::from(default.is_some())].get_or_init(|| parse_xr2_scalar(super::value_or(XR2_SCALAR, default).as_deref()))
    }
}

/// The row [`XR2_SCALAR`] gives a program of form `form` (pure): [`SB_LF`]'s order.
pub fn xr2_row(form: Option<u8>) -> &'static [&'static str] {
    match form.map(|f| f & (XR2_LF | XR2_SB)) {
        Some(f) if f == XR2_LF | XR2_SB => SB_LF,
        Some(XR2_LF) => &[LIST_FOLD],
        Some(XR2_SB) => &[SHARED_BOUNDS],
        _ => &[],
    }
}

/// The row of `hash` in this process: its [`TRANSFORMS`] row where [`SWITCH`]'s setting arms it,
/// else the one [`XR2_SCALAR`] gives it where it takes it, else its [`TRANSFORMS`] row (so a
/// default row never runs on a card whose setting leaves it out, `all` too).
fn row_now(hash: u64) -> &'static [&'static str] {
    let row = transforms_for(hash);
    match xr2_scalar().form(hash) {
        Some(form) if row.is_empty() || !set_listed(hash) => xr2_row(Some(form)),
        _ => row,
    }
}

/// The rung this process stands at (scale-8: the host's start line, meta and event 938).
pub fn rung_now() -> Rung {
    Rung::of(&setting().0, super::host_amd(), super::host_rdna3())
}

// ---- the fallback (scale-7) ----

/// The programs the driver refused a pipeline for while armed: disarmed for good in this process.
static FELL_BACK: Mutex<Vec<u64>> = Mutex::new(Vec::new());
/// Whether [`FELL_BACK`] holds any (one load for the pipelines' every stage while none did).
static ANY_FELL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Scale-7 (2026-12-27): disarms `hash` for the rest of the process, so its next translation is
/// stock under the stock key (`cmac-gpu` asks after the driver refused a pipeline made with the
/// overhaul's form). True the first time for a [`listed`] program; false for one not listed (no
/// overhaul to leave) or already fallen back.
pub fn fall_back(hash: u64) -> bool {
    if hash == 0 || !listed(hash) {
        return false;
    }
    let mut gone = FELL_BACK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if gone.contains(&hash) {
        return false;
    }
    gone.push(hash);
    ANY_FELL.store(true, Relaxed);
    true
}

/// Whether `hash` fell back ([`fall_back`]) in this process.
pub fn fell_back(hash: u64) -> bool {
    hash != 0 && ANY_FELL.load(Relaxed) && FELL_BACK.lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains(&hash)
}

/// The programs fallen back so far, in their order.
pub fn fallen_back() -> Vec<u64> {
    FELL_BACK.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

/// The overhaul's part of `hash`'s key in this process: `Some` only for an armed program.
pub fn overhaul_key_for(hash: u64) -> Option<[u8; 32]> {
    // (2026-12-28, to-do 11 K3: a tuned scope's knob keys the program as armed with its set)
    key_for(armed(hash) || crate::emit::tune::overhaul_here(hash).is_some(), hash)
}

/// The rules digest of `hash` (`by_hash::rules_for`): the tag and [`overhaul_key_for`] for an
/// armed program; nothing (the digest as it was) for every other.
pub(in crate::emit) fn feed(hash: u64, f: &mut crate::emit::by_hash::Feed) -> bool {
    // (2026-12-28, to-do 11 K3: a tuned key names the knob's set in its key and leaves
    // [`KEYED_HERE`] as it was; [`takes`] reads the knob itself inside the scope)
    if crate::emit::tune::overhaul_here(hash).is_some() {
        let Some(key) = overhaul_key_for(hash) else { return false };
        f.u64(TAG);
        f.bytes(&key);
        return true;
    }
    let Some(key) = overhaul_key_for(hash) else {
        KEYED_HERE.replace((hash, Vec::new()));
        return false;
    };
    KEYED_HERE.replace((hash, transforms_now(hash)));
    f.u64(TAG);
    f.bytes(&key);
    let first = KEYED_PROGRAMS.lock().map(|mut seen| if seen.contains(&hash) { false } else { seen.push(hash); true }).unwrap_or(false);
    let keyed = KEYED.fetch_add(1, Relaxed) + 1;
    if first {
        tell(&OverhaulNote { program: hash, transforms: transforms_now(hash).len(), keyed });
    }
    true
}

// ---- the black box (told to `cmac-gpu`) ----

/// An armed program keyed for the first time in this process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverhaulNote {
    pub program: u64,
    /// Its transforms ([`transforms_for`]).
    pub transforms: usize,
    /// Keys made with the overhaul so far (every armed program, repeats included).
    pub keyed: u64,
}

static KEYED: AtomicU64 = AtomicU64::new(0);
static KEYED_PROGRAMS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
static NOTE: OnceLock<fn(&OverhaulNote)> = OnceLock::new();

/// Who is told (`cmac-gpu`: the log and the meta). Once; later calls are ignored.
pub fn set_note(note: fn(&OverhaulNote)) {
    let _ = NOTE.set(note);
}

/// Keys made with the overhaul so far.
pub fn keyed() -> u64 {
    KEYED.load(Relaxed)
}

fn tell(n: &OverhaulNote) {
    if let Some(note) = NOTE.get() {
        note(n);
    }
}

/// The key cases of [`super::key_test`]: two programs armed by name.
#[cfg(test)]
pub(in crate::emit) fn key_case() -> super::key_test::Case {
    const PROGRAMS: &[u64] = &[0x1111_2222_3333_4444, 0x39f0_e9ae_b156_a61c];
    super::key_test::Case {
        switch: SWITCH,
        programs: PROGRAMS,
        feed,
        with: |amd, asked, f| {
            // Not asked: an off word (unset and an on word alone arm the default list, tested on
            // their own in this file's tests, so this case holds once programs are armed by default).
            let setting = if asked { Setting::Programs(PROGRAMS.to_vec()) } else { Setting::Off };
            super::test_host(amd, || super::test_rdna3(true, || test_setting(setting, || f())))
        },
        source: include_str!("overhaul.rs"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: u64 = 0x39f0_e9ae_b156_a61c;
    const B: u64 = 0x59b1_ba49_4f18_c894;

    #[test]
    fn the_setting_reads_hashes_on_and_off_words() {
        assert_eq!(parse(None), (Setting::Unset, vec![]));
        for off in ["", "0", "off", "FALSE", "no"] {
            assert_eq!(parse(Some(off)).0, Setting::Off, "{off:?}");
        }
        for on in ["1", "on", "true", "yes"] {
            assert_eq!(parse(Some(on)), (Setting::Default, vec![]), "{on:?}");
        }
        assert_eq!(parse(Some("39f0e9aeb156a61c")), (Setting::Programs(vec![A]), vec![]));
        assert_eq!(parse(Some("0x39F0E9AEB156A61C, 59b1ba494f18c894")), (Setting::Programs(vec![A, B]), vec![]));
        assert_eq!(parse(Some("39f0e9aeb156a61c;nope")), (Setting::Programs(vec![A]), vec!["nope".to_owned()]));
        // A short or bad word alone arms nothing (not the default list).
        assert_eq!(parse(Some("39f0")), (Setting::Off, vec!["39f0".to_owned()]));
        assert_eq!(parse(Some("nope")), (Setting::Off, vec!["nope".to_owned()]));
        assert_eq!(parse(Some("1,2")), (Setting::Off, vec!["1".to_owned(), "2".to_owned()]));
    }

    #[test]
    fn nothing_is_armed_off_amd_and_the_default_list_is_rdna3s_alone() {
        let named = Setting::Programs(vec![A]);
        for setting in [Setting::Unset, Setting::Off, Setting::Default, named.clone()] {
            for rdna3 in [false, true] {
                assert!(armed_list(&setting, false, rdna3).is_empty(), "NVIDIA / another card: {setting:?}");
            }
        }
        // By hand, any AMD generation.
        for rdna3 in [false, true] {
            assert!(armed_for(&named, true, rdna3, A));
            assert!(!armed_for(&named, true, rdna3, B));
            assert!(!armed_for(&Setting::Off, true, rdna3, A));
            assert_eq!(armed_list(&Setting::Default, true, rdna3), DEFAULT_ARMED);
        }
        assert_eq!(armed_list(&Setting::Unset, true, true), DEFAULT_ARMED);
        assert!(armed_list(&Setting::Unset, true, false).is_empty(), "not RDNA 3: stock");
        assert!(!armed_for(&Setting::Programs(vec![0]), true, true, 0), "outside a translation");
        // C11 (2026-12-27): the default list is the programs with a row, sorted; 39f0 has none.
        assert!(DEFAULT_ARMED.is_sorted());
        assert_eq!(DEFAULT_ARMED.len(), TRANSFORMS.len());
        assert!(DEFAULT_ARMED.iter().all(|p| !transforms_for(*p).is_empty()));
        assert!(transforms_for(A).is_empty());
    }

    #[test]
    fn the_key_is_the_armed_programs_alone_and_its_own() {
        assert_eq!(key_for(false, A), None);
        let (a, b) = (key_for(true, A).unwrap(), key_for(true, B).unwrap());
        assert_ne!(a, b, "each program its own key");
        assert_eq!(key_for(true, A), Some(a), "the same twice");
        for (amd, rdna3) in [(false, false), (false, true), (true, false), (true, true)] {
            super::super::test_host(amd, || {
                super::super::test_rdna3(rdna3, || {
                    test_setting(Setting::Programs(vec![A]), || {
                        assert_eq!(overhaul_key_for(A), amd.then_some(a), "amd {amd}, rdna3 {rdna3}");
                        assert_eq!(overhaul_key_for(B), None);
                    });
                    test_setting(Setting::Unset, || assert_eq!(overhaul_key_for(A), None, "unset: 39f0 is not on the default list"));
                })
            });
        }
    }

    /// Review finding 1: the key takes the overhaul's code, so a transform's edit re-keys an armed
    /// program; and the real code is the digest of [`FILES`] and the overhaul regions.
    #[test]
    fn the_key_moves_with_the_overhauls_code() {
        let (one, two) = ([1u8; 32], [2u8; 32]);
        assert_ne!(key_with(true, A, &one), key_with(true, A, &two));
        assert_eq!(key_with(false, A, &one), None);
        assert_eq!(key_for(true, A), key_with(true, A, crate::overhaul_code()));
        assert!(FILES.iter().any(|f| f.contains("pub const SWITCH: &str = \"CMAC_AMD_OVERHAUL\";")));
    }

    /// Review finding 5: unset (RDNA 3 and not) and an on word alone, through the process path,
    /// arm exactly the default list on an AMD host and nothing on another.
    #[test]
    fn unset_and_an_on_word_arm_the_default_list_alone() {
        let probe: Vec<u64> = DEFAULT_ARMED.iter().copied().chain([A, B]).collect();
        for amd in [false, true] {
            for rdna3 in [false, true] {
                for (setting, list) in [
                    (Setting::Unset, if rdna3 { DEFAULT_ARMED } else { &[][..] }),
                    (Setting::Default, DEFAULT_ARMED),
                    (Setting::Off, &[][..]),
                ] {
                    super::super::test_host(amd, || {
                        super::super::test_rdna3(rdna3, || {
                            test_setting(setting.clone(), || {
                                for &p in &probe {
                                    let want = amd && list.contains(&p);
                                    assert_eq!(overhaul_key_for(p).is_some(), want, "{setting:?} amd {amd} rdna3 {rdna3} {p:016x}");
                                }
                            })
                        })
                    });
                }
            }
        }
    }

    /// Scale-8: a list from a file (`@<path>`), with line ends and comments; a file not read or
    /// with no program arms nothing (never the default list).
    #[test]
    fn a_list_file_arms_its_programs_and_a_bad_one_nothing() {
        let file = "# rung 2: hot programs past G3-G7\n39f0e9aeb156a61c\r\n0x59b1ba494f18c894 # 59b1\n\n";
        assert_eq!(parse_with(Some("@list.txt"), |p| Ok(if p == "list.txt" { file.to_owned() } else { String::new() })), (Setting::Programs(vec![A, B]), vec![]));
        assert_eq!(parse_with(Some(" @x "), |_| Ok("on\n".to_owned())).0, Setting::Off, "an on word in a file is no default list");
        assert_eq!(parse_with(Some("@x"), |_| Ok("# nothing\n".to_owned())), (Setting::Off, vec![]));
        let (setting, unread) = parse_with(Some("@gone.txt"), |_| Err("missing".to_owned()));
        assert_eq!((setting, unread.len()), (Setting::Off, 1));
        // Without `@`, the value itself (the reader is not asked).
        assert_eq!(parse_with(Some("39f0e9aeb156a61c"), |_| panic!("no file")), (Setting::Programs(vec![A]), vec![]));
        assert_eq!(parse_with(None, |_| panic!("no file")).0, Setting::Unset);
        // Line ends and comments in the value too.
        assert_eq!(parse(Some("39f0e9aeb156a61c\n59b1ba494f18c894 # two")), (Setting::Programs(vec![A, B]), vec![]));
    }

    /// Scale-8: the rung of each setting, by the programs it arms on the host.
    #[test]
    fn the_rung_follows_what_is_armed() {
        let one = Setting::Programs(vec![A]);
        let two = Setting::Programs(vec![A, B]);
        assert_eq!(Rung::of(&one, true, false), Rung::One);
        assert_eq!(Rung::of(&two, true, true), Rung::List);
        assert_eq!(Rung::of(&two, false, true), Rung::None, "never off AMD");
        // C11 (2026-12-27): the default table holds programs, so unset on RDNA 3 and an on word on
        // any AMD card stand at rung 4; an off word, another generation unset and NVIDIA at none.
        assert_eq!(Rung::of(&Setting::Unset, true, true), Rung::Table);
        assert_eq!(Rung::of(&Setting::Default, true, false), Rung::Table);
        assert_eq!(Rung::of(&Setting::Unset, true, false), Rung::None);
        assert_eq!(Rung::of(&Setting::Off, true, true), Rung::None);
        for s in [Setting::Unset, Setting::Default] {
            assert_eq!(Rung::of(&s, false, true), Rung::None, "{s:?}: never off AMD");
        }
        assert_eq!([Rung::None, Rung::One, Rung::List, Rung::Table].map(Rung::code), [0, 1, 2, 4]);
    }

    /// Scale-7: a fallen-back program is disarmed for good (stock key), the first call alone says
    /// so, and a program not listed has nothing to fall back from.
    #[test]
    fn a_fallen_back_program_is_disarmed_and_keyed_as_stock() {
        const C: u64 = 0x0fa1_1bac_0000_0001;
        const D: u64 = 0x0fa1_1bac_0000_0002;
        super::super::test_host(true, || {
            super::super::test_rdna3(true, || {
                test_setting(Setting::Programs(vec![C]), || {
                    assert!(listed(C) && armed(C) && overhaul_key_for(C).is_some());
                    assert!(!fall_back(D), "not listed: nothing to leave");
                    assert!(fall_back(C));
                    assert!(!fall_back(C), "once");
                    assert!(listed(C) && fell_back(C) && !armed(C));
                    assert_eq!(overhaul_key_for(C), None, "the stock key again");
                    assert!(fallen_back().contains(&C) && !fallen_back().contains(&D));
                });
            })
        });
        super::super::test_host(false, || test_setting(Setting::Programs(vec![D]), || assert!(!fall_back(D), "NVIDIA: nothing armed")));
    }

    #[test]
    fn the_key_moves_only_for_armed_programs_on_an_amd_host() {
        super::super::key_test::check(&key_case());
    }

    /// Wave N2: a hand transform is on only switched on and on an AMD host; it joins an armed
    /// program's transforms (once), moves that program's key alone, and is named in the key a
    /// translation is made under ([`takes`]).
    #[test]
    fn a_hand_transform_keys_and_takes_the_armed_programs_alone() {
        assert_eq!(HAND.len(), HAND_SWITCHES.len());
        assert!(HAND.iter().all(|(_, s)| s.starts_with(super::super::PREFIX)));
        assert_eq!(transforms_with(&["a"], &["b", "a"]), ["a", "b"]);
        // Off unless switched on, and never off AMD.
        super::super::test_host(true, || {
            assert!(test_hand(&[], hand_on).is_empty());
            assert_eq!(test_hand(&[SCALAR_WRAP], hand_on), [SCALAR_WRAP]);
        });
        super::super::test_host(false, || assert!(test_hand(&[SCALAR_WRAP], hand_on).is_empty()));
        // The key: an armed program's moves with the transform on, a program not armed has none.
        super::super::test_host(true, || {
            test_setting(Setting::Programs(vec![A]), || {
                let plain = test_hand(&[], || overhaul_key_for(A)).expect("armed");
                let wrap = test_hand(&[SCALAR_WRAP], || overhaul_key_for(A)).expect("armed");
                assert_ne!(plain, wrap, "the transform is in the key");
                assert_eq!(plain, key_of(A, crate::overhaul_code(), &[]).unwrap(), "no hand transform: the key as before");
                assert_eq!(test_hand(&[SCALAR_WRAP], || overhaul_key_for(B)), None, "not armed: no key, no transform");
                // feed says what the translation takes.
                test_hand(&[SCALAR_WRAP], || {
                    let _h = crate::emit::by_hash::enter_hash(A);
                    feed(A, &mut crate::emit::by_hash::Feed::for_tests());
                    assert!(takes(SCALAR_WRAP));
                    {
                        let _b = crate::emit::by_hash::enter_hash(B);
                        feed(B, &mut crate::emit::by_hash::Feed::for_tests());
                        assert!(!takes(SCALAR_WRAP), "B's key: not armed");
                    }
                    // No key made for A on this thread since (the last was B's): no cache holds
                    // the result, so the live state decides.
                    assert!(takes(SCALAR_WRAP));
                });
                // A key made without it wins over the switch turned on after.
                {
                    let _h = crate::emit::by_hash::enter_hash(A);
                    test_hand(&[], || feed(A, &mut crate::emit::by_hash::Feed::for_tests()));
                    assert!(!test_hand(&[SCALAR_WRAP], || takes(SCALAR_WRAP)), "keyed without it");
                }
            })
        });
        // The pin of the default move takes the table's transforms alone.
        assert!(super::super::overhaul_pin::default_move_with(&[A], &[3; 32]).is_some());
        assert_eq!(
            test_hand(&[SCALAR_WRAP], || super::super::overhaul_pin::default_move_with(&[A], &[3; 32])),
            test_hand(&[], || super::super::overhaul_pin::default_move_with(&[A], &[3; 32])),
            "a hand transform is never a default"
        );
    }

    /// The transforms' black box: a run is counted, with its sites.
    #[test]
    fn a_transform_run_is_counted() {
        let (runs, sites) = transform_totals();
        told(&TransformNote { program: A, transform: SCALAR_WRAP, sites: 3, left: 0 });
        let (r, s) = transform_totals();
        assert!(r > runs && s >= sites + 3);
    }

    /// With the loop report on, the key and the translation agree: neither names nor takes the
    /// single-exit cap form; every other transform stays.
    #[test]
    fn the_loop_report_leaves_out_the_loop_caps() {
        assert_eq!(runnable(vec![SCALAR_WRAP, LOOP_CAPS], true), vec![SCALAR_WRAP]);
        assert_eq!(runnable(vec![SCALAR_WRAP, LOOP_CAPS], false), vec![SCALAR_WRAP, LOOP_CAPS]);
        assert_eq!(runnable(vec![], true), Vec::<&str>::new());
    }

    /// Round 2 item 6b (2026-12-29): the copy fold has its own hand switch, off unless set, and a
    /// key names it only beside the list fold it extends (alone it would re-key for nothing).
    #[test]
    fn the_copy_fold_runs_beside_the_list_fold_alone() {
        assert!(HAND.iter().any(|(n, s)| *n == LIST_COPY && *s == "CMAC_AMD_XR2_LIST_FOLD"));
        assert!(TRANSFORMS.iter().all(|(_, t)| !t.contains(&LIST_COPY)), "in no default row");
        assert_eq!(runnable(vec![LIST_COPY], false), Vec::<&str>::new());
        assert_eq!(runnable(vec![SHARED_BOUNDS, LIST_COPY], true), vec![SHARED_BOUNDS]);
        assert_eq!(runnable(vec![LIST_FOLD, LIST_COPY], false), vec![LIST_FOLD, LIST_COPY]);
        super::super::test_host(true, || {
            assert!(test_hand(&[], hand_on).is_empty(), "off unless set");
            test_setting(Setting::Programs(vec![P_17AF, A]), || {
                // 17af's row holds the fold: the copy fold joins it; A has no row: nothing.
                assert_eq!(test_hand(&[LIST_COPY], || transforms_now(P_17AF)), [SHARED_BOUNDS, LIST_FOLD, LIST_COPY]);
                assert_eq!(test_hand(&[LIST_COPY], || transforms_now(A)), Vec::<&str>::new());
                assert_ne!(test_hand(&[LIST_COPY], || overhaul_key_for(P_17AF)), test_hand(&[], || overhaul_key_for(P_17AF)));
                assert_eq!(test_hand(&[LIST_COPY], || overhaul_key_for(A)), test_hand(&[], || overhaul_key_for(A)));
                assert_eq!(test_hand(&[LIST_FOLD, LIST_COPY], || transforms_now(A)), [LIST_FOLD, LIST_COPY]);
            });
        });
        super::super::test_host(false, || assert!(test_hand(&[LIST_COPY], hand_on).is_empty(), "never off AMD"));
    }

    /// C11 (2026-12-27): the default rows are exactly the programs that won their flights (dk-1 on
    /// 17af, 15c3 and 4cde, never 1cd9; loop caps on 15c3 alone, never 17af, 1cd9 or 982f). Since
    /// 2026-12-28 the phase 3 bundle's eleven programs, each with shared bounds and the list fold
    /// (the bundle's two hand switches), 15c3 its loop caps too; still never 1cd9 or 982f.
    #[test]
    fn the_default_rows_are_the_c11_winners_and_the_phase3_bundle() {
        const C1CD9: u64 = 0x1cd9_bc63_4417_a981;
        const C982F: u64 = 0x982f_3ccc_d5c0_4294;
        let bundle: Vec<u64> = "15c34c906ac8b908,17af15c4015cb4b6,4cde906781d9b043,940c2635dc1312f4,46539424133f9b74,ccb2ef0f61223a15,2dc364df5d3278b8,f0c91b4d2578f5bf,64ea0f3428db6a24,b58eb3ca6ee46427,f22a76fcb967ee59"
            .split(',')
            .map(|h| u64::from_str_radix(h, 16).unwrap())
            .collect();
        let (Setting::Programs(parsed), _) = parse(Some(&bundle.iter().map(|h| format!("{h:016x}")).collect::<Vec<_>>().join(","))) else {
            panic!("the bundle's list")
        };
        let mut sorted = parsed.clone();
        sorted.sort_unstable();
        assert_eq!(DEFAULT_ARMED, &sorted[..], "the bundle's CMAC_AMD_OVERHAUL list");
        assert_eq!(DEFAULT_ARMED.len(), 11);
        assert_eq!(transforms_for(P_15C3), &[SHARED_BOUNDS, LOOP_CAPS, LIST_FOLD]);
        for &p in DEFAULT_ARMED.iter().filter(|&&p| p != P_15C3) {
            assert_eq!(transforms_for(p), &[SHARED_BOUNDS, LIST_FOLD], "{p:016x}");
        }
        // Each row is what the bundle's hand switches gave its key: the C11 row, then HAND's order.
        for &p in DEFAULT_ARMED {
            let c11: &[&str] = if p == P_15C3 {
                &[SHARED_BOUNDS, LOOP_CAPS]
            } else if [P_17AF, P_4CDE].contains(&p) {
                &[SHARED_BOUNDS]
            } else {
                &[]
            };
            assert_eq!(transforms_with(c11, &[SHARED_BOUNDS, LIST_FOLD]), transforms_for(p), "{p:016x}");
        }
        for p in [C1CD9, C982F, A, B] {
            assert!(transforms_for(p).is_empty() && !DEFAULT_ARMED.contains(&p), "{p:016x}");
        }
    }

    /// 2026-12-28 (phase 3 bundle): unset on an RDNA 3 card, each default program's transforms and
    /// key are those the bundle's explicit settings make (`CMAC_AMD_OVERHAUL` naming the eleven,
    /// `CMAC_AMD_SHARED_BOUNDS=1`, `CMAC_AMD_XR1_LIST_FOLD=1`).
    #[test]
    fn unset_on_rdna3_the_keys_are_the_explicit_bundles() {
        super::super::test_host(true, || {
            super::super::test_rdna3(true, || {
                test_hand_off(&[], || {
                    for &p in DEFAULT_ARMED {
                        let unset = test_setting(Setting::Unset, || test_hand(&[], || (transforms_now(p), overhaul_key_for(p))));
                        let explicit = test_setting(Setting::Programs(DEFAULT_ARMED.to_vec()), || {
                            test_hand(&[SHARED_BOUNDS, LIST_FOLD], || (transforms_now(p), overhaul_key_for(p)))
                        });
                        assert!(unset.1.is_some(), "{p:016x}: armed");
                        assert_eq!(unset, explicit, "{p:016x}");
                    }
                })
            })
        });
    }

    /// The default rows on each host, unset: on an AMD RDNA 3 card the three programs are keyed
    /// with their rows and take them; on NVIDIA (and another AMD generation) nothing is armed, so no
    /// key moves and nothing is taken, the rows notwithstanding.
    #[test]
    fn unset_the_rows_run_on_rdna3_and_nothing_moves_on_nvidia() {
        for (amd, rdna3) in [(false, false), (false, true), (true, false), (true, true)] {
            super::super::test_host(amd, || {
                super::super::test_rdna3(rdna3, || {
                    test_setting(Setting::Unset, || {
                        test_hand(&[], || {
                            test_hand_off(&[], || {
                                let on = amd && rdna3;
                                for &p in DEFAULT_ARMED {
                                    let key = overhaul_key_for(p);
                                    assert_eq!(key.is_some(), on, "amd {amd} rdna3 {rdna3} {p:016x}");
                                    if on {
                                        assert_eq!(key, key_of(p, crate::overhaul_code(), transforms_for(p)), "{p:016x}: its row");
                                    }
                                    let _h = crate::emit::by_hash::enter_hash(p);
                                    feed(p, &mut crate::emit::by_hash::Feed::for_tests());
                                    for t in [SHARED_BOUNDS, LOOP_CAPS, SCALAR_WRAP] {
                                        assert_eq!(takes(t), on && transforms_for(p).contains(&t), "amd {amd} rdna3 {rdna3} {p:016x} {t}");
                                    }
                                }
                            })
                        })
                    })
                })
            });
        }
    }

    /// The off words: `CMAC_AMD_SHARED_BOUNDS=0` takes dk-1 out of every row, `CMAC_AMD_LOOP_CAPS=0`
    /// loop caps; both off leave the armed programs with no transform (the all-off flight). An on
    /// word keeps the hand rule: every armed program takes it, 1cd9 too when named.
    #[test]
    fn the_off_words_take_a_default_out_and_an_on_word_is_the_hand_rule() {
        const C1CD9: u64 = 0x1cd9_bc63_4417_a981;
        assert_eq!(table_without(&[SHARED_BOUNDS, LOOP_CAPS], &[LOOP_CAPS]), [SHARED_BOUNDS]);
        super::super::test_host(true, || {
            super::super::test_rdna3(true, || {
                test_hand(&[], || {
                    test_setting(Setting::Unset, || {
                        let now = |off: &[&'static str], p| test_hand_off(off, || transforms_now(p));
                        // (2026-12-28: the phase 3 bundle's list fold in every row, last)
                        assert_eq!(now(&[], P_15C3), [SHARED_BOUNDS, LOOP_CAPS, LIST_FOLD]);
                        assert_eq!(now(&[SHARED_BOUNDS], P_15C3), [LOOP_CAPS, LIST_FOLD]);
                        assert_eq!(now(&[LOOP_CAPS], P_15C3), [SHARED_BOUNDS, LIST_FOLD]);
                        assert_eq!(now(&[LIST_FOLD], P_15C3), [SHARED_BOUNDS, LOOP_CAPS]);
                        assert_eq!(now(&[SHARED_BOUNDS, LOOP_CAPS, LIST_FOLD], P_15C3), Vec::<&str>::new());
                        assert_eq!(now(&[SHARED_BOUNDS], P_17AF), [LIST_FOLD]);
                        assert_eq!(now(&[LOOP_CAPS], P_17AF), [SHARED_BOUNDS, LIST_FOLD]);
                        assert_eq!(now(&[SHARED_BOUNDS, LIST_FOLD], P_17AF), Vec::<&str>::new());
                        // Each off word is its own key (an off flight compiles its own form).
                        let key = |off: &[&'static str]| test_hand_off(off, || overhaul_key_for(P_15C3)).unwrap();
                        let all = [
                            key(&[]),
                            key(&[SHARED_BOUNDS]),
                            key(&[LOOP_CAPS]),
                            key(&[LIST_FOLD]),
                            key(&[SHARED_BOUNDS, LOOP_CAPS, LIST_FOLD]),
                        ];
                        for i in 0..all.len() {
                            for j in i + 1..all.len() {
                                assert_ne!(all[i], all[j], "{i} {j}");
                            }
                        }
                    });
                });
                // An on word: the hand rule, in every armed program (17af and 1cd9 too).
                test_hand_off(&[], || {
                    test_setting(Setting::Programs(vec![P_17AF, C1CD9]), || {
                        assert_eq!(test_hand(&[LOOP_CAPS], || transforms_now(P_17AF)), [SHARED_BOUNDS, LIST_FOLD, LOOP_CAPS]);
                        assert_eq!(test_hand(&[SHARED_BOUNDS], || transforms_now(C1CD9)), [SHARED_BOUNDS]);
                        assert_eq!(test_hand(&[], || transforms_now(C1CD9)), Vec::<&str>::new(), "1cd9: no row");
                    })
                });
            })
        });
    }

    // ---- round 2 item 2 (2026-12-29): `CMAC_AMD_XR2_SCALAR` ----

    const C1CD9: u64 = 0x1cd9_bc63_4417_a981;

    /// The value: off words, `all`, an on word (the gated list), a list with forms; a word it
    /// cannot read turns it off whole.
    #[test]
    fn the_xr2_scalar_value_reads_all_a_list_and_forms() {
        for off in [None, Some(""), Some("0"), Some("off"), Some("no")] {
            assert_eq!(parse_xr2_scalar(off), Xr2Scalar::Off, "{off:?}");
        }
        assert_eq!(parse_xr2_scalar(Some("ALL")), Xr2Scalar::All);
        assert_eq!(
            parse_xr2_scalar(Some("59b1ba494f18c894=sb, 0x39F0E9AEB156A61C;1cd9bc634417a981=lf")),
            Xr2Scalar::Programs(vec![(C1CD9, XR2_LF), (A, XR2_LF | XR2_SB), (B, XR2_SB)])
        );
        assert_eq!(parse_xr2_scalar(Some("39f0e9aeb156a61c=sb+lf,39f0e9aeb156a61c=lf")), Xr2Scalar::Programs(vec![(A, 3)]), "first stands");
        for bad in ["39f0", "39f0e9aeb156a61c=gs", "39f0e9aeb156a61c,nope", "0000000000000000"] {
            assert_eq!(parse_xr2_scalar(Some(bad)), Xr2Scalar::Off, "{bad}");
        }
        // An on word alone: the gated list, every one of them past the default list.
        let on = parse_xr2_scalar(Some("1"));
        assert_eq!(on, parse_xr2_scalar(Some(XR2_SCALAR_LIST)));
        if let Xr2Scalar::Programs(list) = &on {
            assert!(list.iter().all(|p| !DEFAULT_ARMED.contains(&p.0) && transforms_for(p.0).is_empty()), "{list:x?}");
        }
        // G5 (2026-12-29): the shared bounds raise these five programs' SGPRs, so the on word
        // gives them the list fold alone; `lf+sb` for them is the user's exception to grant.
        for h in [0x271a_87c5_4ac6_48a5, 0x43e2_4028_d4a1_faef, 0x48e7_4d16_cbfa_45e3, 0x59b1_ba49_4f18_c894, 0xa9a0_b814_cd93_8ec0] {
            assert_eq!(on.form(h), Some(XR2_LF), "{h:016x}");
        }
        assert_eq!(on.form(C1CD9), Some(XR2_LF | XR2_SB), "1cd9: SGPRs not higher in any form with both");
        assert_eq!(xr2_row(Some(XR2_LF | XR2_SB)), SB_LF);
        assert_eq!(xr2_row(Some(XR2_LF)), [LIST_FOLD]);
        assert_eq!(xr2_row(Some(XR2_SB)), [SHARED_BOUNDS]);
        assert!(xr2_row(None).is_empty());
        assert_eq!(Xr2Scalar::All.form(0), None, "outside a translation");
        assert!(Xr2Scalar::All.any_list_fold() && !Xr2Scalar::Off.any_list_fold());
        assert!(!Xr2Scalar::Programs(vec![(A, XR2_SB)]).any_list_fold());
    }

    /// The programs it names are armed and keyed with their row on an AMD host alone; a program
    /// with a default row keeps it where the setting arms it; off, nothing moves; never on NVIDIA.
    #[test]
    fn xr2_scalar_arms_its_programs_on_an_amd_host_alone() {
        let x = Xr2Scalar::Programs(vec![(P_17AF, XR2_LF), (C1CD9, XR2_LF), (A, XR2_LF | XR2_SB)]); // sorted, as parsed
        test_hand(&[], || {
            test_hand_off(&[], || {
                for (amd, rdna3) in [(false, false), (false, true), (true, false), (true, true)] {
                    super::super::test_host(amd, || {
                        super::super::test_rdna3(rdna3, || {
                            test_setting(Setting::Unset, || {
                                let off = (overhaul_key_for(C1CD9), overhaul_key_for(A), overhaul_key_for(P_17AF), overhaul_key_for(B));
                                test_xr2(x.clone(), || {
                                    assert_eq!(listed(C1CD9), amd, "amd {amd}");
                                    assert_eq!(overhaul_key_for(B), off.3, "not named: as before");
                                    if !amd {
                                        assert_eq!((overhaul_key_for(C1CD9), overhaul_key_for(A), overhaul_key_for(P_17AF)), (None, None, None));
                                        assert!(armed_now().is_empty());
                                        return;
                                    }
                                    assert_eq!(transforms_now(C1CD9), [LIST_FOLD]);
                                    assert_eq!(transforms_now(A), SB_LF);
                                    assert_eq!(overhaul_key_for(A), key_of(A, crate::overhaul_code(), SB_LF));
                                    assert_eq!(off.0, None, "1cd9 was not armed before");
                                    // 17af: its default row where the setting arms it (RDNA 3), the
                                    // named form where it does not.
                                    let want: &[&str] = if rdna3 { transforms_for(P_17AF) } else { &[LIST_FOLD] };
                                    assert_eq!(transforms_now(P_17AF), want, "rdna3 {rdna3}");
                                    if rdna3 {
                                        assert_eq!(overhaul_key_for(P_17AF), off.2, "the default row's key, unmoved");
                                    }
                                    let armed = armed_now();
                                    assert!([C1CD9, A, P_17AF].iter().all(|p| armed.contains(p)));
                                    assert_eq!(armed.len(), if rdna3 { DEFAULT_ARMED.len() + 2 } else { 3 }, "no repeats");
                                    // The off words still take a transform out.
                                    assert_eq!(test_hand_off(&[LIST_FOLD], || transforms_now(A)), [SHARED_BOUNDS]);
                                    // The translation takes what its key named.
                                    let _h = crate::emit::by_hash::enter_hash(C1CD9);
                                    feed(C1CD9, &mut crate::emit::by_hash::Feed::for_tests());
                                    assert!(takes(LIST_FOLD) && !takes(SHARED_BOUNDS));
                                });
                                // `all`: every program, both transforms, a row kept where armed by the setting.
                                test_xr2(Xr2Scalar::All, || {
                                    assert_eq!(overhaul_key_for(B).is_some(), amd);
                                    if amd {
                                        assert_eq!(transforms_now(B), SB_LF);
                                        let p15: &[&str] = if rdna3 { transforms_for(P_15C3) } else { SB_LF };
                                        assert_eq!(transforms_now(P_15C3), p15, "15c3's loop caps only where its row runs");
                                    }
                                });
                                // Off: every key as it was.
                                test_xr2(Xr2Scalar::Off, || {
                                    assert_eq!((overhaul_key_for(C1CD9), overhaul_key_for(A), overhaul_key_for(P_17AF), overhaul_key_for(B)), off);
                                });
                            })
                        })
                    });
                }
            })
        });
    }
}
