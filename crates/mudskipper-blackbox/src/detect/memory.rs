//! Memory detectors (2026-12-18).
//!
//! [`vram_collapse`]: the chain seen in the drives of 2026-12-17 — the
//! system lowers the card's budget (another program taking card memory only
//! where the `vram_others` column or GpuProcs events show it), our
//! use stands above it (or above 85 % of the lowest budget of the last 60 s,
//! the policy's line), title memory windows move out to the bus and the
//! pools' holes grow, and the card's time steps up and stays up. The step is
//! found against the run's best minute; its cost is told like for like
//! ([`like_for_like`]: earlier frames of the same draw count).
//! Known case: budget 23,748 → 20,091 MB, 19.6 GB in use, 512-640 windows on
//! the bus, 38 → 7 fps that stayed, 3.1 GB of holes.
//!
//! [`targets`]: RAM over 16 GB, VRAM over 12 GB (the Series X-like targets),
//! by owner where the data says it.

use super::history::{Second, best_stretch, mb, mean_by_seconds, owners_recorded, top_owners};
use super::{Severity, Step, Verdict, View};
use crate::schema::{Col, EventKind, FrameRec, flags};

/// Like-for-like: earlier frames with draws within this share of the slow
/// stretch's median draws are its baseline (2026-12-18).
pub const LIKE_DRAWS: f64 = 0.15;
/// Fewest such frames for a like-for-like baseline.
const LIKE_LEAST: usize = 30;
/// Other programs' card memory rising this much is evidence they took it.
const OTHERS_RISE: u64 = 256 << 20;

/// The slow stretch against earlier frames of the same weight (2026-12-18):
/// the game's frames (not loading, not generated) from `from_us` to `to_us`,
/// their median draws `d`, and the earlier game frames whose draws are within
/// [`LIKE_DRAWS`] of `d`. `None` without draw counts or with fewer than
/// [`LIKE_LEAST`] such frames.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LikeForLike {
    pub draws: u64,
    pub base_frames: usize,
    pub slow_frames: usize,
    pub base_card_ms: f64,
    pub slow_card_ms: f64,
    pub base_frame_ms: f64,
    pub slow_frame_ms: f64,
}

impl LikeForLike {
    /// Card ms a frame the slow stretch costs over like frames.
    pub fn card_cost_ms(&self) -> f64 {
        self.slow_card_ms - self.base_card_ms
    }

    pub fn frame_cost_ms(&self) -> f64 {
        self.slow_frame_ms - self.base_frame_ms
    }
}

fn game_frame(f: &FrameRec) -> bool {
    f.get(Col::Flags) & (flags::LOADING | flags::GENERATED | flags::OUR_MENU) == 0 && f.get(Col::FrameUs) > 0
}

pub fn like_for_like(frames: &[FrameRec], from_us: u64, to_us: u64) -> Option<LikeForLike> {
    let slow: Vec<&FrameRec> = frames.iter().filter(|f| game_frame(f) && (from_us..=to_us).contains(&f.time_us())).collect();
    let mut d: Vec<u64> = slow.iter().map(|f| f.get(Col::Draws)).collect();
    if d.is_empty() {
        return None;
    }
    d.sort_unstable();
    let draws = d[d.len() / 2];
    if draws == 0 {
        return None;
    }
    let (lo, hi) = (draws as f64 * (1.0 - LIKE_DRAWS), draws as f64 * (1.0 + LIKE_DRAWS));
    let base: Vec<&FrameRec> = frames
        .iter()
        .filter(|f| game_frame(f) && f.time_us() < from_us && (lo..=hi).contains(&(f.get(Col::Draws) as f64)))
        .collect();
    if base.len() < LIKE_LEAST {
        return None;
    }
    let mean = |v: &[&FrameRec], c: Col| {
        let xs: Vec<u64> = v.iter().map(|f| f.get(c)).filter(|x| *x > 0).collect();
        if xs.is_empty() { 0.0 } else { xs.iter().sum::<u64>() as f64 / xs.len() as f64 / 1000.0 }
    };
    Some(LikeForLike {
        draws,
        base_frames: base.len(),
        slow_frames: slow.len(),
        base_card_ms: mean(&base, Col::CardUs),
        slow_card_ms: mean(&slow, Col::CardUs),
        base_frame_ms: mean(&base, Col::FrameUs),
        slow_frame_ms: mean(&slow, Col::FrameUs),
    })
}

/// Other programs' card memory before and after a budget drop at second
/// `j` (the `vram_others` column and GpuProcs events), if it rose by
/// [`OTHERS_RISE`] or more: (before, after) bytes.
fn others_rose(view: &View<'_>, s: &[Second], j: usize) -> Option<(u64, u64)> {
    let a = j.saturating_sub(60);
    let drop_us = s[j].first_us;
    let mut before: Option<u64> = s[a..j].iter().map(|x| x.others_max).filter(|b| *b > 0).min();
    let mut after = s[j..(j + 6).min(s.len())].iter().map(|x| x.others_max).max().unwrap_or(0);
    for e in view.events_of(EventKind::GpuProcs) {
        if e.us + 60_000_000 >= drop_us && e.us + 2_000_000 < drop_us {
            before = Some(before.map_or(e.p[0], |b| b.min(e.p[0])));
        } else if e.us + 2_000_000 >= drop_us && e.us <= drop_us + 10_000_000 {
            after = after.max(e.p[0]);
        }
    }
    let before = before?;
    (after >= before + OTHERS_RISE).then_some((before, after))
}

/// The targets: VRAM 12 GB, RAM 16 GB (the process's private working set).
pub const VRAM_TARGET: u64 = 12 << 30;
pub const RAM_TARGET: u64 = 16 << 30;

/// The slowdown: a 10 s mean of the card's time this many times the best minute's …
const STEP_TIMES: f64 = 1.5;
/// … and at least this much more (µs), …
const STEP_LEAST_US: f64 = 4_000.0;
/// … that stays: the next 60 s (or the rest, 20 s at least) this many times.
const STAY_TIMES: f64 = 1.4;
/// The frame rate after the step at most this fraction of the best minute's
/// (the known collapse: 49 → 7 fps; a busy street at 49 → 35 fps is not one).
const FPS_FRACTION: f64 = 0.6;
/// Back to normal: a 10 s mean under this many times the best.
const RECOVER_TIMES: f64 = 1.2;
/// How far back from the slowdown the chain's steps are looked for (s).
const LOOK_BACK_S: usize = 120;
/// The policy's line against the lowest budget of the last 60 s.
const LINE: f64 = 0.85;
/// A budget drop: at least 3 % and 256 MB under the last 60 s's highest.
const DROP_FRACTION: f64 = 0.97;
const DROP_LEAST: u64 = 256 << 20;
/// Windows on the bus above the best minute's.
const BUS_MORE: u64 = 32;
/// Holes above the best minute's.
const HOLES_MORE: u64 = 512 << 20;

fn window_mean_card(s: &[Second], a: usize, len: usize) -> Option<f64> {
    let b = (a + len).min(s.len());
    let w = &s[a..b];
    (w.iter().any(|x| x.frames > 0)).then(|| mean_by_seconds(w, Second::mean_card_us))
}

fn fps(frame_us: f64) -> f64 {
    if frame_us <= 0.0 { 0.0 } else { 1e6 / frame_us }
}

fn all_zero(s: &[Second], f: impl Fn(&Second) -> u64) -> bool {
    s.iter().all(|x| f(x) == 0)
}

/// The lowest non-zero budget over `s[a..=j]`.
fn budget_floor(s: &[Second], a: usize, j: usize) -> u64 {
    s[a..=j].iter().map(|x| x.budget_min).filter(|b| *b > 0).min().unwrap_or(0)
}

fn step(s: &Second, text: String) -> Step {
    Step { us: s.first_us, frame: s.first_frame, text }
}

/// A switch's advice: off in this run, or on.
fn switch_advice(view: &View<'_>, name: &str, what: &str) -> String {
    let off = view.switch(name).is_some_and(|v| matches!(v.trim(), "0" | "off" | "false" | "no"));
    if off {
        format!("{name} was OFF in this run ({name}=0): remove it (on by default since 2026-12-18) — {what}")
    } else {
        format!("{name} was on (the default) — {what}")
    }
}

/// The VRAM collapse chain, one verdict a collapse.
pub fn vram_collapse(view: &View<'_>) -> Vec<Verdict> {
    let s = view.history;
    let mut out = Vec::new();
    if all_zero(s, |x| x.in_use_max) && all_zero(s, |x| x.budget_min) {
        return out; // no VRAM figures at all: nothing to say
    }
    let Some((ba, bb, base)) = best_stretch(s, 60, 20) else { return out };
    let base_frames = mean_by_seconds(&s[ba..bb], Second::mean_frame_us);
    let base_bus = s[ba..bb].iter().map(|x| x.on_bus_max).min().unwrap_or(0);
    let base_holes = s[ba..bb].iter().map(|x| x.holes_max).min().unwrap_or(0);
    let mut missing = Vec::new();
    for (name, zero) in [
        ("vram_budget", all_zero(s, |x| x.budget_min)),
        ("vram_in_use", all_zero(s, |x| x.in_use_max)),
        ("vram_ours", all_zero(s, |x| x.ours_max)),
        ("vram_holes", all_zero(s, |x| x.holes_max)),
        ("vram_on_bus", all_zero(s, |x| x.on_bus_max)),
        ("card_us", s.iter().all(|x| x.card_frames == 0)),
    ] {
        if zero {
            missing.push(format!("{name} was never recorded (all zero)"));
        }
    }

    let mut i = 0;
    while i < s.len() {
        // The slowdown that stays.
        let Some(m10) = window_mean_card(s, i, 10) else {
            i += 1;
            continue;
        };
        if m10 < base * STEP_TIMES || m10 < base + STEP_LEAST_US {
            i += 1;
            continue;
        }
        let rest = s.len() - i;
        if rest < 20 {
            break; // too early to say it stays (online: next ticks)
        }
        let stay = window_mean_card(s, i, 60).unwrap_or(0.0);
        if stay < base * STAY_TIMES {
            i += 1;
            continue;
        }
        // The step itself: the first second of the ten that is slow on its own.
        let k = (i..(i + 10).min(s.len()))
            .find(|&j| s[j].frames > 0 && s[j].mean_card_us() >= base * STEP_TIMES)
            .unwrap_or(i);
        let m10 = window_mean_card(s, k, 10).unwrap_or(m10);
        let stay = window_mean_card(s, k, 60).unwrap_or(stay);
        let from = k.saturating_sub(LOOK_BACK_S);
        let to = (k + 5).min(s.len() - 1);
        let mut steps = Vec::new();
        let mut links = 0u32;
        let mut cause = Vec::new();
        let mut next = Vec::new();

        // 1. Budget drop.
        let mut drop_at = None;
        for j in from..=to {
            let a = j.saturating_sub(60);
            let high = s[a..j].iter().map(|x| x.budget_max).max().unwrap_or(0);
            let now = s[j].budget_min;
            if now > 0 && high > 0 && (now as f64) < high as f64 * DROP_FRACTION && high - now >= DROP_LEAST {
                drop_at = Some((j, high, now));
                break;
            }
        }
        let mut events = Vec::new();
        if let Some((j, high, now)) = drop_at {
            links += 1;
            steps.push(step(&s[j], format!("the card's budget fell {} → {} MB", mb(high), mb(now))));
            // (2026-12-18: "another program" only with evidence — other
            // programs' card memory rising in the column or the GpuProcs
            // samples; else the cause is not seen.)
            let ours_now = if s[j].ours_max > 0 { format!(" while ours was {} MB", mb(s[j].ours_max)) } else { String::new() };
            match others_rose(view, s, j) {
                Some((b, a)) => cause.push(format!(
                    "the system lowered the card's budget by {} MB{ours_now}: another program took card memory (other programs {} → {} MB)",
                    mb(high - now),
                    mb(b),
                    mb(a)
                )),
                None => cause.push(format!("the system lowered the card's budget by {} MB{ours_now} (cause not seen)", mb(high - now))),
            }
            next.push(switch_advice(
                view,
                "MUD_BUDGET_FLOOR",
                "goes by the lowest budget of the last 60 s so a burst admitted under the high one does not stand over the low one",
            ));
        }
        let lo_us = s[from].first_us.saturating_sub(1_000_000);
        let hi_us = s[to].last_us + 1;
        for e in view.events_of(EventKind::BudgetChange) {
            if (lo_us..hi_us).contains(&e.us) && e.p[1] < e.p[0] && events.len() < 16 {
                events.push(e.id);
            }
        }

        // 2. In use over the budget (or over the policy's line).
        let mut over_at = None;
        for j in from..=to {
            let floor = budget_floor(s, j.saturating_sub(60), j);
            let use_ = s[j].in_use_max;
            if floor > 0 && use_ as f64 > floor as f64 * LINE {
                over_at = Some((j, use_, floor, use_ > s[j].budget_min.max(1)));
                break;
            }
        }
        if let Some((j, use_, floor, above)) = over_at {
            links += 1;
            let how = if above { "above the budget itself" } else { "above 85 % of it (the policy's line)" };
            steps.push(step(&s[j], format!("VRAM in use {} MB against the lowest budget of the last 60 s {} MB: {how}", mb(use_), mb(floor))));
            cause.push(format!("VRAM in use ({} MB) stood {how}", mb(use_)));
        }

        // 3. Windows to the bus, holes growing.
        let peak_to = (k + 60).min(s.len());
        let bus_peak = s[from..peak_to].iter().map(|x| x.on_bus_max).max().unwrap_or(0);
        let mut bus_link = false;
        if let Some(j) = (from..=to).find(|&j| s[j].on_bus_max >= base_bus + BUS_MORE) {
            links += 1;
            bus_link = true;
            steps.push(step(
                &s[j],
                format!("{} title memory windows on the bus (best minute: {base_bus}); {bus_peak} at the peak", s[j].on_bus_max),
            ));
            cause.push(format!("up to {bus_peak} title memory windows were moved out to the PC's memory and read across the bus every frame"));
            next.push(switch_advice(
                view,
                "MUD_WINDOWS_BACK_SLOTS",
                "moves windows that shaders read every frame back onto the card",
            ));
        }
        let holes_peak = s[from..peak_to].iter().map(|x| x.holes_max).max().unwrap_or(0);
        if let Some(j) = (from..=to).find(|&j| s[j].holes_max >= base_holes + HOLES_MORE) {
            links += 1;
            steps.push(step(&s[j], format!("holes in our pools {} MB (best minute: {} MB); {} MB at the peak", mb(s[j].holes_max), mb(base_holes), mb(holes_peak))));
            cause.push(format!("{} MB of holes in our VRAM pools", mb(holes_peak)));
            next.push(switch_advice(view, "MUD_REPACK_UNSEEN", "empties half-empty blocks whose bytes only old copies hold"));
        }

        // The collapse signature (2026-12-18, tuned on the drives of
        // 2026-12-18): the frame rate falls to a fraction of the best
        // minute's and stays there, and memory is part of it — use over the
        // policy's line or windows moved to the bus (the ways the card runs
        // short), with a second link. A budget drop and holes alone, with
        // the game still near its usual speed, are not a collapse (the
        // good drive of 2026-12-18: 1969 MB drop, 3 GB holes, 44 fps).
        let after_frames = mean_by_seconds(&s[k..peak_to], Second::mean_frame_us);
        let short = over_at.is_some() || bus_link;
        if fps(after_frames) > fps(base_frames) * FPS_FRACTION || !short || links < 2 {
            i = k + 10;
            continue;
        }
        steps.push(step(
            &s[k],
            format!(
                "the card's time stepped up to {:.1} ms (10 s mean; best minute {:.1} ms) and stayed {:.1} ms over the next {} s: {:.0} → {:.0} fps",
                m10 / 1000.0,
                base / 1000.0,
                stay / 1000.0,
                peak_to - k,
                fps(base_frames),
                fps(after_frames)
            ),
        ));
        // Did it come back?
        let mut end = s.len() - 1;
        let mut recovered = None;
        let mut r = k + 10;
        while r + 10 <= s.len() {
            if window_mean_card(s, r, 10).is_some_and(|m| m < base * RECOVER_TIMES) {
                recovered = Some(r);
                end = r;
                break;
            }
            r += 1;
        }
        if let Some(r) = recovered {
            steps.push(step(&s[r], format!("back near the best minute after {} s", s[r].sec.saturating_sub(s[k].sec))));
        }
        steps.sort_by_key(|x| x.us);

        let ratio = stay / base.max(1.0);
        // The cost like-for-like (2026-12-18): the best minute is often a
        // lighter scene; frames of the same draw count before the step are
        // the fair baseline.
        let like = like_for_like(view.frames, s[k].first_us, s[peak_to - 1].last_us);
        let small = like.is_some_and(|l| l.card_cost_ms().max(l.frame_cost_ms()) * 1000.0 < STEP_LEAST_US);
        let mut v = Verdict::new(
            if small {
                Severity::Warning
            } else if ratio >= 2.5 && recovered.is_none() {
                Severity::Critical
            } else {
                Severity::Problem
            },
            match like {
                Some(l) => format!(
                    "The card ran short of memory: +{:.1} ms card, +{:.1} ms a frame against frames of the same draws (VRAM collapse)",
                    l.card_cost_ms(),
                    l.frame_cost_ms()
                ),
                None => "The card ran short of memory and the game stayed slow (VRAM collapse)".to_string(),
            },
        );
        let back = match recovered {
            Some(r) => format!(" and came back after {} s", s[r].sec.saturating_sub(s[k].sec)),
            None => " and never came back".to_string(),
        };
        v.what = match like {
            Some(l) => format!(
                "At {:.0} s the game slowed{back}. Like for like ({} earlier game frames with draws within {:.0} % of the slow stretch's median {}): the card's time {:.1} → {:.1} ms (+{:.1} ms a frame), the frame {:.1} → {:.1} ms (+{:.1} ms a frame).{}",
                s[k].first_us as f64 / 1e6,
                l.base_frames,
                LIKE_DRAWS * 100.0,
                l.draws,
                l.base_card_ms,
                l.slow_card_ms,
                l.card_cost_ms(),
                l.base_frame_ms,
                l.slow_frame_ms,
                l.frame_cost_ms(),
                if small { " The rest of the slowdown against the run's best minute came with heavier scenes, not memory." } else { "" }
            ),
            None => format!(
                "At {:.0} s the card's time stepped from {:.1} ms to {:.1} ms ({:.0} → {:.0} fps){back}; against the run's best minute, not like for like (draw counts not recorded or too few frames of the same weight before it).",
                s[k].first_us as f64 / 1e6,
                base / 1000.0,
                stay / 1000.0,
                fps(base_frames),
                fps(after_frames),
            ),
        };
        v.cause = if cause.is_empty() { "VRAM pressure".into() } else { cause.join("; then ") };
        v.confidence = (0.35 + 0.15 * links as f32).min(0.95);
        let first = steps.first().map_or(k, |st| s.iter().position(|x| x.first_us >= st.us).unwrap_or(k));
        v.frames = (s[first].first_frame, s[end].last_frame);
        v.us = (s[first].first_us, s[end].last_us);
        v.events = events;
        v.steps = steps;
        v.missing = missing.clone();
        if drop_at.is_none() && !all_zero(s, |x| x.budget_min) {
            v.missing.push("no budget drop before it: our own use grew past the budget".into());
        }
        if next.is_empty() {
            next.push(switch_advice(view, "MUD_BUDGET_FLOOR", "keeps admissions under the lowest recent budget"));
        }
        next.push("close other programs that use the card (browsers, video, overlays) and press F4 when it slows to keep a case".into());
        v.next = next;
        v.key = format!("vram_collapse:{}", s[k].sec / 30);
        out.push(v);
        match recovered {
            Some(r) => i = r + 10,
            None => break,
        }
    }
    out
}

struct Over {
    first: usize,
    peak: usize,
    seconds: u64,
}

fn over(s: &[Second], target: u64, f: impl Fn(&Second) -> u64) -> Option<Over> {
    let mut o: Option<Over> = None;
    for (i, x) in s.iter().enumerate() {
        if f(x) > target {
            let e = o.get_or_insert(Over { first: i, peak: i, seconds: 0 });
            e.seconds += 1;
            if f(x) > f(&s[e.peak]) {
                e.peak = i;
            }
        }
    }
    o
}

fn gb(b: u64) -> f64 {
    b as f64 / (1u64 << 30) as f64
}

/// How far a session's `vram_ours` column can be trusted (2026-12-18).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ours {
    /// Owners recorded (schema 3, or an old session upgraded): ours = the
    /// system's count less `vram_unknown`, with the owners at the peak.
    Split,
    /// No owners, but `vram_ours` is the whole of ours (an imported log's
    /// ledger, or frames without a session).
    Total,
    /// A live schema-2 session without owners: `vram_ours` held textures,
    /// tiles and targets only (about 7 GB short); not split.
    NotSplit,
}

impl Ours {
    /// From the frames and, where known, the session's schema and whether
    /// it was imported from a log.
    pub fn of(frames: &[crate::schema::FrameRec], schema: Option<u32>, imported: bool) -> Ours {
        if owners_recorded(frames) {
            Ours::Split
        } else if schema.is_some_and(|v| v < 3) && !imported {
            Ours::NotSplit
        } else {
            Ours::Total
        }
    }

    /// A session's.
    pub fn of_session(s: &crate::read::Session) -> Ours {
        // (An old session upgraded from its play log, `crate::upgrade`,
        // has its memory columns filled like an imported one.)
        let filled = s.meta.iter().any(|m| m.key.starts_with("import.") || m.key == crate::upgrade::META_KEY);
        Ours::of(s.frames(), Some(s.header.schema), filled)
    }

    fn of_view(view: &View<'_>) -> Ours {
        match view.source {
            super::Source::Session(s) => Ours::of_session(s),
            _ => Ours::of(view.frames, None, false),
        }
    }
}

/// Which RAM column the goal reads: `ram_commit_less_card` where recorded,
/// else `ram_private` (the working set). (true, label) for the first.
pub fn ram_source(any_commit_less_card: bool) -> (bool, &'static str) {
    if any_commit_less_card {
        (true, "private commit less the card's own memory")
    } else {
        (false, "private working set (ram_commit_less_card not recorded)")
    }
}

/// RAM over 16 GB, VRAM over 12 GB: one verdict each.
pub fn targets(view: &View<'_>) -> Vec<Verdict> {
    let s = view.history;
    let mut out = Vec::new();
    if let Some(o) = over(s, VRAM_TARGET, |x| x.in_use_max) {
        let p = &s[o.peak];
        let ours = p.ours_max.min(p.in_use_max);
        let mut v = Verdict::new(
            if o.seconds >= 60 || p.in_use_max > VRAM_TARGET + VRAM_TARGET / 10 { Severity::Problem } else { Severity::Warning },
            "VRAM use went over the 12 GB target",
        );
        v.what = format!(
            "VRAM in use was over 12 GB for {} s, first at {:.0} s; the peak {:.2} GB at {:.0} s.",
            o.seconds,
            s[o.first].first_us as f64 / 1e6,
            gb(p.in_use_max),
            p.first_us as f64 / 1e6
        );
        let kind = Ours::of_view(view);
        let holes = || format!(" (of which {:.2} GB holes in our pools)", gb(p.holes_max.min(ours)));
        match kind {
            Ours::Split => {
                // (2026-12-18, schema 3: ours = the system's count less what
                // nothing of ours notes; the owners from the VRAM ledger.)
                let top: Vec<String> = top_owners(&p.owners_at_peak, p.unknown_at_peak, 3)
                    .iter()
                    .map(|(n, b)| format!("{n} {:.2} GB", gb(*b)))
                    .collect();
                v.cause = format!(
                    "at the peak: ours {:.2} GB{}, not noted by us {:.2} GB; the largest owners: {}",
                    gb(p.in_use_max.saturating_sub(p.unknown_at_peak)),
                    holes(),
                    gb(p.unknown_at_peak),
                    if top.is_empty() { "none recorded".to_string() } else { top.join(", ") }
                );
                v.confidence = 0.9;
            }
            Ours::Total if p.ours_max > 0 => {
                v.cause = format!(
                    "at the peak: ours {:.2} GB{}, the rest {:.2} GB not noted by us (owners not recorded in the frame records)",
                    gb(ours),
                    holes(),
                    gb(p.in_use_max - ours)
                );
                v.confidence = 0.8;
            }
            _ => {
                v.cause = "not split by owner (this session's vram_ours counted textures, tiles and targets only, and no owners were recorded)".into();
                v.confidence = 0.5;
                v.missing.push("vram_unknown and vram_own_* (memory by owner, schema 3)".into());
            }
        }
        if kind != Ours::NotSplit && p.holes_max > 1 << 30 {
            v.next.push(format!(
                "over 1 GB of holes in our pools: {}",
                switch_advice(view, "MUD_REPACK_UNSEEN", "empties half-empty blocks whose bytes only old copies hold")
            ));
        }
        v.next.push("compare the owners with the report's memory timeline; texture quality and RT settings move the title's share".into());
        v.frames = (s[o.first].first_frame, s[o.peak].last_frame);
        v.us = (s[o.first].first_us, s[o.peak].last_us);
        v.steps = vec![
            step(&s[o.first], format!("VRAM in use {:.2} GB: over 12 GB", gb(s[o.first].in_use_max))),
            step(p, format!("the peak: {:.2} GB", gb(p.in_use_max))),
        ];
        v.key = "memory_targets:vram".into();
        out.push(v);
    }
    // (2026-12-18, schema 3: RAM as the goal counts it is the private commit
    // less the card's own memory; the working set where that is not recorded.)
    let (cl, label) = ram_source(s.iter().any(|x| x.ram_cl_max > 0));
    let ram = move |x: &Second| if cl { x.ram_cl_max } else { x.ram_max };
    if let Some(o) = over(s, RAM_TARGET, ram) {
        let p = &s[o.peak];
        let mut v = Verdict::new(
            if o.seconds >= 60 || ram(p) > RAM_TARGET + RAM_TARGET / 10 { Severity::Problem } else { Severity::Warning },
            "RAM use went over the 16 GB target",
        );
        // (The working set, Task Manager's figure, is the fallback: the
        // private commit alone is far higher on this driver — it counts the
        // card's own memory and the bus mappings — and is not RAM.)
        let commit = if cl {
            String::new()
        } else {
            view.meta("import.ram_commit_peak_mb")
                .and_then(|v| v.parse::<u64>().ok())
                .map(|m| {
                    format!(
                        " (The private commit peaked at {:.1} GB; on this driver it also counts the card's own memory and the bus mappings, so it is not RAM.)",
                        m as f64 / 1024.0
                    )
                })
                .unwrap_or_default()
        };
        v.what = format!(
            "The process's RAM ({label}) was over 16 GB for {} s, first at {:.0} s; the peak {:.2} GB at {:.0} s.{commit}",
            o.seconds,
            s[o.first].first_us as f64 / 1e6,
            gb(ram(p)),
            p.first_us as f64 / 1e6
        );
        let pager: u64 = s[o.first..].iter().map(|x| x.pager_commits).sum();
        v.cause = if pager > 0 {
            format!(
                "not known from the frame records (they hold the total only); the title's streaming was active while over ({pager} pager commits)"
            )
        } else {
            "not known from the frame records (they hold the total only)".into()
        };
        v.confidence = 0.3;
        v.missing.push("RAM by owner (ours, the title's heaps, the driver's): the log's \"RAM by owner\" lines have it, the frame records do not".into());
        v.next.push("Read the log's \"RAM by owner\" lines at the peak (MUD_RAM_HEAPS=1 adds the heaps), or press F4 while it is high to keep a case".into());
        v.frames = (s[o.first].first_frame, s[o.peak].last_frame);
        v.us = (s[o.first].first_us, s[o.peak].last_us);
        v.steps = vec![
            step(&s[o.first], format!("RAM {:.2} GB: over 16 GB", gb(ram(&s[o.first])))),
            step(p, format!("the peak: {:.2} GB", gb(ram(p)))),
        ];
        v.key = "memory_targets:ram".into();
        out.push(v);
    }
    out
}
