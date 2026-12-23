//! The place of an unlocked achievement's pop-up over the frame (2026-12-22): the bottom right,
//! which no other panel has (`mudskipper_menu::hud`: "kept for a later panel"). Where F3's card
//! stands there it goes above it, and beside it where the card leaves no room above; it follows
//! the card as that grows, on the card's own spring ([`eased`]). It gives way to the F1 menu.
//!
//! What it shows is painted by its owner, `cmac_hle::settings`' painter, on a thread of its own:
//! at a present the painter only hands a finished picture over. It is drawn by the blend pass
//! every painted panel uses, which is made with the swap chain ([`super::warm`]): nothing is
//! compiled or made in play for it.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::spring::Spring;

use super::{Content, Painter, Place, SLOTS};

/// A new picture waits, or one is still wanted: the painter is asked at every present.
static MOVES: AtomicBool = AtomicBool::new(false);
/// The painter is being asked again while a picture it gave before is still shown.
static AGAIN: AtomicBool = AtomicBool::new(false);

/// Shows, from the next present on, the picture `painter` gives for the output. It is asked at
/// each present until it gives one, and after that while [`moves`] says so.
pub fn show(painter: Painter) {
    MOVES.store(false, Ordering::Relaxed);
    *STOOD.lock().unwrap_or_else(|e| e.into_inner()) = None;
    super::put_content(Place::Achievement, Content::Painted(painter));
}

/// Shows nothing there from the next present on.
pub fn hide() {
    super::take_away(Place::Achievement);
    MOVES.store(false, Ordering::Relaxed);
}

/// Says whether the painter has another picture to give.
pub fn moves(moving: bool) {
    MOVES.store(moving, Ordering::Relaxed);
}

/// For the painter, while it is asked: whether the picture it gave before is still shown (it may
/// then give none to keep it) or not (nothing shows until it gives one).
pub fn asked_again() -> bool {
    AGAIN.load(Ordering::Relaxed)
}

/// Whether the F1 menu shows: the pop-up is not drawn while it does.
pub fn menu_shows() -> bool {
    SLOTS[Place::Middle as usize].shown.load(Ordering::Acquire)
}

/// Whether the world is up: the title's start and its pipelines' preparation are over. It says
/// nothing of a load later in the run.
pub fn world_shown() -> bool {
    !crate::pipeline::before_world()
}

pub(super) fn moving() -> bool {
    MOVES.load(Ordering::Relaxed)
}

pub(super) fn asking(again: bool) {
    AGAIN.store(again, Ordering::Relaxed);
}

/// A box in the output's pixels: left, top, width, height.
pub(super) type Box4 = (u32, u32, u32, u32);

/// Where a picture `(w, h)` goes in an output `(width, height)`, `inset` from its edges, with
/// what other panels take of it (`taken`: F3's card, F5's specs): the bottom right; above what is
/// there; left of it, where there is no room above.
pub(super) fn at((w, h): (u32, u32), (width, height): (u32, u32), inset: u32, taken: &[Box4]) -> (u32, u32) {
    let corner = (width.saturating_sub(w + inset), height.saturating_sub(h + inset));
    // (Half the inset between them at least: a card that ends just above is not in the way.)
    let near = inset / 2;
    let meets = |at: (u32, u32)| {
        taken.iter().copied().find(|t| at.0 < t.0 + t.2 + near && t.0 < at.0 + w + near && at.1 < t.1 + t.3 + near && t.1 < at.1 + h + near)
    };
    let mut free = Some(corner);
    // Up past each that is in the way, as long as there is room.
    for _ in 0..=taken.len() {
        match free.and_then(meets) {
            Some(t) => free = t.1.checked_sub(h + inset).filter(|y| *y >= near).map(|y| (corner.0, y)),
            None => break,
        }
    }
    let beside = || meets(corner).and_then(|t| t.0.checked_sub(w + inset)).map(|x| (x, corner.1)).filter(|at| meets(*at).is_none());
    free.filter(|at| meets(*at).is_none()).or_else(beside).unwrap_or(corner)
}

/// The light around the pop-up within its picture, in pixels of a 1920x1080 output (`cmac_hle`'s
/// `TOAST_PAD`).
const LIGHT: f32 = 14.0;

/// [`at`] for the pop-up's picture: the pop-up itself is what stands `inset` from the edges and
/// from F3's card, in line with it; only its light goes past that.
pub(super) fn placed((w, h): (u32, u32), output: (u32, u32), inset: u32, taken: &[Box4]) -> (u32, u32) {
    let light = (LIGHT * (output.0 as f32 / 1920.0).min(output.1 as f32 / 1080.0)).round() as u32;
    let light = light.min(inset);
    let own = at((w.saturating_sub(2 * light), h.saturating_sub(2 * light)), output, inset, taken);
    (own.0.saturating_sub(light), own.1.saturating_sub(light))
}

/// Where the pop-up stood at the last present: the output, when that was, and its way.
struct Stood {
    output: (u32, u32),
    seen: Instant,
    at: [Spring; 2],
}

static STOOD: Mutex<Option<Stood>> = Mutex::new(None);

/// The way from where it stood to `to` ([`at`]), at `now`: F3's card opened, grown or put away
/// under it moves it, it does not jump.
pub(super) fn eased(to: (u32, u32), output: (u32, u32), now: Instant) -> (u32, u32) {
    /// The panels' own from place to place (`super::glide`).
    const GROW: super::spring::Kind = (420.0, 0.92);
    let mut held = STOOD.lock().unwrap_or_else(|e| e.into_inner());
    let goal = [to.0 as f32, to.1 as f32];
    let known = held.as_mut().filter(|s| super::panels::motion() && s.output == output && now.saturating_duration_since(s.seen) < Duration::from_millis(250));
    let Some(s) = known else {
        *held = Some(Stood { output, seen: now, at: goal.map(|v| Spring::at(v, GROW, 0.4, now)) });
        return to;
    };
    s.seen = now;
    for (spring, goal) in s.at.iter_mut().zip(goal) {
        spring.aim(goal, now);
    }
    let [x, y] = s.at.map(|s| s.value(now).round().max(0.0) as u32);
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: (u32, u32) = (1920, 1080);
    const SIZE: (u32, u32) = (520, 136);

    fn apart(at: (u32, u32), t: Box4) -> bool {
        at.0 + SIZE.0 <= t.0 || t.0 + t.2 <= at.0 || at.1 + SIZE.1 <= t.1 || t.1 + t.3 <= at.1
    }

    #[test]
    fn it_sits_at_the_bottom_right_inside_the_output() {
        assert_eq!(at((480, 108), OUTPUT, 17, &[]), (1423, 955));
        assert_eq!(at((900, 700), (800, 600), 9, &[]), (0, 0), "too large for it: at its corner");
        // F3's card in another corner, or in the top right down to well above it: not in the way.
        for card in [(17, 17, 320, 640), (17, 420, 320, 640), (800, 17, 320, 640), (1583, 17, 320, 640)] {
            assert_eq!(at(SIZE, OUTPUT, 17, &[card]), (1383, 927), "{card:?}");
        }
    }

    /// With F3's card at the bottom right, at each of its sizes: above it, and beside it where it
    /// is too high for that. Never over it, never outside the output.
    #[test]
    fn it_never_stands_on_f3s_card() {
        for (w, h) in [(236, 44), (300, 190), (340, 640), (340, 920), (700, 1046), (1500, 1040)] {
            let card = (1920 - 17 - w, 1080 - 17 - h, w, h);
            let p = at(SIZE, OUTPUT, 17, &[card]);
            assert!(p.0 + SIZE.0 <= 1920 && p.1 + SIZE.1 <= 1080);
            if w < 1300 {
                assert!(apart(p, card), "{card:?}: {p:?}");
            }
            assert_eq!(p.1 < card.1, h < 920, "above it where there is room: {card:?} {p:?}");
        }
        // The card at the bottom and F5's specs at the top: between them, or beside the card.
        let (card, specs) = ((1563, 423, 340, 640), (1500, 17, 403, 300));
        let p = at(SIZE, OUTPUT, 17, &[card, specs]);
        assert!(apart(p, card) && apart(p, specs), "{p:?}");
    }

    /// Its right edge is the card's, and there is as much between them as beside them.
    #[test]
    fn it_is_in_line_with_f3s_card() {
        for output in [(1280u32, 720u32), (1920, 1080), (2560, 1440), (3440, 1440), (3840, 2160)] {
            let k = (output.0 as f32 / 1920.0).min(output.1 as f32 / 1080.0);
            let (size, light) = (((520.0 * k) as u32, (136.0 * k) as u32), (14.0 * k).round() as u32);
            let inset = (14 * output.1).div_ceil(941);
            let card = (output.0 - inset - 300, output.1 - inset - 200, 300, 200);
            let p = placed(size, output, inset, &[card]);
            assert_eq!(p.0 + size.0 - light, card.0 + card.2, "{output:?}");
            assert_eq!(p.1 + size.1 - light + inset, card.1, "{output:?}");
            let alone = placed(size, output, inset, &[]);
            assert_eq!(alone.1 + size.1 - light + inset, output.1, "{output:?}");
            assert!(alone.0 + size.0 <= output.0 && alone.1 + size.1 <= output.1);
        }
    }

    #[test]
    fn it_moves_aside_and_does_not_jump() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        *STOOD.lock().unwrap() = None;
        assert_eq!(eased((1383, 927), OUTPUT, t0), (1383, 927), "there at once the first time");
        // The card opens under it.
        let mut last = 927;
        for i in 1..=60 {
            let y = eased((1383, 270), OUTPUT, ms(i * 16)).1;
            assert!(y <= last + 1 && last - y < 120, "{i}: {last} then {y}");
            last = y;
        }
        assert_eq!(last, 270);
        // Not seen for a while, or on another output: no way from the old place.
        assert_eq!(eased((1383, 927), OUTPUT, ms(3000)), (1383, 927));
        assert_eq!(eased((2003, 1287), (2560, 1440), ms(3010)), (2003, 1287));
        *STOOD.lock().unwrap() = None;
    }

    /// It beside F3's card, each where it stands in play, as pictures (`popup-beside-f3-<card>.bmp`)
    /// where `CMAC_PANEL_PICTURES` says. The pop-up is painted by the engine's other half: its
    /// picture is read from there too, as `the_pop_up_in_pictures` of `cmac-hle` writes it
    /// (`popup.px`: its size, then its pixels).
    #[test]
    fn it_beside_f3s_card_in_pictures() {
        let Some(dir) = std::env::var_os("CMAC_PANEL_PICTURES").map(std::path::PathBuf::from) else { return };
        let Ok(raw) = std::fs::read(dir.join("popup.px")) else { return };
        let number = |at: usize| u32::from_le_bytes([raw[at], raw[at + 1], raw[at + 2], raw[at + 3]]);
        let (size, px) = ((number(0), number(4)), raw[8..].chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect::<Vec<_>>());
        let inset = (14 * OUTPUT.1).div_ceil(941);
        let samples = super::super::card::tests::samples();
        let card = |name: &str, right: bool, low: bool, times: usize| {
            let sample = &samples.iter().find(|s| s.0 == name).expect("a sample").1;
            let (w, h, card) = super::super::card::paint(sample, OUTPUT.1);
            let at_card = (if right { OUTPUT.0 - inset - w } else { inset }, if low { OUTPUT.1 - inset - h } else { inset });
            let taken = (at_card.0, at_card.1, w, h);
            let p = placed(size, OUTPUT, inset, &[taken]);
            assert!(p.0 + size.0 <= taken.0 || taken.0 + taken.2 <= p.0 || p.1 + size.1 <= taken.1 || taken.1 + taken.3 <= p.1, "{name}: {p:?} over {taken:?}");
            let mut out: Vec<[u8; 4]> = (0..OUTPUT.0 * OUTPUT.1)
                .map(|i| {
                    let (x, y) = (i % OUTPUT.0, i / OUTPUT.0);
                    let stripe = if (x + 2 * y) / 64 % 2 == 0 { 14 } else { 0 };
                    [(60 + stripe + x * 50 / OUTPUT.0) as u8, (96 + stripe + y * 40 / OUTPUT.1) as u8, (150 + stripe - y * 60 / OUTPUT.1) as u8, 255]
                })
                .collect();
            for ((w, h), at, px) in [((w, h), at_card, &card), (size, p, &px)] {
                for y in 0..h {
                    for x in 0..w {
                        let s = px[(y * w + x) as usize];
                        let d = &mut out[((y + at.1) * OUTPUT.0 + x + at.0) as usize];
                        for i in 0..3 {
                            d[i] = ((u32::from(s[i]) * u32::from(s[3]) + u32::from(d[i]) * (255 - u32::from(s[3]))) / 255) as u8;
                        }
                    }
                }
            }
            super::super::mud::tests::write_over_stripes(&dir.join(format!("popup-beside-f3-{times}-{name}.bmp")), &[(OUTPUT.0, OUTPUT.1, out)]);
        };
        card("fg-on", true, false, 1);
        card("fg-on", true, true, 2);
        card("large", true, true, 3);
        card("counter", true, true, 4);
    }

    /// Its place is its own: showing and hiding it touches no other panel's.
    #[test]
    fn it_has_a_place_of_its_own() {
        assert_eq!(super::super::PLACES[Place::Achievement as usize], Place::Achievement);
        assert!(super::super::PLACES.iter().enumerate().all(|(i, p)| *p as usize == i));
    }
}