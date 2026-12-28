//! The submit path's zones in the profiler (builds that are its client,
//! `cmac_tracy::ON`; nothing otherwise): the title's queue calls and
//! present, the frame event wait, the layer's places around a submission
//! ([`enter`]), the stages of a submission one after another inside it
//! ([`submission`], [`to`]), and the waits and host calls inside those
//! ([`within`], [`host`]).
//!
//! A place entered is a zone until its guard goes; a stage is a zone from
//! its [`to`] until the next one or the end of the place it is in. A place
//! entered inside a stage is a zone inside the stage's, its own stages end
//! with it, and the stage goes on after it: zones end in the order they
//! began.
//! A reader of the trace finds the frames by "the title's present".
//!
//! Lane idle2-pacing (2026-12-23, idle-2 plan item 9): on an AMD card the same places and stages
//! are also timed without the profiler ([`places`]): self time per place, summed over the
//! submitting threads, taken at each title present; a frame of the hitch threshold or more gets
//! a "prep places:" line with its two heaviest preparing stages and the black box's
//! `prep_places` (956). `CMAC_PREP_PLACES=0` turns it off; other cards never time.

use std::cell::RefCell;
use cmac_tracy::Zone;

/// A place or stage that has a zone. The order is the black box's place numbers
/// (`mudskipper_blackbox::detect::pacing::PLACES`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Place {
    // `Host::submit`, stage by stage.
    /// Waiting for the submission lock.
    Lock,
    /// `plan_card_order`.
    Plan,
    /// `late_blocked` and the settle or wait it asks for.
    Blocked,
    /// The sweep, with the settle made for it.
    Sweep,
    /// `make_waiting`, `shadow::preparing`.
    Begin,
    /// The one write-watch asking, its rechecks and the settles they ask for.
    AskOnce,
    /// `run_deferred` of each list (with its planned fills' wait).
    Steps,
    /// `prelude` of each list.
    Preludes,
    /// `Batch::flush`.
    Flush,
    /// `ask_once_end`, `take_snapshots`, the settle for card results.
    Snapshots,
    PiecesSend,
    TextureSend,
    SmallSend,
    CardBefore,
    /// The host's `ExecuteCommandLists` of the lists, its `Signal`, the
    /// card clock's signal.
    Execute,
    /// After the send: the ranges the flight declares, until the return.
    After,
    /// A submission that is waited for: from its execute to the return.
    Sync,
    // Outside `Host::submit`.
    /// The title's `ExecuteCommandLists`, outside what is below.
    Queue,
    /// `execute_late` around its submission: joining the line of flights.
    Join,
    /// `execute_late` after the join: the settle or wait it asks for
    /// (fewer than 256 lists in the air; bottom-of-pipe writes).
    Most,
    /// `land`: landed flights' lists reset and kept.
    Land,
    /// `queue::release_held`, outside the submissions it makes.
    Release,
    /// The title's present, outside the above.
    Present,
    /// The title's queue `Signal`.
    Signal,
    /// The title's queue `Wait`.
    Wait,
    /// The frame event wait (`frame::wait`, sleeping to the tick).
    FrameWait,
}

/// A wait or host call inside a place ([`within`]).
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    /// Waiting for flights to land, or for the card.
    Landings,
    /// Waiting for the submission lock outside a submission.
    Lock,
    /// A host call of the layer's own: list resets and closes,
    /// `ExecuteCommandLists`, `UpdateTileMappings`, signals.
    Host,
}

thread_local! {
    /// The zone of the stage this thread is in.
    static STAGE: RefCell<Option<Zone>> = const { RefCell::new(None) };
}

fn of(place: Place) -> Zone {
    use cmac_tracy::location as at;
    if !cmac_tracy::connected() {
        return Zone::off();
    }
    Zone::at(match place {
        Place::Lock => at!("submit: the submission lock"),
        Place::Plan => at!("submit: plan_card_order"),
        Place::Blocked => at!("submit: late_blocked"),
        Place::Sweep => at!("submit: sweep"),
        Place::Begin => at!("submit: make_waiting"),
        Place::AskOnce => at!("submit: the write-watch asking"),
        Place::Steps => at!("submit: steps (copies, refreshes, fills)"),
        Place::Preludes => at!("submit: preludes"),
        Place::Flush => at!("submit: flushes"),
        Place::Snapshots => at!("submit: snapshots"),
        Place::PiecesSend => at!("submit: pieces_send"),
        Place::TextureSend => at!("submit: texture_send"),
        Place::SmallSend => at!("submit: small_send"),
        Place::CardBefore => at!("submit: card_before"),
        Place::Execute => at!("submit: execute and signal"),
        Place::After => at!("submit: after the send"),
        Place::Sync => at!("submit: waited-for submission"),
        Place::Queue => at!("the title's ExecuteCommandLists"),
        Place::Join => at!("execute_late: join the line"),
        Place::Most => at!("execute_late: the wait under 256 lists"),
        Place::Land => at!("land: lists reset"),
        Place::Release => at!("release_held"),
        Place::Present => at!("the title's present"),
        Place::Signal => at!("the title's queue Signal"),
        Place::Wait => at!("the title's queue Wait"),
        Place::FrameWait => at!("frame event wait"),
    })
}

/// A place's zone and the stage it interrupts, until the guard goes.
#[must_use]
pub(crate) struct Opened {
    zone: Option<Zone>,
    outer: Option<Zone>,
    /// [`places`]: the place timed before this one on the thread (`None`: not timed).
    timed: Option<Option<Place>>,
}

/// In `place` until the guard goes.
pub(crate) fn enter(place: Place) -> Opened {
    let timed = places::enter(place);
    if !cmac_tracy::ON {
        return Opened { zone: None, outer: None, timed };
    }
    let zone = of(place);
    let outer = STAGE.with(|s| s.take());
    Opened { zone: Some(zone), outer, timed }
}

/// `Host::submit` until the guard goes: its first stage is the lock.
pub(crate) fn submission() -> Opened {
    let timed = places::submission();
    if !cmac_tracy::ON {
        return Opened { zone: None, outer: None, timed };
    }
    let zone = cmac_tracy::zone!("submission");
    let outer = STAGE.with(|s| s.replace(Some(of(Place::Lock))));
    Opened { zone: Some(zone), outer, timed }
}

impl Drop for Opened {
    fn drop(&mut self) {
        if let Some(outer) = self.timed.take() {
            places::leave(outer);
        }
        if !cmac_tracy::ON {
            return;
        }
        // Its last stage, then itself, then the stage it interrupted
        // goes on: zones end in the order they began.
        // (`let _ =` drops at the same point `drop` did: tidied for the code
        // checker, 2026-12-07.)
        let _ = STAGE.with(|s| s.take());
        let _ = self.zone.take();
        let outer = self.outer.take();
        STAGE.with(|s| *s.borrow_mut() = outer);
    }
}

/// The next stage of a submission (or the next part of a place).
pub(crate) fn to(place: Place) {
    places::to(place);
    if !cmac_tracy::ON {
        return;
    }
    // (Tidied for the code checker, 2026-12-07: same behaviour.)
    let _ = STAGE.with(|s| s.take());
    let next = of(place);
    STAGE.with(|s| *s.borrow_mut() = Some(next));
}

/// A wait or host call, a zone until it goes.
pub(crate) fn within(kind: Kind) -> Zone {
    use cmac_tracy::location as at;
    if !cmac_tracy::connected() {
        return Zone::off();
    }
    Zone::at(match kind {
        Kind::Landings => at!("wait: landings or the card"),
        Kind::Lock => at!("wait: the submission lock"),
        Kind::Host => at!("host call"),
    })
}

/// `f`, a host call of the layer's own ([`Kind::Host`]).
pub(crate) fn host<R>(f: impl FnOnce() -> R) -> R {
    let _host = within(Kind::Host);
    f()
}

/// Parts of `texture_send` and `small_send`, the two dearest preparing stages, timed with
/// `CMAC_PREP_PLACES=1` alone and said behind the places (2026-12-26): which of them a processor
/// slower than the card waits for.
pub(crate) mod parts {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::time::Instant;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub(crate) enum Part {
        /// Mip handles' uploads and copies.
        Mips,
        /// The texture events' uploads and slots.
        Events,
        /// Slots that waited for their texture's copy, and those of textures let go.
        Slots,
        /// Reused slots cleared.
        Clears,
        /// The heap's cut: the writers in place waited for.
        CutWriters,
        /// The heap's cut: its gathered small writes.
        CutLand,
        /// The heap's cut: what the lists read.
        CutNames,
        /// Taken buffers' and objects' bytes, their writers waited for.
        Owned,
        /// The heap's shards emptied.
        Shards,
        /// The heap's small writes made into copies.
        Coalesce,
        /// The heap's marks of what goes up.
        Marks,
        /// The heap's writers waited for.
        Writers,
        /// The copy lists.
        Copies,
        /// The copy fence's signal.
        Signal,
        /// Tile mappings.
        Tiles,
    }

    const COUNT: usize = Part::Tiles as usize + 1;
    const NAMES: [&str; COUNT] = [
        "mip copies", "texture events", "texture slots", "clears", "cut: writers", "cut: small writes", "cut: names", "owned bytes",
        "heap: shards", "heap: small writes joined", "heap: marks", "heap: writers", "copy lists", "copy signal", "tiles",
    ];
    /// Nanoseconds a part since the last line.
    static NS: [AtomicU64; COUNT] = [const { AtomicU64::new(0) }; COUNT];

    /// `f`, its time charged to `part`. (Parts do not lie in one another.)
    pub(crate) fn timed<R>(part: Part, f: impl FnOnce() -> R) -> R {
        if !super::places::summing() {
            return f();
        }
        let from = Instant::now();
        let r = f();
        NS[part as usize].fetch_add(from.elapsed().as_nanos() as u64, Relaxed);
        r
    }

    /// The parts of `frames` frames, ms a frame, the heaviest first.
    pub(super) fn said(frames: u64) -> String {
        words(NS.each_ref().map(|n| n.swap(0, Relaxed)), frames)
    }

    fn words(ns: [u64; COUNT], frames: u64) -> String {
        let mut parts: Vec<(usize, f64)> =
            ns.iter().map(|&n| n as f64 / 1e6 / frames.max(1) as f64).enumerate().filter(|p| p.1 >= 0.005).collect();
        parts.sort_by(|a, b| b.1.total_cmp(&a.1));
        parts.iter().map(|&(i, ms)| format!("{} {ms:.2}", NAMES[i])).collect::<Vec<_>>().join(", ")
    }

    #[test]
    fn the_heaviest_part_is_said_first_and_a_light_one_not() {
        let mut ns = [0; COUNT];
        (ns[Part::Mips as usize], ns[Part::Tiles as usize], ns[Part::Owned as usize]) = (30_000_000, 20_000, 80_000_000);
        assert_eq!(words(ns, 100), "owned bytes 0.80, mip copies 0.30");
        assert_eq!(words([0; COUNT], 0), "");
    }
}

/// Lane idle2-pacing (2026-12-23, idle-2 plan item 9): the places and stages timed without the
/// profiler, on an AMD card only (`CMAC_PREP_PLACES=0` turns it off; never on another card, whose
/// submit path then costs one atomic load a place). Each thread charges the time since its last
/// change to the place it was in (self time: a place entered inside a stage stops the stage's
/// clock until it is left), summed over threads into one total a place; the title's present takes
/// the frame's totals. A frame of the hitch threshold (`CMAC_HITCH_MS`, 65 ms) or more, outside
/// the startup compile, gets a "prep places:" line (at most one a second) and the black box's
/// `prep_places` (956) with its two heaviest preparing stages (`plan_card_order` to
/// `card_before` in `Place`'s order, the sweep and the settles inside them included: wider than the
/// hitch line's `prep_ms`, which starts during `make_waiting` and leaves the settles out) and the
/// heaviest other place.
pub(crate) mod places {
    use super::Place;
    use std::cell::Cell;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
    use std::time::Instant;

    /// Places in [`Place`]'s order.
    pub(crate) const COUNT: usize = Place::FrameWait as usize + 1;
    /// The preparing stages: `plan_card_order` to `card_before`.
    const PREP: std::ops::RangeInclusive<usize> = Place::Plan as usize..=Place::CardBefore as usize;

    /// µs a place this frame, over all threads.
    static US: [AtomicU64; COUNT] = [const { AtomicU64::new(0) }; COUNT];
    /// Submissions begun this frame.
    static SUBMISSIONS: AtomicU64 = AtomicU64::new(0);
    /// The last title present, µs since [`since_start_us`]'s start (0: none yet).
    static FRAME_AT: AtomicU64 = AtomicU64::new(0);
    /// The last line, ms since the start (0: none yet).
    static SAID_AT: AtomicU64 = AtomicU64::new(0);
    /// 0 not decided yet (no host device), 1 timing, 2 not.
    static STATE: AtomicU8 = AtomicU8::new(0);

    thread_local! {
        /// The place this thread is in and since when.
        static NOW: Cell<Option<(Place, Instant)>> = const { Cell::new(None) };
    }

    /// Whether places are timed: an AMD card's host device made and the switch not off.
    pub(crate) fn on() -> bool {
        match STATE.load(Relaxed) {
            1 => true,
            2 => false,
            _ => decide(),
        }
    }

    #[cold]
    fn decide() -> bool {
        // (Only a host already made: asking would make the device from the submit path.)
        let Some(host) = crate::host::host_if_initialized() else { return false };
        let on = summing() || host.is_amd() && cmac_core::switch::on_unless_off("CMAC_PREP_PLACES");
        if STATE.compare_exchange(0, if on { 1 } else { 2 }, Relaxed, Relaxed).is_ok() && on {
            tracing::info!(
                "prep places (CMAC_PREP_PLACES): the submit path's places timed; frames of {} ms or more \
                 say their heaviest preparing stages",
                hitch_threshold_us() / 1000
            );
        }
        on
    }

    /// `CMAC_PREP_PLACES=1` (2026-12-26): timed on any card, and every place's time a frame said
    /// each [`SUM_MS`] ([`summed`]): where a processor slower than the card spends a frame.
    pub(super) fn summing() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| std::env::var("CMAC_PREP_PLACES").is_ok_and(|v| v.trim() == "1"))
    }

    /// The time between two lines of [`summed`], ms.
    const SUM_MS: u64 = 10_000;

    /// The frames since the last line of [`summed`]: µs a place, frames, submissions, and when
    /// they began (ms since the start).
    static SUM: std::sync::Mutex<([u64; COUNT], u64, u64, u64)> = std::sync::Mutex::new(([0; COUNT], 0, 0, 0));

    /// A frame's places added to the sums; what a line would say of them once [`SUM_MS`] have
    /// passed: the frames, the submissions a frame, and each place that took a hundredth of a
    /// millisecond a frame or more with its ms a frame, the heaviest first.
    fn summed(
        sum: &mut ([u64; COUNT], u64, u64, u64),
        us: &[u64; COUNT],
        submissions: u64,
        now_ms: u64,
    ) -> Option<(u64, f64, Vec<(usize, f64)>)> {
        if sum.1 == 0 {
            sum.3 = now_ms;
        }
        for (s, u) in sum.0.iter_mut().zip(us) {
            *s += u;
        }
        (sum.1, sum.2) = (sum.1 + 1, sum.2 + submissions);
        if now_ms.saturating_sub(sum.3) < SUM_MS {
            return None;
        }
        let (all, frames, sent, _) = std::mem::replace(sum, ([0; COUNT], 0, 0, 0));
        let mut places: Vec<(usize, f64)> =
            all.iter().map(|&u| u as f64 / 1000.0 / frames as f64).enumerate().filter(|p| p.1 >= 0.01).collect();
        places.sort_by(|a, b| b.1.total_cmp(&a.1));
        Some((frames, sent as f64 / frames as f64, places))
    }

    fn since_start_us(now: Instant) -> u64 {
        static START: OnceLock<Instant> = OnceLock::new();
        now.saturating_duration_since(*START.get_or_init(Instant::now)).as_micros() as u64 + 1
    }

    /// `CMAC_HITCH_MS` as the hitch line reads it (`host::hitch_threshold_us`): 65 ms unless set, 0 none.
    fn hitch_threshold_us() -> u64 {
        static THRESH: OnceLock<u64> = OnceLock::new();
        *THRESH.get_or_init(|| threshold_of(std::env::var("CMAC_HITCH_MS").ok().as_deref()))
    }

    fn threshold_of(value: Option<&str>) -> u64 {
        value.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(65).saturating_mul(1000)
    }

    /// The thread's time since its last change to the place it was in.
    fn charge(now: Instant) {
        if let Some((place, since)) = NOW.get() {
            US[place as usize].fetch_add(now.saturating_duration_since(since).as_micros() as u64, Relaxed);
        }
    }

    /// `place` entered: the place this thread was in before (`None` from [`super::enter`]'s guard:
    /// not timed).
    pub(super) fn enter(place: Place) -> Option<Option<Place>> {
        if !on() {
            return None;
        }
        let now = Instant::now();
        // (Charged before the frame's totals are taken: the presenting thread's own time up to its
        // present belongs to this frame, not the next. Review of lane idle2-pacing, 2026-12-23.)
        charge(now);
        if place == Place::Present {
            frame(now);
        }
        Some(NOW.replace(Some((place, now))).map(|(p, _)| p))
    }

    /// A submission begun: its first stage is the lock.
    pub(super) fn submission() -> Option<Option<Place>> {
        if !on() {
            return None;
        }
        SUBMISSIONS.fetch_add(1, Relaxed);
        enter(Place::Lock)
    }

    /// A place left: back to `outer`.
    pub(super) fn leave(outer: Option<Place>) {
        let now = Instant::now();
        charge(now);
        NOW.set(outer.map(|p| (p, now)));
    }

    /// The next stage of the place this thread is in (none outside a timed place).
    pub(super) fn to(place: Place) {
        if !on() {
            return;
        }
        let now = Instant::now();
        charge(now);
        if NOW.get().is_some() {
            NOW.set(Some((place, now)));
        }
    }

    /// A frame's places: preparing µs, its two heaviest stages and the heaviest other place, as
    /// (place, µs).
    #[derive(Debug, PartialEq, Eq)]
    pub(crate) struct Split {
        pub(crate) prep_us: u64,
        pub(crate) top: [(usize, u64); 2],
        pub(crate) other: (usize, u64),
    }

    pub(crate) fn split(us: &[u64; COUNT]) -> Split {
        let mut prep: Vec<(usize, u64)> = PREP.map(|i| (i, us[i])).collect();
        prep.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let other = (0..COUNT)
            .filter(|i| !PREP.contains(i))
            .map(|i| (i, us[i]))
            .fold((0, 0), |best, x| if x.1 > best.1 { x } else { best });
        Split { prep_us: PREP.map(|i| us[i]).sum(), top: [prep[0], prep[1]], other }
    }

    /// The title's present at `now`: the frame's totals taken; a hitch frame said.
    fn frame(now: Instant) {
        let at = since_start_us(now);
        let before = FRAME_AT.swap(at, Relaxed);
        let us: [u64; COUNT] = US.each_ref().map(|c| c.swap(0, Relaxed));
        let submissions = SUBMISSIONS.swap(0, Relaxed);
        // sc-barriers-08: the sweep's sub-steps this frame (nothing unless CMAC_AMD_W0_COUNTERS on AMD).
        let sweep_split = crate::amd_speed::pieces_host::sweep_split::take();
        if summing() && before != 0 && !crate::pipeline::startup_active() {
            let said = summed(&mut SUM.lock().unwrap_or_else(|e| e.into_inner()), &us, submissions, at / 1000);
            if let Some((frames, sent, places)) = said {
                let name = |i: usize| mudskipper_blackbox::detect::pacing::PLACES.get(i).copied().unwrap_or("?");
                let list: Vec<String> = places.iter().map(|&(i, ms)| format!("{} {ms:.2}", name(i))).collect();
                tracing::info!(
                    "prep places, ms a frame over {frames} frames with {sent:.1} submissions each: {} (CMAC_PREP_PLACES=1; \
                     self time, summed over the submitting threads)",
                    list.join(", ")
                );
                tracing::info!("prep parts of texture_send and small_send, ms a frame: {}", super::parts::said(frames));
            }
        }
        let thresh = hitch_threshold_us();
        let interval = at.saturating_sub(before);
        if before == 0 || thresh == 0 || interval < thresh || crate::pipeline::startup_active() {
            return;
        }
        let s = split(&us);
        let pack = mudskipper_blackbox::payload::pack_u32x2;
        if mudskipper_blackbox::running() {
            crate::blackbox::note_prep_places(
                [
                    pack(interval, s.prep_us),
                    pack(s.top[0].0 as u64, s.top[0].1),
                    pack(s.top[1].0 as u64, s.top[1].1),
                    pack(s.other.0 as u64, s.other.1),
                ],
                submissions,
            );
        }
        crate::amd_speed::pieces_host::sweep_split::note(interval, us[Place::Sweep as usize], &sweep_split);
        let ms_now = at / 1000;
        let said = SAID_AT.load(Relaxed);
        if (said != 0 && ms_now.saturating_sub(said) < 1000) || SAID_AT.compare_exchange(said, ms_now, Relaxed, Relaxed).is_err() {
            return;
        }
        let name = |i: usize| mudskipper_blackbox::detect::pacing::PLACES.get(i).copied().unwrap_or("?");
        let ms = |us: u64| us as f64 / 1000.0;
        tracing::info!(
            interval_ms = ms(interval),
            prep_ms = ms(s.prep_us),
            submissions,
            "prep places: a frame of {:.1} ms whose {submissions} submissions spent {:.1} ms preparing: {} {:.1} ms, {} {:.1} ms; \
             outside preparing the most: {} {:.1} ms (CMAC_PREP_PLACES; self time, summed over the submitting threads)",
            ms(interval),
            ms(s.prep_us),
            name(s.top[0].0),
            ms(s.top[0].1),
            name(s.top[1].0),
            ms(s.top[1].1),
            name(s.other.0),
            ms(s.other.1),
        );
        crate::amd_speed::pieces_host::sweep_split::say(interval, us[Place::Sweep as usize], &sweep_split);
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_places_are_the_black_boxs_in_order() {
            let names = mudskipper_blackbox::detect::pacing::PLACES;
            assert_eq!(COUNT, names.len());
            assert_eq!(names[Place::Lock as usize], "the submission lock");
            assert_eq!(names[Place::Steps as usize], "steps (copies, refreshes, fills)");
            assert_eq!(names[Place::Most as usize], "execute_late: the wait under 256 lists");
            assert_eq!(names[Place::Present as usize], "the title's present");
            assert_eq!(PREP, mudskipper_blackbox::detect::pacing::PREP);
        }

        #[test]
        fn a_frame_splits_into_its_heaviest_stages() {
            let mut us = [0u64; COUNT];
            us[Place::Steps as usize] = 40_200;
            us[Place::Begin as usize] = 6_100;
            us[Place::Plan as usize] = 900;
            us[Place::Most as usize] = 3_000;
            us[Place::Lock as usize] = 1_000;
            let s = split(&us);
            assert_eq!(s.prep_us, 47_200);
            assert_eq!(s.top, [(Place::Steps as usize, 40_200), (Place::Begin as usize, 6_100)]);
            assert_eq!(s.other, (Place::Most as usize, 3_000));
            // Nothing timed: the first places, 0 µs.
            let s = split(&[0; COUNT]);
            assert_eq!((s.prep_us, s.top, s.other), (0, [(1, 0), (2, 0)], (0, 0)));
        }

        #[test]
        fn ten_seconds_of_frames_are_said_once_the_heaviest_place_first() {
            let mut sum = ([0; COUNT], 0, 0, 0);
            let mut us = [0u64; COUNT];
            (us[Place::Steps as usize], us[Place::Execute as usize], us[Place::Lock as usize]) = (2_000, 3_000, 4);
            assert_eq!(summed(&mut sum, &us, 6, 500), None);
            assert_eq!(summed(&mut sum, &us, 6, 500 + SUM_MS - 1), None);
            us[Place::Steps as usize] = 8_000;
            let said = summed(&mut sum, &us, 9, 500 + SUM_MS);
            assert_eq!(said, Some((3, 7.0, vec![(Place::Steps as usize, 4.0), (Place::Execute as usize, 3.0)])));
            // The next frames begin sums of their own.
            assert_eq!(summed(&mut sum, &us, 1, 90_000), None);
            assert_eq!((sum.1, sum.3), (1, 90_000));
        }

        #[test]
        fn the_threshold_reads_as_the_hitch_lines() {
            assert_eq!(threshold_of(None), 65_000);
            assert_eq!(threshold_of(Some(" 100 ")), 100_000);
            assert_eq!(threshold_of(Some("0")), 0);
        }

        #[test]
        fn a_thread_charges_self_time_and_goes_back_to_its_stage() {
            // (Not through `on()`: the charge and the stack alone, on this test's own thread.)
            let t0 = Instant::now();
            NOW.set(Some((Place::Steps, t0)));
            let before = US[Place::Steps as usize].load(Relaxed);
            leave(Some(Place::Steps));
            assert!(US[Place::Steps as usize].load(Relaxed) >= before);
            assert_eq!(NOW.get().map(|(p, _)| p), Some(Place::Steps));
            leave(None);
            assert!(NOW.get().is_none());
        }
    }
}
