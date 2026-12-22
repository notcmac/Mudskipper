//! Plan G1, the `off` reading (2026-12-19): the on/off switches set at the
//! run's start to a value their reader took as on before the fix and as off
//! since (event 250, `switch_meaning`, the GPU crate's `switch`).
//!
//! A warning names them, so a run compared with one from before the fix is
//! not taken for the same settings: `MUD_SHADER_COSTS=off` turned the
//! per-draw card timing on before (about 0.6 ms a frame), and
//! `MUD_VRAM_OTHERS=off` the memory walk (a 4.6 ms hitch at each budget
//! change).

use super::{Severity, Verdict, View};
use crate::schema::EventKind;

pub fn switch_meaning(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::SwitchMeaning).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let named: Vec<String> = events
        .iter()
        .map(|e| {
            let name = view.string(crate::schema::StrId(e.text)).unwrap_or("?");
            let value = view.note(e.id).unwrap_or("");
            format!("{name}={value:?}")
        })
        .collect();
    let mut v = Verdict::new(
        Severity::Warning,
        format!("{} switch(es) now read as off where they read as on before the 2026-12-19 fix: {}", named.len(), named.join(", ")),
    );
    v.what = format!(
        "Set at the start to off, 0, false, no or an empty value (letter case and spaces ignored): {}. Each is off in this \
         run; a run from before 2026-12-19 with the same text had it on.",
        named.join(", ")
    );
    v.cause = "plan G1: the switch readers took any value but `0` (some any value at all) as on".into();
    v.next.push("compare with runs from before the fix only with these switches named as on (`=1`) or removed".into());
    v.confidence = 1.0;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = events.iter().map(|e| e.id).collect();
    v.key = "gpu:switch_meaning".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::schema::EventRec;

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_the_event() {
        assert!(switch_meaning(&view(&[])).is_empty());
    }

    #[test]
    fn a_changed_switch_is_warned() {
        let e = [EventRec { id: 3, us: 10, frame: 0, kind: EventKind::SwitchMeaning as u16, p: [3, 0, 0, 0], ..Default::default() }];
        let v = switch_meaning(&view(&e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.starts_with("1 switch(es) now read as off"), "{}", v[0].title);
        assert_eq!(v[0].events, vec![3]);
    }
}
