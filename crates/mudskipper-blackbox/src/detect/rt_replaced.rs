//! RT structures replaced while the card may still walk them (lane vis-d2,
//! 2026-12-19): the GPU crate's `rt::builds::replaced` (event code
//! [`EVENT_HELD`], once a second at most: p0 top levels replaced, p1 of them
//! with a table older than the last slab move settled, p2 bottom levels
//! replaced, p3 moves settled since the start; aux 1 held until the
//! replacement ran (`MUD_RT_HOLD_REPLACED`, the default), 0 let go at the
//! record).
//!
//! With the switch off a top level rebuilt at its name let go of the build
//! before at the record, and with it the only hold on bottom levels a slab
//! move had put elsewhere: their old ranges were written over while the card
//! still walked them for the frames in flight (drive 2 of 2026-12-18 with
//! `MUD_RT_SLAB_PRESS_WASTE=1`: dark, black and flickering shadows).

use super::{Severity, Step, Verdict, View};

/// The event's code (the memory lane's reserved codes, 140-159).
pub const EVENT_HELD: u16 = 154;

/// One verdict: a problem where top levels naming moved bottom levels were
/// let go at the record (the switch off), else an info line with the counts.
pub fn replaced(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events.iter().filter(|e| e.kind == EVENT_HELD).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let sum = |i: usize| events.iter().map(|e| e.p[i]).sum::<u64>();
    let (tops, stale, bottoms) = (sum(0), sum(1), sum(2));
    let moves = last.p[3];
    let let_go: Vec<_> = events.iter().filter(|e| e.aux & 1 == 0 && e.p[1] > 0).collect();
    let stale_let_go: u64 = let_go.iter().map(|e| e.p[1]).sum();
    let problem = stale_let_go > 0;
    let mut v = Verdict::new(
        if problem { Severity::Problem } else { Severity::Info },
        if problem {
            format!("RT top levels let go while the card may still walk moved bottom levels ({stale_let_go} times)")
        } else {
            format!("RT structures replaced held until their replacement ran ({tops} top levels, {stale} after a move)")
        },
    );
    v.what = format!(
        "Top levels replaced by a build at their name {tops}, {stale} of them with a table older than the last slab move \
         settled; bottom levels replaced {bottoms}; slab moves settled {moves}; let go at the record (MUD_RT_HOLD_REPLACED \
         off) with a moved bottom level named: {stale_let_go}."
    );
    v.cause = if problem {
        "a top level's bytes on the card name the bottom levels of its last build that ran; let go at the rebuild's record, \
         its table was the only hold on bottom levels a slab move had put elsewhere, and their old ranges went back to the \
         slab and were written over while rays still walked them (dark, black or flickering shadows)"
            .into()
    } else {
        "the replaced structures are held by the replacing build's list until it has run: a moved bottom level's old range \
         goes back only once nothing on the card can walk it"
            .into()
    };
    v.confidence = if problem { 0.8 } else { 0.9 };
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = let_go.iter().take(16).map(|e| e.id).collect();
    for e in let_go.iter().take(4) {
        v.steps.push(Step { us: e.us, frame: u64::from(e.frame), text: format!("{} top levels let go naming moved bottom levels", e.p[1]) });
    }
    if problem {
        v.next.push("Remove MUD_RT_HOLD_REPLACED=0 (held by default since 2026-12-19), or run with MUD_RT_SLAB_MOVE=0".into());
    }
    v.key = "rt:replaced_held".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::schema::{EventRec, FrameRec};

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        const NONE: &[FrameRec] = &[];
        View { frames: NONE, events: e, history: &[], source: Source::None, online: false }
    }

    fn ev(id: u64, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1_000_000, frame: id as u32 * 60, kind: EVENT_HELD, aux, text: 0, thread: 1, p }
    }

    #[test]
    fn nothing_without_the_events() {
        assert!(replaced(&view(&[])).is_empty());
    }

    #[test]
    fn held_is_info_with_the_counts() {
        let e = [ev(1, 1, [10, 3, 40, 100]), ev(2, 1, [5, 0, 20, 120])];
        let v = replaced(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        assert!(v[0].title.contains("15 top levels, 3 after a move"), "{}", v[0].title);
        assert!(v[0].what.contains("slab moves settled 120"), "{}", v[0].what);
        assert!(v[0].next.is_empty());
    }

    #[test]
    fn let_go_with_moved_bottoms_is_a_problem() {
        let e = [ev(1, 0, [10, 3, 40, 100]), ev(2, 0, [5, 0, 20, 120]), ev(3, 0, [4, 2, 0, 130])];
        let v = replaced(&view(&e));
        assert_eq!(v[0].severity, Severity::Problem);
        assert!(v[0].title.contains("(5 times)"), "{}", v[0].title);
        assert_eq!(v[0].events, vec![1, 3]);
        assert!(v[0].next[0].contains("MUD_RT_HOLD_REPLACED=0"));
    }
}
