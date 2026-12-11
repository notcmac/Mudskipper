//! The overlay on the picture: a compact stats HUD and a menu for looking
//! into the run and changing settings while playing, drawn with egui by a
//! painter of ours ([`paint`]) on the swap chain's buffer right before it is
//! presented (`crate::host` presenter, `host/panel.rs`).
//!
//! `MUD_OVERLAY` (on unless `0`): with it off none shows, and F1/F3/F5
//! do nothing. On, both start hidden:
//! - F3 or F9 goes through the performance panel's sizes: small (the
//!   one-line fps counter), full (the HUD), off (`MUD_PANEL=1`: the HUD from
//!   the start, `MUD_PANEL=mini`: the counter). It showed and hid the HUD
//!   until 2026-12-11; the sizes are larp's F9 (the user's request to bring
//!   larp's F1 to F11 keys and panels to the Mudskipper AMD build).
//! - F5 shows and hides the system specs in the upper right corner: the
//!   CPU, GPU and RAM by name with their load, and since 2026-12-11 larp's
//!   rows too (driver, Windows, output, upscaler, frame generation and the
//!   engine, "AMD (Mudskipper)") ([`specs`]). Since later that day the
//!   panels (F3/F9, F5, F2's mark) are painted by Larp+'s own drawing code
//!   with Larp+ for AMD's rows, the loads no longer among them ([`look`];
//!   the user: "make it look 1 to 1 same for all menus").
//! - F2 starts and stops the live recording of the numbers, F4 marks it
//!   ([`record`]); without a recording F4 writes its mark to the log
//!   (2026-12-11, as larp's F4 does).
//! - F1 opens and closes the menu (Esc closes it too). While it is open it
//!   has the keyboard and the mouse: the title gets neither (the window's
//!   input messages stop at our window procedure, [`input::message`], and
//!   the emulated GameInput reads every key, button and stick as released,
//!   `mudskipper_hle::modules::gameinput`), and the cursor shows.
//!
//! `MUD_OVERLAY_SCALE=<factor>` scales both (default 1; the size also
//! follows the picture's height: 1 at 1080 lines).
//!
//! Hidden, a frame costs a look at two flags.

pub mod feed;

/// The title's storage requests (DirectStorage, `mudskipper-hle`'s
/// `dstorage`) that went wrong, for the recorder: failed (any error), short
/// (a stream that ended before its destination was full, or a read past the
/// file's end), decode errors (zlib or BCPack), unsupported (options or
/// formats we lack), and source left over (a zlib stream that ended before
/// its source did). The title only polls for completion, so each of these is
/// a model or texture that holds old or zero bytes where its data should be.
pub static STORAGE_FAULTS: [std::sync::atomic::AtomicU64; 5] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 5];
pub mod input;
// Larp+'s F3/F9, F5 and F2 panels drawn by its own drawing code (2026-12-11,
// the user: the panels "arent 1 to 1 like nvidia ... make it look 1 to 1 same
// for all menus").
pub(crate) mod look;
pub(crate) mod paint;
pub(crate) mod pictures;
pub(crate) mod record;
pub(crate) mod script;
// The F1 menu on the shared menu with MUD_MENU=shared (2026-12-07, plan UI-5).
mod shared_menu;
#[cfg(all(test, feature = "diagnostics"))]
mod shots;
pub(crate) mod specs;
pub(crate) mod lang;
// The F11 mod menu ported from larp's tree (2026-12-11, the user's request
// to bring the Larp+ builds' menus, the mod menu among them, to this engine):
// its panel, keys and what makes its entries work (`mudskipper_hle::mod_cheats`).
pub mod modmenu;
pub(crate) mod ui;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};

/// Whether the overlay is there at all (`MUD_OVERLAY`, on unless `0`).
pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_OVERLAY").is_none_or(|v| v != "0"))
}

/// Whether a card says what the start is doing, from the first present
/// until the title draws its world (`MUD_STARTUP_CARD`, `0` or `1`; else
/// what the menu's "Startup card" saved last ([`saved`]); off by default).
pub(crate) fn startup_card() -> bool {
    enabled() && crate::live::STARTUP_CARD.get()
}

/// The overlay's settings kept from run to run: `key=value` lines in
/// `%LOCALAPPDATA%\mudskipper\overlay.txt`.
fn settings_file() -> Option<std::path::PathBuf> {
    Some(mudskipper_core::config::user_dir()?.join("overlay.txt"))
}

/// The one settings store of the launcher and both engines, with
/// `MUD_SETTINGS_STORE=1` (plan UI-2, 2026-12-07; off by default until both
/// engines have run with it). `overlay.txt` is then its `[mudskipper]` part,
/// taken in once and renamed `overlay.txt.old`.
fn store() -> Option<mudskipper_menu::store::Store> {
    use mudskipper_menu::store;
    store::asked("MUD_SETTINGS_STORE").then(store::Store::in_user_dir).flatten()
}

/// The saved settings' text: `overlay.txt`, or its part of the store.
fn settings_text() -> Option<String> {
    match store() {
        Some(s) => Some(s.read_or_take(mudskipper_menu::store::MUDSKIPPER, &[settings_file()?])),
        None => std::fs::read_to_string(settings_file()?).ok(),
    }
}

/// The value saved for `key`, if any.
pub(crate) fn saved(key: &str) -> Option<String> {
    let text = settings_text()?;
    text.lines().find_map(|line| {
        let (k, v) = line.split_once('=')?;
        (k.trim() == key).then(|| v.trim().to_owned())
    })
}

/// [`saved`], for the start of a run (the FSR profile and version the
/// menu chose for the next start, read by the launcher).
pub fn saved_setting(key: &str) -> Option<String> {
    saved(key)
}

/// Saves `key=value`, keeping the other keys.
pub(crate) fn save(key: &str, value: &str) {
    let Some(path) = settings_file() else { return };
    let old = settings_text().unwrap_or_default();
    let mut lines: Vec<String> =
        old.lines().filter(|l| l.split_once('=').is_none_or(|(k, _)| k.trim() != key)).map(str::to_owned).collect();
    lines.push(format!("{key}={value}"));
    // Into the store's `[mudskipper]` part with `MUD_SETTINGS_STORE=1`
    // (2026-12-07, plan UI-2), else `overlay.txt` as before.
    if let Some(s) = store() {
        if let Err(e) = s.write(mudskipper_menu::store::MUDSKIPPER, &(lines.join("\n") + "\n")) {
            tracing::warn!(error = %e, path = %s.path().display(), "overlay: the settings could not be saved");
        }
        return;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&path, lines.join("\n") + "\n") {
        tracing::warn!(error = %e, path = %path.display(), "overlay: the settings could not be saved");
    }
}

/// The start rows' switches set from the menu's kept values at this start.
static EXPORTED: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());

/// Larp's start rows on Mudskipper (2026-12-07, plan UI-7): the values the
/// menu kept for the mouse and the HUD at start, set as their switches before
/// anything reads them, unless set. Called once at the start of a run.
///
/// 2026-12-11 (the user's request to bring larp's F1 to this engine): also
/// the F1 menu's ray-traced effects row (`rt_parts`, `MUD_RT_PARTS`, read
/// once by `crate::rt::parts`), which the launcher does not set itself.
pub fn export_start_rows() {
    for (key, var) in
        [("mouse_sens", "MUD_MOUSE_SENS"), ("mouse_invert_y", "MUD_MOUSE_INVERT_Y"), ("wheel_invert", "MUD_MAP_WHEEL_INVERT"), ("panel_at_start", "MUD_PANEL"), ("prompts", "MUD_PROMPTS"), ("ds_triggers", "MUD_DS_TRIGGERS"), ("rt_parts", "MUD_RT_PARTS")]
    {
        if std::env::var_os(var).is_some() {
            continue;
        }
        if let Some(v) = saved(key).filter(|v| !v.is_empty()) {
            // SAFETY: at the start of the run, before the title's threads
            // and before anything of ours reads these.
            unsafe { std::env::set_var(var, &v) };
            EXPORTED.lock().unwrap_or_else(|e| e.into_inner()).push(var);
            tracing::info!(var, value = %v, "menu: a start row's kept value");
        }
    }
}

/// Whether `var` was set by [`export_start_rows`].
pub(crate) fn exported(var: &str) -> bool {
    EXPORTED.lock().unwrap_or_else(|e| e.into_inner()).contains(&var)
}

/// The performance panel's size: [`HUD_OFF`], [`HUD_SMALL`] (the one-line
/// fps counter) or [`HUD_FULL`] (the HUD). It was on or off until 2026-12-11:
/// F3 and F9 now go through the sizes as larp's F9 does (small, full, off),
/// the user's request to bring larp's F1 to F11 keys and panels to the
/// Mudskipper AMD build.
static HUD: AtomicU8 = AtomicU8::new(HUD_OFF);
const HUD_OFF: u8 = 0;
const HUD_SMALL: u8 = 1;
const HUD_FULL: u8 = 2;
/// The system specs are shown (F5).
static SPECS: AtomicBool = AtomicBool::new(false);
/// The menu is open (and has the input).
static MENU: AtomicBool = AtomicBool::new(false);

/// The panel's size at the start for `MUD_PANEL`'s value: `mini` or
/// `small` the one-line counter (larp's `LARP_PERF_OVERLAY=mini`, added
/// 2026-12-11 with the sizes), else on unless unset or `0` as before. Pure.
fn hud_size_at_start(value: Option<&str>) -> u8 {
    match value.map(|v| v.trim().to_ascii_lowercase()) {
        None => HUD_OFF,
        Some(v) if v == "0" => HUD_OFF,
        Some(v) if v == "mini" || v == "small" => HUD_SMALL,
        Some(_) => HUD_FULL,
    }
}

fn hud_at_start() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let value = std::env::var_os("MUD_PANEL").map(|v| v.to_string_lossy().into_owned());
        HUD.store(hud_size_at_start(value.as_deref()), Relaxed);
    });
}

/// Whether the compact HUD is shown (the panel's full size).
pub(crate) fn hud_shown() -> bool {
    hud_at_start();
    enabled() && HUD.load(Relaxed) == HUD_FULL
}

/// Whether the small fps counter is shown: the panel's small size (F3/F9,
/// 2026-12-11), or [`crate::live::FPS_COUNTER`] while the panel is off;
/// not while the full HUD is.
pub(crate) fn counter_shown() -> bool {
    hud_at_start();
    let size = HUD.load(Relaxed);
    enabled() && (size == HUD_SMALL || (size == HUD_OFF && crate::live::FPS_COUNTER.get()))
}

/// Whether the system specs are shown (F5).
pub(crate) fn specs_shown() -> bool {
    enabled() && SPECS.load(Relaxed)
}

pub(crate) fn toggle_specs() {
    let shown = !SPECS.fetch_xor(true, Relaxed);
    specs::shown_changed(shown);
    tracing::info!(shown, "overlay: the system specs (F5)");
}

/// Whether the menu is open.
pub(crate) fn menu_open() -> bool {
    enabled() && MENU.load(Relaxed)
}

/// Whether the menu has the keyboard and the mouse: the title must not get
/// them (its window's input messages and the emulated GameInput's readings).
pub fn captured() -> bool {
    MENU.load(Relaxed)
}

/// The menu's HUD button: the full HUD shown, or the panel off.
pub(crate) fn toggle_hud() {
    hud_at_start();
    let shown = HUD.load(Relaxed) != HUD_FULL;
    HUD.store(if shown { HUD_FULL } else { HUD_OFF }, Relaxed);
    tracing::info!(shown, "overlay: the HUD (F3)");
}

/// The size after `size` as F3 and F9 go: small, full, off, small again
/// (larp's F9 order). Pure.
fn next_hud_size(size: u8) -> u8 {
    match size {
        HUD_OFF => HUD_SMALL,
        HUD_SMALL => HUD_FULL,
        _ => HUD_OFF,
    }
}

/// F3 or F9: the performance panel's next size (2026-12-11, the user's
/// request to bring larp's panels to the Mudskipper AMD build: larp's F9 goes
/// small, full, off; it was the HUD on and off here).
pub(crate) fn cycle_hud() {
    hud_at_start();
    let size = next_hud_size(HUD.load(Relaxed));
    HUD.store(size, Relaxed);
    let size_name = ["off", "small (the fps counter)", "full (the HUD)"][usize::from(size.min(2))];
    tracing::info!(size = size_name, "overlay: the performance panel (F3/F9)");
}

/// The F11 mod menu's panel shows in the menu's place ([`modmenu`]; added
/// 2026-12-11 with the port of larp's mod menu, at the user's request).
static MOD: AtomicBool = AtomicBool::new(false);

/// Whether the menu that is open is the mod menu's panel.
pub(crate) fn mod_menu_shown() -> bool {
    MOD.load(Relaxed) && menu_open()
}

/// The mod menu's panel in the menu's place, or the F1 menu's (F1 over the
/// panel, as on larp); the menu stays open.
pub(crate) fn set_mod(shown: bool) {
    MOD.store(shown, Relaxed);
}

/// Opens the menu with the mod menu's panel in it (its key or pad chord).
pub(crate) fn open_mod_menu() {
    MOD.store(true, Relaxed);
    set_menu(true);
}

pub(crate) fn set_menu(open: bool) {
    // (The mod menu's panel closes with the menu, 2026-12-11.)
    if !open {
        MOD.store(false, Relaxed);
    }
    if !enabled() || MENU.swap(open, Relaxed) == open {
        return;
    }
    tracing::info!(open, "overlay: the menu (F1); while open the title gets no keyboard or mouse");
    input::menu_changed(open);
}

/// The upscaler serving the title's FidelityFX, as the Stats tab names it
/// (`mudskipper_hle::modules::fidelityfx`); `None`: the title's own.
static UPSCALER: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Names the upscaler for the Stats tab (read-only there).
pub fn set_upscaler(line: String) {
    *UPSCALER.lock().unwrap_or_else(|e| e.into_inner()) = Some(line);
}

/// The sharpening asked for the upscaled picture, 0 (none) to 1
/// (`MUD_SHARPEN`, F1 Graphics: Sharpening).
pub fn sharpening() -> f32 {
    crate::live::SHARPEN.get().clamp(0.0, 1.0)
}

/// Writes `text` into the recording (F2) while one is being made; nothing
/// otherwise. For lines other crates count (the structure builder's calls,
/// `mudskipper_hle::bvh_probe`).
pub fn recording_line(text: &str) {
    record::note(text);
}

/// The FSR version the menu chose while playing (3 or 4; 0: none chosen).
static FSR_VERSION: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub(crate) fn choose_fsr_version(version: &str) {
    let version = if version == "4" { 4 } else { 3 };
    FSR_VERSION.store(version, std::sync::atomic::Ordering::Relaxed);
}

/// The FSR version the menu chose while playing: 3 or 4.
pub fn fsr_version_chosen() -> Option<u8> {
    match FSR_VERSION.load(std::sync::atomic::Ordering::Relaxed) {
        0 => None,
        version => Some(version),
    }
}

/// Told the frame interval in milliseconds whenever the menu changes it
/// (0: no wait), so the title's own limiter and step follow.
static ON_INTERVAL: std::sync::OnceLock<Box<dyn Fn(f64) + Send + Sync>> = std::sync::OnceLock::new();

pub fn on_frame_interval(f: impl Fn(f64) + Send + Sync + 'static) {
    let _ = ON_INTERVAL.set(Box::new(f));
}

pub(crate) fn frame_interval(ms: f64) {
    if let Some(f) = ON_INTERVAL.get() {
        f(ms);
    }
}

/// What [`set_upscaler`] named last.
pub(crate) fn upscaler() -> Option<String> {
    UPSCALER.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Pixels per egui point for a picture `height` lines high, at the scale
/// asked for (`crate::live::OVERLAY_SCALE`, from `MUD_OVERLAY_SCALE`).
pub(crate) fn pixels_per_point(height: u32, user: f32) -> f32 {
    ((height as f32 / 1080.0).clamp(0.75, 3.0) * user).clamp(0.5, 6.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-11, the user's request to bring larp's panels to the
    /// Mudskipper AMD build: F3/F9 go small, full, off as larp's F9 does, and
    /// `MUD_PANEL=mini` starts with the small one.
    #[test]
    fn the_panel_goes_small_full_off_as_larps_f9() {
        assert_eq!(next_hud_size(HUD_OFF), HUD_SMALL);
        assert_eq!(next_hud_size(HUD_SMALL), HUD_FULL);
        assert_eq!(next_hud_size(HUD_FULL), HUD_OFF);
        assert_eq!(hud_size_at_start(None), HUD_OFF);
        assert_eq!(hud_size_at_start(Some("0")), HUD_OFF);
        assert_eq!(hud_size_at_start(Some("1")), HUD_FULL);
        assert_eq!(hud_size_at_start(Some(" Mini ")), HUD_SMALL);
        assert_eq!(hud_size_at_start(Some("small")), HUD_SMALL);
    }

    #[test]
    fn the_size_follows_the_picture() {
        assert_eq!(pixels_per_point(1080, 1.0), 1.0);
        assert_eq!(pixels_per_point(2160, 1.0), 2.0);
        assert_eq!(pixels_per_point(720, 1.0), 0.75);
        assert_eq!(pixels_per_point(1440, 1.5), 2.0);
    }
}
