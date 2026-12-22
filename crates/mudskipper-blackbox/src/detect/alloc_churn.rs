//! Lane fx-fix2 (2026-12-22), design F3's measurement part: small
//! allocation churn.
//!
//! `alloc_churn` (484), from events `alloc_churn` (594) and
//! `alloc_churn_link` (596, the GPU crate's `host::churn`): how often host
//! lists, their command allocators and their budget words are made and let
//! go, why landed host lists were dropped instead of kept idle, how many
//! allocator resets were the second of an allocator that had recorded
//! nothing, and whether the frames with something newly made in them (or
//! the three before) are the card's spike frames more often than the
//! others. Counts only: the time of a call is `MUD_THIN_PROFILE`'s to tell.

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{EventKind, EventRec};

/// Spikes from which the link's ratio is taken as evidence.
const LINK_SPIKES: u64 = 20;
/// The ratio from which the link warns.
const LINK_RATIO: f64 = 2.0;

/// What the events add up to.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(crate) struct Sums {
    pub frames: u64,
    pub seconds: u64,
    pub given: u64,
    pub taken: u64,
    pub resets_fresh: u64,
    pub resets_used: u64,
    pub allocators_made: u64,
    /// The most allocators made in one event (about a second).
    pub allocators_burst: u64,
    pub allocators_let_go: u64,
    pub lists_made: u64,
    pub budgets_made: u64,
    pub budgets_freed: u64,
    pub not_ran: u64,
    pub idle_count: u64,
    pub idle_bytes: u64,
}

/// [`Sums`] of the `alloc_churn` events. Pure.
pub(crate) fn sums(events: &[&EventRec]) -> Sums {
    let mut s = Sums::default();
    for e in events {
        let [given, taken] = unpack_u32x2(e.p[0]);
        let [fresh, used] = unpack_u32x2(e.p[1]);
        let [made, let_go, lists, budgets] = unpack_u16x4(e.p[2]);
        let [not_ran, idle_count, idle_bytes, freed] = unpack_u16x4(e.p[3]);
        s.frames += u64::from(e.aux);
        s.seconds += 1;
        s.given += given;
        s.taken += taken;
        s.resets_fresh += fresh;
        s.resets_used += used;
        s.allocators_made += made;
        s.allocators_burst = s.allocators_burst.max(made);
        s.allocators_let_go += let_go;
        s.lists_made += lists;
        s.budgets_made += budgets;
        s.budgets_freed += freed;
        s.not_ran += not_ran;
        s.idle_count += idle_count;
        s.idle_bytes += idle_bytes;
    }
    s
}

/// The link's sums: frames with something made in their window, of them
/// spikes; frames without, of them spikes; made in the spike frames'
/// windows, in all frames' windows.
pub(crate) fn link_sums(events: &[&EventRec]) -> [u64; 6] {
    let mut s = [0u64; 6];
    for e in events {
        for (i, v) in [unpack_u32x2(e.p[0]), unpack_u32x2(e.p[1]), unpack_u32x2(e.p[2])].into_iter().flatten().enumerate() {
            s[i] += v;
        }
    }
    s
}

/// How many times as likely a frame with something newly made in its
/// window is a card spike as one without: P(spike | made) / P(spike | none
/// made). `None` without frames of both kinds, or with no spike among the
/// frames without (then there is no ratio to take). Pure.
pub(crate) fn ratio(link: [u64; 6]) -> Option<f64> {
    let [with, with_spikes, without, without_spikes, ..] = link;
    if with == 0 || without == 0 || without_spikes == 0 {
        return None;
    }
    Some((with_spikes as f64 / with as f64) / (without_spikes as f64 / without as f64))
}

/// `alloc_churn` (484).
pub fn alloc_churn(view: &View<'_>) -> Vec<Verdict> {
    let churn: Vec<&EventRec> = view.events_of(EventKind::AllocChurn).collect();
    let linked: Vec<&EventRec> = view.events_of(EventKind::AllocChurnLink).collect();
    let mut out = Vec::new();
    if !churn.is_empty() {
        let s = sums(&churn);
        let frames = s.frames.max(1) as f64;
        let resets = s.given + s.resets_fresh + s.resets_used;
        let dropped = s.not_ran + s.idle_count + s.idle_bytes;
        let mut v = Verdict::new(
            Severity::Info,
            format!(
                "Allocator churn: {:.0} resets a frame ({:.0} of them the second reset of an allocator that recorded nothing since \
                 its first), {:.1} allocators made a second (up to {} in one); host lists made {:.2} a frame, {dropped} dropped \
                 when they landed (idle pool full by count {}, by bytes {}, did not run {}); budget words {:.2} made a frame, {} freed",
                resets as f64 / frames,
                s.resets_fresh as f64 / frames,
                s.allocators_made as f64 / s.seconds.max(1) as f64,
                s.allocators_burst,
                s.lists_made as f64 / frames,
                s.idle_count,
                s.idle_bytes,
                s.not_ran,
                s.budgets_made as f64 / frames,
                s.budgets_freed
            ),
        );
        v.what = format!(
            "Over {} game frames: {} allocators given back to the pool (reset then), {} taken from it, {} made, {} let go past \
             the pool's cap; at the take {} resets of an allocator just taken or made (its second, with nothing recorded \
             between) and {} of one the list already held; {} host lists made, {} budget words made (a 64 KiB allocation each). \
             Counts only: nothing here is timed.",
            s.frames, s.given, s.taken, s.allocators_made, s.allocators_let_go, s.resets_fresh, s.resets_used, s.lists_made, s.budgets_made
        );
        v.cause = if dropped == 0 {
            "host lists made for new title lists, none dropped at a landing in this run".into()
        } else if s.idle_count >= s.idle_bytes && s.idle_count >= s.not_ran {
            "most dropped host lists went because the idle pool held its most lists: each is made again later (a command list, an \
             allocator, its budget words)"
                .into()
        } else if s.idle_bytes >= s.not_ran {
            "most dropped host lists went because the idle pool held its most bytes".into()
        } else {
            "most dropped host lists had not run".into()
        };
        v.next.push(
            "the second resets' cost: one standing run with MUD_THIN_PROFILE=1, its 'lists opened ... in X ms' line is an upper \
             bound; under 0.1 ms a frame the reset-once change (design F3 part 2, not built) is not worth building"
                .into(),
        );
        if s.idle_count > 0 || s.idle_bytes > 0 {
            v.next.push("drops for a full idle pool: a larger idle pool (IDLE_MOST in list.rs, 512 lists / 256 MB) would cut all three kinds of churn at once".into());
        }
        v.confidence = 0.8;
        if let (Some(first), Some(last)) = (churn.first(), churn.last()) {
            v.frames = (u64::from(first.frame), u64::from(last.frame));
            v.us = (first.us, last.us);
        }
        v.events = churn.iter().take(8).map(|e| e.id).collect();
        v.key = "memory:alloc_churn".into();
        out.push(v);
    }
    if !linked.is_empty() {
        let link = link_sums(&linked);
        let [with, with_spikes, without, without_spikes, made_spikes, made_all] = link;
        let spikes = with_spikes + without_spikes;
        if spikes > 0 {
            let r = ratio(link);
            let enough = spikes >= LINK_SPIKES;
            let per = |n: u64, d: u64| if d > 0 { n as f64 / d as f64 } else { 0.0 };
            let mut v = Verdict::new(
                if enough && r.is_some_and(|r| r >= LINK_RATIO) { Severity::Warning } else { Severity::Info },
                match r {
                    Some(r) => format!(
                        "Frames with a new host list, allocator or budget buffer (in them or the three before) are {r:.1}x as likely \
                         to be card spikes as the others ({with_spikes} of {with} against {without_spikes} of {without}){}",
                        if enough { "" } else { "; too few spikes to weigh" }
                    ),
                    None => format!(
                        "Card spikes against newly made host lists, allocators and budget buffers: {with_spikes} of {with} frames \
                         with something made (in them or the three before), {without_spikes} of {without} without: no ratio to take"
                    ),
                },
            );
            v.what = format!(
                "{:.2} made in a spike frame's four-frame window, {:.2} in any frame's. A ratio near 1 says the churn and the spikes \
                 do not go together; {LINK_RATIO:.0} or more over {LINK_SPIKES} spikes or more would make the churn worth removing \
                 for the lows.",
                per(made_spikes, spikes),
                per(made_all, with + without)
            );
            v.cause = match r {
                Some(r) if enough && r >= LINK_RATIO => "the card's spikes come with newly made small objects more often than not".into(),
                Some(_) if enough => "no link between the churn and the card's spikes".into(),
                _ => "not enough frames of both kinds, or spikes, to tell".into(),
            };
            v.confidence = if enough { 0.6 } else { 0.3 };
            if let (Some(first), Some(last)) = (linked.first(), linked.last()) {
                v.frames = (u64::from(first.frame), u64::from(last.frame));
                v.us = (first.us, last.us);
            }
            v.events = linked.iter().take(8).map(|e| e.id).collect();
            v.key = "lows:alloc_churn_link".into();
            out.push(v);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn ev(id: u64, kind: EventKind, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1_000_000, frame: (id * 50) as u32, kind: kind as u16, aux: 50, p, ..Default::default() }
    }

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    fn churn(id: u64, made: u64, idle_count: u64) -> EventRec {
        ev(
            id,
            EventKind::AllocChurn,
            [pack_u32x2(12_000, 11_990), pack_u32x2(11_500, 500), pack_u16x4(made, 9, 60, 55), pack_u16x4(3, idle_count, 1, 50)],
        )
    }

    fn link(id: u64, with: [u64; 2], without: [u64; 2], made: [u64; 2]) -> EventRec {
        ev(id, EventKind::AllocChurnLink, [pack_u32x2(with[0], with[1]), pack_u32x2(without[0], without[1]), pack_u32x2(made[0], made[1]), 0])
    }

    #[test]
    fn nothing_without_events() {
        assert!(alloc_churn(&view(&[])).is_empty());
    }

    #[test]
    fn the_churn_is_told_a_frame_with_the_drop_reasons() {
        let e = [churn(1, 10, 40), churn(2, 30, 20)];
        let v = alloc_churn(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        // (2 x (12,000 given + 11,500 + 500 at the take) over 100 frames.)
        assert!(v[0].title.starts_with("Allocator churn: 480 resets a frame (230 of them the second reset"), "{}", v[0].title);
        assert!(v[0].title.contains("20.0 allocators made a second (up to 30 in one)"), "{}", v[0].title);
        assert!(v[0].title.contains("host lists made 1.20 a frame, 68 dropped"), "{}", v[0].title);
        assert!(v[0].title.contains("idle pool full by count 60, by bytes 2, did not run 6"), "{}", v[0].title);
        assert!(v[0].title.contains("budget words 1.10 made a frame, 100 freed"), "{}", v[0].title);
        assert!(v[0].cause.contains("most lists"), "{}", v[0].cause);
        assert!(v[0].next.iter().any(|n| n.contains("IDLE_MOST")));
        assert_eq!(v[0].key, "memory:alloc_churn");
    }

    #[test]
    fn the_link_is_a_ratio_of_spike_rates() {
        // No link: 2% of the frames spike with or without.
        assert_eq!(ratio([1000, 20, 500, 10, 0, 0]), Some(1.0));
        assert_eq!(ratio([1000, 60, 500, 10, 0, 0]), Some(3.0));
        // No frames of one kind, or no spike without: no ratio.
        assert_eq!(ratio([0, 0, 500, 10, 0, 0]), None);
        assert_eq!(ratio([1000, 20, 0, 0, 0, 0]), None);
        assert_eq!(ratio([1000, 20, 500, 0, 0, 0]), None);
    }

    #[test]
    fn the_link_warns_at_twice_over_twenty_spikes_and_says_nothing_without_spikes() {
        // No spikes: no verdict of the link.
        let e = [link(1, [900, 0], [600, 0], [0, 2000])];
        assert!(alloc_churn(&view(&e)).is_empty());
        // No link (ratio 1): Info.
        let e = [link(1, [500, 10], [250, 5], [12, 700]), link(2, [500, 10], [250, 5], [12, 700])];
        let v = alloc_churn(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        assert!(v[0].title.contains("1.0x as likely") && v[0].title.contains("20 of 1000 against 10 of 500"), "{}", v[0].title);
        assert!(v[0].cause.contains("no link"), "{}", v[0].cause);
        // Three times as likely over 70 spikes: Warning.
        let e = [link(1, [1000, 60], [500, 10], [150, 1800])];
        let v = alloc_churn(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("3.0x as likely"), "{}", v[0].title);
        assert_eq!(v[0].key, "lows:alloc_churn_link");
        // The same ratio over 7 spikes: too few to weigh.
        let e = [link(1, [100, 6], [50, 1], [15, 180])];
        let v = alloc_churn(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("too few spikes"), "{}", v[0].title);
        // Spikes only among the frames with something made: no ratio, told.
        let e = [link(1, [100, 25], [50, 0], [60, 180])];
        let v = alloc_churn(&view(&e));
        assert!(v[0].title.contains("no ratio to take"), "{}", v[0].title);
    }

    #[test]
    fn both_are_told_together() {
        let e = [churn(1, 10, 40), link(2, [500, 10], [250, 5], [12, 700])];
        assert_eq!(alloc_churn(&view(&e)).len(), 2);
    }
}
