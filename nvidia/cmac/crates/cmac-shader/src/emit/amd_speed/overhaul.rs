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
//! - The transforms: none yet ([`TRANSFORMS`] is empty, [`DEFAULT_ARMED`] is empty). A later
//!   build adds its transform's name to a program's row here and its lowering hook in its own
//!   `overhaul` region (a file of its own goes in [`FILES`]); the name and that code then re-key
//!   the armed programs alone.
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
/// RDNA 3 card, or set to an on word on any AMD card. Empty: no program is armed by default.
pub const DEFAULT_ARMED: &[u64] = &[];

/// Each program's transforms, by name, in the order they run: empty until the N2/N3 builds.
pub const TRANSFORMS: &[(u64, &[&str])] = &[];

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
pub const FILES: &[&str] = &[include_str!("overhaul.rs")];

/// The overhaul's part of `hash`'s key with the program armed (`armed`) or not: its tag, the
/// overhaul's code ([`crate::overhaul_code`]: [`FILES`] and every `overhaul` region's hook in the
/// translator's sources), the program and its transforms; `None` when not armed.
pub fn key_for(armed: bool, hash: u64) -> Option<[u8; 32]> {
    key_with(armed, hash, crate::overhaul_code())
}

/// [`key_for`] with `code` as the overhaul's code (pure).
pub fn key_with(armed: bool, hash: u64, code: &[u8; 32]) -> Option<[u8; 32]> {
    if !armed {
        return None;
    }
    let mut h = blake3::Hasher::new();
    h.update(&TAG.to_le_bytes());
    h.update(code);
    h.update(&hash.to_le_bytes());
    let transforms = transforms_for(hash);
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
/// generation), whether or not it fell back since ([`fall_back`]).
pub fn listed(hash: u64) -> bool {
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

/// The programs armed in this process (for the host's log line).
pub fn armed_now() -> Vec<u64> {
    armed_list(&setting().0, super::host_amd(), super::host_rdna3()).to_vec()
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
    key_for(armed(hash), hash)
}

/// The rules digest of `hash` (`by_hash::rules_for`): the tag and [`overhaul_key_for`] for an
/// armed program; nothing (the digest as it was) for every other.
pub(in crate::emit) fn feed(hash: u64, f: &mut crate::emit::by_hash::Feed) -> bool {
    let Some(key) = overhaul_key_for(hash) else { return false };
    f.u64(TAG);
    f.bytes(&key);
    let first = KEYED_PROGRAMS.lock().map(|mut seen| if seen.contains(&hash) { false } else { seen.push(hash); true }).unwrap_or(false);
    let keyed = KEYED.fetch_add(1, Relaxed) + 1;
    if first {
        tell(&OverhaulNote { program: hash, transforms: transforms_for(hash).len(), keyed });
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
        // No program armed by default today, and no transform yet.
        assert!(DEFAULT_ARMED.is_empty() && TRANSFORMS.is_empty());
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
                    test_setting(Setting::Unset, || assert_eq!(overhaul_key_for(A), None, "unset: nothing armed today"));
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
        for s in [Setting::Unset, Setting::Off, Setting::Default] {
            // The default table is empty today: no rung 4 anywhere.
            assert_eq!(Rung::of(&s, true, true), Rung::None, "{s:?}");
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
}
