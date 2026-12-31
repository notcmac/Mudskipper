//! Tests of `raise`: the rule on frames made up of the title's chains, real threads' levels, and the
//! whole with the switch set, in processes of their own.
use super::*;

/// What a frame costs, in microseconds: our wait, the tick up to the flip, the recording.
type Cost = (u64, u64, u64);

/// The title's chains, frame after frame: the flip waits for the render thread to end the frame before,
/// which begins 0.9 ms behind its own flip, is recorded, and ends once the present before last is made;
/// the tick ends 1 ms behind the flip.
struct Title {
    at: u64,
    /// When the render thread ends its frame, and when that and the one before are presented.
    idle: u64,
    presents: [u64; 2],
    recorded: AtomicU64,
    rule: Rule,
}

impl Title {
    fn new() -> Self {
        Self { at: 1, idle: 0, presents: [0; 2], recorded: AtomicU64::new(0), rule: Rule::NEW }
    }

    /// `frames` frames on `processors` processors, each as `cost` says for (raised, frame). The changes:
    /// the frame, raised or back, why.
    fn run(&mut self, frames: u32, processors: u32, cost: impl Fn(bool, u32) -> Cost) -> Vec<(u32, bool, Why)> {
        self.run_behind(frames, processors, |raised, i| (cost(raised, i), 0))
    }

    /// And what the threads behind the recording take for the frame, translation and submission.
    fn run_behind(
        &mut self,
        frames: u32,
        processors: u32,
        cost: impl Fn(bool, u32) -> (Cost, u64),
    ) -> Vec<(u32, bool, Why)> {
        let mut changes = Vec::new();
        for i in 0..frames {
            if let Some(c) = self.rule.asked(self.at, 0, || processors) {
                changes.push((i, c.raised, c.why));
            }
            let ((wait, built, recording), behind) = cost(self.rule.raised, i);
            let began = self.at + wait * US;
            self.rule.began(began);
            let flip = (began + built * US).max(self.idle + 10 * US);
            assert_eq!(self.rule.flipped(flip, &self.recorded), None);
            let recorded = flip + (900 + recording) * US;
            self.recorded.store(recorded, Relaxed);
            self.presents = [self.presents[1], self.presents[1].max(recorded) + behind * US];
            self.idle = recorded.max(self.presents[0]);
            self.at = flip + MS;
        }
        changes
    }
}

/// Up to 2 ms more, another each frame.
fn uneven(i: u32) -> u64 {
    u64::from(i.wrapping_mul(2_654_435_761) >> 16) % 2_000
}

/// As measured with the processor at its limit on 8 cores: the raise takes 1.4 ms off the tick and
/// adds to the recording, which is the longer chain in one raised frame of eight.
fn processor_bound(raised: bool, i: u32) -> Cost {
    match raised {
        false => (0, 11_600 + uneven(i), 6_200 + uneven(i * 7 + 3)),
        true if i.is_multiple_of(8) => (0, 10_200 + uneven(i), 13_500),
        true => (0, 10_200 + uneven(i), 7_000 + uneven(i * 7 + 3)),
    }
}

/// And with the card at its limit: our wait before the tick.
fn card_bound(_: bool, i: u32) -> Cost {
    (4_000 + uneven(i), 9_500 + uneven(i * 3), 9_000)
}

/// A frame that waits for the render thread.
const RENDER_BOUND: Cost = (0, 9_000, 14_000);

#[test]
fn the_words_of_the_switches() {
    for (raw, n) in [(None, MOST), (Some(""), 0), (Some("0"), 0), (Some("on"), 0), (Some("-1"), 0), (Some(" 6 "), 6)] {
        assert_eq!(how_many(raw), n, "{raw:?}");
    }
    assert_eq!((how_many(Some("ALL")), how_many(Some("999"))), (ALL, ALL));
    for (raw, level) in [(None, 1), (Some("x"), 1), (Some("0"), 1), (Some("1"), 1), (Some(" 2 "), 2), (Some("15"), 2)] {
        assert_eq!(how_high(raw), level, "{raw:?}");
    }
    for (raw, rest) in [(None, REST[1]), (Some("x"), REST[1]), (Some("9999"), REST[1]), (Some(" 512 "), 512), (Some("0"), REST[0])] {
        assert_eq!(how_long(raw), rest, "{raw:?}");
    }
}

/// With a shorter longest rest the raises come back sooner, never sooner than the first rest.
#[test]
fn the_longest_rest_can_be_shorter() {
    let starved = |raised, i| match raised {
        false => (0, 18_000 + uneven(i), 8_000 + uneven(i * 7)),
        true => (0, 19_000 + uneven(i), 20_000 + uneven(i * 7)),
    };
    for longest in [REST[0], 512, REST[1]] {
        let mut title = Title::new();
        title.rule.longest = longest;
        let changes = title.run(40_000, 16, starved);
        let gaps: Vec<u32> = changes.windows(2).skip(1).step_by(2).map(|w| w[1].0 - w[0].0).collect();
        let most = *gaps.iter().max().unwrap();
        assert!((longest..longest + 80).contains(&most), "{longest}: {gaps:?}");
    }
}

/// Nothing to do where the workers are at the level already, or run as the title asks, or sleep as it
/// has them.
#[test]
fn no_plan_where_the_raise_would_do_nothing() {
    let planned = |level, jobs, ours| planned(6, level, |level| level, jobs, ours);
    assert_eq!(planned(1, Some(0), true), Ok(Plan { most: 6, level: 1 }));
    assert_eq!(planned(2, Some(1), true), Ok(Plan { most: 6, level: 2 }));
    assert!(planned(1, None, true).unwrap_err().contains("CMAC_THREAD_ROLES"));
    for (level, have) in [(1, 1), (1, 2), (2, 2)] {
        assert!(planned(level, Some(have), true).unwrap_err().contains("CMAC_JOB_PRIO"));
    }
    assert!(planned(1, Some(0), false).unwrap_err().contains("CMAC_JOB_FUTEX"));
}

/// The recording and render threads stay above the raised workers, but for level 2 where they have it.
#[test]
fn no_plan_where_the_recording_has_no_higher_level() {
    let refused = [(1, 1, None), (1, 2, None), (0, 1, None), (0, 2, None)];
    for (cap, asked, level) in [(2, 1, Some(1)), (2, 2, Some(2))].into_iter().chain(refused) {
        for jobs in [-2, 0] {
            let plan = planned(6, asked, |level| level.min(cap), Some(jobs), true);
            match level {
                Some(level) => assert_eq!(plan, Ok(Plan { most: 6, level }), "{cap} {asked}"),
                None => assert!(plan.unwrap_err().contains("CMAC_TITLE_PRIORITY_MAX"), "{cap} {asked}"),
            }
        }
    }
    // The cap itself, as 8 to 12 and 16 logical processors have it.
    for (logical, plans) in [(8, false), (12, false), (16, true)] {
        let cap = |asked| crate::modules::placement::title_priority(
            asked,
            crate::modules::placement::title_priority_max_value(None, logical),
        );
        assert_eq!(planned(6, 1, cap, Some(0), true).is_ok(), plans, "{logical}");
    }
}

/// `0`, nothing is seen, and the title's levels go through as they are. In a process of its own, with
/// the switch set there.
#[test]
fn off_nothing_changes() {
    const CHILD: &str = "CMAC_TEST_JOB_RAISE_OFF";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env(CHILD, "1")
            .env(SWITCH, "0")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed;"),
            "{stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    start(true);
    assert!(!on());
    worker(0);
    tick_asked();
    tick_began();
    recording(true);
    recording(false);
    flipped();
    tick_asked();
    assert_eq!(*lock(&RULE), Rule::NEW);
    assert_eq!(RECORDED.load(Relaxed), 0);
    assert!(lock(&WORKERS).all.is_empty());
    for level in [-2, 0, 2, 15] {
        assert_eq!(title_sets(std::ptr::null_mut(), level, |given| given + 100), level + 100);
    }
}

/// The frame waits for the tick: up after 48 such frames, and up it stays, though the raise makes
/// the recording the longer chain now and then; looked at again after 1024 frames, 2048 and so on.
#[test]
fn up_while_the_frame_waits_for_the_tick() {
    let mut title = Title::new();
    let changes = title.run(20_000, 16, processor_bound);
    let (at, true, Why::Tick) = changes[0] else { panic!("{changes:?}") };
    assert!((48..=66).contains(&at), "{at}");
    let step = SETTLE + PROOF as u32;
    let mut look = at;
    for (pair, again) in changes[1..].chunks(2).zip([1024, 2048, 4096, 8192]) {
        look += step + again;
        assert_eq!(pair, [(look, false, Why::Look), (look + step, true, Why::Look)]);
        look += step;
    }
    assert_eq!(changes.len(), 9);
    let counts = title.rule.due(1).or_else(|| title.rule.due(SAY + 1)).unwrap();
    assert_eq!((counts.frames, counts.raised, counts.changes), (19_999, 19_999 - at - 4 * step, 9));
    assert_eq!((counts.held, counts.rested, counts.failed), (0, 0, 0));
    assert!(counts.render > 2_000, "one frame of eight spoke against it: {counts:?}");
    assert_eq!(counts.fors + counts.between + counts.held + counts.render, counts.frames);
}

/// Our wait before the tick: never up; and back within the last 24 frames once it comes.
#[test]
fn no_raise_while_a_wait_holds_the_frames() {
    let mut title = Title::new();
    assert_eq!(title.run(5_000, 16, card_bound), []);
    assert!(!title.run(200, 16, processor_bound).is_empty() && title.rule.raised);
    let changes = title.run(1_000, 16, card_bound);
    let [(at, false, Why::Held)] = changes[..] else { panic!("{changes:?}") };
    assert!(at <= 13, "{at}");

    // A card or a cap that holds the frames elsewhere, as the present says.
    let (mut rule, recorded) = (Rule::NEW, AtomicU64::new(0));
    for i in 1..500 {
        let at = i * 14 * MS;
        assert_eq!(rule.asked(at, 3 * MS, || 16), None);
        rule.began(at);
        recorded.store(at + 4 * MS, Relaxed);
        rule.flipped(at + 12 * MS, &recorded);
    }
}

/// Between the thresholds nothing changes, whichever way it was: the render thread stands 0.3 to 2 ms
/// for the tick, or we wait for 0.2 to 1 ms. The counts say so.
#[test]
fn a_dead_band_between_up_and_back() {
    let slower = |raised| if raised { 0 } else { 1_000 };
    let between: [&dyn Fn(bool, u32) -> Cost; 2] = [
        &|raised, i| (0, 10_000 + slower(raised), 8_700 + slower(raised) + uneven(i) / 2),
        &|raised, i| (300 + uneven(i) / 4, 10_000 + slower(raised), 5_000),
    ];
    for between in between {
        let mut title = Title::new();
        assert_eq!(title.run(5_000, 16, between), []);
        let counts = title.rule.counts;
        // (The first flip has no recording before it.)
        assert_eq!((counts.fors, counts.held, counts.render), (0, 0, 1));
        assert_eq!(counts.between, counts.frames - 1);
        title.run(200, 16, processor_bound);
        assert!(title.rule.raised);
        assert!(title.run(5_000, 16, between).iter().all(|c| c.2 == Why::Look));
        assert!(title.rule.raised);
    }
}

/// Up: with 4 of the last 64 frames against it, not with 8. Back: with 12 of the last 24, not with
/// 11, nor with a quarter of all frames for however long.
#[test]
fn how_much_against_it_is_too_much() {
    // (The frame behind one of `render` waits for its recording.)
    let tick = |raised| (0, if raised { 10_500 } else { 12_000 }, 6_000);
    let render = (0, 12_000, 16_000);
    let one_in = |n: u32| move |raised, i: u32| if i % n == n - 1 { render } else { tick(raised) };
    assert_eq!(Title::new().run(2_000, 16, one_in(8)), []);
    assert!(Title::new().run(2_000, 16, one_in(16))[0].1);

    let raised = || {
        let mut title = Title::new();
        title.run(300, 16, |raised, _| tick(raised));
        assert_eq!(title.rule.trial, Trial::Proved);
        title
    };
    for (against, back) in [(11, false), (12, true)] {
        let mut title = raised();
        title.run(40, 16, |raised, i| if i < against { render } else { tick(raised) });
        assert_eq!(title.rule.raised, !back, "{against}");
    }
    assert_eq!(raised().run(500, 16, one_in(4)), []);
}

/// The raise ends its own reason: with others on the processors the recording starves (as measured on
/// 4 cores), or the card becomes the limit. Back at once, and ever longer until the next trial.
#[test]
fn a_raise_that_undoes_itself_does_not_swing() {
    let starved: &dyn Fn(bool, u32) -> Cost = &|raised, i| match raised {
        false => (0, 18_000 + uneven(i), 8_000 + uneven(i * 7)),
        true => (0, 19_000 + uneven(i), 20_000 + uneven(i * 7)),
    };
    let card_next: &dyn Fn(bool, u32) -> Cost = &|raised, i| match raised {
        false => (0, 13_000 + uneven(i) / 4, 7_000),
        true => (1_300, 11_500 + uneven(i) / 4, 7_500),
    };
    for (cost, why) in [(starved, Why::Render), (card_next, Why::Held)] {
        let mut title = Title::new();
        let changes = title.run(40_000, 16, cost);
        ever_longer(&changes, why);
        let raised: u32 = changes.chunks_exact(2).map(|c| c[1].0 - c[0].0).sum();
        assert!(raised < 400, "raised for {raised} of 40000 frames");
    }
}

/// Each raise ends for `why`; the next comes at first after 128 frames, then twice as many each time,
/// at last 4096.
fn ever_longer(changes: &[(u32, bool, Why)], why: Why) {
    assert!(changes.chunks(2).all(|c| c[0].1 && c.get(1).is_none_or(|c| !c.1 && c.2 == why)), "{changes:?}");
    assert!((12..=30).contains(&changes.len()), "{} changes: {changes:?}", changes.len());
    let gaps: Vec<u32> = changes.windows(2).skip(1).step_by(2).map(|w| w[1].0 - w[0].0).collect();
    assert!(gaps[0] <= 130 && gaps.is_sorted() && *gaps.last().unwrap() >= REST[1], "{gaps:?}");
}

/// The render thread is done early and stands, but for the present before last: the threads behind it
/// take 14 ms a frame, and 2.5 more with the workers raised, or as long. It looks as if the frame
/// waited for the tick, and more so with the raise. The frames got no shorter: given up.
#[test]
fn a_raise_that_makes_the_frames_no_shorter_is_given_up() {
    for more in [2_500, 0] {
        let behind = |raised: bool, i| {
            let tick = if raised { 9_600 } else { 11_000 };
            ((0, tick + uneven(i) / 2, 6_500), 14_000 + uneven(i * 3) / 4 + if raised { more } else { 0 })
        };
        let (mut title, mut never) = (Title::new(), Title::new());
        let changes = title.run_behind(40_000, 16, behind);
        ever_longer(&changes, Why::NoShorter);
        assert_eq!(title.rule.counts.failed as usize, changes.len() / 2);
        assert!(title.rule.counts.rested > 30_000 && title.rule.counts.raised < 1_200, "{:?}", title.rule.counts);
        assert!(title.rule.compared.is_some_and(|[without, with]| with.mean + without.mean / SHORTER >= without.mean));
        assert_eq!(never.run_behind(40_000, 8, behind), []);
        assert!(title.at < never.at + never.at / 200, "{} and {} ms", title.at / MS, never.at / MS);
    }
}

/// Most frames get shorter with the raise and every eighth much longer: 30 ms, and the mean is longer;
/// or 17, and the mean is shorter all the same, but not the lows. Both are given up.
#[test]
fn a_raise_that_makes_the_long_frames_longer_is_given_up() {
    for (most, eighth, why) in [(11_500, 29_000, Why::NoShorter), (10_500, 16_000, Why::Longer)] {
        let load = |raised: bool, i: u32| match raised {
            false => (0, 12_600 + uneven(i) / 8, 6_000),
            true if i.is_multiple_of(8) => (0, eighth, 6_000),
            true => (0, most + uneven(i) / 8, 6_000),
        };
        let mut title = Title::new();
        let changes = title.run(40_000, 16, load);
        ever_longer(&changes, why);
        assert_eq!(changes[1].0 - changes[0].0, SETTLE + PROOF as u32);
        assert!(title.rule.counts.raised < 1_200, "{:?}", title.rule.counts);
    }
}

/// A hitch of another cause (loading, a file) puts the verdict off until it is none of the last frames;
/// hitches that come again and again with the raise end it all the same.
#[test]
fn a_hitch_is_no_verdict_but_many_are() {
    let load = |hitch: &dyn Fn(bool, u32) -> bool, raised, i: u32| match hitch(raised, i) {
        true => (0, 200_000, 6_000),
        false => (0, if raised { 11_600 } else { 12_600 }, 6_000),
    };
    let mut title = Title::new();
    let changes = title.run(130, 16, |raised, i| load(&|_, i| i == 100, raised, i));
    let [(up, true, Why::Tick)] = changes[..] else { panic!("{changes:?}") };
    assert!(up + SETTLE + PROOF as u32 <= 130 && matches!(title.rule.trial, Trial::First { .. }));
    assert_eq!(title.run(60, 16, |raised, i| load(&|_, _| false, raised, i)), []);
    assert_eq!(title.rule.trial, Trial::Proved);

    let mut title = Title::new();
    let changes = title.run(40_000, 16, |raised, i| load(&|raised, i| raised && i.is_multiple_of(40), raised, i));
    ever_longer(&changes, Why::Hitches);
    assert!(changes[1].0 - changes[0].0 <= SETTLE + PROOF as u32 + UNPROVED, "{changes:?}");
    // Before the raise: none while there is one among the frames it is to be set against.
    let mut title = Title::new();
    assert_eq!(title.run(5_000, 16, |raised, i| load(&|_, i| i.is_multiple_of(40), raised, i)), []);
}

/// A scene that gets 12 % heavier and lighter again every 900 frames. A raise that takes 8 % off a
/// frame is up most of the time; one that takes nothing off passes a trial now and then, while the
/// scene gets lighter, but not the look that follows.
#[test]
fn a_moving_scene_does_not_fool_the_trial_for_long() {
    let scene = |i: u32| 940 + 120 * u64::from((i % 900).abs_diff(450)) / 450;
    let run = |with: u64| {
        let mut title = Title::new();
        title.run(60_000, 16, |raised, i| {
            let tick = scene(i) * if raised { with } else { 1_000 } / 1_000;
            (0, (12_000 + uneven(i)) * tick / 1_000, 6_000 + uneven(i * 7))
        });
        title.rule.counts
    };
    let (useful, useless, worse) = (run(920), run(1_000), run(1_080));
    assert!(useful.raised > 48_000 && useful.changes < 60, "{useful:?}");
    assert!(useless.raised < 9_000 && useless.changes < 60, "{useless:?}");
    assert!(worse.raised < 3_000 && worse.changes < 60, "{worse:?}");
}

/// Every one of the last 64 counts, and none from before a pause; not one with a hitch among them.
#[test]
fn the_times_of_the_last_frames() {
    let mut rule = Rule::NEW;
    assert_eq!(rule.last_times(), None);
    let mut at = 1;
    rule.asked(at, 0, || 16);
    let mut frames = |rule: &mut Rule, n: u64, time: &dyn Fn(u64) -> u64| {
        for i in 0..n {
            at += time(i) * MS;
            rule.asked(at, 0, || 16);
        }
    };
    frames(&mut rule, 160, &|i| if i % 8 == 3 { 28 } else { 12 });
    assert_eq!(rule.last_times(), Some(Times { mean: 14_000, long: 28_000 }));
    frames(&mut rule, 160, &|i| if i % 64 == 3 { 48 } else { 12 });
    assert_eq!(rule.last_times(), Some(Times { mean: 12_562, long: 16_500 }));
    frames(&mut rule, 160, &|i| if i % 64 == 3 { 49 } else { 12 });
    assert_eq!(rule.last_times(), None);
    frames(&mut rule, 1, &|_| 600);
    frames(&mut rule, 4, &|_| 20);
    assert_eq!((rule.seen, rule.last_times()), (4, Some(Times { mean: 20_000, long: 20_000 })));
}

/// A raise that passed a look takes the longer rest back; one that ends before that, however long it
/// was up, does not.
#[test]
fn after_a_raise_that_passed_a_look_the_rest_is_short_again() {
    for (frames, short) in [(200, false), (1_120, false), (1_200, false), (1_400, true)] {
        let mut title = Title::new();
        title.rule.longer = REST[1];
        title.run(frames, 16, processor_bound);
        assert_ne!(title.rule.trial, Trial::None);
        title.run(24, 16, card_bound);
        assert_eq!((title.rule.trial, title.rule.raised), (Trial::None, false), "{frames}");
        assert_eq!(title.rule.rest <= REST[0], short, "{frames}: {}", title.rule.rest);
        assert_eq!(title.rule.longer, if short { 2 * REST[0] } else { REST[1] });
    }
}

/// Every other frame another chain, or 40 of each in turn: no raise. 300 of each in turn: one at most
/// a turn, and ever fewer.
#[test]
fn no_flapping_at_an_alternating_load() {
    let tick = |raised, i| (0, if raised { 11_000 } else { 12_000 } + uneven(i), 6_000);
    for each in [1, 40] {
        let mut title = Title::new();
        let load = |raised, i: u32| if (i / each).is_multiple_of(2) { tick(raised, i) } else { RENDER_BOUND };
        assert_eq!(title.run(20_000, 16, load), []);
    }
    let mut title = Title::new();
    let load = |raised, i: u32| if (i / 300).is_multiple_of(2) { tick(raised, i) } else { RENDER_BOUND };
    let changes = title.run(60_000, 16, load);
    let (early, late) = changes.split_at(changes.partition_point(|c| c.0 < 30_000));
    assert!(early.len() <= 24 && late.len() <= 16, "{} and {}", early.len(), late.len());
}

/// Loading, or a pause: the first tick after it takes the raise back, in a look too, and so does a flip
/// in it. It says nothing against the next raise.
#[test]
fn a_pause_takes_the_raise_back() {
    let mut title = Title::new();
    title.run(200, 16, processor_bound);
    assert!(title.rule.raised);
    title.at += 4_000 * MS;
    let changes = title.run(40, 16, processor_bound);
    assert_eq!(changes, [(0, false, Why::Pause)]);
    assert_eq!((title.rule.rest, title.rule.longer), (0, REST[0]));
    // Nothing of before counts: it takes its 48 frames again.
    let changes = title.run(100, 16, processor_bound);
    assert!(matches!(changes[..], [(8..=26, true, Why::Tick)]), "{changes:?}");

    let last = title.rule.asked;
    assert_eq!(title.rule.flipped(last + APART - 1, &title.recorded), None);
    let change = title.rule.flipped(last + APART, &title.recorded).unwrap();
    assert_eq!((change.raised, change.why, title.rule.raised), (false, Why::Pause, false));
    assert_eq!(title.rule.flipped(last + 2 * APART, &title.recorded), None);
    assert_eq!((title.rule.rest, title.rule.longer), (0, REST[0]));

    // In a look, with the workers down: the raise ends all the same, and does not come up again by itself.
    let mut title = Title::new();
    let look = title.run(2_000, 16, processor_bound)[1].0;
    let mut title = Title::new();
    title.run(look + 1, 16, processor_bound);
    assert!(matches!(title.rule.trial, Trial::Down { .. }));
    title.at += 4_000 * MS;
    let before = title.rule.counts.changes;
    assert_eq!(title.run(40, 16, processor_bound), [(0, false, Why::Pause)]);
    assert_eq!((title.rule.trial, title.rule.counts.changes), (Trial::None, before));
}

/// A tick without a flip, and a flip whose recording is not known to be done, are no evidence for it.
#[test]
fn without_the_render_thread_there_is_no_raise() {
    let mut rule = Rule::NEW;
    let none = AtomicU64::new(0);
    for i in 1..500 {
        assert_eq!(rule.asked(i * 14 * MS, 0, || 16), None);
        rule.began(i * 14 * MS);
        if i.is_multiple_of(2) {
            rule.flipped((i * 14 + 12) * MS, &none);
        }
    }
    assert_eq!(rule.counts.render, rule.counts.frames);
}

/// More than 8 processors, looked at again while it runs.
#[test]
fn the_processors_decide_and_may_change() {
    for (processors, raised) in [(0, false), (8, false), (9, true), (16, true)] {
        let mut title = Title::new();
        title.run(500, processors, processor_bound);
        assert_eq!(title.rule.raised, raised, "{processors}");
    }
    let mut title = Title::new();
    title.run(200, 16, processor_bound);
    let changes = title.run(200, 8, processor_bound);
    assert!(matches!(changes[..], [(at, false, Why::Processors)] if at <= LOOK), "{changes:?}");
    assert_eq!((title.rule.rest, title.rule.longer), (0, REST[0]));
    let changes = title.run(200, 16, processor_bound);
    assert!(matches!(changes[..], [(at, true, Why::Tick)] if at <= LOOK), "{changes:?}");
}

#[test]
fn the_processors_of_the_masks() {
    let none = || panic!("not asked");
    assert_eq!(in_masks(Some(0xFFFF), None, none), 16);
    assert_eq!(in_masks(Some(0xFF), None, none), 8);
    // Bound to the better cores, of which the process has lost some, or all.
    assert_eq!(in_masks(Some(0xFF_FFFF), Some(0xFFFF), none), 16);
    assert_eq!(in_masks(Some(0xFF), Some(0xFFF0), none), 4);
    assert_eq!(in_masks(Some(0xFF), Some(0xFF00), none), 8);
    // Threads in several groups; and a host that would not say.
    assert_eq!(in_masks(Some(0), None, || 128), 128);
    assert_eq!(in_masks(Some(0), Some(0xFFF), none), 12);
    assert_eq!(in_masks(None, None, none), 0);
    // This process's own.
    assert!(processors() > 0);
}

/// Changes are said, but not every one where there are many, and none for a look.
#[test]
fn a_flood_of_changes_is_not_a_flood_of_lines() {
    let mut rule = Rule::NEW;
    assert!(!rule.turn(true, Why::Look).said && !rule.turn(false, Why::Look).said);
    let said = (0..38).filter(|i| rule.turn(i % 2 == 0, Why::Tick).said).count();
    assert_eq!(said, LINES as usize - 2);
    assert_eq!(rule.due(1), None);
    rule.counts.frames = 1;
    assert_eq!(rule.due(1 + SAY).unwrap().changes, 40);
    assert!(rule.turn(true, Why::Tick).said);
}

/// A thread of ours that stands in for a worker, until it is dropped.
struct Stand {
    end: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Stand {
    fn new() -> Self {
        Self::that(|| ())
    }

    /// One that has done `first` when this returns.
    fn that(first: impl FnOnce() + Send + 'static) -> Self {
        let (end, ends) = std::sync::mpsc::channel::<()>();
        let (done, is_done) = std::sync::mpsc::channel::<()>();
        let thread = std::thread::spawn(move || {
            first();
            done.send(()).unwrap();
            let _ = ends.recv();
        });
        is_done.recv().unwrap();
        Self { end: Some(end), thread: Some(thread) }
    }

    fn raw(&self) -> *mut c_void {
        self.thread.as_ref().unwrap().as_raw_handle()
    }

    fn id(&self) -> u32 {
        // SAFETY: a live thread's handle, here and below.
        unsafe { windows_sys::Win32::System::Threading::GetThreadId(self.raw()) }
    }

    fn level(&self) -> i32 {
        unsafe { windows_sys::Win32::System::Threading::GetThreadPriority(self.raw()) }
    }

    fn set(&self, level: i32) -> i32 {
        unsafe { windows_sys::Win32::System::Threading::SetThreadPriority(self.raw(), level) }
    }

    fn own(&self) -> OwnedHandle {
        unsafe { BorrowedHandle::borrow_raw(self.raw()) }.try_clone_to_owned().unwrap()
    }
}

impl Drop for Stand {
    fn drop(&mut self) {
        drop(self.end.take());
        let _ = self.thread.take().unwrap().join();
    }
}

/// Real threads go up and back to the level each had, and one that comes meanwhile goes with them.
#[test]
fn real_threads_go_up_and_back() {
    let (one, low, high, late) = (Stand::new(), Stand::new(), Stand::new(), Stand::new());
    low.set(-1);
    high.set(2);
    let mut workers = Workers::NEW;
    for (slot, thread) in [&one, &low, &high].into_iter().enumerate() {
        workers.add(slot, thread.own(), 1);
    }
    assert_eq!([one.level(), low.level(), high.level()], [0, -1, 2]);
    workers.turn(true, 1);
    workers.add(3, late.own(), 1);
    assert_eq!([one.level(), low.level(), high.level(), late.level()], [1, 1, 2, 1]);
    // Its handle is the pool's fourth still, not a fifth, and it is not raised twice.
    workers.turn(true, 1);
    workers.turn(false, 1);
    assert_eq!([one.level(), low.level(), high.level()], [0, -1, 2]);
    workers.turn(false, 1);
    assert_eq!([one.level(), low.level(), high.level(), late.level()], [0, -1, 2, 0]);
    // Another thread in a slot takes the place of the one before.
    workers.add(0, late.own(), 1);
    assert_eq!(workers.all.len(), 4);
    workers.turn(true, 1);
    assert_eq!([one.level(), late.level()], [0, 1]);
}

/// What the title asks for a raised worker holds from when it goes back; what is above the raise at once.
#[test]
fn the_titles_own_level_is_kept_for_later() {
    let (worker, other) = (Stand::new(), Stand::new());
    let mut workers = Workers::NEW;
    workers.add(0, worker.own(), 1);
    let ask = |workers: &mut Workers, of: &Stand, given| workers.asked(of.id(), given, 1, |level| of.set(level));
    // Not raised: as it is.
    assert_ne!(ask(&mut workers, &worker, -1), 0);
    assert_eq!(worker.level(), -1);
    workers.turn(true, 1);
    assert_ne!(ask(&mut workers, &worker, 0), 0);
    assert_ne!(ask(&mut workers, &other, -2), 0);
    assert_eq!((worker.level(), other.level()), (1, -2), "no worker of ours: as the title asks");
    workers.turn(false, 1);
    assert_eq!(worker.level(), 0);

    workers.turn(true, 1);
    ask(&mut workers, &worker, 2);
    assert_eq!(worker.level(), 2);
    // Asked down again while the others are up: raised with them.
    ask(&mut workers, &worker, 0);
    assert_eq!(worker.level(), 1);
    ask(&mut workers, &worker, 2);
    workers.turn(false, 1);
    assert_eq!(worker.level(), 2, "its own now, not the raise");

    // Set lower by somebody else since the raise: left alone.
    worker.set(0);
    workers.turn(true, 1);
    worker.set(-1);
    workers.turn(false, 1);
    assert_eq!(worker.level(), -1);
    assert_eq!(workers.all[0].otherwise, None);
}

/// Somebody saves a raised worker's level, sets a higher one and puts the raise back, with the end of
/// the raise in between: it goes back when it is asked after again. Not if the title has set it since.
#[test]
fn a_raise_put_back_later_does_not_stay() {
    let worker = Stand::new();
    let mut workers = Workers::NEW;
    workers.add(0, worker.own(), 1);
    workers.turn(true, 1);
    let saved = worker.level();
    worker.set(2);
    workers.turn(false, 1);
    workers.turn(false, 1);
    assert_eq!(worker.level(), 2, "not ours to take");
    worker.set(saved);
    workers.turn(false, 1);
    assert_eq!((worker.level(), workers.all[0].otherwise), (0, None));

    // The next raise comes first: it is raised, and still goes back to what it had.
    workers.turn(true, 1);
    worker.set(2);
    workers.turn(false, 1);
    workers.turn(true, 1);
    worker.set(1);
    workers.turn(false, 1);
    assert_eq!(worker.level(), 0);

    workers.turn(true, 1);
    worker.set(2);
    workers.turn(false, 1);
    workers.asked(worker.id(), 1, 1, |level| worker.set(level));
    workers.turn(false, 1);
    assert_eq!(worker.level(), 1, "the title's own");
}

/// The switch set, from [`start`] through every hook to real threads' levels: two of three workers to
/// level 1, and all of them to 2.
#[test]
fn the_switch_moves_real_threads() {
    const CHILD: &str = "CMAC_TEST_JOB_RAISE";
    let Ok(level) = std::env::var(CHILD) else {
        for (most, level) in [("2", "1"), ("all", "2")] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child
                .args(["--exact", std::thread::current().name().unwrap()])
                .env(CHILD, level)
                .env(SWITCH, most)
                .env("CMAC_CORES", "free")
                .env("CMAC_TITLE_PRIORITY_MAX", "off");
            for unset in [SWITCH_LEVEL, "CMAC_THREAD_ROLES", "CMAC_JOB_PRIO"] {
                child.env_remove(unset);
            }
            if level != "1" {
                child.env(SWITCH_LEVEL, level);
            }
            let output = child.output().unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed;"),
                "{most} to {level}: {stdout}{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        return;
    };
    let level: i32 = level.parse().unwrap();
    start(true);
    assert!(on());
    if processors() <= FEW {
        return; // (No raise on such a PC.)
    }
    let workers = [0, 1, 2].map(|slot| Stand::that(move || worker(slot)));
    let levels = || [0, 1, 2].map(|i| workers[i].level());
    let spin = |us: u64| {
        let until = now() + us * US;
        while now() < until {
            std::hint::spin_loop();
        }
    };
    // Our wait, then a tick of 2.6 ms, for all but the first 0.2 of which the render thread stands.
    let frame = |wait: u64| {
        tick_asked();
        spin(wait);
        tick_began();
        recording(true);
        spin(200);
        recording(false);
        spin(2_400);
        flipped();
    };
    let raise = |of: &str| {
        let up = [level, level, if std::env::var(SWITCH).unwrap() == "all" { level } else { 0 }];
        let frames = (0..1_000).take_while(|_| workers[1].level() == 0).inspect(|_| frame(0)).count();
        assert_eq!(levels(), up, "{of}: after {frames} frames; {:?}", *lock(&RULE));
    };
    // Each reason well before the raise's own trial is over.
    let back = |of: &str, frames: u32, wait: u64| {
        let frames = (0..frames).take_while(|_| workers[1].level() != 0).inspect(|_| frame(wait)).count();
        assert_eq!(levels(), [-1, 0, 0], "{of}: after {frames} frames; {:?}", *lock(&RULE));
        assert_eq!(lock(&RULE).counts.failed, 0, "{of}");
    };

    raise("the first");
    // The title asks for less meanwhile: later.
    assert_ne!(title_sets(workers[0].raw(), -1, |level| workers[0].set(level)), 0);
    assert_eq!(workers[0].level(), level);
    back("our wait before the tick", 20, 1_500);

    raise("after our wait");
    cmac_gpu::reflex::note_held_us(5_000);
    back("the card holds the frames", 20, 0);
    cmac_gpu::reflex::note_held_us(0);

    raise("after the card");
    std::thread::sleep(std::time::Duration::from_nanos(APART + 20 * MS));
    flipped();
    back("a flip in a pause", 0, 0);

    // And a tick behind one, while somebody has a worker higher, who puts the raise back afterwards.
    raise("after the pause");
    let higher = if level == 1 { 2 } else { 15 };
    assert_ne!(workers[1].set(higher), 0);
    std::thread::sleep(std::time::Duration::from_nanos(APART + 20 * MS));
    frame(0);
    assert_eq!(levels(), [-1, higher, 0]);
    assert_ne!(workers[1].set(level), 0);
    back("a raise put back later", LOOK + 1, 0);

    // Fewer processors, from outside.
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessAffinityMask, SetProcessAffinityMask};
    let (mut process, mut system) = (0usize, 0usize);
    // SAFETY: this process, a disposable one, and two words of ours.
    assert_ne!(unsafe { GetProcessAffinityMask(GetCurrentProcess(), &mut process, &mut system) }, 0);
    if process != 0 {
        raise("before the processors");
        let mut fewer = process;
        while fewer.count_ones() > FEW {
            fewer &= fewer - 1;
        }
        // SAFETY: as above.
        assert_ne!(unsafe { SetProcessAffinityMask(GetCurrentProcess(), fewer) }, 0);
        back("too few processors", LOOK + 1, 0);
    }
}
