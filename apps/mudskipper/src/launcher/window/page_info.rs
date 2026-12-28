//! The Info page (2026-12-10, the launcher rework): short cards that are easy to read, in
//! a scroll view.
//!
//! The user, 2026-12-10, about the tab this replaces (three columns of small
//! text): (words left out)
//!, (words left out), (words left out)
//!, (words left out)
//!.
//!
//! The page keeps nothing of its own but where its scroll view stands, and
//! the kit keeps that. `draw` runs while the window's state is locked: it
//! calls nothing of the window that takes a window; `click` does.

#[cfg(not(test))]
use mudskipper_core::i18n::text as t;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{DRAW_TEXT_FORMAT, DT_CENTER, DT_WORDBREAK};

use super::super::choices::{Choices, Maker};
use super::kit::{BUTTON_H, Button, CHIP_H, DIM, INK, Icon, LINE, ROSE, Rect, SUBTEXT, TEAL, Tone, Ui};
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

/// The keys in the game (2026-12-18, the launcher revamp: the built-in F11
/// mod menu is gone; the VISE menu, which both engines load, opens with
/// Insert): the keys and what they do (a catalog key). Each looked up again on
/// 2026-12-28 (the owner: (words left out)): cmac's
/// `gameinput` (F1, F10, F3, F9, F2, F4, F5, F7, F11), `gameinput/mouse.rs`
/// (F6, F8, `[` and `]`), and VISE's own keys (Insert).
const KEYS: [(&str, &str); 11] = [
    ("F1 / F10", "launcher.info.key.menu"),
    ("F2", "launcher.info.key.record"),
    ("F3 / F9", "launcher.info.key.perf"),
    ("F4", "launcher.info.key.mark"),
    ("F5", "launcher.info.key.specs"),
    ("F6", "launcher.info.key.mouse"),
    ("F7", "launcher.info.key.first_person"),
    ("F8", "launcher.info.key.car_camera"),
    ("F11", "launcher.info.key.full_screen"),
    ("[ / ]", "launcher.info.key.mouse_speed"),
    ("Insert", "launcher.info.key.vise"),
];

/// The same on a controller (2026-12-28, the owner: (words left out)
///; it stood among the keyboard's keys): what it does, then the buttons on an Xbox
/// controller and on a PlayStation one, `{}` being the d-pad's left in the player's language. From
/// `gameinput` (the menu's two ways, first person) and VISE's first choice of buttons.
const PAD_KEYS: [(&str, &str, &str); 3] = [
    ("launcher.info.key.menu", "View + Menu / LB + RB + View", "Create + Options / L1 + R1 + Create"),
    ("launcher.info.key.first_person", "View + R3", "Create + R3"),
    ("launcher.info.key.vise", "RB + {}", "R1 + {}"),
];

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

/// Draws the page in `area` (layout units: everything right of the left
/// panel, under the top bar and above the bottom bar) for the choices `c`.
/// Called at every paint.
pub(super) fn draw(ui: &mut Ui, area: Rect, c: &Choices) {
    let [x, y, w, h] = ui.page_header(area, t("launcher.nav.info"), t("launcher.info.sub"));
    // Whether cmac's engine (CMAC) plays the next run: the keys only it
    // has are lit then, and the card says so.
    let cmac = true;
    let amd = c.maker == Maker::Amd;
    let half = (w - GAP) / 2;
    let right = x + w - half;

    // Measured first, then drawn: a card's ground is drawn before what
    // stands on it, and two cards side by side are as high as the higher.
    let news_h = news(ui, false, [x, 0, w]);
    let keys_h = keys(ui, false, [x, 0, w], cmac);
    let second = vise(ui, false, [x, 0, half]).max(about(ui, false, [right, 0, half]));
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
        keys(ui, true, [x, at, w], cmac);
    }
    at += keys_h + GAP;
    if ui.visible(at, second) {
        ui.card([x, at, half, second]);
        vise(ui, true, [x, at, half]);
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
        _ => {}
    }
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

/// The width the caps of `names` take ("F1 / F10" is two keys).
fn caps_width(ui: &Ui, names: &str) -> i32 {
    names.split(" / ").map(|key| cap_width(ui, key) + CAP_GAP).sum::<i32>() - CAP_GAP
}

/// The caps of `names` from `x`, `y`: each a key seen from above, its face
/// a shade lighter than the rim under it. Quieter where not `lit` (a key
/// the engine chosen does not have).
fn caps(ui: &Ui, names: &str, x: i32, y: i32, lit: bool) {
    let (rim, edge, face, ink) = if lit { (0x16ffffff, 0x40ffffff, 0x1cffffff, INK) } else { (0x0cffffff, 0x20ffffff, 0x0cffffff, DIM) };
    let mut cx = x;
    for key in names.split(" / ") {
        let w = cap_width(ui, key);
        ui.c.round_argb([cx, y, w, CAP_H], 7, rim);
        ui.c.stroke_round_argb([cx, y, w, CAP_H], 7, 1.0, edge);
        ui.c.round_argb([cx + 2, y + 2, w - 4, CAP_H - 7], 5, face);
        ui.c.text(key, [cx, y - 2, w, CAP_H], 13, 600, ink, LINE | DT_CENTER);
        cx += w + CAP_GAP;
    }
}

/// Keys in the game: a grid of key caps, each with what it does in a word
/// or two, and "CMAC only" under the ones the CMAC engine alone has
/// (`super::INFO_KEYS`). Under the grid, what that means for the engine the
/// next run plays. Returns the card's height.
fn keys(ui: &mut Ui, paint: bool, [x, y, w]: [i32; 3], cmac: bool) -> i32 {
    let mut at = title(ui, paint, [x, y, w], Icon::Keyboard, t("launcher.info.heading.keys"), None);
    let inner = w - 2 * PAD;
    let col_w = (inner - (KEY_COLS as i32 - 1) * GAP) / KEY_COLS as i32;
    // The words begin at the same place in every cell: after the widest caps.
    let caps_w = KEYS.iter().map(|(names, _)| caps_width(ui, names)).max().unwrap_or(CAP_W);
    let (label_x, label_w) = (caps_w + 14, col_w - caps_w - 14);
    // Each key's words: their height (two lines where a language needs
    // them), and with the line under them.
    let heights: Vec<i32> = KEYS.iter().map(|(_, what)| ui.c.text_height(t(what), label_w, 14, 600)).collect();
    // (No key is the CMAC engine's alone since 2026-12-18: the note on that
    // under the grid went.)
    let _ = cmac;
    for (keys, heights) in KEYS.chunks(KEY_COLS).zip(heights.chunks(KEY_COLS)) {
        let row_h = heights.iter().copied().max().unwrap_or(0).max(CAP_H) + 16;
        if paint && ui.visible(at, row_h) {
            for (col, ((names, what), label_h)) in keys.iter().zip(heights).enumerate() {
                let cx = x + PAD + col as i32 * (col_w + GAP);
                caps(ui, names, cx, at + (row_h - CAP_H) / 2, true);
                let ty = at + (row_h - label_h) / 2;
                ui.c.text(t(what), [cx + label_x, ty, label_w, *label_h], 14, 600, INK, DT_WORDBREAK);
            }
        }
        at += row_h;
    }
    at + pad_keys(ui, paint, [x + PAD, at + 10, inner]) + 10 + 8 - y
}

/// The controller's buttons under the keys: a line each, in two columns, Xbox and PlayStation.
/// Returns their height.
fn pad_keys(ui: &mut Ui, paint: bool, [x, y, w]: [i32; 3]) -> i32 {
    const HEAD_H: i32 = 34;
    const ROW_H: i32 = CAP_H + 12;
    const BETWEEN: i32 = 28;
    let h = HEAD_H + PAD_KEYS.len() as i32 * ROW_H;
    if !paint || !ui.visible(y, h) {
        return h;
    }
    let left = t("launcher.info.pad.left");
    let rows = PAD_KEYS.map(|(what, xbox, playstation)| (t(what), xbox.replace("{}", left), playstation.replace("{}", left)));
    let heading = t("launcher.info.heading.controller");
    let mut widest = [ui.c.text_width(heading, 15, 600) + 32, 0];
    for (what, xbox, _) in &rows {
        widest[0] = widest[0].max(ui.c.text_width(what, 14, 600));
        widest[1] = widest[1].max(caps_width(ui, xbox));
    }
    let xbox_x = x + widest[0] + BETWEEN;
    let other_x = xbox_x + widest[1] + BETWEEN;
    ui.hairline(x, y - 4, w);
    ui.icon(Icon::Game, [x, y + 4, 22, 24], 15, ROSE);
    line(ui, heading, [x + 32, y + 4, widest[0] - 32 + 2, 24], Style { size: 15, ..MAIN }, 0);
    for (name, at) in [("Xbox", xbox_x), ("PlayStation", other_x)] {
        ui.c.text(name, [at, y + 4, 120, 24], 12, 600, DIM, LINE);
    }
    for (n, (what, xbox, playstation)) in rows.iter().enumerate() {
        let top = y + HEAD_H + n as i32 * ROW_H;
        line(ui, what, [x, top, widest[0] + 2, CAP_H], MAIN, 0);
        caps(ui, xbox, xbox_x, top, true);
        caps(ui, playstation, other_x, top, true);
        #[cfg(test)]
        tests::fits(playstation, other_x - x + caps_width(ui, playstation), w);
    }
    h
}

/// What is new in this release (2.2 since 2026-12-23; 2026-12-18, 1.6, then 2.0 the same day, the user: (words left out)
///): the version as
/// the card's tag, then a line for each headline, two columns wide where
/// the card has the room. Returns the card's height.
fn news(ui: &mut Ui, paint: bool, [x, y, w]: [i32; 3]) -> i32 {
    let version = super::version();
    let at = title(ui, paint, [x, y, w], Icon::Bolt, t("launcher.info.heading.new"), Some(version));
    const LINES: [(Icon, &str); 8] = [
        // 2026-12-23, 2.2: what a player sees, the additions alone (no line
        // on a fault met on the way), as the Discord post has them.
        (Icon::Heart, "launcher.info.new.one_engine"),
        (Icon::Star, "launcher.info.new.achievements"),
        (Icon::Bulb, "launcher.info.new.reflections"),
        (Icon::Settings, "launcher.info.new.menus"),
        (Icon::Globe, "launcher.info.new.weather"),
        (Icon::Stopwatch, "launcher.info.new.benchmark"),
        (Icon::Bolt, "launcher.info.new.smooth"),
        (Icon::Home, "launcher.info.new.launcher"),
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
fn vise(ui: &mut Ui, paint: bool, [x, y, w]: [i32; 3]) -> i32 {
    let mut at = title(ui, paint, [x, y, w], Icon::Repair, t("launcher.info.heading.vise"), None);
    let place = |at: i32| [x + PAD, at, w - 2 * PAD];
    for (icon, key) in [
        (Icon::Keyboard, "launcher.info.vise.keyboard"),
        (Icon::Game, "launcher.info.vise.controller"),
        (Icon::Layers, "launcher.info.vise.mods"),
    ] {
        at += step(ui, paint, icon, ROSE, t(key), place(at), MAIN) + 12;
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
        (Icon::Home, "launcher.info.page.home"),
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
        // 2026-12-23, the learning plan's A5: "Adaptive Engine", on by itself on Radeon; built in
        // and off until tested on any other card.
        (amd, "launcher.info.plus.learning"),
        (!amd, "launcher.info.plus.testing"),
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
        let mut tables = instant(Tables::default());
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
        let source = include_str!("page_info.rs");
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

    /// "F1 / F10" is two keys' caps, side by side; the names thanked are
    /// the ones the Info tab had.
    #[test]
    fn keys_split_into_caps_and_the_thanks_are_kept() {
        assert_eq!("F1 / F10".split(" / ").collect::<Vec<_>>(), ["F1", "F10"]);
        // The built-in F11 mod menu is gone; the VISE menu is listed with its
        // key (2026-12-18), and F11 is the full screen's (2026-12-27).
        assert!(KEYS.contains(&("F11", "launcher.info.key.full_screen")));
        assert!(KEYS.iter().any(|(names, what)| *names == "Insert" && *what == "launcher.info.key.vise"));
        // The brackets are two keys, and what a controller does stands with the controller's
        // buttons alone (2026-12-28), first person among it.
        assert_eq!("[ / ]".split(" / ").collect::<Vec<_>>(), ["[", "]"]);
        assert!(KEYS.iter().all(|(names, _)| !names.contains("View") && !names.contains("R3")));
        assert!(PAD_KEYS.contains(&("launcher.info.key.first_person", "View + R3", "Create + R3")));
        for (what, xbox, playstation) in PAD_KEYS {
            assert!(i18n::english(what).is_some() && xbox != playstation, "{what}");
        }
        for name in ["fxceless", "DexNom", "Belobug", "FQY55kai", "myokex"] {
            assert!(THANKS.contains(&name), "{name}");
        }
        for name in ["larp-amd", "vodka", "MiniXS", "Darner", "GIMZZY", "DropItLikeItsHot", "OceanDrive"] {
            assert!(WORK_FROM.contains(&name), "{name}");
        }
    }
}
