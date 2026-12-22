//! `rt_pools` (plan Phase G item 5, 2026-12-19): host ray tracing's two
//! pools with their switches, from their events:
//! - the positions' pool's limit (`MUD_RT_POSITIONS_GROW`, code
//!   [`EVENT_LIMIT`], aux 1 raised / 0 lowered; p = [limit, in use, highest
//!   end, chunks' memory]): the limit's range and the room the room line no
//!   longer keeps for the pool (its reserved size less the highest limit);
//! - the work buffers made over the pool's cap (`MUD_RT_WORK_CAP_MB`, code
//!   [`EVENT_CAP`], aux the larger idle buffers taken; p = [the pool's
//!   bytes, buffers made, their bytes, the cap]): a warning from
//!   [`CHURN_PER_S`] made a second over the run (each a new allocation on the
//!   builds' thread: the cap is too low for the run).

use super::{Severity, Step, Verdict, View};

/// The positions' limit's event code.
pub const EVENT_LIMIT: u16 = 156;
/// The work cap's event code.
pub const EVENT_CAP: u16 = 157;
/// Buffers made over the cap a second, over the events' span, from which it
/// is a warning.
pub const CHURN_PER_S: f64 = 2.0;
/// The positions' pool's reserved size on a card over 16 GB (`rt::sparse`'s
/// `POSITIONS_MB`).
pub const POOL_MB: u64 = 512;

fn mb(b: u64) -> u64 {
    b >> 20
}

/// The detector.
pub fn rt_pools(view: &View<'_>) -> Vec<Verdict> {
    let mut out = Vec::new();
    let limits: Vec<_> = view.events.iter().filter(|e| e.kind == EVENT_LIMIT).collect();
    if let (Some(first), Some(last)) = (limits.first(), limits.last()) {
        let low = limits.iter().map(|e| e.p[0]).min().unwrap_or(0);
        let high = *limits.iter().max_by_key(|e| e.p[0]).unwrap_or(first);
        let raised = limits.iter().filter(|e| e.aux & 1 == 1).count();
        let mut v = Verdict::new(
            Severity::Info,
            format!(
                "RT positions' pool limited to {}-{} MB of {POOL_MB} (MUD_RT_POSITIONS_GROW): up to {} MB of room no longer kept",
                mb(low),
                mb(high.p[0]),
                POOL_MB.saturating_sub(mb(low))
            ),
        );
        v.what = format!(
            "The limit was raised {raised} times and lowered {} times; at the highest ({} MB, frame {}) {} MB were in use, the \
             highest range ending at {} MB, chunks with memory {} MB. The pool's memory is its chunks; the limit only sets the room \
             the room line keeps for it.",
            limits.len() - raised,
            mb(high.p[0]),
            high.frame,
            mb(high.p[1]),
            mb(high.p[2]),
            mb(high.p[3])
        );
        v.cause = "the positions' pool is reserved at its whole size, but its ranges stay low (first fit)".into();
        v.confidence = 0.9;
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
        v.events = limits.iter().take(8).map(|e| e.id).collect();
        v.key = "memory:rt_positions_limit".into();
        out.push(v);
    }
    let caps: Vec<_> = view.events.iter().filter(|e| e.kind == EVENT_CAP).collect();
    if let (Some(first), Some(last)) = (caps.first(), caps.last()) {
        let made: u64 = caps.iter().map(|e| e.p[1]).sum();
        let bytes: u64 = caps.iter().map(|e| e.p[2]).sum();
        let larger: u64 = caps.iter().map(|e| u64::from(e.aux & 0x7fff)).sum();
        let cap = last.p[3];
        // (Over the events' span, a second at least.)
        let span_s = (last.us.saturating_sub(first.us) as f64 / 1e6).max(1.0);
        let rate = made as f64 / span_s;
        let warn = rate >= CHURN_PER_S;
        let mut v = Verdict::new(
            if warn { Severity::Warning } else { Severity::Info },
            format!(
                "RT work buffers over the pool's {} MB cap (MUD_RT_WORK_CAP_MB): {made} made ({:.1} a second), {} MB",
                mb(cap),
                rate,
                mb(bytes)
            ),
        );
        v.what = format!(
            "{made} work buffers made outside the pool ({} MB) and {larger} larger idle ones taken over {:.0} s; the pool held {} MB \
             at the last.",
            mb(bytes),
            span_s,
            mb(last.p[0])
        );
        v.cause = if warn {
            "the builds' work in flight is over the cap most of the time: each build past it makes a buffer (a new allocation)".into()
        } else {
            "bursts of builds over the cap, their buffers let go once run".into()
        };
        v.confidence = 0.8;
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
        v.events = caps.iter().take(8).map(|e| e.id).collect();
        v.steps.push(Step { us: last.us, frame: u64::from(last.frame), text: format!("pool {} MB", mb(last.p[0])) });
        if warn {
            v.next.push("raise MUD_RT_WORK_CAP_MB (or leave it unset): new memory each build makes every queue wait for the paging queue".into());
        }
        v.key = "memory:rt_work_cap".into();
        out.push(v);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::schema::EventRec;

    const MB: u64 = 1 << 20;

    fn ev(id: u64, s: u64, kind: u16, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: s * 1_000_000, frame: (s * 60) as u32, kind, aux, text: 0, thread: 1, p }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_events() {
        assert!(rt_pools(&view(&[])).is_empty());
    }

    #[test]
    fn the_limit_says_its_range_and_the_room_given_back() {
        let e = [
            ev(1, 5, EVENT_LIMIT, 0, [192 * MB, 100 * MB, 120 * MB, 110 * MB]),
            ev(2, 9, EVENT_LIMIT, 1, [256 * MB, 170 * MB, 200 * MB, 180 * MB]),
            ev(3, 20, EVENT_LIMIT, 0, [192 * MB, 90 * MB, 110 * MB, 100 * MB]),
        ];
        let v = rt_pools(&view(&e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("192-256 MB of 512") && v[0].title.contains("up to 320 MB"), "{}", v[0].title);
        assert!(v[0].what.contains("raised 1 times and lowered 2 times"), "{}", v[0].what);
    }

    #[test]
    fn many_buffers_over_the_cap_warn() {
        let e = [ev(1, 0, EVENT_CAP, 3, [64 * MB, 30, 60 * MB, 64 * MB]), ev(2, 10, EVENT_CAP, 0, [64 * MB, 20, 40 * MB, 64 * MB])];
        let v = rt_pools(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Warning));
        assert!(v[0].title.contains("50 made (5.0 a second), 100 MB"), "{}", v[0].title);
        assert!(v[0].what.contains("3 larger idle ones"), "{}", v[0].what);
        assert!(v[0].next[0].contains("MUD_RT_WORK_CAP_MB"));
    }

    #[test]
    fn a_few_over_the_cap_are_info() {
        let e = [ev(1, 0, EVENT_CAP, 0, [64 * MB, 2, 4 * MB, 64 * MB]), ev(2, 60, EVENT_CAP, 0, [64 * MB, 1, 2 * MB, 64 * MB])];
        let v = rt_pools(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].next.is_empty());
    }
}
