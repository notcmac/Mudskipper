//! Translator plan phase 3 (2026-12-28): `CMAC_AMD_HAND`, the generic AMD-only hand-shader route,
//! the p05-s3 39f0 route (`CMAC_AMD_39F0_HAND`, `shaders/amd-39f0/`) made general.
//!
//! **Sources.** `shaders/amd-hand/<16 hex>.<compute|pixel|vertex|mesh>.hlsl`, with optional
//! `.views` / `.interface` sidecars of the same name (the `shaders/replace/` formats, read by the
//! same code) and `.hlsli` includes beside them. `apps/cmac/build.rs` builds each for both heaps
//! into `target/shader-replace/amd-hand/` and its `heap-2097152/` (never into the folder itself,
//! never into the replacements' own set), copies the sidecars beside both builds, and takes dxc's
//! precise mark off their FMads as it does for 39f0.
//!
//! **Switch.** `CMAC_AMD_HAND`: unset or an off word (`0`, `off`, `false`, `no`, `none`): nothing,
//! the default. `all`: every build in the folder. Else 16-hex-digit program hashes apart by commas:
//! those. Any other word turns it off with a warning. Read only on an AMD card (vendor 0x1002); on
//! any other card it is not read, so the files, the folder's identity and every pipeline are as
//! before.
//!
//! **Taking.** `crate::shader_replace::take_amd_hand`, at the folder's reading: a program's build
//! is taken with its wide heap's (both or neither), in place of the folder's own replacement where
//! there is one (said in the log). Once taken, the program's replacement is handed out through the
//! ordinary path (`shader_replace::apply`), which still holds its bindings to the translation's
//! interface and refuses (with its log line) what the translation does not declare.
//!
//! **Black box.** Event 733 `amd.hand` per program asked for at the folder's reading (taken or
//! refused, with the reason in the log); event 734 `amd.hand.out` at a program's first hand-out;
//! the meta `amd.hand` with the summary line. The twin (`CMAC_AMD_HAND_TWIN`) is [`super::hand_twin`]
//! (event 735).
//!
//! **Also here** (2026-12-28): `CMAC_AMD_REPLACE_SKIP=<hash>[,...]`, the folder's own replacements of
//! the programs named left out on an AMD card (event 736 `amd.replace_skip`), [`replace_skip`].
//!
//! Cache: the hand builds move the folder's identity only when taken (`shader_replace::identity`,
//! `amd-hand-v1` and the names asked; `folder_identity` reads both `amd-hand` folders' bytes).

use std::sync::{Mutex, OnceLock};

use mudskipper_blackbox::payload::pack_u32x2;

/// The play switch.
pub const HAND: &str = "CMAC_AMD_HAND";
/// The twin switch ([`super::hand_twin`]).
pub const HAND_TWIN: &str = "CMAC_AMD_HAND_TWIN";
/// The builds' folder under the replacements' folder (and the sources' under `shaders/`).
pub const DIR: &str = "amd-hand";
/// Black-box code: a program asked for, at the folder's reading. aux = [`Why::code`]; p0 the
/// program's hash; p1 its stage ([`stage_code`]); p2 `pack_u32x2(taken, wide heap's build taken)`;
/// p3 `pack_u32x2(over the folder's own replacement, the first 4 bytes of the build's blake3)`.
pub const EV_HAND: u16 = 733;
/// Black-box code: a taken program's build first handed out. aux 1; p0 the hash; p1 the stage;
/// p2 programs handed out so far.
pub const EV_HAND_OUT: u16 = 734;
/// Black-box code: the twin ([`super::hand_twin`]).
pub const EV_HAND_TWIN: u16 = 735;

/// What `CMAC_AMD_HAND` asks for.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Ask {
    #[default]
    Off,
    /// Every build in the folder.
    All,
    /// These programs (lower-case, sorted, each once).
    List(Vec<String>),
}

impl Ask {
    pub fn is_off(&self) -> bool {
        matches!(self, Ask::Off)
    }

    /// Whether program `hash` (lower-case) is asked for.
    pub fn takes(&self, hash: &str) -> bool {
        match self {
            Ask::Off => false,
            Ask::All => true,
            Ask::List(list) => list.iter().any(|h| h == hash),
        }
    }

    /// The words the identity hashes and the log says.
    pub fn words(&self) -> String {
        match self {
            Ask::Off => "off".to_owned(),
            Ask::All => "all".to_owned(),
            Ask::List(list) => list.join(","),
        }
    }
}

fn off_word(v: &str) -> bool {
    ["", "0", "off", "false", "no", "none"].iter().any(|w| v.eq_ignore_ascii_case(w))
}

/// A 16-hex-digit program hash, lower-cased; `None` for anything else.
pub fn program_hash(word: &str) -> Option<String> {
    (word.len() == 16 && word.bytes().all(|b| b.is_ascii_hexdigit())).then(|| word.to_ascii_lowercase())
}

/// The switch's value read (pure): unset or an off word, [`Ask::Off`]; `all`, [`Ask::All`]; a comma
/// list of hashes, [`Ask::List`]. An on word or any other word is refused (`Err`, off): the route
/// takes programs by name.
pub fn parse(value: Option<&str>) -> Result<Ask, String> {
    let Some(value) = value.map(|v| v.trim().trim_matches('"').trim()) else {
        return Ok(Ask::Off);
    };
    if off_word(value) {
        return Ok(Ask::Off);
    }
    if value.eq_ignore_ascii_case("all") {
        return Ok(Ask::All);
    }
    let mut list = Vec::new();
    for word in value.split(',').map(str::trim).filter(|w| !w.is_empty()) {
        let Some(hash) = program_hash(word) else {
            return Err(format!("`{word}` is not a program hash of 16 hex digits (name hashes, or `all`)"));
        };
        list.push(hash);
    }
    list.sort();
    list.dedup();
    Ok(if list.is_empty() { Ask::Off } else { Ask::List(list) })
}

/// [`hand`] with the card and the value given; the value is read only on an AMD card (pure).
pub fn hand_for(amd: bool, value: impl FnOnce() -> Option<String>) -> Result<Ask, String> {
    if !amd { Ok(Ask::Off) } else { parse(value().as_deref()) }
}

static ASK: OnceLock<Ask> = OnceLock::new();

/// What this run takes: `CMAC_AMD_HAND` on an AMD card, read once (so the identity and the files
/// agree); [`Ask::Off`] on any other card, where the variable is not read.
pub fn hand() -> &'static Ask {
    ASK.get_or_init(|| {
        let amd = super::super::amd();
        match hand_for(amd, || std::env::var(HAND).ok()) {
            Ok(ask) => {
                if amd && std::env::var_os(HAND).is_some() {
                    tracing::info!("{HAND}: {} (the AMD hand programs, {DIR}; AMD cards only)", ask.words());
                    crate::blackbox::note_speed_switch(HAND, !ask.is_off());
                }
                ask
            }
            Err(why) => {
                tracing::warn!("{HAND} refused, off: {why}");
                mudskipper_blackbox::set_meta("amd.hand", &format!("off (refused: {why})"));
                Ask::Off
            }
        }
    })
}

/// A stage's code in the events: 0 compute, 1 pixel, 2 vertex, 3 mesh, 15 another.
pub fn stage_code(stage: &str) -> u64 {
    match stage {
        "compute" => 0,
        "pixel" => 1,
        "vertex" => 2,
        "mesh" => 3,
        _ => 15,
    }
}

/// What became of a program asked for (event 733's aux).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Both heaps' builds are the program's replacement now.
    Taken,
    /// Not both heaps' builds in the folder (one alone would hold the run to the narrow heap).
    NoBuild,
    /// A build or a sidecar does not load (the log says why).
    Refused,
    /// Named by the switch, with no build of any stage in the folder.
    NotInFolder,
}

impl Why {
    pub const fn code(self) -> u16 {
        match self {
            Why::Taken => 1,
            Why::NoBuild => 2,
            Why::Refused => 3,
            Why::NotInFolder => 4,
        }
    }
}

/// One program's outcome, as `shader_replace::take_amd_hand` found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub hash: String,
    /// The stage (`""` for [`Why::NotInFolder`]).
    pub stage: &'static str,
    pub why: Why,
    pub wide: bool,
    /// It took the place of the folder's own replacement.
    pub over: bool,
    /// The first 4 bytes of the narrow build's blake3 (0 when not taken).
    pub blake: u32,
    /// The reason, for a refusal.
    pub more: String,
}

/// The line of one outcome (pure).
pub fn line(o: &Outcome) -> String {
    let name = if o.stage.is_empty() { o.hash.clone() } else { format!("{}.{}", o.hash, o.stage) };
    match o.why {
        Why::Taken => format!(
            "amd hand {name}: taken ({}, blake3 {:08x}{})",
            if o.wide { "both heaps" } else { "narrow heap" },
            o.blake,
            if o.over { ", over the folder's own replacement" } else { "" }
        ),
        Why::NoBuild => format!("amd hand {name}: not taken, not both heaps' builds in {DIR}/; the translation runs"),
        Why::Refused => format!("amd hand {name}: refused ({}); the translation runs", o.more),
        Why::NotInFolder => format!("amd hand {name}: not taken, no build in {DIR}/ (no source in shaders/{DIR}/?)"),
    }
}

/// The meta's summary (pure): `taken N [list]; refused M [list]`.
pub fn summary(ask: &Ask, outcomes: &[Outcome]) -> String {
    let names = |taken: bool| {
        outcomes
            .iter()
            .filter(|o| (o.why == Why::Taken) == taken)
            .map(|o| if o.stage.is_empty() { o.hash.clone() } else { format!("{}.{}", o.hash, o.stage) })
            .collect::<Vec<_>>()
    };
    let (taken, not) = (names(true), names(false));
    format!("{HAND}={}: taken {} [{}]; not taken {} [{}]", ask.words(), taken.len(), taken.join(" "), not.len(), not.join(" "))
}

/// Says the outcomes: a line each in the log, event 733 each, the meta `amd.hand`. Called by
/// `crate::shader_replace` only when [`hand`] is not off (an AMD card).
pub fn note(ask: &Ask, outcomes: &[Outcome]) {
    for o in outcomes {
        let text = line(o);
        if o.why == Why::Taken {
            tracing::info!(program = %o.hash, stage = o.stage, "{text} ({HAND}, AMD only)");
        } else {
            tracing::warn!(program = %o.hash, stage = o.stage, "{text} ({HAND}, AMD only)");
        }
        super::super::event(
            EV_HAND,
            o.why.code(),
            [
                super::hash_word(&o.hash),
                stage_code(o.stage),
                pack_u32x2(u64::from(o.why == Why::Taken), u64::from(o.wide)),
                pack_u32x2(u64::from(o.over), u64::from(o.blake)),
            ],
        );
    }
    let text = summary(ask, outcomes);
    tracing::info!("{text}");
    mudskipper_blackbox::set_meta("amd.hand", &text);
}

/// The programs handed out so far (hash.stage).
static OUT: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Whether `key` is new to `seen` (and adds it): the first hand-out (pure but for `seen`).
fn first(seen: &mut Vec<String>, key: String) -> Option<usize> {
    if seen.contains(&key) {
        return None;
    }
    seen.push(key);
    Some(seen.len())
}

/// A taken program's build handed out (`shader_replace::apply`): once per program, a log line and
/// event 734.
pub fn handed_out(hash: &str, stage: &str) {
    let n = {
        let mut seen = OUT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        first(&mut seen, format!("{hash}.{stage}"))
    };
    let Some(n) = n else { return };
    tracing::info!(program = hash, stage, "amd hand {hash}.{stage}: handed out (first; {n} so far)");
    super::super::event(EV_HAND_OUT, 1, [super::hash_word(hash), stage_code(stage), n as u64, 0]);
}

// ---------------------------------------------------------------------------------------------
// 2026-12-28: `CMAC_AMD_REPLACE_SKIP=<hash>[,<hash>...]`, the folder's own replacements of the
// programs named left out on an AMD card, any stage, so their translation runs (as `AMD_LEFT_OUT`
// does for the seven ray-walking ones, but by hash). For flying a replacement off against its
// translation (7c1419b5888b6d38's: 192 VGPRs / 5,976 instructions against the translation's 168 /
// 3,897 on RGA gfx1100). Unset by default; not read on any other card. A hand program taken with
// `CMAC_AMD_HAND` is not left out by it.
// ---------------------------------------------------------------------------------------------

/// The switch.
pub const REPLACE_SKIP: &str = "CMAC_AMD_REPLACE_SKIP";
/// Black-box code: the switch read, at the folder's reading. aux = programs named; p0..p2 the first
/// three named (hash); p3 `pack_u32x2(named with a replacement in the folder, named without one)`.
pub const EV_REPLACE_SKIP: u16 = 736;

/// The programs the switch names (pure): unset or an off word, none; else 16-hex-digit hashes apart
/// by commas (lower-case, sorted, each once). Any other word (`all` and the on words too) is
/// refused (`Err`, none).
pub fn parse_skip(value: Option<&str>) -> Result<Vec<String>, String> {
    match parse(value)? {
        Ask::Off => Ok(Vec::new()),
        Ask::All => Err("`all` is not taken here: name the programs".to_owned()),
        Ask::List(list) => Ok(list),
    }
}

/// [`replace_skip`] with the card and the value given; the value is read only on an AMD card.
pub fn replace_skip_for(amd: bool, value: impl FnOnce() -> Option<String>) -> Result<Vec<String>, String> {
    if !amd { Ok(Vec::new()) } else { parse_skip(value().as_deref()) }
}

static SKIP: OnceLock<Vec<String>> = OnceLock::new();

/// The programs left out in this run (read once; empty on any other card, where it is not read).
pub fn replace_skip() -> &'static [String] {
    SKIP.get_or_init(|| match replace_skip_for(super::super::amd(), || std::env::var(REPLACE_SKIP).ok()) {
        Ok(list) => {
            if !list.is_empty() {
                crate::blackbox::note_speed_switch(REPLACE_SKIP, true);
            }
            list
        }
        Err(why) => {
            tracing::warn!("{REPLACE_SKIP} refused, off: {why}");
            mudskipper_blackbox::set_meta("amd.replace_skip", &format!("off (refused: {why})"));
            Vec::new()
        }
    })
}

/// Whether program `hash`'s replacement is left out (one load and a short scan; nothing when unset).
pub fn skips(hash: &str) -> bool {
    let list = replace_skip();
    !list.is_empty() && list.iter().any(|h| h.eq_ignore_ascii_case(hash))
}

/// The log line (pure): the programs named, those with a replacement in the folder (`keys`, hash
/// and stage) left out, the rest named for nothing.
pub fn skip_line(list: &[String], keys: &[(String, &'static str)]) -> (String, u64, u64) {
    let mut out = Vec::new();
    let mut none = Vec::new();
    for h in list {
        let stages: Vec<_> = keys.iter().filter(|(k, _)| k == h).map(|(_, s)| *s).collect();
        if stages.is_empty() { none.push(h.clone()) } else { out.push(format!("{h}.{}", stages.join("+"))) }
    }
    let line = format!(
        "{REPLACE_SKIP}: left out {} [{}] (their translation runs); no replacement to leave out {} [{}]",
        out.len(),
        out.join(" "),
        none.len(),
        none.join(" ")
    );
    (line, out.len() as u64, none.len() as u64)
}

/// Says what the switch leaves out, at the folder's reading (`keys`: the folder's programs): the
/// log, the meta `amd.replace_skip`, event 736. Nothing when unset.
pub fn note_replace_skip(keys: &[(String, &'static str)]) {
    let list = replace_skip();
    if list.is_empty() {
        return;
    }
    let (line, with, without) = skip_line(list, keys);
    tracing::info!("{line} (AMD only)");
    mudskipper_blackbox::set_meta("amd.replace_skip", &line);
    let word = |i: usize| list.get(i).map_or(0, |h| super::hash_word(h));
    super::super::event(EV_REPLACE_SKIP, list.len().min(0x7fff) as u16, [word(0), word(1), word(2), pack_u32x2(with, without)]);
}

#[cfg(test)]
mod tests {

    #[test]
    fn replace_skip_is_amd_only_off_by_default_and_by_name() {
        assert_eq!(replace_skip_for(false, || panic!("not read off AMD")), Ok(Vec::new()));
        assert_eq!(replace_skip_for(true, || None), Ok(Vec::new()));
        assert_eq!(parse_skip(Some("0")), Ok(Vec::new()));
        assert_eq!(parse_skip(Some("7C1419B5888B6D38,7c1419b5888b6d38")), Ok(vec!["7c1419b5888b6d38".to_owned()]));
        for bad in ["all", "1", "on", "7c1419b5"] {
            assert!(parse_skip(Some(bad)).is_err(), "{bad}");
        }
        if std::env::var_os(REPLACE_SKIP).is_none() {
            assert!(replace_skip().is_empty() && !skips("7c1419b5888b6d38"));
        }
        let keys = [("7c1419b5888b6d38".to_owned(), "compute"), ("7c1419b5888b6d38".to_owned(), "pixel")];
        let (line, with, without) = skip_line(&["0000000000000001".to_owned(), "7c1419b5888b6d38".to_owned()], &keys);
        assert_eq!((with, without), (1, 1));
        assert!(line.contains("left out 1 [7c1419b5888b6d38.compute+pixel]") && line.contains("leave out 1 [0000000000000001]"));
        use mudskipper_blackbox::schema::EventKind;
        assert!(super::super::super::plan_code(EV_REPLACE_SKIP));
        assert_eq!(EventKind::from_code(EV_REPLACE_SKIP).map(EventKind::name), Some("amd.replace_skip"));
    }
    use super::*;

    #[test]
    fn off_by_default_and_not_read_off_amd() {
        assert_eq!(hand_for(false, || panic!("not read off AMD")), Ok(Ask::Off));
        assert_eq!(hand_for(true, || None), Ok(Ask::Off));
        if std::env::var_os(HAND).is_none() {
            assert!(hand().is_off());
        }
        assert!(HAND.starts_with(super::super::super::PREFIX) && HAND_TWIN.starts_with(super::super::super::PREFIX));
    }

    #[test]
    fn the_switch_reads_off_all_and_lists() {
        for off in [None, Some(""), Some("0"), Some("off"), Some("OFF"), Some("none"), Some("false"), Some(" no ")] {
            assert_eq!(parse(off), Ok(Ask::Off), "{off:?}");
        }
        assert_eq!(parse(Some("all")), Ok(Ask::All));
        assert_eq!(parse(Some("\"ALL\"")), Ok(Ask::All));
        assert_eq!(
            parse(Some("39F0E9AEB156A61C, 0873f80dd84a3c5c,39f0e9aeb156a61c")),
            Ok(Ask::List(vec!["0873f80dd84a3c5c".to_owned(), "39f0e9aeb156a61c".to_owned()]))
        );
        assert_eq!(parse(Some(",")), Ok(Ask::Off));
        // By name only: an on word, a short hash, any other word: refused (off).
        for bad in ["1", "on", "yes", "39f0e9ae", "39f0e9aeb156a61c,x", "39f0e9aeb156a61g"] {
            assert!(parse(Some(bad)).is_err(), "{bad}");
        }
        let list = parse(Some("39f0e9aeb156a61c")).unwrap();
        assert!(list.takes("39f0e9aeb156a61c") && !list.takes("0873f80dd84a3c5c"));
        assert!(Ask::All.takes("0873f80dd84a3c5c") && !Ask::Off.takes("0873f80dd84a3c5c"));
        assert_eq!(list.words(), "39f0e9aeb156a61c");
        assert_eq!(Ask::All.words(), "all");
    }

    #[test]
    fn the_events_are_the_lane_s_own_and_named() {
        use mudskipper_blackbox::schema::{EventKind, reserved_events::speed_plan_lane};
        for (code, name) in [(EV_HAND, "amd.hand"), (EV_HAND_OUT, "amd.hand.out"), (EV_HAND_TWIN, "amd.hand.twin")] {
            assert!(super::super::super::plan_code(code), "{code}");
            assert_eq!(speed_plan_lane(code), Some("speed plan: shader-replace"));
            assert_eq!(EventKind::from_code(code).map(EventKind::name), Some(name));
        }
        assert_eq!([Why::Taken, Why::NoBuild, Why::Refused, Why::NotInFolder].map(Why::code), [1, 2, 3, 4]);
        assert_eq!(["compute", "pixel", "vertex", "mesh", "x"].map(stage_code), [0, 1, 2, 3, 15]);
    }

    #[test]
    fn the_lines_and_the_summary() {
        let o = |why, stage| Outcome {
            hash: "0873f80dd84a3c5c".to_owned(),
            stage,
            why,
            wide: true,
            over: true,
            blake: 0xabcd_0123,
            more: "bad".to_owned(),
        };
        assert_eq!(
            line(&o(Why::Taken, "compute")),
            "amd hand 0873f80dd84a3c5c.compute: taken (both heaps, blake3 abcd0123, over the folder's own replacement)"
        );
        assert!(line(&o(Why::Refused, "pixel")).contains("refused (bad)"));
        assert!(line(&o(Why::NotInFolder, "")).starts_with("amd hand 0873f80dd84a3c5c: not taken"));
        assert_eq!(
            summary(&Ask::All, &[o(Why::Taken, "compute"), o(Why::NoBuild, "mesh")]),
            "CMAC_AMD_HAND=all: taken 1 [0873f80dd84a3c5c.compute]; not taken 1 [0873f80dd84a3c5c.mesh]"
        );
    }

    #[test]
    fn a_program_is_first_handed_out_once() {
        let mut seen = Vec::new();
        assert_eq!(first(&mut seen, "a.compute".to_owned()), Some(1));
        assert_eq!(first(&mut seen, "a.compute".to_owned()), None);
        assert_eq!(first(&mut seen, "a.pixel".to_owned()), Some(2));
    }
}
