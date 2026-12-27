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
//! [`OverhaulNote`]), which logs "translator overhaul: ..." and keeps the meta `amd.overhaul`
//! (no event code of its own in this round).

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
/// A value with no program hash and an unread word arms nothing.
pub fn parse(value: Option<&str>) -> (Setting, Vec<String>) {
    let Some(value) = value else { return (Setting::Unset, Vec::new()) };
    if !super::value_on(Some(value)) {
        return (Setting::Off, Vec::new());
    }
    let words: Vec<&str> = value.split([',', ';', ' ', '\t']).filter(|w| !w.is_empty()).collect();
    let programs: Vec<u64> = words.iter().filter_map(|w| hash_of(w)).collect();
    let unread: Vec<String> = words.iter().filter(|w| hash_of(w).is_none()).map(|w| (*w).to_owned()).collect();
    match (programs.is_empty(), unread.as_slice()) {
        (false, _) => (Setting::Programs(programs), unread),
        (true, [one]) if ON_WORDS.contains(&one.to_ascii_lowercase().as_str()) => (Setting::Default, Vec::new()),
        (true, _) => (Setting::Off, unread),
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
    READ.get_or_init(|| parse(std::env::var(SWITCH).ok().as_deref()))
}

/// Whether `hash` is armed in this process: the setting, the host's maker and generation.
pub fn armed(hash: u64) -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_SETTING.with_borrow(|s| s.as_ref().map(|s| armed_for(s, super::host_amd(), super::host_rdna3(), hash))) {
        return on;
    }
    armed_for(&setting().0, super::host_amd(), super::host_rdna3(), hash)
}

/// The programs armed in this process (for the host's log line).
pub fn armed_now() -> Vec<u64> {
    armed_list(&setting().0, super::host_amd(), super::host_rdna3()).to_vec()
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

/// The next plan's lows-8 (2026-12-27, PLAN.md 4a): one cache-key move per release. What moves
/// the AMD keys a player's card takes by default: the default list ([`DEFAULT_ARMED`]), each
/// listed program's transforms and the overhaul's code; `None` while nothing is armed by default
/// (no default key moves). `tests/overhaul_stock/release.in` pins it once per release: every
/// rung that ships in a release lands before the pin, so the release moves the keys once.
pub fn default_move() -> Option<[u8; 32]> {
    default_move_with(DEFAULT_ARMED, crate::overhaul_code())
}

/// [`default_move`] with `armed` as the default list and `code` as the overhaul's code (pure).
pub fn default_move_with(armed: &[u64], code: &[u8; 32]) -> Option<[u8; 32]> {
    if armed.is_empty() {
        return None;
    }
    let mut sorted = armed.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut h = blake3::Hasher::new();
    h.update(b"cmac overhaul default move 1");
    for p in sorted {
        // (each program's own key: its transforms and the code)
        h.update(&key_with(true, p, code).expect("armed").to_vec());
    }
    Some(*h.finalize().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// lows-8: a program's key is its own (arming others with it, in one rung or two, moves it
    /// the same once); the default move is none with nothing armed and moves with the list and the
    /// code, not with the list's order.
    #[test]
    fn rungs_shipped_together_move_each_key_once() {
        let code = [7u8; 32];
        let (a, b, c) = (0x1cd9_bc63_4417_a981, 0x15c3_4c90_6ac8_b908, 0x39f0_e9ae_b156_a61c);
        let alone = key_with(true, a, &code);
        // The key of `a` does not depend on what else is armed (rung 1 alone, rungs 1-3 together).
        for _others in [&[b][..], &[b, c][..]] {
            assert_eq!(key_with(true, a, &code), alone);
        }
        assert_eq!(default_move_with(&[], &code), None, "nothing armed: no default key moves");
        assert_eq!(default_move(), None, "nothing is armed by default today");
        let one = default_move_with(&[a, b], &code).unwrap();
        assert_eq!(default_move_with(&[b, a, a], &code), Some(one), "order and repeats do not matter");
        assert_ne!(default_move_with(&[a, b, c], &code), Some(one), "a further rung is another move");
        assert_ne!(default_move_with(&[a, b], &[8u8; 32]), Some(one), "an edit to the code is another move");
    }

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

    #[test]
    fn the_key_moves_only_for_armed_programs_on_an_amd_host() {
        super::super::key_test::check(&key_case());
    }
}
