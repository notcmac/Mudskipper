//! The settings menu over the game: toggled with F10, driven by a pad's
//! d-pad or left stick, A and B and the shoulders, or by the keyboard's
//! arrows, Enter, Escape, Tab and the page keys (`crate::modules::gameinput`
//! gives the buttons held at each of its polls). While it is open, and
//! until everything is let go after it closes, the title is given no pad
//! or keyboard input. Drawn by `cmac_gpu::overlay`.

use std::time::{Duration, Instant};

use cmac_game::settings::{Page, Target, When};
use cmac_gpu::overlay::{self, Band, Panel, Row, Span, Tone};

use crate::modules::gameinput::mouse;

use super::{Pick, QUEUED, State, file, save, share, state};

/// The menu's actions, as bits of what is held.
pub const UP: u32 = 1;
pub const DOWN: u32 = 2;
pub const LEFT: u32 = 4;
pub const RIGHT: u32 = 8;
pub const CONFIRM: u32 = 0x10;
pub const BACK: u32 = 0x20;
pub const PREV_PAGE: u32 = 0x40;
pub const NEXT_PAGE: u32 = 0x80;
pub const TOGGLE: u32 = 0x100;
/// Not the menu's: F7 switches the `first_person` option, menu open or not.
pub const FIRST_PERSON: u32 = 0x200;
/// The row picked back to its default (X on a pad, Space); an option's row
/// to this PC's recommended value where it has one (2026-12-22, `look`'s
/// `reset_opt`).
pub const RESET: u32 = 0x400;
/// Every option of the tab reset so, asked first (Y on a pad, F).
pub const RESET_ALL: u32 = 0x800;

/// Whether the last press came from a pad (the new look shows its buttons).
pub fn from_pad(pad: bool) {
    if let Some(s) = state().as_mut() {
        s.menu.look.pad = pad;
    }
}

/// Clicks on the open menu since the last poll: where, and the window's
/// client size (2026-12-09). Kept here by the window's thread, which takes
/// no lock of the menu's state; taken at the next poll ([`input_with_state`]).
static CLICKS: std::sync::Mutex<Vec<(f32, f32, f32, f32)>> = std::sync::Mutex::new(Vec::new());
/// The wheel's turn over the open menu since the last poll, in Windows' units (120 a notch).
static WHEEL: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// A left click at `(x, y)` of the window's client area `w` x `h` while the
/// menu is open (`mouse`'s window hook; 2026-12-09).
pub(crate) fn menu_click(x: f32, y: f32, w: f32, h: f32) {
    let mut clicks = CLICKS.lock().unwrap_or_else(|e| e.into_inner());
    if clicks.len() < 8 {
        clicks.push((x, y, w, h));
    }
}

/// The wheel turned by `delta` (120 a notch, up positive) over the open menu.
pub(crate) fn menu_wheel(delta: i32) {
    WHEEL.fetch_add(delta, std::sync::atomic::Ordering::Relaxed);
}

/// Takes the clicks and the wheel's whole notches since the last poll.
fn take_mouse() -> (Vec<(f32, f32, f32, f32)>, i32) {
    let clicks = std::mem::take(&mut *CLICKS.lock().unwrap_or_else(|e| e.into_inner()));
    let turned = WHEEL.load(std::sync::atomic::Ordering::Relaxed);
    let notches = turned / 120;
    if notches != 0 {
        WHEEL.fetch_sub(notches * 120, std::sync::atomic::Ordering::Relaxed);
    }
    (clicks, notches)
}

const DIRECTIONS: u32 = UP | DOWN | LEFT | RIGHT;
/// A direction held repeats after this, then this often at first and this often once it was held
/// a while: a long list goes by faster the longer the key is down.
const REPEAT_AFTER: Duration = Duration::from_millis(320);
const REPEAT_EVERY: Duration = Duration::from_millis(95);
const REPEAT_FASTEST: Duration = Duration::from_millis(45);
const REPEAT_RAMP: Duration = Duration::from_millis(1200);

/// How long to the next repeat of a direction that began to repeat `since` ago.
fn repeat_every(since: Duration) -> Duration {
    let share = (since.as_secs_f32() / REPEAT_RAMP.as_secs_f32()).min(1.0);
    REPEAT_EVERY - (REPEAT_EVERY - REPEAT_FASTEST).mul_f32(share)
}
/// How long a change waits for the next one before its file is written
/// (2026-12-22, the F1 plan's step 3): a row stepped through, a graphics
/// preset's levels or an import are one write, where every step and every
/// level was one. [`flush`] writes sooner wherever nothing may wait.
const SAVE_AFTER: Duration = Duration::from_millis(300);
/// Upper bound on post-close / post-rebind input swallowing: long enough for
/// a slow controller close chord (e.g. holding View+Menu for ~1 s so View does
/// not leak into the title and open the map), yet short enough that a genuinely
/// stuck key or button cannot permanently lock out input devices (#1254).
pub(crate) const SWALLOW_MAX: Duration = Duration::from_secs(2);

/// Tracks every digital input held when closing the F10 menu (or finishing a
/// key rebind) so held keys/buttons are swallowed until released or
/// [`SWALLOW_MAX`] elapses. Analog stick/trigger drift or unrelated inputs
/// pressed after close cannot hold input blocked (#1254).
#[derive(Clone, Debug)]
pub(crate) struct Swallow {
    actions: u32,
    pad_buttons: u32,
    vks: Vec<u8>,
    deadline: Instant,
}

impl Swallow {
    pub(crate) fn start(actions: u32, pad_buttons: u32, raw_vks: &[u8], now: Instant) -> Self {
        Self {
            actions,
            pad_buttons,
            vks: raw_vks.to_vec(),
            deadline: now + SWALLOW_MAX,
        }
    }

    fn any_held(&self, held: u32, pad_buttons: u32, raw_vks: &[u8]) -> bool {
        // Directions also come from the analog stick. Physical D-pad buttons
        // and arrow keys are already tracked by their own bits and key codes.
        (held & self.actions & !DIRECTIONS) != 0
            || (pad_buttons & self.pad_buttons) != 0
            || self.vks.iter().any(|vk| raw_vks.contains(vk))
    }

    pub(crate) fn active(&self, held: u32, pad_buttons: u32, raw_vks: &[u8], now: Instant) -> bool {
        if now >= self.deadline {
            return false;
        }
        self.any_held(held, pad_buttons, raw_vks)
    }
}

const COLUMNS: u16 = 76;
/// Options shown at once; the list scrolls past them.
const VISIBLE: usize = 14;
const LABEL_AT: u16 = 2;
const VALUE_AT: u16 = 34;
const WHEN_AT: u16 = 60;
/// Rows of the selected option's description.
const ABOUT_ROWS: usize = 2;
/// Rows of when its change takes effect.
const EFFECT_ROWS: usize = 2;

const PAGE_COUNT: usize = 3;
const TAB_PICTURE: usize = 0;
const TAB_CONTROLS: usize = 1;
const TAB_UNTESTED: usize = 2;

/// Look sensitivity multiplier presets offered in `F10 -> Controls`.
const SENS_STEPS: &[f32] = &[
    0.20, 0.35, 0.50, 0.75, 1.00, 1.25, 1.50, 2.00, 2.50, 3.00, 4.00, 5.00,
];

/// Rows of the `Controls` tab: MnK options, rebindable actions, and Reset.
#[derive(Clone, Copy, Debug)]
enum ControlRow {
    Profile,
    Enabled,
    Sensitivity,
    InvertY,
    WheelInvert,
    VehicleAutoCenter,
    KeyboardDriving,
    Bind(usize),
    ResetDefaults,
}

fn control_rows() -> Vec<ControlRow> {
    let mut rows = vec![
        ControlRow::Profile,
        ControlRow::Enabled,
        ControlRow::Sensitivity,
        ControlRow::InvertY,
        ControlRow::WheelInvert,
        ControlRow::VehicleAutoCenter,
        ControlRow::KeyboardDriving,
    ];
    for i in 0..mouse::CONTROLS.len() {
        rows.push(ControlRow::Bind(i));
    }
    rows.push(ControlRow::ResetDefaults);
    rows
}

#[derive(Clone, Copy, Debug)]
struct Rebind {
    control_idx: usize,
    /// Wait for the Enter/A press that started rebinding to be released first.
    wait_release: bool,
}

#[derive(Default)]
pub(super) struct Menu {
    pub(super) open: bool,
    /// The menu could not be painted here: the text panel stands in for it ([`classic`]).
    text_only: bool,
    playtime: Option<crate::playtime::Minutes>,
    page: usize,
    /// Per page: the option the cursor is on and the first one shown.
    cursor: [usize; PAGE_COUNT],
    top: [usize; PAGE_COUNT],
    /// While a value is being chosen: its index in the option's picks
    /// (0 the default on settings pages).
    edit: Option<usize>,
    /// While waiting for the user to press a key to rebind.
    rebind: Option<Rebind>,
    /// Ignore navigation keys until the bound key is released after a rebind finishes.
    rebind_swallow: Option<Swallow>,
    /// After the import's file dialog closed: `(started, until)` — the menu and
    /// title get no input until every key has been up for `DIALOG_RELEASE`,
    /// bounded by `started + SWALLOW_MAX` so a stuck key cannot wedge input.
    dialog_release: Option<(Instant, Instant)>,
    /// What was held at the last poll.
    held: u32,
    /// Digital gamepad button bitmask from the current poll (for targeted close swallow).
    last_pad_buttons: u32,
    /// Raw keyboard virtual keys from the current poll (for targeted close swallow).
    last_vks: Vec<u8>,
    /// The direction repeating and when it repeats next.
    repeat: Option<(u32, Instant)>,
    /// When the direction held began to repeat (2026-12-22, `repeat_every`).
    repeat_from: Option<Instant>,
    /// Closed, and the title ignores everything held at close until released (bounded by `SWALLOW_MAX`).
    swallow: Option<Swallow>,
    /// A line for the next panel (a confirmation or refused change).
    pub(super) note: Option<String>,
    /// The menu's own file (style, console, see-through and the start
    /// options), as key and value; `None` until read.
    values: Option<std::collections::BTreeMap<String, String>>,
    /// That file as this run found it, kept at its first change (2026-12-22):
    /// a start row set back to what it was no longer waits for a restart
    /// (`super::extra::waiting`). `None`: nothing was changed yet.
    started: Option<std::collections::BTreeMap<String, String>>,
    /// The settings file has changes not written yet: when they are written
    /// at the latest (2026-12-22, [`SAVE_AFTER`]).
    unsaved: Option<Instant>,
    /// The same for the menu's own file.
    unsaved_own: Option<Instant>,
    /// Where the cursor is in the new look.
    pub(super) look: super::look::Place,
    /// The recommended settings for this PC, asked about (`super::recommend`):
    /// while it is there the menu shows it and it takes every press.
    pub(super) review: Option<super::recommend::Review>,
    /// The first start's question waits for the title's first poll of its input.
    pub(super) prompt_due: bool,
}

/// The menu's own file as it stands: read once, then as changed.
fn values(s: &State) -> std::collections::BTreeMap<String, String> {
    s.menu.values.clone().unwrap_or_else(|| super::menu_values(&s.path))
}

/// The menu's own file as it stands (2026-12-22, `super::look`'s way back from a change).
pub(super) fn own(s: &State) -> std::collections::BTreeMap<String, String> {
    values(s)
}

/// A value of the menu's own file.
pub(super) fn value(s: &State, key: &str) -> Option<String> {
    match &s.menu.values {
        Some(v) => v.get(key).cloned(),
        None => super::menu_values(&s.path).remove(key),
    }
}

/// The menu's own file as this run found it at its start, once one of its
/// values was changed (2026-12-22, the menu's `started`); `None` until then.
pub(super) fn started(s: &State) -> Option<&std::collections::BTreeMap<String, String>> {
    s.menu.started.as_ref()
}

/// A value of the menu's own file set (`None`: taken out) and the file written.
pub(super) fn set_value(s: &mut State, key: &str, to: Option<&str>) {
    let mut v = values(s);
    // Before the first change: what this run started with (2026-12-22).
    if s.menu.started.is_none() {
        s.menu.started = Some(v.clone());
    }
    match to {
        Some(to) => v.insert(key.to_owned(), to.to_owned()),
        None => v.remove(key),
    };
    let text: String = v.iter().map(|(k, x)| format!("{k} = {x}\n")).collect();
    s.menu.values = Some(v);
    // While the menu is open the file is written after a short pause, as the
    // settings file is (2026-12-22, `SAVE_AFTER`: a start row stepped through
    // wrote it at every step); [`flush`] does it.
    if s.menu.open {
        s.menu.unsaved_own = Some(Instant::now() + SAVE_AFTER);
        return;
    }
    s.menu.unsaved_own = None;
    if let Err(e) = save(&super::menu_path(&s.path), &text) {
        println!("settings       menu: menu file not written ({e})");
    }
}

#[cfg(test)]
thread_local! {
    /// The settings file's writes by [`flush`] on this thread, for the tests.
    static WRITES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Writes now what waits to be written ([`SAVE_AFTER`]): at the poll after
/// the pause, and before anything a change must not be lost to (the menu's
/// closing, a restart, an export, the end of an import, the game's end).
pub(super) fn flush(s: &mut State) {
    if s.menu.unsaved.take().is_some() {
        #[cfg(test)]
        WRITES.with(|n| n.set(n.get() + 1));
        match save(&s.path, &s.file.text()) {
            Ok(()) => println!("settings       menu: written to {}", s.path.display()),
            Err(e) => println!("settings       menu: not written to {} ({e})", s.path.display()),
        }
    }
    if s.menu.unsaved_own.take().is_some() {
        let text: String = values(s).iter().map(|(k, x)| format!("{k} = {x}\n")).collect();
        if let Err(e) = save(&super::menu_path(&s.path), &text) {
            println!("settings       menu: menu file not written ({e})");
        }
    }
}

/// The game ends (`crate::modules::lifecycle`'s `end`: the window closed with
/// the menu open): what still waits is written first (2026-12-22). The
/// settings are tried for a moment and not waited for, as the thread that
/// holds them may be the one that ends.
pub(crate) fn save_at_exit() {
    for _ in 0..40 {
        let mut guard = match super::STATE.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
        };
        if let Some(s) = guard.as_mut() {
            flush(s);
        }
        return;
    }
    println!("settings       menu: the settings were busy as the game ended, a change of the last moment may not be written");
}

/// Whether the plain text panel stands in for the menu: only where the menu
/// could not be painted here at all ([`show`]). It is no choice any more
/// (2026-12-23): a `style` kept in the menu's
/// file from before has no say.
pub(super) fn classic(s: &State) -> bool {
    s.menu.text_only
}

/// The console chosen for the next start (true: Series S).
pub(super) fn series_s(s: &State) -> bool {
    match value(s, "console").as_deref() {
        Some("series-s") => true,
        Some("series-x") => false,
        _ => crate::console::current() == crate::console::Console::SeriesS,
    }
}

/// Whether the command line fixed the console.
pub(super) fn console_fixed() -> bool {
    super::CONSOLE_FROM_COMMAND_LINE.load(std::sync::atomic::Ordering::Relaxed)
}

/// The see-through choices of the new look's background, in percent.
pub(super) const SEES: [u8; 9] = [0, 10, 20, 30, 40, 50, 60, 70, 80];
/// Another port's: a fifth of the game shows through.
pub(super) const SEE_DEFAULT: u8 = 20;

/// How much of the game shows through the new look, in percent.
pub(super) fn see(s: &State) -> u8 {
    value(s, "see").and_then(|v| v.parse().ok()).filter(|v| SEES.contains(v)).unwrap_or(SEE_DEFAULT)
}

/// The see-through set to `to` and kept in the menu's file.
pub(super) fn set_see(s: &mut State, to: u8) {
    set_value(s, "see", Some(&to.to_string()));
}

/// The other console for the next start.
pub(super) fn switch_console(s: &mut State) {
    let to = !series_s(s);
    set_value(s, "console", Some(if to { "series-s" } else { "series-x" }));
    println!("settings       menu: console at the next start -> {}", if to { "Series S" } else { "Series X" });
}


/// The options of a settings page (`TAB_PICTURE` or `TAB_UNTESTED`), by index.
fn on_page(s: &State, page: usize) -> Vec<usize> {
    let target = match page {
        TAB_PICTURE => Page::Picture,
        TAB_UNTESTED => Page::Untested,
        _ => return Vec::new(),
    };
    let mut list: Vec<usize> = (0..s.opts.len())
        .filter(|&i| s.opts[i].def.page == target)
        .collect();
    // The first page ends with the export and import of the settings.
    if page == TAB_PICTURE {
        list.extend([EXPORT_ROW, IMPORT_ROW, RECOMMEND_ROW]);
    }
    list
}

/// The settings export and import, rows of the classic panel (none of the options).
const EXPORT_ROW: usize = usize::MAX - 1;
const IMPORT_ROW: usize = usize::MAX - 2;
/// The recommended settings for this PC, reviewed before anything changes.
const RECOMMEND_ROW: usize = usize::MAX - 3;

/// Whether a row of a page is one of these and no option.
fn special(o: usize) -> bool {
    o >= RECOMMEND_ROW
}

/// Where `pick` stands in an option's picks: the default first.
pub(super) fn index(pick: Pick) -> usize {
    pick.map_or(0, |i| i + 1)
}

pub(super) fn pick(index: usize) -> Pick {
    index.checked_sub(1)
}

/// Whether the menu leaves choice `index` (as [`index`] counts) of `def` out: Native /
/// DLAA (a render size of the output's, 0.98 and over) while the run's console is a
/// Series S (`series_s`), where the title asserts at a native render size and
/// `cmac_gpu::dlss` answers it as Quality anyway. The choice the row is set to (`set`) is
/// never left out, so the row shows what the file says until another is chosen. No
/// switch: the layer never renders that choice there.
///
/// Since 2026-12-11, the upscaler's and frame generator's choices are one maker's
/// for that maker's card ([`Card`]): DLSS on an NVIDIA card only; on an
/// NVIDIA card, FSR only where DLSS cannot do that job (a GTX card's
/// upscaling, an RTX 20 or 30 card's frame generation), so those cards keep
/// it. The layer's own (MVFG) and DittoSR are no maker's and stay.
pub(super) fn hidden_choice(def: &cmac_game::settings::Setting, index: usize, set: usize, series_s: bool, card: Card) -> bool {
    let native_on_s = series_s
        && matches!(def.target, Target::UpscalerScale)
        && pick(index).is_some_and(|i| def.choices.get(i).is_some_and(|c| c.value >= 0.98));
    let other_makers = matches!(def.target, Target::Upscaler | Target::FrameGenerator)
        && pick(index).and_then(|i| def.choices.get(i)).is_some_and(|c| match c.text {
            "dlss" => !card.nvidia,
            // (FSR's frame generation is offered on no card since 2026-12-22;
            // reachable by `CMAC_FRAME_GENERATOR=fsr` or the file alone.)
            "fsr" => !matches!(def.target, Target::Upscaler) || (card.nvidia && card.dlss_upscales),
            // Mud-Vision in GDFG's place on an AMD card (2026-12-30; GDFG is the default
            // there): Mud-Vision there and on no other card; GDFG on every other card as before,
            // and on an AMD card only where the file or a variable set it (it still runs:
            // `CMAC_FRAME_GENERATOR=gdfg`, an older file's `gdfg`).
            "mud-vision" => !card.amd,
            "gdfg" => matches!(def.target, Target::FrameGenerator) && card.amd,
            _ => false,
        });
    index != set && (native_on_s || other_makers)
}

/// What the run's card can do, for the choices [`hidden_choice`] offers
/// (2026-12-11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Card {
    /// An NVIDIA card.
    pub(super) nvidia: bool,
    /// DLSS can upscale here.
    pub(super) dlss_upscales: bool,
    /// DLSS frame generation can generate here.
    pub(super) dlss_generates: bool,
    /// An AMD card (vendor 0x1002; 2026-12-30, Mud-Vision's choice).
    pub(super) amd: bool,
}

impl Card {
    /// The run's card, as the GPU layer knows it.
    pub(super) fn now() -> Card {
        let nvidia = cmac_gpu::card_is_nvidia();
        Card {
            nvidia,
            dlss_upscales: nvidia && cmac_gpu::dlss::dlss_can_upscale(),
            dlss_generates: nvidia && cmac_gpu::dlssfg::dlss_generates(),
            amd: !nvidia && cmac_gpu::amd_speed::amd(),
        }
    }
}

/// The choices of option `o` the menu offers, as [`index`] counts, in the order they are
/// shown (the default first, but where levels lie on both sides of it): all but those
/// [`hidden_choice`] leaves out.
pub(super) fn offered(s: &State, o: usize) -> Vec<usize> {
    let opt = &s.opts[o];
    let series_s = crate::console::current() == crate::console::Console::SeriesS;
    offered_of(opt.def, index(opt.wanted), series_s, Card::now())
}

/// [`offered`] for a setting, the choice set and the run's console.
fn offered_of(def: &cmac_game::settings::Setting, set: usize, series_s: bool, card: Card) -> Vec<usize> {
    // The texture detail: from the coarsest to the finest, its default in the middle, in the place
    // of the file's `full`, which is the same (and is the place where the file says it).
    if def.target == Target::TextureDetail {
        let place = |(n, c): (usize, &cmac_game::settings::Choice)| if c.value == 0.0 && set != n + 1 { 0 } else { n + 1 };
        return def.choices.iter().enumerate().map(place).collect();
    }
    // (The default, then Off on the left and On on the right: 2026-12-26.)
    let words: Vec<&str> = def.choices.iter().map(|c| c.text).collect();
    let order = mudskipper_menu::order::off_first(&words, "off", "on", "auto");
    std::iter::once(0).chain(order.into_iter().map(|n| n + 1)).filter(|&i| !hidden_choice(def, i, set, series_s, card)).collect()
}

/// The choice after `from` (`forward`) or before it among `offered`, going round; `from`
/// itself where it is alone or none is offered. A `from` that is not offered counts as
/// the first.
pub(super) fn step_offered(offered: &[usize], from: usize, forward: bool) -> usize {
    let n = offered.len();
    if n == 0 {
        return from;
    }
    let at = offered.iter().position(|&i| i == from).unwrap_or(0);
    offered[if forward { (at + 1) % n } else { (at + n - 1) % n }]
}

#[cfg(test)]
#[test]
fn the_texture_detail_goes_from_two_down_to_two_up_with_the_default_between() {
    let def = cmac_game::settings::SETTINGS.iter().find(|s| s.key == "texture_detail").expect("the texture detail");
    let card = Card { nvidia: true, dlss_upscales: true, dlss_generates: true, amd: false };
    let words = |set: usize| -> Vec<&str> {
        offered_of(def, set, false, card).iter().map(|&i| pick(i).map_or("default", |c| def.choices[c].text)).collect()
    };
    let at = |text: &str| index(def.choices.iter().position(|c| c.text == text));
    let row = ["2 levels down", "1 level down", "default", "1 level up", "2 levels up"];
    for set in [0, at("1 level down"), at("2 levels up")] {
        assert_eq!(words(set), row);
    }
    // An older file's word for the default stands in its place.
    assert_eq!(words(at("full")), ["2 levels down", "1 level down", "full", "1 level up", "2 levels up"]);
}

#[cfg(test)]
#[test]
fn native_is_not_offered_on_a_series_s_unless_it_is_set() {
    let def = cmac_game::settings::SETTINGS.iter().find(|s| s.key == "upscaler_mode").expect("the upscaler mode");
    let native = index(def.choices.iter().position(|c| c.value >= 0.98));
    assert_ne!(native, 0, "the row has a native choice");
    let all: Vec<usize> = (0..=def.choices.len()).collect();
    // Series X: every choice. Series S: all but native.
    // (An NVIDIA card where DLSS cannot answer yet offers every maker's
    // choice: 2026-12-11.)
    let card = Card { nvidia: true, dlss_upscales: false, dlss_generates: false, amd: false };
    assert_eq!(offered_of(def, 0, false, card), all);
    let on_s = offered_of(def, 0, true, card);
    assert_eq!(on_s.len(), all.len() - 1);
    assert!(!on_s.contains(&native) && on_s.contains(&0));
    // Set to native by the file: shown until another is chosen.
    assert_eq!(offered_of(def, native, true, card), all);
    // Stepping goes round the offered ones and passes native over.
    let mut at = 0;
    for _ in 0..on_s.len() {
        at = step_offered(&on_s, at, true);
        assert_ne!(at, native);
    }
    assert_eq!(at, 0, "once round");
    assert_eq!(step_offered(&on_s, 0, false), *on_s.last().unwrap());
    assert_eq!(step_offered(&[], 3, true), 3);
    // No other row loses a choice (the frame generator loses FSR's on every card since 2026-12-22;
    // the texture detail's default and `full` are one place since 2026-12-30).
    for other in cmac_game::settings::SETTINGS.iter().filter(|s| !["upscaler_mode", "frame_generator", "texture_detail"].contains(&s.key)) {
        assert_eq!(offered_of(other, 0, true, card).len(), other.choices.len() + 1, "{}", other.key);
    }
}

/// Each card maker's upscaler and frame generator for that maker's card
/// (2026-12-11).
#[cfg(test)]
#[test]
fn each_makers_choices_are_offered_on_that_makers_card() {
    let def = |key: &str| cmac_game::settings::SETTINGS.iter().find(|s| s.key == key).expect(key);
    let has = |key: &str, card: Card, word: &str| {
        let d = def(key);
        offered_of(d, 0, false, card).iter().any(|&i| pick(i).and_then(|c| d.choices.get(c)).is_some_and(|c| c.text == word))
    };
    let rtx_50 = Card { nvidia: true, dlss_upscales: true, dlss_generates: true, amd: false };
    let rtx_30 = Card { nvidia: true, dlss_upscales: true, dlss_generates: false, amd: false };
    let gtx = Card { nvidia: true, dlss_upscales: false, dlss_generates: false, amd: false };
    let other = Card { nvidia: false, dlss_upscales: false, dlss_generates: false, amd: false };
    let amd = Card { nvidia: false, dlss_upscales: false, dlss_generates: false, amd: true };
    for key in ["upscaler", "frame_generator"] {
        // DLSS on an NVIDIA card only.
        assert!(has(key, rtx_50, "dlss") && has(key, gtx, "dlss"), "{key}");
        assert!(!has(key, other, "dlss"), "{key}");
        // FSR on an RTX 40 or 50 card: neither.
        assert!(!has(key, rtx_50, "fsr"), "{key}");
    }
    // FSR upscales on an AMD and a GTX card; its frame generation is offered on none (2026-12-22),
    // GDFG on every card but AMD's, where Mud-Vision takes its place (2026-12-30).
    assert!(has("upscaler", other, "fsr") && has("upscaler", gtx, "fsr") && has("upscaler", amd, "fsr"));
    for card in [rtx_50, rtx_30, gtx, other, amd] {
        assert!(!has("frame_generator", card, "fsr"), "{card:?}");
        assert_eq!(has("frame_generator", card, "gdfg"), !card.amd, "{card:?}");
        assert_eq!(has("frame_generator", card, "mud-vision"), card.amd, "{card:?}");
    }
    // Every other card's frame generator row as it was before Mud-Vision, word for word; AMD's
    // with Mud-Vision in GDFG's place.
    let words = |card: Card| {
        let d = def("frame_generator");
        offered_of(d, 0, false, card).iter().map(|&i| pick(i).map_or("default", |c| d.choices[c].text)).collect::<Vec<_>>()
    };
    for card in [rtx_50, rtx_30, gtx] {
        assert_eq!(words(card), ["default", "dlss", "mvfg", "ditto", "gdfg"], "{card:?}");
    }
    assert_eq!(words(other), ["default", "mvfg", "ditto", "gdfg"]);
    assert_eq!(words(amd), ["default", "mvfg", "ditto", "mud-vision"]);
    // An AMD card's file or variable that says gdfg: shown (and run) until another is chosen.
    let fg = def("frame_generator");
    let gdfg = index(fg.choices.iter().position(|c| c.text == "gdfg"));
    assert!(offered_of(fg, gdfg, false, amd).contains(&gdfg));
    // The upscaler's choices are the same on an AMD card as on another maker's.
    let up = def("upscaler");
    assert_eq!(offered_of(up, 0, false, amd), offered_of(up, 0, false, other));
    // An RTX 20 or 30 card: DLSS upscales.
    assert!(!has("upscaler", rtx_30, "fsr"));
    // A frame generator of FSR set in the file stays shown until another is chosen.
    let fg = def("frame_generator");
    let fsr_fg = index(fg.choices.iter().position(|c| c.text == "fsr"));
    assert!(offered_of(fg, fsr_fg, false, other).contains(&fsr_fg));
    // The choice set in the file stays shown.
    let up = def("upscaler");
    let fsr = index(up.choices.iter().position(|c| c.text == "fsr"));
    assert!(offered_of(up, fsr, false, rtx_50).contains(&fsr));
}

/// Whether the menu is shown (the map's mouse stays out of the way while it is).
pub fn is_open() -> bool {
    super::menu_open()
}

fn nearest_sens_idx(sens: f32) -> usize {
    SENS_STEPS
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            ((*a - sens).abs())
                .partial_cmp(&((*b - sens).abs()))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map_or(4, |(i, _)| i)
}

/// How long every key must be up after the import's file dialog closed.
const DIALOG_RELEASE: Duration = Duration::from_millis(300);

/// One poll while the menu waits for the keys to come up after the file
/// dialog: the deadline to keep waiting for, or `None` when it is over. A key
/// down (the dialog's Enter, Esc, a click) puts the deadline off again.
fn release_step(until: Instant, now: Instant, anything: bool) -> Option<Instant> {
    if anything {
        Some(now + DIALOG_RELEASE)
    } else if now >= until {
        None
    } else {
        Some(until)
    }
}

/// Bounded variant of [`release_step`]: caps the post-dialog wait at
/// `started + SWALLOW_MAX` so a stuck key cannot wedge input indefinitely.
fn release_step_bounded(started: Instant, until: Instant, now: Instant, anything: bool) -> Option<Instant> {
    let cap = started + SWALLOW_MAX;
    if now >= cap {
        return None;
    }
    release_step(until.min(cap), now, anything).map(|next| next.min(cap))
}

/// Advances the post-close swallow state when the menu is closed.
/// Returns `(block_title, expired_while_held)` and clears `swallow` once
/// released or past [`SWALLOW_MAX`].
fn post_close_step(
    swallow: &mut Option<Swallow>,
    held: u32,
    pad_buttons: u32,
    raw_vks: &[u8],
    now: Instant,
) -> (bool, bool) {
    let Some(sw) = swallow.as_ref() else {
        return (false, false);
    };
    if sw.active(held, pad_buttons, raw_vks, now) {
        return (true, false);
    }
    let expired_while_held = sw.any_held(held, pad_buttons, raw_vks);
    *swallow = None;
    (false, expired_while_held)
}

/// The menu's share of a poll of the input: `held` menu actions, `pad_buttons`
/// (OR of digital button bitmasks across connected pads, excluding analog
/// stick/trigger drift), and `raw_vks` (currently held keyboard virtual keys).
/// Returns true if the title is to get no input from this poll.
pub fn input_with_state(held: u32, pad_buttons: u32, raw_vks: &[u8]) -> bool {
    let mut guard = state();
    let Some(s) = guard.as_mut() else {
        return false;
    };
    let now = Instant::now();
    // What waits to be written is, once nothing changed for a moment
    // (2026-12-22, `SAVE_AFTER`); at every poll, the menu open or not.
    let due = |at: Option<Instant>| at.is_some_and(|at| now >= at);
    if due(s.menu.unsaved) || due(s.menu.unsaved_own) {
        flush(s);
    }
    s.menu.last_pad_buttons = pad_buttons;
    // The keys pressed since the last poll, for a typed value (2026-12-12,
    // the typed frame-rate cap, `look::type_key`).
    let fresh: Vec<u8> = raw_vks.iter().copied().filter(|vk| !s.menu.last_vks.contains(vk)).collect();
    s.menu.last_vks.clear();
    s.menu.last_vks.extend_from_slice(raw_vks);
    // The settings import's file dialog ran on a thread of its own: take its
    // result, and give the title and the menu nothing while it is open.
    if let Some(result) = share::take_picked() {
        let note = share::finish_pick(s, result);
        // An import's values are one write, at its end (2026-12-22).
        flush(s);
        s.menu.note = Some(note);
        s.menu.held = held;
        s.menu.dialog_release = Some((now, now + DIALOG_RELEASE));
        if s.menu.open {
            show(s);
        }
        return true;
    }
    if share::picking() {
        s.menu.held = held;
        return true;
    }
    if let Some((started, until)) = s.menu.dialog_release {
        let dialog_held = held != 0 || pad_buttons != 0 || !raw_vks.is_empty();
        s.menu.dialog_release = release_step_bounded(started, until, now, dialog_held).map(|next| (started, next));
        // The wait can end by the cap with a key still down: remember it as
        // held, so the next poll does not take it for a fresh press.
        s.menu.held = held;
        return true;
    }
    // While listening for a keybind press, capture the next keyboard key.
    if s.menu.open
        && let Some(mut rb) = s.menu.rebind
    {
        // F1 binding capture is modal. Drop wheel and left clicks here so
        // they cannot land on other settings after capture (2026-12-18).
        let _ = take_mouse();
        if rb.wait_release {
            let _ = mouse::take_rebind_mouse_vk();
            if (held & CONFIRM) == 0 && raw_vks.is_empty() {
                rb.wait_release = false;
                s.menu.rebind = Some(rb);
            }
            s.menu.held = held;
            return true;
        }
        // Prefer a side/middle mouse button click or non-modifier keyboard key
        // if multiple keys are held at once, while still allowing standalone
        // Shift / Ctrl / Alt bindings.
        let is_modifier = |vk: u8| matches!(vk, 0x10..=0x12 | 0xA0..=0xA5);
        // Both menu keys and controller Back cancel capture. A controller
        // user can leave without having to reach a keyboard (2026-12-18).
        let key_vk = if held & (BACK | TOGGLE) != 0 {
            Some(0x1B)
        } else {
            mouse::take_rebind_mouse_vk()
                .or_else(|| raw_vks.iter().copied().find(|&vk| !is_modifier(vk)))
                .or_else(|| raw_vks.first().copied())
        };
        if let Some(vk) = key_vk {
            s.menu.rebind = None;
            mouse::set_capturing_rebind(false);
            s.menu.rebind_swallow = Some(Swallow::start(held, pad_buttons, raw_vks, now));
            s.menu.held = held;
            let meta = mouse::CONTROLS[rb.control_idx];
            if vk == 0x1B {
                s.menu.note = None;
            } else if vk == 0x2E {
                match mouse::clear_control(meta.key) {
                    Ok(path) => {
                        s.menu.note = Some(format!(
                            "Cleared {} (saved to {}).",
                            meta.label,
                            path.file_name().unwrap_or_default().to_string_lossy()
                        ));
                    }
                    Err(e) => {
                        s.menu.note = Some(format!("Cleared {} (save failed: {e}).", meta.label));
                    }
                }
            } else {
                match mouse::rebind_control(meta.key, vk) {
                    Ok((name, path)) => {
                        println!(
                            "controls       rebound {} -> {} (written to {})",
                            meta.key,
                            name,
                            path.display()
                        );
                        s.menu.note = Some(format!(
                            "Bound {} -> {name} (saved to {}).",
                            meta.label,
                            path.file_name().unwrap_or_default().to_string_lossy()
                        ));
                    }
                    Err(e) => {
                        s.menu.note = Some(format!(
                            "Bound {} live, but could not save controls.ini ({e}).",
                            meta.label
                        ));
                    }
                }
            }
            show(s);
        }
        return true;
    }

    if s.menu.open
        && let Some(ref sw) = s.menu.rebind_swallow
    {
        if !sw.active(held, pad_buttons, raw_vks, now) {
            s.menu.rebind_swallow = None;
            s.menu.held = held;
        } else {
            s.menu.held = held;
            return true;
        }
    }

    // The first start's question (`super::recommend::offer`): shown once the
    // title polls its input, what is held now not taken as a press.
    if s.menu.prompt_due && !s.menu.open {
        s.menu.prompt_due = false;
        if super::recommend::open(s, true) {
            s.menu.open = true;
            super::set_menu_open(true);
            // (2026-12-22, at the merge: as at the F1 opening below; without it a player who had
            // touched a controller could be shown no pointer on the question.)
            #[cfg(windows)]
            mouse::on_settings_opened();
            s.menu.swallow = None;
            s.menu.held = held;
            // (The look starts afresh at each opening: 2026-12-09.)
            super::look::opened(s);
            show(s);
            return true;
        }
    }

    let pressed = held & !s.menu.held;
    s.menu.held = held;
    if pressed & FIRST_PERSON != 0
        && let Some(o) = s.opts.iter().position(|o| o.def.target == Target::FirstPerson)
    {
        // Its choices are off, on.
        change(s, o, Some(usize::from(!crate::firstperson::on())));
        if s.menu.open {
            show(s);
        }
    }
    if pressed & TOGGLE != 0 {
        if s.menu.open {
            // With changes that wait for a restart the menu asks first,
            // restart now or later; F1 again is "later" (2026-12-09).
            if super::look::may_close(s) {
                close(s);
            } else {
                super::sheet::awards::leave();
                show(s);
            }
        } else {
            s.menu.open = true;
            super::set_menu_open(true);
            #[cfg(windows)]
            mouse::on_settings_opened();
            s.menu.swallow = None;
            // The page list has the keys and every group is closed at each
            // opening; what waits for a restart now is noted (2026-12-09).
            super::look::opened(s);
            super::sheet::awards::from_toast();
            show(s);
        }
        return true;
    }
    if !s.menu.open {
        super::look::hint(s, now);
    }
    // Clicks and the wheel on the open menu (2026-12-09), taken as the keys
    // would act; none go to the title.
    // (The achievements' page takes them first while it is open: 2026-12-22.)
    let (clicks, notches) = super::sheet::awards::mouse(s, take_mouse());
    if s.menu.open && s.menu.review.is_none() && !classic(s) && (!clicks.is_empty() || notches != 0) {
        for (x, y, w, h) in clicks {
            super::look::click(s, x, y, w, h);
            // A double click can start a binding. Stop here so extra clicks,
            // wheel steps and navigation cannot move its row (2026-12-18).
            if s.menu.rebind.is_some() {
                show(s);
                return true;
            }
        }
        super::look::wheel(s, notches);
        if s.menu.open {
            show(s);
        }
    }
    if !s.menu.open {
        // A closing picture that outlived its fade's limit is taken away here too (the
        // painter does it itself at a present; 2026-12-22, `super::sheet`).
        if super::sheet::overdue(now) {
            overlay::hide();
        }
        let snapshot = s.menu.swallow.as_ref().map(|sw| (sw.actions, sw.pad_buttons));
        let (block, expired_while_held) = post_close_step(&mut s.menu.swallow, held, pad_buttons, raw_vks, now);
        if expired_while_held && let Some((actions, sw_pad)) = snapshot {
            tracing::warn!(
                actions = held & actions,
                pad_buttons = pad_buttons & sw_pad,
                "settings menu: post-close input swallow expired after {} ms with closing input still held",
                SWALLOW_MAX.as_millis()
            );
        }
        return block;
    }
    // A number being typed (the typed frame-rate cap, 2026-12-12): the digits
    // and Backspace go to it; Enter and Esc come as the menu's own presses
    // below (`look::act_on` takes or drops what was typed).
    if super::look::typing(s) && s.menu.review.is_none() {
        let mut typed = false;
        for vk in &fresh {
            typed |= super::look::type_key(s, *vk);
        }
        if typed {
            show(s);
        }
    }
    let mut act = pressed;
    match s.menu.repeat {
        _ if pressed & DIRECTIONS != 0 => {
            let d = pressed & DIRECTIONS;
            s.menu.repeat = Some((d & d.wrapping_neg(), now + REPEAT_AFTER));
            s.menu.repeat_from = Some(now + REPEAT_AFTER);
        }
        Some((d, _)) if held & d == 0 => s.menu.repeat = None,
        Some((d, at)) if now >= at => {
            act |= d;
            let since = s.menu.repeat_from.map_or(Duration::ZERO, |t| now.saturating_duration_since(t));
            s.menu.repeat = Some((d, now + repeat_every(since)));
        }
        _ => {}
    }
    // The animated painter lights the caps of the keys held and learns what acted
    // (2026-12-22, `super::sheet`); it shows nothing of its own while another look is up.
    // (Before it, the keys that are no action: the search's, 2026-12-22.)
    let shown_again = super::look::keys(s, &fresh, raw_vks, &mut act);
    super::sheet::keys(super::look::shown_keys(s, held), act, now);
    if act != 0 {
        act_on(s, act);
    }
    // A second after a change that applied at once, the frame rate is read again for the
    // toast's "+N FPS" (the Performance tab's own figure).
    if super::sheet::fps_due(now) {
        super::sheet::fps_now(super::look::fps());
    }
    // (2026-12-11, round 3 upstream sync: upstream #3649, Youness El Alami,
    // 8351b169, draws the menu again when the playtime's minute turns; this
    // tree's Performance tab is still drawn again once a second.)
    if s.menu.open && (act != 0 || shown_again || super::sheet::fell() || s.menu.playtime != crate::playtime::minutes(now)) {
        show(s);
    } else if act == 0 && super::perftab::due() && super::look::on_performance(s) {
        // The Performance tab's figures, drawn again once a second while it shows.
        show(s);
    }
    true
}

pub(super) fn close(s: &mut State) {
    // Nothing waits past the menu's closing (2026-12-22, `SAVE_AFTER`).
    flush(s);
    s.menu.open = false;
    s.menu.review = None;
    s.menu.look.choosing = None;
    // (What was being typed is dropped: 2026-12-12, the typed frame-rate cap.)
    s.menu.look.typing = None;
    super::set_menu_open(false);
    s.menu.edit = None;
    s.menu.rebind = None;
    s.menu.rebind_swallow = None;
    s.menu.dialog_release = None;
    mouse::set_capturing_rebind(false);
    s.menu.repeat = None;
    s.menu.note = None;
    s.menu.swallow = Some(Swallow::start(
        s.menu.held,
        s.menu.last_pad_buttons,
        &s.menu.last_vks,
        Instant::now(),
    ));
    // The input is back with the game at once (above); only the animated painter's picture
    // may fade out, and takes itself away after (2026-12-22, `super::sheet::close`).
    if !super::sheet::close(Instant::now()) {
        overlay::hide();
    }
}

fn keep_cursor_in_view(s: &mut State) {
    let page = s.menu.page;
    let at = s.menu.cursor[page];
    let top = &mut s.menu.top[page];
    if at < *top {
        *top = at;
    } else if at >= *top + VISIBLE {
        *top = at + 1 - VISIBLE;
    }
}

fn act_on(s: &mut State, act: u32) {
    if super::sheet::awards::act_on(s, act) {
        return;
    }
    if s.menu.review.is_some() {
        super::recommend::act_on(s, act);
        return;
    }
    if !classic(s) {
        super::look::act_on(s, act);
        return;
    }
    let page = s.menu.page;
    if page == TAB_CONTROLS {
        act_on_controls(s, act);
        return;
    }
    let list = on_page(s, page);
    let at = s.menu.cursor[page].min(list.len().saturating_sub(1));
    let Some(&o) = list.get(at) else { return };
    s.menu.note = None;

    if o == EXPORT_ROW && act & CONFIRM != 0 {
        // (The two files are as the export is: 2026-12-22, `SAVE_AFTER`.)
        flush(s);
        s.menu.note = Some(share::export(s));
        return;
    }
    if o == IMPORT_ROW && act & CONFIRM != 0 {
        s.menu.note = Some(share::start_import(s));
        return;
    }
    if o == RECOMMEND_ROW && act & CONFIRM != 0 {
        super::recommend::open(s, false);
        return;
    }
    if let Some(e) = s.menu.edit.filter(|_| !special(o)) {
        // Past the choices the menu leaves out.
        let offered = offered(s, o);
        if act & (UP | LEFT) != 0 {
            s.menu.edit = Some(step_offered(&offered, e, false));
        } else if act & (DOWN | RIGHT) != 0 {
            s.menu.edit = Some(step_offered(&offered, e, true));
        } else if act & CONFIRM != 0 {
            s.menu.edit = None;
            change(s, o, pick(e));
        } else if act & BACK != 0 {
            s.menu.edit = None;
        }
        return;
    }
    if act & UP != 0 {
        s.menu.cursor[page] = (at + list.len() - 1) % list.len();
    } else if act & DOWN != 0 {
        s.menu.cursor[page] = (at + 1) % list.len();
    } else if act & (LEFT | PREV_PAGE) != 0 {
        s.menu.page = (page + PAGE_COUNT - 1) % PAGE_COUNT;
    } else if act & (RIGHT | NEXT_PAGE) != 0 {
        s.menu.page = (page + 1) % PAGE_COUNT;
    } else if act & CONFIRM != 0 && !special(o) {
        match s.opts[o].def.env.filter(|_| s.opts[o].env.is_some()) {
            Some(var) => {
                s.menu.note = Some(cmac_core::i18n::format("menu.note.fixed_by_env", &[&var]));
            }
            None => s.menu.edit = Some(index(s.opts[o].wanted)),
        }
    } else if act & BACK != 0 {
        close(s);
        return;
    }
    keep_cursor_in_view(s);
}

fn control_choice_count(row: ControlRow) -> usize {
    match row {
        ControlRow::Enabled
        | ControlRow::InvertY
        | ControlRow::WheelInvert
        | ControlRow::KeyboardDriving
        | ControlRow::ResetDefaults => 2,
        ControlRow::VehicleAutoCenter | ControlRow::Profile => 3,
        ControlRow::Sensitivity => SENS_STEPS.len(),
        ControlRow::Bind(_) => 0,
    }
}

fn control_current_edit_idx(row: ControlRow) -> usize {
    match row {
        ControlRow::Profile => mouse::Profile::ALL
            .iter()
            .position(|&p| p == mouse::profile())
            .unwrap_or(0),
        ControlRow::Enabled => usize::from(mouse::live_enabled()),
        ControlRow::Sensitivity => nearest_sens_idx(mouse::look_sensitivity()),
        ControlRow::InvertY => usize::from(mouse::look_invert_y()),
        ControlRow::WheelInvert => usize::from(mouse::wheel_invert()),
        ControlRow::VehicleAutoCenter => match mouse::vehicle_auto_center_mode() {
            mouse::AutoCenterMode::Off => 0,
            mouse::AutoCenterMode::Auto => 1,
            mouse::AutoCenterMode::On => 2,
        },
        ControlRow::KeyboardDriving => usize::from(mouse::keyboard_driving_wanted()),
        ControlRow::ResetDefaults => 0,
        ControlRow::Bind(_) => 0,
    }
}

fn control_edit_choice_text(row: ControlRow, idx: usize) -> String {
    match row {
        ControlRow::Profile => mouse::Profile::ALL[idx.min(mouse::Profile::ALL.len() - 1)]
            .label()
            .to_owned(),
        ControlRow::Enabled
        | ControlRow::InvertY
        | ControlRow::WheelInvert => {
            if idx == 0 {
                "off".to_owned()
            } else {
                "on".to_owned()
            }
        }
        ControlRow::KeyboardDriving => cmac_core::i18n::text(if idx == 0 {
            "menu.choice.off"
        } else {
            "menu.choice.on"
        })
        .to_owned(),
        ControlRow::VehicleAutoCenter => match idx {
            0 => "off".to_owned(),
            1 => "auto (1.5s)".to_owned(),
            _ => "on".to_owned(),
        },
        ControlRow::Sensitivity => format!("{:.2}", SENS_STEPS[idx.min(SENS_STEPS.len() - 1)]),
        ControlRow::ResetDefaults => match idx {
            1 => "Classic PC".to_owned(),
            _ => "cancel".to_owned(),
        },
        ControlRow::Bind(_) => String::new(),
    }
}

fn apply_control_edit(s: &mut State, row: ControlRow, idx: usize) {
    let res = match row {
        ControlRow::Profile => {
            let p = mouse::Profile::ALL[idx.min(mouse::Profile::ALL.len() - 1)];
            if p == mouse::profile() {
                return;
            }
            mouse::set_profile(p).map(|path| {
                format!(
                    "Controls profile -> {} ({}){}",
                    p.label(),
                    path.file_name().unwrap_or_default().to_string_lossy(),
                    if p == mouse::Profile::Custom {
                        ": bindings kept."
                    } else {
                        ": all bindings replaced."
                    }
                )
            })
        }
        ControlRow::Enabled => {
            let on = idx != 0;
            mouse::set_live_enabled(on).map(|p| {
                format!(
                    "Mouse & keyboard -> {} ({})",
                    if on { "on" } else { "off" },
                    p.file_name().unwrap_or_default().to_string_lossy()
                )
            })
        }
        ControlRow::Sensitivity => {
            let sens = SENS_STEPS[idx.min(SENS_STEPS.len() - 1)];
            mouse::set_sensitivity(sens).map(|p| {
                format!(
                    "Mouse sensitivity -> {sens:.2} ({})",
                    p.file_name().unwrap_or_default().to_string_lossy()
                )
            })
        }
        ControlRow::InvertY => {
            let on = idx != 0;
            mouse::set_invert_y(on).map(|p| {
                format!(
                    "Invert mouse Y -> {} ({})",
                    if on { "on" } else { "off" },
                    p.file_name().unwrap_or_default().to_string_lossy()
                )
            })
        }
        ControlRow::WheelInvert => {
            let on = idx != 0;
            mouse::set_wheel_invert(on).map(|p| {
                format!(
                    "Invert wheel scroll -> {} ({})",
                    if on { "on" } else { "off" },
                    p.file_name().unwrap_or_default().to_string_lossy()
                )
            })
        }
        ControlRow::VehicleAutoCenter => {
            let mode = match idx {
                0 => mouse::AutoCenterMode::Off,
                1 => mouse::AutoCenterMode::Auto,
                _ => mouse::AutoCenterMode::On,
            };
            mouse::set_vehicle_auto_center_mode(mode).map(|p| {
                format!(
                    "Vehicle auto-center -> {} ({})",
                    mode.as_str(),
                    p.file_name().unwrap_or_default().to_string_lossy()
                )
            })
        }
        ControlRow::KeyboardDriving => {
            let on = idx != 0;
            mouse::set_keyboard_driving(on).map(|p| {
                let value = cmac_core::i18n::text(if on { "menu.choice.on" } else { "menu.choice.off" });
                let file = p.file_name().unwrap_or_default().to_string_lossy();
                cmac_core::i18n::format(
                    "controls.saved.keyboard_driving",
                    &[&value, &file],
                )
            })
        }
        ControlRow::ResetDefaults => match idx {
            1 => mouse::reset_defaults().map(|p| {
                format!(
                    "Reset all controls to Classic PC defaults ({}).",
                    p.file_name().unwrap_or_default().to_string_lossy()
                )
            }),
            _ => return,
        },
        ControlRow::Bind(_) => return,
    };
    match res {
        Ok(msg) => {
            println!("controls       menu: {msg}");
            s.menu.note = Some(msg);
        }
        Err(e) => {
            s.menu.note = Some(format!(
                "Applied live, but failed to save controls.ini ({e})."
            ));
        }
    }
}

// 2026-12-18: only the legacy menu can initiate a rebind.
pub(super) fn begin_rebind(s: &mut State, control_idx: usize) {
    mouse::set_capturing_rebind(true);
    s.menu.rebind = Some(Rebind { control_idx, wait_release: true });
    s.menu.repeat = None;
    s.menu.note = Some(cmac_core::i18n::text("controls.capture").to_owned());
}

fn act_on_controls(s: &mut State, act: u32) {
    let rows = control_rows();
    let at = s.menu.cursor[TAB_CONTROLS].min(rows.len().saturating_sub(1));
    let Some(&cur) = rows.get(at) else { return };
    s.menu.note = None;

    if let Some(e) = s.menu.edit {
        let n = control_choice_count(cur);
        if act & (UP | LEFT) != 0 {
            s.menu.edit = Some((e + n - 1) % n);
        } else if act & (DOWN | RIGHT) != 0 {
            s.menu.edit = Some((e + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.edit = None;
            apply_control_edit(s, cur, e);
        } else if act & BACK != 0 {
            s.menu.edit = None;
        }
        return;
    }

    if act & UP != 0 {
        s.menu.cursor[TAB_CONTROLS] = (at + rows.len() - 1) % rows.len();
    } else if act & DOWN != 0 {
        s.menu.cursor[TAB_CONTROLS] = (at + 1) % rows.len();
    } else if act & (LEFT | PREV_PAGE) != 0 {
        s.menu.page = (TAB_CONTROLS + PAGE_COUNT - 1) % PAGE_COUNT;
    } else if act & (RIGHT | NEXT_PAGE) != 0 {
        s.menu.page = (TAB_CONTROLS + 1) % PAGE_COUNT;
    } else if act & CONFIRM != 0 {
        match cur {
            ControlRow::Enabled if mouse::controls_mode() == mouse::ControlsMode::Pad => {
                s.menu.note = Some(
                    "Fixed by CMAC_CONTROLS=pad in the environment: not changed here.".to_owned(),
                );
            }
            ControlRow::Bind(control_idx) => begin_rebind(s, control_idx),
            _ => {
                s.menu.edit = Some(control_current_edit_idx(cur));
            }
        }
    } else if act & BACK != 0 {
        close(s);
        return;
    }
    keep_cursor_in_view(s);
}

/// The file's value of option `o` becomes `to`: written to the file after a
/// short pause (2026-12-22, [`flush`]; at once with the menu closed), and
/// given to the title at once or at the next start.
/// The menu's own file's key of the typed frame-rate cap (2026-12-12).
pub(super) const TYPED_CAP_KEY: &str = "frame_cap_typed";
/// The caps that can be typed, in frames a second: from the lowest of the cap's choices
/// to 500, under the title's own "no limit" of 1000 or more.
pub(super) const TYPED_CAPS: std::ops::RangeInclusive<u32> = 20..=500;

/// A typed cap's text as a cap, if it is one ([`TYPED_CAPS`]).
pub(super) fn typed_cap_of(text: &str) -> Option<u32> {
    text.trim().parse::<u32>().ok().filter(|cap| TYPED_CAPS.contains(cap))
}

/// The frame-rate cap typed in the menu (`None`: off, the cap's choice
/// applies), kept in the menu's own file and given to the title as a change
/// of the cap's would be: at once where the settings manager's update is
/// hooked (2026-12-12, [`TYPED_CAP_KEY`]). Refused while `CMAC_FRAME_RATE`
/// fixes the cap.
pub(super) fn set_typed_cap(s: &mut State, cap: Option<u32>) {
    let Some(o) = s.opts.iter().position(|o| o.def.key == "frame_rate") else { return };
    if let Some(var) = s.opts[o].def.env.filter(|_| s.opts[o].env.is_some()) {
        s.menu.note = Some(cmac_core::i18n::format("menu.note.fixed_by_env", &[&var]));
        return;
    }
    let to = cap.filter(|c| TYPED_CAPS.contains(c));
    if s.opts[o].typed == to.map(f64::from) {
        return;
    }
    s.opts[o].typed = to.map(f64::from);
    set_value(s, TYPED_CAP_KEY, to.map(|c| c.to_string()).as_deref());
    let opt = &mut s.opts[o];
    let when = match opt.when(s.live) {
        When::Now | When::Reset => {
            // The same choice again: the apply writes [`super::Opt::written`],
            // the typed cap over it.
            opt.queued = Some(opt.wanted);
            QUEUED.store(true, std::sync::atomic::Ordering::Release);
            "at once".to_owned()
        }
        When::Start(why) => format!("at the next start ({why})"),
    };
    println!(
        "settings       menu: frame_rate typed cap -> {}, {when}",
        to.map_or_else(|| "off (the cap's choice)".to_owned(), |c| format!("{c} frames a second"))
    );
}

pub(super) fn change(s: &mut State, o: usize, to: Pick) {
    let opt = &mut s.opts[o];
    if opt.wanted == to {
        return;
    }
    let (was, was_pick, def) = (opt.text(opt.wanted), opt.wanted, opt.def);
    opt.wanted = to;
    let text = to.map_or("default", |i| def.choices[i].text);
    s.file.set(def.key, text, def.page);
    // Not written here since 2026-12-22 (the F1 plan's step 3; it was, at
    // every step of a row and for each level of a graphics preset): [`flush`]
    // writes once nothing changed for `SAVE_AFTER`, and before the menu
    // closes. `outer`: no write waited, so this is not one of a preset's levels.
    let outer = s.menu.unsaved.replace(Instant::now() + SAVE_AFTER).is_none();
    let opt = &mut s.opts[o];
    let when = match opt.when(s.live) {
        w @ (When::Now | When::Reset) if !def.target.in_block() => {
            opt.running = to;
            super::ours(def.target, to.map(|i| def.choices[i].value));
            if w == When::Now {
                "at once, by the layer"
            } else {
                "at the title's frame reset, which the layer asks for"
            }
            .to_owned()
        }
        w @ (When::Now | When::Reset) => {
            opt.queued = Some(to);
            QUEUED.store(true, std::sync::atomic::Ordering::Release);
            if w == When::Now {
                "at once"
            } else {
                "at once, by the title's frame reset"
            }
            .to_owned()
        }
        When::Start(why) => format!("at the next start ({why})"),
    };
    println!(
        "settings       menu: {} {} -> {}, {when}",
        def.key,
        was,
        opt.text(to)
    );
    // Mud-Vision chosen or left (2026-12-30, AMD only): its frame generation and its switch.
    if def.target == Target::FrameGenerator {
        super::mud_vision_changed(s, was_pick, to, def);
    }
    // A graphics preset changes the levels it covers, each as the menu
    // would (default: the console's own levels).
    if def.target == Target::GraphicsPreset {
        let name = |p: Pick| p.map(|i| def.choices[i].text);
        super::lmb_presets::switched(s, name(was_pick), name(to));
        let v = to.map_or(2.0, |i| def.choices[i].value);
        for (i, pick) in super::preset_picks(&s.opts, v) {
            if s.opts[i].env.is_none() {
                change(s, i, pick);
            }
        }
    }
    // With the TAA skip asked for (`CMAC_SKIP_GAME_TAA`), an upscaler changed in play
    // sends a TAA left at its default again, so it follows the new upscaler.
    if def.target == Target::Upscaler
        && s.live
        && super::skip_game_taa()
        && let Some(taa) = s.opts.iter_mut().find(|opt| opt.def.key == "taa")
        && taa.wanted.is_none()
        && taa.running.is_none()
        && taa.env.is_none()
    {
        taa.queued = Some(None);
        QUEUED.store(true, std::sync::atomic::Ordering::Release);
    }
    // A TAA chosen off is sent again too: whether it holds follows the
    // upscaler (`super::effective_block_value`, 2026-12-21).
    if def.target == Target::Upscaler
        && s.live
        && let Some(taa) = s.opts.iter_mut().find(|opt| opt.def.key == "taa")
        && taa.queued.is_none()
        && taa.written() == Some(0.0)
    {
        taa.queued = Some(taa.running);
        QUEUED.store(true, std::sync::atomic::Ordering::Release);
    }
    // With the menu closed (F7) no closing follows that would write it:
    // written at once, once for a preset with its levels (2026-12-22).
    if outer && !s.menu.open {
        flush(s);
    }
}

/// Words / characters of `text` in lines of at most `width` display columns.
pub(super) fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    let mut col = 0usize;
    let mut is_first_word = true;
    for word in text.split_whitespace() {
        let word_w = cmac_core::i18n::display_width(word);
        let need_space = usize::from(!is_first_word && col > 0);
        if col > 0 && col + need_space + word_w <= width {
            let line = lines.last_mut().expect("one line at least");
            if need_space > 0 {
                line.push(' ');
                col += 1;
            }
            line.push_str(word);
            col += word_w;
        } else if word_w <= width {
            if col > 0 {
                lines.push(String::new());
            }
            let line = lines.last_mut().expect("one line at least");
            line.push_str(word);
            col = word_w;
        } else {
            // Long CJK run or unspaced token: break on char boundaries by display width.
            if col > 0 && need_space > 0 {
                let first_cw = word.chars().next().map_or(1, cmac_core::i18n::char_width);
                if col + 1 + first_cw <= width {
                    lines.last_mut().expect("one line at least").push(' ');
                    col += 1;
                } else {
                    lines.push(String::new());
                    col = 0;
                }
            }
            for ch in word.chars() {
                let cw = cmac_core::i18n::char_width(ch);
                if col > 0 && col + cw > width {
                    lines.push(String::new());
                    col = 0;
                }
                lines.last_mut().expect("one line at least").push(ch);
                col += cw;
            }
        }
        is_first_word = false;
    }
    lines
}

fn span(column: u16, text: impl Into<String>, tone: Tone) -> Span {
    Span {
        column,
        text: text.into(),
        tone,
    }
}

fn row(band: Band, spans: Vec<Span>) -> Row {
    Row { band, spans }
}

fn rule() -> Row {
    row(Band::Rule, Vec::new())
}

fn when_text(when: When) -> (&'static str, Tone) {
    match when {
        When::Now => (cmac_core::i18n::text("menu.when.now"), Tone::Now),
        When::Reset => (cmac_core::i18n::text("menu.when.reset"), Tone::Now),
        When::Start(_) => (cmac_core::i18n::text("menu.when.start"), Tone::Later),
    }
}

/// The launcher's name for the same setting, where it has one of its own: one name in both, in
/// every language (2026-12-30). A start row's key has its `+`.
fn launchers_name(key: &str) -> Option<&'static str> {
    Some(match key {
        "resolution" => "launcher.output.label",
        "frame_rate" => "launcher.cap.label",
        "upscaler" => "launcher.fsr_version.label",
        "upscaler_mode" => "launcher.fsr.label",
        "upscaler_sharpening" => "launcher.sharpen.label",
        "frame_generation" => "launcher.framegen_level.label",
        "graphics_preset" => "launcher.graphics.label",
        "+perf_overlay" => "launcher.perf_overlay.label",
        "+prompts" => "launcher.hub.prompts",
        "+fg_backend" => "launcher.fg_backend.label",
        "+dlss_int8" => "launcher.dlss_int8.label",
        _ => return None,
    })
}

/// The launcher's one or two sentences on the same setting, where they say enough here.
fn launchers_words(key: &str) -> Option<&'static str> {
    Some(match key {
        "resolution" => "launcher.output.short",
        "frame_rate" => "launcher.cap.short",
        "upscaler" => "launcher.fsr_version.short",
        "upscaler_mode" => "launcher.fsr.short",
        "upscaler_sharpening" => "launcher.sharpen.short",
        "frame_generation" => "launcher.framegen_level.short",
        "reflex" => "launcher.reflex.short",
        "antilag2" => "launcher.antilag.short",
        "neural_rendering" => "launcher.neural.short",
        "+ray_tracing" => "launcher.ray_tracing.short",
        "+perf_overlay" => "launcher.perf_overlay.short",
        "+fg_backend" => "launcher.fg_backend.short",
        "+dlss_int8" => "launcher.dlss_int8.short",
        "+xess_fg" => "launcher.xess_fg.short",
        _ => return None,
    })
}

/// What the card says of a row: a short text of its own (`look.short.`), the launcher's, else the
/// first two sentences of its explanation, `about` (2026-12-30: fewer words on a page). With
/// "Show variable names" on, the explanation whole.
pub(super) fn short(key: &str, about: &str) -> String {
    if super::extra::show_vars() {
        return about.to_owned();
    }
    let own = format!("look.short.{}", key.trim_start_matches('+'));
    let said = cmac_core::i18n::lookup(&own).or_else(|| launchers_words(key).and_then(cmac_core::i18n::lookup));
    said.map_or_else(|| brief(about), |said| with_its_keys(key, said))
}

/// The first two sentences of `text`, and any later one that names whose work it is.
fn brief(text: &str) -> String {
    const NAMES: [&str; 4] = ["Beer", "More Better", "vodka", "Unlocker"];
    let mut out = String::new();
    for (n, sentence) in sentences(text).into_iter().enumerate() {
        if n < 2 || NAMES.iter().any(|name| sentence.contains(name)) {
            out.push_str(sentence);
        }
    }
    out.trim_end().to_owned()
}

/// `text` cut after each sentence, the space behind it with it. A full stop after a letter alone
/// ("z. B.") or one of a few short forms ends none, nor one before a small letter.
fn sentences(text: &str) -> Vec<&str> {
    const SHORT: [&str; 9] = ["ca", "np", "tj", "bzw", "etc", "ej", "ex", "min", "max"];
    let mut out = Vec::new();
    let mut from = 0;
    for (at, c) in text.char_indices() {
        let end = at + c.len_utf8();
        let ends = match c {
            '。' | '！' | '？' => true,
            '.' | '!' | '?' => {
                let next = text[end..].strip_prefix(' ').and_then(|rest| rest.chars().next());
                let word = text[..at].rsplit(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
                let lone = word.chars().count() == 1 && word.chars().all(char::is_alphabetic);
                next.is_some_and(|c| !c.is_lowercase()) && !lone && !SHORT.contains(&word)
            }
            _ => false,
        };
        if ends {
            let end = end + usize::from(text[end..].starts_with(' '));
            out.push(&text[from..end]);
            from = end;
        }
    }
    if from < text.len() {
        out.push(&text[from..]);
    }
    out
}

pub(super) fn setting_label(def: &cmac_game::settings::Setting) -> &str {
    let key = format!("setting.{}.label", def.key);
    cmac_core::i18n::lookup(launchers_name(def.key).unwrap_or(&key)).unwrap_or(def.label)
}

/// A name as its row says it: what stands in brackets behind it is said by the card alone
/// (2026-12-30). Beer RR's belongs to the name.
pub(super) fn row_name(name: &str) -> String {
    let at = name.find(" (").or_else(|| name.find('（')).filter(|_| name.ends_with([')', '）']) && !name.starts_with("Beer"));
    name[..at.unwrap_or(name.len())].to_owned()
}

/// A start row's name, by its key without the `+`.
pub(super) fn start_label(key: &str) -> &'static str {
    let own = format!("look.start.{key}.label");
    cmac_core::i18n::lookup(launchers_name(&format!("+{key}")).unwrap_or(&own)).unwrap_or_default()
}

pub(super) fn setting_about(def: &cmac_game::settings::Setting) -> String {
    let key = format!("setting.{}.about", def.key);
    with_its_keys(def.key, cmac_core::i18n::lookup(&key).unwrap_or(def.about))
}

/// The keys that open and close the menu: "F1 / F10" unless `controls.ini` has others.
fn menu_keys() -> String {
    use crate::modules::gameinput::mouse::hotkeys;
    hotkeys::names(hotkeys::Hotkey::Menu).join(" / ")
}

/// `about` with the keys it names as they are set now (first person's alone names any).
fn with_its_keys(key: &str, about: &str) -> String {
    if key == "first_person" { crate::modules::gameinput::mouse::hotkeys::first_person_text(about) } else { about.to_owned() }
}

/// The tabs' names, as message keys. The Controls tab shares its name with
/// the new look's (`look.tab.controls`), which every locale translates.
const PAGE_NAMES: [&str; 3] = [
    "menu.page.picture",
    "look.tab.controls",
    "menu.page.untested",
];

fn title_row(page: usize) -> Row {
    let mut title = vec![span(1, cmac_core::i18n::text("menu.title"), Tone::Heading)];
    let page_names = PAGE_NAMES.map(cmac_core::i18n::text);
    let tabs_width: u16 = page_names
        .iter()
        .map(|name| cmac_core::i18n::display_width(name) as u16 + 4)
        .sum();
    let mut column = (COLUMNS - 2).saturating_sub(tabs_width);
    for (i, name) in page_names.iter().enumerate() {
        let tone = if i == page { Tone::Value } else { Tone::Dim };
        let text = if i == page {
            format!("[{name}]")
        } else {
            format!(" {name} ")
        };
        let width = cmac_core::i18n::display_width(&text) as u16 + 2;
        title.push(span(column, text, tone));
        column += width;
    }
    row(Band::Title, title)
}

fn control_row_info(item: ControlRow) -> (&'static str, String, &'static str, &'static str) {
    let on_off = |v: bool| if v { "on".to_owned() } else { "off".to_owned() };
    match item {
        ControlRow::Profile => (
            "Controls profile",
            mouse::profile().label().to_owned(),
            "preset",
            "Classic PC is the default. Shift runs, Ctrl crouches, and middle click switches panels while Tab is held. Picking a preset replaces every binding.",
        ),
        ControlRow::Enabled => (
            "Mouse & keyboard",
            on_off(mouse::live_enabled()),
            if mouse::controls_mode() == mouse::ControlsMode::Pad {
                "env"
            } else {
                "now"
            },
            "Enable PC mouse & keyboard input (controllers still work; CMAC_CONTROLS=pad locks off).",
        ),
        ControlRow::Sensitivity => (
            "Mouse sensitivity",
            format!("{:.2}", mouse::look_sensitivity()),
            "now",
            "Mouse look speed multiplier (works for both stick and direct camera; [ and ] adjust live).",
        ),
        ControlRow::InvertY => (
            "Invert mouse Y",
            on_off(mouse::look_invert_y()),
            "now",
            "Invert vertical mouse camera look.",
        ),
        ControlRow::WheelInvert => (
            "Invert wheel scroll",
            on_off(mouse::wheel_invert()),
            "now",
            "Reverse scroll wheel direction for weapon/radio cycling.",
        ),
        ControlRow::VehicleAutoCenter => (
            "Vehicle auto-center",
            match mouse::vehicle_auto_center_mode() {
                mouse::AutoCenterMode::Off => "off".to_owned(),
                mouse::AutoCenterMode::Auto => "auto (1.5s)".to_owned(),
                mouse::AutoCenterMode::On => "on".to_owned(),
            },
            if crate::vehicle::auto_center_hook_active() {
                "now"
            } else {
                "restart"
            },
            "Vehicle camera auto-center: on (stock), auto (1.5s mouse hold), or off (F8 cycles live when hooked).",
        ),
        ControlRow::KeyboardDriving => (
            cmac_core::i18n::text("controls.keyboard_driving.label"),
            cmac_core::i18n::text(if mouse::keyboard_driving_wanted() { "menu.choice.on" } else { "menu.choice.off" }).to_owned(),
            // (Never "restart": it applies at once, or this build of the title does not have it.)
            "now",
            cmac_core::i18n::text("controls.about.keyboard_driving"),
        ),
        ControlRow::Bind(i) => {
            let m = mouse::CONTROLS[i];
            (m.label, mouse::format_binding(m.key), "rebind", m.about)
        }
        ControlRow::ResetDefaults => (
            "Reset / Preset",
            "choose...".to_owned(),
            "action",
            "Reset to the Classic PC layout and default mouse settings.",
        ),
    }
}

fn show_controls(s: &State) {
    let list = control_rows();
    let at = s.menu.cursor[TAB_CONTROLS].min(list.len().saturating_sub(1));
    let top = s.menu.top[TAB_CONTROLS];
    let mut rows = Vec::new();
    rows.push(title_row(TAB_CONTROLS));
    rows.push(row(
        Band::Plain,
        vec![
            span(
                1,
                "Live Mouse & Keyboard settings (saved to controls.ini).",
                Tone::Dim,
            ),
            span(WHEN_AT + 6, format!("{}/{}", at + 1, list.len()), Tone::Dim),
        ],
    ));
    rows.push(rule());

    for slot in 0..VISIBLE {
        let Some(&item) = list.get(top + slot) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let selected = top + slot == at;
        let (label, value, tag, _) = control_row_info(item);
        let label_tone = if selected { Tone::Heading } else { Tone::Text };
        let mut spans = vec![span(LABEL_AT, label, label_tone)];
        let tag_tone = match tag {
            "env" => Tone::Fixed,
            "restart" => Tone::Later,
            _ => Tone::Now,
        };
        if selected && s.menu.rebind.is_some() {
            spans.push(span(VALUE_AT, "[ Press key... ]", Tone::Later));
            spans.push(span(WHEN_AT, "listening", Tone::Later));
        } else if selected && let Some(e) = s.menu.edit {
            spans.push(span(
                VALUE_AT,
                format!("< {} >", control_edit_choice_text(item, e)),
                Tone::Value,
            ));
            spans.push(span(WHEN_AT, tag, tag_tone));
        } else {
            spans.push(span(VALUE_AT, value, Tone::Value));
            spans.push(span(WHEN_AT, tag, tag_tone));
        }
        rows.push(row(
            if selected {
                Band::Selected
            } else {
                Band::Plain
            },
            spans,
        ));
    }

    rows.push(rule());
    let selected_about = list
        .get(at)
        .map(|&item| control_row_info(item).3)
        .unwrap_or("");
    let mut about = wrap(selected_about, (COLUMNS - 2) as usize);
    about.resize(ABOUT_ROWS, String::new());
    for line in about.into_iter().take(ABOUT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Text)]));
    }

    let effect_text = if s.menu.rebind.is_some() {
        "Press any keyboard key or Mouse3/4/5 to bind. Esc cancels; Delete clears the binding.".to_owned()
    } else if let Some(ControlRow::Bind(i)) = list.get(at).copied() {
        format!(
            "Default: {}. Applies immediately and updates controls.ini (keycap prompts update on restart).",
            mouse::default_hint_text(mouse::profile(), mouse::CONTROLS[i].key)
                .unwrap_or_else(|| mouse::CONTROLS[i].default_text.to_owned())
        )
    } else {
        "Applies immediately and updates controls.ini. Hotkeys while captured: [ / ] adjust sensitivity."
            .to_owned()
    };
    let mut effect = wrap(&effect_text, (COLUMNS - 2) as usize);
    effect.resize(EFFECT_ROWS, String::new());
    for line in effect.into_iter().take(EFFECT_ROWS) {
        rows.push(row(
            Band::Plain,
            vec![span(
                1,
                line,
                if s.menu.rebind.is_some() {
                    Tone::Later
                } else {
                    Tone::Now
                },
            )],
        ));
    }

    let max_status = (COLUMNS - 2) as usize;
    let mut status = s
        .menu
        .note
        .clone()
        .unwrap_or_else(|| format!("File: {}", mouse::controls_path().display()));
    if status.len() > max_status {
        let keep = max_status.saturating_sub(3);
        let tail: String = status
            .chars()
            .rev()
            .take(keep)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        status = format!("...{tail}");
    }
    rows.push(row(Band::Plain, vec![span(1, status, Tone::Later)]));
    rows.push(rule());
    let hints = if s.menu.rebind.is_some() {
        "Press new key/Mouse3-5   Esc cancel   Delete clear"
    } else if s.menu.edit.is_some() {
        "Left/Right choose   A/Enter set   B/Esc cancel"
    } else {
        &format!("Up/Down move  Left/Right tab  Enter edit/rebind  Esc close  {} hide", menu_keys())
    };
    rows.push(row(Band::Plain, vec![span(1, hints, Tone::Dim)]));
    show_rows(rows, s);
}

/// The session's and the total playtime, for the classic panel's last row
/// (upstream #3649, Youness El Alami, 8351b169).
///
/// 2026-12-11 (round 3 upstream sync): shown only once its words
/// (`menu.playtime`) are in the catalogue, which lives in the repository's
/// `locales` that this sync does not change: without them the row would show
/// the key. The new look's card (`mudskipper_menu::side`) has no place for
/// it, so it shows on the classic panel only.
pub(super) fn playtime_line(s: &State) -> Option<String> {
    cmac_core::i18n::lookup("menu.playtime")?;
    let minutes = s.menu.playtime?;
    let time = |minutes: u64| format!("{}:{:02}", minutes / 60, minutes % 60);
    let total = minutes.total.map_or_else(|| "?".to_owned(), time);
    Some(cmac_core::i18n::format("menu.playtime", &[&time(minutes.session), &total]))
}

fn show_rows(mut rows: Vec<Row>, s: &State) {
    if let Some(line) = playtime_line(s) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Dim)]));
    }
    overlay::show(Panel { columns: COLUMNS, rows });
}

/// The menu as it stands, shown from the next present: the new look, or the text panel
/// where the new look cannot be painted (said once in the log).
pub(super) fn show(s: &mut State) {
    // (The playtime as it stands, for its line: upstream #3649, 2026-12-11.)
    s.menu.playtime = crate::playtime::minutes(Instant::now());
    // The achievements' page over the menu's own, while it is open (2026-12-22); it comes before
    // a panel that asks something, which shows once it is left.
    super::sheet::awards::refresh(s);
    if s.menu.review.is_some() && !super::sheet::awards::is_open() {
        // (Another panel takes the middle: the animated painter's picture has no say
        // there any more, 2026-12-22.)
        super::sheet::forget();
        super::recommend::show(s);
        return;
    }
    if !classic(s) {
        if super::look::show(s) {
            return;
        }
        s.menu.text_only = true;
        println!("settings       menu: it cannot be painted here; shown as plain text");
    }
    super::sheet::forget();
    show_classic(s);
}

/// The menu drawn again if it is open (a cheat's outcome came back,
/// `crate::title_cheats`). (Kept through the R5-3 merge, 2026-12-07.)
pub(crate) fn reshow() {
    let mut guard = state();
    if let Some(s) = guard.as_mut()
        && s.menu.open
    {
        show(s);
    }
}

/// The classic panel for the menu as it stands.
fn show_classic(s: &State) {
    let page = s.menu.page;
    if page == TAB_CONTROLS {
        show_controls(s);
        return;
    }
    let list = on_page(s, page);
    let at = s.menu.cursor[page].min(list.len().saturating_sub(1));
    let top = s.menu.top[page];
    let mut rows = Vec::new();
    rows.push(title_row(page));
    let about_page = match page {
        TAB_PICTURE => cmac_core::i18n::text("menu.page_about.picture"),
        _ => cmac_core::i18n::text("menu.page_about.untested"),
    };
    rows.push(row(
        Band::Plain,
        vec![
            span(1, about_page, Tone::Dim),
            span(WHEN_AT + 6, format!("{}/{}", at + 1, list.len()), Tone::Dim),
        ],
    ));
    rows.push(rule());
    for slot in 0..VISIBLE {
        let Some(&o) = list.get(top + slot) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let selected = top + slot == at;
        if special(o) {
            let tone = if selected { Tone::Heading } else { Tone::Text };
            let (label, value, when) = match o {

                EXPORT_ROW => ("look.share.export.label", "look.share.export.value", "menu.when.now"),
                RECOMMEND_ROW => ("recommend.row.label", "recommend.row.value", "menu.when.now"),
                _ => ("look.share.import.label", "look.share.import.value", "menu.when.now"),
            };
            rows.push(row(
                if selected { Band::Selected } else { Band::Plain },
                vec![
                    span(LABEL_AT, cmac_core::i18n::text(label), tone),
                    span(VALUE_AT, cmac_core::i18n::text(value), Tone::Value),
                    span(WHEN_AT, cmac_core::i18n::text(when), Tone::Now),
                ],
            ));
            continue;
        }
        let opt = &s.opts[o];
        let label_tone = if selected { Tone::Heading } else { Tone::Text };
        let mut spans = vec![span(LABEL_AT, setting_label(opt.def), label_tone)];
        match (&opt.env, s.menu.edit.filter(|_| selected)) {
            (Some((text, _)), _) => {
                spans.push(span(VALUE_AT, text.clone(), Tone::Fixed));
                spans.push(span(
                    WHEN_AT,
                    cmac_core::i18n::text("menu.when.env"),
                    Tone::Fixed,
                ));
            }
            (None, Some(e)) => {
                spans.push(span(
                    VALUE_AT,
                    format!("< {} >", opt.display_text(pick(e))),
                    Tone::Value,
                ));
                let (w, t) = when_text(opt.when(s.live));
                spans.push(span(WHEN_AT, w, t));
            }
            (None, None) => {
                spans.push(span(VALUE_AT, opt.display_text(opt.wanted), Tone::Value));
                let (w, t) = when_text(opt.when(s.live));
                spans.push(span(WHEN_AT, w, t));
            }
        }
        // A value longer than its column: the when-column gives way to it.
        if spans.iter().any(|sp| sp.column == VALUE_AT && cmac_core::i18n::display_width(&sp.text) as u16 >= WHEN_AT - VALUE_AT) {
            spans.retain(|sp| sp.column != WHEN_AT);
        }
        rows.push(row(
            if selected {
                Band::Selected
            } else {
                Band::Plain
            },
            spans,
        ));
    }
    rows.push(rule());
    let special_row = list.get(at).copied().filter(|&o| special(o));
    let selected = list.get(at).filter(|&&o| !special(o)).map(|&o| &s.opts[o]);
    let mut about = match (selected, special_row) {
        (Some(o), _) => wrap(&setting_about(o.def), (COLUMNS - 2) as usize),

        (None, Some(EXPORT_ROW)) => wrap(&cmac_core::i18n::format("look.share.export.about", &[&share::FILE_NAME]), (COLUMNS - 2) as usize),
        (None, Some(RECOMMEND_ROW)) => wrap(cmac_core::i18n::text("recommend.row.about"), (COLUMNS - 2) as usize),
        (None, Some(_)) => wrap(cmac_core::i18n::text("look.share.import.about"), (COLUMNS - 2) as usize),
        (None, None) => Vec::new(),
    };
    about.resize(ABOUT_ROWS, String::new());
    for line in about.into_iter().take(ABOUT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Text)]));
    }
    let (effect, effect_tone, state_line) = match selected {
        Some(o) => match (&o.env, o.def.env) {
            (Some((text, _)), Some(var)) => (
                cmac_core::i18n::format("menu.effect.env", &[&var, text]),
                Tone::Fixed,
                String::new(),
            ),
            _ => {
                let when = o.when(s.live);
                let tone = if matches!(when, When::Now | When::Reset) {
                    Tone::Now
                } else {
                    Tone::Later
                };
                let running = if o.wanted != o.running && !matches!(when, When::Now | When::Reset) {
                    cmac_core::i18n::format("menu.status.this_run", &[&o.display_text(o.running)])
                } else {
                    super::ours_status(o.def.target)
                };
                (file::when_localized(when), tone, running)
            }
        },
        None => (String::new(), Tone::Dim, String::new()),
    };
    let mut effect = wrap(&effect, (COLUMNS - 2) as usize);
    effect.resize(EFFECT_ROWS, String::new());
    for line in effect.into_iter().take(EFFECT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, effect_tone)]));
    }
    let line = s.menu.note.clone().unwrap_or(state_line);
    rows.push(row(Band::Plain, vec![span(1, line, Tone::Later)]));
    if s.manager.is_none() && selected.is_some_and(|o| o.def.target.in_block()) {
        let last = rows.len() - 1;
        rows[last] = row(
            Band::Plain,
            vec![span(
                1,
                cmac_core::i18n::text("menu.status.no_hooks"),
                Tone::Fixed,
            )],
        );
    }
    rows.push(rule());
    let hints = if s.menu.edit.is_some() {
        cmac_core::i18n::text("menu.hints.edit")
    } else {
        &cmac_core::i18n::format("menu.hints.browse", &[&menu_keys()])
    };
    rows.push(row(Band::Plain, vec![span(1, hints, Tone::Dim)]));
    show_rows(rows, s);
}

#[cfg(test)]
mod page_name_tests {
    use super::PAGE_NAMES;

    #[test]
    fn every_tab_name_is_a_message_the_locales_have() {
        for key in PAGE_NAMES {
            assert!(
                cmac_core::i18n::lookup(key).is_some(),
                "{key} is in no locale"
            );
        }
    }
}

#[cfg(test)]
mod release_tests {
    use super::*;

    #[test]
    fn keys_still_down_after_the_dialog_keep_the_menu_waiting() {
        let t0 = Instant::now();
        let until = t0 + DIALOG_RELEASE;
        // Enter still down: the wait starts over from now.
        let later = t0 + DIALOG_RELEASE * 2;
        assert_eq!(release_step(until, later, true), Some(later + DIALOG_RELEASE));
        // Nothing down but the time is not up (focus may not be back yet).
        assert_eq!(release_step(until, t0 + Duration::from_millis(10), false), Some(until));
        // Up for the whole time: over.
        assert_eq!(release_step(until, until, false), None);
        // Bounded variant stops extending once SWALLOW_MAX elapses even if a key stays stuck.
        assert_eq!(
            release_step_bounded(t0, until, t0 + SWALLOW_MAX - Duration::from_millis(50), true),
            Some(t0 + SWALLOW_MAX)
        );
        assert_eq!(release_step_bounded(t0, until, t0 + SWALLOW_MAX, true), None);
    }
}

#[cfg(test)]
mod swallow_tests {
    use super::*;

    #[test]
    fn post_close_step_clears_swallow_on_release_and_reports_expiry_when_stuck() {
        let t0 = Instant::now();
        let mut sw = Some(Swallow::start(TOGGLE, 0x3, &[0x79], t0));
        // Held immediately after close: blocks title and keeps swallow armed.
        assert_eq!(post_close_step(&mut sw, TOGGLE, 0x3, &[0x79], t0 + Duration::from_millis(50)), (true, false));
        assert!(sw.is_some());
        // Released cleanly: unblocks title, clears swallow, no expiry warning.
        assert_eq!(post_close_step(&mut sw, 0, 0, &[], t0 + Duration::from_millis(80)), (false, false));
        assert!(sw.is_none());
        // Subsequent polls with no swallow stay unblocked.
        // (`b"W"` for `&[b'W']`, as clippy asks; the same bytes, 2026-12-08.)
        assert_eq!(post_close_step(&mut sw, 0, 0, b"W", t0 + Duration::from_millis(100)), (false, false));

        // Stuck key hitting SWALLOW_MAX: unblocks title, clears swallow, signals expiry.
        let mut stuck = Some(Swallow::start(TOGGLE, 0, &[0x79], t0));
        assert_eq!(post_close_step(&mut stuck, TOGGLE, 0, &[0x79], t0 + SWALLOW_MAX), (false, true));
        assert!(stuck.is_none());
    }

    #[test]
    fn closing_swallow_ignores_unrelated_keys_and_analog_drift() {
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_millis(20);
        // Closed via Esc (0x1B) or gamepad B (bit 0x8):
        let sw = Swallow::start(BACK, 0x8, &[0x1B], t0);
        assert!(sw.active(BACK, 0x8, &[0x1B], t1));
        assert!(sw.active(0, 0x8, &[], t1));
        assert!(sw.active(0, 0, &[0x1B], t1));
        // Once closing inputs are released, unrelated movement keys, other
        // buttons, or analog stick drift (which does not set pad_buttons)
        // must not keep input blocked (#1254).
        assert!(!sw.active(0, 0, b"W", t1));
        assert!(!sw.active(0, 0x4, &[], t1));
        assert!(!sw.active(0, 0, &[], t1));
    }

    #[test]
    fn closing_swallow_holds_controller_chord_until_both_buttons_release() {
        const VIEW: u32 = 0x2;
        const MENU: u32 = 0x1;
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_millis(20);
        let sw = Swallow::start(TOGGLE, VIEW | MENU, &[], t0);
        // Releasing View while Menu is still held keeps swallowing Menu so Pause does not leak.
        assert!(sw.active(0, MENU, &[], t1));
        // Once both buttons release, input resumes immediately.
        assert!(!sw.active(0, 0, &[], t1));
    }

    #[test]
    fn closing_swallow_keeps_slow_one_second_chord_swallowed_until_release_or_cap() {
        const VIEW: u32 = 0x2;
        const MENU: u32 = 0x1;
        let t0 = Instant::now();
        let sw = Swallow::start(TOGGLE, VIEW | MENU, &[], t0);
        let at_1s = t0 + Duration::from_secs(1);
        // Holding View+Menu for ~1 s (or releasing Menu first while View is
        // still held) must remain swallowed so View does not leak and open the
        // world map right after closing F10.
        assert!(sw.active(TOGGLE, VIEW | MENU, &[], at_1s));
        assert!(sw.active(0, VIEW, &[], at_1s));
        // Releasing the chord resumes title input immediately.
        assert!(!sw.active(0, 0, &[], at_1s + Duration::from_millis(50)));
        // If the chord stays held through the 2 s safety cap, input resumes at the cap.
        assert!(!sw.active(TOGGLE, VIEW | MENU, &[], t0 + SWALLOW_MAX));
    }

    #[test]
    fn closing_swallow_expires_at_deadline_even_if_key_stays_stuck() {
        let t0 = Instant::now();
        let sw = Swallow::start(TOGGLE, 0, &[0x79], t0);
        assert!(sw.active(TOGGLE, 0, &[0x79], t0 + Duration::from_secs(1)));
        assert!(!sw.active(TOGGLE, 0, &[0x79], t0 + SWALLOW_MAX));
    }
}

#[cfg(test)]
mod dialog_cap_tests {
    use super::*;

    fn install(menu: Menu) {
        *super::super::state() = Some(super::super::State {
            path: std::path::PathBuf::new(),
            file: super::super::file::File::parse(""),
            opts: vec![],
            menu,
            manager: None,
            live: false,
            applied: false,
        });
    }

    fn take_state() -> super::super::State {
        let s = super::super::state().take().expect("the installed state");
        super::super::set_menu_open(false);
        s
    }

    /// The wait after the dialog ends at its cap while a key is still down:
    /// that key was never released, so the polls after it must not read it as
    /// a new press.
    #[test]
    fn a_key_still_held_when_the_dialog_wait_hits_its_cap_does_not_fire() {
        let _held = super::super::test_globals();
        for (action, vks) in [(TOGGLE, &[0x79u8][..]), (CONFIRM, &[0x0Du8][..])] {
            let mut menu = Menu::default();
            let now = Instant::now();
            let started = now - SWALLOW_MAX - Duration::from_millis(1);
            menu.dialog_release = Some((started, now));
            menu.held = action;
            install(menu);
            // Past the cap on the first poll, the key down through both.
            input_with_state(action, 0, vks);
            input_with_state(action, 0, vks);
            let s = take_state();
            assert_eq!(s.menu.held, action, "a held key was forgotten");
            assert!(!s.menu.open, "a held key opened the menu: {action:#x}");
            assert!(s.menu.dialog_release.is_none());
        }
    }
}

// 2026-12-22, the F1 plan's step 3: a change is written after a pause
// (`SAVE_AFTER`) and before the menu closes, where every step of a row and
// every level of a graphics preset was a write of its own.
#[cfg(test)]
mod save_tests {
    use super::*;

    /// A state on a scratch folder of its own (returned, to be removed), every
    /// option at its default and none fixed by the environment.
    fn state_in(name: &str) -> (std::path::PathBuf, State) {
        let dir = std::env::temp_dir().join(format!("cmac-menu-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let s = State {
            path: dir.join("settings.ini"),
            file: file::File::parse(""),
            opts: cmac_game::settings::SETTINGS
                .iter()
                .map(|def| super::super::Opt { def, wanted: None, running: None, queued: None, title: None, env: None, typed: None })
                .collect(),
            menu: Menu::default(),
            manager: None,
            live: false,
            applied: false,
        };
        (dir, s)
    }

    /// The settings file's writes on this thread so far.
    fn writes() -> u32 {
        WRITES.with(|n| n.get())
    }

    /// With the menu closed (F7, an import, the recommended settings' yes) a
    /// change is written at once, and a graphics preset with all its levels
    /// is one write.
    #[test]
    fn a_graphics_preset_is_one_write() {
        let (dir, mut s) = state_in("preset");
        let o = s.opts.iter().position(|o| o.def.key == "graphics_preset").expect("the preset's option");
        let low = s.opts[o].def.choices.iter().position(|c| c.text == "low").expect("its low");
        let before = writes();
        change(&mut s, o, Some(low));
        let after = writes();
        let text = std::fs::read_to_string(&s.path).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(after - before, 1, "{text}");
        assert!(s.menu.unsaved.is_none());
        assert!(text.contains("graphics_preset = low"), "{text}");
        // Its levels are in that one write.
        let levels: Vec<String> = s
            .opts
            .iter()
            .filter(|o| cmac_game::settings::PRESET_KEYS.contains(&o.def.key))
            .filter_map(|o| o.wanted.map(|i| format!("{} = {}", o.def.key, o.def.choices[i].text)))
            .collect();
        assert!(levels.len() > 1, "{levels:?}");
        for line in &levels {
            assert!(text.contains(line.as_str()), "{line} missing from {text}");
        }
    }

    /// While the menu is open a change waits for the pause and the next one
    /// moves it; the menu's closing writes what waits, both files, so nothing
    /// is lost.
    #[test]
    fn an_open_menu_writes_once_at_its_closing() {
        let _held = super::super::test_globals();
        let (dir, mut s) = state_in("open");
        s.menu.open = true;
        let o = s.opts.iter().position(|o| o.def.key == "motion_blur").expect("motion blur's option");
        let before = writes();
        change(&mut s, o, Some(0));
        let first = s.menu.unsaved.expect("a write waits");
        change(&mut s, o, Some(1));
        change(&mut s, o, Some(0));
        assert!(s.menu.unsaved.expect("a write waits") >= first);
        assert_eq!(writes(), before, "written before the pause");
        assert!(!s.path.exists());
        // The menu's own file waits the same way.
        set_value(&mut s, "see", Some("40"));
        assert!(s.menu.unsaved_own.is_some());
        assert!(!super::super::menu_path(&s.path).exists());
        close(&mut s);
        let text = std::fs::read_to_string(&s.path).unwrap_or_default();
        let own = std::fs::read_to_string(super::super::menu_path(&s.path)).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(writes(), before + 1, "three steps are one write");
        assert!(s.menu.unsaved.is_none() && s.menu.unsaved_own.is_none());
        assert!(text.contains("motion_blur = off"), "{text}");
        assert!(own.contains("see = 40"), "{own}");
    }

    /// What waits is written at the first poll after the pause, and not at
    /// one before it.
    #[test]
    fn the_poll_after_the_pause_writes() {
        let _held = super::super::test_globals();
        let (dir, mut s) = state_in("poll");
        let before = writes();
        s.menu.unsaved = Some(Instant::now() + Duration::from_secs(60));
        *state() = Some(s);
        input_with_state(0, 0, &[]);
        let early = writes();
        if let Some(s) = state().as_mut() {
            s.menu.unsaved = Some(Instant::now());
        }
        input_with_state(0, 0, &[]);
        let s = state().take().expect("the installed state");
        let written = s.path.exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(early, before, "written before the pause");
        assert_eq!(writes(), before + 1);
        assert!(written && s.menu.unsaved.is_none());
    }
}
