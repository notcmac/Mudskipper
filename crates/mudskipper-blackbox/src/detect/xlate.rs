//! Lane r-xlate (2026-12-22): verdicts on the translator's per-program rules
//! (`mudskipper_shader::emit::program_rules`, ported from larp-more-better
//! v0.8.1).
//!
//! - `xlate_rules` (486), from events 600 and 601: which rules are on, how
//!   many of their programs the run used, and of the translations made with a
//!   rule on, how many it changed; warns where a rule on translated its
//!   program and changed nothing (its words were not the title's: left out).
//! - `xlate_water_rayid` (487), from event 602: the water resolve's ray-id
//!   guard kept with its ten loads, or refused; warns on a refusal.
//! - `xlate_rules_unseen` (488), from event 600: rules on whose programs the
//!   run never used (nothing for them to act on: the scene had none, or the
//!   title's programs differ from the keys); Info.

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{EventKind, EventRec};

/// The rules by bit, as event 600's `on` has them.
const NAMES: [&str; 5] = [
    "swizzle_exec (MUD_SWIZZLE_EXEC)",
    "water ray-id guard (MUD_WATER_RESOLVE_RAYID)",
    "decal finite maths (MUD_DECAL_FINITE)",
    "water volumetrics seed (MUD_WATER_TV_SEED)",
    "tile loop clamp (MUD_TILE_BALANCE_CLAMP)",
];

/// The cited events' ids: the first eight.
fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

/// Per rule from event 600: (on, programs used).
fn seen(e: &EventRec) -> [(bool, u64); 5] {
    let s = unpack_u16x4(e.p[1]);
    let more = unpack_u16x4(e.p[2]);
    std::array::from_fn(|r| (e.p[0] >> r & 1 != 0, if r < 4 { s[r] } else { more[0] }))
}

/// Per rule from event 601: (translated, changed, places).
fn made(e: &EventRec) -> [(u64, u64, u64); 5] {
    let (t, c, s, tile) = (unpack_u16x4(e.p[0]), unpack_u16x4(e.p[1]), unpack_u16x4(e.p[2]), unpack_u16x4(e.p[3]));
    std::array::from_fn(|r| if r < 4 { (t[r], c[r], s[r]) } else { (tile[0], tile[1], tile[2]) })
}

/// `xlate_rules` (486).
pub fn xlate_rules(view: &View<'_>) -> Vec<Verdict> {
    let rules: Vec<&EventRec> = view.events_of(EventKind::XlateRules).collect();
    let Some(last) = rules.last() else { return Vec::new() };
    let made_events: Vec<&EventRec> = view.events_of(EventKind::XlateRulesMade).collect();
    let made = made_events.last().map_or([(0, 0, 0); 5], |e| made(e));
    let seen = seen(last);
    let version = last.p[0] >> 32;
    let mut parts = Vec::new();
    let mut idle = Vec::new();
    for (r, name) in NAMES.iter().enumerate() {
        let (on, used) = seen[r];
        let (translated, changed, places) = made[r];
        if !on {
            parts.push(format!("{name} off"));
            continue;
        }
        parts.push(format!("{name} ON: {used} programs used, {translated} translated, {changed} changed ({places} places)"));
        if translated > changed {
            idle.push(*name);
        }
    }
    let mut v = Verdict::new(
        if idle.is_empty() { Severity::Info } else { Severity::Warning },
        format!("Translator per-program rules (translator {version}): {}", parts.join("; ")),
    );
    v.what = "A few named programs get a rule of their own in the translation (ported from larp-more-better v0.8.1), each \
              behind its switch. Translations are counted when made; a warm shader cache serves them without translating, \
              so 'translated' counts only this run's misses."
        .into();
    v.cause = if idle.is_empty() {
        "each rule on changed every program of its own it translated".into()
    } else {
        format!(
            "{} translated its program and changed nothing: the words it replaces are not the title's here (left out), \
             or the form our lowering takes differs",
            idle.join(", ")
        )
    };
    if !idle.is_empty() {
        v.next.push("look for the program's hash in the log's 'shader translated' lines and compare its code with the rule's offsets".into());
    }
    v.confidence = 0.8;
    let mut cited = rules.clone();
    cited.extend(made_events.iter().copied());
    cited.sort_by_key(|e| e.id);
    cite(&mut v, &cited);
    v.key = "shader:xlate_rules".into();
    vec![v]
}

/// `xlate_water_rayid` (487).
pub fn xlate_water_rayid(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::XlateWaterRayid).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let [kept, refused] = unpack_u32x2(last.p[0]);
    let (found, expected) = (last.p[1], last.p[2]);
    let mut v = Verdict::new(
        if refused > 0 { Severity::Warning } else { Severity::Info },
        format!(
            "Water reflections' ray-id guard (MUD_WATER_RESOLVE_RAYID): {kept} translations with all {expected} fallback \
             loads guarded, {refused} refused (found {found} of {expected} the last time)"
        ),
    );
    v.what = "The water resolve's ten fallback taps take radiance only where the ray id (bit 29 clear) holds a ray. The \
              rule finds its loads by their offsets; with other than ten it refuses itself and the program is translated \
              without it."
        .into();
    v.cause = if refused > 0 {
        "the program's loads are not where the rule expects them (another build of the program, or a descriptor read \
         another way): the guard is off for it"
            .into()
    } else {
        "the guard placed whole".into()
    };
    v.confidence = 0.85;
    cite(&mut v, &events);
    v.key = "shader:xlate_water_rayid".into();
    vec![v]
}

/// `xlate_rules_unseen` (488).
pub fn xlate_rules_unseen(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::XlateRules).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let unseen: Vec<&str> =
        seen(last).iter().zip(NAMES).filter(|((on, used), _)| *on && *used == 0).map(|(_, n)| n).collect();
    if unseen.is_empty() {
        return Vec::new();
    }
    let mut v = Verdict::new(
        Severity::Info,
        format!("Translator rules on with none of their programs used this run: {}", unseen.join(", ")),
    );
    v.what = "A rule acts only on its own programs, by their hash. None of these rules' programs was made or served this run."
        .into();
    v.cause = "the run's scenes had none of them (water, decals, RT shadow tiles), or the title's programs differ from the keys".into();
    v.next.push("for a rule meant to be tested, stand where its programs run (water for the water rules)".into());
    v.confidence = 0.6;
    cite(&mut v, &events);
    v.key = "shader:xlate_rules_unseen".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn ev(id: u64, kind: EventKind, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1_000_000, frame: (id * 60) as u32, kind: kind as u16, aux: 60, p, ..Default::default() }
    }

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    fn rules(on: u64, seen: [u64; 5]) -> EventRec {
        ev(
            1,
            EventKind::XlateRules,
            [on | 14 << 32, pack_u16x4(seen[0], seen[1], seen[2], seen[3]), pack_u16x4(seen[4], 0, 0, 0), pack_u16x4(1, 1, 2, 3)],
        )
    }

    #[test]
    fn nothing_without_events() {
        assert!(xlate_rules(&view(&[])).is_empty());
        assert!(xlate_water_rayid(&view(&[])).is_empty());
        assert!(xlate_rules_unseen(&view(&[])).is_empty());
    }

    #[test]
    fn the_rules_are_told_and_a_rule_that_changed_nothing_warns() {
        let ok = [
            rules(0b1_1001, [1, 0, 0, 3, 1]),
            ev(2, EventKind::XlateRulesMade, [pack_u16x4(1, 0, 0, 3), pack_u16x4(1, 0, 0, 3), pack_u16x4(2, 0, 0, 4), pack_u16x4(1, 1, 1, 0)]),
        ];
        let v = xlate_rules(&view(&ok));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info), "{}", v[0].title);
        assert!(v[0].title.contains("translator 14"), "{}", v[0].title);
        assert!(v[0].title.contains("swizzle_exec (MUD_SWIZZLE_EXEC) ON: 1 programs used, 1 translated, 1 changed (2 places)"), "{}", v[0].title);
        assert!(v[0].title.contains("decal finite maths (MUD_DECAL_FINITE) off"), "{}", v[0].title);
        assert!(v[0].title.contains("tile loop clamp (MUD_TILE_BALANCE_CLAMP) ON: 1 programs used, 1 translated, 1 changed (1 places)"), "{}", v[0].title);
        let idle = [rules(1 << 4, [0, 0, 0, 0, 1]), ev(2, EventKind::XlateRulesMade, [0, 0, 0, pack_u16x4(1, 0, 0, 0)])];
        let v = xlate_rules(&view(&idle));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].cause.contains("tile loop clamp"), "{}", v[0].cause);
        // only the first event (a warm cache: nothing made): Info
        let warm = [rules(1, [1, 0, 0, 0, 0])];
        assert_eq!(xlate_rules(&view(&warm))[0].severity, Severity::Info);
    }

    #[test]
    fn a_refused_water_guard_warns() {
        let kept = [ev(1, EventKind::XlateWaterRayid, [pack_u32x2(1, 0), 10, 10, 0])];
        let v = xlate_water_rayid(&view(&kept));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("1 translations with all 10 fallback loads guarded, 0 refused"), "{}", v[0].title);
        let refused = [ev(1, EventKind::XlateWaterRayid, [pack_u32x2(0, 1), 7, 10, 0])];
        let v = xlate_water_rayid(&view(&refused));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("found 7 of 10"), "{}", v[0].title);
    }

    #[test]
    fn rules_on_without_their_programs_are_named() {
        let v = xlate_rules_unseen(&view(&[rules(0b0_0011, [1, 0, 0, 0, 0])]));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        assert!(v[0].title.contains("water ray-id guard") && !v[0].title.contains("swizzle"), "{}", v[0].title);
        assert!(xlate_rules_unseen(&view(&[rules(1, [1, 0, 0, 0, 0])])).is_empty());
    }
}
