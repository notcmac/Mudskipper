//! Rewrite Phase A, "make measurement trustworthy" (steps A7-A9,
//! 2026-12-19): what the measuring itself cost, and the measurements the
//! later steps are decided by.
//!
//! - `card_timing` (A7, event 234): the card was timed (`MUD_CARD_TIMING`
//!   level 1 or 2, or `MUD_SHADER_COSTS`), with the measuring's own card
//!   ms a frame: the run's fps are not the baseline's.
//! - `watch_ranges` (A8, plan item W1, event 246): the line's write-watch
//!   asking and refreshes by the title's range over the run, the costliest
//!   first, with what the plan's W2/W7/W8 make of them.
//! - `fence_told` (A9, plan item F6, event 248): from the card's completion
//!   seen to the game's fences set by our landings.
//! - `heap_high_water` (A9, plan item D6, event 247): the view heap's
//!   high-water marks against their room (the raw twins' region to shrink).
//! - `barrier_widened` (plan item Q6, event 252): the game's barriers made
//!   wider than it asked, and the compute-only narrowing.
//! - `buffer_barriers` (plan item Q3, event 253): our own buffers moved
//!   with enhanced barriers, the moves back to common left out.
//! - `placed_barriers` (event 254): copies at their place between buffer
//!   barriers instead of full waits (`MUD_PLACED_BARRIERS`).
//! - `ask_round` (plan W2, event 266): the line's write-watch asking by
//!   part, and the one round's check against the old way (`MUD_ASK_ROUND`).
//! - `pre_ask` (lane rw-preask, event 267): the line's part before that
//!   asking by piece, and the check of the folds made at the lists' close
//!   (`MUD_FOLD_AT_CLOSE`).
//! - `ask_rest` (step 2, lane rw-ask, event 355): the write watch's resets
//!   (flushes) and the pages found again within a frame (`MUD_ASK_REST`).
//! - `ask_one` (step 2, lane rw-ask2, event 440): the write-watch rounds' kernel
//!   askings spread or as one job on one thread (`MUD_ASK_ONE`).

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

/// The mean lag from completion seen to a game fence set, µs, from which
/// `fence_told` warns.
const TOLD_WARN_US: f64 = 500.0;

/// A9: from completion seen to the game's fences set (event 248). Info with
/// the mean and the worst; a warning from a mean of 0.5 ms (the game spins
/// at its fences meanwhile: plan item F6).
pub fn fence_told(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::FenceTold).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let frames = events.iter().map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1) as f64;
    let sum = |i: usize| events.iter().map(|e| e.p[i]).sum::<u64>();
    let (signals, us, found_done) = (sum(0), sum(1), sum(3));
    if signals == 0 {
        return Vec::new();
    }
    let most = events.iter().map(|e| e.p[2]).max().unwrap_or(0);
    let mean = us as f64 / signals as f64;
    let severity = if mean >= TOLD_WARN_US { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!("the game's fences are set {:.0} µs on average after the card's completion is seen (most {:.1} ms)", mean, most as f64 / 1000.0),
    );
    v.what = format!(
        "Over {frames:.0} frames: {:.1} game fences set a frame by our landings, {:.2} ms a frame from completion seen to them; \
         {:.1} landings a frame found the card already done (the real lag is longer there).",
        signals as f64 / frames,
        us as f64 / 1000.0 / frames,
        found_done as f64 / frames,
    );
    v.cause = "our landing does its read-backs, copies back and lets lists go before it tells the game (MUD_LAND_TELL_FIRST tells first)".into();
    if severity == Severity::Warning {
        v.next.push("A/B MUD_LAND_TELL_FIRST; plan item F6 (one completion service) next".into());
    }
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "measure:fence_told".into();
    vec![v]
}

/// Raw twins' room past the mark (a share of the room) from which
/// `heap_high_water` names D6.
const TWINS_SPARE: f64 = 0.25;

/// A9: the view heap's high-water marks (event 247), the last said.
pub fn heap_high_water(view: &View<'_>) -> Vec<Verdict> {
    let Some(e) = view.events_of(EventKind::HeapHighWater).filter(|e| e.aux & 0x7fff == 0).last() else {
        return Vec::new();
    };
    let [title, title_room] = unpack_u32x2(e.p[0]);
    let [twins, twins_room] = unpack_u32x2(e.p[1]);
    let [dynamic, dynamic_room] = unpack_u32x2(e.p[2]);
    let step = e.p[3];
    let mb = |slots: u64| (slots * step) as f64 / (1 << 20) as f64;
    let spare = twins_room.saturating_sub(twins);
    let mut v = Verdict::new(
        Severity::Info,
        format!("view heap high water: raw twins {twins} of {twins_room} ({:.1} MB above the mark)", mb(spare)),
    );
    v.what = format!(
        "At frame {}: the title's slots {title} of {title_room}, raw twins {twins} of {twins_room}, dynamic slots in use at most \
         {dynamic} of {dynamic_room} ({step} bytes a descriptor).",
        e.frame
    );
    v.cause = "the room made at the heap's start against what the run used".into();
    if twins_room > 0 && spare as f64 >= TWINS_SPARE * twins_room as f64 {
        v.next.push(format!("D6: the raw twins' region could shrink by about {:.0} MB (keep a margin; a cold shader rebuild)", mb(spare)));
    }
    v.confidence = 0.7;
    v.frames = (u64::from(e.frame), u64::from(e.frame));
    v.us = (e.us, e.us);
    v.key = "measure:heap_high_water".into();
    vec![v]
}

/// A range's sums over a run: asking µs, pages found, refresh µs, KiB.
type RangeSums = [u64; 4];

/// Pages found written a frame under which a range is called quiet (W7:
/// guards cost ~5 µs a fault, so they suit ranges written this little).
const QUIET_PAGES: f64 = 64.0;

pub fn watch_ranges(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::WatchRange).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    // (Each line sends one event a range, all with the line's frames: the
    // frames are counted once a line, by its frame number.)
    let mut lines: std::collections::BTreeMap<u32, u64> = std::collections::BTreeMap::new();
    let mut sums: std::collections::BTreeMap<(u64, u64), RangeSums> = std::collections::BTreeMap::new();
    for e in &events {
        lines.insert(e.frame, u64::from(e.aux & 0x7fff));
        let s = sums.entry((e.p[0], e.p[1])).or_default();
        let [ask, found] = unpack_u32x2(e.p[2]);
        let [refresh, kib] = unpack_u32x2(e.p[3]);
        for (a, b) in s.iter_mut().zip([ask, found, refresh, kib]) {
            *a += b;
        }
    }
    let frames = lines.values().sum::<u64>().max(1) as f64;
    let mut ranked: Vec<((u64, u64), RangeSums)> = sums.into_iter().collect();
    ranked.sort_by(|a, b| (b.1[0] + b.1[2]).cmp(&(a.1[0] + a.1[2])));
    let name = |(base, len): (u64, u64)| if len == 0 { "outside the title's reservations".to_string() } else { format!("{base:#x} ({} MB)", len >> 20) };
    let ms = |us: u64| us as f64 / 1000.0 / frames;
    let described: Vec<String> = ranked
        .iter()
        .take(5)
        .map(|(r, s)| {
            format!(
                "{}: asked {:.2} ms ({:.0} pages written), refreshed {:.2} ms ({:.2} MB)",
                name(*r),
                ms(s[0]),
                s[1] as f64 / frames,
                ms(s[2]),
                s[3] as f64 / 1024.0 / frames
            )
        })
        .collect();
    let Some((top, t)) = ranked.first() else {
        return Vec::new();
    };
    let mut v = Verdict::new(
        Severity::Info,
        format!("the line's write watch and refreshes by range: {} costs {:.2} ms a frame", name(*top), ms(t[0] + t[2])),
    );
    v.what = format!("Over {frames:.0} frames, the costliest ranges a frame: {}.", described.join("; "));
    v.cause = "the title's CPU-written ranges the line asks the kernel about and copies each submission (MUD_WATCH_RANGES)".into();
    for (r, s) in ranked.iter().take(3) {
        let pages = s[1] as f64 / frames;
        if ms(s[0]) >= 0.25 && pages < QUIET_PAGES {
            v.next.push(format!("W7: {} is asked {:.2} ms a frame for {pages:.0} pages written: guard or tell its writes", name(*r), ms(s[0])));
        } else if ms(s[2]) >= 0.25 {
            v.next.push(format!("W8: {} refreshes {:.2} ms a frame: copy only the bytes that changed", name(*r), ms(s[2])));
        } else if ms(s[0]) >= 0.25 {
            v.next.push(format!("W2: {} is asked {:.2} ms a frame with many pages written: merge its asks", name(*r), ms(s[0])));
        }
    }
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "measure:watch_ranges".into();
    vec![v]
}

/// Plan W2, lane rw-writewatch (event 266): the line's write-watch asking by
/// part over the run, and the one round's check (`MUD_ASK_ROUND`). Warn when
/// a checked round differed from the old way (a page the old way would
/// refresh could be missed: stale data on screen); else Info, with the next
/// step by what dominates.
pub fn ask_round(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::AskRound).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    // Sums weighted by each line's frames (the fields are a frame's).
    let (mut frames, mut round_frames) = (0.0, 0.0);
    let mut s = [0.0f64; 6];
    let (mut checks, mut mismatches) = (0u64, 0u64);
    for e in &events {
        let f = f64::from(e.aux & crate::schema::AUX_FRAMES).max(1.0);
        frames += f;
        if e.aux & crate::schema::AUX_SWITCH != 0 {
            round_frames += f;
        }
        let [calls, mb] = unpack_u32x2(e.p[0]);
        let [found, kernel_us] = unpack_u32x2(e.p[1]);
        let [before_us, wall_us] = unpack_u32x2(e.p[2]);
        for (a, b) in s.iter_mut().zip([calls as f64 / 10.0, mb as f64, found as f64, kernel_us as f64, before_us as f64, wall_us as f64]) {
            *a += b * f;
        }
        let [c, m] = unpack_u32x2(e.p[3]);
        checks += c;
        mismatches += m;
    }
    let [calls, mb, found, kernel_ms, before_ms, wall_ms] = [s[0] / frames, s[1] / frames, s[2] / frames, s[3] / frames / 1000.0, s[4] / frames / 1000.0, s[5] / frames / 1000.0];
    let round = if round_frames == 0.0 {
        "off".to_string()
    } else if round_frames >= frames {
        "on".to_string()
    } else {
        format!("on {:.0}% of the frames (MUD_AB)", 100.0 * round_frames / frames)
    };
    let mut v = if mismatches > 0 {
        let mut v = Verdict::new(
            Severity::Warning,
            format!("the write watch's one round differed from the old way: {mismatches} mismatches in {checks} rounds checked"),
        );
        v.next.push("Turn MUD_ASK_ROUND off and look at the round's check (crates/mudskipper-gpu/src/watch/round.rs): a page missed is stale data on screen".into());
        v.confidence = 0.9;
        v
    } else {
        let mut v = Verdict::new(
            Severity::Info,
            format!("the line's write-watch asking: {wall_ms:.2} ms a frame, {before_ms:.2} before it; the kernel {calls:.0} calls over {mb:.0} MB"),
        );
        if kernel_ms >= 1.0 && found < 0.01 * mb * 256.0 {
            // (MUD_ASK_COLD is on by default since 2026-12-20: named as an
            // A/B only where this run had it off.)
            let cold = if view.default_on_was_off("MUD_ASK_COLD", "ask_cold") {
                "A/B MUD_ASK_COLD by the line's ms (plan W3/W7)"
            } else {
                "MUD_ASK_COLD is on: look at the asking line's cold blocks and the cold_blocks verdict (plan W3/W7)"
            };
            v.next.push(format!("The kernel walks {mb:.0} MB a frame ({kernel_ms:.2} ms on all threads) for {found:.0} pages written: {cold}"));
        }
        if round_frames == 0.0 && wall_ms >= 1.0 {
            v.next.push("A/B MUD_ASK_ROUND (the asking's parts in one round)".into());
        }
        v.confidence = 0.8;
        v
    };
    v.what = format!(
        "Over {frames:.0} frames, a frame: before the asking (folds, holds on the copies) {before_ms:.2} ms; the asking's wall {wall_ms:.2} ms; \
         the kernel {calls:.1} calls walking {mb:.0} MB, {found:.0} 4 KiB pages found written, {kernel_ms:.2} ms on all threads; one round \
         (MUD_ASK_ROUND) {round}, {checks} rounds checked against the old way, {mismatches} mismatches."
    );
    v.cause = "the submitting line asking which title pages were written since the last look (GetWriteWatch and the view guards)".into();
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "measure:ask_round".into();
    vec![v]
}

/// Lane rw-preask (event 267): the line's part before its write-watch
/// asking by piece over the run, and the check of the folds made at the
/// lists' close (`MUD_FOLD_AT_CLOSE`). Warn when a checked fold differed
/// from one made on the line (the asking or the refreshes could miss a
/// range: stale data on screen); else Info, with the next step by what
/// dominates.
pub fn pre_ask(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::PreAsk).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let (mut frames, mut on_frames) = (0.0, 0.0);
    let mut s = [0.0f64; 7];
    let (mut checks, mut mismatches) = (0u64, 0u64);
    for e in &events {
        let f = f64::from(e.aux & crate::schema::AUX_FRAMES).max(1.0);
        frames += f;
        if e.aux & crate::schema::AUX_SWITCH != 0 {
            on_frames += f;
        }
        let [wait_us, fold_us] = unpack_u32x2(e.p[0]);
        let [join_us, rest_us] = unpack_u32x2(e.p[1]);
        let [counts, close_us] = unpack_u32x2(e.p[2]);
        let (used, stale) = ((counts & 0xffff) as f64 / 10.0, (counts >> 16) as f64 / 10.0);
        for (a, b) in s.iter_mut().zip([wait_us as f64, fold_us as f64, join_us as f64, rest_us as f64, close_us as f64, used, stale]) {
            *a += b * f;
        }
        let [c, m] = unpack_u32x2(e.p[3]);
        checks += c;
        mismatches += m;
    }
    let ms = |i: usize| s[i] / frames / 1000.0;
    let [wait_ms, fold_ms, join_ms, rest_ms, close_ms] = [ms(0), ms(1), ms(2), ms(3), ms(4)];
    let [used, stale] = [s[5] / frames, s[6] / frames];
    let total = wait_ms + fold_ms + join_ms + rest_ms;
    let at_close = if on_frames == 0.0 {
        "off".to_string()
    } else if on_frames >= frames {
        "on".to_string()
    } else {
        format!("on {:.0}% of the frames (MUD_AB)", 100.0 * on_frames / frames)
    };
    let mut v = if mismatches > 0 {
        let mut v = Verdict::new(
            Severity::Warning,
            format!("a list's fold from its close differed from one made on the line: {mismatches} mismatches in {checks} checked"),
        );
        v.next.push("Turn MUD_FOLD_AT_CLOSE off and look at what changes a list's steps in place after its close (crates/mudskipper-gpu/src/host/closefold.rs): a range missed is stale data on screen".into());
        v.confidence = 0.9;
        v
    } else {
        let mut v = Verdict::new(
            Severity::Info,
            format!("the line before its write-watch asking: {total:.2} ms a frame, {wait_ms:.2} of it waiting for the folds beside, {fold_ms:.2} folding on the line"),
        );
        if on_frames == 0.0 && wait_ms + fold_ms >= 0.2 {
            v.next.push("A/B MUD_FOLD_AT_CLOSE (the lists folded when they close, not on the line) by the line's ms".into());
        }
        if on_frames > 0.0 && stale >= 0.5 * (used + stale).max(1e-9) {
            v.next.push(format!(
                "{stale:.1} folds from the close a frame were stale against {used:.1} taken: the lists are given refreshes at their submission (put_among); fold those in too"
            ));
        }
        if join_ms >= 0.2 {
            v.next.push("Joining the folds and picking the ranges takes 0.2 ms or more: keep the joined folds per copy across submissions".into());
        }
        v.confidence = 0.8;
        v
    };
    v.what = format!(
        "Over {frames:.0} frames, a frame: waiting for the folds beside {wait_ms:.2} ms, folding on the line {fold_ms:.2}, joining and the ranges \
         {join_ms:.2}, the rest (holds on the copies, the planning beside) {rest_ms:.2}; folds at the lists' close (MUD_FOLD_AT_CLOSE) {at_close}: \
         {used:.1} taken, {stale:.1} stale, {close_ms:.2} ms on the recording threads; {checks} checked, {mismatches} mismatches."
    );
    v.cause = "the submitting line folding its lists' steps per copy and joining them before it asks the write watch".into();
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "measure:pre_ask".into();
    vec![v]
}

/// Step 2, lane rw-ask (event 355): the write watch's resets (the flushes
/// the kernel's askings pay for the pages they reset) and the pages found
/// again within a frame, which `MUD_ASK_REST` lets rest unreset. Info.
pub fn ask_rest(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::AskRest).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let (mut frames, mut on_frames) = (0.0, 0.0);
    let mut s = [0.0f64; 5];
    let (mut begun, mut whole) = (0u64, 0u64);
    let mut resting_most = 0u64;
    for e in &events {
        let f = f64::from(e.aux & crate::schema::AUX_FRAMES).max(1.0);
        frames += f;
        if e.aux & crate::schema::AUX_SWITCH != 0 {
            on_frames += f;
        }
        let [found, refound] = unpack_u32x2(e.p[0]);
        let [units, resting] = unpack_u32x2(e.p[1]);
        let [reported, extra] = unpack_u32x2(e.p[2]);
        for (a, b) in s.iter_mut().zip([found as f64, refound as f64, units as f64 / 10.0, reported as f64, extra as f64 / 10.0]) {
            *a += b * f;
        }
        resting_most = resting_most.max(resting);
        let [b, w] = unpack_u32x2(e.p[3]);
        begun += b;
        whole += w;
    }
    let [found, refound, units, reported, extra] = s.map(|x| x / frames);
    let flush_ms = units * 4.4 / 1000.0;
    let rest = if on_frames == 0.0 {
        "off".to_string()
    } else if on_frames >= frames {
        "on".to_string()
    } else {
        format!("on {:.0}% of the frames (MUD_AB)", 100.0 * on_frames / frames)
    };
    let mut v = Verdict::new(
        Severity::Info,
        format!("the write watch's resets: {units:.0} flushes a frame (about {flush_ms:.2} ms on all threads); {refound:.0} of {found:.0} pages found again within the frame"),
    );
    if on_frames == 0.0 && refound >= 50.0 {
        v.next.push("A/B MUD_ASK_REST=16 (pages found again within a frame rest unreset, answered written): by the line's asking ms and the lists' steps".into());
    }
    if on_frames > 0.0 && extra > units {
        v.next.push("MUD_ASK_REST cuts askings into more kernel calls than it saves flushes: look at SPLIT_MOST and the rest's length (crates/mudskipper-gpu/src/watch/rest.rs)".into());
    }
    v.what = format!(
        "Over {frames:.0} frames, a frame: {found:.0} 4 KiB pages found written by the kernel, {refound:.0} findings of a page found before in the same frame; \
         {units:.1} reset units (each a flush, about 4.4 µs on all threads with the title busy, bench of 2026-12-20); resting pages (MUD_ASK_REST) {rest}: \
         {reported:.0} pages answered written for resting, {extra:.1} kernel calls more, {begun} rests begun, at most {resting_most} resting, {whole} askings walked whole."
    );
    v.cause = "the kernel's write-watch askings resetting the pages they find (the processors told to forget them)".into();
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "measure:ask_rest".into();
    vec![v]
}


/// The round wall (ms a frame) from which the A/B is said worse with
/// `MUD_ASK_ONE` on than off.
const ASK_ONE_WORSE_MS: f64 = 0.25;

/// Step 2, lane rw-ask2 (event 440): the line's write-watch rounds, their
/// kernel askings spread over the kept threads or made as one job on one
/// thread (`MUD_ASK_ONE`). With frames both ways (`MUD_AB`) the round's wall
/// each way, and a warning when the switch made it longer. Info otherwise.
pub fn ask_one(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::AskOne).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    // [frames, wall, kernel, one, views, rounds, batches, calls] by off/on.
    let mut s = [[0.0f64; 8]; 2];
    // (Lane m-report, 2026-12-22, finding A6-1: only events over the game's
    // frames, and none in the first [`crate::report::ab::SKIP_US`] after the
    // switch flipped; drive 26's off side was mostly loading screens and the
    // verdict warned the wrong way.)
    let game = super::menu::GameFrames::of(view);
    let (mut flip_us, mut was) = (0u64, None);
    let mut left_out = 0u64;
    for e in &events {
        let n = e.aux & crate::schema::AUX_FRAMES;
        let on = e.aux & crate::schema::AUX_SWITCH != 0;
        if was.is_some_and(|w| w != on) {
            flip_us = e.us;
        }
        was = Some(on);
        let settling = flip_us > 0 && e.us < flip_us + crate::report::ab::SKIP_US;
        if settling || !game.game(u64::from(e.frame), u64::from(n.max(1))) {
            left_out += u64::from(n);
            continue;
        }
        let f = f64::from(n).max(1.0);
        let side = &mut s[usize::from(on)];
        let [wall, kernel] = unpack_u32x2(e.p[0]);
        let [one, views] = unpack_u32x2(e.p[1]);
        let [rounds, batches] = unpack_u32x2(e.p[2]);
        let [calls, _] = unpack_u32x2(e.p[3]);
        side[0] += f;
        for (a, b) in side[1..].iter_mut().zip([
            wall as f64 / 1000.0,
            kernel as f64 / 1000.0,
            one as f64 / 1000.0,
            views as f64 / 1000.0,
            rounds as f64 / 10.0,
            batches as f64 / 10.0,
            calls as f64 / 10.0,
        ]) {
            *a += b * f;
        }
    }
    if s[0][0] + s[1][0] == 0.0 {
        return Vec::new();
    }
    let per = |side: &[f64; 8]| -> [f64; 7] { std::array::from_fn(|i| side[i + 1] / side[0].max(1.0)) };
    let (off, on) = (per(&s[0]), per(&s[1]));
    let both = s[0][0] > 0.0 && s[1][0] > 0.0;
    let say = |x: &[f64; 7]| {
        format!(
            "the rounds' wall {:.2} ms, the kernel {:.0} calls in {:.2} ms on all threads ({:.2} ms as one job), the view ranges {:.2} ms on all threads, {:.1} rounds",
            x[0], x[6], x[1], x[2], x[3], x[4]
        )
    };
    let worse = both && on[0] > off[0] + ASK_ONE_WORSE_MS;
    let title = if both {
        format!("the write watch's rounds: {:.2} ms a frame with MUD_ASK_ONE, {:.2} ms without", on[0], off[0])
    } else if s[1][0] > 0.0 {
        format!("the write watch's rounds: {:.2} ms a frame, their kernel askings on one thread (MUD_ASK_ONE) {:.2} ms", on[0], on[2])
    } else {
        format!("the write watch's rounds: {:.2} ms a frame, the kernel's askings spread ({:.2} ms on all threads)", off[0], off[1])
    };
    let mut v = Verdict::new(if worse { Severity::Warning } else { Severity::Info }, title);
    if s[1][0] == 0.0 && off[1] > 1.5 * off[0] && off[0] >= 1.0 {
        v.next.push("A/B MUD_ASK_ONE (the round's kernel askings one after another on one thread; they wait for each other in the kernel): by the line's asking ms".into());
    }
    if worse {
        v.next.push("MUD_ASK_ONE made the round longer: look whether the one job (the kernel's askings) or the view ranges beside it are the long pole (crates/mudskipper-gpu/src/watch/one.rs)".into());
    }
    let frames = s[0][0] + s[1][0];
    v.what = match (s[0][0] > 0.0, s[1][0] > 0.0) {
        (true, true) => format!("Over {frames:.0} frames, a frame: with MUD_ASK_ONE ({:.0} frames) {}; without ({:.0} frames) {}.", s[1][0], say(&on), s[0][0], say(&off)),
        (false, true) => format!("Over {frames:.0} frames, a frame, MUD_ASK_ONE on: {}.", say(&on)),
        _ => format!("Over {frames:.0} frames, a frame, MUD_ASK_ONE off: {}.", say(&off)),
    };
    if left_out > 0 {
        v.what.push_str(&format!(
            " Left out: {left_out} frames of loading screens, our menu or the first {:.0} s after a flip.",
            crate::report::ab::SKIP_US as f64 / 1e6
        ));
    }
    v.cause = "the submitting line asking the kernel's write watch, its askings waiting for each other in the kernel".into();
    v.confidence = if both { 0.7 } else { 0.5 };
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "measure:ask_one".into();
    vec![v]
}
/// The measuring's own card ms a frame from which the verdict warns.
const TIMING_WARN_MS: f64 = 0.25;

pub fn card_timing(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::CardTiming).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let frames: u64 = events.iter().map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1);
    let weighted = |i: usize| events.iter().map(|e| e.p[i] as f64 * f64::from(e.aux & 0x7fff)).sum::<f64>() / frames as f64;
    let levels: std::collections::BTreeSet<u64> = events.iter().map(|e| e.p[0]).collect();
    let overhead_ms = weighted(3) / 1000.0;
    let (stamps, resolves) = (weighted(1) / 10.0, weighted(2) / 10.0);
    let severity = if overhead_ms >= TIMING_WARN_MS { Severity::Warning } else { Severity::Info };
    let level_text = levels.iter().map(u64::to_string).collect::<Vec<_>>().join(" and ");
    let mut v = Verdict::new(
        severity,
        format!("the card was timed (level {level_text}): its own measuring about {overhead_ms:.2} ms of card a frame"),
    );
    v.what = format!(
        "Over {frames} frames ({} costs windows): {stamps:.0} timestamps and {resolves:.1} copies out a frame (timestamps \
         estimated at ~20 ns each; the list-end copies measured only at level 2).",
        events.len()
    );
    v.cause = "MUD_CARD_TIMING (1 per pass, 2 per draw) or MUD_SHADER_COSTS was on: the run's fps include the measuring".into();
    v.next.push("Take the baseline and every A/B's fps from runs at level 0; use level 1 for the card by pass, level 2 for programs".into());
    v.confidence = 0.9;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "measure:card_timing".into();
    vec![v]
}

/// Calls a frame waiting for drawing stages where compute-only would do,
/// from which `barrier_widened` warns while they are not narrowed.
const WIDENED_WARN: f64 = 20.0;

/// The card's time a narrowed barrier saves, ms (2026-12-19's A/B: 270
/// narrowed a frame, card 19.77 against 20.12 ms).
const NARROWED_MS: f64 = 0.0013;

/// Lane rw-barrier: the narrowing of the game's global barriers to compute
/// before (event 455, `MUD_BARRIER_COMPUTE_SCOPE`, `MUD_BARRIER_SCOPE_STRICT`).
/// Info with the counts a frame and the card time saved; a warning while it
/// narrows without the strict proof (every lost device of 2026-12-19..21
/// came with the narrowing on, in host ray tracing's first frames).
///
/// Counted dry (`MUD_BARRIER_SCOPE_DRY`, the event's flag bit 2; design C5
/// 3.2, lane fx-fix2): nothing was narrowed, and the verdict tells what
/// would be under the same proof, against the design's gate G0.
pub fn barrier_scope(view: &View<'_>) -> Vec<Verdict> {
    let (dry, live): (Vec<_>, Vec<_>) = view.events_of(EventKind::BarrierScope).partition(|e| e.p[3] & 4 != 0);
    let mut out = barrier_scope_live(&live);
    out.extend(barrier_scope_dry(&dry));
    out
}

/// From how many would-be-narrowed barriers a frame design C5's gate G0
/// passes (0.2 ms of the card at 1.3 µs each), and under how many it stops.
const DRY_PASS: f64 = 150.0;
const DRY_STOP: f64 = 100.0;

/// [`barrier_scope`] for the events counted dry.
fn barrier_scope_dry(events: &[&EventRec]) -> Vec<Verdict> {
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let frames = events.iter().map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1) as f64;
    let mut sums = [0u64; 4];
    let mut strict = true;
    for e in events {
        let [seen, _] = unpack_u32x2(e.p[0]);
        let [narrowable, kept] = unpack_u32x2(e.p[1]);
        for (s, v) in sums.iter_mut().zip([seen, narrowable, kept, e.p[2]]) {
            *s += v;
        }
        strict &= e.p[3] & 2 != 0;
    }
    let [seen, narrowable, kept, lead] = sums.map(|n| n as f64 / frames);
    let would = (narrowable - kept).max(0.0);
    let saved = would * NARROWED_MS;
    let proof = if strict { "the strict proof" } else { "the in-list proof alone (MUD_BARRIER_SCOPE_STRICT off)" };
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "dry: {would:.0} of the game's {seen:.0} global barriers a frame would be narrowed to compute before under {proof}, about \
             {saved:.2} ms of the card; nothing was narrowed"
        ),
    );
    v.what = format!(
        "Over {frames:.0} frames, a frame: {seen:.0} global barriers made for the game's; {narrowable:.0} narrowable by the in-list \
         proof, {kept:.0} of them would be kept wide for work after outside the shader cores, {lead:.0} covers left out (held for a \
         list's start). Counted with MUD_BARRIER_SCOPE_DRY: every barrier was recorded as planned."
    );
    v.cause = if would >= DRY_PASS {
        format!("{DRY_PASS:.0} or more a frame: the narrowing's gain is worth its crash test (design C5, gate G0 passes)")
    } else if would < DRY_STOP {
        format!("fewer than {DRY_STOP:.0} a frame: under the noise floor, the narrowing stays off (design C5, gate G0 stops)")
    } else {
        format!("between {DRY_STOP:.0} and {DRY_PASS:.0} a frame: a gain of 0.13 to 0.2 ms at best (design C5, gate G0 undecided)")
    };
    if would >= DRY_STOP {
        v.next.push(
            "next gate: the standing A/B of the card's time, then 40 crash-test launches that each narrowed in host ray tracing's \
             start window (detector barrier_scope_rt_start)"
                .into(),
        );
    }
    v.confidence = 0.6;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "measure:barrier_scope_dry".into();
    vec![v]
}

/// Lane fx-fix2 (2026-12-22, design C5 3.3): event 593
/// `barrier_scope_rt_start`, once a launch: what the narrowing did in the
/// second after host ray tracing's first structure memory mapping, the
/// window every lost device of 2026-12-19..21 fell in. A launch is a
/// crash-test sample for the narrowing only if barriers were narrowed in
/// it: Info then; Warning when the narrowing was on and narrowed none
/// there; Info (not a sample) when it was off or counted dry.
pub fn barrier_scope_rt_start(view: &View<'_>) -> Vec<Verdict> {
    let Some(e) = view.events_of(EventKind::BarrierScopeRtStart).next() else { return Vec::new() };
    let [narrowed, narrowable] = unpack_u32x2(e.p[0]);
    let [kept, lead] = unpack_u32x2(e.p[1]);
    let [place_sync, rt_counts] = unpack_u32x2(e.p[2]);
    let (narrowing, strict, dry, covers_kept) = (e.p[3] & 1 != 0, e.p[3] & 2 != 0, e.p[3] & 4 != 0, e.p[3] & 8 != 0);
    let on_off = |b: bool| if b { "on" } else { "off" };
    let sample = narrowing && narrowed > 0;
    let (severity, title) = if sample {
        (
            Severity::Info,
            format!(
                "the narrowing was exercised in host ray tracing's start window: {narrowed} barriers narrowed in the first second \
                 (strict proof {}): this launch counts as a crash-test sample",
                on_off(strict)
            ),
        )
    } else if narrowing {
        (
            Severity::Warning,
            "the narrowing was on but narrowed no barrier in the second after host ray tracing's first structure mapping: this \
             launch does not count as a crash-test sample"
                .to_owned(),
        )
    } else if dry {
        (
            Severity::Info,
            format!(
                "counted dry, {} barriers would have been narrowed in host ray tracing's start window: nothing was narrowed, this \
                 launch does not count as a crash-test sample",
                narrowable.saturating_sub(kept)
            ),
        )
    } else {
        (
            Severity::Info,
            "the barrier narrowing was off at host ray tracing's start: this launch does not count as a crash-test sample".to_owned(),
        )
    };
    let mut v = Verdict::new(severity, title);
    v.what = format!(
        "In the {} ms after host ray tracing's first structure memory mapping: {narrowed} barriers narrowed to compute before, \
         {narrowable} narrowable by the in-list proof, {kept} kept wide by the strict proof, {lead} covers left out (held for a \
         list's start). MUD_BARRIER_COMPUTE_SCOPE {}, MUD_BARRIER_SCOPE_STRICT {}, MUD_BARRIER_SCOPE_DRY {}, MUD_BARRIER_COVERS_KEPT \
         {}, MUD_INDIRECT_PLACE_SYNC {place_sync}, MUD_RT_COUNTS {}.",
        e.aux,
        on_off(narrowing),
        on_off(strict),
        on_off(dry),
        on_off(covers_kept),
        on_off(rt_counts != 0)
    );
    v.cause = if sample {
        "the window every lost device of 2026-12-19..21 fell in was run with barriers narrowed".into()
    } else if narrowing {
        "no cover stood when the game's barriers came in that second (host ray tracing started late, or the lists' leads held \
         every cover)"
            .into()
    } else {
        "nothing narrows in this launch".into()
    };
    if sample && !strict {
        v.next.push("narrowed without the strict proof: a sample of the unsafe form; the crash test is of MUD_BARRIER_SCOPE_STRICT on".into());
    }
    v.confidence = 0.8;
    v.frames = (u64::from(e.frame), u64::from(e.frame));
    v.us = (e.us, e.us);
    v.events.push(e.id);
    v.key = format!("barrier:rt_start:{}", if sample { "sample" } else { "no_sample" });
    vec![v]
}

/// [`barrier_scope`] for the events of a narrowing run.
fn barrier_scope_live(events: &[&EventRec]) -> Vec<Verdict> {
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let frames = events.iter().map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1) as f64;
    let mut sums = [0u64; 5];
    let mut strict = true;
    for e in events {
        let [seen, narrowed] = unpack_u32x2(e.p[0]);
        let [narrowable, kept] = unpack_u32x2(e.p[1]);
        for (s, v) in sums.iter_mut().zip([seen, narrowable, narrowed, kept, e.p[2]]) {
            *s += v;
        }
        strict &= e.p[3] & 2 != 0;
    }
    let [seen, narrowable, narrowed, kept, lead] = sums.map(|n| n as f64 / frames);
    let saved = narrowed * NARROWED_MS;
    let severity = if strict { Severity::Info } else { Severity::Warning };
    let mut v = Verdict::new(
        severity,
        format!("{narrowed:.0} of the game's {seen:.0} global barriers a frame narrowed to compute before, about {saved:.2} ms of the card"),
    );
    v.what = format!(
        "Over {frames:.0} frames, a frame: {seen:.0} global barriers made for the game's; {narrowable:.0} narrowable by the in-list \
         proof, {narrowed:.0} narrowed (about {saved:.2} ms of the card saved at 1.3 µs each); {kept:.0} kept wide for work after \
         outside the shader cores and {lead:.0} covers left out (held for a list's start) by the strict proof (MUD_BARRIER_SCOPE_STRICT \
         {}).",
        if strict { "on" } else { "off" }
    );
    v.cause = "the game asks all shading stages before; after a barrier that waited for them, compute alone ran".into();
    if !strict {
        v.next.push(
            "the narrowing ran without MUD_BARRIER_SCOPE_STRICT=1: every lost device (0x887A0006) of 2026-12-19..21 came with it on, in \
             host ray tracing's first frames; add MUD_BARRIER_SCOPE_STRICT=1 or MUD_BARRIER_COMPUTE_SCOPE=0"
                .into(),
        );
    }
    v.confidence = 0.6;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "measure:barrier_scope".into();
    vec![v]
}

/// Q6: the game's barriers made wider than it asked (event 252,
/// `MUD_BARRIER_WIDENED`). Info with the counts a frame; a warning from 20
/// calls a frame that compute-only would do and that were not narrowed.
pub fn barrier_widened(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::BarrierWidened).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let frames = events.iter().map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1) as f64;
    let mut sums = [0u64; 8];
    for e in &events {
        let [calls, narrowed] = unpack_u32x2(e.p[0]);
        // (The high half: uses that kept the covers, MUD_BARRIER_COVERS_KEPT;
        // 0 in recordings from before it.)
        // (The high half: calls asking copy or resolve stages kept to them,
        // MUD_BARRIER_COPY_OWN.)
        let [stages, copies] = unpack_u32x2(e.p[1]);
        let [context, kept] = unpack_u32x2(e.p[2]);
        let [buffers, textures] = unpack_u32x2(e.p[3]);
        for (s, v) in sums.iter_mut().zip([calls, stages, context, narrowed, buffers, textures, kept, copies]) {
            *s += v;
        }
    }
    let f = |n: u64| n as f64 / frames;
    let [calls, stages, context, narrowed, buffers, textures, kept, copies] = sums.map(f);
    let left = context - narrowed;
    let severity = if left >= WIDENED_WARN { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!("{context:.0} of the game's barriers a frame wait for drawing stages where compute-only would do ({narrowed:.0} narrowed)"),
    );
    v.what = format!(
        "Over {frames:.0} frames, a frame: {calls:.0} barrier calls made global barriers; {stages:.0} with drawing stages where the game \
         asked only compute, copy or indirect stages (our widening for host work), {copies:.0} asking copy or resolve stages kept \
         to them (MUD_BARRIER_COPY_OWN); {context:.0} waiting for drawing stages before where \
         the list did only compute since a barrier that waited for them, {narrowed:.0} of them narrowed (MUD_BARRIER_COMPUTE_SCOPE); \
         {kept:.0} copies and compute-only uses kept the covers (MUD_BARRIER_COVERS_KEPT); \
         {buffers:.1} calls of buffer barriers alone drained, {textures:.1} drained with a texture barrier that changes no layout."
    );
    v.cause = "the game's ask is all shading stages, and our host work widens some barriers to drawing stages".into();
    if severity == Severity::Warning {
        v.next.push("MUD_BARRIER_COMPUTE_SCOPE is on by default since 2026-12-19 and acts only with MUD_PRECISE_BARRIERS=1: check meta settings.barrier_compute_scope and that it is not =0".into());
    }
    if stages >= WIDENED_WARN {
        v.next.push("Q6: give our host work its own barriers so the game's need not wait for drawing stages".into());
    }
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "measure:barrier_widened".into();
    vec![v]
}

/// Q3: our own buffers on enhanced barriers (event 253,
/// `MUD_BUFFER_ENHANCED`). Info with the barriers and the moves back to
/// common left out a frame; a warning if any legacy move was kept (a state
/// the mapping does not know: the two ways mixed on one buffer).
pub fn buffer_barriers(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::BufferBarriers).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let frames = events.iter().map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1) as f64;
    let sum = |i: usize| events.iter().map(|e| e.p[i]).sum::<u64>() as f64 / frames;
    let (barriers, left_out, recordings, legacy) = (sum(0), sum(1), sum(2), sum(3));
    let severity = if legacy > 0.0 { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!("our buffers on enhanced barriers: {left_out:.1} moves back to common left out a frame, {barriers:.1} buffer barriers"),
    );
    v.what = format!(
        "Over {frames:.0} frames, a frame: {recordings:.1} recordings moved the indirect scratch, the clamp batches and the card's \
         budget with enhanced buffer barriers ({barriers:.1} made), {left_out:.1} legacy moves back to common (most at a list's close) \
         left out, {legacy:.2} legacy moves kept."
    );
    v.cause = "MUD_BUFFER_ENHANCED: buffers have no layout, so only the order and the visibility of their accesses need barriers".into();
    if severity == Severity::Warning {
        v.next.push("a buffer state the mapping does not know (host::rec::buffers::scopes): map it, or the run mixes legacy and enhanced barriers on one buffer".into());
    }
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "measure:buffer_barriers".into();
    vec![v]
}

/// Copies at their place between buffer barriers (event 254,
/// `MUD_PLACED_BARRIERS`). Info with the copies and the full waits left
/// out a frame; a warning if the switch was on and no copy took it (the
/// device or the lists take no enhanced barriers: every copy kept its full
/// waits).
pub fn placed_barriers(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::PlacedBarriers).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let frames = events.iter().map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1) as f64;
    let sum = |i: usize| events.iter().map(|e| e.p[i]).sum::<u64>() as f64 / frames;
    let (copies, sources, barriers, kept) = (sum(0), sum(1), sum(2), sum(3));
    let left_out = 2.0 * (copies + sources);
    let severity = if left_out == 0.0 && kept > 0.0 { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!("copies at their place between buffer barriers: {left_out:.1} full waits left out a frame, {kept:.2} copies kept theirs"),
    );
    v.what = format!(
        "Over {frames:.0} frames, a frame: {copies:.1} title buffer copies and {sources:.2} texture sources were recorded between \
         {barriers:.1} enhanced buffer barriers instead of two full waits each; {kept:.2} copies kept their full waits (source and \
         destination in one buffer, a source in memory in place, or a list without enhanced barriers)."
    );
    v.cause = "MUD_PLACED_BARRIERS: a copy's hazards are those of its own buffers, so only they need ordering, with every stage and \
               buffer access on the far side"
        .into();
    if severity == Severity::Warning {
        v.next.push("no copy took the buffer barriers: the device or its lists take no enhanced barriers (EnhancedBarriersSupported)".into());
    }
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "measure:placed_barriers".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::schema::EventRec;

    fn ev(frame: u32, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 1000, frame, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn card_timing_states_the_overhead() {
        assert!(card_timing(&view(&[])).is_empty());
        let e = [ev(100, EventKind::CardTiming, 100, [1, 10_000, 2000, 30])];
        let v = card_timing(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("level 1") && v[0].title.contains("0.03 ms"), "{}", v[0].title);
        let e = [ev(100, EventKind::CardTiming, 100, [2, 200_000, 2500, 600])];
        let v = card_timing(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].what.contains("20000 timestamps and 250.0 copies out"), "{}", v[0].what);
    }

    #[test]
    fn fence_told_means_over_the_signals() {
        assert!(fence_told(&view(&[])).is_empty());
        let e = [ev(50, EventKind::FenceTold, 1, [4, 400, 200, 1]), ev(51, EventKind::FenceTold, 1, [4, 800, 300, 3])];
        let v = fence_told(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("150 µs on average") && v[0].title.contains("most 0.3 ms"), "{}", v[0].title);
        assert!(v[0].what.contains("4.0 game fences set a frame") && v[0].what.contains("2.0 landings"), "{}", v[0].what);
        let e = [ev(50, EventKind::FenceTold, 1, [2, 2000, 1500, 0])];
        assert_eq!(fence_told(&view(&e))[0].severity, Severity::Warning);
    }

    /// Design C5 3.2: a dry count tells what would be narrowed, against gate G0.
    #[test]
    fn a_dry_barrier_scope_tells_what_would_be_narrowed() {
        use crate::payload::pack_u32x2;
        // 10 frames: 690 barriers, 270 narrowable, 60 kept wide: 210 would be narrowed.
        let e = [ev(50, EventKind::BarrierScope, 10, [pack_u32x2(6900, 0), pack_u32x2(2700, 600), 40, 2 | 4])];
        let v = barrier_scope(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        assert!(v[0].title.starts_with("dry: 210 of the game's 690 global barriers a frame would be narrowed"), "{}", v[0].title);
        assert!(v[0].title.contains("under the strict proof, about 0.27 ms") && v[0].title.contains("nothing was narrowed"), "{}", v[0].title);
        assert!(v[0].cause.contains("gate G0 passes"), "{}", v[0].cause);
        assert_eq!(v[0].key, "measure:barrier_scope_dry");
        // Under 100 a frame: the gate stops, and no next step.
        let e = [ev(50, EventKind::BarrierScope, 10, [pack_u32x2(6900, 0), pack_u32x2(900, 100), 0, 2 | 4])];
        let v = barrier_scope(&view(&e));
        assert!(v[0].title.starts_with("dry: 80 of") && v[0].cause.contains("gate G0 stops") && v[0].next.is_empty(), "{} {}", v[0].title, v[0].cause);
        // Without the strict proof it says so; a narrowing stretch beside it keeps its own verdict.
        let e = [
            ev(50, EventKind::BarrierScope, 10, [pack_u32x2(6900, 0), pack_u32x2(1200, 0), 0, 4]),
            ev(60, EventKind::BarrierScope, 10, [pack_u32x2(7000, 2500), pack_u32x2(2800, 300), 100, 3]),
        ];
        let v = barrier_scope(&view(&e));
        assert_eq!(v.len(), 2);
        assert!(v[0].title.starts_with("250 of the game's 700"), "{}", v[0].title);
        assert!(v[1].title.contains("MUD_BARRIER_SCOPE_STRICT off") && v[1].cause.contains("undecided"), "{} {}", v[1].title, v[1].cause);
    }

    /// Design C5 3.3: a launch is a crash-test sample only with barriers
    /// narrowed in host ray tracing's start window.
    #[test]
    fn the_rt_start_window_says_whether_a_launch_is_a_crash_test_sample() {
        use crate::payload::pack_u32x2;
        assert!(barrier_scope_rt_start(&view(&[])).is_empty());
        let at = |narrowed: u64, flags: u64| {
            let e = [ev(50, EventKind::BarrierScopeRtStart, 1000, [pack_u32x2(narrowed, 300), pack_u32x2(70, 5), pack_u32x2(3, 1), flags])];
            barrier_scope_rt_start(&view(&e)).remove(0)
        };
        let v = at(230, 3);
        assert_eq!((v.severity, v.key.as_str()), (Severity::Info, "barrier:rt_start:sample"));
        assert!(v.title.contains("230 barriers narrowed in the first second (strict proof on)") && v.title.contains("counts as a crash-test sample"), "{}", v.title);
        assert!(v.what.contains("In the 1000 ms") && v.what.contains("MUD_INDIRECT_PLACE_SYNC 3, MUD_RT_COUNTS on"), "{}", v.what);
        assert!(v.next.is_empty());
        // Narrowed without the strict proof: a sample, of the unsafe form.
        let v = at(230, 1);
        assert!(v.title.contains("strict proof off") && v.next.len() == 1, "{}", v.title);
        // On, but nothing narrowed in the window: not a sample, and a warning.
        let v = at(0, 3);
        assert_eq!((v.severity, v.key.as_str()), (Severity::Warning, "barrier:rt_start:no_sample"));
        assert!(v.title.contains("does not count as a crash-test sample"), "{}", v.title);
        // Dry: what would have been, not a sample.
        let v = at(0, 2 | 4);
        assert_eq!((v.severity, v.key.as_str()), (Severity::Info, "barrier:rt_start:no_sample"));
        assert!(v.title.contains("counted dry, 230 barriers would have been narrowed"), "{}", v.title);
        // Off.
        let v = at(0, 2);
        assert!(v.title.contains("narrowing was off") && v.key.ends_with("no_sample"), "{}", v.title);
    }

    #[test]
    fn barrier_scope_counts_a_frame_and_warns_without_the_strict_proof() {
        use crate::payload::pack_u32x2;
        assert!(barrier_scope(&view(&[])).is_empty());
        let e = [
            ev(50, EventKind::BarrierScope, 10, [pack_u32x2(7000, 2700), pack_u32x2(2800, 0), 0, 1]),
            ev(60, EventKind::BarrierScope, 10, [pack_u32x2(7000, 2700), pack_u32x2(2800, 0), 0, 1]),
        ];
        let v = barrier_scope(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.starts_with("270 of the game's 700 global barriers") && v[0].title.contains("0.35 ms"), "{}", v[0].title);
        assert_eq!(v[0].next.len(), 1);
        let e = [ev(50, EventKind::BarrierScope, 10, [pack_u32x2(7000, 2500), pack_u32x2(2800, 300), 100, 3])];
        let v = barrier_scope(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].next.is_empty());
        assert!(
            v[0].what.contains("30 kept wide") && v[0].what.contains("10 covers left out") && v[0].what.contains("STRICT on"),
            "{}",
            v[0].what
        );
    }

    #[test]
    fn barrier_widened_counts_a_frame_and_warns_on_what_is_left() {
        use crate::payload::pack_u32x2;
        assert!(barrier_widened(&view(&[])).is_empty());
        let e = [
            ev(50, EventKind::BarrierWidened, 10, [pack_u32x2(2000, 0), 300, 600, pack_u32x2(10, 20)]),
            ev(60, EventKind::BarrierWidened, 10, [pack_u32x2(2000, 0), 100, 400, pack_u32x2(10, 0)]),
        ];
        let v = barrier_widened(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.starts_with("50 of the game's barriers") && v[0].title.contains("(0 narrowed)"), "{}", v[0].title);
        assert!(v[0].what.contains("200 barrier calls") && v[0].what.contains("20 with drawing") && v[0].what.contains("1.0 calls of buffer"), "{}", v[0].what);
        assert_eq!(v[0].next.len(), 2);
        // Narrowed: nothing left, information alone.
        let e = [ev(50, EventKind::BarrierWidened, 10, [pack_u32x2(2000, 600), pack_u32x2(0, 200), pack_u32x2(600, 300), 0])];
        let v = barrier_widened(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].next.is_empty());
        assert!(v[0].what.contains("20 asking copy or resolve stages kept"), "{}", v[0].what);
        assert!(v[0].what.contains("30 copies and compute-only uses kept"), "{}", v[0].what);
    }

    #[test]
    fn buffer_barriers_counts_a_frame_and_warns_on_legacy_moves() {
        assert!(buffer_barriers(&view(&[])).is_empty());
        let e = [ev(50, EventKind::BufferBarriers, 10, [400, 200, 100, 0])];
        let v = buffer_barriers(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("20.0 moves back to common left out a frame, 40.0 buffer barriers"), "{}", v[0].title);
        let e = [ev(50, EventKind::BufferBarriers, 10, [400, 200, 100, 3])];
        let v = buffer_barriers(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert_eq!(v[0].next.len(), 1);
    }

    #[test]
    fn placed_barriers_counts_a_frame_and_warns_when_none_took_them() {
        assert!(placed_barriers(&view(&[])).is_empty());
        let e = [ev(50, EventKind::PlacedBarriers, 10, [260, 0, 520, 10])];
        let v = placed_barriers(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("52.0 full waits left out a frame, 1.00 copies kept theirs"), "{}", v[0].title);
        let e = [ev(50, EventKind::PlacedBarriers, 10, [0, 0, 0, 260])];
        let v = placed_barriers(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert_eq!(v[0].next.len(), 1);
    }

    #[test]
    fn heap_high_water_names_the_twins_room() {
        use crate::payload::pack_u32x2;
        let e = [ev(9, EventKind::HeapHighWater, 0, [pack_u32x2(30_000, 1 << 20), pack_u32x2(100_000, 1 << 21), pack_u32x2(9_000, 1 << 18), 32])];
        let v = heap_high_water(&view(&e));
        assert!(v[0].title.contains("raw twins 100000 of 2097152 (60.9 MB above the mark)"), "{}", v[0].title);
        assert!(v[0].next[0].starts_with("D6"), "{:?}", v[0].next);
        // The sampler heap's event is not the view heap's.
        let e = [ev(9, EventKind::HeapHighWater, 1, [0, 0, 0, 16])];
        assert!(heap_high_water(&view(&e)).is_empty());
    }

    #[test]
    fn watch_ranges_rank_and_name_the_next_step() {
        use crate::payload::pack_u32x2;
        assert!(watch_ranges(&view(&[])).is_empty());
        // Two lines of 50 frames: the heap asked 100 ms per line for 500
        // pages (2 ms a frame, 10 pages: quiet), a pool refreshed 30 ms.
        let heap = |f| ev(f, EventKind::WatchRange, 50, [0x8000_0000, 185 << 20, pack_u32x2(100_000, 500), pack_u32x2(5_000, 100)]);
        let pool = |f| ev(f, EventKind::WatchRange, 50, [0x1000_0000, 64 << 20, pack_u32x2(1_000, 50_000), pack_u32x2(30_000, 40_960)]);
        let e = [heap(50), pool(50), heap(100), pool(100)];
        let v = watch_ranges(&view(&e));
        assert!(v[0].title.contains("0x80000000 (185 MB) costs 2.10 ms a frame"), "{}", v[0].title);
        assert!(v[0].what.contains("refreshed 0.60 ms (0.80 MB)"), "{}", v[0].what);
        assert!(v[0].next[0].starts_with("W7: 0x80000000"), "{:?}", v[0].next);
        assert!(v[0].next[1].starts_with("W8: 0x10000000"), "{:?}", v[0].next);
    }

    #[test]
    fn ask_round_says_the_parts_and_warns_on_mismatches() {
        use crate::payload::pack_u32x2;
        assert!(ask_round(&view(&[])).is_empty());
        let line = |f, aux, check| ev(f, EventKind::AskRound, aux, [pack_u32x2(640, 1500), pack_u32x2(2000, 2600), pack_u32x2(850, 3450), check]);
        let e = [line(100, 60, pack_u32x2(0, 0)), line(160, 60, pack_u32x2(0, 0))];
        let v = ask_round(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("3.45 ms a frame, 0.85 before it; the kernel 64 calls over 1500 MB"), "{}", v[0].title);
        assert!(v[0].what.contains("one round (MUD_ASK_ROUND) off"), "{}", v[0].what);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_ASK_COLD")), "{:?}", v[0].next);
        assert!(v[0].next.iter().any(|n| n.contains("A/B MUD_ASK_ROUND")), "{:?}", v[0].next);
        let e = [line(100, 60 | crate::schema::AUX_SWITCH, pack_u32x2(1, 0)), line(160, 60, pack_u32x2(1, 2))];
        let v = ask_round(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("2 mismatches in 2 rounds checked"), "{}", v[0].title);
        assert!(v[0].what.contains("on 50% of the frames (MUD_AB)"), "{}", v[0].what);
    }


    #[test]
    fn ask_one_says_the_rounds_each_way_and_warns_when_longer() {
        use crate::payload::pack_u32x2;
        assert!(ask_one(&view(&[])).is_empty());
        let line = |f, aux, wall, one| ev(f, EventKind::AskOne, aux, [pack_u32x2(wall, 6750), pack_u32x2(one, 3500), pack_u32x2(78, if one > 0 { 78 } else { 0 }), pack_u32x2(2140, 0)]);
        // Off alone: the kernel's time well over the wall, an A/B is suggested.
        let v = ask_one(&view(&[line(100, 60, 2800, 0), line(160, 60, 2800, 0)]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("2.80 ms a frame, the kernel's askings spread (6.75 ms on all threads)"), "{}", v[0].title);
        assert!(v[0].next.iter().any(|n| n.contains("A/B MUD_ASK_ONE")), "{:?}", v[0].next);
        // Both ways, on shorter: info.
        let v = ask_one(&view(&[line(100, 60 | crate::schema::AUX_SWITCH, 1900, 1500), line(2200, 60, 9900, 0), line(4300, 60, 2800, 0)]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("1.90 ms a frame with MUD_ASK_ONE, 2.80 ms without"), "{}", v[0].title);
        assert!(v[0].what.contains("(1.50 ms as one job)"), "{}", v[0].what);
        // On longer: a warning.
        let v = ask_one(&view(&[line(100, 60 | crate::schema::AUX_SWITCH, 3400, 3000), line(2200, 60, 9900, 0), line(4300, 60, 2800, 0)]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].next.iter().any(|n| n.contains("made the round longer")), "{:?}", v[0].next);
    }

    #[test]
    fn ask_one_leaves_loading_frames_out_of_its_sides() {
        // (Finding A6-1: drive 26's off side was mostly loading screens.)
        use crate::payload::pack_u32x2;
        use crate::schema::{Col, FrameRec, flags};
        let line = |f, aux, wall| ev(f, EventKind::AskOne, aux, [pack_u32x2(wall, 6750), pack_u32x2(0, 3500), pack_u32x2(78, 0), pack_u32x2(2140, 0)]);
        let frames: Vec<FrameRec> = (0..12_000u64)
            .map(|n| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, n);
                f.set(Col::FrameUs, 16_000);
                if n < 3000 {
                    f.set(Col::Flags, flags::LOADING);
                }
                f
            })
            .collect();
        // Off over loading frames (short rounds), then on and off in the game.
        let e = [
            line(1000, 60, 500),
            line(2000, 60, 500),
            line(4000, 60 | crate::schema::AUX_SWITCH, 2600),
            line(6100, 60 | crate::schema::AUX_SWITCH, 2600),
            line(8200, 60, 9900),
            line(10_400, 60, 3200),
        ];
        let v = ask_one(&View { frames: &frames, events: &e, history: &[], source: Source::None, online: false });
        assert!(v[0].title.contains("2.60 ms a frame with MUD_ASK_ONE, 3.20 ms without"), "{}", v[0].title);
        assert_eq!(v[0].severity, Severity::Info, "no wrong warning from the loading screens");
        assert!(v[0].what.contains("Left out: 240 frames"), "{}", v[0].what);
    }

    #[test]
    fn ask_rest_says_the_flushes_and_what_could_rest() {
        use crate::payload::pack_u32x2;
        assert!(ask_rest(&view(&[])).is_empty());
        let line = |f, aux| ev(f, EventKind::AskRest, aux, [pack_u32x2(1600, 400), pack_u32x2(3000, 0), pack_u32x2(0, 0), pack_u32x2(0, 0)]);
        let v = ask_rest(&view(&[line(100, 60), line(160, 60)]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("300 flushes a frame (about 1.32 ms on all threads); 400 of 1600 pages found again"), "{}", v[0].title);
        assert!(v[0].next.iter().any(|n| n.contains("A/B MUD_ASK_REST")), "{:?}", v[0].next);
        let v = ask_rest(&view(&[line(100, 60 | crate::schema::AUX_SWITCH), line(160, 60)]));
        assert!(v[0].what.contains("MUD_ASK_REST) on 50% of the frames (MUD_AB)"), "{}", v[0].what);
        assert!(v[0].next.is_empty(), "{:?}", v[0].next);
    }

    #[test]
    fn pre_ask_says_the_pieces_and_warns_on_mismatches() {
        use crate::payload::pack_u32x2;
        assert!(pre_ask(&view(&[])).is_empty());
        // 60 frames a line: wait 300 µs, folds 250, join 150, rest 150; 40
        // folds taken a frame, 2 stale; 400 µs at close.
        let line = |f, aux, check| {
            ev(f, EventKind::PreAsk, aux, [pack_u32x2(300, 250), pack_u32x2(150, 150), pack_u32x2(400 | (20 << 16), 400), check])
        };
        let e = [line(100, 60, pack_u32x2(0, 0)), line(160, 60, pack_u32x2(0, 0))];
        let v = pre_ask(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("0.85 ms a frame, 0.30 of it waiting for the folds beside, 0.25 folding on the line"), "{}", v[0].title);
        assert!(v[0].what.contains("(MUD_FOLD_AT_CLOSE) off: 40.0 taken, 2.0 stale, 0.40 ms"), "{}", v[0].what);
        assert!(v[0].next.iter().any(|n| n.contains("A/B MUD_FOLD_AT_CLOSE")), "{:?}", v[0].next);
        let e = [line(100, 60 | crate::schema::AUX_SWITCH, pack_u32x2(3, 0)), line(160, 60, pack_u32x2(2, 1))];
        let v = pre_ask(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("1 mismatches in 5 checked"), "{}", v[0].title);
        assert!(v[0].what.contains("on 50% of the frames (MUD_AB)"), "{}", v[0].what);
    }
}
