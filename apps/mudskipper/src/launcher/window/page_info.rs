//! The Info page (2026-12-10, the launcher rework): short cards that are easy to read, in
//! a scroll view.
//!
//! The tab this replaced (2026-12-10) was three columns of small text, too
//! much and too small to read.
//!
//! The page keeps nothing of its own but where its scroll view stands, and
//! the kit keeps that. `draw` runs while the window's state is locked: it
//! calls nothing of the window that takes a window; `click` does.

#[cfg(not(test))]
use mudskipper_core::i18n::text as t;
use mudskipper_menu::keys::bind::{Hotkey, PadAction};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{DRAW_TEXT_FORMAT, DT_CENTER, DT_WORDBREAK};

use super::super::choices::{Choices, Maker};
use super::super::keys_file::{VISE_COMBOS, Vise};
use super::kit::{AMBER, BUTTON_H, Button, CHIP_H, DIM, INK, Icon, LINE, NIGHT, ROSE, Rect, SUBTEXT, TEAL, Tone, Ui, mix, with_alpha};
use rebind::{Keys, Who};

/// A click on a key gives it another.
mod rebind;
// (In the tests the text is looked up in the language the test asks for, on
// its own thread: the display language itself is shared by every test.)
#[cfg(test)]
use tests::t;

/// The scroll view's name in the kit.
const VIEW: &str = "info";

/// What can be clicked here: the numbers `click` gets back.
const DISCORD: u32 = 1;
const GITHUB: u32 = 2;
// (3, Check for updates, went to Home's updater on 2026-12-18.)
/// The caps, each a number of its own ([`id_of`]), then the resets of the keys' rows and of the
/// controller's, and of all of them.
const CAPS: u32 = 100;
const RESET_KEYS: u32 = 300;
const RESET_PADS: u32 = 320;
const RESET_ALL: u32 = 400;

/// The keys of a row: the engine's, as they are set (2026-12-30), one nobody can change, and
/// VISE's.
enum Of {
    Hotkeys(&'static [Hotkey]),
    Fixed(&'static str),
    Vise,
}

/// The keys in the game (2026-12-18, the launcher revamp: the built-in F11
/// mod menu is gone; the VISE menu, which both engines load, has a key of its
/// own) and what they do (a catalog key). The keys themselves are the ones that are set
/// ([`rebind::keys`]).
const KEYS: [(Of, &str); 11] = [
    (Of::Hotkeys(&[Hotkey::Menu]), "launcher.info.key.menu"),
    (Of::Hotkeys(&[Hotkey::Recording]), "launcher.info.key.record"),
    (Of::Hotkeys(&[Hotkey::Panel]), "launcher.info.key.perf"),
    (Of::Hotkeys(&[Hotkey::Mark]), "launcher.info.key.mark"),
    (Of::Hotkeys(&[Hotkey::Specs]), "launcher.info.key.specs"),
    (Of::Hotkeys(&[Hotkey::MouseCapture]), "launcher.info.key.mouse"),
    (Of::Hotkeys(&[Hotkey::FirstPerson]), "launcher.info.key.first_person"),
    (Of::Hotkeys(&[Hotkey::AutoCenter]), "launcher.info.key.car_camera"),
    (Of::Fixed("F11"), "launcher.info.key.full_screen"),
    (Of::Hotkeys(&[Hotkey::MouseSlower, Hotkey::MouseFaster]), "launcher.info.key.mouse_speed"),
    (Of::Vise, "launcher.info.key.vise"),
];

/// The same on a controller (2026-12-28): what it does and whose buttons they are. (No action:
/// VISE's.)
const PAD_KEYS: [(&str, Option<PadAction>); 3] = [
    ("launcher.info.key.menu", Some(PadAction::Menu)),
    ("launcher.info.key.first_person", Some(PadAction::FirstPerson)),
    ("launcher.info.key.vise", None),
];

/// The number of `who`'s cap among this page's regions; a controller's stand there twice, for
/// Xbox and for PlayStation (`second`).
fn id_of(who: Who, second: bool) -> u32 {
    let n = match who {
        Who::Key(hotkey, at) => hotkey as u32 * 4 + at as u32,
        Who::ViseKey => 60,
        Who::Pad(action, at) => 70 + action as u32 * 2 + at as u32,
        Who::VisePad => 80,
    };
    CAPS + 2 * n + u32::from(second)
}

/// Every cap there can be.
fn every_cap() -> impl Iterator<Item = Who> {
    let keys = KEYS.iter().flat_map(|(of, _)| match of {
        Of::Hotkeys(hotkeys) => hotkeys.iter().flat_map(|&h| (0..4).map(move |at| Who::Key(h, at))).collect(),
        Of::Fixed(_) => Vec::new(),
        Of::Vise => vec![Who::ViseKey],
    });
    keys.chain(PAD_KEYS.iter().flat_map(|&(_, action)| match action {
        Some(action) => vec![Who::Pad(action, 0), Who::Pad(action, 1)],
        None => vec![Who::VisePad],
    }))
}

/// The gap between two cards, a card's margin inside, the height of its
/// title (from its top to its content), and the room under the last card.
const GAP: i32 = 16;
const PAD: i32 = 20;
const TITLE_H: i32 = 54;
const FOOT: i32 = 20;
/// How far the scroll view reaches into the page's right margin: its thumb
/// stands beside the cards, not on them.
const THUMB_ROOM: i32 = 14;

/// A key cap: its height, its least width, and the gap between two.
const CAP_H: i32 = 30;
const CAP_W: i32 = 42;
const CAP_GAP: i32 = 6;
/// The keys stand three in a row.
const KEY_COLS: usize = 3;
/// The most room a row's caps take: more of them stand under each other.
const CAPS_W: i32 = 160;
/// The height of a row's "Reset", under what it does.
const RESET_H: i32 = 20;

// (`CMAC_PLUS`, the mod menu card's "CMAC" tag, went with that card on
// 2026-12-18.)

/// Credits (2026-12-10): the projects whose work Mudskipper carries, and the people the
/// Info tab has thanked by name since its first day. Names, the same in every language;
/// the words around them are the catalogs'.
const WORK_FROM: [&str; 11] =
    ["vodka", "LARP More Better", "Beer", "larp-amd", "MiniXS", "Darner", "GIMZZY", "DropItLikeItsHot", "OceanDrive", "VISE", "VIrage"];
const THANKS: [&str; 5] = ["fxceless", "DexNom", "Belobug", "FQY55kai", "myokex"];

/// A text's size, weight and colour.
#[derive(Clone, Copy)]
struct Style {
    size: i32,
    weight: i32,
    rgb: u32,
}

const fn style(size: i32, weight: i32, rgb: u32) -> Style {
    Style { size, weight, rgb }
}

// Body text is 14 (13 for a note), never under 12: the tab this replaces
// was hard to read at 11 and 12.
const TITLE: Style = style(16, 600, INK);
const MAIN: Style = style(14, 400, INK);
const BODY: Style = style(14, 400, SUBTEXT);
const NOTE: Style = style(13, 400, SUBTEXT);
const LABEL: Style = style(12, 600, DIM);

/// Draws the page in `area` (layout units, under the top bar) for the
/// choices `c`.
/// Called at every paint.
pub(super) fn draw(ui: &mut Ui, area: Rect, c: &Choices) {
    let [x, y, w, h] = ui.page_header(area, t("launcher.nav.info"), t("launcher.info.sub"));
    let set = rebind::keys(c, ui.now());
    let amd = c.maker == Maker::Amd;
    let half = (w - GAP) / 2;
    let right = x + w - half;

    // Measured first, then drawn: a card's ground is drawn before what
    // stands on it, and two cards side by side are as high as the higher.
    let news_h = news(ui, false, [x, 0, w]);
    let keys_h = keys(ui, false, [x, 0, w], &set);
    let second = vise(ui, false, [x, 0, half], &set).max(about(ui, false, [right, 0, half]));
    let third = pages(ui, false, [x, 0, half]).max(credits(ui, false, [right, 0, half]));
    let fourth = plus(ui, false, [x, 0, half], amd).max(community(ui, false, [right, 0, half]));
    let licence_h = licence(ui, false, [x, 0, w]);
    let total = news_h + GAP + keys_h + GAP + second + GAP + third + GAP + fourth + GAP + licence_h + FOOT;

    let view = [x, y, w + THUMB_ROOM, h];
    #[cfg(test)]
    let sent = tests::send(ui, view, total);
    let top = ui.scroll_begin(VIEW, view);
    #[cfg(test)]
    drop(sent);
    let mut at = top;
    if ui.visible(at, news_h) {
        ui.card([x, at, w, news_h]);
        news(ui, true, [x, at, w]);
    }
    at += news_h + GAP;
    if ui.visible(at, keys_h) {
        ui.card([x, at, w, keys_h]);
        keys(ui, true, [x, at, w], &set);
    }
    at += keys_h + GAP;
    if ui.visible(at, second) {
        ui.card([x, at, half, second]);
        vise(ui, true, [x, at, half], &set);
        ui.card([right, at, half, second]);
        about(ui, true, [right, at, half]);
    }
    at += second + GAP;
    if ui.visible(at, third) {
        ui.card([x, at, half, third]);
        pages(ui, true, [x, at, half]);
        ui.card([right, at, half, third]);
        credits(ui, true, [right, at, half]);
    }
    at += third + GAP;
    if ui.visible(at, fourth) {
        ui.card([x, at, half, fourth]);
        plus(ui, true, [x, at, half], amd);
        ui.card([right, at, half, fourth]);
        community(ui, true, [right, at, half]);
    }
    at += fourth + GAP;
    licence(ui, true, [x, at, w]);
    at += licence_h + FOOT;
    debug_assert_eq!(at - top, total);
    ui.scroll_end(at - top);
}

/// A click on one of this page's own regions: `id` is the number the page
/// gave when it drew it. The window paints again afterwards.
pub(super) fn click(window: HWND, id: u32, c: &Choices) {
    let _ = c;
    match id {
        DISCORD => super::open_link(window, super::DISCORD_URL),
        // (Drawn as buttons only once there is something behind them.)
        GITHUB => {
            if let Some(url) = super::github_link() {
                super::open_link(window, url);
            }
        }
        RESET_ALL => rebind::reset_all(),
        _ => {
            let row = |from: u32| id.checked_sub(from).map(|n| n as usize);
            if let Some((_, action)) = row(RESET_PADS).and_then(|n| PAD_KEYS.get(n)) {
                rebind::reset(action.map_or(Who::VisePad, |action| Who::Pad(action, 0)), &[]);
            } else if let Some((of, _)) = row(RESET_KEYS).and_then(|n| KEYS.get(n)) {
                match of {
                    Of::Hotkeys(hotkeys) => rebind::reset(Who::Key(hotkeys[0], 0), hotkeys),
                    Of::Fixed(_) => {}
                    Of::Vise => rebind::reset(Who::ViseKey, &[]),
                }
            } else if let Some(who) = every_cap().find(|&who| id == id_of(who, false) || id == id_of(who, true)) {
                rebind::begin(who);
            }
        }
    }
}

/// Whether a cap waits for its new key or buttons: what is pressed meanwhile is for it alone.
pub(super) fn waits() -> bool {
    rebind::waits().is_some()
}

/// Whether it is the controller's buttons that are waited for.
pub(super) fn waits_for_buttons() -> bool {
    rebind::waits().is_some_and(Who::pads)
}

/// The key `vk` went down while a cap waits. (Not one held down since before: bit 30 of `l`.)
pub(super) fn key(vk: usize, l: isize) {
    if l & (1 << 30) == 0 {
        rebind::key(vk as u8);
    }
}

/// Whether `vk` is the key that ended the last wait.
pub(super) fn was_given(vk: usize) -> bool {
    rebind::last() == Some(vk as u8)
}

/// Another button of the mouse than the left one, while a cap waits.
pub(super) fn mouse() {
    rebind::mouse();
}

/// The controller as it is held while a cap waits. Returns whether to paint again.
pub(super) fn held(buttons: Option<u32>) -> bool {
    rebind::pad(buttons)
}

/// No cap waits any more: a click elsewhere, or the window lost the keyboard.
pub(super) fn stop_waiting() {
    rebind::cancel();
}

/// The mouse wheel turned over this page: the kit moves the scroll view.
pub(super) fn wheel(by: i32) -> bool {
    let _ = by;
    false
}

/// For the pictures (tests only): 0, the page from its top; 1, scrolled to
/// its end; 2 and up, a view's height further down each.
#[cfg(test)]
pub(super) fn sample(n: u32) {
    tests::SAMPLE.set(n);
}

/// One line of text that has to fit its place (the tests look, in every
/// language: nothing on this page may be cut off).
fn line(ui: &Ui, text: &str, at: Rect, style: Style, format: DRAW_TEXT_FORMAT) {
    #[cfg(test)]
    tests::fits(text, ui.c.text_width(text, style.size, style.weight), at[2]);
    ui.c.text(text, at, style.size, style.weight, style.rgb, LINE | format);
}

/// Text wrapped to the width `w` from `x`, `y` down: drawn where `paint`.
/// Returns its height.
fn para(ui: &Ui, paint: bool, text: &str, [x, y, w]: [i32; 3], style: Style) -> i32 {
    let h = ui.c.text_height(text, w, style.size, style.weight);
    if paint && ui.visible(y, h) {
        ui.c.text(text, [x, y, w, h], style.size, style.weight, style.rgb, DT_WORDBREAK);
    }
    h
}

/// A card's title: a picture in the accent and the name, with `tag` (a
/// small word on a tinted ground) at the right where there is one. Returns
/// the y the card's content begins at.
fn title(ui: &mut Ui, paint: bool, [x, y, w]: [i32; 3], icon: Icon, name: &str, tag: Option<&str>) -> i32 {
    if paint {
        let tag_w = tag.map_or(0, |word| ui.tag_w(word) + 10);
        ui.icon(icon, [x + PAD, y + 16, 22, 26], 16, ROSE);
        line(ui, name, [x + PAD + 32, y + 16, w - 2 * PAD - 32 - tag_w, 26], TITLE, 0);
        if let Some(word) = tag {
            ui.tag(x + w - PAD - ui.tag_w(word), y + 19, word, Tone::Accent);
        }
    }
    y + TITLE_H
}

/// The width a key's cap takes.
fn cap_width(ui: &Ui, key: &str) -> i32 {
    (ui.c.text_width(key, 13, 600) + 22).max(CAP_W)
}

/// How a cap stands.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Look {
    Set,
    /// Nobody can change it here.
    Fixed,
    /// The action has none.
    Empty,
    /// It waits for its new key.
    Waits,
}

/// A cap: what it says, how it stands, and the region a click on it is.
struct Cap {
    says: String,
    look: Look,
    id: Option<u32>,
}

/// The caps of `who`s with what each says; "None" where there is not one, and the one that
/// `waits` says so.
fn caps_of(set: Vec<(Who, String)>, none: Who, second: bool, clickable: bool, waits: Option<Who>) -> Vec<Cap> {
    let empty = || vec![(none, String::new())];
    let set = if set.is_empty() { empty() } else { set };
    set.into_iter()
        .map(|(who, says)| {
            let id = clickable.then(|| id_of(who, second));
            match says.as_str() {
                _ if waits == Some(who) => Cap { says: rebind::waiting_cap(), look: Look::Waits, id },
                "" => Cap { says: t("launcher.info.keys.none").to_owned(), look: Look::Empty, id },
                _ => Cap { says, look: if clickable { Look::Set } else { Look::Fixed }, id },
            }
        })
        .collect()
}

/// The caps of a row of [`KEYS`], one of them the one that `waits`.
fn key_caps(of: &Of, set: &Keys, waits: Option<Who>) -> Vec<Cap> {
    match of {
        Of::Hotkeys(hotkeys) => {
            let one = |&hotkey: &Hotkey| {
                let keys = set.found.shown(hotkey).into_iter().enumerate().map(|(at, key)| (Who::Key(hotkey, at), rebind::cap(key)));
                caps_of(keys.collect(), Who::Key(hotkey, 0), false, true, waits)
            };
            hotkeys.iter().flat_map(one).collect()
        }
        Of::Fixed(key) => vec![Cap { says: (*key).to_owned(), look: Look::Fixed, id: None }],
        // (Not installed: the key it comes with.)
        Of::Vise => caps_of(vec![(Who::ViseKey, rebind::cap(set.vise.unwrap_or_default().key))], Who::ViseKey, false, set.vise.is_some(), waits),
    }
}

/// The caps of a row of [`PAD_KEYS`] for Xbox and for PlayStation, the d-pad's names as `chord`
/// has them, one of them the one that `waits`.
fn pad_caps(action: Option<PadAction>, set: &Keys, chord: fn(u32, bool) -> String, waits: Option<Who>) -> [Vec<Cap>; 2] {
    let chords: Vec<(Who, u32)> = match action {
        Some(action) => set.pads.shown(action).into_iter().enumerate().map(|(at, chord)| (Who::Pad(action, at), chord)).collect(),
        None => Some(set.vise.unwrap_or_default()).filter(|vise| vise.pad).map(|vise| (Who::VisePad, VISE_COMBOS[vise.combo])).into_iter().collect(),
    };
    let none = action.map_or(Who::VisePad, |action| Who::Pad(action, 0));
    [false, true].map(|second| {
        let caps = chords.iter().map(|&(who, held)| (who, chord(held, second))).collect();
        caps_of(caps, none, second, action.is_some() || set.vise.is_some(), waits)
    })
}

/// Where `caps` stand from 0, 0 in `room`: one after the other, under each other where the room
/// is used up. With the width and the height they take.
fn laid(ui: &Ui, caps: &[Cap], room: i32) -> (Vec<[i32; 3]>, i32, i32) {
    let (mut x, mut y, mut widest) = (0, 0, 0);
    let mut places = Vec::new();
    for cap in caps {
        let w = cap_width(ui, &cap.says);
        if x > 0 && x + w > room {
            (x, y) = (0, y + CAP_H + CAP_GAP);
        }
        places.push([x, y, w]);
        widest = widest.max(x + w);
        x += w + CAP_GAP;
    }
    (places, widest, y + CAP_H)
}

/// The `caps` from `x`, `y`: each a key seen from above, its face a shade lighter than the rim
/// under it, and lighter under the mouse where a click changes it.
fn caps(ui: &mut Ui, caps: &[Cap], x: i32, y: i32, room: i32) {
    let (places, ..) = laid(ui, caps, room);
    for (cap, [cx, cy, w]) in caps.iter().zip(places) {
        let at = [x + cx, y + cy, w, CAP_H];
        let hover = cap.id.map_or(0.0, |id| ui.hit(at, id));
        let (rim, edge, face, ink) = match cap.look {
            Look::Set => (0x16ffffff, 0x40ffffff, 0x1cffffff, INK),
            Look::Fixed | Look::Empty => (0x0cffffff, 0x20ffffff, 0x0cffffff, DIM),
            Look::Waits => (with_alpha(ROSE, 0.16), with_alpha(ROSE, 0.9), with_alpha(ROSE, 0.12), INK),
        };
        ui.c.round_argb(at, 7, mix(rim, 0x30ffffff, hover));
        ui.c.stroke_round_argb(at, 7, 1.0, mix(edge, if cap.look == Look::Waits { edge } else { 0xb0ffffff }, hover));
        ui.c.round_argb([at[0] + 2, at[1] + 2, w - 4, CAP_H - 7], 5, face);
        ui.c.text(&cap.says, [at[0], at[1] - 2, w, CAP_H], 13, 600, ink, LINE | DT_CENTER);
    }
}

/// "Reset" for a row, from `x`, `y`.
fn reset(ui: &mut Ui, x: i32, y: i32, id: u32) {
    let link = Button::link(t("launcher.info.keys.reset"));
    let w = ui.button_w(&link);
    // (Its words under the row's: a link's stand 2 in from its edge.)
    ui.button([x - 2, y, w, RESET_H], &link, id);
}

/// Keys in the game: a grid of key caps, each with what it does in a word
/// or two; a click on one gives it another key (2026-12-30). Under the title, how, and what came
/// of the last one. Returns the card's height.
fn keys(ui: &mut Ui, paint: bool, [x, y, w]: [i32; 3], set: &Keys) -> i32 {
    let mut at = title(ui, paint, [x, y, w], Icon::Keyboard, t("launcher.info.heading.keys"), None) - 10;
    let inner = w - 2 * PAD;
    if paint && set.changed() {
        let all = Button::link(t("launcher.info.keys.reset_all"));
        let all_w = ui.button_w(&all);
        ui.button([x + w - PAD - all_w, y + 16, all_w, 26], &all, RESET_ALL);
    }
    let (said, style) = if rebind::line_of_pads() { (t("launcher.info.keys.help").to_owned(), NOTE) } else { said() };
    at += para(ui, paint, &said, [x + PAD, at, inner], style) + 8;
    let col_w = (inner - (KEY_COLS as i32 - 1) * GAP) / KEY_COLS as i32;
    let rows: Vec<_> = KEYS
        .iter()
        .enumerate()
        .map(|(n, (of, what))| {
            let changed = match of {
                Of::Hotkeys(hotkeys) => hotkeys.iter().any(|&h| set.found.changed(h)),
                Of::Fixed(_) => false,
                Of::Vise => set.vise.is_some_and(|vise| vise.key != Vise::default().key),
            };
            (key_caps(of, set, rebind::waits()), t(what), changed.then_some(RESET_KEYS + n as u32))
        })
        .collect();
    // The words begin at the same place in every cell: after the widest caps. (As they are when
    // none waits: the others stay where they are.)
    let caps_w = KEYS.iter().map(|(of, _)| laid(ui, &key_caps(of, set, None), CAPS_W).1).max().unwrap_or(CAP_W);
    // Each cell: where its words begin, their height (two lines where a language needs them) and
    // all of its height.
    let cells: Vec<[i32; 3]> = rows
        .iter()
        .map(|(caps, what, reset)| {
            let (_, own_w, own_h) = laid(ui, caps, CAPS_W);
            let label_x = caps_w.max(own_w) + 14;
            let label_h = ui.c.text_height(what, col_w - label_x, 14, 600);
            #[cfg(test)]
            for word in what.split_whitespace() {
                tests::fits(word, ui.c.text_width(word, 14, 600), col_w - label_x);
            }
            [label_x, label_h, own_h.max(label_h + if reset.is_some() { RESET_H } else { 0 })]
        })
        .collect();
    for (rows, cells) in rows.chunks(KEY_COLS).zip(cells.chunks(KEY_COLS)) {
        let row_h = cells.iter().map(|c| c[2]).max().unwrap_or(CAP_H) + 16;
        if paint && ui.visible(at, row_h) {
            for (col, ((key_caps, what, again), &[label_x, label_h, _])) in rows.iter().zip(cells).enumerate() {
                let cx = x + PAD + col as i32 * (col_w + GAP);
                let caps_h = laid(ui, key_caps, CAPS_W).2;
                caps(ui, key_caps, cx, at + (row_h - caps_h) / 2, CAPS_W);
                let ty = at + (row_h - label_h - if again.is_some() { RESET_H } else { 0 }) / 2;
                ui.c.text(what, [cx + label_x, ty, col_w - label_x, label_h], 14, 600, INK, DT_WORDBREAK);
                if let Some(id) = *again {
                    reset(ui, cx + label_x, ty + label_h, id);
                }
            }
        }
        at += row_h;
    }
    at + pad_keys(ui, paint, [x + PAD, at + 10, inner], set) + 10 + 8 - y
}

/// The line on what is waited for or came of it, and its look.
fn said() -> (String, Style) {
    let (said, refused) = rebind::line();
    (said, Style { rgb: if refused { AMBER } else { SUBTEXT }, ..NOTE })
}

/// The controller's buttons under the keys: a line each, in two columns, Xbox and PlayStation.
/// Under them what came of the last change of one. Returns their height.
fn pad_keys(ui: &mut Ui, paint: bool, [x, y, w]: [i32; 3], set: &Keys) -> i32 {
    const HEAD_H: i32 = 34;
    const ROW_H: i32 = CAP_H + 12;
    const BETWEEN: i32 = 28;
    let mut h = HEAD_H + PAD_KEYS.len() as i32 * ROW_H;
    if rebind::line_of_pads() {
        let (said, style) = said();
        h += para(ui, paint, &said, [x, y + h, w], style) + 6;
    }
    if !paint || !ui.visible(y, h) {
        return h;
    }
    let heading = t("launcher.info.heading.controller");
    let words = PAD_KEYS.iter().map(|(what, _)| ui.c.text_width(t(what), 14, 600)).fold(ui.c.text_width(heading, 15, 600) + 32, i32::max);
    // The rows' caps and the width of each column, as when none waits. (One that waits says it
    // over both.)
    let rows_of = |ui: &Ui, chord| {
        let still = PAD_KEYS.map(|(_, action)| pad_caps(action, set, chord, None));
        let wide = [0, 1].map(|n| still.iter().map(|r| laid(ui, &r[n], w).1).max().unwrap_or(CAP_W));
        (PAD_KEYS.map(|(_, action)| pad_caps(action, set, chord, rebind::waits())), wide)
    };
    let (mut rows, mut widest) = rows_of(ui, rebind::chord);
    if words + 2 * BETWEEN + widest[0] + widest[1] > w {
        (rows, widest) = rows_of(ui, rebind::short_chord);
    }
    let xbox_x = x + words + BETWEEN;
    let other_x = xbox_x + widest[0] + BETWEEN;
    ui.hairline(x, y - 4, w);
    ui.icon(Icon::Game, [x, y + 4, 22, 24], 15, ROSE);
    line(ui, heading, [x + 32, y + 4, words - 32 + 2, 24], Style { size: 15, ..MAIN }, 0);
    for (name, at) in [("Xbox", xbox_x), ("PlayStation", other_x)] {
        ui.c.text(name, [at, y + 4, 120, 24], 12, 600, DIM, LINE);
    }
    let mut hint = None;
    for (n, ((what, action), [xbox, playstation])) in PAD_KEYS.iter().zip(&rows).enumerate() {
        let top = y + HEAD_H + n as i32 * ROW_H;
        let changed = match action {
            Some(action) => set.pads.changed(*action),
            None => set.vise.is_some_and(|vise| vise.combo != Vise::default().combo || !vise.pad),
        };
        line(ui, t(what), [x, if changed { top - 7 } else { top }, words + 2, CAP_H], MAIN, 0);
        if changed {
            reset(ui, x, top + 17, RESET_PADS + n as u32);
        }
        if let Some(waits) = xbox.iter().position(|c| c.look == Look::Waits) {
            caps(ui, &xbox[waits..=waits], xbox_x, top, w);
            continue;
        }
        caps(ui, xbox, xbox_x, top, w);
        caps(ui, playstation, other_x, top, w);
        #[cfg(test)]
        tests::fits(&playstation[0].says, other_x - x + laid(ui, playstation, w).1, w);
        if playstation.iter().any(|c| c.says.contains("Create") && c.id.is_some_and(|id| ui.hot(id))) {
            hint = Some(top);
        }
    }
    if let Some(top) = hint {
        // Which button that is, over the row: its name stands on no controller.
        let words = t("launcher.info.pad.create");
        let hint_w = (ui.c.text_width(words, 13, 400) + 24).min(340);
        let words_h = ui.c.text_height(words, hint_w - 24, 13, 400);
        // (Under the row where the view ends above it.)
        let over = top - words_h - 22;
        let hint_y = if ui.visible(over, 1) { over } else { top + CAP_H + 6 };
        let at = [other_x.min(x + w - hint_w), hint_y, hint_w, words_h + 16];
        ui.c.round_argb(at, 8, 0xff00_0000 | NIGHT);
        ui.c.round_argb(at, 8, 0x1cffffff);
        ui.c.stroke_round_argb(at, 8, 1.0, 0x50ffffff);
        ui.c.text(words, [at[0] + 12, at[1] + 8, hint_w - 24, words_h], 13, 400, INK, DT_WORDBREAK);
    }
    h
}

/// What is new in this release (3.0 since 2026-12-30; 2.2 before, 2026-12-23): the version as
/// the card's tag, then a line for each headline, two columns wide where
/// the card has the room. Returns the card's height.
fn news(ui: &mut Ui, paint: bool, [x, y, w]: [i32; 3]) -> i32 {
    let version = super::version();
    let at = title(ui, paint, [x, y, w], Icon::Bolt, t("launcher.info.heading.new"), Some(version));
    const LINES: [(Icon, &str); 8] = [
        // 2026-12-30, 3.0: what a player sees, no more than the program does.
        (Icon::Play, "launcher.info.new.play"),
        (Icon::Keyboard, "launcher.info.new.keys"),
        (Icon::Settings, "launcher.info.new.presets"),
        (Icon::Edit, "launcher.info.new.themes"),
        (Icon::Picture, "launcher.info.new.textures"),
        (Icon::Gauge, "launcher.info.new.hangs"),
        (Icon::Bolt, "launcher.info.new.native"),
        (Icon::Screen, "launcher.info.new.mud_vision"),
    ];
    let col_w = (w - 2 * PAD - GAP) / 2;
    let mut bottom = at;
    for (row, pair) in LINES.chunks(2).enumerate() {
        let top = bottom + if row == 0 { 0 } else { 10 };
        let mut row_h = 0;
        for (col, (icon, key)) in pair.iter().enumerate() {
            let cx = x + PAD + col as i32 * (col_w + GAP);
            row_h = row_h.max(step(ui, paint, *icon, TEAL, t(key), [cx, top, col_w], MAIN));
        }
        bottom = top + row_h;
    }
    bottom + 18 - y
}

/// One of a card's short lines: a picture, then the words (wrapped).
/// Returns its height.
fn step(ui: &mut Ui, paint: bool, icon: Icon, tint: u32, text: &str, [x, y, w]: [i32; 3], style: Style) -> i32 {
    let h = ui.c.text_height(text, w - 34, style.size, style.weight).max(20);
    if paint && ui.visible(y, h) {
        ui.icon(icon, [x, y, 22, 20], 15, tint);
        ui.c.text(text, [x + 34, y, w - 34, h], style.size, style.weight, style.rgb, DT_WORDBREAK);
    }
    h
}

/// The VISE menu (2026-12-18, in place of the built-in F11 mod menu's
/// card): how to open it on a keyboard and on a controller, and where to
/// turn it off. Both engines load VISE. Returns the card's height.
fn vise(ui: &mut Ui, paint: bool, [x, y, w]: [i32; 3], set: &Keys) -> i32 {
    let mut at = title(ui, paint, [x, y, w], Icon::Repair, t("launcher.info.heading.vise"), None);
    let place = |at: i32| [x + PAD, at, w - 2 * PAD];
    let opens = set.vise.unwrap_or_default();
    let chord = |playstation| rebind::chord(VISE_COMBOS[opens.combo], playstation);
    // (No line for the controller where VISE's settings have it off.)
    let controller = opens.pad.then(|| (Icon::Game, t("launcher.info.vise.controller").replace("{0}", &chord(false)).replace("{1}", &chord(true))));
    for (icon, words) in [
        Some((Icon::Keyboard, t("launcher.info.vise.keyboard").replace("{0}", &rebind::cap(opens.key)))),
        controller,
        Some((Icon::Layers, t("launcher.info.vise.mods").to_owned())),
    ]
    .into_iter()
    .flatten()
    {
        at += step(ui, paint, icon, ROSE, &words, place(at), MAIN) + 12;
    }
    at - 12 + 18 - y
}

/// The launcher's pages as they are now (2026-12-18, the launcher revamp):
/// each tab with its picture and what it is for in a line, and Play
/// settings beside PLAY. Returns the card's height.
fn pages(ui: &mut Ui, paint: bool, [x, y, w]: [i32; 3]) -> i32 {
    let mut at = title(ui, paint, [x, y, w], Icon::Page, t("launcher.info.heading.pages"), None);
    let place = |at: i32| [x + PAD, at, w - 2 * PAD];
    for (icon, key) in [
        (Icon::Play, "launcher.info.page.home"),
        (Icon::Checklist, "launcher.info.page.checks"),
        (Icon::Folder, "launcher.info.page.saves"),
        (Icon::Layers, "launcher.info.page.mods"),
        (Icon::Star, "launcher.info.page.achievements"),
        (Icon::Stopwatch, "launcher.info.page.benchmark"),
        (Icon::Settings, "launcher.info.page.settings"),
        (Icon::Play, "launcher.info.page.play"),
    ] {
        at += step(ui, paint, icon, ROSE, t(key), place(at), BODY) + 10;
    }
    at - 10 + 18 - y
}

/// What Mudskipper is: two or three short sentences, each on its own, the
/// first in the main ink. Returns the card's height.
fn about(ui: &mut Ui, paint: bool, [x, y, w]: [i32; 3]) -> i32 {
    let mut at = title(ui, paint, [x, y, w], Icon::Info, t("launcher.info.heading.about"), None);
    for (n, sentence) in t("launcher.info.about").lines().enumerate() {
        at += para(ui, paint, sentence, [x + PAD, at, w - 2 * PAD], if n == 0 { MAIN } else { BODY }) + 10;
    }
    at - 10 + 18 - y
}

/// CMAC and standard cmac: a line on what CMAC is, then what it adds, one
/// short line each. The line on AMD's upscaler shows on an AMD card alone
/// (`amd`). Returns the card's height.
fn plus(ui: &mut Ui, paint: bool, [x, y, w]: [i32; 3], amd: bool) -> i32 {
    let mut at = title(ui, paint, [x, y, w], Icon::Bolt, t("launcher.info.heading.differs"), None);
    let place = |at: i32| [x + PAD, at, w - 2 * PAD];
    at += para(ui, paint, t("launcher.info.differs"), place(at), BODY) + 14;
    let adds = [
        (true, "launcher.info.plus.fixes"),
        (true, "launcher.info.plus.speed"),
        (amd, "launcher.info.plus.amd"),
        // 2026-12-23, the learning plan's A5: "Adaptive Engine", on by itself on Radeon and on
        // no other card's Settings page.
        (amd, "launcher.info.plus.learning"),
        (true, "launcher.info.plus.menu"),
        (true, "launcher.info.plus.prompts"),
        (true, "launcher.info.plus.shaders"),
        (true, "launcher.info.plus.saves"),
        (true, "launcher.info.plus.sheet"),
    ];
    for (_, key) in adds.into_iter().filter(|(shown, _)| *shown) {
        at += step(ui, paint, Icon::Check, TEAL, t(key), place(at), MAIN) + 8;
    }

    at - 8 + 18 - y
}

/// Names as small pills, one after another, onto the next line where the
/// width is used up; `tail` (words without a pill) after the last. Returns
/// the height they take.
fn pills(ui: &Ui, paint: bool, names: &[&str], tail: &str, [x, y, w]: [i32; 3]) -> i32 {
    const H: i32 = 26;
    const BETWEEN: i32 = 6;
    let (mut cx, mut cy) = (x, y);
    let mut place = |width: i32| {
        if cx > x && cx + width > x + w {
            (cx, cy) = (x, cy + H + BETWEEN);
        }
        let at = [cx, cy, width, H];
        cx += width + BETWEEN;
        at
    };
    for name in names {
        let at = place(ui.c.text_width(name, 13, 600) + 22);
        if paint && ui.visible(at[1], H) {
            ui.c.round_argb(at, H / 2, 0x14ffffff);
            ui.c.stroke_round_argb(at, H / 2, 1.0, 0x2affffff);
            line(ui, name, [at[0], at[1] - 1, at[2], H], style(13, 600, INK), DT_CENTER);
        }
    }
    if !tail.is_empty() {
        let at = place(ui.c.text_width(tail, 13, 400) + 6);
        if paint && ui.visible(at[1], H) {
            line(ui, tail, [at[0] + 2, at[1] - 1, at[2], H], NOTE, 0);
        }
    }
    cy + H - y
}

/// Credits: who made Mudskipper, what it is built on, whose work it
/// carries and who is thanked. Returns the card's height.
fn credits(ui: &mut Ui, paint: bool, [x, y, w]: [i32; 3]) -> i32 {
    let mut at = title(ui, paint, [x, y, w], Icon::Heart, t("launcher.info.heading.credits"), None);
    let (left, inner) = (x + PAD, w - 2 * PAD);
    // A small word over each group.
    let label = |ui: &Ui, key: &'static str, at: i32| {
        if paint && ui.visible(at, 18) {
            line(ui, t(key), [left, at, inner, 18], LABEL, 0);
        }
        22
    };
    at += para(ui, paint, t("launcher.info.by"), [left, at, inner], style(17, 600, INK)) + 14;
    at += label(ui, "launcher.info.credits.built_label", at);
    at += para(ui, paint, t("launcher.info.credits.built"), [left, at, inner], MAIN) + 14;
    at += label(ui, "launcher.info.credits.work_label", at);
    at += pills(ui, paint, &WORK_FROM, t("launcher.info.credits.others"), [left, at + 2, inner]) + 2 + 14;
    at += label(ui, "launcher.info.credits.thanks_label", at);
    at += pills(ui, paint, &THANKS, "", [left, at + 2, inner]) + 2 + 10;
    at += para(ui, paint, t("launcher.info.credits.thanks"), [left, at, inner], NOTE);
    at + 18 - y
}

/// "Coming soon" where a button will be: a chip, so it reads as not here
/// yet, not as a button that does nothing.
fn soon(ui: &mut Ui, x: i32, y: i32, room: i32) {
    let word = t("launcher.info.soon");
    #[cfg(test)]
    tests::fits(word, ui.chip_w(word), room);
    let _ = room;
    ui.chip(x, y + (BUTTON_H - CHIP_H) / 2, word, Tone::Accent);
}

/// Community: Discord and GitHub, one tile each, one over the other, each
/// with its button; GitHub "coming soon" until there is a link
/// (`super::github_link`). (Updates went to Home's updater on 2026-12-18.)
/// Returns the card's height.
fn community(ui: &mut Ui, paint: bool, [x, y, w]: [i32; 3]) -> i32 {
    const BETWEEN: i32 = 12;
    const TILE_PAD: i32 = 16;
    let mut top = title(ui, paint, [x, y, w], Icon::People, t("launcher.info.heading.community"), None);
    let tile_w = w - 2 * PAD;
    let text_w = tile_w - 2 * TILE_PAD;
    let github = super::github_link().is_some();
    let tiles = [
        (Icon::Chat, "Discord", t("launcher.info.discord.text")),
        (Icon::Code, "GitHub", t(if github { "launcher.info.github.live" } else { "launcher.info.github.text" })),
    ];
    for (n, (icon, name, text)) in tiles.into_iter().enumerate() {
        let text_h = ui.c.text_height(text, text_w, 13, 400);
        let tile_h = 14 + 24 + 8 + text_h + 14 + BUTTON_H + TILE_PAD;
        if paint && ui.visible(top, tile_h) {
            let tx = x + PAD;
            ui.c.round_argb([tx, top, tile_w, tile_h], 8, 0x0cffffff);
            ui.c.stroke_round_argb([tx, top, tile_w, tile_h], 8, 1.0, 0x1cffffff);
            let left = tx + TILE_PAD;
            ui.icon(icon, [left, top + 14, 20, 24], 16, ROSE);
            line(ui, name, [left + 30, top + 14, text_w - 30, 24], style(15, 600, INK), 0);
            ui.c.text(text, [left, top + 46, text_w, text_h], 13, 400, SUBTEXT, DT_WORDBREAK);
            let at = [left, top + 46 + text_h + 14, text_w, BUTTON_H];
            let (button, id) = match n {
                0 => (Some((t("launcher.nav.discord"), Icon::Chat)), DISCORD),
                _ => (github.then(|| (t("launcher.info.github.open"), Icon::Open)), GITHUB),
            };
            match button {
                Some((label, icon)) => {
                    // (Discord's is the page's one thing to do: the accent.)
                    let b = if n == 0 { Button::primary(label) } else { Button::secondary(label) };
                    let b = b.icon(icon);
                    let bw = ui.button_w(&b).max(160).min(at[2]);
                    #[cfg(test)]
                    tests::fits(label, ui.button_w(&b), at[2]);
                    ui.button([at[0], at[1], bw, at[3]], &b, id);
                }
                None => soon(ui, at[0], at[1], at[2]),
            }
        }
        top += tile_h + BETWEEN;
    }
    top - BETWEEN + PAD - y
}

/// The licence line: small but readable, under the last card. Returns its
/// height.
fn licence(ui: &mut Ui, paint: bool, [x, y, w]: [i32; 3]) -> i32 {
    let text = t("launcher.info.official").replace("{0}", super::version());
    if paint && ui.visible(y, 20) {
        ui.icon(Icon::Page, [x + PAD, y, 18, 20], 13, DIM);
    }
    para(ui, paint, &text, [x + PAD + 30, y, w - 2 * PAD - 30], style(13, 400, DIM))
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::ptr::null_mut;
    use std::sync::{Mutex, MutexGuard};

    use mudskipper_core::i18n;
    use mudskipper_menu::keys::bind::pad;
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::Graphics::GdiPlus::*;

    use super::super::kit::{self, Canvas, Hit, Rect, Tables};
    use super::super::{HEIGHT, PAGE, WIDTH};
    use super::*;

    thread_local! {
        /// The sample the page is drawn in on this thread ([`sample`]).
        pub(super) static SAMPLE: Cell<u32> = const { Cell::new(0) };
        /// The language this thread's page is drawn in; `None`: the
        /// display language, as outside the tests.
        static LANGUAGE: Cell<Option<&'static str>> = const { Cell::new(None) };
        /// The region the mouse is over in this thread's pictures.
        static HOT: Cell<Option<u32>> = const { Cell::new(None) };
        /// The texts that did not fit their place in this thread's draws.
        static TIGHT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    /// The text of `key` in this thread's language.
    pub(super) fn t(key: &'static str) -> &'static str {
        match LANGUAGE.get() {
            Some(tag) => i18n::messages(tag).and_then(|all| all.binary_search_by(|(k, _)| (*k).cmp(key)).ok().map(|n| all[n].1)).unwrap_or(key),
            None => i18n::text(key),
        }
    }

    /// Notes a text `width` wide that has `room` to stand in, where it does
    /// not fit.
    pub(super) fn fits(text: &str, width: i32, room: i32) {
        if width > room {
            TIGHT.with_borrow_mut(|tight| tight.push(format!("{text:?} is {width} wide in {room}")));
        }
    }

    /// The kit's requests to a scroll view are kept by the view's name for
    /// every thread together: one draw of this page at a time passes from
    /// here to its `scroll_begin`.
    static SENDING: Mutex<()> = Mutex::new(());

    /// For a picture of the page scrolled down ([`sample`]). New tables do
    /// not know the content's height yet, and a view cannot be sent further
    /// than that: so the view is begun and ended once left of the window,
    /// only to tell the tables the height, and then sent where the sample
    /// wants it.
    pub(super) fn send(ui: &mut Ui, view: Rect, total: i32) -> MutexGuard<'static, ()> {
        let guard = SENDING.lock().unwrap_or_else(|e| e.into_inner());
        let n = SAMPLE.get() as i32;
        if n > 0 {
            ui.scroll_begin(VIEW, [-4 * view[2], view[1], view[2], view[3]]);
            ui.scroll_end(total);
            kit::scroll_to(VIEW, if n == 1 { total } else { (n - 1) * (view[3] - 40) });
        }
        guard
    }

    /// The page drawn off screen as the window draws it, on the window's
    /// ground, in `language` for the choices `c` and the sample `sample`;
    /// written to the shots folder's `info` folder as `name`.bgra where one
    /// is asked for (`MUD_LAUNCHER_SHOTS`). Returns the regions it made and
    /// the texts that did not fit.
    fn picture(name: &str, language: &'static str, c: &Choices, sample: u32) -> (Tables, Vec<String>) {
        static GDIPLUS: std::sync::Once = std::sync::Once::new();
        GDIPLUS.call_once(|| {
            let mut token = 0;
            let startup = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
            // SAFETY: GDI+ is started once for this process's tests.
            unsafe { assert_eq!(GdiplusStartup(&mut token, &startup, null_mut()), Ok) };
        });
        let instant = |mut tables: Tables| {
            tables.instant = true;
            tables
        };
        let mut tables = instant(HOT.get().map_or_else(Tables::default, |id| Tables::with_hot(Hit::Page(id))));
        LANGUAGE.set(Some(language));
        SAMPLE.set(sample);
        TIGHT.take();
        // SAFETY: a 32-bit picture of ours with GDI+ on it, drawn into and
        // released here (as the window's own test draws its pictures).
        unsafe {
            let screen = GetDC(null_mut());
            let dc = CreateCompatibleDC(screen);
            let header = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: WIDTH, biHeight: -HEIGHT, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..Default::default() };
            let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
            let mut bits: *mut std::ffi::c_void = null_mut();
            let dib = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            assert!(!dib.is_null() && !bits.is_null());
            let old = SelectObject(dc, dib);
            SetBkMode(dc, TRANSPARENT as i32);
            let mut graphics = null_mut();
            assert_eq!(GdipCreateFromHDC(dc, &mut graphics), Ok);
            GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
            {
                let canvas = Canvas::new(graphics, dc);
                let mut ui = Ui::new(&canvas, &mut tables, 5_000);
                super::super::shell::backdrop(&mut ui);
                ui.bound(PAGE);
                draw(&mut ui, PAGE, c);
                ui.unbound();
                ui.finish();
            }
            GdipDeleteGraphics(graphics);
            GdiFlush();
            if let Some(dir) = std::env::var_os("MUD_LAUNCHER_SHOTS").map(|dir| std::path::PathBuf::from(dir).join("info")) {
                let _ = std::fs::create_dir_all(&dir);
                let raw = std::slice::from_raw_parts(bits as *const u8, (WIDTH * HEIGHT * 4) as usize);
                let _ = std::fs::write(dir.join(format!("{name}.bgra")), raw);
            }
            SelectObject(dc, old);
            DeleteObject(dib);
            DeleteDC(dc);
            ReleaseDC(null_mut(), screen);
        }
        LANGUAGE.set(None);
        SAMPLE.set(0);
        assert_eq!(tables.motion(), kit::Motion::Still, "{name}: nothing moves once everything is at rest");
        (tables, TIGHT.take())
    }

    /// The cards the page is drawn for: an NVIDIA RTX card (cmac plays), an
    /// AMD card (Mudskipper's own engine), and any other. (An AMD card with
    /// CMAC went with CMAC for AMD, 2026-12-11.)
    fn cards() -> [(&'static str, Choices); 3] {
        let of = |maker| Choices { maker, ..Choices::default() };
        [("nv", of(Maker::NvidiaRtx)), ("amd", of(Maker::Amd)), ("other", of(Maker::Other))]
    }

    fn offers(tables: &Tables, id: u32) -> bool {
        tables.regions().iter().any(|r| r.hit == Hit::Page(id))
    }

    /// Every catalog key this file names is in the English catalog (and so
    /// in all nine: `mudskipper_core::i18n`'s own test), the keys' names
    /// too.
    #[test]
    fn every_text_this_page_names_is_in_the_catalog() {
        let source = concat!(include_str!("page_info.rs"), include_str!("page_info/rebind.rs"));
        let mut seen = 0;
        for piece in source.split("\"launcher.").skip(1) {
            let rest = piece.split('"').next().unwrap_or_default();
            // (This test's own pieces of a key are no keys.)
            if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.') {
                continue;
            }
            let key = format!("launcher.{rest}");
            assert!(i18n::english(&key).is_some(), "{key} is not in locales/en.json");
            seen += 1;
        }
        assert!(seen > 40, "{seen}");
        for (_, what) in KEYS {
            assert!(i18n::english(what).is_some(), "{what} is not in locales/en.json");
        }
    }

    /// In all nine languages and on every card: no text is cut off, the
    /// page is longer than its view and scrolls to its end, and what can be
    /// clicked is what is live. Discord always; GitHub and Updates only
    /// once there is a link and the update check is on, "coming soon"
    /// until then.
    #[test]
    fn the_page_fits_and_offers_what_is_live_in_every_language() {
        for (tag, _) in i18n::languages() {
            for (card, c) in cards() {
                for sample in [0, 2, 1] {
                    let name = format!("{tag}-{card}-{sample}");
                    let (tables, tight) = picture(&name, tag, &c, sample);
                    assert!(tight.is_empty(), "{name}: {tight:?}");
                    for r in tables.regions() {
                        let [x, y, w, h] = r.at;
                        assert!(x >= PAGE[0] && y >= PAGE[1] && x + w <= PAGE[0] + PAGE[2] && y + h <= PAGE[1] + PAGE[3], "{name}: {r:?}");
                    }
                    // The community's card is the last: under the fold from
                    // the top, in view at the end.
                    let github = super::super::github_link().is_some();
                    match sample {
                        0 => assert!(!offers(&tables, DISCORD), "{name}: the page is longer than its view"),
                        1 => {
                            assert!(offers(&tables, DISCORD), "{name}: Discord's button is live");
                            assert_eq!(offers(&tables, GITHUB), github, "{name}");
                        }
                        _ => {}
                    }
                    assert!(github || !offers(&tables, GITHUB), "{name}: GitHub is coming soon, not a button");
                }
            }
        }
    }

    /// The keys' card in every language: as it is, while a key and while buttons are waited for,
    /// and with much changed. Nothing is cut off, and what can be clicked stands in the page.
    #[test]
    fn the_keys_can_be_changed_in_every_language() {
        const CHANGED: &str = "hotkey_menu = PageDown, Backspace\nhotkey_panel = NumMultiply, Insert, F3\nhotkey_specs = F7\nhotkey_first_person = none\nhotkey_mouse_slower = Num4\n\
            pad_menu = DpadLeft+DpadRight+View, View+Menu+R3\npad_first_person = LB+DpadUp+R3\n";
        let c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        let press = |who, second| click(null_mut(), id_of(who, second), &c);
        for (tag, _) in i18n::languages() {
            let shown = |state: &str, wanted: &[u32]| {
                let name = format!("{tag}-keys-{state}");
                // (The card is not whole in the view from the page's top.)
                let mut found = Vec::new();
                for sample in [0, 2] {
                    let (tables, tight) = picture(&format!("{name}-{sample}"), tag, &c, sample);
                    assert!(tight.is_empty(), "{name}: {tight:?}");
                    for r in tables.regions() {
                        let [x, y, w, h] = r.at;
                        assert!(x >= PAGE[0] && y >= PAGE[1] && x + w <= PAGE[0] + PAGE[2] && y + h <= PAGE[1] + PAGE[3], "{name}: {r:?}");
                        found.push(r.hit);
                    }
                }
                for &id in wanted {
                    assert!(found.contains(&Hit::Page(id)), "{name}: {id}");
                }
                found
            };
            let dir = tempfile::tempdir().unwrap();
            let vise = dir.path().join("VISE");
            for folder in [dir.path().join("cmac"), vise.join("plugins")] {
                std::fs::create_dir_all(folder).unwrap();
            }
            std::fs::write(vise.join("vise_core.dll"), b"MZ").unwrap();
            std::fs::write(vise.join("plugins/vise-menu.asi"), b"MZ").unwrap();
            let files = || rebind::at(Some(super::super::super::keys_file::Place { home: dir.path().to_owned(), vise: Some(vise.clone()), ..Default::default() }));
            files();
            let menu = id_of(Who::Key(Hotkey::Menu, 0), false);
            // (With the mouse over the PlayStation column's first chord: which button Create is.)
            HOT.set(Some(id_of(Who::Pad(PadAction::Menu, 0), true)));
            let found = shown("set", &[menu, menu + 2, id_of(Who::ViseKey, false), id_of(Who::Pad(PadAction::Menu, 1), true), id_of(Who::VisePad, false)]);
            HOT.set(None);
            assert!(!found.contains(&Hit::Page(RESET_ALL)) && !found.contains(&Hit::Page(RESET_KEYS)), "{tag}: nothing to reset");
            press(Who::Key(Hotkey::FirstPerson, 0), false);
            assert!(waits());
            shown("waits", &[id_of(Who::Key(Hotkey::FirstPerson, 0), false)]);
            LANGUAGE.set(Some(tag));
            key(0x7A, 0);
            assert!(waits());
            shown("refused", &[id_of(Who::Key(Hotkey::FirstPerson, 0), false)]);
            // (Held down since before: not a new press.)
            key(0x1B, 1 << 30);
            assert!(waits());
            key(0x1B, 0);
            assert!(!waits() && was_given(0x1B));
            press(Who::Pad(PadAction::Menu, 1), true);
            shown("buttons", &[id_of(Who::Pad(PadAction::Menu, 1), false)]);
            // One button alone: refused, and the longest line the controller's rows can have.
            LANGUAGE.set(Some(tag));
            for buttons in [0, pad::LB, 0] {
                held(Some(buttons));
            }
            assert!(waits() && rebind::line_of_pads());
            LANGUAGE.set(Some(tag));
            assert_eq!(rebind::line(), (t("launcher.info.keys.no.few").to_owned(), true));
            shown("few", &[id_of(Who::Pad(PadAction::Menu, 1), false)]);
            stop_waiting();
            assert!(!waits());
            // The second key of the menu's taken by the specs, which had F5: said in a line.
            press(Who::Key(Hotkey::Specs, 0), false);
            LANGUAGE.set(Some(tag));
            key(0x79, 0);
            assert!(!waits());
            shown("moved", &[RESET_ALL, RESET_KEYS, RESET_KEYS + 4]);
            // (There was none: it was made where an update leaves it.)
            let own = dir.path().join("cmac-engine/controls.ini");
            assert!(own.is_file());
            std::fs::write(&own, CHANGED).unwrap();
            files();
            shown("changed", &[RESET_ALL, RESET_KEYS, RESET_KEYS + 2, RESET_KEYS + 4, RESET_KEYS + 6, RESET_KEYS + 9, RESET_PADS, RESET_PADS + 1]);
            // One row, then all of them.
            click(null_mut(), RESET_KEYS + 9, &c);
            click(null_mut(), RESET_PADS + 1, &c);
            let text = || std::fs::read_to_string(&own).unwrap();
            assert!(!text().contains("mouse_slower") && !text().contains("pad_first") && text().contains("hotkey_specs"), "{}", text());
            click(null_mut(), RESET_ALL, &c);
            assert_eq!(text(), "");
            rebind::at(None);
        }
    }

    /// Without a change the caps are the keys the game always had; the names thanked are
    /// the ones the Info tab had.
    #[test]
    fn the_caps_are_todays_keys_and_the_thanks_are_kept() {
        let set = Keys { vise: Some(Vise::default()), ..Keys::default() };
        let says = |caps: Vec<Cap>| caps.into_iter().map(|c| c.says).collect::<Vec<_>>();
        let keys: Vec<_> = KEYS.iter().map(|(of, _)| says(key_caps(of, &set, None)).join(" / ")).collect();
        assert_eq!(keys, ["F1 / F10", "F2", "F3 / F9", "F4", "F5", "F6", "F7", "F8", "F11", "[ / ]", "Insert"]);
        let pads = PAD_KEYS.map(|(_, action)| pad_caps(action, &set, rebind::short_chord, None).map(|caps| says(caps).join(" / ")));
        assert_eq!(
            pads,
            [["View + Menu / LB + RB + View", "Create + Options / L1 + R1 + Create"], ["View + R3", "Create + R3"], ["RB + \u{2190}", "R1 + \u{2190}"]]
        );
        // VISE's own settings have the controller off: none, and a click gives it one.
        let off = Keys { vise: Some(Vise { pad: false, ..Vise::default() }), ..Keys::default() };
        for caps in pad_caps(None, &off, rebind::short_chord, None) {
            assert!(caps.len() == 1 && caps[0].says == t("launcher.info.keys.none") && caps[0].id.is_some());
        }
        // F11 is the full screen's, and VISE's are not to be clicked where it is not installed.
        let clickable = |caps: Vec<Cap>| caps.iter().all(|c| c.id.is_some());
        assert_eq!(KEYS.iter().filter(|(of, _)| !clickable(key_caps(of, &set, None))).count(), 1);
        let without = Keys::default();
        assert!(!clickable(key_caps(&Of::Vise, &without, None)) && pad_caps(None, &without, rebind::chord, None).into_iter().all(|c| !clickable(c)));
        // Every cap has a number of its own, clear of the page's others.
        let mut ids: Vec<u32> = every_cap().flat_map(|who| [id_of(who, false), id_of(who, true)]).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 2 * every_cap().count());
        assert!(ids.iter().all(|&id| (CAPS..RESET_KEYS).contains(&id)));
        for (what, _) in PAD_KEYS {
            assert!(i18n::english(what).is_some(), "{what}");
        }
        for name in ["fxceless", "DexNom", "Belobug", "FQY55kai", "myokex"] {
            assert!(THANKS.contains(&name), "{name}");
        }
        for name in ["larp-amd", "vodka", "MiniXS", "Darner", "GIMZZY", "DropItLikeItsHot", "OceanDrive"] {
            assert!(WORK_FROM.contains(&name), "{name}");
        }
    }
}
