//! Lane bb3 (2026-12-22, one engine for both makers): the CMAC engine's
//! submission shape (event 860) and counts (861), so a lost AMD card's report
//! names its suspects without a bisect (research `audit-queues.md` sections 3
//! and 4).
//!
//! - `submit_suspects` (860): on a session whose card was lost
//!   (`device_lost_context`, the device-removed data, or `device_present_loss`),
//!   the ports that were live, in the audit's order, then the memory paths
//!   lane amdon notes (meta `mem.*`), the translator's passes and ray tracing;
//!   each with the next Extra-box line to try (`A=0; B=0`: the launcher's box
//!   splits only on `;` and new lines). Without a loss, one Info verdict with
//!   the shape and the counts.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

/// The submission ports on by default on every card, in the audit's order
/// (`audit-queues.md` 2a, most likely to lose an RDNA card first). Bit i of
/// event 860's `live` and `known` is port i.
pub const PORTS: [&str; 10] = [
    "CMAC_SEND_AS_PREPARED",
    "CMAC_FOLD_SENDS",
    "CMAC_HEAP_FEED_EARLY",
    "CMAC_GPU_DETILE",
    "CMAC_BARRIER_MERGE",
    "CMAC_MIPS_WAVES",
    "CMAC_REUSE_MARKS",
    "CMAC_PRESENT_RELEASE_SCOPED",
    "CMAC_SUBMIT_SCOPES",
    "CMAC_MMCSS_RELAY",
];
/// Event 860's bit: host ray tracing on (`CMAC_RT` not `off`).
pub const BIT_RT_HOST: u32 = 10;
/// Event 860's bit: larp-amd 4.7.4's seven ray-walking replacements in use (`CMAC_AMD_RT_REPLACE`).
pub const BIT_AMD_RT_REPLACE: u32 = 11;
/// Event 860's `shader_opt` bit: split joins on (`CMAC_AMD_SPLIT_JOINS` as resolved, 2026-12-23).
pub const OPT_BIT_SPLIT_JOINS: u32 = 33;
/// Event 860's `shader_opt` bits 34-36: why split joins came out so ([`split_joins_why`]).
pub const OPT_SHIFT_SPLIT_JOINS_WHY: u32 = 34;

/// Event 860's `shader_opt` bit 37: the local shadow traces' LDS-trimmed builds taken
/// (`CMAC_AMD_LDS_TRIM` as resolved, 2026-12-23).
pub const OPT_BIT_AMD_LDS_TRIM: u32 = 37;
/// Event 860's `shader_opt` bits 38-40: why ([`amd_lds_trim_why`]); 0 not read.
pub const OPT_SHIFT_AMD_LDS_TRIM_WHY: u32 = 38;

// -- The learning plan (2026-12-23, plan §7, binding): each part's state as
// `resolve` gave it (the engine's `new_work::why`). With every reader
// unresolved these bits are 0 and the event is byte for byte v2.2.1's. --

/// Event 860's `shader_opt` bit 41: self-tuning (B, `CMAC_TUNE`) on, as resolved.
pub const OPT_BIT_TUNE: u32 = 41;
/// Bits 42-44: why ([`learn_why`]); 0 not read.
pub const OPT_SHIFT_TUNE_WHY: u32 = 42;
/// Bit 45: the automatic group-memory trim (C2, `CMAC_LDS_AUTO_TRIM`) on.
pub const OPT_BIT_LDS_AUTO_TRIM: u32 = 45;
/// Bits 46-48: why ([`learn_why`]).
pub const OPT_SHIFT_LDS_AUTO_TRIM_WHY: u32 = 46;
/// Bit 49: learned constants (C1, `CMAC_CONST_LEARN`) on.
pub const OPT_BIT_CONST_LEARN: u32 = 49;
/// Bits 50-52: why ([`learn_why`]).
pub const OPT_SHIFT_CONST_LEARN_WHY: u32 = 50;
/// Bit 53: `CMAC_NVIDIA_NEW_WORK` resolved on (never on an AMD card).
pub const OPT_BIT_NVIDIA_NEW_WORK: u32 = 53;
/// Bits 54-55: the tune mode ([`tune_mode`]).
pub const OPT_SHIFT_TUNE_MODE: u32 = 54;
/// Bit 56: the pixel tuning (`CMAC_TUNE_DRAWS`, plan §5b) on, as resolved (the engine's
/// `new_work::Part::TuneDraws`). Nothing without `CMAC_TUNE` (why 6).
pub const OPT_BIT_TUNE_DRAWS: u32 = 56;
/// Bits 57-59: why ([`learn_why`]).
pub const OPT_SHIFT_TUNE_DRAWS_WHY: u32 = 57;
/// Bit 60: the launcher's "Adaptive Engine" off (`CMAC_ADAPTIVE=0`): every part off; their why
/// fields then read 2 ("switch"), which this bit makes code 8 ([`learn_why`]).
pub const OPT_BIT_ADAPTIVE_OFF: u32 = 60;
/// Bit 61: `CMAC_ADAPTIVE=1` given: a why 4 on another card than AMD's is the toggle, not
/// `CMAC_NVIDIA_NEW_WORK`.
pub const OPT_BIT_ADAPTIVE_ON: u32 = 61;
/// Bit 62 (2026-12-24): the pixel tuning on by "Tune my PC" (`CMAC_TUNE=session` on an AMD card,
/// nothing typed for `CMAC_TUNE_DRAWS`): its why field then reads 2, which this bit makes code 9
/// ([`learn_why`]), so a run tells the session's turn-on from a switch typed (63 left free).
pub const OPT_BIT_DRAWS_BY_SESSION: u32 = 62;
/// A `why` field's width (3 bits) as a mask.
pub const WHY_MASK: u64 = 0b111;

/// Event 860's `live`/`known` bit 12: the library (A1-A4, `CMAC_LIBRARY`) on.
pub const BIT_LIBRARY: u32 = 12;
/// Bit 13: loading ahead (A4, `CMAC_LIBRARY_PREFETCH`) on.
pub const BIT_LIBRARY_PREFETCH: u32 = 13;
/// Bit 14: the PC-layout copy (A2) on.
pub const BIT_LIBRARY_PC_LAYOUT: u32 = 14;
/// Bit 15: the settings' start saw an AMD card (the vendor before the host is made).
pub const BIT_PRE_HOST_AMD: u32 = 15;

/// The words for a learning part's reason code (plan §2.2; the engine's `new_work::Why`): 0 not read.
pub fn learn_why(code: u64) -> &'static str {
    match code {
        1 => "not AMD (NVIDIA: off until tested)",
        2 => "switch",
        3 => "AMD default",
        4 => "CMAC_NVIDIA_NEW_WORK",
        5 => "off after crashes",
        6 => "needs what is missing (an unknown game build, or learned constants without tuning's machinery)",
        7 => "awaiting its gate",
        8 => "Adaptive Engine off",
        9 => "on by the Tune my PC session",
        _ => "not read",
    }
}

/// The words for the tune mode (bits 54-55): `CMAC_TUNE`'s value.
pub fn tune_mode(code: u64) -> &'static str {
    match code {
        1 => "saved",
        2 => "1",
        3 => "session",
        _ => "not read",
    }
}

/// The learning parts' lines of a `shader_opt` word (`NAME on|off (why)`), only those read. Pure.
fn learning_states(opt: u64) -> Vec<String> {
    let mut out = Vec::new();
    for (name, bit, shift) in [
        ("CMAC_TUNE", OPT_BIT_TUNE, OPT_SHIFT_TUNE_WHY),
        ("CMAC_TUNE_DRAWS", OPT_BIT_TUNE_DRAWS, OPT_SHIFT_TUNE_DRAWS_WHY),
        ("CMAC_LDS_AUTO_TRIM", OPT_BIT_LDS_AUTO_TRIM, OPT_SHIFT_LDS_AUTO_TRIM_WHY),
        ("CMAC_CONST_LEARN", OPT_BIT_CONST_LEARN, OPT_SHIFT_CONST_LEARN_WHY),
    ] {
        let why = opt >> shift & WHY_MASK;
        if why != 0 {
            let on = if opt >> bit & 1 != 0 { "on" } else { "off" };
            // (The 3-bit field's 2 with bit 60 is code 8; a 4 with bit 61 is the toggle.)
            let words = match why {
                2 if opt >> OPT_BIT_ADAPTIVE_OFF & 1 != 0 => learn_why(8),
                2 if bit == OPT_BIT_TUNE_DRAWS && opt >> OPT_BIT_DRAWS_BY_SESSION & 1 != 0 => learn_why(9),
                4 if opt >> OPT_BIT_ADAPTIVE_ON & 1 != 0 => "Adaptive Engine on, as CMAC_NVIDIA_NEW_WORK",
                w => learn_why(w),
            };
            let mut line = format!("{name} {on} ({words})");
            if bit == OPT_BIT_TUNE {
                let mode = opt >> OPT_SHIFT_TUNE_MODE & 0b11;
                if mode != 0 {
                    line.push_str(&format!(", mode {}", tune_mode(mode)));
                }
            }
            out.push(line);
        }
    }
    if opt >> OPT_BIT_NVIDIA_NEW_WORK & 1 != 0 {
        out.push("CMAC_NVIDIA_NEW_WORK on".to_owned());
    }
    if opt >> OPT_BIT_ADAPTIVE_OFF & 1 != 0 {
        out.push("CMAC_ADAPTIVE off (Adaptive Engine off)".to_owned());
    } else if opt >> OPT_BIT_ADAPTIVE_ON & 1 != 0 {
        out.push("CMAC_ADAPTIVE on (Adaptive Engine on)".to_owned());
    }
    out
}

/// The words for the LDS-trimmed builds' reason code (the engine's `LdsTrimWhy::code`): 0 not read.
pub fn amd_lds_trim_why(code: u64) -> &'static str {
    match code {
        1 => "not AMD",
        2 => "switch",
        3 => "CMAC_REV9=shadows",
        4 => "AMD default",
        _ => "not read",
    }
}

/// The words for split joins' reason code (the engine's `SplitJoinsWhy::code`): 0 not read.
pub fn split_joins_why(code: u64) -> &'static str {
    match code {
        1 => "not AMD",
        2 => "switch",
        3 => "RDNA 4 or unknown AMD",
        4 => "known AMD family before RDNA 4",
        _ => "not read",
    }
}

/// Event 860's `aux` bits.
pub const AUX_AMD: u16 = 1;
pub const AUX_LOST: u16 = 2;
/// Upstream LarpCity's AMD translator passes (`DEAD` to `FIXED`).
pub const AMD_SHADER_OPT: u64 = 0x7f;

/// One suspect: what it is and the Extra-box line that switches it off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suspect {
    pub name: String,
    pub line: String,
}

/// The suspects of a shape event (`e`, kind 860) and the session's meta
/// (`meta`: lane amdon's `mem.*`), in the order to try them. Pure.
pub fn suspects(e: &EventRec, meta: &dyn Fn(&str) -> Option<String>) -> Vec<Suspect> {
    let [live, known, opt, _] = e.p;
    let on = |bit: u32| live & known & (1 << bit) != 0;
    let mut out: Vec<Suspect> = PORTS
        .iter()
        .enumerate()
        .filter(|(i, _)| on(*i as u32))
        .map(|(_, n)| Suspect { name: (*n).to_owned(), line: format!("{n}=0") })
        .collect();
    // (Lane amdon's memory paths, where the session noted them.)
    if meta("mem.view_heap").is_some_and(|v| v.trim_start().starts_with("2097152")) {
        out.push(Suspect { name: "the 2M view heap (mem.view_heap)".into(), line: "CMAC_VIEW_HEAP=portable".into() });
    }
    if meta("mem.tight_alignment").is_some_and(|v| v.trim() == "in use") {
        out.push(Suspect { name: "tight alignment (mem.tight_alignment)".into(), line: "CMAC_TIGHT_ALIGNMENT=0".into() });
    }
    // (The learning plan's shader parts, newest work first; the library is CPU side, no suspect.)
    for (name, bit) in [
        ("CMAC_TUNE_DRAWS", OPT_BIT_TUNE_DRAWS),
        ("CMAC_TUNE", OPT_BIT_TUNE),
        ("CMAC_CONST_LEARN", OPT_BIT_CONST_LEARN),
        ("CMAC_LDS_AUTO_TRIM", OPT_BIT_LDS_AUTO_TRIM),
    ] {
        if opt >> bit & 1 != 0 {
            out.push(Suspect { name: name.into(), line: format!("{name}=0") });
        }
    }
    let passes = opt & 0xffff_ffff;
    if passes != 0 {
        let line = if passes != AMD_SHADER_OPT {
            format!("CMAC_SHADER_OPT={AMD_SHADER_OPT:#x}")
        } else {
            "CMAC_SHADER_OPT=0".to_owned()
        };
        out.push(Suspect { name: format!("the translator's passes ({passes:#x})"), line });
    }
    if on(BIT_AMD_RT_REPLACE) && e.aux & AUX_AMD != 0 {
        out.push(Suspect { name: "CMAC_AMD_RT_REPLACE".into(), line: "CMAC_AMD_RT_REPLACE=0".into() });
    }
    if on(BIT_RT_HOST) {
        out.push(Suspect { name: "host ray tracing (CMAC_RT)".into(), line: "CMAC_RT=off".into() });
    }
    out
}

/// `PORTS[i]` and the others by state: `NAME on|off|not read`.
fn states(e: &EventRec) -> String {
    let [live, known, opt, detail] = e.p;
    let st = |bit: u32| match (known >> bit & 1, live >> bit & 1) {
        (0, _) => "not read",
        (_, 1) => "on",
        _ => "off",
    };
    let mut parts: Vec<String> = PORTS.iter().enumerate().map(|(i, n)| format!("{n} {}", st(i as u32))).collect();
    let [mode, relay] = unpack_u32x2(detail);
    if mode == 1 {
        parts[0].push_str(" (report only)");
    }
    parts[9].push_str(match relay {
        0 => " (MMCSS)",
        1 => " (above normal)",
        _ => " (unchanged)",
    });
    parts.push(format!("shader opt {:#x}{}", opt & 0xffff_ffff, if opt >> 32 & 1 != 0 { " (set)" } else { " (default)" }));
    parts.push(format!("host RT {}", st(BIT_RT_HOST)));
    parts.push(format!("CMAC_AMD_RT_REPLACE {}", st(BIT_AMD_RT_REPLACE)));
    let why = opt >> OPT_SHIFT_SPLIT_JOINS_WHY & 0b111;
    if why != 0 {
        let on = if opt >> OPT_BIT_SPLIT_JOINS & 1 != 0 { "on" } else { "off" };
        parts.push(format!("CMAC_AMD_SPLIT_JOINS {on} ({})", split_joins_why(why)));
    }
    let trim_why = opt >> OPT_SHIFT_AMD_LDS_TRIM_WHY & 0b111;
    if trim_why != 0 {
        let on = if opt >> OPT_BIT_AMD_LDS_TRIM & 1 != 0 { "on" } else { "off" };
        parts.push(format!("CMAC_AMD_LDS_TRIM {on} ({})", amd_lds_trim_why(trim_why)));
    }
    parts.extend(learning_states(opt));
    // (The library's bits, only once their reader resolved them: an older engine says nothing.)
    for (name, bit) in [
        ("CMAC_LIBRARY", BIT_LIBRARY),
        ("CMAC_LIBRARY_PREFETCH", BIT_LIBRARY_PREFETCH),
        ("the library's PC-layout copy", BIT_LIBRARY_PC_LAYOUT),
    ] {
        if known >> bit & 1 != 0 {
            parts.push(format!("{name} {}", st(bit)));
        }
    }
    if known >> BIT_PRE_HOST_AMD & 1 != 0 {
        parts.push(format!("the settings saw an AMD card before the host: {}", if live >> BIT_PRE_HOST_AMD & 1 != 0 { "yes" } else { "no" }));
    }
    parts.join("; ")
}

/// The last counts event's text.
fn counts(e: &EventRec) -> String {
    let [calls_x10, signals_x10] = unpack_u32x2(e.p[0]);
    let [gfx, copy] = unpack_u32x2(e.p[1]);
    let [gfx_fence, compute_fence] = unpack_u32x2(e.p[2]);
    let [copy_fence, compute_calls] = unpack_u32x2(e.p[3]);
    format!(
        "{:.1} ExecuteCommandLists calls and {:.1} fence signals a frame over {} frames (drawing queue {gfx} calls, compute \
         {compute_calls}, copy {copy}); last fences drawing {gfx_fence}, compute {compute_fence}, copy {copy_fence}",
        calls_x10 as f64 / 10.0,
        signals_x10 as f64 / 10.0,
        e.aux & crate::schema::AUX_FRAMES,
    )
}

/// `submit_suspects` (860).
pub fn submit_suspects(view: &View<'_>) -> Vec<Verdict> {
    let Some(shape) = view.events_of(EventKind::SubmitShape).last() else { return Vec::new() };
    let lost = view
        .events
        .iter()
        .find(|e| [EventKind::DeviceLostContext, EventKind::DeviceLostDred, EventKind::DevicePresentLoss].iter().any(|k| e.kind == *k as u16));
    let count = view.events_of(EventKind::SubmitCounts).last();
    let meta = |k: &str| view.meta(k).map(str::to_owned);
    let list = suspects(shape, &meta);
    let ports = list.iter().filter(|s| PORTS.contains(&s.name.as_str())).count();
    let mut v = match lost {
        Some(_) => {
            let mut v = Verdict::new(
                Severity::Critical,
                format!(
                    "the card was lost with {ports} of {} submission ports live{}",
                    PORTS.len(),
                    list.first().map_or(String::new(), |s| format!("; first suspect {}", s.name))
                ),
            );
            v.cause = format!(
                "the live suspects in the audit's order (none is proven; the device-removed data names the list): {}",
                if list.is_empty() { "none".to_owned() } else { list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ") }
            );
            v.confidence = 0.3;
            let dred = view.events_of(EventKind::DeviceLostDred).next().is_some()
                || view.switch("CMAC_D3D12_DRED").is_some_and(|s| !crate::says_off(&s));
            let lead = if dred { "" } else { "CMAC_D3D12_DRED=1; " };
            let port_lines: Vec<&str> = list.iter().filter(|s| PORTS.contains(&s.name.as_str())).map(|s| s.line.as_str()).collect();
            if port_lines.len() > 1 {
                // (Step 0: the whole area in one run.)
                v.next.push(format!("CMAC_D3D12_DRED=1; {}", port_lines.join("; ")));
            }
            for s in &list {
                v.next.push(format!("{lead}{}", s.line));
            }
            if !dred {
                v.missing.push("the device-removed data: add CMAC_D3D12_DRED=1 to every line".into());
            }
            v
        }
        None => Verdict::new(
            Severity::Info,
            format!("submission shape: {ports} of {} submission ports live, {} suspects in all", PORTS.len(), list.len()),
        ),
    };
    v.what = format!(
        "{} card; {}{}{}",
        if shape.aux & AUX_AMD != 0 { "an AMD" } else { "another vendor's" },
        states(shape),
        count.map_or(String::new(), |c| format!("; {}", counts(c))),
        memory(view),
    );
    let mut cited: Vec<&EventRec> = vec![shape];
    cited.extend(count);
    cited.extend(lost);
    cited.sort_by_key(|e| e.us);
    v.us = (cited[0].us, cited[cited.len() - 1].us);
    v.frames = (u64::from(cited[0].frame), u64::from(cited[cited.len() - 1].frame));
    v.events = cited.iter().map(|e| e.id).collect();
    v.key = if lost.is_some() { "gpu:submit_suspects".into() } else { "gpu:submit_shape".into() };
    vec![v]
}

/// Lane amdon's memory paths (meta `mem.*`), where noted.
fn memory(view: &View<'_>) -> String {
    let parts: Vec<String> = ["view_heap", "tight_alignment", "mapped_memory", "gpu_detile", "speed_pack"]
        .iter()
        .filter_map(|k| view.meta(&format!("mem.{k}")).map(|v| format!("{k}={v}")))
        .collect();
    if parts.is_empty() { String::new() } else { format!("; memory paths: {}", parts.join(", ")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::pack_u32x2;

    const ALL: u64 = (1 << 12) - 1;

    fn ev(id: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1_000, frame: id as u32, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    fn no_meta(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn nothing_without_a_shape() {
        assert!(submit_suspects(&view(&[ev(1, EventKind::DeviceLostContext, 0, [0; 4])])).is_empty());
    }

    #[test]
    fn suspects_come_in_the_audits_order_and_skip_what_was_off() {
        // Fold sends (1) and barrier merge (4) off; the RT replacements not read.
        let live = ALL & !(1 << 1) & !(1 << 4);
        let known = ALL & !(1 << BIT_AMD_RT_REPLACE);
        let e = ev(1, EventKind::SubmitShape, AUX_AMD, [live, known, AMD_SHADER_OPT, 0]);
        let s = suspects(&e, &no_meta);
        let names: Vec<&str> = s.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(&names[..3], ["CMAC_SEND_AS_PREPARED", "CMAC_HEAP_FEED_EARLY", "CMAC_GPU_DETILE"]);
        assert!(!names.contains(&"CMAC_FOLD_SENDS") && !names.contains(&"CMAC_BARRIER_MERGE"));
        assert!(!names.contains(&"CMAC_AMD_RT_REPLACE"), "not read is no suspect");
        assert_eq!(s[0].line, "CMAC_SEND_AS_PREPARED=0");
        // The translator at upstream's AMD set: next is none at all; then RT.
        assert_eq!(s[s.len() - 2].line, "CMAC_SHADER_OPT=0");
        assert_eq!(s[s.len() - 1].line, "CMAC_RT=off");
    }

    #[test]
    fn amdons_memory_paths_and_a_wide_translator_are_named() {
        let e = ev(1, EventKind::SubmitShape, AUX_AMD, [1 << BIT_AMD_RT_REPLACE, ALL, 0x5fff_3cff | 1 << 32, 0]);
        let meta = |k: &str| match k {
            "mem.view_heap" => Some("2097152 views (uncapped asked or not AMD)".to_owned()),
            "mem.tight_alignment" => Some("in use".to_owned()),
            _ => None,
        };
        let lines: Vec<String> = suspects(&e, &meta).into_iter().map(|s| s.line).collect();
        assert_eq!(lines, ["CMAC_VIEW_HEAP=portable", "CMAC_TIGHT_ALIGNMENT=0", "CMAC_SHADER_OPT=0x7f", "CMAC_AMD_RT_REPLACE=0"]);
        // The replacements are an AMD suspect only.
        let nv = ev(1, EventKind::SubmitShape, 0, [1 << BIT_AMD_RT_REPLACE, ALL, 0, 0]);
        assert!(suspects(&nv, &no_meta).is_empty());
    }

    #[test]
    fn a_lost_card_gets_extra_box_lines_split_by_semicolons() {
        let e = [
            ev(1, EventKind::SubmitShape, AUX_AMD, [0b11, ALL, 0, pack_u32x2(2, 0)]),
            ev(2, EventKind::SubmitCounts, 60, [pack_u32x2(45, 52), pack_u32x2(270, 90), pack_u32x2(900, 300), pack_u32x2(120, 6)]),
            ev(3, EventKind::DeviceLostContext, 0, [0x887a_0006, 0, 0, 3]),
        ];
        let v = submit_suspects(&view(&e));
        assert_eq!(v[0].severity, Severity::Critical);
        assert!(v[0].title.contains("2 of 10") && v[0].title.contains("CMAC_SEND_AS_PREPARED"), "{}", v[0].title);
        assert_eq!(
            v[0].next,
            [
                "CMAC_D3D12_DRED=1; CMAC_SEND_AS_PREPARED=0; CMAC_FOLD_SENDS=0",
                "CMAC_D3D12_DRED=1; CMAC_SEND_AS_PREPARED=0",
                "CMAC_D3D12_DRED=1; CMAC_FOLD_SENDS=0",
            ]
        );
        assert!(v[0].next.iter().all(|l| !l.contains(" CMAC_") || l.contains("; CMAC_")), "never a space alone between switches");
        assert!(v[0].what.contains("4.5 ExecuteCommandLists calls and 5.2 fence signals a frame over 60 frames"), "{}", v[0].what);
        assert!(v[0].what.contains("CMAC_GPU_DETILE off"), "{}", v[0].what);
        assert_eq!(v[0].events, [1, 2, 3]);
        assert!(!v[0].missing.is_empty());
    }

    #[test]
    fn split_joins_and_their_reason_are_stated_and_change_no_suspect() {
        let opt = AMD_SHADER_OPT | 4 << OPT_SHIFT_SPLIT_JOINS_WHY;
        let e = [ev(1, EventKind::SubmitShape, AUX_AMD, [0, ALL, opt, 0])];
        let v = submit_suspects(&view(&e));
        assert!(v[0].what.contains("CMAC_AMD_SPLIT_JOINS off (known AMD family before RDNA 4)"), "{}", v[0].what);
        let lines: Vec<String> = suspects(&e[0], &no_meta).into_iter().map(|s| s.line).collect();
        assert_eq!(lines, ["CMAC_SHADER_OPT=0"], "the passes still read as 0x7f");
        let on = AMD_SHADER_OPT | 1 << OPT_BIT_SPLIT_JOINS | 3 << OPT_SHIFT_SPLIT_JOINS_WHY;
        let v = submit_suspects(&view(&[ev(1, EventKind::SubmitShape, AUX_AMD, [0, ALL, on, 0])]));
        assert!(v[0].what.contains("CMAC_AMD_SPLIT_JOINS on (RDNA 4 or unknown AMD)"), "{}", v[0].what);
        // An older engine's event (no reason): nothing said.
        let v = submit_suspects(&view(&[ev(1, EventKind::SubmitShape, 0, [0, ALL, 0, 0])]));
        assert!(!v[0].what.contains("SPLIT_JOINS"), "{}", v[0].what);
    }

    #[test]
    fn the_lds_trim_and_its_reason_are_stated_and_change_no_suspect() {
        let opt = AMD_SHADER_OPT | 4 << OPT_SHIFT_SPLIT_JOINS_WHY | 1 << OPT_BIT_AMD_LDS_TRIM | 4 << OPT_SHIFT_AMD_LDS_TRIM_WHY;
        let e = [ev(1, EventKind::SubmitShape, AUX_AMD, [0, ALL, opt, 0])];
        let v = submit_suspects(&view(&e));
        assert!(v[0].what.contains("CMAC_AMD_LDS_TRIM on (AMD default)"), "{}", v[0].what);
        assert!(v[0].what.contains("CMAC_AMD_SPLIT_JOINS off (known AMD family before RDNA 4)"), "{}", v[0].what);
        let lines: Vec<String> = suspects(&e[0], &no_meta).into_iter().map(|s| s.line).collect();
        assert_eq!(lines, ["CMAC_SHADER_OPT=0"], "the passes still read as 0x7f");
        let off = AMD_SHADER_OPT | 3 << OPT_SHIFT_AMD_LDS_TRIM_WHY;
        let v = submit_suspects(&view(&[ev(1, EventKind::SubmitShape, AUX_AMD, [0, ALL, off, 0])]));
        assert!(v[0].what.contains("CMAC_AMD_LDS_TRIM off (CMAC_REV9=shadows)"), "{}", v[0].what);
        // An older engine's event (no reason): nothing said.
        let v = submit_suspects(&view(&[ev(1, EventKind::SubmitShape, 0, [0, ALL, 0, 0])]));
        assert!(!v[0].what.contains("LDS_TRIM"), "{}", v[0].what);
    }

    /// `width` bits from `shift` as a mask.
    fn field(shift: u32, width: u32) -> u64 {
        ((1u64 << width) - 1) << shift
    }

    /// Every named field of event 860's words is pairwise disjoint, so no lane's bits land on
    /// another's (the learning plan's registry, 2026-12-23: bits 41-60 of `shader_opt`, 12-15
    /// of `live`/`known`; bit 15 checked free here, as the plan asked).
    #[test]
    fn shape_bits_do_not_overlap() {
        fn disjoint(words: &[(&str, u64)]) -> u64 {
            let mut seen = 0u64;
            for (name, mask) in words {
                assert_ne!(*mask, 0, "{name} is empty");
                assert_eq!(seen & mask, 0, "{name} overlaps an earlier field");
                seen |= mask;
            }
            seen
        }
        let opt = disjoint(&[
            ("CMAC_SHADER_OPT passes", field(0, 32)),
            ("the switch set", field(32, 1)),
            ("split joins", field(OPT_BIT_SPLIT_JOINS, 1)),
            ("split joins why", field(OPT_SHIFT_SPLIT_JOINS_WHY, 3)),
            ("LDS trim", field(OPT_BIT_AMD_LDS_TRIM, 1)),
            ("LDS trim why", field(OPT_SHIFT_AMD_LDS_TRIM_WHY, 3)),
            ("tune", field(OPT_BIT_TUNE, 1)),
            ("tune why", field(OPT_SHIFT_TUNE_WHY, 3)),
            ("LDS auto trim", field(OPT_BIT_LDS_AUTO_TRIM, 1)),
            ("LDS auto trim why", field(OPT_SHIFT_LDS_AUTO_TRIM_WHY, 3)),
            ("const learn", field(OPT_BIT_CONST_LEARN, 1)),
            ("const learn why", field(OPT_SHIFT_CONST_LEARN_WHY, 3)),
            ("NVIDIA new work", field(OPT_BIT_NVIDIA_NEW_WORK, 1)),
            ("tune mode", field(OPT_SHIFT_TUNE_MODE, 2)),
            ("pixel tuning", field(OPT_BIT_TUNE_DRAWS, 1)),
            ("pixel tuning why", field(OPT_SHIFT_TUNE_DRAWS_WHY, 3)),
            ("Adaptive Engine off", field(OPT_BIT_ADAPTIVE_OFF, 1)),
            ("Adaptive Engine on", field(OPT_BIT_ADAPTIVE_ON, 1)),
            ("pixel tuning by the session", field(OPT_BIT_DRAWS_BY_SESSION, 1)),
        ]);
        assert_eq!(opt, (1 << 63) - 1, "bits 0-62 named, 63 free");
        let live = disjoint(&[
            ("ports", field(0, PORTS.len() as u32)),
            ("host RT", field(BIT_RT_HOST, 1)),
            ("RT replacements", field(BIT_AMD_RT_REPLACE, 1)),
            ("library", field(BIT_LIBRARY, 1)),
            ("loading ahead", field(BIT_LIBRARY_PREFETCH, 1)),
            ("PC-layout copy", field(BIT_LIBRARY_PC_LAYOUT, 1)),
            ("pre-host AMD", field(BIT_PRE_HOST_AMD, 1)),
        ]);
        assert_eq!(live, (1 << 16) - 1, "bits 0-15 named, 16-63 free");
        // `detail` (p3) is unpack_u32x2 whole: nothing may ride there.
        assert_eq!(unpack_u32x2(pack_u32x2(2, 1)), [2, 1]);
    }

    #[test]
    fn the_learning_parts_are_stated_and_named_as_suspects_when_on() {
        let opt = AMD_SHADER_OPT
            | 1 << OPT_BIT_TUNE
            | 2 << OPT_SHIFT_TUNE_WHY
            | 1 << OPT_SHIFT_TUNE_MODE
            | 1 << OPT_BIT_LDS_AUTO_TRIM
            | 3 << OPT_SHIFT_LDS_AUTO_TRIM_WHY
            | 7 << OPT_SHIFT_CONST_LEARN_WHY;
        let live = 1 << BIT_LIBRARY | 1 << BIT_PRE_HOST_AMD;
        let known = ALL | 1 << BIT_LIBRARY | 1 << BIT_PRE_HOST_AMD;
        let e = [ev(1, EventKind::SubmitShape, AUX_AMD, [live, known, opt, 0])];
        let what = &submit_suspects(&view(&e))[0].what;
        for s in [
            "CMAC_TUNE on (switch), mode saved",
            "CMAC_LDS_AUTO_TRIM on (AMD default)",
            "CMAC_CONST_LEARN off (awaiting its gate)",
            "CMAC_LIBRARY on",
            "the settings saw an AMD card before the host: yes",
        ] {
            assert!(what.contains(s), "{s}: {what}");
        }
        assert!(!what.contains("CMAC_LIBRARY_PREFETCH"), "not read: not said");
        assert!(!what.contains("CMAC_NVIDIA_NEW_WORK"), "{what}");
        let lines: Vec<String> = suspects(&e[0], &no_meta).into_iter().map(|s| s.line).collect();
        assert_eq!(lines, ["CMAC_TUNE=0", "CMAC_LDS_AUTO_TRIM=0", "CMAC_SHADER_OPT=0"]);
        // NVIDIA with every part off: why 1 on each, nothing a suspect.
        let nv = 1 << OPT_SHIFT_TUNE_WHY | 1 << OPT_SHIFT_LDS_AUTO_TRIM_WHY | 1 << OPT_SHIFT_CONST_LEARN_WHY;
        let e = [ev(1, EventKind::SubmitShape, 0, [0, ALL, nv, 0])];
        assert!(submit_suspects(&view(&e))[0].what.contains("CMAC_TUNE off (not AMD (NVIDIA: off until tested))"));
        assert!(suspects(&e[0], &no_meta).is_empty());
        // `CMAC_NVIDIA_NEW_WORK=1`: said.
        let e = [ev(1, EventKind::SubmitShape, 0, [0, ALL, nv | 1 << OPT_BIT_NVIDIA_NEW_WORK, 0])];
        assert!(submit_suspects(&view(&e))[0].what.contains("CMAC_NVIDIA_NEW_WORK on"));
    }

    /// The pixel tuning's bits 56-59 (plan §5b): stated with its why, and a suspect when on
    /// (named before `CMAC_TUNE`, whose part it rides on). Off on NVIDIA: why 1, no suspect.
    #[test]
    fn the_pixel_tuning_bits_are_read() {
        let on = 1 << OPT_BIT_TUNE | 2 << OPT_SHIFT_TUNE_WHY | 1 << OPT_BIT_TUNE_DRAWS | 2 << OPT_SHIFT_TUNE_DRAWS_WHY;
        let e = [ev(1, EventKind::SubmitShape, AUX_AMD, [0, ALL, on, 0])];
        let what = &submit_suspects(&view(&e))[0].what;
        assert!(what.contains("CMAC_TUNE_DRAWS on (switch)"), "{what}");
        let lines: Vec<String> = suspects(&e[0], &no_meta).into_iter().map(|s| s.line).collect();
        assert_eq!(lines, ["CMAC_TUNE_DRAWS=0", "CMAC_TUNE=0"]);
        // On by "Tune my PC" (bit 62, 2026-12-24): said so, still a suspect with its way off.
        let by_session = on | 3 << OPT_SHIFT_TUNE_MODE | 1 << OPT_BIT_DRAWS_BY_SESSION;
        let e = [ev(1, EventKind::SubmitShape, AUX_AMD, [0, ALL, by_session, 0])];
        let what = &submit_suspects(&view(&e))[0].what;
        assert!(what.contains("CMAC_TUNE_DRAWS on (on by the Tune my PC session)"), "{what}");
        assert!(what.contains("CMAC_TUNE on (switch), mode session"), "{what}: the tuning's own why stays");
        let lines: Vec<String> = suspects(&e[0], &no_meta).into_iter().map(|s| s.line).collect();
        assert_eq!(lines, ["CMAC_TUNE_DRAWS=0", "CMAC_TUNE=0"]);
        assert_eq!(learn_why(9), "on by the Tune my PC session");
        let held = 7 << OPT_SHIFT_TUNE_DRAWS_WHY;
        let what = &submit_suspects(&view(&[ev(1, EventKind::SubmitShape, AUX_AMD, [0, ALL, held, 0])]))[0].what;
        assert!(what.contains("CMAC_TUNE_DRAWS off (awaiting its gate)"), "{what}");
        let nv = 1 << OPT_SHIFT_TUNE_DRAWS_WHY;
        let e = [ev(1, EventKind::SubmitShape, 0, [0, ALL, nv, 0])];
        assert!(submit_suspects(&view(&e))[0].what.contains("CMAC_TUNE_DRAWS off (not AMD"));
        assert!(suspects(&e[0], &no_meta).is_empty());
    }

    /// Review waves 0-2 (shape.rs:137, new_work.rs:246): the toggle's bits 60 and 61 are read.
    #[test]
    fn the_adaptive_engine_bits_are_read() {
        let nv = 1 << OPT_SHIFT_TUNE_WHY | 1 << OPT_SHIFT_LDS_AUTO_TRIM_WHY | 1 << OPT_SHIFT_CONST_LEARN_WHY;
        let off = 2 << OPT_SHIFT_TUNE_WHY | 2 << OPT_SHIFT_LDS_AUTO_TRIM_WHY | 2 << OPT_SHIFT_CONST_LEARN_WHY | 1 << OPT_BIT_ADAPTIVE_OFF;
        let what = &submit_suspects(&view(&[ev(1, EventKind::SubmitShape, AUX_AMD, [0, ALL, off, 0])]))[0].what;
        assert!(what.contains("CMAC_TUNE off (Adaptive Engine off)"), "{what}");
        assert!(what.contains("CMAC_ADAPTIVE off"), "{what}");
        assert_eq!(learn_why(8), "Adaptive Engine off");
        let on = 1 << OPT_BIT_TUNE | 4 << OPT_SHIFT_TUNE_WHY | 1 << OPT_BIT_ADAPTIVE_ON;
        let what = &submit_suspects(&view(&[ev(1, EventKind::SubmitShape, 0, [0, ALL, on, 0])]))[0].what;
        assert!(what.contains("CMAC_TUNE on (Adaptive Engine on, as CMAC_NVIDIA_NEW_WORK)"), "{what}");
        assert!(!what.contains("CMAC_NVIDIA_NEW_WORK on"), "{what}");
        // Neither bit: as before.
        let what = &submit_suspects(&view(&[ev(1, EventKind::SubmitShape, 0, [0, ALL, nv, 0])]))[0].what;
        assert!(!what.contains("CMAC_ADAPTIVE"), "{what}");
    }

    #[test]
    fn an_older_event_reads_as_before() {
        // Bits 41-60 and 12-15 all 0 (v2.2.1's engine): no learning line at all.
        let e = [ev(1, EventKind::SubmitShape, AUX_AMD, [0, ALL, AMD_SHADER_OPT, 0])];
        let what = &submit_suspects(&view(&e))[0].what;
        for s in ["CMAC_TUNE", "CMAC_LDS_AUTO_TRIM", "CMAC_CONST_LEARN", "CMAC_LIBRARY", "NVIDIA_NEW_WORK", "before the host"] {
            assert!(!what.contains(s), "{s}: {what}");
        }
        assert_eq!(learn_why(0), "not read");
        assert_eq!(tune_mode(0), "not read");
    }

    #[test]
    fn with_dred_the_lines_carry_no_dred_and_without_a_loss_it_is_info() {
        let e = [
            ev(1, EventKind::SubmitShape, AUX_AMD, [1 << 2, ALL, 0, 0]),
            ev(2, EventKind::DeviceLostDred, 0, [0, 0x1000, 3, 1]),
        ];
        let v = submit_suspects(&view(&e));
        assert_eq!(v[0].next, ["CMAC_HEAP_FEED_EARLY=0"]);
        assert!(v[0].missing.is_empty());
        let v = submit_suspects(&view(&e[..1]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].next.is_empty());
        assert_eq!(v[0].key, "gpu:submit_shape");
    }
}
