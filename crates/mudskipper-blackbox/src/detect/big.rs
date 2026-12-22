//! Lane rw-big (2026-12-21): memory spent to save work on the user's PC
//! (24 GB card, 64 GB RAM; the 12 GB ceiling lifted): the card cache sized
//! from the budget (event `card_cache_big`, 385, `MUD_CARD_CACHE_BIG`), the
//! big recycle bin of host ray tracing's whole buffers (event
//! `rt_recycle_big`, 386, `MUD_RT_RECYCLE_BIG`) and the pager's big warm
//! pool (event `pager_keep_big`, 387, `MUD_PAGER_KEEP_BIG`).
//!
//! Each keeper gives way at the card's line (the policy's line less a point
//! of the floor's budget) or when the PC's memory runs short: the verdicts
//! say how often it stood empty for that, and what it saved.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

/// Seconds from which a verdict may warn.
pub const SECONDS_LEAST: usize = 30;

/// The median of `v` (0 when empty).
fn median(mut v: Vec<u64>) -> u64 {
    if v.is_empty() {
        return 0;
    }
    v.sort_unstable();
    v[v.len() / 2]
}

fn mb(b: u64) -> u64 {
    b >> 20
}

/// One verdict while the card cache was sized from the budget: what it
/// kept and took back, and how long it stood at the line (keeping
/// nothing). Warning when at the line half the seconds or more: ours sits on
/// the policy's line and the store cannot help.
pub fn card_cache_big(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::CardCacheBig).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let kib = |v: u64| unpack_u32x2(v).map(|k| k << 10);
    let (mut taken, mut for_line) = (0u64, 0u64);
    for e in &events {
        let [t, l] = kib(e.p[3]);
        taken += t;
        for_line += l;
    }
    let pressed = events.iter().filter(|e| e.aux & 1 != 0).count();
    let big = events.iter().any(|e| e.aux & 2 != 0);
    let kept = median(events.iter().map(|e| e.p[0]).collect());
    let kept_most = events.iter().map(|e| e.p[0]).max().unwrap_or(0);
    let share = median(events.iter().map(|e| e.p[1]).collect());
    let headroom = median(events.iter().map(|e| e.p[2]).collect());
    let warn = events.len() >= SECONDS_LEAST && pressed * 2 >= events.len();
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!(
            "card cache sized from the budget: taken back {} MB in {} s, kept {} MB on median (up to {} MB); at the line {} s",
            mb(taken),
            events.len(),
            mb(kept),
            mb(share),
            pressed
        ),
    );
    v.what = format!(
        "MUD_CARD_CACHE_BIG on ({}): kept {} MB on median, {} MB at most, of a share of {} MB on median; ours stood {} MB \
         under the keepers' line on median (the policy's line less a point of the floor's budget) and at or over it {} s \
         of {}, the store keeping nothing then; {} MB dropped for the line.",
        if big { "a big card" } else { "not a big card: the 512 MB rule" },
        mb(kept),
        mb(kept_most),
        mb(share),
        mb(headroom),
        pressed,
        events.len(),
        mb(for_line)
    );
    v.cause = if warn {
        "ours sat on the policy's line most of the drive: the store stood empty; the room is the policy's (85 % of the \
         floor), not the store's"
            .into()
    } else {
        "judge it by texture_churn (the card cache's take-backs up, copies filled again after its drops down, pieces \
         placed down) with vram_budget (no time over the budget)"
            .into()
    };
    v.next.push("A/B MUD_CARD_CACHE_BIG (MUD_AB=<s>,MUD_CARD_CACHE_BIG): judge texture_churn's placed bytes and the hitches".into());
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "memory:card_cache_big".into();
    vec![v]
}

/// One verdict while the big RT bin was on: whole buffers taken from it
/// against made new. Warning when the bin took fewer than one in five
/// while it had room (sizes or states that do not meet).
pub fn rt_recycle_big(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RtRecycleBig).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let (mut taken, mut made) = (0u64, 0u64);
    for e in &events {
        let [t, m] = unpack_u32x2(e.p[2]);
        taken += t;
        made += m;
    }
    let pressed = events.iter().filter(|e| e.aux & 1 != 0).count();
    let held = median(events.iter().map(|e| e.p[0]).collect());
    let held_most = events.iter().map(|e| e.p[0]).max().unwrap_or(0);
    let cap = last.p[1];
    let let_go = last.p[3] << 10;
    let asked = taken + made;
    let share = if asked == 0 { 0.0 } else { taken as f64 / asked as f64 };
    let warn = events.len() >= SECONDS_LEAST && asked > 0 && share < 0.2 && pressed * 2 < events.len();
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!(
            "RT big bin: {taken} whole buffers taken again, {made} made new ({:.0} % taken) over {} lines",
            share * 100.0,
            events.len()
        ),
    );
    v.what = format!(
        "MUD_RT_RECYCLE_BIG on, cap {} MB: the bin held {} MB on median, {} MB at most; at the card's line (the bin \
         empty) {pressed} lines of {}; {} MB let go for the line since the start.",
        mb(cap),
        mb(held),
        mb(held_most),
        events.len(),
        mb(let_go)
    );
    v.cause = if warn {
        "the buffers asked do not meet those let go (another state, or more than a quarter wider): new allocations stay"
            .into()
    } else {
        "each buffer taken again is a new allocation not made: no wait on the system's paging for it; judge it by \
         new_memory_owners and card_between_lists_us"
            .into()
    };
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "memory:rt_recycle_big".into();
    vec![v]
}

/// One verdict while the pager's big warm pool was configured: hand-outs
/// served warm against committed cold, its size, and the PC's memory.
/// Warning when the PC's memory ran short 10 s or more.
pub fn pager_keep_big(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::PagerKeepBig).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let on: Vec<&&EventRec> = events.iter().filter(|e| e.aux & 1 != 0).collect();
    let short = events.iter().filter(|e| e.aux & 2 != 0).count();
    let (mut warm_runs, mut cold_runs) = (0u64, 0u64);
    for e in &on {
        let [w, c] = unpack_u32x2(e.p[2]);
        warm_runs += w;
        cold_runs += c;
    }
    let warm = median(on.iter().map(|e| e.p[0]).collect());
    let warm_most = events.iter().map(|e| e.p[0]).max().unwrap_or(0);
    let avail = events.iter().map(|e| e.p[3]).filter(|&a| a > 0).min().unwrap_or(0);
    let all = warm_runs + cold_runs;
    let share = if all == 0 { 0.0 } else { warm_runs as f64 / all as f64 };
    let secs = on.len().max(1) as f64;
    let mut v = Verdict::new(
        if short >= 10 { Severity::Warning } else { Severity::Info },
        format!(
            "pager big warm pool: {:.0} % of the commits served warm ({:.0} warm, {:.0} cold a second) over {} s on",
            share * 100.0,
            warm_runs as f64 / secs,
            cold_runs as f64 / secs,
            on.len()
        ),
    );
    v.what = format!(
        "MUD_PAGER_KEEP_BIG: on {} s of {}; warm {} MB on median while on, {} MB at most; the PC's memory available \
         {} MB at least, short (under 8 GB, the pool given back) {short} s.",
        on.len(),
        events.len(),
        mb(warm),
        mb(warm_most),
        avail
    );
    v.cause = if short >= 10 {
        "the PC's memory ran short: the pool gave its pages back and kept nothing (as without it)".into()
    } else {
        "a warm hand-out asks the system nothing (no zero-fill faults, no address-space lock): judge it by \
         pager_threads (the game's threads' commit time) and the title's late frames"
            .into()
    };
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "memory:pager_keep_big".into();
    vec![v]
}

/// One verdict while copies made again soon were kept with the big card's
/// sizes: the uploads saved against those still made again within 5 s
/// (counts since the start: the last event less the first). Warning when
/// pressed half the lines or more (ours sat on the line, nothing kept).
pub fn keep_recent_big(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::KeepRecentBig).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let d = |i: usize, half: usize| unpack_u32x2(last.p[i])[half].saturating_sub(unpack_u32x2(first.p[i])[half]);
    let (saved_mb, stale5_mb, used_again, sweep5_mb) = (d(2, 0), d(2, 1), d(3, 0), d(3, 1));
    let pressed = events.iter().filter(|e| e.aux & 1 != 0).count();
    let marked = median(events.iter().map(|e| e.p[0]).collect());
    let most = median(events.iter().map(|e| e.p[1]).collect());
    let warn = events.len() >= SECONDS_LEAST / 5 && pressed * 2 >= events.len();
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!(
            "copies kept with the big card's sizes: {saved_mb} MB of uploads saved; made again within 5 s still {} MB",
            stale5_mb + sweep5_mb
        ),
    );
    v.what = format!(
        "MUD_KEEP_RECENT_BIG on over {} lines: marked {} MB on median of up to {} MB; {used_again} copies used again \
         while kept ({saved_mb} MB of uploads saved); made again within 5 s of a let-go meanwhile: after the stale-copy \
         look {stale5_mb} MB, after the sweep {sweep5_mb} MB; pressed (nothing kept) {pressed} lines.",
        events.len(),
        mb(marked),
        mb(most)
    );
    v.cause = if warn {
        "ours sat at the keepers' line: nothing could be kept".into()
    } else {
        "judge it by residency_hitches (copies made again within 5 s down) and texture_churn".into()
    };
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "memory:keep_recent_big".into();
    vec![v]
}

/// One verdict while the textures' shelf was sized for the big card: what it
/// held against what it could. Info; judge it by `residency_hitches`
/// (blocks taken back from the shelf) and `new_memory_owners` (blocks of
/// textures made).
pub fn pool_shelf_big(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::PoolShelfBig).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let pressed = events.iter().filter(|e| e.aux & 1 != 0).count();
    let held = median(events.iter().map(|e| e.p[0]).collect());
    let held_most = events.iter().map(|e| e.p[0]).max().unwrap_or(0);
    let most = median(events.iter().map(|e| e.p[1]).collect());
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "textures' big shelf: {} MB of empty blocks on median ({} MB at most) of up to {} MB; pressed {} s of {}",
            mb(held),
            mb(held_most),
            mb(most),
            pressed,
            events.len()
        ),
    );
    v.what = format!(
        "MUD_POOL_SHELF_BIG on, blocks of {} MB: the shelf held {} MB on median, {} MB at most, against up to {} MB on \
         median (what it holds and half the headroom under the keepers' line, 128 MB to 2 GiB); pressed (the 128 MB rule \
         or nothing) {pressed} s of {}.",
        mb(last.p[2]),
        mb(held),
        mb(held_most),
        mb(most),
        events.len()
    );
    v.cause = "each block taken from the shelf is a block not made: no CreateHeap, MakeResident or paging wait; judge it \
               by residency_hitches (taken back from the shelf) and new_memory_owners (blocks of textures)"
        .into();
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "memory:pool_shelf_big".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;

    const MB: u64 = 1 << 20;
    const K: u64 = 1 << 10;

    fn ev(kind: EventKind, frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 16_000, frame, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn run(f: fn(&View<'_>) -> Vec<Verdict>, e: &[EventRec]) -> Vec<Verdict> {
        f(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn the_big_card_cache_tells_its_take_backs_and_warns_when_empty_at_the_line() {
        let good: Vec<EventRec> = (0..40)
            .map(|i| ev(EventKind::CardCacheBig, i * 60, 2, [3_000 * MB, 3_649 * MB, 4_000 * MB, pack_u32x2(20 * K, 0)]))
            .collect();
        let v = run(card_cache_big, &good);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert_eq!(
            v[0].title,
            "card cache sized from the budget: taken back 800 MB in 40 s, kept 3000 MB on median (up to 3649 MB); at the line 0 s"
        );
        assert!(v[0].what.contains("a big card"), "{}", v[0].what);
        let bad: Vec<EventRec> =
            (0..40).map(|i| ev(EventKind::CardCacheBig, i * 60, 3, [0, 3_649 * MB, 0, pack_u32x2(0, 10 * K)])).collect();
        let v = run(card_cache_big, &bad);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].what.contains("400 MB dropped for the line"), "{}", v[0].what);
        assert!(run(card_cache_big, &[]).is_empty());
    }

    #[test]
    fn the_big_rt_bin_tells_its_share_taken() {
        let good: Vec<EventRec> =
            (0..40).map(|i| ev(EventKind::RtRecycleBig, i * 60, 0, [300 * MB, 1_024 * MB, pack_u32x2(80, 20), 0])).collect();
        let v = run(rt_recycle_big, &good);
        assert_eq!(v[0].severity, Severity::Info);
        assert_eq!(v[0].title, "RT big bin: 3200 whole buffers taken again, 800 made new (80 % taken) over 40 lines");
        let bad: Vec<EventRec> =
            (0..40).map(|i| ev(EventKind::RtRecycleBig, i * 60, 0, [300 * MB, 1_024 * MB, pack_u32x2(1, 99), 0])).collect();
        assert_eq!(run(rt_recycle_big, &bad)[0].severity, Severity::Warning);
        // At the line all along: the bin empty by design, Info.
        let pressed: Vec<EventRec> =
            (0..40).map(|i| ev(EventKind::RtRecycleBig, i * 60, 1, [0, 1_024 * MB, pack_u32x2(1, 99), 2_048])).collect();
        let v = run(rt_recycle_big, &pressed);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("2 MB let go for the line"), "{}", v[0].what);
        assert!(run(rt_recycle_big, &[]).is_empty());
    }

    #[test]
    fn the_big_keeps_tell_the_uploads_saved_since_the_first_line() {
        let e: Vec<EventRec> = (0..10u64)
            .map(|i| {
                ev(EventKind::KeepRecentBig, i as u32 * 300, 0, [
                    2_000 * MB,
                    3_072 * MB,
                    pack_u32x2(100 + i * 50, 1_000 + i * 10),
                    pack_u32x2(i * 20, 500 + i),
                ])
            })
            .collect();
        let v = run(keep_recent_big, &e);
        assert_eq!(v[0].severity, Severity::Info);
        assert_eq!(v[0].title, "copies kept with the big card's sizes: 450 MB of uploads saved; made again within 5 s still 99 MB");
        assert!(v[0].what.contains("180 copies used again"), "{}", v[0].what);
        let pressed: Vec<EventRec> = (0..10).map(|i| ev(EventKind::KeepRecentBig, i * 300, 1, [0, 512 * MB, 0, 0])).collect();
        assert_eq!(run(keep_recent_big, &pressed)[0].severity, Severity::Warning);
        assert!(run(keep_recent_big, &[]).is_empty());
    }

    #[test]
    fn the_big_shelf_tells_what_it_held() {
        let e: Vec<EventRec> =
            (0..10).map(|i| ev(EventKind::PoolShelfBig, i * 60, u16::from(i == 0), [256 * MB, 1_024 * MB, 32 * MB, 2_048 * MB])).collect();
        let v = run(pool_shelf_big, &e);
        assert_eq!(v[0].title, "textures' big shelf: 256 MB of empty blocks on median (256 MB at most) of up to 1024 MB; pressed 1 s of 10");
        assert!(run(pool_shelf_big, &[]).is_empty());
    }

    #[test]
    fn the_big_warm_pool_tells_the_warm_share_and_warns_when_ram_runs_short() {
        let good: Vec<EventRec> =
            (0..40).map(|i| ev(EventKind::PagerKeepBig, i * 60, 1, [1_500 * MB, 2_048 * MB, pack_u32x2(800, 200), 20_000])).collect();
        let v = run(pager_keep_big, &good);
        assert_eq!(v[0].severity, Severity::Info);
        assert_eq!(v[0].title, "pager big warm pool: 80 % of the commits served warm (800 warm, 200 cold a second) over 40 s on");
        let short: Vec<EventRec> =
            (0..40).map(|i| ev(EventKind::PagerKeepBig, i * 60, 3, [0, 0, pack_u32x2(0, 1_000), 6_000])).collect();
        let v = run(pager_keep_big, &short);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].what.contains("6000 MB at least"), "{}", v[0].what);
        assert!(run(pager_keep_big, &[]).is_empty());
    }
}
