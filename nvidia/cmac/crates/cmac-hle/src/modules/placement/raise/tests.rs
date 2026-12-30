//! Tests of `raise`: the rule on frames made up of the two chains, and real threads' levels.
use super::*;

/// What a frame costs, in microseconds: our wait, the tick up to the flip, the recording.
type Cost = (u64, u64, u64);

/// The title's two chains, frame after frame: the flip waits for the recording of the frame before,
/// which begins 0.9 ms behind its own flip; the tick ends 1 ms behind it.
struct Title {
    at: u64,
    done: u64,
    recorded: AtomicU64,
    rule: Rule,
}

impl Title {
    fn new() -> Self {
        Self { at: 1, done: 0, recorded: AtomicU64::new(0), rule: Rule::NEW }
    }

    /// `frames` frames on `processors` processors, each as `cost` says for (raised, frame). The changes:
    /// the frame, raised or back, why.
    fn run(&mut self, frames: u32, processors: u32, cost: impl Fn(bool, u32) -> Cost) -> Vec<(u32, bool, Why)> {
        let mut changes = Vec::new();
        for i in 0..frames {
            if let Some(c) = self.rule.asked(self.at, 0, || processors) {
                changes.push((i, c.raised, c.why));
            }
            let (wait, built, recording) = cost(self.rule.raised, i);
            let began = self.at + wait * US;
            self.rule.began(began);
            let flip = (began + built * US).max(self.done + 10 * US);
            assert_eq!(self.rule.flipped(flip, &self.recorded), None);
            self.done = flip + (900 + recording) * US;
            self.recorded.store(self.done, Relaxed);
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

#[test]
fn the_words_of_the_switches() {
    for (raw, n) in [(None, 0), (Some(""), 0), (Some("0"), 0), (Some("on"), 0), (Some("-1"), 0), (Some(" 6 "), 6)] {
        assert_eq!(how_many(raw), n, "{raw:?}");
    }
    assert_eq!((how_many(Some("ALL")), how_many(Some("999"))), (ALL, ALL));
    for (raw, level) in [(None, 1), (Some("x"), 1), (Some("0"), 1), (Some("1"), 1), (Some(" 2 "), 2), (Some("15"), 2)] {
        assert_eq!(how_high(raw), level, "{raw:?}");
    }
}

/// Nothing to do where the workers are at the level already, or run as the title asks, or sleep as it
/// has them.
#[test]
fn no_plan_where_the_raise_would_do_nothing() {
    assert_eq!(planned(6, 1, Some(0), true), Ok(Plan { most: 6, level: 1 }));
    assert_eq!(planned(ALL, 2, Some(1), true), Ok(Plan { most: ALL, level: 2 }));
    assert!(planned(6, 1, None, true).unwrap_err().contains("CMAC_THREAD_ROLES"));
    for (level, have) in [(1, 1), (1, 2), (2, 2)] {
        assert!(planned(6, level, Some(have), true).unwrap_err().contains("CMAC_JOB_PRIO"));
    }
    assert!(planned(6, 1, Some(0), false).unwrap_err().contains("CMAC_JOB_FUTEX"));
}

/// Unset, nothing is seen, and the title's levels go through as they are.
#[test]
fn off_nothing_changes() {
    assert!(std::env::var_os(SWITCH).is_none(), "run with {SWITCH} unset");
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
/// the recording the longer chain now and then.
#[test]
fn up_while_the_frame_waits_for_the_tick() {
    let mut title = Title::new();
    let changes = title.run(20_000, 16, processor_bound);
    let [(at, true, Why::Tick)] = changes[..] else { panic!("{changes:?}") };
    assert!((48..=66).contains(&at), "{at}");
    let counts = title.rule.due(1).or_else(|| title.rule.due(SAY + 1)).unwrap();
    assert_eq!((counts.frames, counts.raised, counts.changes), (19_999, 19_999 - at, 1));
    assert_eq!(counts.held, 0);
    assert!(counts.render > 2_000, "one frame of eight spoke against it: {counts:?}");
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
/// for the tick, or we wait for 0.2 to 1 ms.
#[test]
fn a_dead_band_between_up_and_back() {
    let between: [&dyn Fn(bool, u32) -> Cost; 2] =
        [&|_, i| (0, 10_000, 8_700 + uneven(i) / 2), &|_, i| (300 + uneven(i) / 4, 10_000, 5_000)];
    for between in between {
        let mut title = Title::new();
        assert_eq!(title.run(5_000, 16, between), []);
        title.run(200, 16, processor_bound);
        assert!(title.rule.raised);
        assert_eq!(title.run(5_000, 16, between), []);
        assert!(title.rule.raised);
    }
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
        assert!(changes.chunks(2).all(|c| c[0].1 && c.get(1).is_none_or(|c| !c.1 && c.2 == why)), "{changes:?}");
        // At first after 128 frames, then twice as many each time, at last 4096.
        assert!((12..=30).contains(&changes.len()), "{} changes: {changes:?}", changes.len());
        let gaps: Vec<u32> = changes.windows(2).skip(1).step_by(2).map(|w| w[1].0 - w[0].0).collect();
        assert!(gaps[0] <= 130 && gaps.is_sorted() && *gaps.last().unwrap() >= REST[1], "{gaps:?}");
        let raised: u32 = changes.chunks_exact(2).map(|c| c[1].0 - c[0].0).sum();
        assert!(raised < 400, "raised for {raised} of 40000 frames");
    }
}

/// A raise that lasted takes the longer rest back.
#[test]
fn after_a_raise_that_lasted_the_rest_is_short_again() {
    let mut title = Title::new();
    title.rule.longer = REST[1];
    title.run(100 + LASTED, 16, processor_bound);
    title.run(24, 16, card_bound);
    assert!(!title.rule.raised);
    assert!(title.rule.rest <= REST[0] && title.rule.longer == 2 * REST[0]);
}

/// Every other frame another chain, or 40 of each in turn: no raise. 300 of each in turn: one at most
/// a turn, and ever fewer.
#[test]
fn no_flapping_at_an_alternating_load() {
    let tick = |i| (0, 12_000 + uneven(i), 6_000);
    let render = (0, 9_000, 14_000);
    for each in [1, 40] {
        let mut title = Title::new();
        assert_eq!(title.run(20_000, 16, |_, i| if (i / each).is_multiple_of(2) { tick(i) } else { render }), []);
    }
    let mut title = Title::new();
    let changes = title.run(60_000, 16, |_, i| if (i / 300).is_multiple_of(2) { tick(i) } else { render });
    let (early, late) = changes.split_at(changes.partition_point(|c| c.0 < 30_000));
    assert!(early.len() <= 24 && late.len() <= 16, "{} and {}", early.len(), late.len());
}

/// Loading, or a pause: the first tick after it takes the raise back, and so does a flip in it.
#[test]
fn a_pause_takes_the_raise_back() {
    let mut title = Title::new();
    title.run(200, 16, processor_bound);
    assert!(title.rule.raised);
    title.at += 4_000 * MS;
    let changes = title.run(40, 16, processor_bound);
    assert_eq!(changes, [(0, false, Why::Pause)]);
    // Nothing of before counts: it takes its 48 frames again.
    assert!(title.run(100, 16, processor_bound).iter().all(|c| c.1));
    assert!(title.rule.raised);

    let last = title.rule.asked;
    assert_eq!(title.rule.flipped(last + APART - 1, &title.recorded), None);
    let change = title.rule.flipped(last + APART, &title.recorded).unwrap();
    assert_eq!((change.raised, change.why, title.rule.raised), (false, Why::Pause, false));
    assert_eq!(title.rule.flipped(last + 2 * APART, &title.recorded), None);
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

/// Changes are said, but not every one where there are many.
#[test]
fn a_flood_of_changes_is_not_a_flood_of_lines() {
    let mut rule = Rule::NEW;
    let said = (0..40).filter(|_| rule.turn(Why::Tick).said).count();
    assert_eq!(said, LINES as usize);
    assert_eq!(rule.due(1), None);
    rule.counts.frames = 1;
    assert_eq!(rule.due(1 + SAY).unwrap().changes, 40);
    assert!(rule.turn(Why::Tick).said);
}

/// A thread of ours that stands in for a worker, until it is dropped.
struct Stand {
    end: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Stand {
    fn new() -> Self {
        let (end, ends) = std::sync::mpsc::channel::<()>();
        let thread = std::thread::spawn(move || {
            let _ = ends.recv();
        });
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

    // Set by somebody else since the raise: left alone.
    worker.set(0);
    workers.turn(true, 1);
    worker.set(-1);
    workers.turn(false, 1);
    assert_eq!(worker.level(), -1);
}
