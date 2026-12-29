//! 2026-12-27 (the next plan's scale-2, `research/next-plan/PLAN.md` 4a). The translator overhaul's
//! harness (`emit::amd_speed::overhaul`, `CMAC_AMD_OVERHAUL`) moves no key but an armed program's:
//!
//! - every line of the overhaul in a keyed source lies in a new-work region tagged `overhaul`;
//!   taking those regions out leaves every stock code and text as it is (`code_of`, the text
//!   without siblings, the sibling code), and the tag is no part's, so no part's digest takes them;
//! - the overhaul's file is in `amd_speed_sources` (no key), not in the keyed lists;
//! - in a process of its own with no `CMAC_` switch, on an NVIDIA host and on AMD hosts of every
//!   generation, nothing is armed but the default list on an RDNA 3 card (C11, 2026-12-27), and no
//!   other program has an overhaul key; with the player's programs
//!   (`CMAC_CORPUS_DXBC_DIR`) their rules digests are those with the overhaul's hook absent;
//! - with `CMAC_AMD_OVERHAUL` naming a program: on an NVIDIA host still nothing; on an AMD host
//!   that program alone.
//!
//! `key_baseline.rs`, `nv_new_work_stock.rs` and `amd_tune_stock.rs` pin the rest and are not
//! taken again for it. Here, not in `src/`: `lib.rs` is among the sources.

use cmac_shader::emit;
use cmac_shader::emit::amd_speed::overhaul;
use std::path::Path;

const SIBLING_BEGIN: &str = "// cmac-key:sibling-begin";
const SIBLING_END: &str = "// cmac-key:sibling-end";
const OVERHAUL_BEGIN: &str = "// cmac-key:new-work-begin overhaul";
const NEW_END: &str = "// cmac-key:new-work-end";

/// The programs of `nv_new_work_stock.rs` and `amd_tune_stock.rs`.
const PROGRAMS: [u64; 14] = [
    0xfd83_93c7_f4e0_e3da,
    0x0494_59e0_c78e_0d50,
    0x1127_6d0c_8bbe_180a,
    0x03e3_e267_83a5_799b,
    0xf0c9_1b4d_2578_f5bf,
    0x4031_c6c0_5fa7_ec48,
    0x1aa2_47ed_3653_b616,
    0x7188_3e40_620a_567a,
    0x3499_2f2b_65a7_89a5,
    0x6338_1c32_50b2_87fa,
    0xff6f_df23_ce0b_9048,
    0x0a5e_cfee_6b79_e13b,
    0xbc76_c37f_9fa3_672b,
    0x12b0_005a_30bc_18a9,
];

/// A program the armed runs name (39f0, the big ray program).
const ARMED: u64 = 0x39f0_e9ae_b156_a61c;

const CHILD: &str = "CMAC_OVERHAUL_STOCK_TEST_RUN";

fn without_overhaul(source: &str) -> String {
    let mut inside = false;
    let mut text = String::new();
    for line in source.split_inclusive('\n') {
        inside |= line.trim() == OVERHAUL_BEGIN;
        if !inside {
            text.push_str(line);
        }
        inside &= line.trim() != NEW_END;
    }
    text
}

fn without_siblings(source: &str) -> String {
    let mut inside = false;
    let mut text = String::new();
    for line in source.split_inclusive('\n') {
        inside |= line.trim() == SIBLING_BEGIN;
        if !inside {
            text.push_str(line);
        }
        inside &= line.trim() != SIBLING_END;
    }
    text
}

fn src(name: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(name)).unwrap()
}

fn lf(s: &str) -> String {
    s.replace("\r\n", "\n")
}

/// The overhaul's lines are `overhaul` regions, in no stock code or text and no part's digest.
#[test]
fn the_overhauls_lines_are_in_no_stock_code_or_text() {
    // (by_hash.rs: the feed's hook in the rules digest, 2026-12-27)
    for (name, regions) in [("emit/by_hash.rs", 1)] {
        let text = src(name);
        assert_eq!(text.lines().filter(|l| l.trim() == OVERHAUL_BEGIN).count(), regions, "{name}: its overhaul regions");
        let stripped = without_overhaul(&text);
        assert_eq!(cmac_shader::code_of(&text), cmac_shader::code_of(&stripped), "{name}");
        assert_eq!(without_siblings(&text), without_siblings(&stripped), "{name}");
    }
    let cache = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../cmac-gpu/src/shader_cache.rs")).unwrap();
    let keyed = cmac_shader::sources().iter().chain(cmac_shader::scoped_sources()).copied().chain([cache.as_str()]);
    for (i, source) in keyed.enumerate() {
        let stripped = without_overhaul(source);
        assert_eq!(cmac_shader::code_of(source), cmac_shader::code_of(&stripped), "source {i}");
        assert_eq!(cmac_shader::baseline_code_of(source), cmac_shader::baseline_code_of(&stripped), "source {i}");
        assert_eq!(without_siblings(source), without_siblings(&stripped), "source {i}");
    }
    // The tag is no part's.
    assert_eq!(cmac_shader::NEW_WORK_OVERHAUL, OVERHAUL_BEGIN.rsplit(' ').next().unwrap());
    for part in cmac_shader::NewWorkPart::ALL {
        assert_ne!(part.tag(), cmac_shader::NEW_WORK_OVERHAUL, "{part:?}");
    }
    // The overhaul's own file: in no key's list.
    let me = lf(&src("emit/amd_speed/overhaul.rs"));
    let is_me = |s: &&str| lf(s) == me;
    assert!(cmac_shader::amd_speed_sources().iter().any(is_me));
    assert!(!cmac_shader::sources().iter().any(is_me));
    assert!(!cmac_shader::scoped_sources().iter().any(is_me));
    assert!(!cmac_shader::new_work_sources().iter().any(is_me));
    assert!(!cmac_shader::amd_sources().iter().any(is_me));
}

/// Pure: nothing armed off AMD or with an off word; by default the default list (C11, 2026-12-27:
/// 15c3, 17af, 4cde; since 2026-12-28 the phase 3 bundle's eleven) on an RDNA 3 card alone; by hand
/// on any AMD generation.
#[test]
fn nothing_is_armed_by_default_on_any_card() {
    use overhaul::Setting;
    // (2026-12-28: the phase 3 bundle's eleven programs, made the AMD default after the user's picture look)
    assert_eq!(overhaul::DEFAULT_ARMED.len(), 11);
    assert!(overhaul::DEFAULT_ARMED.is_sorted());
    for c11 in [0x15c3_4c90_6ac8_b908, 0x17af_15c4_015c_b4b6, 0x4cde_9067_81d9_b043] {
        assert!(overhaul::DEFAULT_ARMED.contains(&c11), "{c11:016x}: C11's winners stay");
    }
    assert!(!overhaul::DEFAULT_ARMED.contains(&ARMED));
    for amd in [false, true] {
        for rdna3 in [false, true] {
            let want: &[u64] = if amd && rdna3 { overhaul::DEFAULT_ARMED } else { &[] };
            assert_eq!(overhaul::armed_list(&Setting::Unset, amd, rdna3), want, "amd {amd}, rdna3 {rdna3}");
            assert!(!overhaul::armed_for(&Setting::Programs(vec![ARMED]), false, rdna3, ARMED));
        }
    }
    for hash in PROGRAMS.into_iter().chain([ARMED]) {
        assert_eq!(overhaul::key_for(false, hash), None);
    }
}

/// In a process of its own for each run: the host is said once, the switch read once.
#[test]
fn no_key_moves_unless_a_program_is_armed_on_an_amd_host() {
    if let Ok(run) = std::env::var(CHILD) {
        return run_as(&run);
    }
    for run in ["nvidia", "amd", "amd-rdna3", "nvidia-armed", "amd-armed"] {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy();
            if name.starts_with("CMAC_") && name != "CMAC_CORPUS_DXBC_DIR" {
                child.env_remove(&*name);
            }
        }
        if run.ends_with("-armed") {
            child.env(overhaul::SWITCH, format!("{ARMED:016x}"));
        }
        let test = "no_key_moves_unless_a_program_is_armed_on_an_amd_host";
        let out = child.env(CHILD, run).args(["--exact", test, "--nocapture"]).output().unwrap();
        assert!(out.status.success(), "{run}: {}", String::from_utf8_lossy(&out.stderr));
    }
}

fn run_as(run: &str) {
    let amd = run.starts_with("amd");
    if amd {
        emit::set_host_amd(true);
        emit::set_host_max_wave(64);
        emit::amd_speed::set_host_rdna3(run == "amd-rdna3");
    } else {
        emit::set_host_nvidia(true);
        emit::set_host_max_wave(32);
    }
    let armed = run == "amd-armed";
    if !amd {
        assert_eq!(emit::amd_code_key(), None, "an NVIDIA card's global key");
    }
    let by_default: &[u64] = if run == "amd-rdna3" { overhaul::DEFAULT_ARMED } else { &[] };
    // (2026-12-29, waste hunt defaults on for amd: on an RDNA 3 card `CMAC_AMD_XR2_SCALAR`'s gated
    // list is armed past the default list by default too.)
    let mut want = if armed { vec![ARMED] } else { by_default.to_vec() };
    if run == "amd-rdna3"
        && let overhaul::Xr2Scalar::Programs(list) = overhaul::parse_xr2_scalar(Some("1"))
    {
        want.extend(list.iter().map(|p| p.0).filter(|h| !by_default.contains(h)));
    }
    assert_eq!(overhaul::armed_now(), want, "{run}");
    // (the default list's programs: keyed on an RDNA 3 card alone, never on NVIDIA)
    for &hash in overhaul::DEFAULT_ARMED {
        assert_eq!(overhaul::overhaul_key_for(hash).is_some(), by_default.contains(&hash), "{run} {hash:016x}");
    }
    // (2026-12-28: f0c9 joined the default list with the phase 3 bundle; the list is checked above)
    for hash in PROGRAMS.into_iter().filter(|h| !by_default.contains(h)) {
        assert_eq!(overhaul::overhaul_key_for(hash), None, "{run} {hash:016x}");
    }
    assert_eq!(overhaul::overhaul_key_for(ARMED).is_some(), armed, "{run}: the named program");
    assert_eq!(overhaul::overhaul_key_for(ARMED), overhaul::key_for(armed, ARMED), "{run}");
    let Some(dir) = std::env::var_os("CMAC_CORPUS_DXBC_DIR") else { return };
    // (2026-12-28: f0c9 joined the default list with the phase 3 bundle; the list is checked above)
    for hash in PROGRAMS.into_iter().filter(|h| !by_default.contains(h)) {
        let Ok(bytes) = std::fs::read(Path::new(&dir).join(format!("{hash:016x}.dxbc"))) else { continue };
        // A program not armed: its rules digest is made with the hook feeding nothing.
        let _ = emit::rules_for(&bytes);
        assert_eq!(overhaul::keyed(), 0, "{run} {hash:016x}: no key made with the overhaul");
    }
    if let Ok(bytes) = std::fs::read(Path::new(&dir).join(format!("{ARMED:016x}.dxbc"))) {
        let before = overhaul::keyed();
        let _ = emit::rules_for(&bytes);
        assert_eq!(overhaul::keyed() > before, armed, "{run}: only the armed program is keyed with it");
    }
}

/// The next plan's lows-8 (2026-12-27): `overhaul_stock/release.in` pins what moves the AMD default
/// keys, one line per release; its last line is today's default move, releases ascend (each once),
/// the first shipped line stays as it is, and a move (not `none`) is pinned under a release not
/// below the repository's version (the last shipped one until the bump; when this tree has the
/// launcher's `Cargo.toml` above it), so a new move gets a new line ([`pin_fault`]).
#[test]
fn the_amd_default_keys_move_once_per_release() {
    let pin = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/overhaul_stock/release.in")).unwrap();
    let rows: Vec<(String, String)> = pin
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let mut w = l.split_whitespace();
            (w.next().unwrap().to_owned(), w.next().expect("a release and its move").to_owned())
        })
        .collect();
    let now = emit::amd_speed::overhaul_pin::default_move().map_or_else(|| "none".to_owned(), |d| d.iter().map(|b| format!("{b:02x}")).collect());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../Cargo.toml");
    let shipped = std::fs::read_to_string(root)
        .ok()
        .and_then(|text| text.lines().find_map(|l| l.trim().strip_prefix("version = \"").and_then(|r| r.strip_suffix('"')).map(str::to_owned)));
    assert_eq!(pin_fault(&rows, &now, shipped.as_deref()), None, "release.in: now {now}");
}

/// The release the pin started at (shipped with nothing armed by default): its line stays as it is.
const FIRST_PIN: (&str, &str) = ("2.2.4", "none");

/// What is wrong with `release.in`'s rows.
#[derive(Debug, PartialEq, Eq)]
enum PinFault {
    /// No release line.
    Empty,
    /// A release that is not `major.minor.patch`.
    Unread,
    /// The first line is not [`FIRST_PIN`] (a shipped release's line was edited).
    FirstEdited,
    /// A release not above every line before it (each release once, in order).
    NotAscending,
    /// The default move is not the last line's: ship this release's rungs together and pin the move
    /// once, under the release being made.
    Moved,
    /// A move pinned under a release below the repository's version (one already shipped).
    UnderShipped,
}

fn release_of(s: &str) -> Option<[u32; 3]> {
    let mut w = s.split('.').map(|p| p.parse::<u32>().ok());
    let v = [w.next()??, w.next()??, w.next()??];
    w.next().is_none().then_some(v)
}

/// Checks `rows` (release, move) against the move today (`now`) and the repository's version
/// (`version`, `None` outside the launcher's tree; it is the last shipped release until the bump,
/// so a move may sit under it or the next one). Pure.
fn pin_fault(rows: &[(String, String)], now: &str, version: Option<&str>) -> Option<PinFault> {
    let Some(last) = rows.last() else { return Some(PinFault::Empty) };
    let releases: Option<Vec<[u32; 3]>> = rows.iter().map(|r| release_of(&r.0)).collect();
    let Some(releases) = releases else { return Some(PinFault::Unread) };
    if (rows[0].0.as_str(), rows[0].1.as_str()) != FIRST_PIN {
        return Some(PinFault::FirstEdited);
    }
    if releases.windows(2).any(|w| w[0] >= w[1]) {
        return Some(PinFault::NotAscending);
    }
    if last.1 != now {
        return Some(PinFault::Moved);
    }
    if last.1 != "none"
        && let Some(v) = version.and_then(release_of)
        && releases[releases.len() - 1] < v
    {
        return Some(PinFault::UnderShipped);
    }
    None
}

#[test]
fn release_pin_faults() {
    let rows = |r: &[(&str, &str)]| r.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect::<Vec<_>>();
    let today = rows(&[("2.2.4", "none")]);
    assert_eq!(pin_fault(&today, "none", Some("2.2.4")), None);
    assert_eq!(pin_fault(&[], "none", None), Some(PinFault::Empty));
    // A move made before the bump: pinned under the next release, not the shipped one.
    let next = rows(&[("2.2.4", "none"), ("2.2.5", "ab")]);
    assert_eq!(pin_fault(&next, "ab", Some("2.2.4")), None, "before the version bump");
    assert_eq!(pin_fault(&next, "ab", Some("2.2.5")), None, "after the version bump");
    assert_eq!(pin_fault(&next, "ab", Some("2.2.6")), Some(PinFault::UnderShipped));
    assert_eq!(pin_fault(&rows(&[("2.2.4", "ab")]), "ab", Some("2.2.4")), Some(PinFault::FirstEdited), "the shipped line rewritten");
    assert_eq!(pin_fault(&next, "cd", Some("2.2.4")), Some(PinFault::Moved));
    assert_eq!(pin_fault(&today, "ab", Some("2.2.4")), Some(PinFault::Moved));
    assert_eq!(pin_fault(&rows(&[("2.2.4", "none"), ("2.2.4", "ab")]), "ab", None), Some(PinFault::NotAscending));
    assert_eq!(pin_fault(&rows(&[("2.2.4", "none"), ("2.2.10", "ab"), ("2.2.9", "cd")]), "cd", None), Some(PinFault::NotAscending));
    assert_eq!(pin_fault(&rows(&[("2.2.4", "none"), ("2.2", "ab")]), "ab", None), Some(PinFault::Unread));
}
