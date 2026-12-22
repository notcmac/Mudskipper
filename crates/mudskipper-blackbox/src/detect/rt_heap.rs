//! Lane r-rtheap (2026-12-22): host ray tracing's whole buffers as pieces
//! of heaps that stay, and the driver's structure sizes kept by shape.
//!
//! - `rt_heap_pieces` (507): from events `rt_heap_pieces` (621) and
//!   `rt_heap_pieces_run` (622), the builder calls on the title's threads
//!   that made a kernel allocation (a committed buffer or a heap), of them
//!   4 ms or more, against all calls of 4 ms or more; the pieces placed and
//!   given back, the heaps. With `MUD_RT_HEAP_PIECES` on, the calls of 4 ms
//!   or more that still made an allocation should be about none.
//! - `rt_prebuild_memo` (508): from event `rt_prebuild_memo` (623), the
//!   driver's sizes answered from the memo against asked
//!   (`MUD_RT_PREBUILD_MEMO`), and the ms of asking that the answers spared.

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{AUX_FRAMES, EventKind, EventRec};

/// `aux` bit of events 621-623: the switch on at the tick.
pub const AUX_ON: u16 = 0x4000;

fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

/// Sums of events 621 over a run: builder calls with an allocation, of them
/// slow, all slow, placed inside calls, pieces taken, given back; frames;
/// seconds with the switch on and off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PiecesSum {
    pub calls_alloc: u64,
    pub slow_alloc: u64,
    pub slow_all: u64,
    pub placed_in: u64,
    pub taken: u64,
    pub given_back: u64,
    pub frames: u64,
    pub on: u64,
    pub off: u64,
}

/// [`PiecesSum`] of `events` (621). Pure.
pub fn pieces_sum(events: &[&EventRec]) -> PiecesSum {
    let mut s = PiecesSum::default();
    for e in events {
        let [a, b] = unpack_u32x2(e.p[0]);
        let [c, d] = unpack_u32x2(e.p[1]);
        let [t, g] = unpack_u32x2(e.p[2]);
        s.calls_alloc += a;
        s.slow_alloc += b;
        s.slow_all += c;
        s.placed_in += d;
        s.taken += t;
        s.given_back += g;
        s.frames += u64::from(e.aux & AUX_FRAMES).max(1);
        if e.aux & AUX_ON != 0 {
            s.on += 1;
        } else {
            s.off += 1;
        }
    }
    s
}

/// `rt_heap_pieces` (507).
pub fn rt_heap_pieces(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RtHeapPieces).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let s = pieces_sum(&events);
    let [struct_mib, plain_mib, given_mib, _] = unpack_u16x4(last.p[3]);
    let run = view.events_of(EventKind::RtHeapPiecesRun).last();
    let (too_large, failed, made, gone) = run.map_or((0, 0, 0, 0), |r| {
        let [l, f] = unpack_u32x2(r.p[1]);
        let [m, g] = unpack_u32x2(r.p[2]);
        (l, f, m, g)
    });
    let place_us: u64 = view.events_of(EventKind::RtHeapPiecesRun).map(|r| unpack_u32x2(r.p[3])[0]).sum();
    let state = match (s.on, s.off) {
        (0, _) => "off",
        (_, 0) => "on",
        _ => "on and off (MUD_AB)",
    };
    let mut v = Verdict::new(
        if s.on > 0 && s.slow_alloc > 0 { Severity::Warning } else { Severity::Info },
        format!(
            "RT whole buffers in heaps that stay (MUD_RT_HEAP_PIECES {state}): {} builder calls on the title's threads made a kernel \
             allocation ({} of the {} calls of 4 ms or more); {} buffers placed inside calls, {} pieces taken, {} given back \
             ({:.3} ms of placing in all); heaps now {struct_mib} MB of structures and {plain_mib} MB of others, {given_mib} MB \
             taken, {made} made and {gone} let go since the start; committed instead: {too_large} past 32 MiB, {failed} not placed",
            s.calls_alloc,
            s.slow_alloc,
            s.slow_all,
            s.placed_in,
            s.taken,
            s.given_back,
            place_us as f64 / 1e3,
        ),
    );
    v.what = "A whole RT buffer (structures, scratch, decoded inputs, rewritten instances, compacted copies) was a committed \
              buffer of its own: a kernel allocation inside the title's builder call. With MUD_RT_HEAP_PIECES on, those of 32 MiB \
              or less are placed in heaps of 128 MiB that stay (structures apart from the rest); the call maps nothing."
        .into();
    v.cause = if s.on == 0 {
        "the switch was off: committed buffers as before".into()
    } else if s.slow_alloc > 0 {
        "calls of 4 ms or more still made allocations: buffers past 32 MiB, a heap grown, or others committed (see rt_made_split)".into()
    } else {
        "no call of 4 ms or more made a kernel allocation".into()
    };
    if s.on == 0 && s.slow_alloc > 0 {
        v.next.push("A/B MUD_RT_HEAP_PIECES (MUD_AB=20,MUD_RT_HEAP_PIECES): the calls of 4 ms or more with an allocation should fall to about 0".into());
    }
    if failed > 0 {
        v.next.push("buffers not placed: the log's 'could not be placed' or 'no heap for whole buffers' line says why".into());
    }
    v.confidence = 0.75;
    cite(&mut v, &events);
    v.key = "speed:rt_heap_pieces".into();
    vec![v]
}

/// `rt_prebuild_memo` (508).
pub fn rt_prebuild_memo(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RtPrebuildMemo).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let (mut hits, mut misses, mut miss_us, mut frames) = (0u64, 0u64, 0u64, 0u64);
    for e in &events {
        let [h, m] = unpack_u32x2(e.p[0]);
        hits += h;
        misses += m;
        miss_us += unpack_u32x2(e.p[3])[0];
        frames += u64::from(e.aux & AUX_FRAMES).max(1);
    }
    let [held, evicted] = unpack_u32x2(last.p[2]);
    let unkeyed = unpack_u32x2(last.p[3])[1];
    let each_us = if misses > 0 { miss_us as f64 / misses as f64 } else { 0.0 };
    let spared_ms = hits as f64 * each_us / 1e3;
    let rate = 100.0 * hits as f64 / (hits + misses).max(1) as f64;
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "RT prebuild memo (MUD_RT_PREBUILD_MEMO): {hits} of {} driver size questions answered by shape ({rate:.0}%), {misses} \
             asked ({each_us:.1} µs each); about {spared_ms:.1} ms spared ({:.3} ms a frame); {held} shapes kept, {evicted} \
             evicted, {unkeyed} inputs not keyed",
            hits + misses,
            spared_ms / frames.max(1) as f64,
        ),
    );
    v.what = "The driver's structure sizes depend on the inputs' shape (kind, flags, counts, formats, stride, which addresses \
              are null), never on an address. Kept by shape, the same question is answered without asking again."
        .into();
    v.cause = if hits == 0 { "no question answered from the memo".into() } else { format!("{rate:.0}% of the questions repeat a shape") };
    v.next.push("judge with rt_title_calls' 'sizes' part: it should fall by about the ms spared".into());
    v.confidence = 0.7;
    cite(&mut v, &events);
    v.key = "speed:rt_prebuild_memo".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn ev(id: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1_000_000, frame: (id * 60) as u32, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_events() {
        let v = view(&[]);
        assert!(rt_heap_pieces(&v).is_empty() && rt_prebuild_memo(&v).is_empty());
    }

    fn pieces(id: u64, on: bool, calls_alloc: u64, slow_alloc: u64, slow_all: u64, placed: u64) -> EventRec {
        let p = [
            pack_u32x2(calls_alloc, slow_alloc),
            pack_u32x2(slow_all, placed),
            pack_u32x2(placed, placed / 2),
            pack_u16x4(128, 256, 90, 256),
        ];
        ev(id, EventKind::RtHeapPieces, 60 | if on { AUX_ON } else { 0 }, p)
    }

    #[test]
    fn off_says_committed_and_asks_for_the_a_b() {
        let e = [pieces(1, false, 9, 3, 5, 0), pieces(2, false, 4, 1, 2, 0)];
        let v = rt_heap_pieces(&view(&e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("MUD_RT_HEAP_PIECES off") && v[0].title.contains("13 builder calls"), "{}", v[0].title);
        assert!(v[0].title.contains("(4 of the 7 calls of 4 ms or more)"), "{}", v[0].title);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_AB=20,MUD_RT_HEAP_PIECES")));
    }

    #[test]
    fn on_warns_while_slow_calls_still_allocate() {
        let run = ev(3, EventKind::RtHeapPiecesRun, 60 | AUX_ON, [pack_u32x2(40, 20), pack_u32x2(2, 0), pack_u32x2(3, 0), pack_u32x2(1_500, 0)]);
        let e = [pieces(1, true, 2, 1, 4, 30), run];
        let v = rt_heap_pieces(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("2 past 32 MiB") && v[0].title.contains("3 made"), "{}", v[0].title);
        let e = [pieces(1, true, 0, 0, 4, 30), pieces(2, false, 0, 0, 1, 0)];
        let v = rt_heap_pieces(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("on and off (MUD_AB)"), "{}", v[0].title);
        assert!(v[0].cause.contains("no call of 4 ms or more"), "{}", v[0].cause);
    }

    #[test]
    fn the_memo_counts_what_it_spared() {
        let p = |h: u64, m: u64, us: u64| [pack_u32x2(h, m), pack_u32x2(h, m), pack_u32x2(50, 0), pack_u32x2(us, 2)];
        let e = [ev(1, EventKind::RtPrebuildMemo, 60 | AUX_ON, p(90, 10, 200)), ev(2, EventKind::RtPrebuildMemo, 60 | AUX_ON, p(90, 10, 200))];
        let v = rt_prebuild_memo(&view(&e));
        assert_eq!(v.len(), 1);
        // (180 hits at 20 µs each: 3.6 ms over 120 frames.)
        assert!(v[0].title.contains("180 of 200") && v[0].title.contains("(90%)"), "{}", v[0].title);
        assert!(v[0].title.contains("3.6 ms spared (0.030 ms a frame)"), "{}", v[0].title);
        assert!(v[0].title.contains("50 shapes kept") && v[0].title.contains("2 inputs not keyed"), "{}", v[0].title);
    }
}
