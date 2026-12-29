//! The AMD speed plan (2026-12-26, hook pass): what its lanes recorded in this run, from their
//! named kinds (`schema::reserved_events::SPEED_PLAN`, an AMD card's but for a part tried by hand on another, and recorded only with
//! its lane's switch or `CMAC_AMD_W0_COUNTERS`). One info verdict lists the kinds by lane with
//! their counts, so a flight's report shows which items were live; a warning comes with each sign
//! the plan's Stage C judges treat as a stop:
//! - p15-a3's card detile groups refused by the overlap check (`amd.detile_grouped`, must stay 0);
//! - sc-barriers-20's shader cache entries found damaged (`amd.cache_nosync` aux 2);
//! - sc-barriers-18's game saves that failed (`game.save_submit` aux bit 1);
//! - sc-everything-14's core meter verdict, P cores over 90 % while E cores are under 40 %
//!   (`amd.core_meter_verdict`; info: it measures, it changes nothing);
//! - the start-up guard's waits for a title frame heap not set up yet (`amd.frameheap_uninit_wait`,
//!   spare 939, AMD only): info when every wait was served, a warning when one went to the title's
//!   own path (no room, or not set up within 2 s);
//! - the next plan's translator overhaul (`amd.overhaul_armed` 938, `amd.overhaul_fallback` 933,
//!   2026-12-27): info with the rung and the programs armed, a warning naming each program the
//!   driver refused and that fell back to stock.
//!
//! - order 66 C3's texture arena pool (`amd.mesh_sites` sc-gpu-05 kind, pool bit set,
//!   2026-12-28): info with the arenas cut from card-mapped heaps, a warning once one fell back to
//!   a committed arena.
//!
//! Nothing recorded (every switch off, or another card with no part tried): no verdict.

use std::collections::BTreeMap;

use super::{Severity, Verdict, View};
use crate::schema::{EventKind, EventRec, reserved_events::speed_plan_lane};

/// Whether `kind` is one of the speed plan's named kinds.
fn is_speed_plan(kind: EventKind) -> bool {
    speed_plan_lane(kind as u16).is_some() && kind.help().starts_with(" Speed plan ")
}

/// The verdicts: the summary, then the warnings.
pub fn speed_plan(view: &View<'_>) -> Vec<Verdict> {
    let mut by_lane: BTreeMap<&'static str, BTreeMap<u16, (EventKind, u64)>> = BTreeMap::new();
    let mut first: Option<&EventRec> = None;
    let mut last: Option<&EventRec> = None;
    for e in view.events {
        let Some(kind) = e.kind().filter(|k| is_speed_plan(*k)) else { continue };
        let Some(lane) = speed_plan_lane(e.kind) else { continue };
        by_lane.entry(lane).or_default().entry(e.kind).or_insert((kind, 0)).1 += 1;
        first = first.or(Some(e));
        last = Some(e);
    }
    let (Some(first), Some(last)) = (first, last) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let kinds: usize = by_lane.values().map(|k| k.len()).sum();
    let mut v = Verdict::new(
        Severity::Info,
        format!("AMD speed plan: {kinds} kinds recorded by {} lanes", by_lane.len()),
    );
    v.what = by_lane
        .iter()
        .map(|(lane, kinds)| {
            let list: Vec<String> = kinds.values().map(|(k, n)| format!("{} {n}", k.name())).collect();
            format!("{}: {}", lane.trim_start_matches("speed plan: "), list.join(", "))
        })
        .collect::<Vec<_>>()
        .join("; ");
    v.cause = "the speed plan's switches or CMAC_AMD_W0_COUNTERS were on (AMD cards, or a part tried by hand on another)".into();
    v.confidence = 1.0;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "speed:speed_plan".into();
    out.push(v);

    // p15-a3: groups refused by the overlap check (totals since the start: the last says it).
    if let Some(e) = view.events_of(EventKind::MipsDetileGrouped).filter(|e| e.p[3] > 0).last() {
        let mut v = Verdict::new(
            Severity::Warning,
            format!("card detile groups refused for overlapping pieces: {}", e.p[3]),
        );
        v.what = format!("{} pieces in {} groups, {} groups refused by the overlap check", e.p[1], e.p[0], e.p[3]);
        v.cause = "pieces of one group shared an output range or a texture subresource (CMAC_AMD_DETILE_GROUP); \
                   they were recorded alone, but the plan's judge needs 0"
            .into();
        v.confidence = 0.9;
        v.frames = (u64::from(e.frame), u64::from(e.frame));
        v.us = (e.us, e.us);
        v.events.push(e.id);
        v.next.push("keep CMAC_AMD_DETILE_GROUP off until the overlap is understood".into());
        v.key = "speed:speed_plan:detile_overlap".into();
        out.push(v);
    }
    // sc-barriers-20: a shader cache entry found damaged (aux 2).
    let damaged: Vec<&EventRec> = view.events_of(EventKind::AmdCacheNosync).filter(|e| e.aux & 0x7fff == 2).collect();
    if let (Some(a), Some(b)) = (damaged.first(), damaged.last()) {
        let mut v = Verdict::new(
            Severity::Warning,
            format!("shader cache entries found damaged with CMAC_AMD_CACHE_NOSYNC: {}", b.p[2]),
        );
        v.what = format!("{} checks failed; entries found whole {}, damaged {}", damaged.len(), b.p[1], b.p[2]);
        v.cause = "a cache entry written without a flush did not survive (an earlier run ended before the system wrote it)"
            .into();
        v.confidence = 0.8;
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
        v.events = damaged.iter().map(|e| e.id).take(8).collect();
        v.next.push("damaged entries are made again; keep CMAC_AMD_CACHE_NOSYNC off if this repeats".into());
        v.key = "speed:speed_plan:cache_damaged".into();
        out.push(v);
    }
    // sc-barriers-18: a game save that failed (aux bit 1).
    let failed: Vec<&EventRec> = view.events_of(EventKind::GameSaveSubmit).filter(|e| e.aux & 2 != 0).collect();
    if let (Some(a), Some(b)) = (failed.first(), failed.last()) {
        let mut v = Verdict::new(Severity::Warning, format!("game saves failed: {}", failed.len()));
        v.what = format!(
            "{} of {} recorded saves failed ({} of them written off the title's call)",
            failed.len(),
            view.events_of(EventKind::GameSaveSubmit).count(),
            failed.iter().filter(|e| e.aux & 1 != 0).count()
        );
        v.cause = "the save's write returned an error".into();
        v.confidence = 0.9;
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
        v.events = failed.iter().map(|e| e.id).take(8).collect();
        v.next.push("compare with CMAC_AMD_SAVE_ASYNC off; read the log's game save lines".into());
        v.key = "speed:speed_plan:save_failed".into();
        out.push(v);
    }
    // The start-up guard (spare 939): title threads that asked a frame heap before it was set up.
    let waits: Vec<&EventRec> = view.events_of(EventKind::FrameheapUninitWait).collect();
    if let (Some(a), Some(b)) = (waits.first(), waits.last()) {
        let outcome = |n: u16| waits.iter().filter(|e| e.aux & 3 == n).count();
        let (title_serves, served, no_room, timed_out) = (outcome(0), outcome(1), outcome(2), outcome(3));
        let in_gate = waits.iter().filter(|e| e.aux & (1 << 11) != 0).count();
        let longest_ms = waits.iter().map(|e| e.p[1]).max().unwrap_or(0) as f64 / 1000.0;
        let severity = if timed_out + no_room > 0 { Severity::Warning } else { Severity::Info };
        let mut v = Verdict::new(
            severity,
            format!("frameheap_uninit_wait: {} waits for a title frame heap not set up yet, longest {longest_ms:.1} ms", waits.len()),
        );
        let mut heaps: Vec<u16> = waits.iter().map(|e| (e.aux >> 3) & 0xff).collect();
        heaps.sort_unstable();
        heaps.dedup();
        v.what = format!(
            "{served} served after the set-up, {no_room} set up but without room, {timed_out} not set up within 2 s, \
             {title_serves} set up and served by the title; {in_gate} inside a global table rewrite; heaps {heaps:?}; \
             first caller title+{:#x}",
            a.p[3]
        );
        v.cause = "a title thread asked its frame heap for room before the title's init ran (the start-up race of \
                   crash-xkw: without the wait, the title's own assert at +0x31f50 ends the run); CMAC_AMD_FRAMEHEAP_WAIT \
                   held it until the heap was set up"
            .into();
        v.confidence = 0.9;
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
        v.events = waits.iter().map(|e| e.id).take(8).collect();
        if timed_out + no_room > 0 {
            v.next.push("a wait that did not serve went to the title's own path: read the log's frameheap_uninit_wait line".into());
        }
        if timed_out > 0 && in_gate > 0 {
            v.next.push(
                "a wait inside a global table rewrite holds that gate: a set-up that binds through it cannot run until the cap"
                    .into(),
            );
        }
        v.key = "speed:speed_plan:frameheap_wait".into();
        out.push(v);
    }
    // The next plan's translator overhaul (spares 938 and 933, scale-7/scale-8).
    out.extend(overhaul(view));
    // sc-everything-14: the core meter's verdict.
    if let Some(e) = view.events_of(EventKind::RegistryCoreMeterVerdict).last() {
        let mut v = Verdict::new(
            Severity::Info,
            format!("P cores over 90 % while E cores under 40 %: {} of {} seconds", e.p[2], e.p[3]),
        );
        v.what = format!("last window: {} of {} seconds fired; run: {} of {} seconds", e.p[0], e.p[1], e.p[2], e.p[3]);
        v.cause = "the title's busy threads sat on the P cores while the E cores idled (CMAC_AMD_CORE_METER measures only)"
            .into();
        v.confidence = 0.7;
        v.frames = (u64::from(e.frame), u64::from(e.frame));
        v.us = (e.us, e.us);
        v.events.push(e.id);
        v.key = "speed:speed_plan:core_meter".into();
        out.push(v);
    }
    out.extend(arena_pool(view));
    out
}

/// Order 66 C3 (`CMAC_AMD_TEXEV_ARENA_POOL`, 2026-12-28): the sc-gpu-05 kind of `amd.mesh_sites`
/// (840, aux bits 12-13 = 3) carries the arena pool in its fourth word: bit 2 the pool on, bits
/// 3-31 arenas cut from card-mapped heaps, bits 32-63 those that fell back to a committed (zeroed)
/// arena, totals since the start. Info with the counts; a warning when one fell back (the pool is
/// then not what flies, and the fall-backs are the old churn).
fn arena_pool(view: &View<'_>) -> Vec<Verdict> {
    let pool = |e: &&EventRec| (e.aux >> 12) & 3 == 3 && e.p[3] & 4 != 0;
    let Some(e) = view.events_of(EventKind::MeshSites).filter(pool).last() else { return Vec::new() };
    let (placed, fell) = ((e.p[3] >> 3) & ((1 << 29) - 1), e.p[3] >> 32);
    let mut v = Verdict::new(
        if fell > 0 { Severity::Warning } else { Severity::Info },
        format!("texture arena pool: {placed} arenas cut from card-mapped heaps, {fell} fell back to committed"),
    );
    v.what = format!(
        "CMAC_AMD_TEXEV_ARENA_POOL on: {placed} card-memory arenas reused heaps of ours, {fell} were made as new zeroed \
         committed resources (totals since the start)"
    );
    v.cause = "the texture events' card-memory arenas (CMAC_AMD_TEXEV_REBAR) are cut from heaps that stay, in place of a \
               new committed resource each"
        .into();
    v.confidence = 0.9;
    v.frames = (u64::from(e.frame), u64::from(e.frame));
    v.us = (e.us, e.us);
    v.events.push(e.id);
    if fell > 0 {
        v.next.push("read the log's TEXREBAR line (card-mapped heaps held, made) and the first fall-back's warning".into());
    }
    v.key = "speed:speed_plan:arena_pool".into();
    vec![v]
}

/// The overhaul's report line and detector (the next plan's scale-7, 2026-12-27): info "overhaul:
/// rung R, armed N, fell back F" from `amd.overhaul_armed` (938); a warning when a program fell
/// back to stock after a driver refusal (`amd.overhaul_fallback`, 933), naming the programs, so
/// the run is marked and the program leaves the rollout list.
fn overhaul(view: &View<'_>) -> Vec<Verdict> {
    let armed = view.events_of(EventKind::AmdOverhaulArmed).last();
    let fell: Vec<&EventRec> = view.events_of(EventKind::AmdOverhaulFallback).collect();
    let Some(edge) = armed.or_else(|| fell.first().copied()) else { return Vec::new() };
    let last = fell.last().copied().unwrap_or(edge);
    let rung = armed.map_or(0, |a| a.aux & 0xf);
    let programs = armed.map_or_else(|| fell.first().map_or(0, |e| e.p[2]), |a| a.p[0]);
    let site = |aux: u16| match aux & 0x7 {
        1 => "root signature",
        2 => "compute pipeline",
        3 => "mesh pipeline",
        4 => "graphics pipeline",
        _ => "pipeline",
    };
    let severity = if fell.is_empty() { Severity::Info } else { Severity::Warning };
    let mut v = Verdict::new(
        severity,
        format!("overhaul: rung {rung}, armed {programs}, fell back {}", fell.len()),
    );
    v.what = if fell.is_empty() {
        format!("{programs} programs armed by CMAC_AMD_OVERHAUL; no pipeline refused")
    } else {
        let named: Vec<String> = fell.iter().take(8).map(|e| format!("{:016x} ({})", e.p[0], site(e.aux))).collect();
        format!("the driver refused pipelines of {} armed programs, sent back to stock: {}", fell.len(), named.join(", "))
    };
    v.cause = "the next plan's translator overhaul (CMAC_AMD_OVERHAUL, AMD only): an armed program runs its \
               overhauled translation; a refused one runs stock for the rest of the run"
        .into();
    v.confidence = 1.0;
    v.frames = (u64::from(edge.frame), u64::from(last.frame));
    v.us = (edge.us, last.us);
    v.events = armed.into_iter().chain(fell.iter().copied()).map(|e| e.id).take(9).collect();
    if !fell.is_empty() {
        v.next.push("take the programs that fell back off the rollout list; G6 (translate --pipelines) on them".into());
    }
    v.key = if fell.is_empty() { "speed:speed_plan:overhaul" } else { "speed:speed_plan:overhaul_fallback" }.into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;

    fn rec(id: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1000, frame: id as u32, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn run(e: &[EventRec]) -> Vec<Verdict> {
        speed_plan(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn nothing_recorded_says_nothing() {
        assert!(run(&[]).is_empty());
        // Kinds outside the plan are not its.
        assert!(run(&[rec(1, EventKind::Mark, 0, [0; 4])]).is_empty());
    }

    #[test]
    fn the_summary_lists_kinds_by_lane() {
        let e = [
            rec(1, EventKind::RegistryOnlineTick, 0, [10, 50, 90, 0]),
            rec(2, EventKind::RegistryOnlineTick, 0, [10, 50, 90, 0]),
            rec(3, EventKind::RegistryCoreMeter, 2, [0, 0, 0, 0]),
        ];
        let v = run(&e);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert_eq!(v[0].title, "AMD speed plan: 2 kinds recorded by 1 lanes");
        assert!(v[0].what.contains("registry: bb.online_tick 2, amd.core_meter 1"), "{}", v[0].what);
        assert_eq!(v[0].frames, (1, 3));
    }

    #[test]
    fn the_stop_signs_warn() {
        let e = [
            rec(1, EventKind::MipsDetileGrouped, 0, [4, 12, 3, 0]),
            rec(2, EventKind::MipsDetileGrouped, 0, [5, 15, 3, 1]),
            rec(3, EventKind::AmdCacheNosync, 2, [300, 40, 1, 0]),
            rec(4, EventKind::GameSaveSubmit, 1 | 2, [10, 20, 30, 0]),
            rec(5, EventKind::GameSaveSubmit, 1, [10, 20, 30, 0]),
            rec(6, EventKind::RegistryCoreMeterVerdict, 1, [5, 60, 9, 120]),
        ];
        let v = run(&e);
        let keys: Vec<&str> = v.iter().map(|v| v.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "speed:speed_plan",
                "speed:speed_plan:detile_overlap",
                "speed:speed_plan:cache_damaged",
                "speed:speed_plan:save_failed",
                "speed:speed_plan:core_meter"
            ]
        );
        assert_eq!(v[1].severity, Severity::Warning);
        assert!(v[1].title.ends_with(": 1"), "{}", v[1].title);
        assert!(v[3].what.starts_with("1 of 2 recorded saves failed"), "{}", v[3].what);
        assert_eq!(v[4].severity, Severity::Info);
        assert!(v[4].title.contains("9 of 120 seconds"), "{}", v[4].title);
    }

    #[test]
    fn frame_heap_waits_are_counted_and_a_timeout_warns() {
        // aux: outcome | from the top << 2 | heap << 3.
        let served = [
            rec(1, EventKind::FrameheapUninitWait, 1 | 4 | (1 << 3), [0x7fc, 1500, 0, 0x4e3_19db]),
            rec(2, EventKind::FrameheapUninitWait, 1 | (2 << 3), [0x100, 4200, 0, 0x4e3_19db]),
        ];
        let v = run(&served);
        let w = v.iter().find(|v| v.key == "speed:speed_plan:frameheap_wait").expect("the guard's verdict");
        assert_eq!(w.severity, Severity::Info);
        assert!(w.title.starts_with("frameheap_uninit_wait: 2 waits"), "{}", w.title);
        assert!(w.title.ends_with("longest 4.2 ms"), "{}", w.title);
        assert!(w.what.starts_with("2 served after the set-up, 0 set up but without room, 0 not set up"), "{}", w.what);
        assert!(w.what.contains("0 set up and served by the title; 0 inside a global table rewrite"), "{}", w.what);
        assert!(w.what.contains("heaps [1, 2]") && w.what.contains("title+0x4e319db"), "{}", w.what);
        assert!(v[0].what.contains("amd.frameheap_uninit_wait 2"), "{}", v[0].what);

        let timed_out = [rec(1, EventKind::FrameheapUninitWait, 3 | (1 << 3), [0x7fc, 2_000_100, 0, 0])];
        let v = run(&timed_out);
        let w = v.iter().find(|v| v.key == "speed:speed_plan:frameheap_wait").unwrap();
        assert_eq!(w.severity, Severity::Warning);
        assert!(w.what.contains("1 not set up within 2 s"), "{}", w.what);
        assert_eq!(w.next.len(), 1);

        // A timeout inside the gate says why; a title-served wait is info.
        let in_gate = [rec(1, EventKind::FrameheapUninitWait, 3 | (1 << 3) | (1 << 11), [0x7fc, 2_000_100, 0, 0])];
        let v = run(&in_gate);
        let w = v.iter().find(|v| v.key == "speed:speed_plan:frameheap_wait").unwrap();
        assert!(w.what.contains("1 inside a global table rewrite"), "{}", w.what);
        assert_eq!(w.next.len(), 2);
        let title = [rec(1, EventKind::FrameheapUninitWait, 1 << 3, [0x100, 900, 0, 0])];
        let v = run(&title);
        let w = v.iter().find(|v| v.key == "speed:speed_plan:frameheap_wait").unwrap();
        assert_eq!(w.severity, Severity::Info);
        assert!(w.what.contains("1 set up and served by the title"), "{}", w.what);
    }

    /// Scale-7: the overhaul's line is info while nothing fell back, a warning naming each
    /// program that did; nothing armed and nothing refused says nothing.
    #[test]
    fn the_overhaul_line_warns_on_a_fallback() {
        assert!(overhaul(&View { frames: &[], events: &[], history: &[], source: Source::None, online: false }).is_empty());
        let armed = [rec(1, EventKind::AmdOverhaulArmed, 2 | 1 << 4, [3, 0xabc, 0x39f0_e9ae_b156_a61c, 0])];
        let v = run(&armed);
        let o = v.iter().find(|v| v.key == "speed:speed_plan:overhaul").expect("the overhaul's line");
        assert_eq!((o.severity, o.events.as_slice(), o.next.len()), (Severity::Info, &[1][..], 0));
        let fell = [
            armed[0],
            rec(2, EventKind::AmdOverhaulFallback, 2, [0x39f0_e9ae_b156_a61c, 1, 3, 0x8007_0057]),
            rec(3, EventKind::AmdOverhaulFallback, 4, [0x59b1_ba49_4f18_c894, 2, 3, 0]),
        ];
        let v = run(&fell);
        assert!(v.iter().all(|v| v.key != "speed:speed_plan:overhaul"));
        let w = v.iter().find(|v| v.key == "speed:speed_plan:overhaul_fallback").expect("the warning");
        assert_eq!((w.severity, w.events.as_slice(), w.frames, w.next.len()), (Severity::Warning, &[1, 2, 3][..], (1, 3), 1));
        // A fallback without the start's event (the black box started later) still warns.
        let w = run(&fell[1..]).into_iter().find(|v| v.key == "speed:speed_plan:overhaul_fallback").expect("still warned");
        assert_eq!((w.severity, w.events.as_slice()), (Severity::Warning, &[2, 3][..]));
    }

    /// Order 66 C3: the arena pool's line is info while nothing fell back, a warning once one did;
    /// the sc-gpu-05 event without the pool's bit, or another kind of 840, says nothing.
    #[test]
    fn the_arena_pool_line_warns_on_a_fallback() {
        let word = |placed: u64, fell: u64| 2 | 4 | placed << 3 | fell << 32;
        let kind3 = 3 << 12 | 60;
        assert!(arena_pool(&View { frames: &[], events: &[rec(1, EventKind::MeshSites, kind3, [0, 0, 0, 2])], history: &[], source: Source::None, online: false }).is_empty());
        assert!(run(&[rec(1, EventKind::MeshSites, 1 << 12, [0, 0, 0, word(5, 0)])]).iter().all(|v| v.key != "speed:speed_plan:arena_pool"));
        let ok = run(&[rec(1, EventKind::MeshSites, kind3, [0, 0, 0, word(4593, 0)])]);
        let v = ok.iter().find(|v| v.key == "speed:speed_plan:arena_pool").expect("the pool's line");
        assert_eq!(v.severity, Severity::Info);
        assert!(v.title.contains("4593 arenas cut from card-mapped heaps, 0 fell back"), "{}", v.title);
        let fell = run(&[
            rec(1, EventKind::MeshSites, kind3, [0, 0, 0, word(10, 0)]),
            rec(2, EventKind::MeshSites, kind3, [0, 0, 0, word(4590, 3)]),
        ]);
        let w = fell.iter().find(|v| v.key == "speed:speed_plan:arena_pool").unwrap();
        assert_eq!((w.severity, w.events.as_slice(), w.next.len()), (Severity::Warning, &[2][..], 1));
        assert!(w.title.contains("4590 arenas") && w.title.ends_with("3 fell back to committed"), "{}", w.title);
    }
}
