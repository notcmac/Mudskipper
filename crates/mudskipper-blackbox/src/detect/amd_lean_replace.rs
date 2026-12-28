//! Cut plan X8 / P11-K10 (2026-12-25): the CMAC engine's register-lean AMD replacement builds
//! (`CMAC_AMD_LEAN_REPLACE`, `amd-lean/`), from its `amd_lean_replace` events (984): which named
//! programs run their lean build, and which the switch names but run their own build (so an
//! off/on pair of them measures nothing).

use super::{Severity, Verdict, View};
use crate::schema::{EventKind, EventRec};

/// One verdict: info with the programs taken, or a warning naming those not taken.
pub fn amd_lean_replace(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::AmdLeanReplace).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let why = |code: u64| match code {
        2 => "no lean build of it",
        3 => "no replacement of it in the folder",
        4 => "no usable lean build",
        5 => "other bindings",
        _ => "unknown",
    };
    let taken: Vec<String> = events.iter().filter(|e| e.p[1] == 1).map(|e| format!("{:016x}", e.p[0])).collect();
    let missed: Vec<String> =
        events.iter().filter(|e| e.p[1] != 1).map(|e| format!("{:016x} ({})", e.p[0], why(e.p[1]))).collect();
    let warn = !missed.is_empty();
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!("register-lean AMD builds (X8): {} taken, {} named but not taken", taken.len(), missed.len()),
    );
    v.what = format!(
        "Taken: {}. Not taken: {}.",
        if taken.is_empty() { "none".to_owned() } else { taken.join(", ") },
        if missed.is_empty() { "none".to_owned() } else { missed.join(", ") }
    );
    v.cause = if warn {
        "CMAC_AMD_LEAN_REPLACE names a program whose lean build did not load: that program ran its own build".into()
    } else {
        "the named programs ran their lean builds (the same operations in the same order, fewer registers)".into()
    };
    v.confidence = 0.9;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    if warn {
        v.next.push("rebuild cmac so target/shader-replace/amd-lean holds the build, or drop the hash from the switch".into());
    }
    v.key = "speed:amd_lean_replace".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;

    fn rec(id: u64, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1000, frame: id as u32, kind: EventKind::AmdLeanReplace as u16, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> Vec<Verdict> {
        amd_lean_replace(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn a_taken_build_is_info() {
        let v = view(&[rec(1, [0x6f22_5b64_1c5b_0708, 1, 40_000, 1])]);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("1 taken, 0 named but not taken"), "{}", v[0].title);
        assert!(v[0].what.contains("6f225b641c5b0708"), "{}", v[0].what);
    }

    #[test]
    fn a_named_program_not_taken_warns() {
        let v = view(&[rec(1, [0x6f22_5b64_1c5b_0708, 1, 40_000, 2]), rec(2, [0x0123_4567_89ab_cdef, 2, 0, 2])]);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].what.contains("0123456789abcdef (no lean build of it)"), "{}", v[0].what);
    }

    #[test]
    fn nothing_says_nothing() {
        assert!(view(&[]).is_empty());
    }
}
