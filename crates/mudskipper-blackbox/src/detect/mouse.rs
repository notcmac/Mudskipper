//! Lane D01 mouse port (2026-12-22): verdicts on the mouse camera port
//! (ported from larp-more-better v0.8.1 (GPL-3.0) `mousehook.rs`), off by
//! default behind `MUD_MOUSE_PORT` and its sub-switches.
//!
//! - `mouse_setup` (546), from events 660 and 661: how the mouse turns the
//!   camera (the stick, or the direct 1:1 hook with its smoothing and
//!   sensitivity) and where Raw Input goes (its own thread or the title's
//!   window); warns when the direct camera or the thread was asked for but
//!   did not come up.
//! - `mouse_look` (547), from event 662: raw packets and look calls a
//!   second, the second camera's share of the engine tick's delta, the look
//!   interval; warns on a look gap over 50 ms with packets coming
//!   (`look_gap`), and on calls that got no counts while packets were coming
//!   (`motion_lag`, the raw thread's A/B).
//! - `mouse_drops` (548), from event 664: counts dropped at unlock, focus
//!   loss, F1 and the weapon wheel (expected) and by stale hand-outs after a
//!   hitch of 350 ms or more (`turn_lost`, warns).
//! - `input_poll` (549), from event 663: the input poll's interval asked
//!   against measured and its cost on one core; warns when it runs late or
//!   costs more than 5% of a core.

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{EventKind, EventRec};

/// The stats window of events 662 and 663, in seconds.
const WINDOW_S: f64 = 2.0;

/// The cited events' ids: the first eight.
fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

fn smooth_words(smooth: u64) -> String {
    match smooth & 0xff {
        1 => "smooth auto".into(),
        2 => format!("smooth fixed {:.2}", ((smooth >> 8) & 0xffff) as f64 / 1000.0),
        _ => "smooth off".into(),
    }
}

fn camera_state_words(state: u64) -> &'static str {
    match state {
        0 => "stick (default)",
        1 => "direct 1:1",
        2 => "stick: the title's code differs, no hook",
        3 => "stick: the hook's return stub failed",
        4 => "stick: the hook's entry failed",
        5 => "stick: PC keys off (MUD_KBM_PC)",
        _ => "unknown",
    }
}

fn thread_state_words(state: u64) -> &'static str {
    match state {
        1 => "on its own thread",
        2 => "on the title's window (the thread failed)",
        3 => "on the title's window (the thread did not answer within 500 ms)",
        4 => "on the title's window (thread off by switch)",
        5 => "on the title's window",
        6 => "nowhere (the title's window's registration failed)",
        _ => "unknown",
    }
}

/// `mouse_setup` (546).
pub fn mouse_setup(view: &View<'_>) -> Vec<Verdict> {
    let cams: Vec<&EventRec> = view.events_of(EventKind::MouseCamera).collect();
    let threads: Vec<&EventRec> = view.events_of(EventKind::MouseRawThread).collect();
    let Some(cam) = cams.last().copied() else {
        if threads.is_empty() {
            return Vec::new();
        }
        // Thread events without the camera's: still say where Raw Input went.
        let mut v = Verdict::new(Severity::Info, "mouse camera: no setup record (event 660 missing)");
        cite(&mut v, &threads);
        v.key = "input:mouse_setup".into();
        return vec![v];
    };
    let state = cam.p[0];
    let source = cam.p[3];
    let [sens_bits, mouse_sens_bits] = unpack_u32x2(cam.p[2]);
    let rad = f32::from_bits(sens_bits as u32);
    let mouse_sens = f32::from_bits(mouse_sens_bits as u32);
    let direct_asked = source & 0b111 != 0;
    // The thread's states: a state 3 then 1 is the harmless give-up race (the thread still took the mouse once).
    let thread_up = threads.iter().any(|e| e.p[0] == 1);
    let first_up = threads.iter().find(|e| e.p[0] == 1);
    let thread_failed = threads.iter().any(|e| matches!(e.p[0], 2 | 3));
    let window_failed = threads.iter().any(|e| e.p[0] == 6);
    let last_thread = threads.last().map(|e| e.p[0]);

    let mut title = if state == 1 {
        format!("mouse camera: direct 1:1 ({}, {rad:.4} rad/count, MUD_MOUSE_SENS {mouse_sens:.2})", smooth_words(cam.p[1]))
    } else {
        format!("mouse camera: {}", camera_state_words(state))
    };
    if let Some(up) = first_up {
        let priority = match up.p[1] {
            2 => "HIGHEST",
            1 => "ABOVE_NORMAL",
            _ => "normal",
        };
        title.push_str(&format!(", raw input on its own thread ({priority}, up in {} µs)", up.p[3]));
    } else if let Some(s) = last_thread {
        title.push_str(&format!(", raw input {}", thread_state_words(s)));
    }
    let cam_failed = direct_asked && matches!(state, 2..=4);
    let warn = cam_failed || (!thread_up && thread_failed) || window_failed;
    let mut v = Verdict::new(if warn { Severity::Warning } else { Severity::Info }, title);
    v.what = "The direct camera (MUD_MOUSE_CAMERA=direct or MUD_MOUSE_PORT=1) writes Raw Input counts in radians into the \
              title's look block at each look call, as larp-more-better v0.8.1 does; the default turns the cursor into a \
              right-stick push. Raw Input then comes on its own thread (MUD_MOUSE_RAW_THREAD), not the title's message pump."
        .into();
    v.cause = if cam_failed {
        "the direct camera was asked for but the hook was not placed: the stick stays (another build of the title?)".into()
    } else if window_failed {
        "Raw Input could not be registered on the title's window: the direct camera gets no counts".into()
    } else if !thread_up && thread_failed {
        "the raw input thread was asked for but did not take the mouse: counts wait for the title's message pump".into()
    } else if state == 1 {
        "the port as asked".into()
    } else {
        "the stick default".into()
    };
    if cam_failed {
        v.next.push("check the log's 'mouse camera' line for the hook's bytes".into());
    }
    if !thread_up && thread_failed {
        v.next.push("read event 661's note for the Windows error; try MUD_MOUSE_RAW_THREAD=above".into());
    }
    v.confidence = 0.8;
    let mut all: Vec<&EventRec> = cams.iter().chain(threads.iter()).copied().collect();
    all.sort_by_key(|e| e.id);
    cite(&mut v, &all);
    v.key = "input:mouse_setup".into();
    vec![v]
}

/// `mouse_look` (547).
pub fn mouse_look(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::MouseLook).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let (mut pkts, mut calls, mut blends, mut zero) = (0u64, 0u64, 0u64, 0u64);
    let (mut min_i, mut max_i, mut avg_sum, mut max_dx, mut carried) = (u64::MAX, 0u64, 0u64, 0u64, 0u64);
    // Windows with packets coming at 200/s or more: zero_moving against primary calls there.
    let (mut busy_zero, mut busy_primary) = (0u64, 0u64);
    let mut thread_on_busy = None;
    let mut gaps: Vec<&EventRec> = Vec::new();
    for e in &events {
        let [p, c] = unpack_u32x2(e.p[0]);
        let [b, z] = unpack_u32x2(e.p[1]);
        let [lo, avg, hi, dx] = unpack_u16x4(e.p[2]);
        let [_, sm] = unpack_u32x2(e.p[3]);
        pkts += p;
        calls += c;
        blends += b;
        zero += z;
        carried += sm;
        if c > 0 {
            min_i = min_i.min(lo);
            avg_sum += avg * c;
        }
        max_i = max_i.max(hi);
        max_dx = max_dx.max(dx);
        if p > 0 && hi > 500 {
            gaps.push(e);
        }
        if p as f64 >= 200.0 * WINDOW_S {
            busy_zero += z;
            busy_primary += c.saturating_sub(b);
            thread_on_busy = Some(e.aux & 1 == 1);
        }
    }
    let secs = events.len() as f64 * WINDOW_S;
    let avg_i = avg_sum.checked_div(calls).unwrap_or(0);
    let min_i = if min_i == u64::MAX { 0 } else { min_i };
    let lag_share = if busy_primary > 0 { busy_zero as f64 / busy_primary as f64 } else { 0.0 };
    let motion_lag = lag_share > 0.10;
    let mut out = Vec::new();

    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "mouse look: {:.0} raw packets/s, {:.0} look calls/s, {:.0}% given the engine tick's delta (second camera), look \
             interval {:.1}/{:.1}/{:.1} ms (min/avg/max), largest one-call dx {max_dx}, {carried} calls the smoother carried part of",
            pkts as f64 / secs,
            calls as f64 / secs,
            if calls > 0 { blends as f64 * 100.0 / calls as f64 } else { 0.0 },
            min_i as f64 / 10.0,
            avg_i as f64 / 10.0,
            max_i as f64 / 10.0,
        ),
    );
    v.what = format!(
        "{} windows of 2 s; {zero} primary calls got no counts while a packet came in the last 20 ms",
        events.len()
    );
    v.cause = "the direct camera's look calls as counted".into();
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "input:mouse_look".into();
    out.push(v);

    if !gaps.is_empty() {
        let worst = gaps.iter().map(|e| unpack_u16x4(e.p[2])[2]).max().unwrap_or(0);
        let mut g = Verdict::new(
            Severity::Warning,
            format!(
                "mouse look_gap: {} window(s) with a look interval over 50 ms while the mouse moved (worst {:.1} ms)",
                gaps.len(),
                worst as f64 / 10.0
            ),
        );
        g.what = "The title did not call its look for over 50 ms while counts came in: the camera stood still that long.".into();
        g.cause = "a hitch on the title's look thread (the cited frames)".into();
        g.next.push("hand the cited frames to the lows team (hitch / slow detectors)".into());
        g.confidence = 0.7;
        cite(&mut g, &gaps);
        g.key = "input:look_gap".into();
        out.push(g);
    }
    if motion_lag {
        let up = thread_on_busy.unwrap_or(false);
        let mut m = Verdict::new(
            Severity::Warning,
            format!(
                "mouse motion_lag: {:.0}% of primary look calls got no counts while the mouse moved at 200 packets/s or more \
                 (raw thread {})",
                lag_share * 100.0,
                if up { "up" } else { "off" }
            ),
        );
        m.what = "Counts arrived but were not there at the look call: they waited for a message pump (the 0 then 2x steps).".into();
        m.cause = if up {
            "the raw thread was up and still late: its priority or the look thread's timing".into()
        } else {
            "Raw Input on the title's window waits for the title to pump messages".into()
        };
        if !up {
            m.next.push("try MUD_MOUSE_RAW_THREAD=1 (or MUD_MOUSE_PORT=1) and compare zero_moving".into());
        }
        m.confidence = 0.6;
        cite(&mut m, &events);
        m.key = "input:motion_lag".into();
        out.push(m);
    }
    out
}

/// `mouse_drops` (548).
pub fn mouse_drops(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::MouseDrops).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let (mut stale, mut stale_c, mut unlock, mut unlock_c, mut wheel, mut wheel_c, mut gap) = (0, 0, 0, 0, 0, 0, 0u64);
    for e in &events {
        let [a, b] = unpack_u32x2(e.p[0]);
        let [c, d] = unpack_u32x2(e.p[1]);
        let [f, g] = unpack_u32x2(e.p[2]);
        stale += a;
        stale_c += b;
        unlock += c;
        unlock_c += d;
        wheel += f;
        wheel_c += g;
        gap = gap.max(e.p[3]);
    }
    let lost = stale_c > 0;
    let mut v = Verdict::new(
        if lost { Severity::Warning } else { Severity::Info },
        if lost {
            format!(
                "mouse turn_lost: {stale} stale hand-out(s) dropped {stale_c} counts (longest look gap {:.0} ms); also {unlock_c} \
                 counts at unlock/focus/F1, {wheel_c} with the weapon wheel open",
                gap as f64 / 1e3
            )
        } else {
            format!(
                "mouse drops: {unlock} clear(s) at unlock/focus/F1 dropped {unlock_c} counts, {wheel} with the weapon wheel open \
                 dropped {wheel_c} (expected)"
            )
        },
    );
    v.what = "Counts the direct camera did not hand to the title. Clears at unlock, focus loss, F1 and the weapon wheel are by \
              design; a stale hand-out drops the counts of a look gap of 350 ms or more."
        .into();
    v.cause = if lost {
        "a hitch longer than 350 ms ate the mouse's turn during play".into()
    } else {
        "only the designed clears".into()
    };
    v.confidence = 0.7;
    cite(&mut v, &events);
    v.key = "input:mouse_drops".into();
    vec![v]
}

/// `input_poll` (549).
pub fn input_poll(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::InputPoll).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let set_us = last.p[0];
    let (mut polls, mut busy_us, mut avg_weighted, mut longest, mut late, mut window_ms) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    for e in &events {
        let [avg, max] = unpack_u32x2(e.p[1]);
        let [n, b] = unpack_u32x2(e.p[2]);
        let [l, w] = unpack_u32x2(e.p[3]);
        polls += n;
        busy_us += b;
        avg_weighted += avg * n;
        longest = longest.max(max);
        late += l;
        window_ms += w;
    }
    let avg_us = avg_weighted.checked_div(polls).unwrap_or(0);
    let busy_pct = if window_ms > 0 { busy_us as f64 / (window_ms as f64 * 1e3) * 100.0 } else { 0.0 };
    let slow = set_us > 0 && avg_us as f64 > 1.5 * set_us as f64;
    let costly = busy_pct > 5.0;
    let mut v = Verdict::new(
        if slow || costly { Severity::Warning } else { Severity::Info },
        format!(
            "input poll: asked every {:.1} ms{}, measured {:.2} ms on average (longest {:.1} ms), {late} late of {polls}, {busy_pct:.2}% \
             of one core",
            set_us as f64 / 1e3,
            if last.aux & 1 == 1 { " (MUD_MOUSE_PORT)" } else { "" },
            avg_us as f64 / 1e3,
            longest as f64 / 1e3,
        ),
    );
    v.what = "The input hub polls keys, pads and the stick fallback every MUD_INPUT_POLL_MS (8 ms by default, 2 ms with the \
              port, as larp-more-better v0.8.1)."
        .into();
    v.cause = if slow {
        "the poll thread wakes later than asked (timer resolution or a busy core)".into()
    } else if costly {
        "polling costs more than 5% of a core: the pad path is heavy at this rate".into()
    } else {
        "the poll as asked".into()
    };
    if costly {
        v.next.push("try MUD_INPUT_POLL_MS=4".into());
    }
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "input:input_poll".into();
    vec![v]
}

/// Changes of the direct camera's give-way within [`WINDOW_S`] that count as
/// flapping (the camera handed off and back several times a second).
const FLAP_CHANGES: usize = 20;

/// The most changes of one kind within any [`WINDOW_S`] window of `events`.
fn densest(events: &[&EventRec]) -> usize {
    let span = (WINDOW_S * 1e6) as u64;
    let mut best = 0;
    let mut lo = 0;
    for hi in 0..events.len() {
        while events[hi].us.saturating_sub(events[lo].us) >= span {
            lo += 1;
        }
        best = best.max(hi + 1 - lo);
    }
    best
}

/// `mouse_yield` (550, lane inputa 2026-12-22): when the direct camera gave
/// way to the title's menus, pause, the weapon wheel or a minigame, from event
/// 665.
pub fn mouse_yield(view: &View<'_>) -> Vec<Verdict> {
    use crate::schema::yield_bits;
    let events: Vec<&EventRec> = view.events_of(EventKind::MouseYield).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let gave: Vec<&EventRec> = events.iter().copied().filter(|e| e.p[0] == 1).collect();
    let mut reasons = 0u64;
    let mut by_reason = std::collections::BTreeMap::<u64, usize>::new();
    for e in &gave {
        reasons |= e.p[1];
        for bit in 0..12 {
            if e.p[1] & (1 << bit) != 0 {
                *by_reason.entry(1 << bit).or_default() += 1;
            }
        }
    }
    // A state 0 event's `held_us` is the time the camera was given away.
    let away_us = events.iter().filter(|e| e.p[0] == 0).map(|e| e.p[2]).max().unwrap_or(0);
    let dropped: u64 = events.iter().map(|e| e.p[3]).sum();
    let flap = densest(&events);
    let counts: Vec<String> =
        by_reason.iter().map(|(bit, n)| format!("{} {n}", yield_bits::words(*bit))).collect();
    let mut out = Vec::new();
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "mouse yield: the direct camera gave way {} time(s) ({}), longest {:.1} s, {dropped} counts dropped at the changes",
            gave.len(),
            if counts.is_empty() { "none".into() } else { counts.join(", ") },
            away_us as f64 / 1e6
        ),
    );
    v.what = "While the title shows its menus, pause, the weapon wheel or a minigame, the mouse goes to the right stick (or \
              nowhere) instead of the camera, as larp-more-better v0.8.1 does; CMAC_MOUSE_PORT=1 reads the title's UI every poll \
              so the hand-off is at once."
        .into();
    v.cause = format!("the title's state: {}", yield_bits::words(reasons));
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "input:mouse_yield".into();
    out.push(v);
    if flap >= FLAP_CHANGES {
        let mut f = Verdict::new(
            Severity::Warning,
            format!("mouse yield_flap: the direct camera changed hands {flap} times within {WINDOW_S:.0} s"),
        );
        f.what = "The camera gave way and took the mouse back several times a second: the turn stutters or jumps.".into();
        f.cause = "a give-way check that flickers (a HUD component or the look block read between states)".into();
        f.next.push("read the reasons of the cited events; try CMAC_MOUSE_PORT=0 to compare".into());
        f.confidence = 0.6;
        cite(&mut f, &events);
        f.key = "input:yield_flap".into();
        out.push(f);
    }
    out
}

/// A device code of event 666 in words.
fn device_words(code: u64) -> &'static str {
    match code {
        1 => "keyboard and mouse",
        2 => "pad",
        3 => "PlayStation pad",
        4 => "Nintendo pad",
        _ => "none",
    }
}

/// `input_mix` (551, lane inputa 2026-12-22): mixed input and the device
/// used last, from event 666.
pub fn input_mix(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::InputMix).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let [mixed, mode] = unpack_u32x2(last.p[0]);
    let [now, _] = unpack_u32x2(last.p[1]);
    let changes = last.p[2];
    let [_, handoffs] = unpack_u32x2(last.p[3]);
    let mode_words = match mode {
        1 => "keyboard and mouse",
        2 => "pad",
        _ => "auto",
    };
    let pads_used = events.iter().any(|e| matches!(unpack_u32x2(e.p[1])[0], 2..=4));
    let kbm_used = events.iter().any(|e| unpack_u32x2(e.p[1])[0] == 1);
    // Without mixed input an auto session flips the keyboard's mapping off for
    // each pad burst: the mode flip the switch removes.
    let flips = mixed == 0 && mode == 0 && pads_used && kbm_used && handoffs >= 2;
    let mut v = Verdict::new(
        if flips { Severity::Warning } else { Severity::Info },
        format!(
            "input mix: mixed input {}, controls {mode_words}, last device {}, {changes} device change(s), {handoffs} hand-off(s) of \
             the keyboard mapping",
            if mixed == 1 { "on" } else { "off" },
            device_words(now)
        ),
    );
    v.what = "CMAC_MIXED_INPUT=1 (ported from larp-more-better v0.8.1) keeps keyboard, mouse and pad live at once: a pad press \
              no longer takes the keyboard's mapping away for 300 ms."
        .into();
    v.cause = if flips {
        "both a pad and the keyboard were used with mixed input off: each pad burst switched the keyboard off".into()
    } else {
        "the input as used".into()
    };
    if flips {
        v.next.push("try CMAC_MIXED_INPUT=1 for a pad and keyboard together".into());
    }
    v.confidence = 0.7;
    cite(&mut v, &events);
    v.key = "input:input_mix".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn ev(id: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 2_000_000, frame: (id * 100) as u32, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    fn sens() -> u64 {
        pack_u32x2(u64::from(0.0015f32.to_bits()), u64::from(1.0f32.to_bits()))
    }

    #[test]
    fn nothing_without_events() {
        assert!(mouse_setup(&view(&[])).is_empty());
        assert!(mouse_look(&view(&[])).is_empty());
        assert!(mouse_drops(&view(&[])).is_empty());
        assert!(input_poll(&view(&[])).is_empty());
    }

    #[test]
    fn setup_tells_the_port_and_warns_when_the_hook_is_missing() {
        let ok = [
            ev(1, EventKind::MouseCamera, 0, [1, 1, sens(), 1]),
            ev(2, EventKind::MouseRawThread, 0, [1, 2, pack_u32x2(10, 20), 900]),
        ];
        let v = mouse_setup(&view(&ok));
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].title);
        assert!(v[0].title.contains("direct 1:1 (smooth auto, 0.0015 rad/count"), "{}", v[0].title);
        assert!(v[0].title.contains("own thread (HIGHEST, up in 900 µs)"), "{}", v[0].title);
        let stick = [ev(1, EventKind::MouseCamera, 0, [0, 0, sens(), 0])];
        let v = mouse_setup(&view(&stick));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("stick (default)"), "{}", v[0].title);
        let differs = [ev(1, EventKind::MouseCamera, 0, [2, 1, sens(), 1])];
        let v = mouse_setup(&view(&differs));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("code differs"), "{}", v[0].title);
        // The give-up race (3 then 1) is accepted.
        let race = [
            ev(1, EventKind::MouseCamera, 0, [1, 0, sens(), 1]),
            ev(2, EventKind::MouseRawThread, 0, [3, 2, 0, 0]),
            ev(3, EventKind::MouseRawThread, 0, [5, 0, 0, 0]),
            ev(4, EventKind::MouseRawThread, 0, [1, 2, 0, 600_000]),
        ];
        assert_eq!(mouse_setup(&view(&race))[0].severity, Severity::Info);
        let failed = [ev(1, EventKind::MouseCamera, 0, [1, 0, sens(), 1]), ev(2, EventKind::MouseRawThread, 0, [2, 2, 0, 0])];
        assert_eq!(mouse_setup(&view(&failed))[0].severity, Severity::Warning);
    }

    fn look(id: u64, pkts: u64, calls: u64, blends: u64, zero: u64, hi: u64, aux: u16) -> EventRec {
        ev(id, EventKind::MouseLook, aux, [pack_u32x2(pkts, calls), pack_u32x2(blends, zero), pack_u16x4(100, 180, hi, 40), pack_u32x2(7, 3)])
    }

    #[test]
    fn look_counts_and_a_gap_warns() {
        let ok = [look(1, 2000, 100, 0, 0, 300, 1)];
        let v = mouse_look(&view(&ok));
        assert_eq!(v.len(), 1);
        assert!(v[0].title.contains("1000 raw packets/s, 50 look calls/s"), "{}", v[0].title);
        assert!(v[0].title.contains("10.0/18.0/30.0 ms"), "{}", v[0].title);
        let gap = [look(1, 2000, 100, 0, 0, 600, 1)];
        let v = mouse_look(&view(&gap));
        assert!(v.iter().any(|v| v.key == "input:look_gap" && v.severity == Severity::Warning));
        // No packets: a long interval is not a gap (the mouse stood).
        let idle = [look(1, 0, 100, 0, 0, 600, 1)];
        assert_eq!(mouse_look(&view(&idle)).len(), 1);
    }

    #[test]
    fn motion_lag_warns_only_with_packets_coming() {
        // 500 packets/s over 2 s, 15% of 100 primary calls got nothing.
        let busy = [look(1, 1000, 100, 0, 15, 200, 0)];
        let v = mouse_look(&view(&busy));
        let m = v.iter().find(|v| v.key == "input:motion_lag").expect("motion_lag");
        assert_eq!(m.severity, Severity::Warning);
        assert!(m.title.contains("15%") && m.title.contains("raw thread off"), "{}", m.title);
        // 100 packets/s: Info only.
        let slow = [look(1, 200, 100, 0, 15, 200, 0)];
        let v = mouse_look(&view(&slow));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
    }

    #[test]
    fn stale_drops_warn_and_clears_are_expected() {
        let clears = [ev(1, EventKind::MouseDrops, 0, [0, pack_u32x2(2, 40), pack_u32x2(1, 5), 0])];
        let v = mouse_drops(&view(&clears));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("dropped 40 counts"), "{}", v[0].title);
        let stale = [ev(1, EventKind::MouseDrops, 0, [pack_u32x2(1, 120), 0, 0, 420_000])];
        let v = mouse_drops(&view(&stale));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("dropped 120 counts (longest look gap 420 ms)"), "{}", v[0].title);
    }

    #[test]
    fn poll_late_or_costly_warns() {
        let ok = [ev(1, EventKind::InputPoll, 1, [2000, pack_u32x2(2100, 3000), pack_u32x2(950, 9500), pack_u32x2(0, 2000)])];
        let v = input_poll(&view(&ok));
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].title);
        assert!(v[0].title.contains("asked every 2.0 ms (MUD_MOUSE_PORT), measured 2.10 ms"), "{}", v[0].title);
        assert!(v[0].title.contains("0.47% of one core"), "{}", v[0].title);
        let late = [ev(1, EventKind::InputPoll, 1, [2000, pack_u32x2(4000, 9000), pack_u32x2(500, 5000), pack_u32x2(100, 2000)])];
        assert_eq!(input_poll(&view(&late))[0].severity, Severity::Warning);
        let costly = [ev(1, EventKind::InputPoll, 0, [8000, pack_u32x2(8000, 9000), pack_u32x2(250, 150_000), pack_u32x2(0, 2000)])];
        assert_eq!(input_poll(&view(&costly))[0].severity, Severity::Warning);
    }

    #[test]
    fn yield_counts_reasons_and_warns_on_flapping() {
        use crate::schema::yield_bits::{PAUSE_MENU, RADIAL, USER_PAUSE};
        assert!(mouse_yield(&view(&[])).is_empty());
        let calm = [
            ev(1, EventKind::MouseYield, 1, [1, USER_PAUSE | PAUSE_MENU, 5_000_000, 12]),
            ev(2, EventKind::MouseYield, 1, [0, 0, 3_000_000, 0]),
            ev(3, EventKind::MouseYield, 1, [1, RADIAL, 9_000_000, 0]),
        ];
        let v = mouse_yield(&view(&calm));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("gave way 2 time(s)"), "{}", v[0].title);
        assert!(v[0].title.contains("paused 1") && v[0].title.contains("weapon wheel 1"), "{}", v[0].title);
        assert!(v[0].title.contains("longest 3.0 s, 12 counts"), "{}", v[0].title);
        // 24 changes 50 ms apart: flapping.
        let flap: Vec<EventRec> = (0..24)
            .map(|i| EventRec { id: i + 1, us: 1_000_000 + i * 50_000, kind: EventKind::MouseYield as u16, p: [i % 2, RADIAL, 50_000, 0], ..Default::default() })
            .collect();
        let v = mouse_yield(&view(&flap));
        assert!(v.iter().any(|v| v.key == "input:yield_flap" && v.severity == Severity::Warning));
    }

    #[test]
    fn mix_warns_when_auto_flips_without_mixed_input() {
        assert!(input_mix(&view(&[])).is_empty());
        let flips = [
            ev(1, EventKind::InputMix, 0, [pack_u32x2(0, 0), pack_u32x2(1, 0), 1, pack_u32x2(1, 0)]),
            ev(2, EventKind::InputMix, 0, [pack_u32x2(0, 0), pack_u32x2(2, 1), 2, pack_u32x2(0, 1)]),
            ev(3, EventKind::InputMix, 0, [pack_u32x2(0, 0), pack_u32x2(1, 2), 3, pack_u32x2(1, 2)]),
        ];
        let v = input_mix(&view(&flips));
        assert_eq!(v[0].severity, Severity::Warning, "{}", v[0].title);
        assert!(v[0].title.contains("mixed input off, controls auto, last device keyboard and mouse, 3 device change(s), 2 hand-off"), "{}", v[0].title);
        let mixed = [
            ev(1, EventKind::InputMix, 0, [pack_u32x2(1, 0), pack_u32x2(2, 1), 1, pack_u32x2(1, 0)]),
            ev(2, EventKind::InputMix, 0, [pack_u32x2(1, 0), pack_u32x2(1, 2), 2, pack_u32x2(1, 0)]),
        ];
        let v = input_mix(&view(&mixed));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("mixed input on"), "{}", v[0].title);
    }
}
