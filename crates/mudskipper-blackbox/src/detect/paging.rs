//! Lane rw-paging (2026-12-20): what is still made while frames are made,
//! by owner (event `new_memory_owner`), steady against the world's first
//! minute; and the read-back buffers and the overlay's uploads kept out of
//! the frame (`MUD_READ_BACK_TURNOVER`, `MUD_OVERLAY_UPLOAD_POOL`, event
//! `paging_kept`), by switch side.

use super::{Severity, Verdict, View};
use crate::schema::{EventKind, EventRec};

/// After the first tally made while frames were made: the µs before the
/// "steady" part begins (the world's entry makes thousands at once).
const SETTLE_US: u64 = 60_000_000;

/// The owners named in the verdict, at most.
const OWNERS_SHOWN: usize = 8;

/// One Info verdict: the allocations a frame by owner, after the world's
/// first minute (steady) and over every frame.
pub fn new_memory_owners(view: &View<'_>) -> Vec<Verdict> {
    let owners: Vec<&EventRec> = view.events_of(EventKind::NewMemoryOwner).filter(|e| e.aux & 0x7fff > 0).collect();
    if owners.is_empty() {
        return Vec::new();
    }
    // (The frames come from the tallies themselves: one per tally, the
    // busiest's event, rank 0.)
    let tallies: Vec<&EventRec> = owners.iter().copied().filter(|e| e.p[2] == 0).collect();
    let start = tallies.first().map_or(0, |e| e.us);
    let steady_from = start + SETTLE_US;
    let frames = |steady: bool| -> u64 {
        tallies.iter().filter(|e| !steady || e.us >= steady_from).map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1)
    };
    let made = |steady: bool| -> u64 { tallies.iter().filter(|e| !steady || e.us >= steady_from).map(|e| e.p[3]).sum() };
    let (all_frames, steady_frames) = (frames(false), frames(true));
    let mut by: Vec<(&str, u64, u64)> = Vec::new();
    for e in &owners {
        let name = view.string(e.text_id()).unwrap_or("(name not kept)");
        let steady = if e.us >= steady_from { e.p[0] } else { 0 };
        match by.iter_mut().find(|b| b.0 == name) {
            Some(b) => {
                b.1 += e.p[0];
                b.2 += steady;
            }
            None => by.push((name, e.p[0], steady)),
        }
    }
    by.sort_by(|a, b| b.2.cmp(&a.2).then(b.1.cmp(&a.1)).then_with(|| a.0.cmp(b.0)));
    let steady_rate = made(true) as f64 / steady_frames as f64;
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "new allocations by owner: {steady_rate:.3} a frame after the world's first minute, {:.3} over every frame",
            made(false) as f64 / all_frames as f64
        ),
    );
    let listed: Vec<String> = by
        .iter()
        .take(OWNERS_SHOWN)
        .map(|(n, all, steady)| format!("{n} {:.3} a frame steady ({all} in all)", *steady as f64 / steady_frames as f64))
        .collect();
    v.what = format!(
        "over {all_frames} frames ({steady_frames} after the first minute), the four busiest makers of each tally: {}",
        listed.join(", ")
    );
    v.cause = "each new buffer, block or committed texture is mapped by the system's paging queue, and every queue's next \
               submission waits for it; the world's entry makes thousands at once, so the steady rate is what the route pays"
        .into();
    v.confidence = 0.6;
    if let (Some(a), Some(b)) = (owners.first(), owners.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.next.push(
        "take the busiest steady owner out of the frame: read-back buffers MUD_READ_BACK_TURNOVER, the overlay's uploads \
         MUD_OVERLAY_UPLOAD_POOL, host ray tracing's whole buffers MUD_RT_RECYCLE, a host list's own budgets MUD_SMALL_POOL"
            .into(),
    );
    v.key = "speed:new_memory_owners".into();
    vec![v]
}

/// Read-back buffers made a frame from which `paging_kept` warns.
const MADE_WARN: f64 = 0.5;

/// One verdict where the read-back buffers or the overlay's uploads went
/// through their pools: made a frame by switch side (what the switches
/// saved), the turnover; a warning where read backs still made many with
/// the pool full and the turnover off.
pub fn paging_kept(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::PagingKept).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let lo = |x: u64| x & 0xFFFF_FFFF;
    let hi = |x: u64| x >> 32;
    // By the turnover's side: (frames, taken, made, turned, full).
    let mut side = [[0u64; 5]; 2];
    // By the overlay switch's side: (frames, pooled, made).
    let mut overlay = [[0u64; 3]; 2];
    for e in &events {
        let f = u64::from(e.aux & 0x7fff);
        let s = &mut side[usize::from(e.p[3] & 1 != 0)];
        s[0] += f;
        s[1] += lo(e.p[0]);
        s[2] += hi(e.p[0]);
        s[3] += lo(e.p[1]);
        s[4] += hi(e.p[1]);
        let o = &mut overlay[usize::from(e.p[3] & 2 != 0)];
        o[0] += f;
        o[1] += lo(e.p[2]);
        o[2] += hi(e.p[2]);
    }
    let per = |n: u64, f: u64| n as f64 / f.max(1) as f64;
    let off_made = per(side[0][2], side[0][0]);
    let on_made = per(side[1][2], side[1][0]);
    let warn = side[0][0] > 0 && off_made >= MADE_WARN && side[0][4] > 0;
    let title = match (side[0][0] > 0, side[1][0] > 0) {
        (true, true) => format!(
            "read-back buffers made: {on_made:.3} a frame with MUD_READ_BACK_TURNOVER, {off_made:.3} without ({:.3} a frame saved)",
            off_made - on_made
        ),
        (false, true) => format!("read-back buffers made: {on_made:.3} a frame with MUD_READ_BACK_TURNOVER"),
        _ => format!("read-back buffers made: {off_made:.3} a frame (MUD_READ_BACK_TURNOVER off)"),
    };
    let mut v = Verdict::new(if warn { Severity::Warning } else { Severity::Info }, title);
    let side_text = |s: [u64; 5]| {
        format!(
            "{} frames: taken again {:.3} a frame, made {:.3}, let go to make room {:.3}, given back to a full pool {:.3}",
            s[0],
            per(s[1], s[0]),
            per(s[2], s[0]),
            per(s[3], s[0]),
            per(s[4], s[0])
        )
    };
    let overlay_text = |o: [u64; 3]| format!("{} frames: from the pool {}, made {}", o[0], o[1], o[2]);
    v.what = format!(
        "read backs, turnover off: {}; on: {}. The overlay's uploads, MUD_OVERLAY_UPLOAD_POOL off: {}; on: {}",
        side_text(side[0]),
        side_text(side[1]),
        overlay_text(overlay[0]),
        overlay_text(overlay[1])
    );
    v.cause = if warn {
        "the read-back pool (64 buffers, 64 MiB) is full of size classes no longer asked for: every read back of another class \
         makes a new buffer and frees it again, each a wait of every queue for the system's paging"
            .into()
    } else {
        "a buffer taken again is no new allocation: no paging wait for it".into()
    };
    v.confidence = 0.6;
    if let (Some(a), Some(b)) = (events.first(), events.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.next.push(
        "A/B: bench.ps1 -InLaunch MUD_READ_BACK_TURNOVER -Phase 10 -Runs 2 (and MUD_OVERLAY_UPLOAD_POOL); a route A/B for the paging \
         (card_held, new_memory_owners)"
            .into(),
    );
    v.key = "speed:paging_kept".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;

    fn rec(kind: EventKind, us: u64, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: us, us, frame: (us / 16_000) as u32, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn owners_are_listed_by_their_steady_rate() {
        let e = [
            // The world's entry: thousands at once.
            rec(EventKind::NewMemoryOwner, 1_000_000, 60, [3000, 7, 0, 3600]),
            rec(EventKind::NewMemoryOwner, 1_000_000, 60, [600, 9, 1, 3600]),
            // Steady: a few a second.
            rec(EventKind::NewMemoryOwner, 70_000_000, 60, [4, 3, 0, 6]),
            rec(EventKind::NewMemoryOwner, 70_000_000, 60, [2, 7, 1, 6]),
        ];
        let v = new_memory_owners(&view(&e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("0.100 a frame after the world's first minute"), "{}", v[0].title);
        assert!(v[0].title.contains("30.050 over every frame"), "{}", v[0].title);
        assert!(v[0].what.contains("(name not kept) 0.100 a frame steady (3606 in all)"), "{}", v[0].what);
        assert!(new_memory_owners(&view(&[])).is_empty());
    }

    #[test]
    fn the_turnover_side_shows_what_it_saved() {
        let pack = crate::payload::pack_u32x2;
        let e = [
            rec(EventKind::PagingKept, 1_000_000, 100, [pack(10, 300), pack(0, 300), pack(0, 2), 0]),
            rec(EventKind::PagingKept, 2_000_000, 100, [pack(300, 10), pack(20, 30), pack(3, 0), 3]),
        ];
        let v = paging_kept(&view(&e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("0.100 a frame with MUD_READ_BACK_TURNOVER, 3.000 without (2.900 a frame saved)"), "{}", v[0].title);
        assert!(v[0].what.contains("on: 100 frames: from the pool 3, made 0"), "{}", v[0].what);
        // The turnover alone, little made: Info.
        let v = paging_kept(&view(&e[1..]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(paging_kept(&view(&[])).is_empty());
    }
}
