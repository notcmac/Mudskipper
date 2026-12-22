//! Lane rw-slab (2026-12-20): what goes first under the hard ceiling
//! (`MUD_VRAM_CEILING_MB`): the RT slabs' moves pressed from the ceiling's
//! drain line (event `rt_slab_ceil`, 365, `MUD_RT_SLAB_PRESS_CEIL`) and the
//! card cache's kept copies dropped from it (event `card_cache_ceil`, 366,
//! `MUD_CARD_CACHE_CEIL`).
//!
//! Why: both went by the budget's lines (85 % of about 20 GB, the budget's
//! sweep line less 3 points), so under a 12 GB ceiling neither ever acted:
//! in the city drives of 2026-12-20 ours stood at 13.3-13.6 GB on median
//! while the card cache kept its full 512 MB and the shared RT slabs held
//! 76-81 MB free on median, up to 424 MB.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

/// Seconds pressed (or over the line) from which a detector may warn.
pub const SECONDS_LEAST: usize = 30;
/// The shared slabs' free bytes, on median while pressed, from which
/// [`rt_slab_ceil`] warns: the moves do not keep up.
pub const SLAB_FREE_WARN: u64 = 128 << 20;
/// The kept copies' bytes, on median while over the line, from which
/// [`card_cache_ceil`] warns: the store does not let go.
pub const KEPT_WARN: u64 = 64 << 20;

/// The median of `v` (0 when empty).
fn median(mut v: Vec<u64>) -> u64 {
    if v.is_empty() {
        return 0;
    }
    v.sort_unstable();
    v[v.len() / 2]
}

/// One verdict while the RT slab ceiling press was on.
pub fn rt_slab_ceil(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RtSlabCeil).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let kib = |v: u64| unpack_u32x2(v).map(|k| k << 10);
    let pressed: Vec<&&EventRec> = events.iter().filter(|e| e.aux & 1 != 0).collect();
    let began = events.iter().filter(|e| e.aux & 2 != 0).count();
    let rounds: u64 = events.iter().map(|e| unpack_u32x2(e.p[3])[0]).sum();
    let free_pressed = median(pressed.iter().map(|e| kib(e.p[2])[0]).collect());
    let free_all = median(events.iter().map(|e| kib(e.p[2])[0]).collect());
    let slabs = median(events.iter().map(|e| kib(e.p[2])[1]).collect());
    let memory_peak = events.iter().map(|e| kib(e.p[3])[1]).max().unwrap_or(0);
    let used = median(events.iter().map(|e| e.p[0]).collect());
    let mb = |b: u64| b >> 20;
    let warn = pressed.len() >= SECONDS_LEAST && free_pressed >= SLAB_FREE_WARN;
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!(
            "RT slabs pressed under the hard ceiling {} s of {}: slabs free {} MB on median while pressed",
            pressed.len(),
            events.len(),
            mb(free_pressed)
        ),
    );
    v.what = format!(
        "MUD_RT_SLAB_PRESS_CEIL on, ceiling {} MB (the press from {} MB): ours {} MB on median; the press began {began} \
         times, {rounds} rounds of moves pressed by it; the shared slabs held {} MB free on median ({} MB while pressed) \
         of {} MB of slabs; RT structure memory {} MB at most.",
        mb(last.p[1]),
        mb(last.p[1].saturating_sub(1_536 << 20)),
        mb(used),
        mb(free_all),
        mb(free_pressed),
        mb(slabs),
        mb(memory_peak)
    );
    v.cause = if warn {
        "the moves did not keep up: the slabs stayed part-empty while pressed (structures changing, refit each frame, \
         or not still for 2 s)"
            .into()
    } else {
        "the press did what it says; judge it by vram_ceiling (seconds over), rt_slab_ratio and rt_replaced_held (no \
         structure let go while the card may still walk it)"
            .into()
    };
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "memory:rt_slab_ceil".into();
    vec![v]
}

/// One verdict while the card cache went by the hard ceiling.
pub fn card_cache_ceil(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::CardCacheCeil).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let over: Vec<&&EventRec> = events.iter().filter(|e| e.aux & 1 != 0).collect();
    let dropped: u64 = events.iter().map(|e| e.p[3]).sum();
    let kept_over = median(over.iter().map(|e| e.p[2]).collect());
    let kept_all = median(events.iter().map(|e| e.p[2]).collect());
    let used = median(events.iter().map(|e| e.p[0]).collect());
    let mb = |b: u64| b >> 20;
    let warn = over.len() >= SECONDS_LEAST && kept_over >= KEPT_WARN;
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!(
            "card cache under the hard ceiling: {} MB dropped for it; kept {} MB on median over its drain line ({} s of {})",
            mb(dropped),
            mb(kept_over),
            over.len(),
            events.len()
        ),
    );
    v.what = format!(
        "MUD_CARD_CACHE_CEIL on, ceiling {} MB (copies go from {} MB): ours {} MB on median; the kept copies held {} MB on \
         median ({} MB while over the line); {} MB dropped past what the budget asked.",
        mb(last.p[1]),
        mb(last.p[1].saturating_sub(1_536 << 20)),
        mb(used),
        mb(kept_all),
        mb(kept_over),
        mb(dropped)
    );
    v.cause = if warn {
        "the store kept copies while ours stood over the line: copies kept each submission faster than they go".into()
    } else {
        "the store did what it says; judge it by vram_ceiling (seconds over) and texture_churn (the card cache's take-backs \
         fall, uploads rise)"
            .into()
    };
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "memory:card_cache_ceil".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;

    const MB: u64 = 1 << 20;
    const K: u64 = 1 << 10;
    const C: u64 = 12_000 * MB;

    fn ev(kind: EventKind, frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 16_000, frame, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn run(f: fn(&View<'_>) -> Vec<Verdict>, e: &[EventRec]) -> Vec<Verdict> {
        f(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    fn slab(frame: u32, aux: u16, free_mb: u64) -> EventRec {
        ev(EventKind::RtSlabCeil, frame, aux, [13_300 * MB, C, pack_u32x2(free_mb * K, 1_200 * K), pack_u32x2(4, 1_500 * K)])
    }

    #[test]
    fn the_slab_press_is_info_when_the_slabs_pack() {
        let mut e = vec![slab(0, 3, 150)];
        e.extend((1..40).map(|i| slab(i * 60, 1, 40)));
        let v = run(rt_slab_ceil, &e);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert_eq!(v[0].title, "RT slabs pressed under the hard ceiling 40 s of 40: slabs free 40 MB on median while pressed");
        assert!(v[0].what.contains("began 1 times, 160 rounds"), "{}", v[0].what);
        assert!(v[0].what.contains("from 10464 MB"), "{}", v[0].what);
        assert!(run(rt_slab_ceil, &[]).is_empty());
    }

    #[test]
    fn the_slab_press_warns_when_the_slabs_stay_part_empty() {
        let e: Vec<EventRec> = (0..40).map(|i| slab(i * 60, 1, 200)).collect();
        let v = run(rt_slab_ceil, &e);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].cause.contains("did not keep up"), "{}", v[0].cause);
    }

    #[test]
    fn the_card_cache_drops_are_summed_and_a_full_store_over_the_line_warns() {
        let good: Vec<EventRec> =
            (0..40).map(|i| ev(EventKind::CardCacheCeil, i * 60, 1, [13_000 * MB, C, 8 * MB, 20 * MB])).collect();
        let v = run(card_cache_ceil, &good);
        assert_eq!(v[0].severity, Severity::Info);
        assert_eq!(v[0].title, "card cache under the hard ceiling: 800 MB dropped for it; kept 8 MB on median over its drain line (40 s of 40)");
        let bad: Vec<EventRec> = (0..40).map(|i| ev(EventKind::CardCacheCeil, i * 60, 1, [13_000 * MB, C, 512 * MB, 0])).collect();
        assert_eq!(run(card_cache_ceil, &bad)[0].severity, Severity::Warning);
        // Under the line all along: kept, Info.
        let under: Vec<EventRec> = (0..40).map(|i| ev(EventKind::CardCacheCeil, i * 60, 0, [9_000 * MB, C, 512 * MB, 0])).collect();
        assert_eq!(run(card_cache_ceil, &under)[0].severity, Severity::Info);
        assert!(run(card_cache_ceil, &[]).is_empty());
    }
}
