//! Lane m-title (2026-12-22; made right by lane fx-title the same day): the
//! title's critical thread taken apart, from events 540-545 (the GPU crate's
//! `titlecrit`): its render phases, the busiest thread's time on the
//! processor by whose code it ran, Anti-Lag 2's hold, and the pager's locks;
//! each a second at a time and at the hitches of the F2 recording.
//!
//! Why: the title's busiest thread needs 15-18 ms of the processor a frame
//! in the busy city (over 65 fps' 15.4 ms by itself) and the title late is
//! the largest hitch class out of the menus; which part is ours and which
//! phase or wait makes the late frames was not measured. These verdicts
//! decide the scheduler port (phase-bound or not), the pager lock change
//! (a convoy or not), Anti-Lag 2's pause (a hold of 1 ms or more), and
//! whether 65 fps can hold where the title is busiest (`title_own`: the
//! title's own work on its busiest thread, our work and the slack at the
//! fences out of it).
//!
//! Lane fx-title: the parts are time on the processor (a wait inside a call
//! of ours is not ours); the render thread's own inline phases are in the
//! phases; the waiting for the card at the fences (spin and short sleeps)
//! is slack, neither our work nor the title's own; seconds and hitches of
//! loading or of our menu (`AUX_NOT_GAME`) are left out; one long wait for
//! the pager's lock is not a convoy.

use std::collections::BTreeMap;

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{EventKind, EventRec};

/// An event's `aux` bit: a hitch's, its cause in bits 0-3.
pub const AUX_HITCH: u16 = 0x2000;
/// An event's `aux` bit: a second with a frame of loading or of our menu,
/// or a hitch in one (the report's hitch rule leaves those frames out).
pub const AUX_NOT_GAME: u16 = 0x4000;
/// The hitch causes (`hitch_cause`'s) that are the title late.
const TITLE_LATE: [u16; 5] = [2, 3, 4, 5, 6];
/// 65 fps' frame (µs).
pub const BUDGET_US: f64 = 15_400.0;
/// Our share of the busiest's time from which an older black box's split
/// (no event 545: spin and wall time in it) warns.
pub const OURS_SHARE: f64 = 0.25;
/// Our work's share of the busiest's time on the processor, and its µs a
/// frame, from which the split warns: where a cut could show over the noise.
pub const WORK_SHARE: f64 = 0.10;
pub const WORK_US: f64 = 1_000.0;
/// Anti-Lag 2's mean hold from which it warns (µs).
pub const AL2_WARN_US: f64 = 1_000.0;
/// A wait for the title's pager lock this long (µs) is a convoy's; a tenth
/// of the seconds (and two at least) with one make the verdict.
pub const CONVOY_US: u64 = 5_000;

fn hitch(e: &EventRec) -> bool {
    e.aux & AUX_HITCH != 0
}

fn not_game(e: &EventRec) -> bool {
    e.aux & AUX_NOT_GAME != 0
}

fn late_hitch(e: &EventRec) -> bool {
    hitch(e) && !not_game(e) && TITLE_LATE.contains(&(e.aux & 0xF))
}

/// A second of the world: not a hitch's event, no loading or menu in it.
fn second(e: &EventRec) -> bool {
    !hitch(e) && !not_game(e)
}

fn frames(e: &EventRec) -> u64 {
    if hitch(e) { 1 } else { u64::from(e.aux & 0x1FFF) }
}

fn cite(v: &mut Verdict, events: &[&EventRec], key: &str) {
    if let (Some(a), Some(b)) = (events.first(), events.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
    v.key = key.into();
}

/// The second halves (events 544, 545) by the frame and `aux` they were
/// sent with: each is sent right after its first half (540, 541) in the
/// same frame with the same `aux`, and a frame sends one second's and one
/// hitch's at most, so the pair is exact. One without its first half is
/// never asked for.
fn halves<'a>(view: &View<'a>, kind: EventKind) -> BTreeMap<(u32, u16), &'a EventRec> {
    let mut m = BTreeMap::new();
    for e in view.events_of(kind) {
        m.entry((e.frame, e.aux)).or_insert(e);
    }
    m
}

fn half<'a>(m: &BTreeMap<(u32, u16), &'a EventRec>, first: &EventRec) -> Option<&'a EventRec> {
    m.get(&(first.frame, first.aux)).copied().filter(|h| h.us >= first.us)
}

fn left_out(n: u64) -> String {
    if n == 0 { String::new() } else { format!(" {n} seconds with loading or our menu in them are left out.") }
}

/// `title_phases` (430): the time on the processor in render phases a frame
/// of the render thread's chain (its own inline phases, then its longest
/// worker; the critical thread's alone from an older black box), the
/// longest phases by id, the worst second, and at the title-late hitches.
/// Warns when it reaches 65 fps' frame in a tenth of the seconds or more, or
/// on average at the title-late hitches: then the phases' order and splits
/// can shorten the title's frame.
pub fn title_phases(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::TitlePhases).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let more = halves(view, EventKind::TitlePhasesMore);
    let (mut f, mut crit, mut all, mut runs, mut seconds, mut over, mut worst, mut skipped) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64, 0f64, 0u64);
    // With the second half: frames, the critical thread's µs on the
    // processor and by the clock, all threads' by the clock, inline µs and
    // runs, frames whose critical thread was the render thread.
    let (mut mf, mut crit_on, mut crit_wall, mut all_wall, mut inline, mut inline_runs, mut crit_inline) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    let mut by_id: BTreeMap<u64, u64> = BTreeMap::new();
    let (mut late_n, mut late_crit) = (0u64, 0u64);
    let mut late_ids: BTreeMap<u64, u64> = BTreeMap::new();
    for e in &events {
        let [r, a] = unpack_u32x2(e.p[0]);
        let [c, _] = unpack_u32x2(e.p[1]);
        let [id1, t1, id2, t2] = unpack_u16x4(e.p[2]);
        let [id3, t3, _, _] = unpack_u16x4(e.p[3]);
        let n = frames(e).max(1);
        let m = half(&more, e);
        // (The chain where it is known, else the critical thread's.)
        let bound = m.map_or(c, |m| unpack_u32x2(m.p[2])[0].max(c));
        if late_hitch(e) {
            late_n += 1;
            late_crit += bound;
            for (id, t) in [(id1, t1), (id2, t2), (id3, t3)] {
                if id != 0xFFFF {
                    *late_ids.entry(id).or_default() += t * 10;
                }
            }
            continue;
        }
        if hitch(e) {
            continue;
        }
        if not_game(e) {
            skipped += 1;
            continue;
        }
        seconds += 1;
        f += n;
        crit += bound;
        all += a;
        runs += r;
        if let Some(m) = m {
            let [cw, aw] = unpack_u32x2(m.p[0]);
            let [io, ir] = unpack_u32x2(m.p[1]);
            let [ci, _] = unpack_u32x2(m.p[3]);
            mf += n;
            crit_on += c;
            crit_wall += cw;
            all_wall += aw;
            inline += io;
            inline_runs += ir;
            crit_inline += ci;
        }
        let mean = bound as f64 / n as f64;
        worst = worst.max(mean);
        if mean >= BUDGET_US {
            over += 1;
        }
        for (id, t) in [(id1, t1), (id2, t2), (id3, t3)] {
            if id != 0xFFFF {
                *by_id.entry(id).or_default() += t * 10 * n;
            }
        }
    }
    let fr = f.max(1) as f64;
    let ids = |m: &BTreeMap<u64, u64>, per: f64| {
        let mut v: Vec<(u64, u64)> = m.iter().map(|(&k, &v)| (k, v)).collect();
        v.sort_by_key(|b| std::cmp::Reverse(b.1));
        let t: Vec<String> = v.iter().take(3).map(|(id, us)| format!("id {id} {:.2} ms", *us as f64 / per / 1e3)).collect();
        if t.is_empty() { "none".to_owned() } else { t.join(", ") }
    };
    let late_mean = if late_n > 0 { late_crit as f64 / late_n as f64 } else { 0.0 };
    let bound = (seconds > 0 && over * 10 >= seconds) || (late_n >= 3 && late_mean >= BUDGET_US);
    let whole = mf > 0 && mf == f;
    let mut v = Verdict::new(
        if bound { Severity::Warning } else { Severity::Info },
        format!(
            "the title's render phases: {} {:.2} ms a frame in them (the worst second {:.2}, {over} of {seconds} seconds at 15.4 ms or more); at \
             {late_n} title-late hitches {:.2} ms",
            if whole { "the render thread's chain, on the processor," } else { "the critical recording thread" },
            crit as f64 / fr / 1e3,
            worst / 1e3,
            late_mean / 1e3
        ),
    );
    v.what = format!(
        "Its longest phases a frame: {}. All recording threads {:.2} ms a frame in {:.0} phases. At the title-late hitches the critical \
         thread's longest: {}.",
        ids(&by_id, fr),
        all as f64 / fr / 1e3,
        runs as f64 / fr,
        ids(&late_ids, late_n.max(1) as f64)
    );
    if mf > 0 {
        let m = mf as f64;
        v.what.push_str(&format!(
            " The chain is the render thread's own phases, run inline ({:.2} ms a frame in {:.1} phases), then its longest worker; the \
             critical thread (the one longest on the processor in phases; the render thread in {:.0} % of the frames) {:.2} ms a frame on \
             the processor, {:.2} by the clock; all threads {:.2} ms a frame in phases by the clock but off the processor (waiting inside \
             them or put aside).",
            inline as f64 / m / 1e3,
            inline_runs as f64 / m,
            crit_inline as f64 * 100.0 / m,
            crit_on as f64 / m / 1e3,
            crit_wall as f64 / m / 1e3,
            all_wall.saturating_sub(all) as f64 / m / 1e3
        ));
    }
    v.what.push_str(&left_out(skipped));
    v.cause = if bound {
        "the title's frame is bound by its render phases on one thread's chain: ordering them longest first and splitting the longest can \
         shorten it"
            .into()
    } else {
        "the render phases fit the frame: the title's late frames come from elsewhere (its streaming and job waits, the pager)".into()
    };
    if whole {
        v.missing.push(
            "the chain is a lower bound of the render thread's frame in the phases' runner: the runner's own code between the phases and \
             its waits for the workers are not in it"
                .into(),
        );
    } else {
        v.missing.push(
            "an older black box, or seconds without event 544: the phases' times are by the clock (a worker put aside or waiting inside a \
             phase reads as critical) and leave out the phases the render thread runs itself: do not decide the scheduler port from it"
                .into(),
        );
    }
    v.next.push(if bound {
        "port the other engine's phase order (longest first) and the lighting split, judged by this verdict and the title-late hitches".into()
    } else {
        "leave the phase scheduler as it is; look at the busiest's split (title_split, title_own) and the pager's locks (pager_lock)".into()
    });
    v.confidence = if !whole {
        0.3
    } else if seconds >= 30 {
        0.7
    } else {
        0.4
    };
    cite(&mut v, &events, "frame:title_phases");
    vec![v]
}

/// The split's sums (µs but the counts): event 541's, then event 545's
/// where a 541 had one.
#[derive(Default, Clone, Copy)]
struct Parts {
    on: u64,
    phases: u64,
    calls: u64,
    pager: u64,
    faults: u64,
    spin: u64,
    kernel: u64,
    kernel_on: u64,
    frames: u64,
    /// Frames of the events that had their second half.
    more: u64,
    fence_on: u64,
    fence_n: u64,
    calls_n: u64,
    faults_n: u64,
    pager_n: u64,
    blocked: u64,
    waits: u64,
}

impl Parts {
    fn add(&mut self, e: &EventRec, more: Option<&EventRec>) {
        let [on, ph] = unpack_u32x2(e.p[0]);
        let [calls, pager] = unpack_u32x2(e.p[1]);
        let [faults, spin] = unpack_u32x2(e.p[2]);
        let [kernel, kon] = unpack_u32x2(e.p[3]);
        self.on += on;
        self.phases += ph;
        self.calls += calls;
        self.pager += pager;
        self.faults += faults;
        self.spin += spin;
        self.kernel += kernel;
        self.kernel_on += kon;
        self.frames += frames(e);
        if let Some(m) = more {
            let [fence_on, fence_n] = unpack_u32x2(m.p[0]);
            let [calls_n, faults_n] = unpack_u32x2(m.p[1]);
            let [pager_n, _] = unpack_u32x2(m.p[2]);
            let [blocked, waits] = unpack_u32x2(m.p[3]);
            self.more += frames(e);
            self.fence_on += fence_on;
            self.fence_n += fence_n;
            self.calls_n += calls_n;
            self.faults_n += faults_n;
            self.pager_n += pager_n;
            self.blocked += blocked;
            self.waits += waits;
        }
    }
    /// Every frame had its second half: the parts are time on the
    /// processor and the short sleeps are known.
    fn whole(&self) -> bool {
        self.frames > 0 && self.more == self.frames
    }
    /// Our work: processor time our code took from the title.
    fn work(&self) -> u64 {
        self.calls + self.pager + self.faults
    }
    /// Waiting for the card at the fences, on the processor.
    fn slack(&self) -> u64 {
        self.spin + self.fence_on
    }
    /// The title's own. The kernel's share is never taken off: it overlaps
    /// the short sleeps and our calls.
    fn own(&self) -> u64 {
        self.on.saturating_sub(self.work() + self.slack())
    }
    /// µs a frame.
    fn a_frame(&self, us: u64) -> f64 {
        us as f64 / self.frames.max(1) as f64
    }
    fn work_share(&self) -> f64 {
        if self.on == 0 { 0.0 } else { self.work() as f64 / self.on as f64 }
    }
    /// An older black box's "ours": spin in it, by the clock.
    fn old_share(&self) -> f64 {
        if self.on == 0 { 0.0 } else { (self.work() + self.spin) as f64 / self.on as f64 }
    }
    fn warns(&self) -> bool {
        self.work_share() >= WORK_SHARE || self.a_frame(self.work()) >= WORK_US
    }
    /// The largest part of our work, as the verdict names it.
    fn largest(&self) -> &'static str {
        let non_wait = self.calls.saturating_sub(self.waits);
        let parts = [
            (non_wait, "our calls (ExecuteCommandLists, DirectStorage, files)"),
            (self.waits, "the present's and the frame events' own work on its thread"),
            (self.pager, "the pager's hand-outs and give-backs"),
            (self.faults, "our guards' faults"),
        ];
        parts.iter().max_by_key(|p| p.0).map_or("none", |p| p.1)
    }
    fn text(&self) -> String {
        let m = |us: u64| self.a_frame(us) / 1e3;
        let each = |us: u64, n: u64| if n == 0 { "none".to_owned() } else { format!("{:.1} a frame, {:.1} µs each", self.a_frame(n), us as f64 / n as f64) };
        let kernel = if self.kernel_on == 0 { "not read".to_owned() } else { format!("{:.0} %", self.kernel as f64 * 100.0 / self.kernel_on as f64) };
        if !self.whole() {
            return format!(
                "{:.2} ms on the processor a frame: our calls {:.2}, the pager {:.2}, our guards' faults {:.2}, fence spin {:.2} (ours {:.0} \
                 %), its own {:.2}; in the kernel {kernel}; in render phases {:.2}",
                m(self.on),
                m(self.calls),
                m(self.pager),
                m(self.faults),
                m(self.spin),
                self.old_share() * 100.0,
                m(self.on.saturating_sub(self.work() + self.spin)),
                m(self.phases)
            );
        }
        format!(
            "{:.2} ms on the processor a frame: our work {:.2} ({:.0} %): our calls {:.2} ({}; {:.2} of it the present's and the frame \
             events'), the pager {:.2} ({}), our guards' faults {:.2} ({}); {:.2} ms more by the clock inside them, blocked off the \
             processor (not taken from the title); waiting for the card at its fences {:.2} (spin {:.2} + {:.0} short sleeps {:.2}); its \
             own {:.2}; in the kernel {kernel}; in render phases {:.2}",
            m(self.on),
            m(self.work()),
            self.work_share() * 100.0,
            m(self.calls),
            each(self.calls.saturating_sub(self.waits), self.calls_n),
            m(self.waits),
            m(self.pager),
            each(self.pager, self.pager_n),
            m(self.faults),
            each(self.faults, self.faults_n),
            m(self.blocked),
            m(self.slack()),
            m(self.spin),
            self.a_frame(self.fence_n),
            m(self.fence_on),
            m(self.own()),
            m(self.phases)
        )
    }
}

/// The world's seconds' and the title-late hitches' sums of the split, the
/// world's seconds one by one, and the seconds left out.
fn split_of(more: &BTreeMap<(u32, u16), &EventRec>, events: &[&EventRec]) -> (Parts, Parts, Vec<Parts>, u64) {
    let (mut all, mut late, mut each, mut skipped) = (Parts::default(), Parts::default(), Vec::new(), 0u64);
    for e in events {
        let m = half(more, e);
        if late_hitch(e) {
            late.add(e, m);
        } else if second(e) {
            all.add(e, m);
            let mut one = Parts::default();
            one.add(e, m);
            each.push(one);
        } else if !hitch(e) {
            skipped += 1;
        }
    }
    (all, late, each, skipped)
}

/// `title_split` (431): the busiest title thread's time on the processor by
/// whose code it ran, over the drive and at the title-late hitches: our
/// work (calls, pager, faults: time on the processor), the slack at the
/// fences (spin and short sleeps: waiting for the card), its own. Warns
/// when our work is a tenth of its time or 1 ms a frame, in either: slack
/// does not count (it cannot be cut into frame time). From an older black
/// box (no event 545) it reads as it did: ours with the spin, a quarter.
pub fn title_split(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::TitleSplit).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let (all, late, _, skipped) = split_of(&halves(view, EventKind::TitleSplitMore), &events);
    let whole = all.whole() && (late.frames == 0 || late.whole());
    let mut v;
    if whole {
        let warn = all.warns() || (late.frames >= 3 && late.warns());
        let ms = |p: &Parts, us: u64| p.a_frame(us) / 1e3;
        v = Verdict::new(
            if warn { Severity::Warning } else { Severity::Info },
            format!(
                "the title's busiest thread: our work {:.2} ms a frame ({:.0} % of its {:.2} ms on the processor), waiting for the card at \
                 the fence {:.2} ms, its own work {:.2} ms, over {} frames; at {} title-late hitches our work {:.2} ms, its own {:.2}",
                ms(&all, all.work()),
                all.work_share() * 100.0,
                ms(&all, all.on),
                ms(&all, all.slack()),
                ms(&all, all.own()),
                all.frames,
                late.frames,
                ms(&late, late.work()),
                ms(&late, late.own())
            ),
        );
        v.cause = if warn {
            format!(
                "our code on the title's critical thread is worth cutting: the largest part is {}",
                if all.warns() { all.largest() } else { late.largest() }
            )
        } else {
            format!(
                "what we add to the title's critical thread is waiting at the frame throttle (slack: MUD_FENCE_WAIT frees the core, it \
                 does not shorten the frame) and {:.2} ms of our work a frame; its own work is the title's",
                ms(&all, all.work())
            )
        };
        if ms(&all, all.slack()) >= 1.0 {
            v.next.push("E2: MUD_FENCE_WAIT, a standing A/B judged by this verdict's slack (spin + short sleeps), not the spin alone".into());
        }
        if late.frames >= 3 && ms(&late, late.pager) >= 0.5 {
            v.next.push("E3 gate G3: the pager's commits out of the title's lock (the pager is 0.5 ms or more at the title-late hitches)".into());
        }
        if ms(&all, all.faults) >= 0.3 {
            v.next.push("guards: keep written blocks open longer (fewer faults of the title's code)".into());
        }
        if ms(&all, all.calls) >= 0.5 {
            v.next.push("name the call family in the F2 frame lines (\"the title in our calls\") before any cut".into());
        }
        v.missing.push(
            "the kernel's exception dispatch around our handler is not in the faults' part (some 2-4 µs a fault): it is in its own and the \
             kernel's share"
                .into(),
        );
        v.missing.push(
            "the kernel's share is by the clock's tick and overlaps the other parts (the fence's short sleeps, our calls' system calls): \
             it is never taken from its own"
                .into(),
        );
        v.missing.push(
            "the spin and the short sleeps are by the clock, and the short sleeps' time has our timing of them in it, which runs only \
             while F2 records: not all of that slack is processor time MUD_FENCE_WAIT frees with F2 off"
                .into(),
        );
        v.missing.push("the busiest is chosen each frame by its whole time on the processor, the slack in it".into());
        v.confidence = if all.frames >= 600 { 0.7 } else { 0.4 };
    } else {
        let warn = all.old_share() >= OURS_SHARE || (late.frames >= 3 && late.old_share() >= OURS_SHARE);
        v = Verdict::new(
            if warn { Severity::Warning } else { Severity::Info },
            format!(
                "the title's busiest thread: ours {:.0} % of its time on the processor over {} frames, {:.0} % at {} title-late hitches",
                all.old_share() * 100.0,
                all.frames,
                late.old_share() * 100.0,
                late.frames
            ),
        );
        v.cause = if warn {
            "a large part of the title's critical thread runs our code: our calls, the pager or our guards' faults, or spinning at fences".into()
        } else {
            "the title's critical thread runs its own code: what it needs of the processor is the title's, not ours".into()
        };
        v.missing.push(
            "an older black box (no event 545): our parts are wall time (a wait inside our call counts in it), the fence's short sleeps are \
             in its own, and the spin (slack) is in ours: do not decide a cut or the 65 fps question from it"
                .into(),
        );
        v.confidence = 0.3;
    }
    v.what = format!(
        "Over the drive: {}. At the title-late hitches: {}.{}",
        all.text(),
        if late.frames > 0 { late.text() } else { "none".into() },
        left_out(skipped)
    );
    v.next.push("the F2 recording's hitch lines end with \"title critical:\", the frame's parts".into());
    cite(&mut v, &events, "frame:title_split");
    vec![v]
}

/// `title_own` (434): the title's own work on its busiest thread a frame
/// (its time on the processor less our work and the slack at the fences),
/// second by second: the mean, the 90th percentile of the seconds, and the
/// share of seconds over 65 fps' 15.4 ms and over 14 ms. Warns when the
/// 90th percentile is over 15.4 ms: in those seconds the title's own work
/// alone does not fit 65 fps, whatever we cut. Needs event 545 (the short
/// sleeps and the parts on the processor); says so without it.
pub fn title_own(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::TitleSplit).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let more = halves(view, EventKind::TitleSplitMore);
    let (all, late, each, skipped) = split_of(&more, &events);
    let mut own: Vec<f64> = each.iter().filter(|p| p.whole()).map(|p| p.a_frame(p.own())).collect();
    if own.is_empty() {
        let mut v = Verdict::new(
            Severity::Info,
            "the title's own work on its busiest thread: not known (an older black box, or no second of the world recorded with F2)",
        );
        v.missing.push("event 545 (title_split_more): without the short sleeps at the fences and our parts on the processor, its own is not told".into());
        v.confidence = 0.2;
        cite(&mut v, &events, "frame:title_own");
        return vec![v];
    }
    own.sort_by(f64::total_cmp);
    let n = own.len();
    let p90 = own[((n * 9).div_ceil(10)).clamp(1, n) - 1];
    let over = |us: f64| own.iter().filter(|&&o| o > us).count() as f64 * 100.0 / n as f64;
    let most = events
        .iter()
        .filter(|e| second(e))
        .filter_map(|e| half(&more, e).map(|m| unpack_u32x2(m.p[2])[1]))
        .max()
        .unwrap_or(0);
    let warn = n >= 10 && p90 > BUDGET_US;
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!(
            "the title's own work on its busiest thread: {:.2} ms a frame, the 90th percentile of {n} seconds {:.2} ms; {:.0} % of the \
             seconds over 15.4 ms, {:.0} % over 14 ms",
            all.a_frame(all.own()) / 1e3,
            p90 / 1e3,
            over(BUDGET_US),
            over(14_000.0)
        ),
    );
    v.what = format!(
        "Its own is its time on the processor ({:.2} ms a frame) less our work on it ({:.2}) and its waiting for the card at the fences \
         ({:.2}); the longest single frame's {:.1} ms; at {} title-late hitches {:.2} ms.{}",
        all.a_frame(all.on) / 1e3,
        all.a_frame(all.work()) / 1e3,
        all.a_frame(all.slack()) / 1e3,
        most as f64 / 1e3,
        late.frames,
        late.a_frame(late.own()) / 1e3,
        left_out(skipped)
    );
    v.cause = if warn {
        "the title's own work alone does not fit 65 fps in these seconds: its busiest thread needs more than 15.4 ms of the processor a \
         frame for the title's own code, and no cut of our share moves that"
            .into()
    } else {
        "the title's own work on its busiest thread fits 65 fps' frame in nine seconds of ten: where the frame is longer, the cause is \
         not that thread's own work"
            .into()
    };
    v.next.push(if warn {
        "C1 / M-8: 65 fps where the content allows; name the places of the seconds over 15.4 ms (the F2 frame lines of those seconds)".into()
    } else {
        "the 65 fps goal is not ruled out by the title's own work here: go on with the card's and our line's parts".into()
    });
    v.missing.push(
        "its own a frame follows the frame's length too (a longer frame lets the thread do more a frame): in seconds whose frames were \
         long for another reason (the card) the figure overstates what the title needs; weigh the seconds where the title was the limit"
            .into(),
    );
    v.missing.push("the busiest thread is chosen each frame: its own may be two threads' in turn; a thread put aside is not in it".into());
    v.missing.push("the spin and short sleeps taken off are by the clock: a little of its own may be in them".into());
    v.confidence = if n >= 30 { 0.7 } else { 0.4 };
    cite(&mut v, &events, "frame:title_own");
    vec![v]
}

/// `al2_hold` (432): Anti-Lag 2's hold of the title's input thread a frame,
/// the longest, holds of 1 ms or more, our own holds there, and at the
/// title-late hitches. Warns when it holds 1 ms or more a frame.
pub fn al2_hold(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::Al2Hold).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let (mut holds, mut held, mut most, mut slow, mut ours, mut ours_most, mut paused, mut on) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64, 0u64, false);
    let (mut late_n, mut late_held) = (0u64, 0u64);
    for e in &events {
        let [n, us] = unpack_u32x2(e.p[0]);
        let [m, s] = unpack_u32x2(e.p[1]);
        let [o, om] = unpack_u32x2(e.p[2]);
        let [p, active] = unpack_u32x2(e.p[3]);
        if late_hitch(e) {
            late_n += 1;
            late_held += us + o;
            continue;
        }
        if !second(e) {
            continue;
        }
        holds += n;
        held += us;
        most = most.max(m);
        slow += s;
        ours += o;
        ours_most = ours_most.max(om);
        paused += p;
        on |= active != 0;
    }
    let mean = if holds == 0 { 0.0 } else { held as f64 / holds as f64 };
    let warn = mean >= AL2_WARN_US;
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!(
            "Anti-Lag 2 ({}) held the title's input thread {:.2} ms a frame over {holds} frames (the longest {:.2} ms, {slow} of 1 ms or \
             more); at {late_n} title-late hitches {:.2} ms with our holds",
            if on { "on" } else { "off" },
            mean / 1e3,
            most as f64 / 1e3,
            if late_n == 0 { 0.0 } else { late_held as f64 / late_n as f64 / 1e3 }
        ),
    );
    v.what = format!(
        "Our own holds before the input read (MUD_FRAME_LATENCY, MUD_INPUT_LATE, MUD_INPUT_SLACK) {:.1} ms in all (the longest {:.2} ms); \
         frames with Anti-Lag 2 paused for frame generation {paused}.",
        ours as f64 / 1e3,
        ours_most as f64 / 1e3
    );
    v.cause = if warn {
        "the driver sleeps the title's thread 1 ms or more a frame: in frames the title limits, that is time it could have worked".into()
    } else {
        "Anti-Lag 2's hold is short: it does not make the title late".into()
    };
    if warn {
        v.next.push("pause Anti-Lag 2 while the title is the limit (A7-1), an A/B in the city".into());
    }
    v.confidence = 0.6;
    cite(&mut v, &events, "frame:al2_hold");
    vec![v]
}

/// `pager_lock` (433): the title's pager lock our hand-outs take (waits and
/// holds), our pager's state lock, the mapping's write lock in commits and
/// decommits, over the drive and at the title-late hitches. Warns on a
/// convoy: a wait of 5 ms or more in a tenth of the world's seconds (two at
/// least: one long wait, a load's, is not a convoy), or 2 ms or more on
/// average at the title-late hitches.
pub fn pager_lock(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::PagerLock).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let (mut takes, mut wait, mut held, mut held_most, mut wait_most, mut state, mut map, mut map_most, mut f) =
        (0u64, 0u64, 0u64, 0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    let (mut seconds, mut long, mut skipped) = (0u64, 0u64, 0u64);
    let (mut late_n, mut late_wait, mut late_held) = (0u64, 0u64, 0u64);
    for e in &events {
        let [t, w] = unpack_u32x2(e.p[0]);
        let [h, hm] = unpack_u32x2(e.p[1]);
        let [wm, s] = unpack_u32x2(e.p[2]);
        let [m, mm] = unpack_u32x2(e.p[3]);
        if late_hitch(e) {
            late_n += 1;
            late_wait += w + s + m;
            late_held += h;
            continue;
        }
        if hitch(e) {
            continue;
        }
        if not_game(e) {
            skipped += 1;
            continue;
        }
        seconds += 1;
        if wm >= CONVOY_US {
            long += 1;
        }
        f += frames(e);
        takes += t;
        wait += w;
        held += h;
        held_most = held_most.max(hm);
        wait_most = wait_most.max(wm);
        state += s;
        map += m;
        map_most = map_most.max(mm);
    }
    let late_mean = if late_n == 0 { 0.0 } else { late_wait as f64 / late_n as f64 };
    let convoy = (long >= 2 && long * 10 >= seconds) || (late_n >= 3 && late_mean >= 2_000.0);
    let fr = f.max(1) as f64;
    let mut v = Verdict::new(
        if convoy { Severity::Warning } else { Severity::Info },
        format!(
            "the pager's locks: the title's lock waited {:.3} ms a frame (the longest {:.2} ms; {long} of {seconds} seconds with a wait of 5 \
             ms or more) in {:.1} takes a frame; at {late_n} title-late hitches {:.2} ms waited for the pager's locks",
            wait as f64 / fr / 1e3,
            wait_most as f64 / 1e3,
            takes as f64 / fr,
            late_mean / 1e3
        ),
    );
    v.what = format!(
        "Held {:.3} ms a frame (the longest {:.2} ms); the pager's state lock waited {:.3} ms a frame in the title's hand-outs and \
         give-backs; the mapping's write lock in its commits and decommits {:.3} ms a frame (the longest {:.2} ms); held at the title-late \
         hitches {:.2} ms on average.{}",
        held as f64 / fr / 1e3,
        held_most as f64 / 1e3,
        state as f64 / fr / 1e3,
        map as f64 / fr / 1e3,
        map_most as f64 / 1e3,
        if late_n == 0 { 0.0 } else { late_held as f64 / late_n as f64 / 1e3 },
        left_out(skipped)
    );
    v.cause = if convoy {
        "the title's threads queue behind the pager's commits under its lock: a convoy".into()
    } else {
        "no convoy on the pager's locks: the commits under them do not hold the title's threads long".into()
    };
    v.next.push(if convoy {
        "A15-2: the commits out of the title's lock (or ahead of it), an A/B judged by this verdict and the title-late hitches".into()
    } else {
        "leave the pager's locking as it is (A15-2 not worth building)".into()
    });
    v.missing.push("the waits for the title's lock are every thread's that takes it through the pager, ours with the title's".into());
    v.confidence = 0.6;
    cite(&mut v, &events, "memory:pager_lock");
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn rec(kind: EventKind, us: u64, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: us, us, frame: (us / 16_000) as u32, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    fn phases(us: u64, aux: u16, crit_ms: u64) -> EventRec {
        let n = if aux & AUX_HITCH != 0 { 1 } else { u64::from(aux & 0x1FFF) };
        rec(
            EventKind::TitlePhases,
            us,
            aux,
            [pack_u32x2(40 * n, n * 30_000), pack_u32x2(n * crit_ms * 1000, crit_ms * 1000 + 2000), pack_u16x4(7, 600, 12, 300), pack_u16x4(3, 100, 7, 900)],
        )
    }

    /// 544 for the 540 at `us`: the chain `chain_ms` a frame, `inline_ms` of
    /// it inline.
    fn phases_more(us: u64, aux: u16, chain_ms: u64, inline_ms: u64) -> EventRec {
        let n = if aux & AUX_HITCH != 0 { 1 } else { u64::from(aux & 0x1FFF) };
        rec(
            EventKind::TitlePhasesMore,
            us + 1,
            aux,
            [pack_u32x2(n * 11_000, n * 36_000), pack_u32x2(n * inline_ms * 1000, n * 6), pack_u32x2(n * chain_ms * 1000, chain_ms * 1000 + 500), pack_u32x2(n / 2, 0)],
        )
    }

    #[test]
    fn phases_warn_when_the_critical_thread_fills_the_frame() {
        // An older black box: 540 alone reads as it did, with less trust.
        let e: Vec<EventRec> = (0..10).map(|i| phases(i * 1_000_000, 60, 9)).collect();
        let v = title_phases(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("the critical recording thread 9.00 ms a frame in them (the worst second 9.00, 0 of 10 seconds"), "{}", v[0].title);
        assert!(v[0].what.starts_with("Its longest phases a frame: id 7 6.00 ms, id 12 3.00 ms, id 3 1.00 ms."), "{}", v[0].what);
        assert!(v[0].missing[0].contains("an older black box") && v[0].confidence < 0.35, "{:?}", v[0].missing);
        let mut e: Vec<EventRec> = (0..10).map(|i| phases(i * 1_000_000, 60, if i == 0 { 16 } else { 9 })).collect();
        e.push(rec(
            EventKind::TitlePhases,
            20_000_000,
            AUX_HITCH | 6,
            [pack_u32x2(40, 0), pack_u32x2(17_000, 17_000), pack_u16x4(7, 1200, 0xFFFF, 0), pack_u16x4(0xFFFF, 0, 7, 1200)],
        ));
        let v = title_phases(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("1 of 10 seconds") && v[0].title.contains("at 1 title-late hitches 17.00 ms"), "{}", v[0].title);
        assert!(title_phases(&view(&[])).is_empty());
    }

    /// The render thread's own inline phases are in the judgement: a
    /// critical worker of 9 ms fits, the chain of 16 ms does not.
    #[test]
    fn the_render_thread_s_inline_phases_count_in_the_chain() {
        let mut e = Vec::new();
        for i in 0..10u64 {
            e.push(phases(i * 1_000_000, 60, 9));
            e.push(phases_more(i * 1_000_000, 60, if i < 2 { 16 } else { 12 }, 5));
        }
        e.sort_by_key(|e| e.us);
        let v = title_phases(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning, "{}", v[0].title);
        assert!(v[0].title.contains("the render thread's chain, on the processor, 12.80 ms a frame in them (the worst second 16.00, 2 of 10 seconds"), "{}", v[0].title);
        assert!(v[0].what.contains("run inline (5.00 ms a frame in 6.0 phases)"), "{}", v[0].what);
        assert!(v[0].what.contains("the render thread in 50 % of the frames) 9.00 ms a frame on the processor, 11.00 by the clock; all threads 6.00 ms"), "{}", v[0].what);
        assert!(v[0].missing[0].contains("lower bound"));
        // All chains at 12 ms: fits.
        let e: Vec<EventRec> = (0..10u64).flat_map(|i| [phases(i * 1_000_000, 60, 9), phases_more(i * 1_000_000, 60, 12, 5)]).collect();
        assert_eq!(title_phases(&view(&e))[0].severity, Severity::Info);
    }

    /// Seconds and hitches of loading or of our menu are left out.
    #[test]
    fn loading_and_menu_seconds_are_left_out() {
        let mut e: Vec<EventRec> = (0..10).map(|i| phases(i * 1_000_000, 60, 9)).collect();
        e.push(phases(10_000_000, 60 | AUX_NOT_GAME, 40));
        e.push(phases(11_000_000, 60 | AUX_NOT_GAME, 40));
        for i in 0..3 {
            e.push(phases(12_000_000 + i * 16_000, AUX_HITCH | AUX_NOT_GAME | 6, 40));
        }
        let v = title_phases(&view(&e));
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].title);
        assert!(v[0].title.contains("0 of 10 seconds") && v[0].title.contains("at 0 title-late hitches"), "{}", v[0].title);
        assert!(v[0].what.ends_with("2 seconds with loading or our menu in them are left out."), "{}", v[0].what);
    }

    /// 541 a second of 60 frames: µs a frame of each part.
    fn split(us: u64, aux: u16, on: u64, calls: u64, pager: u64, faults: u64, spin: u64) -> EventRec {
        let n = if aux & AUX_HITCH != 0 { 1 } else { u64::from(aux & 0x1FFF) };
        rec(
            EventKind::TitleSplit,
            us,
            aux,
            [pack_u32x2(n * on, n * 8_000), pack_u32x2(n * calls, n * pager), pack_u32x2(n * faults, n * spin), pack_u32x2(n * on / 10, n * on)],
        )
    }

    /// 545 for the 541 at `us`: µs a frame in short sleeps.
    fn split_more(us: u64, aux: u16, fence_on: u64, own_most: u64) -> EventRec {
        let n = if aux & AUX_HITCH != 0 { 1 } else { u64::from(aux & 0x1FFF) };
        rec(
            EventKind::TitleSplitMore,
            us + 1,
            aux,
            [pack_u32x2(n * fence_on, n * 16_000), pack_u32x2(n * 180, n * 12), pack_u32x2(n * 40, own_most), pack_u32x2(n * 2_000, n * 100)],
        )
    }

    /// An older black box (541 alone) reads as it did.
    #[test]
    fn the_split_alone_tells_our_share_as_before() {
        let second = |calls_ms: u64| split(1_000_000, 60, 16_000, calls_ms * 1000, 500, 200, 1_500);
        let v = title_split(&view(&[second(1)]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("ours 20 % of its time on the processor over 60 frames"), "{}", v[0].title);
        assert!(
            v[0].what.contains(
                "16.00 ms on the processor a frame: our calls 1.00, the pager 0.50, our guards' faults 0.20, fence spin 1.50 (ours 20 %), its own 12.80; in the kernel 10 %; in render phases 8.00"
            ),
            "{}",
            v[0].what
        );
        assert!(v[0].missing[0].contains("an older black box"));
        let v = title_split(&view(&[second(3)]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(title_split(&view(&[])).is_empty());
        // And its own is not told from it.
        let v = title_own(&view(&[second(1)]));
        assert!(v[0].title.contains("not known") && v[0].severity == Severity::Info, "{}", v[0].title);
    }

    /// Slack-heavy seconds (spin and short sleeps 2.7 of 10 ms, our work
    /// 0.4) are no warning and point at MUD_FENCE_WAIT; the slack and our
    /// work are out of its own, the kernel's share is not taken off again.
    #[test]
    fn slack_at_the_fence_is_not_our_work() {
        let mut e = Vec::new();
        for i in 0..12u64 {
            e.push(split(i * 1_000_000, 60, 10_000, 300, 50, 50, 1_100));
            e.push(split_more(i * 1_000_000, 60, 1_600, 8_000));
        }
        let v = title_split(&view(&e));
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].title);
        assert!(
            v[0].title.contains("our work 0.40 ms a frame (4 % of its 10.00 ms on the processor), waiting for the card at the fence 2.70 ms, its own work 6.90 ms, over 720 frames"),
            "{}",
            v[0].title
        );
        assert!(v[0].next.iter().any(|n| n.contains("MUD_FENCE_WAIT")), "{:?}", v[0].next);
        assert!(v[0].cause.contains("waiting at the frame throttle"));
        assert!(v[0].what.contains("our calls 0.30 (180.0 a frame, 1.1 µs each; 0.10 of it the present's and the frame events')"), "{}", v[0].what);
        assert!(v[0].what.contains("2.00 ms more by the clock inside them, blocked off the processor"), "{}", v[0].what);
        assert!(v[0].what.contains("waiting for the card at its fences 2.70 (spin 1.10 + 16000 short sleeps 1.60); its own 6.90; in the kernel 10 %"), "{}", v[0].what);
        let v = title_own(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("6.90 ms a frame, the 90th percentile of 12 seconds 6.90 ms; 0 % of the seconds over 15.4 ms"), "{}", v[0].title);
        assert!(v[0].what.contains("the longest single frame's 8.0 ms"), "{}", v[0].what);
    }

    /// Our work of 1 ms a frame or a tenth of the thread warns, and names
    /// its largest part; three title-late hitches with it warn too.
    #[test]
    fn our_work_on_the_thread_warns() {
        let pair = |us: u64, aux: u16, calls: u64, pager: u64| [split(us, aux, 16_000, calls, pager, 50, 3_000), split_more(us, aux, 1_000, 0)];
        let e: Vec<EventRec> = (0..12u64).flat_map(|i| pair(i * 1_000_000, 60, 1_200, 50)).collect();
        let v = title_split(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].cause.contains("the largest part is our calls"), "{}", v[0].cause);
        assert!(v[0].next.iter().any(|n| n.contains("name the call family")));
        // Small over the drive, the pager large at the late hitches.
        let mut e: Vec<EventRec> = (0..12u64).flat_map(|i| pair(i * 1_000_000, 60, 200, 50)).collect();
        assert_eq!(title_split(&view(&e))[0].severity, Severity::Info);
        for i in 0..3u64 {
            e.extend(pair(20_000_000 + i * 32_000, AUX_HITCH | 2, 200, 1_800));
        }
        // (A menu hitch with a huge pager part does not count.)
        e.extend(pair(30_000_000, AUX_HITCH | AUX_NOT_GAME | 2, 200, 9_000));
        let v = title_split(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning, "{}", v[0].title);
        assert!(v[0].title.contains("at 3 title-late hitches our work 2.05 ms"), "{}", v[0].title);
        assert!(v[0].cause.contains("the pager's hand-outs"), "{}", v[0].cause);
        assert!(v[0].next.iter().any(|n| n.contains("E3 gate G3")));
    }

    /// The second half pairs with its first by frame and `aux` exactly: one
    /// without a first half is ignored, and a hitch's does not serve the
    /// second's of the same frame.
    #[test]
    fn the_second_half_pairs_exactly() {
        let e = vec![
            split(1_000_000, 60, 10_000, 300, 0, 0, 1_000),
            // The same frame's hitch's second half: not this second's.
            split_more(1_000_000, AUX_HITCH | 2, 9_000, 0),
            // Another frame's: no first half.
            split_more(5_000_000, 60, 9_000, 0),
        ];
        let v = title_split(&view(&e));
        assert!(v[0].missing.iter().any(|m| m.contains("an older black box")), "unpaired: read as 541 alone");
        let mut e = e;
        e.push(split_more(1_000_000, 60, 2_000, 0));
        let v = title_split(&view(&e));
        assert!(v[0].title.contains("waiting for the card at the fence 3.00 ms, its own work 6.70 ms"), "{}", v[0].title);
    }

    /// The 65 fps question: seconds whose own work is over 15.4 ms at the
    /// 90th percentile warn; 12 ms do not; loading seconds are not in it.
    #[test]
    fn the_title_s_own_work_over_the_frame_warns() {
        let pair = |us: u64, aux: u16, on: u64| [split(us, aux, on, 300, 0, 0, 500), split_more(us, aux, 1_200, on)];
        let mut e: Vec<EventRec> = (0..20u64).flat_map(|i| pair(i * 1_000_000, 60, if i < 16 { 14_000 } else { 18_000 })).collect();
        let v = title_own(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning, "{}", v[0].title);
        assert!(v[0].title.contains("the 90th percentile of 20 seconds 16.00 ms; 20 % of the seconds over 15.4 ms, 20 % over 14 ms"), "{}", v[0].title);
        assert!(v[0].cause.contains("does not fit 65 fps"));
        let quiet: Vec<EventRec> = (0..20u64).flat_map(|i| pair(i * 1_000_000, 60, 14_000)).collect();
        let v = title_own(&view(&quiet));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("12.00 ms a frame, the 90th percentile of 20 seconds 12.00 ms"), "{}", v[0].title);
        // Loading seconds at 30 ms: left out.
        e.truncate(32);
        for i in 0..10u64 {
            e.extend(pair(40_000_000 + i * 1_000_000, 60 | AUX_NOT_GAME, 30_000));
        }
        let v = title_own(&view(&e));
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].title);
        assert!(v[0].what.ends_with("10 seconds with loading or our menu in them are left out."), "{}", v[0].what);
    }

    #[test]
    fn a_long_al2_hold_warns() {
        let second = |held_us: u64| rec(EventKind::Al2Hold, 1, 60, [pack_u32x2(60, 60 * held_us), pack_u32x2(3_000, 4), pack_u32x2(0, 0), pack_u32x2(0, 1)]);
        let v = al2_hold(&view(&[second(300)]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("Anti-Lag 2 (on) held the title's input thread 0.30 ms a frame over 60 frames (the longest 3.00 ms, 4 of 1 ms"), "{}", v[0].title);
        let mut e = vec![second(1_200)];
        e.push(rec(EventKind::Al2Hold, 2, AUX_HITCH | 6, [pack_u32x2(1, 2_500), 0, pack_u32x2(500, 500), 0]));
        // (A menu hitch's hold is not a title-late hitch's.)
        e.push(rec(EventKind::Al2Hold, 3, AUX_HITCH | AUX_NOT_GAME | 6, [pack_u32x2(1, 9_500), 0, pack_u32x2(500, 500), 0]));
        let v = al2_hold(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("at 1 title-late hitches 3.00 ms"), "{}", v[0].title);
    }

    #[test]
    fn a_pager_lock_convoy_warns() {
        let second = |us: u64, aux: u16, wait_most: u64| {
            rec(EventKind::PagerLock, us, aux, [pack_u32x2(3000, 6_000), pack_u32x2(30_000, 900), pack_u32x2(wait_most, 1_200), pack_u32x2(600, 400)])
        };
        let v = pager_lock(&view(&[second(1, 60, 800)]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("waited 0.100 ms a frame (the longest 0.80 ms; 0 of 1 seconds with a wait of 5 ms or more) in 50.0 takes a frame"), "{}", v[0].title);
        assert!(v[0].next[0].contains("not worth building"));
        // One long wait in a drive, and a load's long waits: no convoy.
        let mut e: Vec<EventRec> = (0..20u64).map(|i| second(i * 1_000_000, 60, if i == 4 { 7_000 } else { 80 })).collect();
        e.extend((0..5u64).map(|i| second(30_000_000 + i * 1_000_000, 60 | AUX_NOT_GAME, 9_000)));
        let v = pager_lock(&view(&e));
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].title);
        assert!(v[0].title.contains("the longest 7.00 ms; 1 of 20 seconds"), "{}", v[0].title);
        assert!(v[0].what.ends_with("5 seconds with loading or our menu in them are left out."), "{}", v[0].what);
        // A tenth of the seconds with one: a convoy.
        let e: Vec<EventRec> = (0..20u64).map(|i| second(i * 1_000_000, 60, if i < 2 { 7_000 } else { 80 })).collect();
        assert_eq!(pager_lock(&view(&e))[0].severity, Severity::Warning);
        let mut e = vec![second(1, 60, 800)];
        for i in 0..3 {
            e.push(rec(EventKind::PagerLock, 10 + i, AUX_HITCH | 2, [pack_u32x2(40, 2_500), pack_u32x2(3_000, 1_000), 0, 0]));
        }
        let v = pager_lock(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("at 3 title-late hitches 2.50 ms"), "{}", v[0].title);
    }
}
