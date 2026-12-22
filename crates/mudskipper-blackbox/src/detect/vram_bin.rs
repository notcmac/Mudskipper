//! Lane rw-vram2 (2026-12-21): host ray tracing's card memory at the peak,
//! after the user's "VRAM is nearly maxed" (drives 14-19: ours up to 18.5
//! GB, in use 20.0-20.3 GB of a 20.6-20.9 GB budget; RT structures 3.0-3.1
//! GB at the peak, 2.9-4.3x their live structures).
//!
//! - `rt_mem_split` (356): from event `rt_mem_split` (466), the split of host
//!   ray tracing's card memory at its largest: structures alive, positions,
//!   work, leases of no level, the slabs' free room, heap room not given out
//!   and the recycle bin (which the slab ratio, `rt_slab_ratio`, does not
//!   count). In drive 19 (play-1797831139) at 05:38:01: alive 1,214 MB,
//!   positions 390, work 190, leases of no level 538, slabs free 95, the bin
//!   760.
//! - `rt_bin_fit` (397, lane s3-freeze): from event `rt_bin_fit` (507), host
//!   ray tracing's whole buffers made anew near the budget's floor and why
//!   the recycle bin gave none, each way of `MUD_RT_BIN_FIT`.

use super::{Severity, Step, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

fn mb(b: u64) -> u64 {
    b >> 20
}

/// Slack at the peak from which [`rt_mem_split`] warns (bytes).
pub const SLACK_WORTH: u64 = 512 << 20;

/// The split of one `rt_mem_split` event, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Split {
    pub live: u64,
    pub positions: u64,
    pub leased: u64,
    pub slabs: u64,
    pub bin: u64,
    pub work: u64,
    pub heaps: u64,
    pub given: u64,
}

impl Split {
    /// From the event's payload (KiB pairs). Pure.
    pub fn of(e: &EventRec) -> Split {
        let k = |w: u64| unpack_u32x2(w).map(|v| v << 10);
        let [live, positions] = k(e.p[0]);
        let [leased, slabs] = k(e.p[1]);
        let [bin, work] = k(e.p[2]);
        let [heaps, given] = k(e.p[3]);
        Split { live, positions, leased, slabs, bin, work, heaps, given }
    }

    /// Leases held for no structure in the store.
    pub fn no_level(&self) -> u64 {
        self.leased.saturating_sub(self.live)
    }

    /// The slabs' bytes not leased.
    pub fn slab_free(&self) -> u64 {
        self.slabs.saturating_sub(self.leased)
    }

    /// The heaps' bytes not given out.
    pub fn heap_free(&self) -> u64 {
        self.heaps.saturating_sub(self.given)
    }

    /// The card memory the split names: heaps, slabs, work and the bin.
    pub fn total(&self) -> u64 {
        self.heaps + self.slabs + self.work + self.bin
    }

    /// What holds nothing traced: leases of no level, slabs' free room,
    /// heap room not given out, the bin.
    pub fn slack(&self) -> u64 {
        self.no_level() + self.slab_free() + self.heap_free() + self.bin
    }
}

/// One verdict: host ray tracing's card memory at its largest, split.
pub fn rt_mem_split(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RtMemSplit).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let Some(peak) = events.iter().copied().max_by_key(|e| Split::of(e).total()) else { return Vec::new() };
    let s = Split::of(peak);
    if s.total() == 0 {
        return Vec::new();
    }
    let warn = s.slack() >= SLACK_WORTH;
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!(
            "RT card memory at its largest {} MB: {} MB holds nothing traced (the bin {} MB, leases of no level {} MB, slabs free {} MB, heaps not given {} MB)",
            mb(s.total()),
            mb(s.slack()),
            mb(s.bin),
            mb(s.no_level()),
            mb(s.slab_free()),
            mb(s.heap_free())
        ),
    );
    v.what = format!(
        "At frame {}: structures alive {} MB, positions in use {} MB, work buffers {} MB; slabs {} MB of which leased {} MB; heaps {} MB \
         of which given {} MB; the recycle bin {} MB.",
        peak.frame,
        mb(s.live),
        mb(s.positions),
        mb(s.work),
        mb(s.slabs),
        mb(s.leased),
        mb(s.heaps),
        mb(s.given),
        mb(s.bin)
    );
    v.cause = if s.bin >= s.no_level() && s.bin >= s.slab_free() {
        "the recycle bin (MUD_RT_RECYCLE, 1 GB for 3 s) keeps buffers let go for the next of their size".into()
    } else if s.no_level() >= s.slab_free() {
        "leases of structures no longer in the store: replaced structures held until their replacement ran, ended ones held by \
         top levels' tables, lists or moves"
            .into()
    } else {
        "slabs left part-empty as structures end".into()
    };
    v.confidence = 0.75;
    if warn {
        let on = |n: &str| view.switch(n).is_some_and(|s| !crate::says_off(&s));
        if s.no_level() >= 256 << 20 {
            v.next.push("Run MUD_RT_STRUCT_USAGE=1 to name who holds the leases of no level".into());
        }
        if s.slab_free() >= 256 << 20 && !on("MUD_RT_SLAB_PRESS_WASTE") {
            v.next.push("Try MUD_RT_SLAB_PRESS_WASTE=1 (slabs' moves pressed by waste)".into());
        }
    }
    v.steps.push(Step { us: peak.us, frame: u64::from(peak.frame), text: format!("total {} MB, slack {} MB", mb(s.total()), mb(s.slack())) });
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = vec![peak.id];
    v.key = "memory:rt_mem_split".into();
    vec![v]
}

/// Whole buffers made anew near the budget per 1,000 frames from which the
/// verdict proposed `MUD_RT_BIN_FIT` (with a third of them where a wider one
/// was ready) until 2026-12-22; it says [`BIN_FIT_LOST`] there since.
pub const BIN_FIT_NEAR_PER_K: f64 = 20.0;

/// Why `MUD_RT_BIN_FIT` is no longer proposed (2026-12-22): it failed this
/// detector's own measure in both drives that turned it by `MUD_AB`. Its
/// phases made whole buffers anew 2.0-2.3 times as often as the others
/// (105.0 to 239.1 and 103.4 to 208.0 per 1,000 frames) and 2.3-4 times as
/// often near the budget (25.1 to 57.4, 13.4 to 53.2): a wide buffer taken
/// for a small ask is missing for the next wide ask, and the 2.1-2.6 GB
/// taken wider keep ours nearer the floor. Supporting only (one drive, four
/// pairs of phases, crossed with another switch): card +1.24 ms [+0.38,
/// +2.11] in the A/B of two switches. Standing never comes near the budget,
/// so the switch does nothing there. The switch stays, off.
pub const BIN_FIT_LOST: &str = "MUD_RT_BIN_FIT is tried and lost, not proposed (sessions 1797883308 and 1797890253: its phases made \
                                2.0-2.3x more whole buffers anew, 2.3-4x more near the budget; card +1.24 ms in its one A/B of two \
                                switches): see the bin's mix by class (rt_bin_classes) for what the bin lacks";

/// Lane s3-freeze (2026-12-21): host ray tracing's whole buffers made anew,
/// near the budget's floor and not, and why the recycle bin gave none
/// (event `rt_bin_fit`, 507), each way of `MUD_RT_BIN_FIT` with frames both
/// ways (`MUD_AB`). Warns when the switch's frames made more anew near the
/// budget per frame than the others; says the switch lost ([`BIN_FIT_LOST`];
/// it proposed it until 2026-12-22) when it is off,
/// buffers were made near the budget at [`BIN_FIT_NEAR_PER_K`] or more per
/// 1,000 frames and a third of them had a wider one ready in the bin.
pub fn rt_bin_fit(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RtBinFit).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    // [frames, made, made near, taken, wide, running, narrower, wider, wide KiB] by off/on.
    let mut s = [[0u64; 9]; 2];
    for e in &events {
        let i = usize::from(e.aux & crate::schema::AUX_SWITCH != 0);
        let [made, near] = unpack_u32x2(e.p[0]);
        let [taken, wide] = unpack_u32x2(e.p[1]);
        let [running, narrower] = unpack_u32x2(e.p[2]);
        let [wider, wide_kib] = unpack_u32x2(e.p[3]);
        for (a, b) in s[i].iter_mut().zip([u64::from(e.aux & crate::schema::AUX_FRAMES), made, near, taken, wide, running, narrower, wider, wide_kib]) {
            *a += b;
        }
    }
    let per_k = |side: &[u64; 9], i: usize| side[i] as f64 * 1000.0 / side[0].max(1) as f64;
    let say = |side: &[u64; 9]| {
        format!(
            "{:.1} made anew per 1,000 frames ({:.1} near the budget), {:.1} taken from the bin ({:.1} wider than a quarter more, {} MB more); \
             the bin gave none as the one fitting still ran {}, all ready narrower {}, one ready wider than the rule {}",
            per_k(side, 1),
            per_k(side, 2),
            per_k(side, 3),
            per_k(side, 4),
            side[8] >> 10,
            side[5],
            side[6],
            side[7],
        )
    };
    let both = s[0][0] > 0 && s[1][0] > 0;
    let worse = both && per_k(&s[1], 2) > per_k(&s[0], 2) * 1.1 + 1.0;
    let mut v = Verdict::new(
        if worse { Severity::Warning } else { Severity::Info },
        if both {
            format!("RT whole buffers: off {}; MUD_RT_BIN_FIT on {}", say(&s[0]), say(&s[1]))
        } else {
            format!("RT whole buffers{}: {}", if s[1][0] > 0 { " (MUD_RT_BIN_FIT on)" } else { "" }, say(&s[usize::from(s[1][0] > 0)]))
        },
    );
    v.what = "Each whole buffer made anew is a committed allocation of its own: near the budget the system must make room for it \
              and every queue waits for its paging. In drives 18-20 of 2026-12-21 the worst frames were 14.9 % of the frames \
              with under 2 GB of room and few new allocations, 36.1 % with many."
        .into();
    v.cause = if worse {
        "the switch's frames made more whole buffers anew near the budget than the others: a wider buffer taken keeps the bin from the next build of its own size".into()
    } else {
        "builds asking for buffers the recycle bin did not give: of another width than the rule allows, or still in use".into()
    };
    let off = &s[0];
    if s[1][0] == 0 && per_k(off, 2) >= BIN_FIT_NEAR_PER_K && off[7] * 3 >= off[1] {
        v.next.push(format!("the bin held a wider buffer for a third or more of those made anew, but {BIN_FIT_LOST}"));
    } else if s[1][0] > 0 {
        v.next.push(format!("turn MUD_RT_BIN_FIT off: {BIN_FIT_LOST}"));
    }
    v.next.push("judge it with new_memory_owners (allocations near the budget) and the worst frames' list_late".into());
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = events.iter().take(8).map(|e| e.id).collect();
    v.key = "memory:rt_bin_fit".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::pack_u32x2;

    const MB: u64 = 1 << 20;

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    fn split_ev(id: u64, s: Split) -> EventRec {
        let k = |a: u64, b: u64| pack_u32x2(a >> 10, b >> 10);
        EventRec {
            id,
            us: id * 1_000_000,
            frame: (id * 40) as u32,
            kind: EventKind::RtMemSplit as u16,
            p: [k(s.live, s.positions), k(s.leased, s.slabs), k(s.bin, s.work), k(s.heaps, s.given)],
            ..Default::default()
        }
    }

    /// Drive 19's peak (play-1797831139, 05:38:01).
    fn drive19() -> Split {
        Split {
            live: 1214 * MB,
            positions: 390 * MB,
            leased: 1752 * MB,
            slabs: 1847 * MB,
            bin: 760 * MB,
            work: 190 * MB,
            heaps: 448 * MB,
            given: 441 * MB,
        }
    }

    #[test]
    fn the_split_reads_back_and_sums() {
        let s = drive19();
        assert_eq!(Split::of(&split_ev(1, s)), s);
        assert_eq!(s.no_level(), 538 * MB);
        assert_eq!(s.slab_free(), 95 * MB);
        assert_eq!(s.total(), (448 + 1847 + 190 + 760) * MB);
        assert_eq!(s.slack(), (538 + 95 + 7 + 760) * MB);
    }

    #[test]
    fn the_largest_is_split_and_names_the_bin() {
        let small = Split { live: 400 * MB, leased: 420 * MB, slabs: 450 * MB, heaps: 128 * MB, given: 128 * MB, ..Default::default() };
        let e = [split_ev(1, small), split_ev(2, drive19())];
        let v = rt_mem_split(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Warning));
        assert!(v[0].title.contains("the bin 760 MB") && v[0].title.contains("leases of no level 538 MB"), "{}", v[0].title);
        assert!(v[0].cause.contains("recycle bin"));
        assert!(v[0].next.iter().any(|n| n.contains("MUD_RT_STRUCT_USAGE")));
        assert_eq!(v[0].events, vec![2]);
    }

    #[test]
    fn nothing_without_events() {
        assert!(rt_mem_split(&view(&[])).is_empty());
    }

    #[test]
    fn the_bin_fit_says_each_way_and_proposes() {
        let ev = |id: u64, aux: u16, p: [u64; 4]| EventRec {
            id,
            us: id * 1_000_000,
            frame: (id * 40) as u32,
            kind: EventKind::RtBinFit as u16,
            aux,
            p,
            ..Default::default()
        };
        assert!(rt_bin_fit(&view(&[])).is_empty());
        // Off: 40 frames, 4 made (all near), 3 with a wider one ready.
        let off = [ev(1, 40, [pack_u32x2(4, 4), pack_u32x2(2, 0), pack_u32x2(1, 0), pack_u32x2(3, 0)])];
        let v = rt_bin_fit(&view(&off));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        assert!(v[0].title.contains("100.0 made anew per 1,000 frames (100.0 near the budget)"), "{}", v[0].title);
        // (Proposed until 2026-12-22; it lost on this very measure since.)
        assert!(v[0].next.iter().all(|n| !n.contains("MUD_AB")), "{:?}", v[0].next);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_RT_BIN_FIT is tried and lost") && n.contains("rt_bin_classes")));
        // On made fewer near: no warning, no proposal.
        let sw = crate::schema::AUX_SWITCH;
        let fewer = [off[0], ev(2, 40 | sw, [pack_u32x2(1, 1), pack_u32x2(5, 3), 0, pack_u32x2(0, 2048)])];
        let v = rt_bin_fit(&view(&fewer));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("MUD_RT_BIN_FIT on 25.0 made anew") && v[0].title.contains("2 MB more"), "{}", v[0].title);
        assert!(!v[0].next.iter().any(|n| n.contains("MUD_AB")));
        assert!(v[0].next.iter().any(|n| n.starts_with("turn MUD_RT_BIN_FIT off")), "{:?}", v[0].next);
        // On made more near: a warning.
        let more = [off[0], ev(2, 40 | sw, [pack_u32x2(8, 8), 0, 0, 0])];
        assert_eq!(rt_bin_fit(&view(&more))[0].severity, Severity::Warning);
    }
}
