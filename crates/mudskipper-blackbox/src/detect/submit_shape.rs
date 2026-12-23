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
