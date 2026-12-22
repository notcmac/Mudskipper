//! `data_null` (2026-12-18): data-format slots that still read zeros (a null
//! view: black, or a lookup read as nothing) while their textures waited,
//! from the [`EventKind::DataStand`] tallies of the GPU crate's
//! `MUD_DATA_STAND`. A warning when any were left null; otherwise a line of
//! what the switch did (stand-ins given, previous views kept), so the
//! report shows it.

use super::{Severity, Step, Verdict, View};
use crate::payload::data_stand::NAMES;
use crate::schema::EventKind;

/// The detector.
pub fn data_nulls(view: &View<'_>) -> Vec<Verdict> {
    let tallies: Vec<_> = view.events_of(EventKind::DataStand).collect();
    if tallies.is_empty() {
        return Vec::new();
    }
    let given: u64 = tallies.iter().map(|e| e.p[0]).sum();
    let kept: u64 = tallies.iter().map(|e| e.p[1]).sum();
    let nulls: u64 = tallies.iter().map(|e| e.p[2]).sum();
    let with_nulls: Vec<_> = tallies.iter().filter(|e| e.p[2] > 0).collect();
    let reasons = with_nulls.iter().fold(0u16, |bits, e| bits | e.aux);
    let why: Vec<&str> = NAMES.iter().enumerate().filter(|(i, _)| reasons & 1 << i != 0).map(|(_, n)| *n).collect();
    let first = tallies.first().map_or((0, 0), |e| (e.us, u64::from(e.frame)));
    let last = tallies.last().map_or((0, 0), |e| (e.us, u64::from(e.frame)));
    let mut v = if nulls > 0 {
        let worst = with_nulls.iter().max_by_key(|e| e.p[2]).map_or(0, |e| e.p[2]);
        let sev = if nulls >= 100 || worst >= 20 { Severity::Problem } else { Severity::Warning };
        let mut v = Verdict::new(sev, format!("{nulls} data-format slots read zeros (black) while their textures waited"));
        v.cause = format!("no stand-in was given: {}", if why.is_empty() { "reason not recorded".to_string() } else { why.join(", ") });
        v.confidence = 0.8;
        v.frames = (with_nulls[0].frame.into(), with_nulls[with_nulls.len() - 1].frame.into());
        v.us = (with_nulls[0].us, with_nulls[with_nulls.len() - 1].us);
        for e in with_nulls.iter().take(8) {
            v.events.push(e.id);
            v.steps.push(Step {
                us: e.us,
                frame: e.frame.into(),
                text: format!("{} left null, the last of format {} dimension {}", e.p[2], e.p[3] & 0xFFFF, e.p[3] >> 16),
            });
        }
        if reasons & crate::payload::data_stand::OFF != 0 {
            v.next.push("MUD_DATA_STAND was 0: leave it unset (on) so waiting data slots get a stand-in of their own format".into());
        }
        if reasons & !crate::payload::data_stand::OFF != 0 {
            v.next.push("The formats or dimensions above have no stand-in: add them to descriptor/host/data_stand.rs FORMATS, or keep their previous view".into());
        }
        v
    } else {
        let mut v = Verdict::new(Severity::Info, "Data-format slots that waited were given stand-ins, none read zeros");
        v.cause = "MUD_DATA_STAND kept their previous view or gave a stand-in of their own format".into();
        v.confidence = 0.9;
        v.frames = (first.1, last.1);
        v.us = (first.0, last.0);
        v
    };
    v.what = format!(
        "Data-format slots that waited for their texture: {given} given a stand-in of their own format, {kept} kept their previous view \
         of another data format of the same dimension and kind of number, {nulls} left null ({} tallies).",
        tallies.len()
    );
    v.key = if nulls > 0 { "texture:data_null".into() } else { "texture:data_stand".into() };
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::data_stand::{FORMAT, OFF};
    use crate::schema::EventRec;

    fn tally(id: u64, us: u64, frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us, frame, kind: EventKind::DataStand as u16, aux, p, ..EventRec::default() }
    }

    fn run(e: &[EventRec]) -> Vec<Verdict> {
        data_nulls(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn nothing_without_tallies() {
        assert!(run(&[]).is_empty());
    }

    #[test]
    fn nulls_left_are_a_problem_with_their_reasons() {
        // 34 | 8 << 16: R16G16_FLOAT 3D.
        let e = [
            tally(1, 1_000_000, 60, 0, [40, 3, 0, 0]),
            tally(2, 2_000_000, 120, OFF, [0, 0, 25, 34 | 8 << 16]),
            tally(3, 3_000_000, 180, FORMAT, [5, 0, 2, 40 | 4 << 16]),
        ];
        let v = run(&e);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Problem);
        assert!(v[0].title.starts_with("27 data-format slots"), "{}", v[0].title);
        assert!(v[0].cause.contains("switch off") && v[0].cause.contains("format"), "{}", v[0].cause);
        assert!(v[0].steps[0].text.contains("format 34 dimension 8"), "{}", v[0].steps[0].text);
        assert!(v[0].what.contains("45 given") && v[0].what.contains("3 kept"), "{}", v[0].what);
        assert_eq!(v[0].events, vec![2, 3]);
        assert_eq!(v[0].frames, (120, 180));
        assert_eq!(v[0].next.len(), 2);
    }

    #[test]
    fn a_run_without_nulls_says_what_the_switch_did() {
        let v = run(&[tally(1, 1_000_000, 60, 0, [12, 4, 0, 0])]);
        assert_eq!(v[0].severity, Severity::Info);
        assert_eq!(v[0].key, "texture:data_stand");
        assert!(v[0].what.contains("12 given"));
    }
}
