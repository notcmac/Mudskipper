//! Streamed textures as sharp as their distance asks (2026-12-26, a player's
//! report from an RTX 4070 Ti: roads, clothes, cars and people "like a PS2"
//! while driving fast).
//!
//! The title holds textures back twice for a console's disk and memory:
//!
//! - **At speed.** From 28 m/s (about 100 km/h) in a road vehicle no texture
//!   becomes finer than it is: the ground's and those of things under 7 m stay
//!   at their coarsest, the rest one or two levels short, until the player
//!   slows down. So whatever comes into view on a fast drive is coarse.
//!   `CMAC_TEXTURES_AT_SPEED`: `full` (unset) asks for the distance's own level,
//!   past twice that speed for at most the one below the finest (a quarter of
//!   the finest's bytes: what must be read grows with the speed); `less` for
//!   at most that one at every such speed; `0` leaves the title's rule. While the
//!   title's streaming pool refuses loads its own rule holds all the same, or
//!   the room would be taken from cars and people that are not there yet.
//! - **Under an upscaler.** Which levels are loaded goes by the picture as it
//!   is drawn, while the samplers read finer levels for the size it is shown
//!   at; those are not there then. `CMAC_TEXTURES_FOR_SCREEN=1` has them loaded
//!   for the screen, at most one level finer (off: it takes card memory).
//!
//! Holding back while the pool refuses loads is ours. The hooks are `apps/cmac`
//! `hooks.rs` `textures_at_speed` and `textures_for_screen`.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::*};

/// What `CMAC_TEXTURES_AT_SPEED` asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AtSpeed {
    Full,
    Less,
    Title,
}

fn at_speed_of(word: Option<&str>) -> AtSpeed {
    match word {
        Some("0" | "off") => AtSpeed::Title,
        Some("less") => AtSpeed::Less,
        _ => AtSpeed::Full,
    }
}

static AT_SPEED: LazyLock<AtSpeed> = LazyLock::new(|| at_speed_of(cmac_core::switch::word("CMAC_TEXTURES_AT_SPEED", &["full", "less", "0", "off"])));

/// Whether the title's rule for speed is to be replaced at all.
pub fn at_speed_wanted() -> bool {
    *AT_SPEED != AtSpeed::Title
}

/// Whether textures are to be loaded for the screen's size.
pub fn for_screen_wanted() -> bool {
    static ON: LazyLock<bool> = LazyLock::new(|| cmac_core::switch::on("CMAC_TEXTURES_FOR_SCREEN"));
    *ON
}

/// The band below the finest (0 the coarsest, 3 the finest).
const BELOW_FINEST: u8 = 2;
/// Frames after a refused load in which the title's rule holds.
const REFUSED_FRAMES: u32 = 90;

/// The band of a texture asked for finer (`new`) at `speed`, `least` or more;
/// `title`: what the title's rule gives; `refusing`: its pool refuses loads.
fn band(choice: AtSpeed, new: u8, speed: f32, least: f32, title: u8, refusing: bool) -> u8 {
    match choice {
        _ if refusing => title,
        AtSpeed::Full if speed < least * 2.0 => new,
        AtSpeed::Full | AtSpeed::Less => new.min(BELOW_FINEST).max(title),
        AtSpeed::Title => title,
    }
}

/// `band` for a texture that has `old`: with the detail `raised` never less than it has.
fn kept(band: u8, old: u8, raised: bool) -> u8 {
    if raised { band.max(old) } else { band }
}

/// Since the last line in the log: textures asked for finer at speed, those
/// of them the title's rule would have held back, at the coarsest, and those
/// held back here; and the fastest, in tenths of a metre a second.
static COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
/// Frames left in which the title's rule holds.
static REFUSED: AtomicU32 = AtomicU32::new(0);

/// [`band`] for the title's own question, counted. `old`: the band the texture has.
///
/// While the texture detail is above the title's (`crate::cardmem::ask_texture_raise`) a texture is
/// asked for finer that is as fine as its distance asks already: the title's rule for it would
/// take levels away that it keeps without the raise. So it keeps what it has then.
pub fn band_at_speed(new: u8, old: u8, speed: f32, least: f32, title: u8) -> u8 {
    let band = band(*AT_SPEED, new, speed, least, title, REFUSED.load(Relaxed) > 0);
    let band = kept(band, old, crate::cardmem::texture_raise() > 0);
    let [asked, held, coarsest, ours, fastest] = &COUNTS;
    asked.fetch_add(1, Relaxed);
    held.fetch_add(u64::from(title < new), Relaxed);
    coarsest.fetch_add(u64::from(title == 0), Relaxed);
    ours.fetch_add(u64::from(band < new), Relaxed);
    fastest.fetch_max((speed.clamp(0.0, 1.0e4) * 10.0) as u64, Relaxed);
    band
}

/// One level finer has twice the texels each way; more would ask four times
/// the memory of a card that draws little for want of it.
const MOST: f32 = 2.0;

/// The number in the place of the title's 1: how much wider the screen is
/// than what is drawn.
fn scale(drawn: u32, screen: u32) -> f32 {
    if drawn == 0 || screen == 0 { 1.0 } else { (screen as f32 / drawn as f32).clamp(1.0, MOST) }
}

/// Our number and the title's drawn width, as addresses (0: not placed).
static OURS: AtomicUsize = AtomicUsize::new(0);
static DRAWN: AtomicUsize = AtomicUsize::new(0);

/// The title reads the number at `ours` (an `f32` of ours) in the place of
/// its 1; the width it draws is at `drawn` (a `u32` of its own).
pub fn screen_placed(ours: usize, drawn: usize) {
    DRAWN.store(drawn, Release);
    OURS.store(ours, Release);
}

/// Once a frame ([`crate::cardmem::pressure_tick`]).
pub(crate) fn frame(frame: u64) {
    static SEEN: AtomicU64 = AtomicU64::new(0);
    if at_speed_wanted()
        && let Some((refused, ..)) = crate::pager::pressure_sample()
    {
        let was = SEEN.swap(refused, Relaxed);
        if refused > was && was != 0 {
            REFUSED.store(REFUSED_FRAMES, Relaxed);
        } else {
            let _ = REFUSED.fetch_update(Relaxed, Relaxed, |n| n.checked_sub(1));
        }
    }
    let (ours, drawn) = (OURS.load(Acquire), DRAWN.load(Acquire));
    if ours != 0 && drawn != 0 {
        let screen = cmac_core::NATIVE_OUTPUT.get().map_or(3840, |&(w, _)| w);
        // SAFETY: four aligned bytes of ours and four of the title's globals,
        // both mapped for good.
        let new = scale(unsafe { (drawn as *const u32).read_volatile() }, screen);
        // SAFETY: as above; the title reads it on its own thread, whole.
        let was = unsafe { AtomicU32::from_ptr(ours as *mut u32) }.swap(new.to_bits(), Relaxed);
        if was != new.to_bits() {
            tracing::info!("streamed textures: loaded for a picture {new:.2} times as wide as the one drawn (CMAC_TEXTURES_FOR_SCREEN)");
        }
    }
    if frame.is_multiple_of(1800) {
        let [asked, held, coarsest, ours, fastest] = COUNTS.each_ref().map(|c| c.swap(0, Relaxed));
        if asked > 0 {
            tracing::info!(
                "streamed textures at speed (up to {:.0} m/s): {asked} asked for finer; the title's rule holds {held} of them \
                 back, {coarsest} at the coarsest; {ours} held back here (CMAC_TEXTURES_AT_SPEED)",
                fastest as f64 / 10.0
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_texture_keeps_its_distances_level_at_speed() {
        let least = 28.0;
        // The road's (the title: the coarsest) at 120 and at 220 km/h.
        assert_eq!(band(AtSpeed::Full, 3, 33.0, least, 0, false), 3);
        assert_eq!(band(AtSpeed::Full, 3, 61.0, least, 0, false), 2);
        assert_eq!(band(AtSpeed::Full, 1, 61.0, least, 0, false), 1);
        assert_eq!(band(AtSpeed::Less, 3, 33.0, least, 0, false), 2);
        assert_eq!(band(AtSpeed::Title, 3, 33.0, least, 0, false), 0);
        // While the pool refuses loads: the title's.
        assert_eq!(band(AtSpeed::Full, 3, 33.0, least, 0, true), 0);
        assert_eq!(band(AtSpeed::Less, 3, 33.0, least, 2, true), 2);
    }

    /// 2026-12-30: a raise never costs a texture levels at speed, and nothing goes up and down.
    #[test]
    fn a_raised_texture_keeps_what_it_has_at_speed() {
        let least = 28.0;
        for refusing in [false, true] {
            for (old, new) in [(0, 2), (1, 2), (1, 3), (2, 3)] {
                for (speed, title) in [(33.0, 0), (33.0, 1), (61.0, 0), (61.0, new.min(2))] {
                    let first = kept(band(AtSpeed::Full, new, speed, least, title, refusing), old, true);
                    assert!((old..=new).contains(&first), "{old} to {new} at {speed}: {first}");
                    // Asked again with what it got, it stays there.
                    let again = if new <= first { new } else { kept(band(AtSpeed::Full, new, speed, least, title, refusing), first, true) };
                    assert_eq!(again, first, "{old} to {new} at {speed}");
                }
            }
        }
        // Without a raise the title's rule holds as it did.
        assert_eq!(kept(band(AtSpeed::Full, 2, 33.0, least, 0, true), 1, false), 0);
    }

    #[test]
    fn the_switchs_words() {
        assert_eq!(at_speed_of(None), AtSpeed::Full);
        assert_eq!(at_speed_of(Some("full")), AtSpeed::Full);
        assert_eq!(at_speed_of(Some("less")), AtSpeed::Less);
        assert_eq!(at_speed_of(Some("0")), AtSpeed::Title);
        assert_eq!(at_speed_of(Some("off")), AtSpeed::Title);
    }

    #[test]
    fn as_much_finer_as_the_screen_is_wider_and_never_more_than_a_level() {
        assert!((scale(2000, 3440) - 1.72).abs() < 1e-3);
        assert!((scale(1712, 2560) - 1.4953).abs() < 1e-3);
        assert_eq!(scale(1000, 3840), MOST);
        for (drawn, screen) in [(2560, 2560), (3840, 2560), (0, 2560), (1712, 0)] {
            assert_eq!(scale(drawn, screen), 1.0, "{drawn} {screen}");
        }
    }
}
