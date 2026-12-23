//! Lane idle2-pacing (2026-12-23, idle-gap plan idle-2, lane 4): frame pacing on the CMAC engine.
//! - [`Play`]: whether an event fell in play: not on a loading or UI-only screen
//!   ([`flags::LOADING`]), not in our own menu ([`flags::OUR_MENU`]), not before the world's first
//!   frames ([`ui_only::Tracker::world`]), and not while the mouse camera had given way to the
//!   title's front end, a pause or a shop menu (the last `mouse_yield`, 665). The idle-host lane's
//!   `present_blocks` (921) counts only blocks in play with it: run 18-32-10's 204.6 ms load-time
//!   block (36 draws) would otherwise have made the speed verdict.
//! - `antilag_update` (`antilag_update`, 955): how long the AMD driver's Anti-Lag 2 `Update` holds
//!   the title's game tick (its sleep); the idle-2 plan expects about 0 on a card-bound run.
//! - `prep_places` (`prep_places`, 956): hitch frames with where their submissions' preparing went,
//!   the two heaviest stages (the 68.7 ms preparing at camera cuts).
//! - `present_blocks_outside_play` (921): the Present blocks [`Play`] left out of `present_blocks`.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{Col, EventKind, EventRec, FrameRec, flags, ui_only, yield_bits};

/// The GPU crate's `submitzones::Place`s in their order: [`EventKind::PrepPlaces`]' place numbers.
pub const PLACES: [&str; 26] = [
    "the submission lock",
    "plan_card_order",
    "late_blocked",
    "sweep",
    "make_waiting",
    "the write-watch asking",
    "steps (copies, refreshes, fills)",
    "preludes",
    "flushes",
    "snapshots",
    "pieces_send",
    "texture_send",
    "small_send",
    "card_before",
    "execute and signal",
    "after the send",
    "waited-for submission",
    "the title's ExecuteCommandLists",
    "execute_late: join the line",
    "execute_late: the wait under 256 lists",
    "land: lists reset",
    "release_held",
    "the title's present",
    "the title's queue Signal",
    "the title's queue Wait",
    "frame event wait",
];
/// [`PLACES`]' preparing stages: `plan_card_order` to `card_before` in [`PLACES`]' order, the sweep
/// and the settles inside them included (wider than the hitch line's `prep_ms`, which starts during
/// `make_waiting` and leaves the settles out: the two totals are not compared one to one).
pub const PREP: std::ops::RangeInclusive<usize> = 1..=13;

/// A place's name ("place n" past [`PLACES`]).
pub fn place_name(n: u64) -> String {
    PLACES.get(n as usize).map_or_else(|| format!("place {n}"), |s| (*s).to_owned())
}

/// The `mouse_yield` reasons that mean the title is not in play: its front end, a pause, a menu.
pub const NOT_PLAY_REASONS: u64 = yield_bits::FRONTEND
    | yield_bits::USER_PAUSE
    | yield_bits::MENU_PAUSE
    | yield_bits::SYS_PAUSE
    | yield_bits::NO_PLAYER
    | yield_bits::PAUSE_MENU
    | yield_bits::SHOP_MENU;

/// Whether events fell in play, read once from a view (frames and `mouse_yield` changes).
pub struct Play {
    /// (frame number, time µs, in play) of each frame record, in time order.
    frames: Vec<(u64, u64, bool)>,
    /// `mouse_yield` changes (µs, out of play), in time order.
    menus: Vec<(u64, bool)>,
}

impl Play {
    pub fn of(view: &View<'_>) -> Play {
        Play::from_parts(view.frames, view.events_of(EventKind::MouseYield))
    }

    fn from_parts<'a>(frames: &[FrameRec], yields: impl Iterator<Item = &'a EventRec>) -> Play {
        // (Frames that never reach the world's draws carry no draw counts (tests, imports): flags only.)
        let counted = frames.iter().any(|f| f.get(Col::Draws) >= ui_only::WORLD_DRAWS);
        let world = ui_only::world_frames(frames);
        let mut reached = !counted;
        let frames = frames
            .iter()
            .zip(world)
            .map(|(f, w)| {
                reached |= w;
                let shown = f.get(Col::Flags) & (flags::LOADING | flags::OUR_MENU) == 0;
                (f.frame(), f.time_us(), reached && shown)
            })
            .collect();
        let mut menus: Vec<(u64, bool)> =
            yields.map(|e| (e.us, e.p[0] == 1 && e.p[1] & NOT_PLAY_REASONS != 0)).collect();
        menus.sort_by_key(|&(us, _)| us);
        Play { frames, menus }
    }

    /// Whether `e` fell in play. Without frame records every event is (as far as frames tell).
    pub fn at(&self, e: &EventRec) -> bool {
        let n = self.menus.partition_point(|&(at, _)| at <= e.us);
        if n > 0 && self.menus[n - 1].1 {
            return false;
        }
        if self.frames.is_empty() {
            return true;
        }
        // Its frame by number, else the first frame recorded at or after its time (the frame it was in).
        // (Frames come in number order: a binary search, not a walk a block; a card-bound run can block every Present.)
        let at = self.frames.partition_point(|&(f, _, _)| f < u64::from(e.frame));
        let by_number = (at < self.frames.len() && self.frames[at].0 == u64::from(e.frame)).then_some(at);
        let i = by_number.unwrap_or_else(|| {
            let i = self.frames.partition_point(|&(_, t, _)| t < e.us);
            i.min(self.frames.len() - 1)
        });
        self.frames[i].2
    }
}

/// `antilag_update` (955): the driver's Anti-Lag 2 `Update` time a call over the run's windows.
pub fn antilag_update(view: &View<'_>) -> Vec<Verdict> {
    let play = Play::of(view);
    let windows: Vec<&EventRec> = view.events_of(EventKind::AntiLagUpdate).filter(|e| play.at(e)).collect();
    if windows.is_empty() {
        return Vec::new();
    }
    let calls: u64 = windows.iter().map(|e| e.p[0]).sum();
    let us: u64 = windows.iter().map(|e| e.p[1]).sum();
    let longest = windows.iter().map(|e| e.p[2]).max().unwrap_or(0);
    let over: u64 = windows.iter().map(|e| e.p[3]).sum();
    let a_call = us as f64 / calls.max(1) as f64;
    let sleeps = a_call >= SLEEPS_US;
    let mut v = Verdict::new(
        if sleeps { Severity::Warning } else { Severity::Info },
        format!(
            "Anti-Lag 2: the driver's update holds the game tick {:.2} ms a call ({calls} calls in play, longest {:.1} ms, \
             {over} of 1 ms or more)",
            a_call / 1000.0,
            longest as f64 / 1000.0
        ),
    );
    v.what = format!(
        "{} windows in play; {:.1} ms in the driver's update in all; {} windows with GDFG's marks among the calls.",
        windows.len(),
        us as f64 / 1000.0,
        windows.iter().filter(|e| e.aux & AUX_MARKS != 0).count()
    );
    v.cause = if sleeps {
        format!(
            "the driver sleeps the title's tick ({:.1} ms or more a call on average): on a card-bound run that lowers the \
             CPU's lead, not the card's idle; compare CMAC_ANTILAG2=0 in one standing pair",
            SLEEPS_US / 1000.0
        )
    } else {
        "the driver hardly sleeps: Anti-Lag 2 costs the frame nothing measurable".into()
    };
    v.confidence = 0.8;
    v.frames = (u64::from(windows[0].frame), u64::from(windows[windows.len() - 1].frame));
    v.us = (windows[0].us, windows[windows.len() - 1].us);
    v.events = windows.iter().map(|e| e.id).take(CITED).collect();
    v.key = "speed:antilag_update".into();
    vec![v]
}

/// `prep_places` (956): hitch frames in play by their preparing's heaviest stages.
pub fn prep_places(view: &View<'_>) -> Vec<Verdict> {
    let play = Play::of(view);
    let frames: Vec<&EventRec> = view.events_of(EventKind::PrepPlaces).filter(|e| play.at(e)).collect();
    if frames.is_empty() {
        return Vec::new();
    }
    // The stage heaviest in most of them, and its µs over them.
    let mut by_place = vec![(0u64, 0u64); PLACES.len() + 1];
    for e in &frames {
        let [place, us] = unpack_u32x2(e.p[1]);
        let slot = &mut by_place[(place as usize).min(PLACES.len())];
        slot.0 += 1;
        slot.1 += us;
    }
    let (top, &(times, top_us)) = by_place.iter().enumerate().max_by_key(|(_, (n, us))| (*n, *us)).unwrap();
    let worst = frames.iter().copied().max_by_key(|e| unpack_u32x2(e.p[0])[0]).unwrap();
    let [w_interval, w_prep] = unpack_u32x2(worst.p[0]);
    let [w1, w1_us] = unpack_u32x2(worst.p[1]);
    let [w2, w2_us] = unpack_u32x2(worst.p[2]);
    let mut v = Verdict::new(
        Severity::Warning,
        format!(
            "hitch frames' preparing: {} frames in play; the heaviest stage most often {} ({times} of them, {:.1} ms in all)",
            frames.len(),
            place_name(top as u64),
            top_us as f64 / 1000.0
        ),
    );
    let cited: Vec<String> = frames
        .iter()
        .take(CITED)
        .map(|e| {
            let [interval, prep] = unpack_u32x2(e.p[0]);
            let [a, a_us] = unpack_u32x2(e.p[1]);
            let [b, b_us] = unpack_u32x2(e.p[2]);
            let [o, o_us] = unpack_u32x2(e.p[3]);
            format!(
                "{:.1} s: {:.1} ms, preparing {:.1} ({} {:.1}, {} {:.1}; outside it {} {:.1})",
                e.us as f64 / 1e6,
                interval as f64 / 1000.0,
                prep as f64 / 1000.0,
                place_name(a),
                a_us as f64 / 1000.0,
                place_name(b),
                b_us as f64 / 1000.0,
                place_name(o),
                o_us as f64 / 1000.0
            )
        })
        .collect();
    v.what = format!(
        "Worst: a {:.1} ms frame, {:.1} ms preparing in {} submissions: {} {:.1} ms, {} {:.1} ms. First: {}",
        w_interval as f64 / 1000.0,
        w_prep as f64 / 1000.0,
        worst.aux,
        place_name(w1),
        w1_us as f64 / 1000.0,
        place_name(w2),
        w2_us as f64 / 1000.0,
        cited.join("; ")
    );
    v.cause = "the submitting threads spent the hitch preparing in the named stages (self time, summed over threads)".into();
    v.confidence = 0.6;
    v.frames = (u64::from(frames[0].frame), u64::from(worst.frame));
    v.us = (frames[0].us, worst.us);
    v.events = frames.iter().map(|e| e.id).take(CITED).collect();
    v.next.push("move the named stage's work off the submitting thread or ahead of the camera cut (hook its completion)".into());
    v.key = "speed:prep_places".into();
    vec![v]
}

/// `present_blocks_outside_play` (921): Present blocks on loading screens, menus or before the
/// world, left out of `present_blocks`.
pub fn present_blocks_outside_play(view: &View<'_>) -> Vec<Verdict> {
    let play = Play::of(view);
    let out: Vec<&EventRec> = view.events_of(EventKind::PresentBlock).filter(|e| !play.at(e)).collect();
    if out.is_empty() {
        return Vec::new();
    }
    let longest = out.iter().map(|e| e.p[0]).max().unwrap_or(0);
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "present blocks outside play: {} Present calls of 8 ms or more on loading screens, menus or before the world, \
             longest {:.1} ms (left out of present_blocks)",
            out.len(),
            longest as f64 / 1000.0
        ),
    );
    v.what = out
        .iter()
        .take(CITED)
        .map(|e| format!("{:.1} s: {:.1} ms", e.us as f64 / 1e6, e.p[0] as f64 / 1000.0))
        .collect::<Vec<_>>()
        .join("; ");
    v.cause = "loading and menu presents block while the title streams or compiles: not a speed finding".into();
    v.confidence = 0.7;
    v.frames = (u64::from(out[0].frame), u64::from(out[out.len() - 1].frame));
    v.us = (out[0].us, out[out.len() - 1].us);
    v.events = out.iter().map(|e| e.id).take(CITED).collect();
    v.key = "speed:present_blocks:outside_play".into();
    vec![v]
}

/// An update of this many µs a call on average or more: the driver sleeps the tick.
pub const SLEEPS_US: f64 = 1000.0;
/// `antilag_update`'s `aux` bits (the GPU crate's `antilag`).
pub const AUX_MODE_ON: u16 = 1;
pub const AUX_MARKS: u16 = 2;
/// `aux` from this bit up: the window's seconds.
pub const AUX_SECONDS_SHIFT: u16 = 2;
/// Events a verdict lists.
const CITED: usize = 6;

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;

    fn rec(id: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1000, frame: id as u32, kind: kind as u16, aux, text: 0, p, ..Default::default() }
    }

    fn frame(n: u64, draws: u64, flag: u64) -> FrameRec {
        let mut f = FrameRec::ZERO;
        f.set(Col::Frame, n);
        f.set(Col::TimeUs, n * 1000);
        f.set(Col::Draws, draws);
        f.set(Col::Dispatches, 2000);
        f.set(Col::Flags, flag);
        f
    }

    fn view<'a>(f: &'a [FrameRec], e: &'a [EventRec]) -> View<'a> {
        View { frames: f, events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn the_place_names_follow_the_gpu_crates_order() {
        assert_eq!(PLACES[0], "the submission lock");
        assert_eq!(PLACES[*PREP.start()], "plan_card_order");
        assert_eq!(PLACES[*PREP.end()], "card_before");
        assert_eq!(PLACES[25], "frame event wait");
        assert_eq!(place_name(99), "place 99");
    }

    #[test]
    fn play_leaves_out_loading_menus_and_the_time_before_the_world() {
        // Frames 1-40 loading (36 draws), 41-120 the world; frame 100 our menu.
        let mut f: Vec<FrameRec> = (1..=40).map(|n| frame(n, 36, flags::LOADING)).collect();
        f.extend((41..=120).map(|n| frame(n, 8000, if n == 100 { flags::OUR_MENU } else { 0 })));
        let e = [
            rec(10, EventKind::PresentBlock, 0, [204_600, 0, 3, 0]),
            rec(90, EventKind::PresentBlock, 0, [40_000, 0, 3, 0]),
            rec(100, EventKind::PresentBlock, 0, [30_000, 0, 3, 0]),
            // A pause menu from 105 (the mouse gave way for it), back at 110.
            rec(105, EventKind::MouseYield, 0, [1, yield_bits::PAUSE_MENU, 0, 0]),
            rec(107, EventKind::PresentBlock, 0, [20_000, 0, 3, 0]),
            rec(110, EventKind::MouseYield, 0, [0, 0, 0, 0]),
            rec(115, EventKind::PresentBlock, 0, [15_000, 0, 3, 0]),
        ];
        let play = Play::of(&view(&f, &e));
        let blocks: Vec<u64> = e.iter().filter(|x| x.kind == EventKind::PresentBlock as u16 && play.at(x)).map(|x| x.id).collect();
        // (Frame 41's window still averages under the world's draws: the world begins a few frames later.)
        assert_eq!(blocks, vec![90, 115]);
        // A mouse that gave way for the weapon wheel is still play.
        let wheel = [rec(1, EventKind::MouseYield, 0, [1, yield_bits::RADIAL, 0, 0]), rec(2, EventKind::PresentBlock, 0, [9000, 0, 3, 0])];
        assert!(Play::of(&view(&[], &wheel)).at(&wheel[1]));
        let v = present_blocks_outside_play(&view(&f, &e));
        assert!(v[0].title.contains("3 Present calls") && v[0].title.contains("204.6 ms"), "{}", v[0].title);
        // Without frame records every block is in play.
        assert!(present_blocks_outside_play(&view(&[], &e[..3])).is_empty());
    }

    #[test]
    fn antilag_update_says_whether_the_driver_sleeps() {
        let quiet = [rec(1, EventKind::AntiLagUpdate, AUX_MODE_ON | (5 << AUX_SECONDS_SHIFT), [240, 4_800, 90, 0])];
        let v = antilag_update(&view(&[], &quiet));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("0.02 ms a call (240 calls"), "{}", v[0].title);
        let sleeping = [
            rec(1, EventKind::AntiLagUpdate, AUX_MODE_ON | AUX_MARKS, [240, 480_000, 6_000, 200]),
            rec(2, EventKind::AntiLagUpdate, AUX_MODE_ON, [240, 240_000, 4_000, 100]),
        ];
        let v = antilag_update(&view(&[], &sleeping));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("1.50 ms a call (480 calls in play, longest 6.0 ms, 300 of 1 ms"), "{}", v[0].title);
        assert!(v[0].what.contains("1 windows with GDFG's marks"), "{}", v[0].what);
        assert!(antilag_update(&view(&[], &[])).is_empty());
    }

    #[test]
    fn prep_places_name_the_heaviest_stage() {
        let e = [
            rec(1, EventKind::PrepPlaces, 12, [pack_u32x2(68_700, 52_100), pack_u32x2(6, 40_200), pack_u32x2(4, 6_100), pack_u32x2(19, 3_000)]),
            rec(2, EventKind::PrepPlaces, 9, [pack_u32x2(70_000, 30_000), pack_u32x2(6, 20_000), pack_u32x2(8, 5_000), pack_u32x2(0, 1_000)]),
        ];
        let v = prep_places(&view(&[], &e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("most often steps (copies, refreshes, fills) (2 of them, 60.2 ms in all)"), "{}", v[0].title);
        assert!(v[0].what.starts_with("Worst: a 70.0 ms frame, 30.0 ms preparing in 9 submissions"), "{}", v[0].what);
        assert!(v[0].what.contains("outside it execute_late: the wait under 256 lists 3.0"), "{}", v[0].what);
        assert!(prep_places(&view(&[], &[])).is_empty());
    }
}
