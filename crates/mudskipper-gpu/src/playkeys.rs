//! F6 and F8 in play, as larp has them (2026-12-11, the user's request:
//! "include the updated f1, f2, f3, f4, f5 menu and all that jazz we have in
//! nvidia and amd larp and make it useful for the mudskipper amd build").
//!
//! - F6 frees or locks the mouse where the PC-style keyboard and mouse are
//!   on (`mudskipper_hle::modules::gameinput` reads the key and says so here,
//!   [`set_mouse_key`]); as `` ` `` does. The lighting stand-in's F6 (lower
//!   the light) gives way then (`crate::ambient`); Shift+F6, Shift+F9 and the
//!   F1 Lighting tab stay its.
//! - F8 goes through the vehicle camera's centring where its hook is placed
//!   (`mudskipper_hle::vehicle`, [`hooked`]): larp's three modes in larp's
//!   order, auto (the camera stays where the mouse turned it and centres
//!   again 1.5 s after the mouse stops) → stays put → the game's own → auto.
//!   "Stays put" is the F1 row Vehicle camera stays put
//!   (`MUD_NO_AUTO_CENTER`, `crate::live::NO_AUTO_CENTER`) as before; auto is
//!   that row on with [`AUTO`]. The stand-in's F8 (creases) gives way then.
//!   `MUD_NO_AUTO_CENTER=auto` starts in auto. Ported from larp
//!   (`crates/larp-hle/src/vehicle.rs`, `cycle_auto_center`,
//!   `should_bypass_auto_center_at`, GPL-3.0-or-later).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering::Relaxed};
use std::time::Instant;

/// F6 frees or locks the mouse (the PC-style keyboard and mouse are on).
static MOUSE_KEY: AtomicBool = AtomicBool::new(false);
/// The vehicle camera's hook is placed: F8 is its.
static HOOKED: AtomicBool = AtomicBool::new(false);
/// Auto (larp's `AutoCenterMode::Auto`) while the camera is held: 0 not
/// read yet, 1 off, 2 on.
static AUTO: AtomicU8 = AtomicU8::new(0);
/// When the mouse last moved in auto, µs since [`clock`]'s start (0: never).
static MOVED_US: AtomicU64 = AtomicU64::new(0);

/// How long after the mouse stops the camera centres again in auto
/// (larp's `AUTO_CENTER_IDLE_DELAY_US`).
const IDLE_US: u64 = 1_500_000;

/// The vehicle camera's centring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Camera {
    /// The game's own auto-centre (the F1 row off).
    Game,
    /// Held while the mouse turns it, the game's again 1.5 s after.
    Auto,
    /// Held where it was turned (the F1 row on).
    Put,
}

impl Camera {
    /// The next as F8 goes (larp's order: auto, stays put, the game's own).
    pub(crate) fn next(self) -> Camera {
        match self {
            Camera::Auto => Camera::Put,
            Camera::Put => Camera::Game,
            Camera::Game => Camera::Auto,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Camera::Game => "the game's own auto-centre",
            Camera::Auto => "auto (held while the mouse turns it, centred 1.5 s after)",
            Camera::Put => "stays put",
        }
    }
}

fn clock() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros() as u64 + 1
}

/// Whether auto is on, `MUD_NO_AUTO_CENTER=auto` at the start.
fn auto() -> bool {
    match AUTO.load(Relaxed) {
        0 => {
            let at_start = std::env::var("MUD_NO_AUTO_CENTER").is_ok_and(|v| v.trim().eq_ignore_ascii_case("auto"));
            let _ = AUTO.compare_exchange(0, 1 + u8::from(at_start), Relaxed, Relaxed);
            AUTO.load(Relaxed) == 2
        }
        v => v == 2,
    }
}

/// The camera's centring now.
pub(crate) fn camera() -> Camera {
    if !crate::live::NO_AUTO_CENTER.get() {
        Camera::Game
    } else if auto() {
        Camera::Auto
    } else {
        Camera::Put
    }
}

/// Whether the camera is held now in `mode`, the mouse last moved at
/// `moved_us` (0: never), now `now_us`. Pure (larp's
/// `should_bypass_auto_center_at`).
fn holds_at(mode: Camera, moved_us: u64, now_us: u64) -> bool {
    match mode {
        Camera::Game => false,
        Camera::Put => true,
        Camera::Auto => moved_us != 0 && now_us.saturating_sub(moved_us) < IDLE_US,
    }
}

/// Whether the vehicle camera is held now (`mudskipper_hle::vehicle`'s
/// hook asks each update).
pub(crate) fn camera_holds() -> bool {
    holds_at(camera(), MOVED_US.load(Relaxed), clock())
}

/// The mouse turned the camera (in auto, it is held 1.5 s from now).
pub(crate) fn mouse_moved() {
    if camera() == Camera::Auto {
        MOVED_US.store(clock(), Relaxed);
    }
}

/// The vehicle camera's hook is placed.
pub(crate) fn hooked() {
    HOOKED.store(true, Relaxed);
}

/// Whether F8 is the vehicle camera's.
pub(crate) fn f8_is_camera() -> bool {
    HOOKED.load(Relaxed)
}

/// F8: the camera's next centring.
pub(crate) fn cycle_camera() {
    let next = camera().next();
    crate::live::NO_AUTO_CENTER.store(next != Camera::Game);
    AUTO.store(1 + u8::from(next == Camera::Auto), Relaxed);
    MOVED_US.store(0, Relaxed);
    tracing::info!(mode = next.name(), "vehicle camera centring (F8)");
}

/// Whether F6 frees or locks the mouse.
pub(crate) fn f6_is_mouse() -> bool {
    MOUSE_KEY.load(Relaxed)
}

/// The PC-style keyboard and mouse say whether F6 is theirs.
pub(crate) fn set_mouse_key(on: bool) {
    MOUSE_KEY.store(on, Relaxed);
}

/// The catalog key of the F1 Lighting tab's key line: the stand-in's keys
/// less those F6 and F8 serve now.
pub(crate) fn lighting_keys_text() -> &'static str {
    match (f6_is_mouse(), f8_is_camera()) {
        (false, false) => "menu.foot.lighting_keys",
        (true, false) => "menu.foot.lighting_keys_f8",
        (false, true) => "menu.foot.lighting_keys_f6",
        (true, true) => "menu.foot.lighting_keys_shift",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-11, the user's request to bring larp's keys to the Mudskipper
    /// AMD build: F8 goes as larp's (auto, stays put, the game's own), and
    /// auto holds the camera only for 1.5 s after the mouse moved.
    #[test]
    fn f8_goes_as_larps_and_auto_holds_while_the_mouse_turns() {
        assert_eq!(Camera::Auto.next(), Camera::Put);
        assert_eq!(Camera::Put.next(), Camera::Game);
        assert_eq!(Camera::Game.next(), Camera::Auto);
        assert!(!holds_at(Camera::Game, 100, 200));
        assert!(holds_at(Camera::Put, 0, 10_000_000));
        assert!(!holds_at(Camera::Auto, 0, 500_000));
        assert!(holds_at(Camera::Auto, 1_000_000, 2_000_000));
        assert!(!holds_at(Camera::Auto, 1_000_000, 2_600_000));
    }
}
