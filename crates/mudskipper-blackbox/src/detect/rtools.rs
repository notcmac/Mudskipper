//! Lane r-tools (2026-12-22): measurement verdicts (events 625-631,
//! `crate::stamps`).
//!
//! - `build_stamp` (511), from event 625: the exe's CPU level, LTO,
//!   profile, PGO and commit; warns "this build is plain x86-64, not
//!   x86-64-v3 (cargo build-release)" and, apart, on the Power Saver plan.
//! - `rt_state` (512), from events 626 and 627: the title's RT levels, the
//!   live tuning globals against the console's stock values, the RT
//!   replacement set; verdict stock / tuned / raised.
//! - `texture_detail` (513), from events 628 and 629: the streaming levels
//!   in force, time to sharp, textures shown in part over 5 s.
//! - `mip_churn` (514), from event 630: the pager's mip ranges handed out
//!   and given back a second, by site, and how soon and whether ever
//!   swapped in they went back.
//! - `mip_top` (515), from event 631: the texinfos handed out most.

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{EventKind, EventRec};
use crate::stamps;

fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

/// `build_stamp` (511).
pub fn build_stamp(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::BuildStamp).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let [flags, commit, system, version] = last.p;
    let profile = view.string(last.text_id()).unwrap_or("?");
    let [major, minor, patch, _] = unpack_u16x4(version);
    let plain = flags & stamps::build::V3 == 0;
    let line = stamps::build_line(flags, profile, commit, &format!("{major}.{minor}.{patch}"), system);
    let mut out = Vec::new();
    let mut v = Verdict::new(
        if plain { Severity::Warning } else { Severity::Info },
        if plain {
            format!("this build is plain x86-64, not x86-64-v3 (cargo build-release): {line}")
        } else {
            line.trim_start_matches("build stamp: ").to_owned()
        },
    );
    v.what = "What the exe was built as: the CPU level its code may use (x86-64-v3 = AVX2, FMA, BMI2), LTO, the Cargo profile, PGO, \
              the commit; and the system's VBS, HVCI and power plan. Runs compare only like with like."
        .into();
    v.cause = if plain {
        "built without the alias (`cargo build --release` instead of `cargo build-release`): the CPU level is given only there".into()
    } else {
        "the build as intended".into()
    };
    if plain {
        v.next.push("rebuild with `cargo build-release` (or `cargo build-diag`) and run again; do not compare its numbers with a v3 build's".into());
    }
    v.confidence = 0.95;
    cite(&mut v, &events);
    v.key = "build:build_stamp".into();
    out.push(v);
    let (_, _, saver) = stamps::system_of(system);
    if saver == Some(true) {
        let mut w = Verdict::new(Severity::Warning, "Windows' power plan is Power Saver: the CPU's boost is held down, frame times suffer".to_owned());
        w.what = "The active power scheme is Power Saver (the reference launcher's warning, ported).".into();
        w.cause = "the system's power plan".into();
        w.next.push("switch to Balanced or High Performance and run again".into());
        w.confidence = 0.9;
        cite(&mut w, &events);
        w.key = "build:power_saver".into();
        out.push(w);
    }
    out
}

/// `rt_state` (512).
pub fn rt_state(view: &View<'_>) -> Vec<Verdict> {
    let states: Vec<&EventRec> = view.events_of(EventKind::RtState).collect();
    let Some(last) = states.last() else { return Vec::new() };
    let tuning = view.events_of(EventKind::RtTuning).filter(|e| e.us <= last.us + 1_000_000).last();
    let (bits, mismatches, tier, upscale, _) = stamps::rt_verdict_of(last.p[1]);
    let levels = stamps::unpack_u8x8(last.p[0]);
    let g = stamps::rt_globals_of(&last.p, tuning.map(|e| &e.p));
    let set = view.string(last.text_id()).filter(|s| !s.is_empty()).unwrap_or("none (no host RT replacements loaded)");
    let verdict = stamps::rt_verdict_name(bits);
    // A change of verdict across the run (an A/B, a menu change).
    let names: Vec<&str> = states.iter().map(|e| stamps::rt_verdict_name(stamps::rt_verdict_of(e.p[1]).0)).collect();
    let mut seen: Vec<&str> = Vec::new();
    for n in &names {
        if seen.last() != Some(n) {
            seen.push(n);
        }
    }
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "RT picture state: {verdict}{}; levels {}; GI tier {}, SR_UPSCALE {}; replacements {set}",
            if seen.len() > 1 { format!(" (over the run: {})", seen.join(" -> ")) } else { String::new() },
            if bits & stamps::rt::LEVELS != 0 { stamps::rt_levels_text(levels) } else { "not read".into() },
            if tier == 0xFF { "?".to_owned() } else { tier.to_string() },
            upscale
        ),
    );
    v.what = format!(
        "The title's RT levels and its live RT tuning globals as read (every 2 s, an event at each change; {} changes). \
         Stock = the console's levels and the values the reference's stock check expects; tuned = tuning globals differ; \
         raised = levels above the console's or the High row changed. Now: {}. Groups not at stock: {}.",
        states.len().saturating_sub(1),
        if bits & stamps::rt::READ != 0 { stamps::rt_globals_text(&g) } else { "globals not read".into() },
        stamps::rt_groups_text(mismatches)
    );
    v.cause = match verdict {
        "stock" => "ray tracing ran at the console's stock look".into(),
        "not read" => "the title's globals or levels could not be read (another build?)".into(),
        _ => "something changed the title's RT levels or tuning (MUD_TITLE_QUALITY, the menu, a tuning switch)".into(),
    };
    v.confidence = 0.9;
    cite(&mut v, &states);
    v.key = "rt:rt_state".into();
    vec![v]
}

/// `texture_detail` (513).
pub fn texture_detail(view: &View<'_>) -> Vec<Verdict> {
    let levels: Vec<&EventRec> = view.events_of(EventKind::TextureLevels).collect();
    let sharp: Vec<&EventRec> = view.events_of(EventKind::TimeToSharp).collect();
    if levels.is_empty() && sharp.is_empty() {
        return Vec::new();
    }
    let level_text = levels.last().map_or_else(
        || "levels not read".to_owned(),
        |e| {
            let b = stamps::unpack_u8x8(e.p[0]);
            let named: Vec<String> = stamps::TEX_LEVELS
                .iter()
                .zip(b)
                .map(|(n, l)| if l == stamps::UNKNOWN8 { format!("{n}=?") } else { format!("{n}={l}") })
                .collect();
            let [lod, manual] = stamps::unpack_f32x2(e.p[1]);
            let [bias, distance] = stamps::unpack_f32x2(e.p[2]);
            let [limit, width] = unpack_u32x2(e.p[3]);
            format!(
                "{}, texLodScaleGlobal={lod}, manualMipBias={manual}; the title's mip bias {bias:.3}, distance scale {distance:.3}, \
                 viewport {width} wide, pool limit {limit} MB",
                named.join(", ")
            )
        },
    );
    let (mut sev, mut sharp_text) = (Severity::Info, "no time to sharp yet".to_owned());
    if let Some(e) = sharp.last() {
        let f = unpack_u16x4(e.p[0]);
        let s = unpack_u16x4(e.p[1]);
        let [full_n, sharper_n] = unpack_u32x2(e.p[2]);
        let [partly, partly_5s] = unpack_u32x2(e.p[3]);
        let slow90 = f[1] == crate::payload::NONE16 || f[1] > 5_000;
        let over_share = if full_n > 0 { f[3] as f64 / full_n as f64 } else { 0.0 };
        if slow90 || over_share > 0.05 || partly_5s > 50 {
            sev = Severity::Warning;
        }
        sharp_text = format!(
            "first viewed in part to shown whole: {full_n}, half {}, 90% {}, 99% {}, {} after more than 5 s; upload to a sharper level \
             shown: {sharper_n}, half {}, 90% {}, 99% {}; shown in part now {partly}, {partly_5s} of them for more than 5 s",
            stamps::bound_text(f[0]),
            stamps::bound_text(f[1]),
            stamps::bound_text(f[2]),
            f[3],
            stamps::bound_text(s[0]),
            stamps::bound_text(s[1]),
            stamps::bound_text(s[2]),
        );
    }
    let mut v = Verdict::new(sev, format!("Texture detail: {sharp_text}"));
    v.what = format!("The title's streaming levels in force: {level_text}. Time to sharp is since the start (GPU crate's texlate).");
    v.cause = if sev == Severity::Warning {
        "textures stay blurry for seconds: 90% over 5 s, more than 5% shown whole only after 5 s, or more than 50 shown in part for over 5 s".into()
    } else {
        "textures sharpen in time".into()
    };
    if sev == Severity::Warning {
        v.next.push("compare texture_levels with a run that looked sharp; look at title_stream's pool and job lists".into());
    }
    v.confidence = 0.75;
    let mut all: Vec<&EventRec> = levels.into_iter().chain(sharp).collect();
    all.sort_by_key(|e| e.us);
    cite(&mut v, &all);
    v.key = "tex:texture_detail".into();
    vec![v]
}

/// `mip_churn` (514).
pub fn mip_churn(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::MipHandouts).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let mut sum = stamps::MipSecond::default();
    let mut seconds = 0u64;
    let mut most = 0u64;
    for e in &events {
        let s = stamps::mip_of(&e.p);
        for i in 0..5 {
            sum.handed[i] += s.handed[i];
        }
        for i in 0..3 {
            sum.given[i] += s.given[i];
        }
        sum.never_swapped += s.never_swapped;
        sum.within_1s += s.within_1s;
        sum.within_5s += s.within_5s;
        sum.live = s.live;
        seconds += u64::from(e.aux & crate::schema::AUX_FRAMES).max(1);
        most = most.max(s.handed_all());
    }
    let per_s = |n: u64| n as f64 / seconds.max(1) as f64;
    let given = sum.given_all().max(1) as f64;
    let share = |n: u64| n as f64 * 100.0 / given;
    let sites: Vec<String> =
        stamps::MIP_SITES.iter().zip(sum.handed).map(|(name, n)| format!("{name} {:.0}/s", per_s(n))).collect();
    let gives: Vec<String> = stamps::MIP_GIVES.iter().zip(sum.given).map(|(name, n)| format!("{name} {:.0}/s", per_s(n))).collect();
    let rate = per_s(sum.handed_all());
    let churn = rate >= 300.0 && (share(sum.within_1s) >= 50.0 || share(sum.never_swapped) >= 50.0);
    let mut v = Verdict::new(
        if churn { Severity::Warning } else { Severity::Info },
        format!(
            "Mip ranges: {rate:.0} handed out a second ({:.0} whole, {:.0} in place; at most {most} in a second), {:.0} given back a second; \
             of those given back {:.0}% never swapped in, {:.0}% within 1 s of their hand-out, {:.0}% within 5 s; {} live at the end",
            per_s(sum.whole()),
            per_s(sum.handed_all() - sum.whole()),
            per_s(sum.given_all()),
            share(sum.never_swapped),
            share(sum.within_1s),
            share(sum.within_5s),
            sum.live
        ),
    );
    v.what = format!(
        "The title's mip residency update hands ranges of the pager's arena out by site: {}; and they come back by: {}. \
         A range never swapped in never became the slot texture's levels (asked and let go before it could be shown).",
        sites.join(", "),
        gives.join(", ")
    );
    v.cause = if churn {
        "a loop of level changes: ranges handed out and given back within a second, or never shown (see mip_top for the texinfos)".into()
    } else {
        "the streaming's normal turnover".into()
    };
    if churn {
        v.next.push("look at mip_top's texinfos: the same few again and again point at levels asked and let go in turn".into());
    }
    v.confidence = 0.7;
    cite(&mut v, &events);
    v.key = "mips:mip_churn".into();
    vec![v]
}

/// `mip_top` (515).
pub fn mip_top(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::MipTop).collect();
    let Some(last) = events.last() else { return Vec::new() };
    // The last window's (rank 1 starts a window).
    let start = events.iter().rposition(|e| unpack_u16x4(e.p[2])[1] == 1).unwrap_or(0);
    let window = &events[start..];
    let seconds = last.p[3].max(1);
    let rows: Vec<String> = window
        .iter()
        .map(|e| {
            let [handed, given] = unpack_u32x2(e.p[1]);
            let [key, rank, whole, never] = unpack_u16x4(e.p[2]);
            format!(
                "#{rank} texinfo {:#x} (class {key:#06x}): {:.1} hand-outs/s ({whole} whole), {given} given back, {never} never swapped in",
                e.p[0],
                handed as f64 / seconds as f64
            )
        })
        .collect();
    let top = window.first().map_or(0, |e| unpack_u32x2(e.p[1])[0]);
    let mut v = Verdict::new(
        Severity::Info,
        format!("Mip ranges handed out most: the top texinfo {:.1} times a second over the last {seconds} s", top as f64 / seconds as f64),
    );
    v.what = rows.join("; ");
    v.cause = "the texinfos the title changes levels of most".into();
    v.confidence = 0.7;
    cite(&mut v, window);
    v.key = "mips:mip_top".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;

    fn ev(kind: EventKind, id: u64, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1_000_000, frame: id as u32, kind: kind as u16, aux, p, ..EventRec::default() }
    }

    fn run(f: fn(&View<'_>) -> Vec<Verdict>, e: &[EventRec]) -> Vec<Verdict> {
        f(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn a_plain_build_is_warned_of() {
        use stamps::build::*;
        let plain = ev(EventKind::BuildStamp, 1, 0, stamps::build_payload(LTO_FAT, 0x15ae877e1234, stamps::system_word(Some(true), Some(true), Some(false)), [0, 9, 0]));
        let v = run(build_stamp, &[plain]);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.starts_with("this build is plain x86-64, not x86-64-v3 (cargo build-release)"), "{}", v[0].title);
        let v3 = ev(EventKind::BuildStamp, 1, 0, stamps::build_payload(V3 | AVX2 | FMA | BMI2 | LTO_FAT, 1, stamps::system_word(None, None, Some(true)), [0, 9, 0]));
        let v = run(build_stamp, &[v3]);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("x86-64-v3"), "{}", v[0].title);
        assert_eq!(v[1].key, "build:power_saver");
        assert!(run(build_stamp, &[]).is_empty());
    }

    #[test]
    fn the_rt_state_says_stock_then_raised() {
        let console = [1, 0, 3, 0, 0, 0, 1, 2];
        let g = stamps::RT_STOCK;
        let w = stamps::rt_verdict_word(true, Some(console), g.mismatches(), 1, 1, stamps::rt::WHY_FIRST);
        let a = ev(EventKind::RtState, 1, 0, stamps::rt_state_payload(console, w, &g));
        let b = ev(EventKind::RtTuning, 2, 0, stamps::rt_tuning_payload(&g));
        let v = run(rt_state, &[a, b]);
        assert_eq!(v.len(), 1);
        assert!(v[0].title.starts_with("RT picture state: stock;"), "{}", v[0].title);
        assert!(v[0].what.contains("screen hysteresis 0.995"), "{}", v[0].what);
        assert!(v[0].what.contains("Groups not at stock: none"), "{}", v[0].what);
        let raised = [1, 3, 3, 0, 0, 0, 1, 2];
        let w2 = stamps::rt_verdict_word(true, Some(raised), 0, 1, 1, stamps::rt::WHY_CHANGE);
        let c = ev(EventKind::RtState, 3, 0, stamps::rt_state_payload(raised, w2, &g));
        let v = run(rt_state, &[a, b, c]);
        assert!(v[0].title.starts_with("RT picture state: raised (over the run: stock -> raised)"), "{}", v[0].title);
    }

    #[test]
    fn slow_sharpening_is_a_warning() {
        let levels = ev(
            EventKind::TextureLevels,
            1,
            0,
            stamps::texture_levels_payload([3, 3, 10, 3, 3, 3, 3, 0], 1.0, 0.0, -1.585, 0.5, 6236, 2560),
        );
        let quick = stamps::Sharp { full: (100, [Some(100), Some(1000), Some(4000)], 1), sharper: (50, [Some(33); 3], 0), partly: (5, 0) };
        let v = run(texture_detail, &[levels, ev(EventKind::TimeToSharp, 2, 0, stamps::sharp_payload(&quick))]);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("textureStreamingQuality=3"), "{}", v[0].what);
        assert!(v[0].title.contains("half <100 ms, 90% <1000 ms"), "{}", v[0].title);
        let slow = stamps::Sharp { full: (100, [Some(4000), Some(16000), Some(u64::MAX)], 30), ..quick };
        let v = run(texture_detail, &[ev(EventKind::TimeToSharp, 2, 0, stamps::sharp_payload(&slow))]);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(run(texture_detail, &[]).is_empty());
    }

    #[test]
    fn mip_churn_and_top() {
        let s = stamps::MipSecond { handed: [100, 0, 0, 900, 20], given: [10, 900, 50], never_swapped: 600, within_1s: 700, within_5s: 900, live: 4000 };
        let e: Vec<EventRec> = (1..=5).map(|i| ev(EventKind::MipHandouts, i, 1, stamps::mip_payload(&s))).collect();
        let v = run(mip_churn, &e);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.starts_with("Mip ranges: 1020 handed out a second (1000 whole, 20 in place"), "{}", v[0].title);
        assert!(v[0].what.contains("whole to whole 900/s"), "{}", v[0].what);
        let calm = stamps::MipSecond { handed: [5, 0, 0, 5, 0], given: [1, 5, 0], ..Default::default() };
        let v = run(mip_churn, &[ev(EventKind::MipHandouts, 1, 1, stamps::mip_payload(&calm))]);
        assert_eq!(v[0].severity, Severity::Info);
        let top: Vec<EventRec> =
            (1..=3).map(|r| ev(EventKind::MipTop, r, 0, stamps::mip_top_payload(0x1000 * r, 300 / r, 290 / r, 0x42, r, 300 / r, 10, 10))).collect();
        let v = run(mip_top, &top);
        assert!(v[0].title.contains("30.0 times a second over the last 10 s"), "{}", v[0].title);
        assert!(v[0].what.contains("#1 texinfo 0x1000 (class 0x0042)"), "{}", v[0].what);
        let _ = pack_u32x2(0, 0);
    }
}
