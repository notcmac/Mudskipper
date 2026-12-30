//! 2026-12-30. A light submission sent in two while the card stands with nothing to run
//! (`CMAC_SEND_READY_FRONT=1`, off unless set; a trial).
//!
//! [`super::execute`] sends a heavy submission in groups. A light one goes whole, also while the
//! card has run all it was given: its first lists then wait until the last is prepared. With the
//! switch on such a submission is cut once, near the middle of its preparing, so the card gets the
//! front of it sooner.
//!
//! Only *whether* a submission may be cut changes here. Where it may be cut, and all that goes with
//! it, is the parent's, live for heavy submissions since 2026-12-15: a cut only where nothing behind
//! it writes title memory at large, orders the submission behind the other queue, writes what the
//! front reads or reads what the front writes ([`super::rest_reason`]); a submission that names a
//! list twice, or has a read-back pending, goes whole; both parts go in the title's order under one
//! hold of the submission lock and of the queue's line, so the title's own signal comes after the
//! second. The parent's live counters `order_violations` and `sent_with_unsent_dependency` watch
//! these cuts too. Their planning, sends and waits are counted apart ([`LIGHT`]) and said in this file's
//! line: the parent's counts of those steer from which weight on a submission is a heavy one.
//!
//! Never the lists closed first while a later one is still being translated (2026-12-30): nothing
//! says of a list before its translation ends that it holds none of the above.
//!
//! To take it out: this file, and in the parent `mod front;` and what names `front`.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Acquire, Ordering::Relaxed};

use super::super::Host;

/// The switch.
const SWITCH: &str = "CMAC_SEND_READY_FRONT";

/// The least weight and the most groups of a submission cut here: any with a list in each part, in
/// two.
pub(super) const CUT: (u64, usize) = (2, 2);

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = cmac_core::switch::on(SWITCH);
        if on {
            tracing::info!("send as prepared: a light submission goes in two while the card has no work ({SWITCH})");
        }
        on
    })
}

/// Light submissions that found the card without work, and those of them that went in two.
static MET: AtomicU64 = AtomicU64::new(0);
static WENT: AtomicU64 = AtomicU64::new(0);

/// What [`super::add_of`] counts of the light calls, by the parent's places, since the last [`line`].
pub(super) static LIGHT: [AtomicU64; super::N] = [const { AtomicU64::new(0) }; super::N];

/// Whether a submission too light to be cut may be cut in two after all: the switch is on, and
/// neither host queue has anything of ours left to run.
pub(super) fn may_go(host: &Host) -> bool {
    let may = on() && [crate::queues::GRAPHICS, crate::queues::COMPUTE].into_iter().all(|queue| {
        nothing_left(host.signalled[queue].load(Acquire), host.completed_fence(queue))
    });
    if may {
        MET.fetch_add(1, Relaxed);
    }
    may
}

/// Whether a host queue whose fence was last signalled to `sent` and stands at `done` has run
/// everything. (`u64::MAX`: the device is gone.)
const fn nothing_left(sent: u64, done: u64) -> bool {
    done != u64::MAX && done >= sent
}

/// A submission [`may_go`] let through went in two.
pub(super) fn went() {
    WENT.fetch_add(1, Relaxed);
}

/// Beside the parent's line, the same window's.
pub(super) fn line(frames: f64) {
    if on() {
        let [met, went] = [&MET, &WENT].map(|n| n.swap(0, Relaxed) as f64 / frames.max(1.0));
        let counts: [u64; super::N] = std::array::from_fn(|i| LIGHT[i].swap(0, Relaxed));
        let [ahead, planning] = [super::ADVANCE_US, super::PLAN_US].map(|i| counts[i] as f64 / 1e3 / frames.max(1.0));
        tracing::info!(
            "  {SWITCH}: a frame, {met:.2} light submissions found the card without work, {went:.2} went in two, the \
             first part {ahead:.2} ms ahead, for {planning:.3} ms of planning; second parts that waited for flights: {}",
            counts[super::LATER_BLOCKED]
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Summary, K_COPY, K_FILL, K_HOST, K_REFRESH, cut_bounds_with};
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    enum Event {
        List(usize),
        Signal(u64),
    }

    /// What the host queue sees of a submission of `lists` lists cut at `bounds`, the fence at 40
    /// before it: each group's lists in one call, the fence signalled behind each, then the title's.
    fn sequence(bounds: &[usize]) -> Vec<Event> {
        let mut events = Vec::new();
        for (fence, group) in (41..).zip(bounds.windows(2)) {
            events.extend((group[0]..group[1]).map(Event::List));
            events.push(Event::Signal(fence));
        }
        events
    }

    fn lists_of(events: &[Event]) -> Vec<usize> {
        events.iter().filter_map(|e| if let Event::List(list) = e { Some(*list) } else { None }).collect()
    }

    /// The bounds as [`super::super::execute`] finds them for a call of `weight`.
    fn bounds(sums: &[Summary], may_go: bool) -> Vec<usize> {
        const TODAY: (u64, usize) = (256, 3);
        let weight: u64 = sums.iter().map(|s| s.weight).sum();
        let (threshold, groups) = if weight >= TODAY.0 {
            TODAY
        } else if may_go {
            CUT
        } else {
            return vec![0, sums.len()];
        };
        cut_bounds_with(sums, groups, threshold)
    }

    fn meet(a: (usize, usize), b: (usize, usize)) -> bool {
        a.0 < b.1 && b.0 < a.1
    }

    /// Whether `later` may be prepared after `earlier` was sent, said afresh, list against list.
    fn parts(earlier: &Summary, later: &Summary) -> bool {
        let overwrites = later
            .title_writes
            .iter()
            .any(|&w| earlier.reads.iter().any(|&(_, a, b, _)| meet(w, (a, b))));
        let reads_back = later.reads.iter().any(|&(copy, a, b, kind)| {
            earlier.writes.iter().any(|&(owner, c, d)| meet((a, b), (c, d)) && (kind != K_REFRESH || owner != copy))
        });
        !later.run && !overwrites && !reads_back
    }

    /// A few numbers that look like chance, the same in every run.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, sides: usize) -> usize {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 33) as usize % sides
        }

        fn range(&mut self) -> (usize, usize) {
            let from = self.roll(120);
            (from, from + 1 + self.roll(6))
        }

        fn list(&mut self, heavy: bool) -> Summary {
            let mut s = Summary { weight: 1 + self.roll(if heavy { 200 } else { 12 }) as u64, ..Summary::default() };
            s.run = self.roll(12) == 0;
            for _ in 0..self.roll(3) {
                let (a, b) = self.range();
                s.reads.push((1 + self.roll(3), a, b, [K_REFRESH, K_FILL, K_HOST, K_COPY][self.roll(4)]));
            }
            for _ in 0..self.roll(2) {
                let (a, b) = self.range();
                s.writes.push((self.roll(4), a, b));
            }
            if self.roll(4) == 0 {
                s.title_writes.push(self.range());
            }
            s
        }
    }

    #[test]
    fn on_or_off_the_queue_gets_the_same_lists_in_the_same_order() {
        let mut dice = Dice(20_261_230);
        let (mut cut, mut kept_whole) = (0, 0);
        for call in 0..4_000 {
            let sums: Vec<Summary> = (0..2 + dice.roll(7)).map(|_| dice.list(call % 4 == 0)).collect();
            let n = sums.len();
            let heavy = sums.iter().map(|s| s.weight).sum::<u64>() >= 256;
            let [off, on] = [false, true].map(|may_go| bounds(&sums, may_go));
            if heavy {
                assert_eq!(off, on, "a heavy submission goes as it does without the switch");
                continue;
            }
            assert_eq!(off, [0, n], "off, a light submission goes whole");
            let [off, on] = [&off, &on].map(|bounds| sequence(bounds));
            // The same lists in the same order, none twice and none left out.
            assert_eq!(lists_of(&off), lists_of(&on));
            assert_eq!(lists_of(&on), (0..n).collect::<Vec<_>>());
            // The last signal is behind every list, where the title's own goes; at most one more.
            assert!(matches!((off.last(), on.last()), (Some(Event::Signal(_)), Some(Event::Signal(_)))));
            let signals: Vec<u64> = on.iter().filter_map(|e| if let Event::Signal(v) = e { Some(*v) } else { None }).collect();
            assert!(signals == [41] || signals == [41, 42], "{signals:?}");
            // Nothing behind the cut asks anything of what is before it.
            if signals.len() == 2 {
                cut += 1;
                let at = on.iter().position(|e| *e == Event::Signal(41)).unwrap();
                assert!(at > 0 && at < n, "each part has a list");
                for (i, earlier) in sums[..at].iter().enumerate() {
                    for (j, later) in sums[at..].iter().enumerate() {
                        assert!(parts(earlier, later), "list {} asks something of list {i}, cut at {at}", at + j);
                    }
                }
            } else {
                kept_whole += 1;
            }
        }
        assert!(cut > 500 && kept_whole > 500, "both ways were looked at: {cut} cut, {kept_whole} whole");
    }

    #[test]
    fn only_a_card_that_has_run_everything_lets_a_light_submission_go_in_two() {
        assert!(nothing_left(7, 7) && nothing_left(0, 0));
        assert!(!nothing_left(8, 7));
        assert!(!nothing_left(7, u64::MAX), "a lost device has run nothing");
    }
}
