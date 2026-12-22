//! `rt_lease_fence` (403, lane s3-rtlease, 2026-12-21): from event
//! `rt_lease_fence` (513), who holds host ray tracing's slab leases of
//! structures already gone (the top levels' tables, the view heap slots,
//! binds waiting for their list's fence, the slab moves, the rest: lists'
//! holds until their reset after the bury lag), the leases freed at their
//! list's fence against otherwise, and the holds' lag in submissions, each
//! way of `MUD_RT_LEASE_FENCE` (`MUD_AB`).
//!
//! Why: in the city drives 18-20 of 2026-12-21 the leases of structures
//! gone were 330-665 MB on average in the ten largest seconds of host ray
//! tracing's card memory, 1,341 MB at drive 18's peak second, scaling with
//! the rehydrations a second: holds in flight, a bind's kept until its list
//! was reset 64 submissions after it ran.

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{AUX_SWITCH, EventKind, EventRec};

/// The rest's average (MiB) with the switch off from which A/B is proposed.
pub const REST_WORTH_MB: u64 = 128;

/// Sums of one side's events.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Side {
    pub looks: u64,
    /// MiB summed: gone, tables, slots, waiting, moves, rest.
    pub mb: [u64; 6],
    /// The most gone at one look (MiB).
    pub most: u64,
    /// KiB freed at the fence and otherwise.
    pub freed: [u64; 2],
    /// Holds let go at their fence, their lags summed (tenths, weighted),
    /// the longest.
    pub holds: u64,
    pub lag10: u64,
    pub longest: u64,
}

impl Side {
    fn add(&mut self, e: &EventRec) {
        let [gone, tables, slots, waiting] = unpack_u16x4(e.p[0]);
        let [moves, rest, _, _] = unpack_u16x4(e.p[1]);
        let [early, other] = unpack_u32x2(e.p[2]);
        let [holds, lag] = unpack_u32x2(e.p[3]);
        self.looks += 1;
        for (s, v) in self.mb.iter_mut().zip([gone, tables, slots, waiting, moves, rest]) {
            *s += v;
        }
        self.most = self.most.max(gone);
        self.freed[0] += early;
        self.freed[1] += other;
        self.holds += holds;
        self.lag10 += holds * (lag & 0xffff);
        self.longest = self.longest.max(lag >> 16);
    }

    fn avg(&self, i: usize) -> u64 {
        self.mb[i] / self.looks.max(1)
    }

    fn words(&self) -> String {
        format!(
            "{} looks: gone {} MB on average ({} at most): tables {}, slots {}, waiting for the fence {}, moves {}, the rest {}; \
             freed at the fence {} MB, otherwise {} MB; {} holds let go at their fence, lag {:.1} submissions on average, {} the longest",
            self.looks,
            self.avg(0),
            self.most,
            self.avg(1),
            self.avg(2),
            self.avg(3),
            self.avg(4),
            self.avg(5),
            self.freed[0] >> 10,
            self.freed[1] >> 10,
            self.holds,
            if self.holds == 0 { 0.0 } else { self.lag10 as f64 / self.holds as f64 / 10.0 },
            self.longest,
        )
    }
}

/// The detector.
pub fn rt_lease_fence(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RtLeaseFence).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let mut sides = [Side::default(); 2];
    let mut peak = (0u64, 0u64);
    for e in &events {
        sides[usize::from(e.aux & AUX_SWITCH != 0)].add(e);
        let gone = unpack_u16x4(e.p[0])[0];
        if gone > peak.0 {
            peak = (gone, e.id);
        }
    }
    let [off, on] = sides;
    let both = off.looks > 0 && on.looks > 0;
    let propose = on.looks == 0 && off.avg(5) >= REST_WORTH_MB;
    // (The switch's side holding more gone leases than the side without it.)
    let worse = both && on.avg(0) > off.avg(0) + 64;
    let mut v = Verdict::new(
        if propose || worse { Severity::Warning } else { Severity::Info },
        if both {
            format!("RT leases of structures gone: off {}; MUD_RT_LEASE_FENCE on {}", off.words(), on.words())
        } else {
            format!(
                "RT leases of structures gone{}: {}",
                if on.looks > 0 { " (MUD_RT_LEASE_FENCE on)" } else { "" },
                if on.looks > 0 { on.words() } else { off.words() }
            )
        },
    );
    v.what = "A slab's range comes back when its last holder goes. The top levels' tables and the view heap slots are readers \
              that must wait; a bind's hold of a top level (and through its table every bottom level alive when it was made) \
              waited for its list's reset, 64 submissions after the list ran, unless MUD_RT_LEASE_FENCE lets it go once the \
              list's submission finished."
        .into();
    v.cause = if worse {
        "the switch's looks held more leases of structures gone than the others".into()
    } else if propose {
        "leases of structures gone held by lists past their run".into()
    } else {
        "the leases of structures gone as they were held".into()
    };
    if propose {
        v.next.push("A/B MUD_RT_LEASE_FENCE (MUD_AB=45,MUD_RT_LEASE_FENCE): binds' holds go at their list's fence, not after the bury lag".into());
    }
    v.next.push("judge it with rt_mem_split, the worst frames and device_lost (none expected)".into());
    v.confidence = 0.6;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = std::iter::once(peak.1).filter(|&id| id > 0).chain(events.iter().take(7).map(|e| e.id)).collect();
    v.key = "memory:rt_lease_fence".into();
    vec![v]
}

/// `rt_slab_reserved` (404, lane s3-asplaced, 2026-12-21): from event
/// `rt_slab_reserved` (514), host ray tracing's prebuilt structures' slabs
/// as reserved buffers mapped onto the structure heaps
/// (`MUD_RT_SLAB_RESERVED`): slabs made reserved and made whole instead,
/// leases refused for want of memory, and at the largest look the chunks'
/// memory under them against the bytes leased and the slabs' widths. Warns
/// when slabs fell back to whole buffers or leases were refused.
///
/// Why: with the slabs placed in the arena's heaps (`MUD_RT_ARENA`'s
/// prebuilt class, removed 2026-12-21) every load lost the card at the entry into the world;
/// the title's own structures in reserved buffers never did. This tells
/// whether the slabs took that way and what memory it held.
pub fn rt_slab_reserved(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RtSlabReserved).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let (mut made, mut whole, mut refused, mut way) = (0u64, 0u64, 0u64, 0u64);
    for e in &events {
        let [m, w] = unpack_u32x2(e.p[0]);
        let [r, k] = unpack_u32x2(e.p[1]);
        made += m;
        whole += w;
        refused += r;
        way = way.max(k);
    }
    let peak = events.iter().copied().max_by_key(|e| unpack_u32x2(e.p[2])[0]).unwrap_or(first);
    let [chunks, reserved] = unpack_u32x2(peak.p[2]);
    let [leased, widths] = unpack_u32x2(peak.p[3]);
    let way_words = if way == 2 { "mapped under leases" } else { "mapped whole" };
    let fell = whole + refused > 0;
    let mut v = Verdict::new(
        if fell { Severity::Warning } else { Severity::Info },
        format!(
            "RT slabs reserved (MUD_RT_SLAB_RESERVED, {way_words}): {made} made reserved, {whole} made whole instead, {refused} leases \
             refused; at the largest look {} MB of chunks under {} MB leased in {} MB of slabs ({} MB reserved)",
            chunks >> 10,
            leased >> 10,
            widths >> 10,
            reserved >> 10,
        ),
    );
    v.what = "The prebuilt structures' slabs are reserved buffers whose chunks are mapped onto the structure heaps, as the \
              title's own structures' blocks are, instead of a committed buffer each or a placed one in the arena's heaps \
              (which lost the card at the entry into the world in every load)."
        .into();
    v.cause = if whole > 0 {
        "no reserved buffer or no heap memory for a slab: made whole as before".into()
    } else if refused > 0 {
        "no heap memory under a lease: the structure was refused".into()
    } else {
        "the slabs as reserved buffers".into()
    };
    v.next.push("judge it with device_lost (none expected), rt_mem_split and new_memory_owners".into());
    v.confidence = 0.6;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = std::iter::once(peak.id).chain(events.iter().take(7).map(|e| e.id)).collect();
    v.key = "memory:rt_slab_reserved".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};

    #[test]
    fn reserved_slabs_are_told_and_fallbacks_warn() {
        let ev = |id: u64, p: [u64; 4]| EventRec {
            id,
            us: id * 1_000_000,
            frame: (id * 60) as u32,
            kind: EventKind::RtSlabReserved as u16,
            aux: 60 | AUX_SWITCH,
            p,
            ..Default::default()
        };
        let view = |e: &[EventRec]| rt_slab_reserved(&View { frames: &[], events: e, history: &[], source: Source::None, online: false });
        assert!(view(&[]).is_empty());
        let ok = [
            ev(1, [pack_u32x2(10, 0), pack_u32x2(0, 1), pack_u32x2(40 << 10, 40 << 10), pack_u32x2(30 << 10, 40 << 10)]),
            ev(2, [pack_u32x2(5, 0), pack_u32x2(0, 1), pack_u32x2(60 << 10, 60 << 10), pack_u32x2(50 << 10, 60 << 10)]),
        ];
        let v = view(&ok);
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        assert!(v[0].title.contains("mapped whole): 15 made reserved, 0 made whole") && v[0].title.contains("60 MB of chunks under 50 MB"), "{}", v[0].title);
        let fell = [ev(1, [pack_u32x2(1, 2), pack_u32x2(3, 2), 0, 0])];
        let v = view(&fell);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("under leases") && v[0].title.contains("3 leases refused"), "{}", v[0].title);
        assert!(v[0].cause.contains("made whole"), "{}", v[0].cause);
    }

    fn ev(id: u64, aux: u16, gone: [u64; 4], held: [u64; 2], freed: [u64; 2], lag: [u64; 3]) -> EventRec {
        EventRec {
            id,
            us: id * 1_000_000,
            frame: (id * 60) as u32,
            kind: EventKind::RtLeaseFence as u16,
            aux,
            p: [
                pack_u16x4(gone[0], gone[1], gone[2], gone[3]),
                pack_u16x4(held[0], held[1], 0, 64),
                pack_u32x2(freed[0], freed[1]),
                pack_u32x2(lag[0], lag[1] | lag[2] << 16),
            ],
            ..Default::default()
        }
    }

    fn run(e: &[EventRec]) -> Vec<Verdict> {
        rt_lease_fence(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn nothing_without_events() {
        assert!(run(&[]).is_empty());
    }

    #[test]
    fn a_big_rest_with_the_switch_off_proposes_it() {
        let e: Vec<EventRec> = (1..=4).map(|i| ev(i, 60, [600, 100, 10, 0], [20, 470], [0, 300 << 10], [0, 0, 0])).collect();
        let v = run(&e);
        assert_eq!((v.len(), v[0].severity), (1, Severity::Warning));
        assert!(v[0].title.contains("gone 600 MB on average (600 at most)") && v[0].title.contains("the rest 470"), "{}", v[0].title);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_AB=45,MUD_RT_LEASE_FENCE")));
    }

    #[test]
    fn both_ways_are_told_and_lags_weighted() {
        let mut e: Vec<EventRec> = (1..=2).map(|i| ev(i, 60, [600, 100, 10, 0], [20, 470], [0, 300 << 10], [0, 0, 0])).collect();
        e.push(ev(3, 60 | AUX_SWITCH, [150, 100, 10, 20], [20, 0], [200 << 10, 50 << 10], [10, 25, 6]));
        e.push(ev(4, 60 | AUX_SWITCH, [150, 100, 10, 20], [20, 0], [200 << 10, 50 << 10], [30, 35, 9]));
        let v = run(&e);
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].title);
        assert!(v[0].title.contains("MUD_RT_LEASE_FENCE on 2 looks: gone 150 MB"), "{}", v[0].title);
        // (10 at 2.5 and 30 at 3.5: 3.25.)
        assert!(v[0].title.contains("40 holds let go at their fence, lag 3.2 submissions on average, 9 the longest"), "{}", v[0].title);
    }
}
