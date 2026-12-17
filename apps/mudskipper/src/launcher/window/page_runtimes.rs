//! The Components page (2026-12-10, the launcher rework; the user: "add the
//! runtimes tab before console, add the ones that we need for each thing,
//! make it cleaner than vodkas that looks messy", and later "runtimes call
//! it something else": it is called Components where a player sees it). The
//! layout idea is vodka's Runtimes page (skuza-oss/vodka,
//! GPL-3.0-or-later): a header with the count and one row per item. Ours
//! shows a file name only where something is missing, and at most two
//! buttons on a row. The list's own code is `launcher\runtimes.rs`.
//!
//! - A header card: "7 of 8 ready", **Check again**, **Open folder**.
//! - What "Add files..." last came to, as a banner, until the next action.
//! - One row per item this PC's card and engine need: its name and version,
//!   a small tag for what it is for, where it is, and its state as a chip.
//!   What is built in is one line and no more. What is ready in a folder
//!   names the folder and has **Open folder**. A row that is not ready says
//!   in one sentence what the game does without it, and has **Add
//!   files...** where a player can supply them.
//!
//! Everything is laid out from the area the window gives (its size is the
//! window's to choose). `draw` runs while the window's state is locked: it
//! calls nothing of the window's; `click` may.

use mudskipper_core::i18n::{format as tf, text as t};
use windows_sys::Win32::Foundation::HWND;

use super::super::choices::Choices;
use super::super::runtimes::{self, Id, Item, Level, List, Place, State};
use super::kit::{BUTTON_H, Button, CARD_ARGB, CHIP_H, DIM, INK, Icon, LINE, NIGHT, Rect, Row, SUBTEXT, Tone, Ui, mix, with_alpha};

/// The header's buttons.
const CHECK: u32 = 1;
const OPEN: u32 = 2;
/// A row's buttons: these and the row's number ([`Id`] as a number).
const ADD: u32 = 100;
const OPEN_ROW: u32 = 200;

/// The header card's height, and the gap under a card.
const HEAD: i32 = 68;
const GAP: i32 = 12;
/// How far the list fades out at an edge that rows go on beyond: enough to
/// soften a row the edge cuts, not so far that a whole row looks greyed.
const FADE: i32 = 24;

/// The sample state the pictures are drawn in ([`sample`]).
#[cfg(test)]
static SAMPLE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// What the page shows for the choices `c`: the last look's rows (looked at
/// again where the choices are for another engine now).
#[cfg(not(test))]
fn shown(c: &Choices) -> List {
    runtimes::follow(c);
    runtimes::list()
}

/// In the tests: the sample state asked for, for the card of `c`.
#[cfg(test)]
fn shown(c: &Choices) -> List {
    runtimes::samples::show(c, SAMPLE.load(std::sync::atomic::Ordering::Relaxed))
}

/// A row's colour, from what its state means for a run.
fn tone(item: &Item) -> Tone {
    match item.level() {
        Level::Good => Tone::Good,
        Level::Quiet => Tone::Idle,
        Level::Recommended => Tone::Warn,
        Level::Problem => Tone::Bad,
    }
}

/// How many rows want a look (red or amber), and the header's colour.
fn attention(list: &List) -> (usize, Tone) {
    let of = |level: Level| list.items.iter().filter(|i| i.level() == level).count();
    let (problems, recommended) = (of(Level::Problem), of(Level::Recommended));
    let tone = match (list.known, problems, recommended) {
        (false, ..) => Tone::Busy,
        (_, 1.., _) => Tone::Bad,
        (_, _, 1..) => Tone::Warn,
        _ => Tone::Good,
    };
    (problems + recommended, tone)
}

/// The row a button's number names: `base` and the row's own number.
fn row_of(id: u32, base: u32) -> Option<Id> {
    Id::ALL.get(id.checked_sub(base)? as usize).copied()
}

/// Draws the page in `area` (layout units: what the window leaves for a
/// page) for the choices `c`. Called at every paint.
pub(super) fn draw(ui: &mut Ui, area: Rect, c: &Choices) {
    let list = shown(c);
    let [x, y, w, h] = ui.page_header(area, t("launcher.nav.runtimes"), t("launcher.runtimes.sub"));
    // 2026-12-17. This is a drill-down from Ready Check.
    ui.button_right(x + w, area[1] + 30, &Button::secondary(t("launcher.nav.checks")),
        super::Own::Hub(super::hub::Action::Go(super::Page::Checks)));
    // The header card: the count, what it means, and the two buttons.
    ui.card([x, y, w, HEAD]);
    let (wanting, colour) = attention(&list);
    ui.dot(x + 24, y + HEAD / 2, colour, list.looking);
    let by = y + (HEAD - BUTTON_H) / 2;
    let again = Button::secondary(t("launcher.runtimes.check_again")).icon(Icon::Refresh).enabled(!list.looking);
    let left = ui.button_right(x + w - 16, by, &again, CHECK);
    let left = ui.button_right(left, by, &Button::quiet(t("launcher.runtimes.open_folder")).icon(Icon::Folder), OPEN);
    let room = (left - (x + 44)).max(0);
    if list.known {
        let (ready, of) = list.ready();
        let line = if wanting == 0 { t("launcher.runtimes.all_ready").to_owned() } else { tf("launcher.runtimes.to_fix", &[&wanting]) };
        ui.c.text(&tf("launcher.runtimes.count", &[&ready, &of]), [x + 44, y + 12, room, 24], 16, 600, INK, LINE);
        ui.c.text(&line, [x + 44, y + 36, room, 20], 13, 400, SUBTEXT, LINE);
    } else {
        ui.c.text(t("launcher.runtimes.checking"), [x + 44, y, room, HEAD], 16, 600, INK, LINE);
    }
    let mut top = y + HEAD + GAP;
    // What the last "Add files..." or "Open folder" came to.
    if let Some((good, said)) = &list.said {
        let said_h = ui.c.text_height(said, w - 44, 13, 600).max(20) + 24;
        ui.banner([x, top, w, said_h], if *good { Tone::Good } else { Tone::Bad });
        ui.c.text(said, [x + 22, top + 12, w - 44, said_h - 24], 13, 600, INK, windows_sys::Win32::Graphics::Gdi::DT_WORDBREAK);
        top += said_h + GAP;
    }
    // The rows, in a card of their own: as high as its rows where they fit
    // the room that is left, and scrolling where they do not.
    let room = (y + h - top - GAP).max(0);
    if room < 40 {
        return;
    }
    if !list.known {
        // (The header says "Checking..."; this says what for.)
        ui.empty([x, top, w, room.min(300)], Icon::Layers, t("launcher.nav.runtimes"), t("launcher.runtimes.checking_text"));
        return;
    }
    // (A row is the card's width less its margins and the thumb's room.)
    let row_w = w - 24 - 14;
    let rows: i32 = list.items.iter().map(|item| row(ui, 0, None, row_w, item, false)).sum();
    let card = [x, top, w, room.min(rows + 8)];
    ui.card(card);
    let view = [card[0] + 18, card[1] + 4, card[2] - 24, card[3] - 8];
    let from = ui.scroll_begin("runtimes", view);
    let mut at = from;
    for (n, item) in list.items.iter().enumerate() {
        at += row(ui, view[0], Some(at), row_w, item, n + 1 == list.items.len());
    }
    ui.scroll_end(at - from);
    // Where rows go on above or below, the list fades out at that edge: a
    // row the edge cuts reads as "there is more", not as cut off. (Not over
    // the thumb, at the right.)
    let (offset, most) = ui.scrolled("runtimes");
    // (Into the card's own colour: its tint over the page's night.)
    let card_rgb = mix(0xff00_0000 | NIGHT, 0xffff_ffff, (CARD_ARGB >> 24) as f32 / 255.0) & 0x00ff_ffff;
    let (clear, full) = (with_alpha(card_rgb, 0.0), with_alpha(card_rgb, 0.94));
    if offset < most {
        ui.c.gradient_v_argb([view[0], view[1] + view[3] - FADE, view[2] - 14, FADE], clear, full);
    }
    if offset > 0 {
        ui.c.gradient_v_argb([view[0], view[1], view[2] - 14, FADE], full, clear);
    }
}

/// Where a row says where its item is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Where {
    /// Nowhere: its chip says it ("Built in").
    Unsaid,
    /// In a few words before its chip (part of the driver, of Windows).
    Beside,
    /// On a line of its own under the name (a folder).
    Under,
}

/// Where the row of `item` says where it is. A row that is fine stays one
/// line high unless it has a folder to name; one that is not names only the
/// folder its files go in (its sentence says the rest).
fn place_of(item: &Item) -> Where {
    let fine = matches!(item.state, State::Ready | State::BuiltIn);
    match (&item.place, fine) {
        (Place::Folder(_) | Place::GoesIn(_), _) => Where::Under,
        (Place::Driver | Place::Windows, true) => Where::Beside,
        _ => Where::Unsaid,
    }
}

/// Whether a row of `item` has "Open folder": what is ready in a folder of
/// the player's. Not what is unpacked from this program (nothing to do
/// there), and not a row with "Add files...": one button a row keeps the
/// page calm, and the header's own opens the folder such files go under.
fn opens(item: &Item) -> bool {
    item.folder.is_some() && item.state == State::Ready
}

/// One item's row at `x`, `y`, `w` wide; its height. On its right its state
/// as a chip, and before that its button, where it has one. Without a `y`
/// nothing is drawn: the height alone (the card is sized by its rows).
fn row(ui: &mut Ui, x: i32, y: Option<i32>, w: i32, item: &Item, last: bool) -> i32 {
    let (title, place, detail) = (item.title(), item.place(), item.detail());
    let word = item.state.word();
    let add = Button::secondary(t("launcher.runtimes.add_files")).icon(Icon::Add);
    let open = Button::quiet(t("launcher.runtimes.open_folder")).icon(Icon::Folder);
    let opens = opens(item);
    let said = place_of(item);
    let chip_w = ui.chip_w(word);
    let place_w = if said == Where::Beside { ui.c.text_width(&place, 13, 400) + 4 } else { 0 };
    let mut right = chip_w;
    if said == Where::Beside {
        right += place_w + 14;
    }
    if item.add {
        right += ui.button_w(&add) + 12;
    }
    if opens {
        right += ui.button_w(&open) + 8;
    }
    let mut look = Row::new(&title).dot(tone(item), false).right(right);
    // What it is for, as a small tag after its name, where the name leaves
    // room for it before the row's right side (22: the dot; 10 and 24: the
    // kit's gaps). A longer language's words never run under a button.
    let what = item.tag();
    if 22 + ui.c.text_width(&title, 14, 600) + 10 + ui.tag_w(what) <= w - right - 24 {
        look = look.tag(what, Tone::Idle);
    }
    // Not ready: what that means, then where its files go. Ready: its
    // folder (one line, as a path: it may be long).
    look = match (&detail, said == Where::Under) {
        (Some(detail), true) => look.text(detail).note(&place),
        (Some(detail), false) => look.text(detail),
        (None, true) => look.note(&place),
        (None, false) => look,
    };
    if last {
        look = look.last();
    }
    let Some(y) = y else { return ui.row_h(w, &look) };
    let placed = ui.row(x, y, w, &look);
    let edge = placed.right[0] + placed.right[2];
    if said == Where::Beside && ui.visible(y, placed.h) {
        ui.c.text(&place, [edge - chip_w - 14 - place_w, placed.right[1], place_w, placed.h], 13, 400, DIM, LINE);
    }
    // A row that is fine wears its chip in grey where it is only "built
    // in": the dot before its name already says it is good.
    let chip = if item.state == State::BuiltIn { Tone::Idle } else { tone(item) };
    ui.chip(edge - chip_w, placed.right[1] + (placed.h - CHIP_H) / 2, word, chip);
    let by = placed.right[1] + (placed.h - BUTTON_H) / 2;
    let mut left = edge - chip_w - 12;
    if opens {
        left = ui.button_right(left, by, &open, OPEN_ROW + item.id as u32);
    }
    if item.add {
        ui.button_right(left, by, &add.tone(tone(item)), ADD + item.id as u32);
    }
    placed.h
}

/// A click on one of this page's own regions: `id` is the number the page
/// gave when it drew it. The window paints again afterwards.
pub(super) fn click(window: HWND, id: u32, c: &Choices) {
    match id {
        CHECK => runtimes::look(window, c, true),
        OPEN => open(window, None),
        ADD..OPEN_ROW => {
            if let Some(row) = row_of(id, ADD) {
                runtimes::add_files(window, c, row);
            }
        }
        _ => {
            if let Some(row) = row_of(id, OPEN_ROW) {
                open(window, Some(row));
            }
        }
    }
}

/// "Open folder": a row's own, or the one this program is in.
fn open(window: HWND, row: Option<Id>) {
    let folder = runtimes::folder(row);
    if !super::open_folder(window, &folder) {
        runtimes::tell(window, false, tf("launcher.runtimes.said.failed", &[&folder.display()]));
    }
}

/// The mouse wheel turned over this page, `by` layout units (down where
/// positive): the kit moves the rows' scroll view.
pub(super) fn wheel(by: i32) -> bool {
    let _ = by;
    false
}

/// For the pictures (tests only): puts the page in its sample state `n`
/// before it is drawn, for the card of the choices it is then drawn with
/// (`runtimes::samples::show`): 0 nothing known yet; 1 something missing;
/// 2 all ready; 3 files beside the program and what "Add files..." said
/// (NVIDIA), the Agility SDK's runtime beside it (AMD; CMAC there went with
/// CMAC for AMD, 2026-12-11).
#[cfg(test)]
pub(super) fn sample(n: u32) {
    SAMPLE.store(n, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row's button names its row again, and nothing else does.
    #[test]
    fn a_rows_button_names_its_row() {
        for id in Id::ALL {
            assert_eq!(row_of(ADD + id as u32, ADD), Some(id));
            assert_eq!(row_of(OPEN_ROW + id as u32, OPEN_ROW), Some(id));
        }
        assert_eq!(row_of(ADD - 1, ADD), None);
        assert_eq!(row_of(OPEN_ROW + Id::ALL.len() as u32, OPEN_ROW), None);
        // The rows' numbers do not run into each other or the header's.
        assert!(CHECK < ADD && OPEN < ADD && ADD + Id::ALL.len() as u32 <= OPEN_ROW);
    }

    /// A row names a folder under its name, the driver or Windows before
    /// its chip, and nothing where its chip says it or its sentence does.
    #[test]
    fn a_row_says_where_it_is_only_where_that_tells_something() {
        use super::super::super::choices::Maker;
        let nv = Choices { maker: Maker::NvidiaRtx, dlss: true, ..Choices::default() };
        let amd = Choices { maker: Maker::Amd, ..Choices::default() };
        let said = |list: &List, id: Id| place_of(list.items.iter().find(|i| i.id == id).expect("the row"));
        // Files beside the program: the folder; built in: nothing; the driver's and Windows': beside the chip.
        let list = runtimes::samples::show(&nv, 3);
        assert_eq!((said(&list, Id::Cmac), said(&list, Id::Dlss)), (Where::Unsaid, Where::Under));
        assert_eq!((said(&list, Id::Reflex), said(&list, Id::VcRuntime)), (Where::Beside, Where::Beside));
        // Not ready: where the files go; a driver's row leaves it to its sentence.
        let list = runtimes::samples::show(&amd, 1);
        assert_eq!((said(&list, Id::Agility), said(&list, Id::AntiLag)), (Where::Under, Where::Unsaid));
        runtimes::samples::show(&nv, 0);
    }

    /// A row has one button at most: "Open folder" where its files are
    /// ready in a folder, "Add files..." where they can be supplied, none
    /// where they are built in.
    #[test]
    fn a_row_has_one_button_at_most() {
        use super::super::super::choices::Maker;
        let nv = Choices { maker: Maker::NvidiaRtx, dlss: true, ..Choices::default() };
        let amd = Choices { maker: Maker::Amd, ..Choices::default() };
        for (c, n) in [(&nv, 1), (&nv, 2), (&nv, 3), (&amd, 1), (&amd, 2), (&amd, 3)] {
            let list = runtimes::samples::show(c, n);
            assert!(list.items.iter().all(|i| !(i.add && opens(i))), "{n}");
            assert!(list.items.iter().filter(|i| i.state == State::BuiltIn).all(|i| !i.add && !opens(i)), "{n}");
        }
        let of = |list: &List, id: Id| list.items.iter().find(|i| i.id == id).map(|i| (i.add, opens(i)));
        assert_eq!(of(&runtimes::samples::show(&nv, 1), Id::Dlss), Some((true, false)));
        assert_eq!(of(&runtimes::samples::show(&nv, 3), Id::Dlss), Some((false, true)));
        assert_eq!(of(&runtimes::samples::show(&amd, 1), Id::Agility), Some((true, false)));
        runtimes::samples::show(&nv, 0);
    }

    /// The header is red with a problem, amber with something worth
    /// fixing, green otherwise, and grey until the first look is done.
    #[test]
    fn the_header_takes_the_worst_rows_colour() {
        use super::super::super::choices::Maker;
        let nv = Choices { maker: Maker::NvidiaRtx, dlss: true, ..Choices::default() };
        let amd = Choices { maker: Maker::Amd, ..Choices::default() };
        assert_eq!(attention(&runtimes::samples::show(&nv, 0)), (0, Tone::Busy));
        assert_eq!(attention(&runtimes::samples::show(&nv, 1)), (2, Tone::Warn));
        assert_eq!(attention(&runtimes::samples::show(&amd, 1)), (1, Tone::Bad));
        assert_eq!(attention(&runtimes::samples::show(&nv, 2)), (0, Tone::Good));
        assert_eq!(attention(&runtimes::samples::show(&amd, 3)), (0, Tone::Good));
        runtimes::samples::show(&nv, 0);
    }
}
