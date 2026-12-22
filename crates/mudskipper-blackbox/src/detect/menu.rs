//! Lane m-report (2026-12-22): our own menu's frames apart, and which frames
//! are the game's for the detectors whose events cover several frames.
//!
//! Why: 86 of drive 26's 96 card spikes (and 22 of drive 38's 24) came while
//! our F1 menu was open, and the report counted them as the drive's; the
//! frames carry [`flags::OUR_MENU`] (lane rw-lows-card) and the menu's
//! openings and closings are event 520 `our_menu`. The report leaves those
//! frames out of the rates, lows, hitches and verdicts; `our_menu` (detector
//! 410) lists them.
//!
//! [`GameFrames`]: whether the frames an event covers were the game's (not
//! loading, not UI only, not our menu), so a detector summing per-event
//! numbers by an A/B side (`ask_one`, event 440) does not mix loading screens
//! into a side (finding A6-1: drive 26's off side was mostly loading and the
//! verdict warned the wrong way).

use super::{Severity, Verdict, View};
use crate::schema::{Col, EventKind, flags};

/// Our menu's frames, its openings and the hitches among its frames, as one
/// Info verdict (none without menu frames or events).
pub fn our_menu(view: &View<'_>) -> Vec<Verdict> {
    let mask = crate::report::menu_mask(view.frames);
    let frames: Vec<usize> = (0..view.frames.len()).filter(|&i| mask[i]).collect();
    let opened = view.events_of(EventKind::OurMenu).filter(|e| e.p[0] == 1).count();
    let held_us: u64 = view.events_of(EventKind::OurMenu).filter(|e| e.p[0] == 0).map(|e| e.p[1]).sum();
    if frames.is_empty() && opened == 0 {
        return Vec::new();
    }
    let seconds = frames.iter().map(|&i| view.frames[i].get(Col::FrameUs)).sum::<u64>() as f64 / 1e6;
    let hitches = super::hitch::menu_hitches(view.frames).len();
    let spikes = super::card_spikes::find(view.frames)
        .into_iter()
        .filter(|&i| view.frames[i].get(Col::Flags) & flags::OUR_MENU != 0)
        .count();
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "menu open: {} frames, {seconds:.1} s, {hitches} hitches, {spikes} card spikes (left out of the rates, lows, hitches and verdicts)",
            frames.len()
        ),
    );
    v.what = format!(
        "our menu (F1 / F11) opened {opened} times{}; its frames carry the our_menu flag and are counted apart from the game's",
        if held_us > 0 { format!(", open {:.1} s by its closings", held_us as f64 / 1e6) } else { String::new() }
    );
    v.cause = "our own menu over the game: its pictures sent up and the title's input held, not the game's frames".into();
    v.confidence = 0.9;
    if let (Some(&a), Some(&b)) = (frames.first(), frames.last()) {
        let (a, b) = (&view.frames[a], &view.frames[b]);
        v.frames = (a.frame(), b.frame());
        v.us = (a.time_us(), b.time_us());
    }
    if hitches > 0 {
        v.next.push("drives: keep the F1 menu shut while driving; MUD_MENU_PARTIAL=1 for its pictures".into());
    }
    v.key = "measure:our_menu".into();
    vec![v]
}

/// The frames by number with whether each is a game frame
/// ([`crate::report::counted_mask`]).
pub struct GameFrames {
    by_number: Vec<(u64, bool)>,
}

impl GameFrames {
    pub fn of(view: &View<'_>) -> GameFrames {
        let mask = crate::report::counted_mask(view.frames);
        let mut by_number: Vec<(u64, bool)> = view.frames.iter().zip(mask).map(|(f, c)| (f.frame(), c)).collect();
        by_number.sort_unstable_by_key(|x| x.0);
        GameFrames { by_number }
    }

    /// The share of game frames among the recorded frames numbered `last -
    /// n + 1 ..= last`; `None` when none of them is recorded (tests, events
    /// without frames).
    pub fn share(&self, last: u64, n: u64) -> Option<f64> {
        let first = last.saturating_sub(n.saturating_sub(1));
        let from = self.by_number.partition_point(|x| x.0 < first);
        let to = self.by_number.partition_point(|x| x.0 <= last);
        let seen = &self.by_number[from..to];
        (!seen.is_empty()).then(|| seen.iter().filter(|x| x.1).count() as f64 / seen.len() as f64)
    }

    /// Whether the frames are the game's: [`GAME_SHARE`] or more of the
    /// recorded ones, or none recorded.
    pub fn game(&self, last: u64, n: u64) -> bool {
        self.share(last, n).is_none_or(|s| s >= GAME_SHARE)
    }
}

/// The share of game frames from which an event's frames count as the game's.
pub const GAME_SHARE: f64 = 0.9;

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::schema::{EventRec, FrameRec};

    fn frame(n: u64, ms: u64, flag: u64) -> FrameRec {
        let mut f = FrameRec::ZERO;
        f.set(Col::Frame, n);
        f.set(Col::TimeUs, n * 16_000);
        f.set(Col::FrameUs, ms * 1000);
        f.set(Col::Flags, flag);
        f
    }

    fn view<'a>(frames: &'a [FrameRec], events: &'a [EventRec]) -> View<'a> {
        View { frames, events, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn the_menu_frames_are_listed_with_their_hitches() {
        let mut v: Vec<FrameRec> = (0..600).map(|n| frame(n, 16, 0)).collect();
        for (k, f) in v[300..360].iter_mut().enumerate() {
            *f = frame(300 + k as u64, if k % 20 == 5 { 90 } else { 16 }, flags::OUR_MENU);
        }
        let e = [
            EventRec { id: 1, us: 300 * 16_000, frame: 300, kind: EventKind::OurMenu as u16, p: [1, 0, 0, 0], ..Default::default() },
            EventRec { id: 2, us: 360 * 16_000, frame: 360, kind: EventKind::OurMenu as u16, p: [0, 1_000_000, 0, 0], ..Default::default() },
        ];
        let out = our_menu(&view(&v, &e));
        assert_eq!(out.len(), 1);
        assert!(out[0].title.starts_with("menu open: 60 frames, 1.2 s, 3 hitches"), "{}", out[0].title);
        assert!(out[0].what.contains("opened 1 times, open 1.0 s"), "{}", out[0].what);
        assert_eq!(out[0].frames, (300, 359));
        // The game's hitches and the report leave them out.
        assert!(super::super::hitch::find(&v).is_empty());
        let plain: Vec<FrameRec> = (0..100).map(|n| frame(n, 16, 0)).collect();
        assert!(our_menu(&view(&plain, &[])).is_empty());
    }

    #[test]
    fn game_frames_by_number() {
        let mut v: Vec<FrameRec> = (0..100).map(|n| frame(n, 16, 0)).collect();
        for f in &mut v[50..60] {
            f.set(Col::Flags, flags::LOADING);
        }
        let g = GameFrames::of(&view(&v, &[]));
        assert!(g.game(40, 10));
        assert!(!g.game(59, 10));
        assert_eq!(g.share(54, 10), Some(0.5));
        assert!(g.game(1000, 10), "frames not recorded count");
    }
}
