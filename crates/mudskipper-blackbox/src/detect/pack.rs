//! Lane rw-pack (2026-12-20): the blocks of textures packed by copies on the
//! card (event `pool_compact`, 321, `MUD_POOL_COMPACT`).
//!
//! Why: in the user's city drive of 2026-12-20 the blocks of textures held
//! 2.5 GB of holes beside 3.7 GB of textures while the card went past the 12
//! GB ceiling. The compaction moves the copies of the emptiest blocks into
//! the holes of the fuller ones on the card and gives the emptied blocks
//! back; this detector says whether the holes stayed under its line, what it
//! moved and gave back, and how many moves were dropped because the title
//! uploaded into the old copy meanwhile.
//!
//! And who holds the bytes that pin blocks under half full with no known
//! owner (event `pool_pinners`, 322, always on): in the drive
//! play-1797803797 74 such blocks were held by 118 MB that the census could
//! not name, with up to 2,250 MB of holes about them.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

/// The holes the compaction aims under (its start line, bytes).
pub const LINE: u64 = 512 << 20;
/// The share of seconds over [`LINE`] from which the verdict warns.
pub const WARN_SHARE: f64 = 0.5;
/// The share of moves dropped from which the verdict warns.
pub const WARN_DROPPED: f64 = 0.1;

/// One verdict while the switch was on: the holes at the start, their peak
/// and at the end, the seconds over the line, bytes moved, blocks given
/// back, moves put in use and dropped.
pub fn pool_compact(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::PoolCompact).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let n = events.len();
    let mb = |b: u64| b >> 20;
    let peak = events.iter().map(|e| e.p[1]).max().unwrap_or(0);
    let over = events.iter().filter(|e| e.p[1] > LINE).count();
    let running = events.iter().filter(|e| e.aux & 1 != 0).count();
    let moved: u64 = events.iter().map(|e| e.p[2]).sum();
    let given_back: u64 = events.iter().map(|e| unpack_u32x2(e.p[0])[1]).sum();
    let (put, dropped) = events.iter().map(|e| unpack_u32x2(e.p[3])).fold((0u64, 0u64), |a, [p, d]| (a.0 + p, a.1 + d));
    let [blocks_first, _] = unpack_u32x2(first.p[0]);
    let [blocks_last, _] = unpack_u32x2(last.p[0]);
    let over_share = over as f64 / n as f64;
    let dropped_share = if put + dropped == 0 { 0.0 } else { dropped as f64 / (put + dropped) as f64 };
    let held = over_share < WARN_SHARE || n < 30;
    let clean = dropped_share < WARN_DROPPED || put + dropped < 50;
    let severity = if held && clean { Severity::Info } else { Severity::Warning };
    let mut v = Verdict::new(
        severity,
        format!(
            "texture blocks' holes {} MB at the start, {} MB at the peak, {} MB at the end; over {} MB {over} s of {n}",
            mb(first.p[1]),
            mb(peak),
            mb(last.p[1]),
            mb(LINE)
        ),
    );
    v.what = format!(
        "Running {running} s: {} MB moved on the card, {given_back} blocks given back (blocks {blocks_first} at the start, \
         {blocks_last} at the end); moves put in use {put}, dropped {dropped} ({:.0} %: an upload into the old copy while the \
         move ran, the texture kept its old copy).",
        mb(moved),
        dropped_share * 100.0
    );
    v.cause = if !held {
        "the holes stayed over the line: copies that could not move (read through a table and used, not settled, twins), \
         textures too large for the holes of the fuller blocks, or streaming that empties blocks faster than they are packed"
            .into()
    } else if !clean {
        "many moves dropped: the title uploads into the copies the compaction picks; their blocks wait for a later look".into()
    } else {
        "the holes held under the line".into()
    };
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.next.push("the log's line \"texture blocks packed on the card\": the copies passed over by why".into());
    v.next.push("the VRAM ledger's line by owner (texture blocks, holes) at the same seconds".into());
    v.key = "memory:pool_compact".into();
    vec![v]
}

/// The bytes of no known owner from which [`pool_pinners`] warns.
pub const PINNED_WARN: u64 = 64 << 20;

/// Who holds the bytes pinning the blocks under half full (event
/// `pool_pinners`, 322; the drive play-1797803797 left 118 MB of them
/// unnamed, with 2,250 MB of holes about 74 blocks): at the worst second,
/// those let go and waiting out their submissions, the card cache's, those
/// it dropped that a slot still names, the moves' new copies, and the rest no
/// owner was named for.
pub fn pool_pinners(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::PoolPinners).collect();
    let Some(worst) = events.iter().max_by_key(|e| e.p[0]) else { return Vec::new() };
    let mb = |b: u64| b >> 20;
    let [bytes, retiring, card, moving] = worst.p;
    let [kept, dropped] = unpack_u32x2(card).map(|k| k << 10);
    let rest = bytes.saturating_sub(retiring + kept + dropped + moving);
    let held = events.iter().filter(|e| e.p[0] > 0).count();
    let severity = if rest >= PINNED_WARN { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!(
            "blocks of textures under half full pinned by bytes of no known owner: at worst {} blocks by {} MB, {} MB of them \
             named",
            worst.aux,
            mb(bytes),
            mb(bytes - rest)
        ),
    );
    v.what = format!(
        "At the worst second: let go and waiting out their submissions {} MB, kept by the card cache {} MB, dropped by it and \
         still named by a slot {} MB, new copies of moves not put in use {} MB, no owner named {} MB; such bytes in {held} of {} seconds.",
        mb(retiring),
        mb(kept),
        mb(dropped),
        mb(moving),
        mb(rest),
        events.len()
    );
    let named = [
        (retiring, "copies let go waiting out their submissions (they go within the bury lag)"),
        (kept, "the card cache's copies (dropped only for room)"),
        (dropped, "copies the card cache dropped that a slot still names: no one notes them as old copies, so no slot is remade"),
        (moving, "moves' new copies (put in use within a look)"),
        (rest, "no owner named: a reference outside the census (slots of let-go copies not noted, twins, the host's own)"),
    ];
    let top = named.iter().max_by_key(|(b, _)| *b).map_or("", |(_, w)| *w);
    v.cause = format!("most of them: {top}");
    v.confidence = 0.6;
    v.frames = (u64::from(worst.frame), u64::from(worst.frame));
    v.us = (worst.us, worst.us);
    v.next.push("the log's line \"blocks under half full held only by bytes no current copy holds\" around that second".into());
    v.key = "memory:pool_pinners".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;

    const MB: u64 = 1 << 20;

    fn ev(frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 16_000, frame, kind: EventKind::PoolCompact as u16, aux, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> Vec<Verdict> {
        pool_compact(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn the_holes_are_followed_from_start_to_end() {
        let e = [
            ev(60, 3, [pack_u32x2(195, 0), 2_492 * MB, 256 * MB, pack_u32x2(300, 2)]),
            ev(120, 3, [pack_u32x2(180, 15), 900 * MB, 512 * MB, pack_u32x2(900, 3)]),
            ev(180, 2, [pack_u32x2(170, 10), 300 * MB, 0, 0]),
        ];
        let v = view(&e);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].title, "texture blocks' holes 2492 MB at the start, 2492 MB at the peak, 300 MB at the end; over 512 MB 2 s of 3");
        assert_eq!(v[0].severity, Severity::Info, "under 30 s");
        assert!(v[0].what.contains("768 MB moved") && v[0].what.contains("25 blocks given back"), "{}", v[0].what);
        assert!(v[0].what.contains("put in use 1200, dropped 5"), "{}", v[0].what);
        assert!(view(&[]).is_empty());
    }

    #[test]
    fn it_warns_when_the_holes_stay_over_the_line() {
        let e: Vec<EventRec> = (0..40).map(|i| ev(i * 60, 3, [pack_u32x2(195, 0), 1_500 * MB, 0, 0])).collect();
        let v = view(&e);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].cause.starts_with("the holes stayed over the line"), "{}", v[0].cause);
        // Many moves dropped, the holes held.
        let e: Vec<EventRec> = (0..40).map(|i| ev(i * 60, 3, [pack_u32x2(150, 0), 200 * MB, 0, pack_u32x2(10, 5)])).collect();
        let v = view(&e);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].cause.starts_with("many moves dropped"), "{}", v[0].cause);
    }

    fn pin(frame: u32, blocks: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 16_000, frame, kind: EventKind::PoolPinners as u16, aux: blocks, p, ..Default::default() }
    }

    /// The drive's worst second: 118 MB over 74 blocks, most of it let go.
    #[test]
    fn the_pinners_are_named_at_the_worst_second() {
        let card = pack_u32x2(8 << 10, 6 << 10);
        let e = [pin(60, 10, [20 * MB, 10 * MB, 0, 0]), pin(120, 74, [118 * MB, 80 * MB, card, 4 * MB]), pin(180, 0, [0; 4])];
        let v = pool_pinners(&View { frames: &[], events: &e, history: &[], source: Source::None, online: false });
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].title, "blocks of textures under half full pinned by bytes of no known owner: at worst 74 blocks by 118 MB, 98 MB of them named");
        assert_eq!(v[0].severity, Severity::Info, "20 MB unnamed");
        assert!(v[0].what.contains("no owner named 20 MB; such bytes in 2 of 3 seconds"), "{}", v[0].what);
        assert!(v[0].cause.contains("let go waiting"), "{}", v[0].cause);
        assert!(v[0].what.contains("kept by the card cache 8 MB, dropped by it and still named by a slot 6 MB"), "{}", v[0].what);
        // Most of them dropped by the card cache and still named.
        let e = [pin(60, 74, [118 * MB, 0, pack_u32x2(0, 100 << 10), 0])];
        let v = pool_pinners(&View { frames: &[], events: &e, history: &[], source: Source::None, online: false });
        assert!(v[0].cause.contains("the card cache dropped"), "{}", v[0].cause);
        assert_eq!(v[0].severity, Severity::Info, "18 MB unnamed");
        let e = [pin(60, 74, [118 * MB, 0, 0, 0])];
        let v = pool_pinners(&View { frames: &[], events: &e, history: &[], source: Source::None, online: false });
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].cause.contains("no owner named"), "{}", v[0].cause);
    }
}
