//! Lane start-loss (2026-12-22): the startup card loss (0x887A002B at a
//! Present, about 1 launch in 10, ~3 s in, inside ~150 ms of host ray
//! tracing's one-time builder setup).
//!
//! - `rt_setup` (640), from events 760 and 761: where and how long the
//!   setup ran, whether presents were already going, and its outcome.
//!   Critical when the setup began and never ended (the process died
//!   inside it) or the device was lost during it; Warning when it failed
//!   or timed out.
//! - `start_loss_window` (641), from event 762 (written at the loss): how
//!   long after the last Present and after the setup the device went, the
//!   failed Present's status and the present queue's fence. Critical, with
//!   the setup named as the likely cause when the loss fell inside
//!   [`WINDOW_US`] of it.
//! - `present_fallback` (642), from event 763: presents whose list could
//!   not run on the swap chain's own queue; Warning when the guard dropped
//!   them, Critical when the copy ran on the drawing queue (the known
//!   0x887A002B recipe).

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

/// A loss this close after the setup's end (µs) is put down to it.
pub const WINDOW_US: u64 = 500_000;

/// The setup's outcomes (event 761's `outcome`).
pub fn outcome_words(outcome: u64) -> &'static str {
    match outcome {
        0 => "built",
        1 => "failed (a call refused)",
        2 => "the device was lost during it",
        3 => "the wait timed out (10 s)",
        _ => "not reached (no DXR interface, a pass not compiled or a buffer not made)",
    }
}

/// Where the empty top level was built (events 760/761's `queue`).
pub fn queue_words(queue: u64) -> &'static str {
    match queue {
        1 => "the drawing queue",
        _ => "a queue of its own, made and dropped for it",
    }
}

fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

/// `rt_setup` (640).
pub fn rt_setup(view: &View<'_>) -> Vec<Verdict> {
    let begin = view.events_of(EventKind::RtSetupBegin).next();
    let end = view.events_of(EventKind::RtSetupEnd).next();
    let Some(begin) = begin else { return Vec::new() };
    let early = begin.p[1] == 1;
    let presents = begin.p[2];
    let when = if early {
        "before the swap chain was made (MUD_RT_SETUP_QUEUE=early)".to_owned()
    } else if presents == 0 {
        "before the first present".to_owned()
    } else {
        format!("with presents going ({presents} so far, the last {:.1} ms before)", begin.p[3] as f64 / 1e3)
    };
    let Some(end) = end else {
        let mut v = Verdict::new(
            Severity::Critical,
            format!("Host ray tracing's builder setup began on {} {when} and never ended", queue_words(begin.p[0])),
        );
        v.what = "The setup's start was recorded and its end was not: the process stopped inside it (the shape of the \
                  startup card loss whose 'empty top level is built' line never came)."
            .into();
        v.cause = "a loss or a hang inside the one-time setup (its build, its wait or its queue)".into();
        v.next.push("run with MUD_RT_SETUP_QUEUE=early (the setup before the swap chain exists) and MUD_D3D12_DRED=faults".into());
        v.confidence = 0.7;
        cite(&mut v, &[begin]);
        v.key = "rt:rt_setup".into();
        return vec![v];
    };
    let outcome = end.p[0];
    let took_ms = end.p[1] as f64 / 1e3;
    let severity = match outcome {
        0 | 4 => Severity::Info,
        2 => Severity::Critical,
        _ => Severity::Warning,
    };
    let reason = if end.p[2] != 0 { format!(", removed reason {:#010x}", end.p[2]) } else { String::new() };
    let mut v = Verdict::new(
        severity,
        format!(
            "Host ray tracing's builder setup: {} in {took_ms:.1} ms on {}, {when}{reason}",
            outcome_words(outcome),
            queue_words(end.p[3])
        ),
    );
    v.what = "Once a launch: the RT passes are made and an empty top level is built and waited for. A lost device's fence \
              reads u64::MAX, which the setup took as built before lane start-loss; it now checks the wait and the device."
        .into();
    v.cause = match outcome {
        0 => "the setup as expected".into(),
        2 => "the device went while the setup's build ran: see start_loss_window and the loss report".into(),
        4 => "host ray tracing was not set up (the title's builder answers)".into(),
        _ => "the setup's build could not be sent or waited for; host ray tracing is off for the run".into(),
    };
    if outcome == 2 {
        v.next.push("MUD_RT_SETUP_QUEUE=early sets it up before the swap chain exists; MUD_D3D12_DRED=faults tells a page fault".into());
    }
    v.confidence = 0.8;
    cite(&mut v, &[begin, end]);
    v.key = "rt:rt_setup".into();
    vec![v]
}

/// `start_loss_window` (641).
pub fn start_loss_window(view: &View<'_>) -> Vec<Verdict> {
    let Some(e) = view.events_of(EventKind::DevicePresentLoss).next() else { return Vec::new() };
    let [status, presents] = unpack_u32x2(e.p[1]);
    let [signalled, seen] = unpack_u32x2(e.p[2]);
    let inside = e.aux & 1 != 0;
    let since_setup = e.p[3];
    let near = inside || since_setup <= WINDOW_US;
    let present = if e.p[0] == u64::MAX {
        "no Present yet".to_owned()
    } else {
        format!("{:.1} ms after the last Present (status {status:#010x}, {presents} presents)", e.p[0] as f64 / 1e3)
    };
    let setup = if inside {
        "during host ray tracing's builder setup".to_owned()
    } else if since_setup == u64::MAX {
        "with host ray tracing never set up".to_owned()
    } else {
        format!("{:.1} ms after host ray tracing's builder setup ended", since_setup as f64 / 1e3)
    };
    let mut v = Verdict::new(Severity::Critical, format!("The card was lost {present}, {setup}"));
    v.what = format!(
        "At the loss: the present queue's fence signalled {signalled}, completed {seen} as last seen{}.",
        if signalled > seen { format!(" ({} behind)", signalled - seen) } else { String::new() }
    );
    v.cause = if near {
        "inside the startup window of host ray tracing's one-time setup (its throwaway queue and build while the present \
         queue presents): the startup card loss"
            .into()
    } else {
        "not near host ray tracing's setup: see device_lost and the loss report".into()
    };
    if near {
        v.next.push("MUD_RT_SETUP_QUEUE=early (or draw) and count the losses over 30+ launches".into());
    }
    v.confidence = if near { 0.6 } else { 0.4 };
    cite(&mut v, &[e]);
    v.key = "gpu:start_loss_window".into();
    vec![v]
}

/// `present_fallback` (642).
pub fn present_fallback(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::PresentFallback).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let ran = events.iter().filter(|e| e.p[2] == 0).count();
    let dropped = events.len() - ran;
    let mut v = Verdict::new(
        if ran > 0 { Severity::Critical } else { Severity::Warning },
        format!(
            "{} presents could not run on the swap chain's own queue: {dropped} dropped (MUD_PRESENT_FALLBACK_GUARD), {ran} \
             copied on the drawing queue instead",
            last.p[0]
        ),
    );
    v.what = "With MUD_PRESENT_QUEUE the swap chain lives on a queue of ours; its buffers written on any other queue lose \
              the device at the next Present (0x887A002B, our own test). A present whose submit there was refused is now \
              dropped instead of copied on the drawing queue."
        .into();
    v.cause = "the present queue's Wait or Signal was refused: the device was most likely already going".into();
    if ran > 0 {
        v.next.push("MUD_PRESENT_FALLBACK_GUARD was off: leave it on (the default)".into());
    }
    v.confidence = 0.7;
    cite(&mut v, &events);
    v.key = "gpu:present_fallback".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::pack_u32x2;

    fn ev(id: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1_000, frame: id as u32, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_events() {
        assert!(rt_setup(&view(&[])).is_empty());
        assert!(start_loss_window(&view(&[])).is_empty());
        assert!(present_fallback(&view(&[])).is_empty());
    }

    #[test]
    fn a_setup_that_never_ended_is_critical() {
        let e = [ev(1, EventKind::RtSetupBegin, 0, [0, 0, 380, 2_000])];
        let v = rt_setup(&view(&e));
        assert_eq!(v[0].severity, Severity::Critical);
        assert!(v[0].title.contains("never ended"), "{}", v[0].title);
        assert!(v[0].title.contains("380 so far"), "{}", v[0].title);
    }

    #[test]
    fn the_setup_outcomes() {
        let built = [ev(1, EventKind::RtSetupBegin, 0, [1, 1, 0, u64::MAX]), ev(2, EventKind::RtSetupEnd, 0, [0, 41_000, 0, 1])];
        let v = rt_setup(&view(&built));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("built in 41.0 ms on the drawing queue, before the swap chain"), "{}", v[0].title);
        let lost =
            [ev(1, EventKind::RtSetupBegin, 0, [0, 0, 5, 300]), ev(2, EventKind::RtSetupEnd, 0, [2, 9_000, 0x887A_002B, 0])];
        let v = rt_setup(&view(&lost));
        assert_eq!(v[0].severity, Severity::Critical);
        assert!(v[0].title.contains("lost during it") && v[0].title.contains("0x887a002b"), "{}", v[0].title);
        let timed = [ev(1, EventKind::RtSetupBegin, 0, [0; 4]), ev(2, EventKind::RtSetupEnd, 0, [3, 10_000_000, 0, 0])];
        assert_eq!(rt_setup(&view(&timed))[0].severity, Severity::Warning);
    }

    #[test]
    fn a_loss_near_the_setup_is_put_down_to_it() {
        let e = [ev(9, EventKind::DevicePresentLoss, 0, [800, pack_u32x2(0x887A_0005, 372), pack_u32x2(370, 369), 15_000])];
        let v = start_loss_window(&view(&e));
        assert_eq!(v[0].severity, Severity::Critical);
        assert!(v[0].title.contains("0.8 ms after the last Present (status 0x887a0005, 372 presents)"), "{}", v[0].title);
        assert!(v[0].title.contains("15.0 ms after"), "{}", v[0].title);
        assert!(v[0].cause.contains("startup card loss"));
        assert!(v[0].what.contains("(1 behind)"), "{}", v[0].what);
        let inside = [ev(9, EventKind::DevicePresentLoss, 1, [800, 0, 0, u64::MAX])];
        assert!(start_loss_window(&view(&inside))[0].title.contains("during host ray tracing's builder setup"));
        let far = [ev(9, EventKind::DevicePresentLoss, 0, [u64::MAX, 0, 0, 60_000_000])];
        let v = start_loss_window(&view(&far));
        assert!(v[0].title.contains("no Present yet") && v[0].cause.starts_with("not near"), "{v:?}");
    }

    #[test]
    fn fallbacks_dropped_warn_and_run_ones_are_critical() {
        let e = [ev(1, EventKind::PresentFallback, 0, [1, 400, 1, 0]), ev(2, EventKind::PresentFallback, 0, [2, 401, 1, 1])];
        let v = present_fallback(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.starts_with("2 presents") && v[0].title.contains("2 dropped"), "{}", v[0].title);
        let e = [ev(1, EventKind::PresentFallback, 0, [1, 400, 0, u64::MAX])];
        assert_eq!(present_fallback(&view(&e))[0].severity, Severity::Critical);
    }
}
