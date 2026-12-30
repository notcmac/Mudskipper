//! The frame clock's tests: the on this tree's clock, without its replay branch and its
//! live-cap window, which this tree does not have (its cap is `super::cap`). Ported
//! 2026-12-22.
use super::*;

const PACED: Pacing = Pacing { rebase: true, catch_up: false, adaptive: false };
const ADAPTIVE: Pacing = Pacing { adaptive: true, ..PACED };

/// The tests that read or set what the whole process shares
/// ([`framepace::ADAPTIVE_HOLDING`], the hold), one at a time.
pub(super) fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

fn us(us: u64) -> Duration {
    Duration::from_micros(us)
}

fn thirtieth() -> Duration {
    us(33_333)
}

fn timer(start: Instant, interval: Duration, first: u64) -> Timer {
    Timer::new(start, interval, interval, 1, first)
}

fn no_clock() -> FrameClock {
    FrameClock { timer: None, last: [0; EVENT_KINDS] }
}

/// Complete a flip at its planned deadline without changing global clocks.
fn flip(timer: &mut Timer, now: Instant, last: u64, limit: Duration, pacing: Pacing) -> Plan {
    flip_with_generation(timer, now, last, limit, pacing, false)
}

fn flip_with_generation(
    timer: &mut Timer,
    now: Instant,
    last: u64,
    limit: Duration,
    pacing: Pacing,
    generating: bool,
) -> Plan {
    let c = &mut timer.clocks[FLIP as usize];
    let start = c.start;
    let mut p = c.plan_with_rebase(now, timer.interval, last, limit, pacing);
    let pacer = timer.flip_pacer(FLIP, &p, pacing, generating);
    let interval_us = timer.interval.as_micros() as u32;
    if let Some(mut sample) = p.sample(pacer.as_deref(), now, interval_us, limit) {
        let release = start + p.target;
        assert_eq!(release, now + p.planned);
        assert!(release <= now + limit);
        sample.released(release);
    }
    timer.clocks[FLIP as usize].finish_hold(&p, now);
    p
}

#[test]
fn vblanks_yield_to_the_live_adaptive_controller_until_it_stops() {
    let _one = one_at_a_time();
    let mut now = Instant::now();
    let mut clock = no_clock();
    clock.timer = Some(timer(now, SIXTIETH, 0));
    let t = clock.timer.as_mut().unwrap();
    let mut last = 0;
    for _ in 0..40 {
        now += ms(31);
        let plan = flip(t, now, last, SIXTIETH, ADAPTIVE);
        last = plan.tick;
        now += plan.planned;
    }
    let owner = t.pacer.clone().unwrap();
    let mut sample = owner.lock().unwrap();
    clock.publish_holding(&owner, sample.holding());
    assert!(adaptive_holding());
    sample.arrived(now + Duration::from_secs(2), 16_667);
    clock.publish_holding(&owner, sample.holding());
    assert!(!adaptive_holding());
    clock.restart(ms(25), ms(25), 1);
    clock.publish_holding(&owner, true);
    assert!(!adaptive_holding(), "a retired wait cannot re-engage the guard");
}

#[test]
fn vblanks_shorten_only_the_flip_without_restarting_or_feeding_back_into_the_cap() {
    let start = Instant::now();
    let cap = thirtieth();
    let held = us(33_300);
    let mut t = timer(start, cap, 0);
    let pacer = Arc::new(Mutex::new(framepace::Pacer::default()));
    t.pacer = Some(pacer.clone());
    let ns = held.as_nanos() as u64;
    assert_eq!(t.event_interval(ORIGIN, 0, ns), cap);
    assert_eq!(t.event_interval(FLIP, 0, ns), held);
    assert_eq!(t.event_interval(FLIP, 90_000, 0), cap);
    assert_eq!(t.clocks[FLIP as usize].start, start + held * 90_000);
    assert_eq!(t.event_interval(FLIP, 90_000, u64::MAX), cap);
    assert_eq!((t.interval, t.generation), (cap, 0));
    assert!(Arc::ptr_eq(t.pacer.as_ref().unwrap(), &pacer));
}

#[test]
fn disabled_pacing_matches_the_original_event_clock() {
    let start = Instant::now();
    for value in [Some("0"), Some("off"), Some("False"), Some(" no ")] {
        for rebase in [true, false] {
            let mut t = timer(start, SIXTIETH, 0);
            let mut original = t.clocks[FLIP as usize];
            let mut last = 0;
            for i in 1..=200 {
                let now = start + ms(i * 27 + (i % 2) * 9);
                let limit = ms([0, 5, 17, 100][i as usize % 4]);
                let base = Pacing { rebase, catch_up: i % 3 == 0, ..PACED };
                let pacing = Pacing { adaptive: framepace::parse(value), ..base };
                let p = flip(&mut t, now, last, limit, pacing);
                let expected = original.plan_with_rebase(now, SIXTIETH, last, limit, base);
                assert_eq!(
                    (p.tick, p.poll, p.hr, p.target, p.planned),
                    (expected.tick, expected.poll, expected.hr, expected.target, expected.planned)
                );
                let c = t.clocks[FLIP as usize];
                assert_eq!((c.start, c.first), (original.start, original.first));
                assert!(t.pacer.is_none());
                if p.hr == S_OK {
                    last = p.tick;
                }
            }
        }
    }
}

#[test]
fn only_successful_blocking_flips_sample_the_pacer() {
    let mut t = timer(Instant::now(), ms(10), 0);
    for (kind, elapsed, last, limit, pacing) in [
        (ORIGIN, 1, 0, 10, ADAPTIVE),
        (1, 19, 0, 10, ADAPTIVE), // vblank
        (3, 19, 0, 10, ADAPTIVE), // shares the flip slot
        (FLIP, 19, 0, 0, Pacing { catch_up: true, ..ADAPTIVE }),
        (FLIP, 19, 0, 1, ADAPTIVE), // successful short poll
        (FLIP, 1, 2, 10, ADAPTIVE), // blocking time-out
    ] {
        let p = plan(ms(elapsed), t.interval, 0, last, ms(limit), pacing).unwrap();
        assert!(t.flip_pacer(kind, &p, pacing, false).is_none());
        assert!(t.pacer.is_none());
    }
    for at in [1, 19] {
        let p = plan(ms(at), t.interval, 0, 0, ms(10), ADAPTIVE).unwrap();
        assert!(t.flip_pacer(FLIP, &p, ADAPTIVE, false).is_some());
    }
}

/// A disabled policy drops the history even when a caller still owns the previous flip.
#[test]
fn disabling_and_reenabling_starts_unheld() {
    let mut now = Instant::now();
    let mut t = timer(now, SIXTIETH, 0);
    let mut last = 0;
    let mut frames = |t: &mut Timer, pacing, count| {
        let mut wait = Duration::ZERO;
        for _ in 0..count {
            now += ms(31);
            let p = flip(t, now, last, ms(50), pacing);
            last = p.tick;
            wait = p.planned;
            now += wait;
        }
        wait
    };
    assert_eq!(frames(&mut t, ADAPTIVE, 20), Duration::ZERO);
    assert_eq!(frames(&mut t, ADAPTIVE, 20), us(930));
    let old = t.pacer.clone().unwrap();
    let mut old_sample = old.lock().unwrap();
    // A second caller cannot disturb the in-flight sample or wait on
    // its lock. The native clock still serves the event.
    assert_eq!(frames(&mut t, ADAPTIVE, 1), Duration::ZERO);
    assert_eq!(frames(&mut t, PACED, 1), Duration::ZERO);
    assert!(t.pacer.is_none());
    assert_eq!(frames(&mut t, ADAPTIVE, 20), Duration::ZERO);
    assert!(!Arc::ptr_eq(&old, t.pacer.as_ref().unwrap()));
    old_sample.released(t.clocks[FLIP as usize].start);
    assert_eq!(frames(&mut t, ADAPTIVE, 20), us(930));
}

#[test]
fn effective_generation_owns_flips_before_and_between_generated_presents() {
    let start = Instant::now();
    // (The third, added in review: frames are generated now, whatever the settings say.)
    for (layer, xess, generating) in [(true, false, false), (false, true, false), (false, false, true)] {
        let mut t = timer(start, SIXTIETH, 0);
        let mut last = 0;
        let mut now = start;
        for _ in 0..4 {
            let plan = flip_with_generation(
                &mut t,
                now,
                last,
                SIXTIETH,
                ADAPTIVE,
                generation_owns_flip(layer, xess, generating),
            );
            assert!(t.pacer.is_none());
            // Nothing is added to the clock's own wait under generation.
            assert_eq!(plan.extra, Duration::ZERO);
            last = plan.tick;
            now += plan.planned;
        }
    }
    // Off, or fallen back to the plain swap chain: the flips are paced.
    let mut t = timer(start, SIXTIETH, 0);
    flip_with_generation(&mut t, start, 0, SIXTIETH, ADAPTIVE, generation_owns_flip(false, false, false));
    assert!(t.pacer.is_some());
}

#[test]
fn generation_suspends_only_adaptive_holds_and_restarts_learning() {
    let mut now = Instant::now();
    let mut t = timer(now, SIXTIETH, 0);
    let mut last = 0;
    let mut step = |t: &mut Timer, gap, generating| {
        now += ms(gap);
        let p = flip_with_generation(t, now, last, ms(60), ADAPTIVE, generating);
        last = p.tick;
        now += p.planned;
        p
    };
    for _ in 0..40 {
        step(&mut t, 31, false);
    }
    assert!(!step(&mut t, 31, false).extra.is_zero());
    let old = t.pacer.clone().unwrap();
    assert_eq!(step(&mut t, 31, true).planned, Duration::ZERO);
    assert!(t.pacer.is_none());
    let native = step(&mut t, 2, true);
    assert!(native.planned > Duration::ZERO && native.extra.is_zero());
    for _ in 0..30 {
        assert!(step(&mut t, 20, false).extra.is_zero());
    }
    assert!(!Arc::ptr_eq(&old, t.pacer.as_ref().unwrap()));
    for _ in 0..5 {
        step(&mut t, 20, false);
    }
    assert_eq!(step(&mut t, 20, false).extra, us(600));
}

#[test]
fn an_adaptive_hold_does_not_count_as_a_native_cap_wait_for_reflex() {
    let mut missed = plan(ms(29), ms(10), 0, 0, ms(12), ADAPTIVE).unwrap();
    assert_eq!((missed.hr, missed.planned), (S_OK, Duration::ZERO));
    missed.hold(ms(4), ms(12));
    // Even a hold above both Reflex cap thresholds, with oversleep, is uncapped.
    assert_eq!(missed.planned, ms(4));
    assert_eq!(missed.wait_parts_us(ms(5), ms(1)), (0, 5_000));
    let mut early = plan(ms(7), ms(10), 0, 0, ms(12), ADAPTIVE).unwrap();
    assert_eq!(early.wait_parts_us(ms(4), ms(1)), (4_000, 0));
    early.hold(ms(8), ms(12));
    // One millisecond of preemption leaves two of the original three to block.
    assert_eq!(early.wait_parts_us(ms(8), ms(1)), (2_000, 6_000));
}

#[test]
fn extended_flips_can_still_contain_native_cap_time() {
    // A fast producer reaches the blocking flip 3 ms before a native
    // tick. A longer hold does not erase that part of the wait.
    let mut p = plan(us(5_333), us(8_333), 0, 0, us(30_000), ADAPTIVE).unwrap();
    p.hold(us(20_000), us(30_000));
    assert_eq!((p.planned, p.extra), (us(20_000), us(17_000)));
    for (blocked, late, native) in [(20_500, 500, 3_000), (19_400, 400, 2_000), (16_000, 0, 0)] {
        assert_eq!(p.wait_parts_us(us(blocked), us(late)).0, native);
    }
}

#[test]
fn an_in_flight_flip_cannot_publish_across_a_cap_restart() {
    let index = FLIP as usize;
    let start = Instant::now();
    let mut clock = no_clock();
    clock.timer = Some(timer(start, SIXTIETH, 0));
    let now = start + ms(91);
    let t = clock.timer.as_mut().unwrap();
    let generation = t.generation;
    let mut pending = t.clocks[index].plan_with_rebase(now, SIXTIETH, 0, ms(20), ADAPTIVE);
    pending.hold(ms(5), ms(20));
    assert_eq!(pending.tick, 5);
    clock.restart(ms(10), ms(10), 1);
    let t = clock.timer.as_mut().unwrap();
    let current = t.generation;
    let arrival = t.clocks[index].start + ms(1);
    let next = t.clocks[index].plan_with_rebase(arrival, ms(10), 0, ms(10), PACED);
    clock.complete(index, current, &next, arrival);
    assert_eq!(clock.last[index], 1);
    clock.complete(index, generation, &pending, now);
    assert_eq!(clock.last[index], 1);
}

#[test]
fn a_hold_respects_the_original_timeout_tick_and_rebase() {
    let start = Instant::now();
    for rebase in [true, false] {
        let index = FLIP as usize;
        let mut clock = no_clock();
        clock.timer = Some(timer(start, ms(10), 0));
        let now = start + ms(29);
        let c = &mut clock.timer.as_mut().unwrap().clocks[index];
        let mut p = c.plan_with_rebase(now, ms(10), 0, ms(12), Pacing { rebase, ..ADAPTIVE });
        assert_eq!(p.planned, Duration::ZERO);
        p.hold(ms(40), ms(12));
        assert_eq!((p.tick, p.hr, p.planned, start + p.target), (2, S_OK, ms(12), now + ms(12)));
        let release = now + p.planned;
        clock.complete(index, 0, &p, now);
        let c = &mut clock.timer.as_mut().unwrap().clocks[index];
        assert_eq!((c.first, c.start), if rebase { (2, release) } else { (0, start) });
        if rebase {
            let next = c.plan_with_rebase(release + ms(2), ms(10), p.tick, ms(10), PACED);
            assert_eq!((next.tick, next.planned, c.start + next.target), (3, ms(8), release + ms(10)));
        }
    }
    let mut p = plan(ms(1), ms(10), 0, 0, ms(10), ADAPTIVE).unwrap();
    p.hold(ms(2), ms(10)); // never shorten the title's own wait
    assert_eq!((p.planned, p.target), (ms(9), ms(10)));
}

#[test]
fn alternating_producer_times_converge_without_drift() {
    let start = Instant::now();
    let mut t = timer(start, SIXTIETH, 0);
    let (mut took, mut released, mut last) = (start, start, 0);
    let mut gaps = Vec::new();
    // The next frame is produced while submit processes this one. An
    // 18/36 ms producer averages 27 ms, with 12 ms of submit work.
    for i in 0..2_400 {
        took = released.max(took + ms([18, 36][i % 2]));
        let now = took + ms(12);
        let p = flip(&mut t, now, last, ms(100), ADAPTIVE);
        assert_eq!(p.hr, S_OK);
        last = p.tick;
        let next = now + p.planned;
        gaps.push((next - released).as_micros() as u32);
        released = next;
    }
    assert_eq!(&gaps[1..5], &[36_000, 18_000, 36_000, 18_000]);
    for window in gaps[300..].chunks_exact(300) {
        let mean = window.iter().sum::<u32>() / window.len() as u32;
        let mut steps: Vec<_> = window.windows(2).map(|w| w[0].abs_diff(w[1])).collect();
        steps.sort_unstable();
        let p95 = steps[steps.len() * 95 / 100];
        assert!((27_000..28_350).contains(&mean), "mean {mean} us");
        assert!(p95 < 4_000, "p95 {p95} us");
        let worst = *steps.last().unwrap();
        assert!(worst < 10_000, "worst step {worst} us");
        println!("synthetic 18/36 ms, mean {mean} us, step p95 {p95} us, max {worst} us");
    }
}

/// The same producer with no cap chosen (a tick every microsecond).
/// Evened out as well, at the producer's own rate.
#[test]
fn an_uncapped_alternating_producer_is_evened_out_too() {
    let start = Instant::now();
    let mut t = timer(start, us(UNCAPPED), 0);
    let (mut took, mut released, mut last) = (start, start, 0);
    let mut gaps = Vec::new();
    for i in 0..2_400 {
        took = released.max(took + us([9_000, 15_000][i % 2]));
        let now = took + us(5_000);
        let p = flip(&mut t, now, last, ms(1_000), ADAPTIVE);
        assert_eq!(p.hr, S_OK);
        last = p.tick;
        let next = now + p.planned;
        gaps.push((next - released).as_micros() as u32);
        released = next;
    }
    assert_eq!(&gaps[1..5], &[15_000, 9_000, 15_000, 9_000]);
    for window in gaps[300..].chunks_exact(300) {
        let mean = window.iter().sum::<u32>() / window.len() as u32;
        let mut steps: Vec<_> = window.windows(2).map(|w| w[0].abs_diff(w[1])).collect();
        steps.sort_unstable();
        let p95 = steps[steps.len() * 95 / 100];
        assert!((12_000..12_600).contains(&mean), "mean {mean} us");
        assert!(p95 < 3_000, "p95 {p95} us");
    }
}

#[test]
fn polls_blocking_waits_and_overflow() {
    let check = |t, last, limit| {
        let p = plan(ms(t), ms(10), 0, last, ms(limit), PACED).unwrap();
        (p.tick, p.hr, p.poll, p.planned)
    };
    assert_eq!(check(19, 0, 0), (2, TIMEOUT, true, ms(0)));
    assert_eq!(check(19, 0, 1), (1, S_OK, true, ms(0)));
    assert_eq!(check(97, 0, 10), (9, S_OK, false, ms(0)));
    assert_eq!(check(1, 2, 10), (3, TIMEOUT, false, ms(10)));
    assert_eq!(check(1, 2, 29), (3, S_OK, false, ms(29)));
    // A time-out that ends on the tick itself still takes it.
    let p = plan(us(8_000), us(16_000), 0, 0, us(8_000), PACED).unwrap();
    assert_eq!((p.hr, p.planned), (S_OK, us(8_000)));
    assert!(plan(ms(1), ms(1), u64::MAX, 0, ms(1), PACED).is_none());
    assert!(plan(ms(1), ms(1), 0, u64::MAX, ms(1), PACED).is_none());
}

/// `CMAC_FRAME_CATCH_UP`: only an explicit 1 lets a short poll take a passed tick.
#[test]
fn missed_ticks_with_short_timeouts_require_explicit_opt_in() {
    for (value, enabled) in [
        (None, false),
        (Some("0"), false),
        (Some("true"), false),
        (Some(""), false),
        (Some("1"), true),
        (Some(" 1 "), true),
    ] {
        assert_eq!(parse_catch_up(value), enabled, "{value:?}");
        let pacing = Pacing { catch_up: parse_catch_up(value), ..PACED };
        for (t, limit) in [(19, 0), (12, 5)] {
            let p = plan(ms(t), ms(10), 0, 0, ms(limit), pacing).unwrap();
            assert!(p.poll);
            if enabled {
                assert_eq!((p.tick, p.hr, p.planned, p.target), (1, S_OK, ms(0), ms(t)));
            } else {
                assert_eq!((p.tick, p.hr, p.planned, p.target), (2, TIMEOUT, ms(limit), ms(t + limit)));
            }
        }
    }
}

#[test]
fn catch_up_skips_backlog_once_and_keeps_flip_rebase_independent() {
    let start = Instant::now();
    let late = start + ms(97);
    let pacing = Pacing { catch_up: true, ..PACED };
    let mut t = timer(start, ms(10), 12);
    let origin = &mut t.clocks[ORIGIN as usize];
    let p = origin.plan_with_rebase(late, ms(10), 15, ms(0), pacing);
    assert_eq!((p.tick, p.hr, p.planned), (21, S_OK, ms(0)));
    assert_eq!((origin.start, origin.first), (start, 12));
    let poll = origin.plan_with_rebase(late, ms(10), p.tick, ms(0), pacing);
    assert_eq!(poll.hr, TIMEOUT);
    let next = origin.plan_with_rebase(late, ms(10), p.tick, ms(10), pacing);
    assert_eq!((next.tick, next.hr, next.planned), (22, S_OK, ms(3)));

    let flip = &mut t.clocks[2];
    let p = flip.plan_with_rebase(late, ms(10), 15, ms(10), pacing);
    assert_eq!((p.tick, p.hr, p.planned), (21, S_OK, ms(0)));
    assert_eq!((flip.start, flip.first), (late, 21));
    let next = flip.plan_with_rebase(late, ms(10), p.tick, ms(10), pacing);
    assert_eq!((next.tick, next.hr, next.planned), (22, S_OK, ms(10)));
}

#[test]
fn the_switches_are_on_except_for_an_explicit_opt_out() {
    for value in [None, Some("1"), Some("on"), Some("true"), Some(""), Some("unknown")] {
        assert!(!off(value), "{value:?}");
    }
    for value in ["0", "off", "OFF", "false", "FALSE", " off ", "no"] {
        assert!(off(Some(value)), "{value:?}");
    }
}

#[test]
fn a_missed_blocking_wait_rebases_the_clock_without_a_short_catch_up_frame() {
    let start = Instant::now();
    let interval = thirtieth();
    let mut c = Clock { start, first: 0 };
    let late = start + ms(77);
    let p = c.plan_with_rebase(late, interval, 0, interval, PACED);
    assert_eq!((p.tick, p.hr, p.planned), (2, S_OK, Duration::ZERO));
    assert_eq!((c.start, c.first), (late, 2));
    let p = c.plan_with_rebase(late + ms(10), interval, p.tick, interval, PACED);
    assert_eq!((p.tick, p.hr, p.planned), (3, S_OK, us(23_333)));
    assert_eq!(c.start + p.target, late + interval);
}

#[test]
fn below_the_cap_every_late_frame_still_returns_immediately() {
    let start = Instant::now();
    let interval = thirtieth();
    let mut c = Clock { start, first: 0 };
    for tick in 1..=100 {
        let now = start + ms(40 * tick);
        let p = c.plan_with_rebase(now, interval, tick - 1, interval, PACED);
        assert_eq!((p.tick, p.hr, p.planned), (tick, S_OK, Duration::ZERO));
        assert_eq!((c.start, c.first), (now, tick));
    }
}

#[test]
fn a_poll_and_a_timeout_never_rebase_the_clock() {
    let start = Instant::now();
    let mut c = Clock { start, first: 5 };
    for (elapsed, last, limit, expected) in [
        (19, 5, 1, (6, S_OK, true, ms(0))),
        (19, 5, 0, (7, TIMEOUT, true, ms(0))),
        (1, 7, 10, (8, TIMEOUT, false, ms(10))),
    ] {
        let p = c.plan_with_rebase(start + ms(elapsed), ms(10), last, ms(limit), PACED);
        assert_eq!((p.tick, p.hr, p.poll, p.planned), expected);
        assert_eq!((c.start, c.first), (start, 5));
    }
}

#[test]
fn rebase_off_keeps_the_fixed_grid() {
    let start = Instant::now();
    let interval = thirtieth();
    let mut c = Clock { start, first: 0 };
    let pacing = Pacing { rebase: false, ..PACED };
    let p = c.plan_with_rebase(start + ms(77), interval, 0, interval, pacing);
    assert_eq!((p.tick, p.hr, p.planned), (2, S_OK, Duration::ZERO));
    let p = c.plan_with_rebase(start + ms(87), interval, p.tick, interval, pacing);
    assert_eq!((p.tick, p.hr, p.planned), (3, S_OK, us(12_999)));
    assert_eq!(p.target, interval * 3);
    assert_eq!((c.start, c.first), (start, 0));
}

#[test]
fn rebasing_the_flip_does_not_shift_the_origins_clock() {
    let start = Instant::now();
    let late = start + ms(20);
    let mut t = timer(start, SIXTIETH, 0);
    let flip = &mut t.clocks[2];
    let p = flip.plan_with_rebase(late, SIXTIETH, 0, SIXTIETH, PACED);
    assert_eq!((p.tick, flip.start, flip.first), (1, late, 1));
    for kind in [ORIGIN as usize, 1] {
        let other = &mut t.clocks[kind];
        assert_eq!((other.start, other.first), (start, 0));
        let p = other.plan_with_rebase(late, SIXTIETH, 1, SIXTIETH, PACED);
        assert_eq!(other.start + p.target, start + SIXTIETH * 2);
    }
    assert_eq!(t.clocks[2].start, late);
}

#[test]
fn caps_stay_on_the_original_phase() {
    for hz in [30, 40, 60, 120, 240] {
        let interval = us((1_000_000 + hz / 2) / hz);
        for i in 0..500 {
            let p = plan(interval * i + us(300), interval, 12, 12 + u64::from(i), interval, PACED).unwrap();
            assert_eq!((p.hr, p.target, p.tick), (S_OK, interval * (i + 1), 13 + u64::from(i)));
        }
    }
}

/// The title asks for the interval it has already: the clock goes on; another one starts
/// it again, and with `CMAC_FRAME_CLOCK_KEEP=0` every request does.
#[test]
fn a_repeated_request_keeps_the_clock_and_its_controller() {
    let start = Instant::now() - Duration::from_secs(1);
    let mut clock = no_clock();
    // (An interval over the display's: no cap of another test reaches it.)
    let asked = ms(100);
    clock.timer = Some(timer(start, asked, 12));
    let pacer = Arc::new(Mutex::new(framepace::Pacer::default()));
    clock.timer.as_mut().unwrap().pacer = Some(pacer.clone());
    // What the caps of the other tests make of it, if they are set now.
    let interval = effective(asked, shown_each());
    if interval != asked {
        return;
    }
    assert_eq!(clock.ask(asked, true), asked);
    let t = clock.timer.as_ref().unwrap();
    assert!(Arc::ptr_eq(t.pacer.as_ref().unwrap(), &pacer));
    for event in t.clocks {
        assert_eq!((event.start, event.first), (start, 12));
    }
    let generation = clock.generation();
    clock.ask(asked, false);
    let t = clock.timer.as_ref().unwrap();
    assert!(t.pacer.is_none() && t.clocks[0].start > start);
    assert_ne!(clock.generation(), generation);
    let was = t.clocks[0].start;
    clock.ask(ms(200), true);
    let t = clock.timer.as_ref().unwrap();
    assert!(t.clocks[0].start >= was);
    for event in t.clocks {
        assert_eq!((event.start, event.first), (t.clocks[0].start, t.clocks[0].first));
    }
}

/// The deadline is absolute, and what blocked is measured.
#[test]
fn a_wait_ends_at_its_deadline_whatever_came_before_it() {
    let at = Instant::now();
    std::thread::sleep(ms(3));
    let (blocked, _) = wait_for_deadline(at + ms(8));
    assert!(at.elapsed() >= ms(8));
    assert!(blocked < ms(8) || at.elapsed() > ms(11), "{blocked:?}");
    let (blocked, late) = wait_for_deadline(at);
    assert!(blocked < ms(2) && late >= ms(8), "{blocked:?} {late:?}");
}

/// A cap under Mud-Vision, and the slides planned after each drawn frame by the screen's rate and VSync:
/// the game draws what it draws with generation off, and the slides never take the rate shown past the
/// screen's.
#[test]
fn a_cap_holds_the_drawn_frames_under_mud_vision() {
    use crate::gdfg::mudvision::clock::{Display, FrameTimes, plan as slides_of};
    // The title asks for the cap's own interval up to 60, for a sixtieth above it.
    let interval = |cap: u64, shown: u32| {
        let asked = if cap < 60 { us(1_000_000 / cap) } else { SIXTIETH };
        effective_for(asked, if cap > 60 { 1_000_000 / cap } else { 0 }, cap, shown)
    };
    let slides = |hz: u64, vsync: bool, interval: Duration, most: u8| {
        let times = FrameTimes { shown_n: Instant::now(), sim_step: interval, real_interval_ema: interval, motion_ready_at: None };
        slides_of(&times, &Display { refresh_hz: hz as f32, vrr: !vsync, vsync, tearing: !vsync }, most).len() as u64
    };
    // (screen, cap, slides with VSync, slides without; the menu's 3 slides at most)
    let table = [
        (60, 30, 1, 0),
        (60, 60, 0, 0),
        (60, 120, 0, 0),
        (120, 30, 3, 2),
        (120, 60, 1, 0),
        (120, 120, 0, 0),
        (144, 30, 3, 3),
        (144, 60, 1, 1),
        (144, 120, 0, 0),
        (144, 144, 0, 0),
        (240, 30, 3, 3),
        (240, 60, 3, 2),
        (240, 120, 1, 0),
        (240, 240, 0, 0),
    ];
    for (hz, cap, with, without) in table {
        // 2x, 3x and 4x.
        for made in 1..=3 {
            let drawn = interval(cap, shown_for(made, || true, 0));
            assert_eq!(drawn, interval(cap, 1), "{hz} Hz, cap {cap}, {}x", made + 1);
            for (vsync, expected) in [(true, with), (false, without)] {
                assert_eq!(slides(hz, vsync, drawn, 3), expected, "{hz} Hz, cap {cap}, vsync {vsync}");
                for most in 1..=4 {
                    let n = slides(hz, vsync, drawn, most);
                    assert!(n == 0 || cap * (1 + n) <= hz, "{hz} Hz, cap {cap}, vsync {vsync}: {n} slides");
                }
            }
        }
    }
    // Divided, a cap of 60 with 2x drew 30 on a 60 Hz screen, with nothing between them without VSync.
    assert_eq!(slides(60, false, interval(60, 2), 3), 0);
    // Every other generator is counted as before; none of ours running, Mud-Vision is not asked about.
    assert_eq!([1, 2, 3].map(|n| shown_for(n, || false, 0)), [2, 3, 4]);
    assert_eq!(shown_for(0, || panic!("asked with none of ours running"), 3), 4);
}
