//! Play settings (2026-12-18, the launcher revamp): the arrow at PLAY's right end (a button of
//! its own beside PLAY until 2026-12-30) opens a small menu under PLAY, or over it where there
//! is no room under it, modelled on the launch menu:
//!
//! - **Prepare and play**: the compile-before-play path for this start
//!   (`window::compile_first`), whatever "Always compile pipelines before
//!   playing" is set to; the setting is not changed.
//! - **Play now**: this start skips the question and the pipelines left
//!   (`PLAY_NOW`, as the question's Play now); they are made as it goes, so
//!   it may hitch and stutter while they build.
//! - **Play without mods**: this start loads no mods, VISE plugins or
//!   scripts (`CMAC_NO_MODS=1`), for this start only; nothing is moved or
//!   saved.
//! - **Mods**: the Mods page, to choose what loads.
//!
//! Escape, a click outside it or a choice closes it; the arrows, Enter and a
//! controller's d-pad and A reach every choice (`controls`), B closes it.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use mudskipper_core::i18n::text as t;

use super::kit::{DIM, Hit, INK, Icon, LINE, ROSE, Rect, Ui, mix, with_alpha};
use super::{Own, TOP_H, lh, lw};

/// The choices, by their place in the menu.
pub(super) const PREPARE: u8 = 0;
pub(super) const NOW: u8 = 1;
pub(super) const NO_MODS: u8 = 2;
pub(super) const MODS: u8 = 3;
const CHOICES: [(Icon, &str, &str); 4] = [
    (Icon::Layers, "launcher.play_menu.prepare", "launcher.play_menu.prepare.text"),
    (Icon::Bolt, "launcher.play_menu.now", "launcher.play_menu.now.text"),
    (Icon::Play, "launcher.play_menu.no_mods", "launcher.play_menu.no_mods.text"),
    (Icon::Folder, "launcher.play_menu.mods", "launcher.play_menu.mods.text"),
];

/// One choice's height, the menu's width, its inner margin and the least room
/// to the window's edges.
const ITEM_H: i32 = 58;
const MENU_W: i32 = 400;
const PAD: i32 = 8;
const EDGE: i32 = 10;

thread_local! {
    /// The menu is open (the painting thread's: the window's, each test's own).
    static OPEN: Cell<bool> = const { Cell::new(false) };
}

/// How the next start goes, chosen in the menu: 0 as PLAY, [`PREPARE`] or
/// [`NOW`]. Taken by the start it is for (`window::act`).
static HOW: AtomicU8 = AtomicU8::new(u8::MAX);
/// The next start loads no mods ([`NO_MODS`]); taken by `launcher::start`.
static WITHOUT_MODS: AtomicBool = AtomicBool::new(false);

pub(super) fn is_open() -> bool {
    OPEN.get()
}

pub(super) fn set_open(open: bool) {
    OPEN.set(open);
}

/// Prepare and play or Play now asked for this start (once).
pub(super) fn ask(how: u8) {
    HOW.store(how, Ordering::Release);
}

/// What the menu asked of this start, taken: [`PREPARE`], [`NOW`] or none.
pub(super) fn take_how() -> Option<u8> {
    Some(HOW.swap(u8::MAX, Ordering::AcqRel)).filter(|&h| h == PREPARE || h == NOW)
}

/// Play without mods asked for the next start.
pub(super) fn without_mods() {
    WITHOUT_MODS.store(true, Ordering::Release);
}

/// Nothing asked from the menu any more (PLAY itself, or the question put
/// away).
pub(super) fn forget() {
    HOW.store(u8::MAX, Ordering::Release);
    WITHOUT_MODS.store(false, Ordering::Release);
}

/// `c` for the start that is beginning (`launcher::start`): with the
/// switch that loads no mods where Play without mods was asked, for this
/// start alone (the choices kept are not changed).
pub(super) fn for_this_start(mut c: super::Choices) -> super::Choices {
    if WITHOUT_MODS.swap(false, Ordering::AcqRel) {
        let switch = "CMAC_NO_MODS=1";
        c.extra = if c.extra.trim().is_empty() { switch.to_owned() } else { format!("{};{switch}", c.extra.trim()) };
    }
    c
}

/// The menu's rows from the top, each with what a press on it is and its
/// name, for the keys (2026-12-22, `controls`).
pub(super) fn rows() -> Vec<(Hit, String)> {
    CHOICES.iter().enumerate().map(|(n, (_, title, _))| (Hit::Own(Own::PlayChoice(n as u8)), t(title).to_owned())).collect()
}

/// Where the menu stands: under PLAY as it was drawn in this paint, or over
/// it where the window ends before the menu would; in PLAY's middle as far as
/// the window's edges let it. `None` where PLAY has no arrow now (a job has
/// begun): the menu closes then.
pub(super) fn place(ui: &Ui) -> Option<Rect> {
    let [(play, _), (arrow, _)] = [ui.region(Hit::Own(Own::Play))?, ui.region(Hit::Own(Own::PlaySettings))?];
    let h = 2 * PAD + CHOICES.len() as i32 * ITEM_H;
    let middle = (play[0] + arrow[0] + arrow[2]) / 2;
    let x = (middle - MENU_W / 2).clamp(EDGE, lw() - EDGE - MENU_W);
    let under = play[1] + play[3] + 8;
    let y = if under + h + EDGE <= lh() { under } else { (play[1] - 8 - h).max(TOP_H + EDGE) };
    Some([x, y, MENU_W, h])
}

/// The menu in `at` ([`place`]), over everything under it (`window::draw_over`
/// has covered what is under it: only its choices answer the mouse while it
/// is open).
pub(super) fn draw(ui: &mut Ui, at: Rect) {
    ui.c.round_argb([at[0] + 2, at[1] + 6, at[2], at[3]], 14, 0x50000000);
    ui.c.round_argb(at, 12, 0xff21172f);
    ui.c.stroke_round_argb(at, 12, 1.0, 0x33ffffff);
    for (n, (icon, title, text)) in CHOICES.into_iter().enumerate() {
        let row = [at[0] + PAD, at[1] + PAD + n as i32 * ITEM_H, at[2] - 2 * PAD, ITEM_H];
        if n as u8 == MODS {
            ui.hairline(row[0] + 10, row[1], row[2] - 20);
        }
        let hover = ui.hit(row, Own::PlayChoice(n as u8));
        ui.c.round_argb([row[0], row[1] + 3, row[2], row[3] - 6], 8, with_alpha(0xffffff, 0.08 * hover));
        ui.icon(icon, [row[0] + 10, row[1], 24, row[3]], 15, ROSE);
        let ink = mix(0xff00_0000 | INK, 0xffff_ffff, hover) & 0x00ff_ffff;
        ui.c.text(t(title), [row[0] + 44, row[1] + 9, row[2] - 54, 22], 14, 600, ink, LINE);
        ui.c.text(t(text), [row[0] + 44, row[1] + 30, row[2] - 54, 20], 12, 400, DIM, LINE);
        // (How many mods the Mods page holds, at the Mods choice's right.)
        let count = super::library::mod_count();
        if n as u8 == MODS && count > 0 {
            ui.c.text(&count.to_string(), [row[0] + row[2] - 60, row[1] + 9, 48, 22], 14, 600, DIM, LINE | windows_sys::Win32::Graphics::Gdi::DT_RIGHT);
        }
    }
}
