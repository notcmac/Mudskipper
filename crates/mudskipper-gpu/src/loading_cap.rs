//! The loading screen held to a frame rate (`MUD_LOADING_FPS`; off unless
//! set; A/B-able with `MUD_AB`; 2026-12-12).
//!
//! Presents are not held to the screen's refresh (`crate::uncapped`), so the
//! title's loading screen, which draws little, runs at 900-960 frames a
//! second: its main and render threads spin a core or two that streaming
//! could use.
//!
//! The title's own loading state (the title's executable 1.0.2.1, image
//! offsets): a game state object, `[+0x764b240]` (its getter +0x4d9eda0),
//! whose first dword its setter +0x6ed1c0 changes. Going to 1 it raises the
//! texture job lists' caps to the loading screens' (+0x3bdd9b0 with 1:
//! 0x100000 changes, pages and new textures a list); leaving 1 it puts the
//! caps back. Its callers set 1 while the loading screen's progress is short
//! of its end (+0xca33e0) and 0, 2 or 3 otherwise. So state 1 is the loading
//! screen, by the title's own word.
//!
//! With the switch, at each of the title's presents (`crate::queue`'s
//! `present`, on the title's thread, before anything else there) while the
//! state is 1: the thread sleeps until a frame's time at the rate asked has
//! passed since the last present. Outside the loading screen nothing waits.
//! The getter's and the setter's bytes are compared first; another build of
//! the title, and nothing is held, and it says so.
//!
//! `MUD_LOADING_FPS`: unset or `0`: off; `1` or `on`: 60; a number from 10 to
//! 240: that rate. With `MUD_AB` naming it, on (at its rate, or 60) in its
//! phases alone.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The state object's pointer (image offset), and the getter that returns
/// it: `mov rax, [+0x764b240] ; ret`.
const STATE: usize = 0x764_b240;
const GETTER: (usize, &[u8]) = (0x4d9_eda0, &[0x48, 0x8b, 0x05, 0x99, 0xc4, 0x8a, 0x02, 0xc3]);
/// The setter's head: `push rsi ; push rdi ; sub rsp, 28h ; mov eax, [rcx] ;
/// mov esi, edx ; mov rdi, rcx ; cmp eax, edx ; je ; mov ecx, 1 ; cmp esi,
/// 1` (the caps raised going to 1).
const SETTER: (usize, &[u8]) = (
    0x6e_d1c0,
    &[
        0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x8b, 0x01, 0x89, 0xd6, 0x48, 0x89, 0xcf, 0x39, 0xd0, 0x74, 0x18, 0xb9, 0x01, 0x00,
        0x00, 0x00, 0x83, 0xfe, 0x01,
    ],
);
/// The state while the loading screen shows.
const LOADING: u32 = 1;

/// The rate `text` asks for: `None` for off. Pure.
fn rate_of(text: Option<&str>) -> Option<u32> {
    match text.map(str::trim) {
        None | Some("" | "0" | "off") => None,
        Some("1" | "on") => Some(60),
        Some(n) => n.parse::<u32>().ok().filter(|r| (10..=240).contains(r)),
    }
}

/// The rate asked for at the run's start, if any (said once).
fn asked() -> Option<u32> {
    static RATE: OnceLock<Option<u32>> = OnceLock::new();
    *RATE.get_or_init(|| {
        let text = std::env::var("MUD_LOADING_FPS").ok();
        let rate = rate_of(text.as_deref());
        if text.is_some() && rate.is_none() && text.as_deref().is_some_and(|t| !matches!(t.trim(), "" | "0" | "off")) {
            tracing::warn!(value = text.as_deref().unwrap_or(""), "MUD_LOADING_FPS: not a rate (1 or on: 60; 10 to 240); off");
        }
        rate
    })
}

/// The rate now: the switch's, or with `MUD_AB` naming it, its phases'.
fn rate() -> Option<u32> {
    match crate::ab::pick("MUD_LOADING_FPS") {
        Some(true) => Some(asked().unwrap_or(60)),
        Some(false) => None,
        None => asked(),
    }
}

/// The title's state object, if this build's bytes are the expected ones
/// (asked once, after the image is known).
fn state_global() -> Option<usize> {
    static FOUND: OnceLock<Option<usize>> = OnceLock::new();
    let (base, size) = crate::titlecalls::image();
    if base == 0 {
        return None;
    }
    *FOUND.get_or_init(|| {
        let same = |(at, bytes): (usize, &[u8])| {
            // SAFETY: inside the mapped image (checked against its size).
            at + bytes.len() <= size && unsafe { std::slice::from_raw_parts((base + at) as *const u8, bytes.len()) } == bytes
        };
        if same(GETTER) && same(SETTER) {
            tracing::info!("loading screen: the title's state read at title+0x764b240, held to its rate while 1 (MUD_LOADING_FPS)");
            Some(base + STATE)
        } else {
            tracing::warn!("loading screen: the title's bytes are not the ones expected (another build?); not held (MUD_LOADING_FPS)");
            None
        }
    })
}

/// Whether the title shows its loading screen now.
fn loading(global: usize) -> bool {
    // SAFETY: an image global (a pointer, written by the title's threads),
    // and the object it points at, its first dword; read as plain words.
    unsafe {
        let object = (global as *const usize).read_volatile();
        object != 0 && (object as *const u32).read_volatile() == LOADING
    }
}

/// `MUD_LOADING_FPS_BOOT=1` (off unless set; with `MUD_LOADING_FPS` on; the
/// loading review, 2026-12-12): until the world is first drawn
/// (`crate::launch`, three frames in a row of 2,000 draws), a frame of fewer
/// draws is held to the same rate, whatever the title's state: the boot
/// screens after its first frame (play-1797035828: 11.4 to 17.9 s at about
/// 435 frames a second, 3 draws, while it read 9,700 requests and made some
/// 400 pipelines) and the start screen, which are not the loading screen's
/// state 1. Nothing once the world is drawn.
fn boot() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("MUD_LOADING_FPS_BOOT").is_some_and(|v| v == "1");
        if on {
            tracing::info!("loading screen: the screens before the world held to the rate too (MUD_LOADING_FPS_BOOT)");
        }
        on
    })
}

/// [`boot`]'s screens: before the world, a frame of few draws so far.
fn before_world() -> bool {
    boot() && !crate::launch::in_world() && few_draws(crate::launch::last_frame_draws())
}

/// Whether a frame of `draws` is not the world's. Pure.
fn few_draws(draws: u64) -> bool {
    draws < crate::launch::WORLD_DRAWS
}

/// The last present's time (`crate::host::now_us`-like, microseconds since
/// the first), the presents held and the time slept since the last line.
static LAST_US: AtomicU64 = AtomicU64::new(0);
static HELD: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

fn now_us() -> u64 {
    static EPOCH: OnceLock<std::time::Instant> = OnceLock::new();
    EPOCH.get_or_init(std::time::Instant::now).elapsed().as_micros() as u64
}

/// How long to sleep at a present at `now` (microseconds), the last one at
/// `last`, for `rate` frames a second. Pure.
fn wait_us(now: u64, last: u64, rate: u32) -> u64 {
    let frame = 1_000_000 / u64::from(rate.max(1));
    (last + frame).saturating_sub(now).min(frame)
}

/// At the title's present, on its thread: while the loading screen shows,
/// sleeps until a frame at the rate asked has passed since the last
/// present. Nothing outside it, or with the switch off.
pub(crate) fn pace() {
    let Some(rate) = rate() else { return };
    let state = state_global();
    // (`MUD_LOADING_FPS_BOOT`: the screens before the world too.)
    if state.is_none() && !boot() {
        return;
    }
    static WAS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let now = now_us();
    if !state.is_some_and(loading) && !before_world() {
        if WAS.swap(false, Relaxed) {
            let (held, slept) = (HELD[0].swap(0, Relaxed), HELD[1].swap(0, Relaxed));
            tracing::info!(held, slept_ms = slept / 1000, rate, "loading screen left: its presents were held to the rate (MUD_LOADING_FPS)");
        }
        LAST_US.store(now, Relaxed);
        return;
    }
    if !WAS.swap(true, Relaxed) {
        tracing::info!(rate, "loading screen: presents held to this rate (MUD_LOADING_FPS)");
    }
    let wait = wait_us(now, LAST_US.load(Relaxed), rate);
    if wait > 0 {
        std::thread::sleep(std::time::Duration::from_micros(wait));
        HELD[0].fetch_add(1, Relaxed);
        HELD[1].fetch_add(wait, Relaxed);
    }
    LAST_US.store(now_us(), Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `MUD_LOADING_FPS_BOOT`: the boot and start screens (3 to 13 draws)
    /// are held, the world's frames (some 10,000) never.
    #[test]
    fn the_screens_before_the_world_are_told_by_their_draws() {
        assert!(few_draws(0) && few_draws(13) && few_draws(1_999));
        assert!(!few_draws(2_000) && !few_draws(10_873));
    }

    #[test]
    fn rates_are_read() {
        assert_eq!(rate_of(None), None);
        assert_eq!(rate_of(Some("0")), None);
        assert_eq!(rate_of(Some("off")), None);
        assert_eq!(rate_of(Some("1")), Some(60));
        assert_eq!(rate_of(Some("on")), Some(60));
        assert_eq!(rate_of(Some(" 30 ")), Some(30));
        assert_eq!(rate_of(Some("5")), None);
        assert_eq!(rate_of(Some("300")), None);
        assert_eq!(rate_of(Some("fast")), None);
    }

    #[test]
    fn a_present_waits_out_the_rest_of_its_frame() {
        // 60 a second: 16,666 us a frame.
        assert_eq!(wait_us(1_000, 0, 60), 15_666);
        assert_eq!(wait_us(20_000, 0, 60), 0);
        assert_eq!(wait_us(0, 0, 60), 16_666);
        // A clock read before the last one (threads): at most a frame.
        assert_eq!(wait_us(0, 100_000, 60), 16_666);
    }

    #[test]
    fn the_setter_raises_the_caps_going_to_one() {
        // `mov ecx, 1 ; cmp esi, 1` after the comparison with the old state.
        assert_eq!(&SETTER.1[17..25], &[0xb9, 0x01, 0x00, 0x00, 0x00, 0x83, 0xfe, 0x01]);
        // The getter's load names the state's pointer.
        let d = i32::from_le_bytes(GETTER.1[3..7].try_into().unwrap());
        assert_eq!((GETTER.0 as i64 + 7 + i64::from(d)) as usize, STATE);
    }
}
