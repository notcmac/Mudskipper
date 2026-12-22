//! Black shade (lane rt-d5, 2026-12-19): how much of each presented picture
//! is near black, by the second, and what of ours lines up with the seconds
//! that are mostly black.
//!
//! The user's drives of 2026-12-18/19 with host ray tracing: in drive 2
//! (`MUD_VRAM_FIXED_AIM`, `MUD_HOLE_RECLAIM`, `MUD_WINDOWS_HOT_GUARD`,
//! `MUD_WINDOWS_HOT_BACK`, `MUD_RT_SLAB_PRESS_WASTE`) and drive 5
//! (`MUD_VRAM_STEADY`, `MUD_WINDOWS_HOT_BACK`) the shade went black in places
//! (no light at all in it, the lit ground beside it normal; drive 5's F4 under
//! an overpass); drives 3 and 4 without those switches had shade with light
//! in it. The case pictures' share of near-black pixels in their lower three
//! quarters, measured afterwards: drive 2 18.1 % (median 16.9), drive 3 5.2 %
//! (2.9), drive 4 2.4 % (0.5), drive 5 9.1 % (5.0; 40 % at the F4). Nothing
//! in the black box said so while it ran: the image check looks for flashes,
//! not for shade that stays black.
//!
//! The GPU crate's image check (`blackbox::image`, every thumbnail of a
//! presented frame) measures each picture with [`dark_permille`] and records
//! one event of code [`EVENT_DARK`] a second ([`DarkSeconds`]): p0 the
//! second's mean share of near-black pixels (per mille), p1 the most, p2 the
//! pictures, p3 the frame of the most. [`black_shade`] finds the seconds over
//! [`DARK_SECOND_PERMILLE`] and lines them up with the memory lane's actions
//! (the steady press, event 144; windows moved back onto the card, events 21
//! and 153) and the RT build (`rtacc_bits`).

use super::{Severity, Step, Verdict, View};
use crate::detect::image::Thumb;

/// The event's code (the RT accuracy lane's reserved codes, 160-179).
pub const EVENT_DARK: u16 = 163;

/// A pixel is near black when each of its channels is at most this (of 255).
pub const DARK_MAX: u8 = 6;

/// A second is dark when its pictures' mean share of near-black pixels is
/// at least this (per mille).
pub const DARK_SECOND_PERMILLE: u64 = 150;

/// A memory action this long (µs) or less before a dark stretch began lines
/// up with it.
pub const BEFORE_US: u64 = 10_000_000;

/// The memory lane's codes looked at: the steady policy's press
/// (`MUD_VRAM_STEADY`), a window moved back onto the card (with or without
/// its slots), one moved back with its heat (`MUD_WINDOWS_HOT_BACK`).
const PRESS: u16 = 144;
const WINDOW_BACK: u16 = 21;
const WINDOW_BACK_HEAT: u16 = 153;

/// Per mille of the near-black pixels of the picture's lower three quarters
/// (the sky left out), every other pixel of every other row. Pure.
pub fn dark_permille(t: &Thumb<'_>) -> u32 {
    let (w, h) = (t.w as usize, t.h as usize);
    if w == 0 || h == 0 || t.rgba.len() < w * h * 4 {
        return 0;
    }
    let (mut dark, mut all) = (0u32, 0u32);
    for y in (h / 4..h).step_by(2) {
        let row = &t.rgba[y * w * 4..(y + 1) * w * 4];
        for px in row.chunks_exact(8) {
            all += 1;
            if px[0] <= DARK_MAX && px[1] <= DARK_MAX && px[2] <= DARK_MAX {
                dark += 1;
            }
        }
    }
    (dark * 1000).checked_div(all).unwrap_or(0)
}

/// The pictures' shares summed by the second (the GPU crate's image check):
/// [`DarkSeconds::push`] gives the closed second's event payload.
#[derive(Clone, Copy, Debug, Default)]
pub struct DarkSeconds {
    second: u64,
    sum: u64,
    n: u64,
    most: u32,
    most_frame: u64,
}

impl DarkSeconds {
    /// One picture of frame `frame` at `us` with `permille` near black: the
    /// payload of the second before when this one began a new second
    /// (p0 mean, p1 most, p2 pictures, p3 the most's frame).
    pub fn push(&mut self, us: u64, frame: u64, permille: u32) -> Option<[u64; 4]> {
        let second = us / 1_000_000;
        let closed = (second != self.second && self.n > 0)
            .then(|| [self.sum / self.n, u64::from(self.most), self.n, self.most_frame]);
        if second != self.second {
            *self = DarkSeconds { second, ..DarkSeconds::default() };
        }
        self.sum += u64::from(permille);
        self.n += 1;
        if permille >= self.most {
            self.most = permille;
            self.most_frame = frame;
        }
        closed
    }
}

/// Dark stretches: (first event index, last event index) of consecutive dark
/// seconds (at most 2 s apart). Pure.
fn stretches(dark: &[(u64, u64)]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (i, &(us, _)) in dark.iter().enumerate() {
        match out.last_mut() {
            Some(last) if us.saturating_sub(dark[last.1].0) <= 2_000_000 => last.1 = i,
            _ => out.push((i, i)),
        }
    }
    out
}

/// One verdict when there are dark seconds: a warning naming what lines up
/// with them; an info line with the shares otherwise (where the pictures
/// were measured at all).
pub fn black_shade(view: &View<'_>) -> Vec<Verdict> {
    let seconds: Vec<_> = view.events.iter().filter(|e| e.kind == EVENT_DARK && e.p[2] > 0).collect();
    let (Some(first), Some(last)) = (seconds.first(), seconds.last()) else { return Vec::new() };
    let mean = |s: &[&&crate::schema::EventRec]| -> u64 {
        if s.is_empty() { 0 } else { s.iter().map(|e| e.p[0]).sum::<u64>() / s.len() as u64 }
    };
    let all_mean = mean(&seconds.iter().collect::<Vec<_>>());
    let press_us = view.events.iter().find(|e| e.kind == PRESS).map(|e| e.us);
    let backs: Vec<u64> = view.events.iter().filter(|e| e.kind == WINDOW_BACK || e.kind == WINDOW_BACK_HEAT).map(|e| e.us).collect();
    let dark: Vec<(u64, u64)> =
        seconds.iter().filter(|e| e.p[0] >= DARK_SECOND_PERMILLE).map(|e| (e.us, e.p[3])).collect();
    let worst = seconds.iter().max_by_key(|e| (e.p[1], std::cmp::Reverse(e.us))).copied();
    let bits = view.frames.iter().rev().map(|f| f[crate::schema::Col::RtAccBits] & (2 | 8 | 16 | 64)).find(|&b| b != 0);
    let build = bits.map_or("no host RT build named", super::rtacc::build_of);
    // Before and after the first press.
    let (before, after): (Vec<_>, Vec<_>) = seconds.iter().partition(|e| press_us.is_none_or(|p| e.us < p));
    let (dark_before, dark_after) = match press_us {
        Some(p) => (dark.iter().filter(|d| d.0 < p).count(), dark.iter().filter(|d| d.0 >= p).count()),
        None => (dark.len(), 0),
    };
    let runs = stretches(&dark);
    let lined_back = runs
        .iter()
        .filter(|&&(a, _)| {
            let at = dark[a].0;
            backs.iter().any(|&b| b <= at && at - b <= BEFORE_US)
        })
        .count();
    let longest = runs.iter().map(|&(a, b)| b - a + 1).max().unwrap_or(0);
    let pct = |permille: u64| permille as f64 / 10.0;
    if dark.is_empty() {
        let mut v = Verdict::new(Severity::Info, format!("shade: {:.1} % of the pictures near black on average", pct(all_mean)));
        v.what = format!(
            "{} seconds of pictures measured, none with {:.0} % or more of the lower three quarters near black (channels ≤ {DARK_MAX}); \
             the most in one picture {:.1} %; RT build {build}.",
            seconds.len(),
            pct(DARK_SECOND_PERMILLE),
            pct(worst.map_or(0, |w| w.p[1]))
        );
        v.cause = "the shade has light in it".into();
        v.confidence = 0.6;
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
        v.key = "rt:black_shade".into();
        return vec![v];
    }
    let mut v = Verdict::new(
        Severity::Warning,
        format!(
            "Black shade: {} s of pictures {:.0} % or more near black (longest {longest} s; worst {:.1} % at frame {})",
            dark.len(),
            pct(DARK_SECOND_PERMILLE),
            pct(worst.map_or(0, |w| w.p[1])),
            worst.map_or(0, |w| w.p[3]),
        ),
    );
    v.what = format!(
        "Pictures' lower three quarters near black (channels ≤ {DARK_MAX}): {:.1} % on average over {} s; {} dark seconds in {} \
         stretches. {} {} of the stretches began within {} s after a window was moved back onto the card ({} moves). RT build {build}.",
        pct(all_mean),
        seconds.len(),
        dark.len(),
        runs.len(),
        match press_us {
            Some(_) => format!(
                "Before the first steady press {:.1} % ({dark_before} dark s), after it {:.1} % ({dark_after} dark s).",
                pct(mean(&before)),
                pct(mean(&after))
            ),
            None => "No steady press (MUD_VRAM_STEADY off or never pressed).".to_owned(),
        },
        lined_back,
        BEFORE_US / 1_000_000,
        backs.len(),
    );
    let after_press = press_us.is_some() && dark_after * 3 >= dark.len() * 2 && mean(&after) >= 2 * mean(&before).max(1);
    let after_backs = !runs.is_empty() && lined_back * 2 >= runs.len();
    v.cause = match (after_press, after_backs) {
        (true, true) => "the dark seconds came after the steady press and right after windows were moved back onto the card: \
                         MUD_VRAM_STEADY's pressed drain or the windows' moves (MUD_WINDOWS_HOT_BACK, MUD_WINDOWS_BACK_SLOTS)"
            .into(),
        (true, false) => "the dark seconds came after the steady press (MUD_VRAM_STEADY's pressed drain lets go of idle copies, \
                          title-mapped ones among them)"
            .into(),
        (false, true) => "the dark stretches began right after windows were moved back onto the card (MUD_WINDOWS_HOT_BACK, \
                          MUD_WINDOWS_BACK_SLOTS)"
            .into(),
        (false, false) => "no memory action of ours lines up: the scene (low sun, deep shade) or the RT build's indirect light \
                           (the GI programs b58e, 3592, f22a and the irradiance cache)"
            .into(),
    };
    v.confidence = if after_press || after_backs { 0.55 } else { 0.35 };
    v.frames = (dark.first().map_or(0, |d| d.1), dark.last().map_or(0, |d| d.1));
    v.us = (dark.first().map_or(0, |d| d.0), dark.last().map_or(0, |d| d.0));
    if let Some(p) = press_us {
        let frame = view.events.iter().find(|e| e.kind == PRESS).map_or(0, |e| u64::from(e.frame));
        v.steps.push(Step { us: p, frame, text: "the steady policy pressed (MUD_VRAM_STEADY)".into() });
    }
    for &(a, b) in runs.iter().take(6) {
        v.steps.push(Step {
            us: dark[a].0,
            frame: dark[a].1,
            text: format!("{} s of black shade from here (to frame {})", b - a + 1, dark[b].1),
        });
    }
    v.steps.sort_by_key(|s| s.us);
    if after_press || press_us.is_some() {
        v.next.push("A/B: the same drive with MUD_VRAM_STEADY off (or MUD_AB=30,MUD_VRAM_STEADY standing in the shade)".into());
    }
    if !backs.is_empty() {
        v.next.push("A/B: MUD_WINDOWS_HOT_BACK off, and MUD_WINDOWS_BACK_SLOTS=0 (no window moved back with its slots)".into());
    }
    v.next.push("A/B: MUD_RT_DISTANT_MARGIN=0 (the RT build wide-tmin3-keep of drive 4) at the same place and time".into());
    v.key = "rt:black_shade".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::schema::{EventRec, FrameRec};

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        const NONE: &[FrameRec] = &[];
        View { frames: NONE, events: e, history: &[], source: Source::None, online: false }
    }

    fn second(s: u64, mean: u64) -> EventRec {
        EventRec { id: s, us: s * 1_000_000, frame: s as u32 * 60, kind: EVENT_DARK, aux: 0, text: 0, thread: 1, p: [mean, mean + 50, 60, s * 60 + 30] }
    }

    fn at(kind: u16, s: u64) -> EventRec {
        EventRec { id: 10_000 + s, us: s * 1_000_000 - 500_000, frame: s as u32 * 60, kind, aux: 0, text: 0, thread: 1, p: [0; 4] }
    }

    #[test]
    fn the_share_counts_near_black_pixels_below_the_sky() {
        let (w, h) = (8u32, 8u32);
        // Grey everywhere; the top quarter black (the sky, left out); the
        // bottom half black.
        let mut rgba = vec![120u8; (w * h * 4) as usize];
        for y in (0..2).chain(4..8) {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                rgba[i..i + 3].copy_from_slice(&[3, 5, 6]);
            }
        }
        let t = Thumb { frame: 1, us: 0, w, h, rgba: &rgba };
        // Rows 2, 4, 6 looked at: 4 and 6 black of three.
        assert_eq!(dark_permille(&t), 666);
        assert_eq!(dark_permille(&Thumb { frame: 1, us: 0, w, h, rgba: &rgba[..10] }), 0, "too short");
    }

    #[test]
    fn the_seconds_close_with_their_mean_and_most() {
        let mut d = DarkSeconds::default();
        assert_eq!(d.push(1_000_000, 10, 100), None);
        assert_eq!(d.push(1_500_000, 11, 300), None);
        assert_eq!(d.push(2_000_000, 12, 0), Some([200, 300, 2, 11]));
        assert_eq!(d.push(2_100_000, 13, 0), None);
    }

    #[test]
    fn nothing_without_the_events_and_info_without_dark_seconds() {
        assert!(black_shade(&view(&[])).is_empty());
        let e: Vec<_> = (1..20).map(|s| second(s, 40)).collect();
        let v = black_shade(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        assert!(v[0].title.contains("4.0 %"), "{}", v[0].title);
    }

    #[test]
    fn dark_seconds_after_the_press_name_the_steady_drain() {
        let mut e: Vec<_> = (1..=20).map(|s| second(s, 30)).collect();
        e.extend((21..=40).map(|s| second(s, if (25..=30).contains(&s) || (34..=36).contains(&s) { 400 } else { 60 })));
        e.push(at(PRESS, 21));
        e.sort_by_key(|e| e.us);
        let v = black_shade(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("9 s"), "{}", v[0].title);
        assert!(v[0].title.contains("longest 6 s"), "{}", v[0].title);
        assert!(v[0].cause.contains("after the steady press"), "{}", v[0].cause);
        assert!(!v[0].cause.contains("moved back"), "{}", v[0].cause);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_VRAM_STEADY off")));
    }

    #[test]
    fn dark_stretches_after_window_moves_name_the_moves() {
        let mut e: Vec<_> = (1..=40).map(|s| second(s, if (10..=12).contains(&s) || (30..=31).contains(&s) { 300 } else { 20 })).collect();
        e.push(at(WINDOW_BACK, 8));
        e.push(at(WINDOW_BACK_HEAT, 29));
        e.sort_by_key(|e| e.us);
        let v = black_shade(&view(&e));
        assert!(v[0].cause.contains("windows were moved back"), "{}", v[0].cause);
        assert!(v[0].what.contains("2 of the stretches"), "{}", v[0].what);
        assert!(v[0].what.contains("No steady press"), "{}", v[0].what);
    }

    #[test]
    fn dark_seconds_with_nothing_before_say_scene_or_build() {
        let e: Vec<_> = (1..=10).map(|s| second(s, 500)).collect();
        let v = black_shade(&view(&e));
        assert!(v[0].cause.contains("no memory action"), "{}", v[0].cause);
        assert_eq!(v[0].steps.len(), 1, "one stretch");
    }
}
