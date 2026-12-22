//! Ray tracing as the sole path (plan stage 6, 2026-12-18): the run's
//! ray-tracing test switches and skip safeties.
//!
//! With ray tracing on every part is traced (`MUD_RT_PARTS` unset: all), the
//! stand-ins never light and the reflections' trace is not left out. A few
//! switches still change that, kept for splitting and crash isolation only:
//! [`TEST`] makes programs skip, trace the empty top level, leave a part
//! untraced or the reflections' trace out; [`SAFETIES`] are on by default and
//! keep a dispatch from tracing a structure not built yet (tracing an unbuilt
//! top level lost the card once). [`test_switches`] names any of them set in
//! a run with ray tracing on, so a drive's pictures and speed are not taken
//! for the sole-RT mode's by mistake.

use super::{Severity, Verdict, View};

/// The test switches: (name, what it does when set).
pub const TEST: [(&str, &str); 9] = [
    ("MUD_RT_PARTS", "traces only the parts named (unset: all)"),
    ("MUD_RT_DISPATCH_SKIP", "skips the replaced programs named"),
    ("MUD_RT_MISS_ONLY", "binds the empty top level to the programs named: every ray a miss"),
    ("MUD_RT_MISS_VIEWS", "binds the empty top level to the views named"),
    ("MUD_RT_MISS_VIEWS_B", "binds the empty top level to the second views named"),
    ("MUD_RT_REPLACE_SKIP", "keeps the translation of the programs named in place of their replacement"),
    ("MUD_RT_SKIP_WALKERS", "skips the programs that walk structure memory without a replacement"),
    ("MUD_RT_WALK_OFF", "answers every node test with a miss (a measurement)"),
    ("MUD_REFLECT_SSR_ONLY", "leaves the reflections' trace out of the translation (screen-space only)"),
];

/// The skip safeties, on unless off (`0`, `off`, `false`, `no` or empty, [`crate::says_off`]): (name, what turning it off risks).
pub const SAFETIES: [(&str, &str); 3] = [
    ("MUD_RT_SKIP_UNTIL_BUILT", "programs trace before any structure is built (the card was lost so once)"),
    ("MUD_RT_DROP_UNBUILT", "programs trace top levels not built yet (the card was lost so once)"),
    ("MUD_RT_HOLD_REPLACED", "replaced structures are freed while the card may still walk them (on by default since 2026-12-19)"),
];

/// Whether a test switch's `value` changes anything: set, and not one of
/// the words that leave it at its default (`MUD_RT_PARTS`: every part).
fn test_set(name: &str, value: &str) -> bool {
    let v = value.trim().to_ascii_lowercase();
    if name == "MUD_RT_PARTS" {
        return !v.is_empty() && !matches!(v.as_str(), "all" | "1" | "on");
    }
    !crate::says_off(&v)
}

/// The switches of [`TEST`] and [`SAFETIES`] that `get` (a switch's value in
/// the run, `None` unset) shows away from the sole-RT mode: (name, value,
/// what it does).
pub fn away(get: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, String, &'static str)> {
    let tests = TEST.iter().filter_map(|&(n, what)| get(n).filter(|v| test_set(n, v)).map(|v| (n, v, what)));
    let safeties = SAFETIES.iter().filter_map(|&(n, what)| get(n).filter(|v| crate::says_off(v)).map(|v| (n, v, what)));
    tests.chain(safeties).collect()
}

/// Switches retired with stage 6 that a run may still set (an old Extra
/// box): (name, why it does nothing now).
pub const RETIRED: [(&str, &str); 1] = [(
    "MUD_RT_UNTRACED_SHADOWS",
    "retired 2026-12-18 (plan stage 6): it acted only with the shadows untraced; ray tracing on traces them always, so it does nothing",
)];

/// The switches of [`RETIRED`] `get` shows set: (name, value, why).
pub fn retired(get: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, String, &'static str)> {
    RETIRED.iter().filter_map(|&(n, why)| get(n).map(|v| (n, v, why))).collect()
}

/// A run with host ray tracing asked (`MUD_RT_HOST=1`) and any switch of
/// [`away`] or [`retired`] set.
pub fn test_switches(view: &View<'_>) -> Vec<Verdict> {
    if view.switch("MUD_RT_HOST").is_none_or(|v| v.trim() != "1") {
        return Vec::new();
    }
    let found = away(|n| view.switch(n));
    let gone = retired(|n| view.switch(n));
    if found.is_empty() && gone.is_empty() {
        return Vec::new();
    }
    let all: Vec<&(&str, String, &str)> = found.iter().chain(&gone).collect();
    let names: Vec<String> = all.iter().map(|(n, v, _)| format!("{n}={v}")).collect();
    let mut v = if found.is_empty() {
        Verdict::new(Severity::Info, format!("Retired ray-tracing switches set ({}): they do nothing", gone.len()))
    } else {
        Verdict::new(Severity::Warning, format!("Ray-tracing test switches set ({}): not the sole-RT mode", found.len()))
    };
    v.what = format!(
        "With ray tracing on, set: {}.",
        all.iter().map(|(n, val, what)| format!("{n}={val} ({what})")).collect::<Vec<_>>().join("; ")
    );
    v.cause = if found.is_empty() {
        "an Extra box kept from before stage 6".into()
    } else {
        "test or safety switches typed for a split or crash test; the picture and speed are not those of full ray tracing".into()
    };
    v.confidence = 1.0;
    if let (Some(a), Some(b)) = (view.frames.first(), view.frames.last()) {
        v.frames = (a.frame(), b.frame());
        v.us = (a.time_us(), b.time_us());
    }
    v.next.push(format!("Unset {} for a drive meant to judge ray tracing", names.join(", ")));
    v.key = "rt:test_switches".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(set: &[(&str, &str)]) -> Vec<&'static str> {
        away(|n| set.iter().find(|(k, _)| *k == n).map(|(_, v)| (*v).to_owned())).into_iter().map(|(n, _, _)| n).collect()
    }

    #[test]
    fn nothing_set_is_the_sole_rt_mode() {
        assert!(run(&[]).is_empty());
        // Set to their defaults: nothing.
        assert!(run(&[("MUD_RT_PARTS", "all"), ("MUD_RT_SKIP_UNTIL_BUILT", "1"), ("MUD_RT_WALK_OFF", "0"), ("MUD_REFLECT_SSR_ONLY", "off")]).is_empty());
        assert!(run(&[("MUD_RT_PARTS", " ALL "), ("MUD_RT_DROP_UNBUILT", "1")]).is_empty());
    }

    #[test]
    fn test_switches_and_safeties_off_are_named() {
        assert_eq!(run(&[("MUD_RT_PARTS", "reflect,shadow")]), ["MUD_RT_PARTS"]);
        assert_eq!(run(&[("MUD_RT_DISPATCH_SKIP", "6d7fe7745ab9c6d8"), ("MUD_RT_SKIP_UNTIL_BUILT", "0")]), ["MUD_RT_DISPATCH_SKIP", "MUD_RT_SKIP_UNTIL_BUILT"]);
        assert_eq!(run(&[("MUD_RT_DROP_UNBUILT", "0"), ("MUD_REFLECT_SSR_ONLY", "1")]), ["MUD_REFLECT_SSR_ONLY", "MUD_RT_DROP_UNBUILT"]);
        assert_eq!(run(&[("MUD_RT_HOLD_REPLACED", "0"), ("MUD_RT_SKIP_UNTIL_BUILT", "1")]), ["MUD_RT_HOLD_REPLACED"]);
        assert_eq!(run(&[("MUD_RT_SKIP_WALKERS", "1"), ("MUD_RT_MISS_VIEWS_B", "abc")]), ["MUD_RT_MISS_VIEWS_B", "MUD_RT_SKIP_WALKERS"]);
        // Plan G1 (2026-12-19): `off`, `no` and an empty value turn a safety off as `0` does.
        assert_eq!(run(&[("MUD_RT_DROP_UNBUILT", "")]), ["MUD_RT_DROP_UNBUILT"]);
        assert_eq!(run(&[("MUD_RT_SKIP_UNTIL_BUILT", "off"), ("MUD_RT_HOLD_REPLACED", "No")]), ["MUD_RT_SKIP_UNTIL_BUILT", "MUD_RT_HOLD_REPLACED"]);
    }

    #[test]
    fn no_verdict_without_switches_known() {
        let v = View { frames: &[], events: &[], history: &[], source: crate::detect::Source::None, online: false };
        assert!(test_switches(&v).is_empty());
    }

    #[test]
    fn retired_switches_are_named_apart() {
        let get = |n: &str| (n == "MUD_RT_UNTRACED_SHADOWS").then(|| "1".to_owned());
        assert_eq!(retired(get).into_iter().map(|(n, _, _)| n).collect::<Vec<_>>(), ["MUD_RT_UNTRACED_SHADOWS"]);
        assert!(away(get).is_empty());
    }
}
