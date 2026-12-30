//! A drop-down: a setting of many values as one box that opens as a list over the page, a line
//! for each value, with a swatch of its colours where the value has some.
//!
//! The theme's row is drawn so ([`drops`]); any other of the settings' rows can be by its name
//! there, and by what trying a value on does where that is more than lighting its line ([`wear`]).
//!
//! The line under the mouse or reached by the keys is tried on at once; a click, Enter, the space
//! or a controller's A keeps it. Escape, B, a step back or a click outside gives back what was in
//! use. While the list is open nothing under it answers the mouse or the keys.

use std::cell::RefCell;
use std::sync::atomic::Ordering;

use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_F11};
use windows_sys::Win32::UI::WindowsAndMessaging::GetDlgItem;

use super::kit::{self, FAINT, Hit, INK, Icon, LINE, ROSE, Rect, SUBTEXT, Ui, mix, with_alpha};
use super::settings::{Id, Mine, catalog};
use super::{Choices, DPI, EDITS, Own, State, TOP_H, again, ask, bottom_y, controls, frame_border, kit_tables, lh, lw, now_ms, profiles, skin};

/// The list's scroll view.
pub(super) const VIEW: &str = "drop.list";
/// A line's height, the list's inner margin, its distance from the box and from the window's edges.
pub(super) const ROW_H: i32 = 34;
const PAD: i32 = 6;
const GAP: i32 = 6;
const EDGE: i32 = 8;
/// A swatch, and the room its bar keeps for the scroll bar beside the lines.
const SWATCH_W: i32 = 46;
const SWATCH_H: i32 = 20;
const BAR_W: i32 = 12;

/// The layout's size and scale a list was placed for.
type Room = (i32, i32, u32);

struct Open {
    id: Id,
    names: Vec<String>,
    /// The value in use, and the one tried on.
    chosen: usize,
    tried: usize,
    /// The box it hangs on, as it stood when the list was placed: the page under it may change
    /// with what is tried on.
    anchor: Option<(Rect, Room)>,
    frame: Rect,
    /// How many lines are in sight.
    lines: usize,
    /// The mouse moved last, not the keys: the line under it is tried on.
    by_mouse: bool,
    mouse: Option<(i32, i32)>,
}

thread_local! {
    /// The open list (the painting thread's: the window's, each test's own).
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
}

/// Whether the setting's values open as a list.
pub(super) fn drops(id: Id) -> bool {
    id == Id::Mine(Mine::Skin)
}

/// The colours that stand for value `n`: its ground, and the two its bar runs between.
fn swatch_of(id: Id, n: usize) -> Option<[u32; 3]> {
    (id == Id::Mine(Mine::Skin)).then(|| skin::swatch(n))
}

/// Shows value `n` without keeping it.
fn wear(window: HWND, id: Id, n: usize) {
    if id == Id::Mine(Mine::Skin) {
        skin::set(n);
        frame_border(window);
        paint_edits(window);
    }
}

/// The text boxes are controls of their own, which the window's painting leaves alone.
fn paint_edits(window: HWND) {
    for id in EDITS {
        // SAFETY: child controls of our window; one that is not there is left out.
        unsafe {
            let edit = GetDlgItem(window, id);
            if !edit.is_null() {
                InvalidateRect(edit, std::ptr::null(), 1);
            }
        }
    }
}

pub(super) fn is_open() -> bool {
    OPEN.with_borrow(Option::is_some)
}

/// The value tried on, where a list is open.
pub(super) fn tried() -> Option<usize> {
    OPEN.with_borrow(|o| o.as_ref().map(|o| o.tried))
}

/// Opens the list of `id`; the keys go into it where it was opened by them.
pub(super) fn open(id: Id, c: &Choices) {
    let (names, chosen) = catalog::options(id, c);
    if names.is_empty() {
        return;
    }
    if controls::focused() == Some(Hit::Own(Own::Drop(id))) {
        controls::focus(Hit::Own(Own::DropRow(chosen as u16)));
    }
    let mouse = kit_tables().mouse;
    OPEN.set(Some(Open { id, names, chosen, tried: chosen, anchor: None, frame: [0; 4], lines: 1, by_mouse: false, mouse }));
}

/// The list put away; the keys' focus back on its box where it was in the list.
fn close() -> Option<Open> {
    let open = OPEN.take()?;
    if matches!(controls::focused(), Some(Hit::Own(Own::DropRow(_)))) {
        controls::focus(Hit::Own(Own::Drop(open.id)));
    }
    Some(open)
}

/// The list put away with nothing changed. Whether one was open.
pub(super) fn give_back(window: HWND) -> bool {
    let Some(open) = close() else { return false };
    if open.tried != open.chosen {
        wear(window, open.id, open.chosen);
    }
    again(window);
    true
}

/// Line `n` chosen: kept the way every setting is.
pub(super) fn choose(window: HWND, n: usize) {
    let Some(open) = close() else { return };
    // (What is kept is changed from what was in use, not from what was tried on.)
    if open.tried != open.chosen {
        wear(window, open.id, open.chosen);
    }
    if n != open.chosen {
        profiles::act(window, profiles::Action::Choose(open.id, n as u16));
        paint_edits(window);
    }
    again(window);
}

fn try_on(window: HWND, n: usize) {
    let id = OPEN.with_borrow_mut(|o| {
        let o = o.as_mut().filter(|o| o.tried != n && n < o.names.len())?;
        o.tried = n;
        Some(o.id)
    });
    if let Some(id) = id {
        wear(window, id, n);
        again(window);
    }
}

/// The lines from the top, each with what a press on it is and its name, for the keys.
pub(super) fn rows() -> Vec<(Hit, String)> {
    OPEN.with_borrow(|o| o.as_ref().map_or_else(Vec::new, |o| o.names.iter().enumerate().map(|(n, name)| (Hit::Own(Own::DropRow(n as u16)), name.clone())).collect()))
}

/// The keys are on line `n`: in sight, and tried on.
pub(super) fn light(window: HWND, n: usize) {
    OPEN.with_borrow_mut(|o| {
        if let Some(o) = o {
            o.by_mouse = false;
        }
    });
    kit_tables().reveal(VIEW, n as i32 * ROW_H, ROW_H, now_ms());
    try_on(window, n);
}

/// The line a page further `down` or up from the one tried on.
pub(super) fn page(down: bool) -> Option<usize> {
    OPEN.with_borrow(|o| {
        let o = o.as_ref()?;
        let by = o.lines.saturating_sub(1).max(1);
        Some(if down { (o.tried + by).min(o.names.len() - 1) } else { o.tried.saturating_sub(by) })
    })
}

/// `WM_KEYDOWN`: whether the open list took it. It takes all but F11, so that no key reaches the
/// page under it.
pub(super) fn keys(window: HWND, key: usize, l: LPARAM) -> bool {
    if !is_open() || ask::modal() || key == usize::from(VK_F11) {
        return false;
    }
    if key == usize::from(VK_ESCAPE) {
        give_back(window);
    } else if !controls::held(key, l) {
        controls::key(window, key);
    }
    true
}

/// The mouse is at `at`. Windows says so too where it has not moved; only a move takes the list
/// from the keys.
pub(super) fn mouse_at(window: HWND, at: (i32, i32)) {
    let taken = OPEN.with_borrow_mut(|o| o.as_mut().is_some_and(|o| o.mouse.replace(at) != Some(at) && !std::mem::replace(&mut o.by_mouse, true)));
    if taken {
        again(window);
    }
}

/// The wheel: it moves the list wherever the mouse is. Whether one is open.
pub(super) fn wheel(window: HWND, by: i32) -> bool {
    let open = OPEN.with_borrow_mut(|o| o.as_mut().map(|o| o.by_mouse = true)).is_some();
    if open {
        kit_tables().scroll_by(VIEW, by, now_ms());
        again(window);
    }
    open
}

/// Whether a press on `hit` at `(x, y)` is the list's own; else it puts the list away.
pub(super) fn holds(hit: Option<Hit>, x: i32, y: i32) -> bool {
    matches!(hit, Some(Hit::Own(Own::DropRow(_) | Own::Thumb(VIEW)))) || OPEN.with_borrow(|o| o.as_ref().is_some_and(|o| kit::inside(o.frame, x, y)))
}

/// Before a paint: the line under the mouse is tried on, once a paint at the most and not while
/// the lines still move under it.
pub(super) fn follow(window: HWND) {
    if !OPEN.with_borrow(|o| o.as_ref().is_some_and(|o| o.by_mouse)) {
        return;
    }
    let hot = {
        let tables = kit_tables();
        tables.hot.filter(|_| !tables.scrolling(VIEW, now_ms()))
    };
    if let Some(Hit::Own(Own::DropRow(n))) = hot {
        try_on(window, usize::from(n));
    }
}

/// A value's colours in `[x, y]`, as they are: never in the colours of the skin in use.
fn swatch(ui: &Ui, x: i32, y: i32, [ground, from, to]: [u32; 3]) {
    let solid = |rgb: u32| 0xff00_0000 | rgb;
    ui.c.gradient_h_as_is([x, y, SWATCH_W, SWATCH_H], 6, solid(ground), solid(ground));
    ui.c.gradient_h_as_is([x + 5, y + 6, SWATCH_W - 10, SWATCH_H - 12], 4, solid(from), solid(to));
    ui.c.stroke_round_argb([x, y, SWATCH_W, SWATCH_H], 6, 1.0, 0x48ffffff);
}

/// The width of the box for a setting's values.
pub(super) fn control_w(ui: &Ui, id: Id, names: &[String]) -> i32 {
    let widest = names.iter().map(|v| ui.c.text_width(v, 13, 600)).max().unwrap_or(0);
    let colours = if swatch_of(id, 0).is_some() { SWATCH_W + 10 } else { 4 };
    (10 + colours + widest + 6 + 36).clamp(200, 330)
}

/// The box: the value in use with its colours, and the arrow that says that it opens.
pub(super) fn control(ui: &mut Ui, at: Rect, id: Id, names: &[String], chosen: usize, on: bool) {
    if !ui.visible(at[1], at[3]) {
        return;
    }
    let [x, y, w, h] = at;
    let hover = if on { ui.hit_round(at, Own::Drop(id)) } else { 0.0 };
    let open = OPEN.with_borrow(|o| o.as_ref().is_some_and(|o| o.id == id));
    ui.c.round_argb(at, h / 2, mix(0x12ffffff, 0x24ffffff, hover));
    ui.c.stroke_round_argb(at, h / 2, 1.0, if open { with_alpha(ROSE, 0.7) } else { 0x22ffffff });
    let mut tx = x + 14;
    if let Some(colours) = swatch_of(id, chosen) {
        swatch(ui, x + 10, y + (h - SWATCH_H) / 2, colours);
        tx = x + 10 + SWATCH_W + 10;
    }
    let name = names.get(chosen).map_or("", String::as_str);
    #[cfg(test)]
    assert!(ui.c.text_width(name, 13, 600) <= x + w - 36 - tx, "{name:?} has {} in its box", x + w - 36 - tx);
    ui.c.text(name, [tx, y - 1, x + w - 36 - tx, h], 13, 600, if on { INK } else { FAINT }, LINE);
    let ink = if on { mix(0xff00_0000 | SUBTEXT, 0xff00_0000 | INK, hover) & 0x00ff_ffff } else { FAINT };
    ui.icon(if open { Icon::Up } else { Icon::Down }, [x + w - 34, y, 22, h], 10, ink);
}

/// Where a list of `count` lines `w` wide goes, and how many of its lines are in sight: under the
/// box or over it, wherever there is more room between `top` and `bottom`, in a window `wide`.
fn place(anchor: Rect, w: i32, count: usize, [wide, top, bottom]: [i32; 3]) -> (Rect, usize) {
    let count = (count as i32).max(1);
    let under = bottom - anchor[1] - anchor[3] - GAP;
    let over = anchor[1] - GAP - top;
    let down = under >= over || under >= count * ROW_H + 2 * PAD;
    let room = if down { under } else { over };
    let lines = ((room - 2 * PAD) / ROW_H).clamp(1, count);
    let h = lines * ROW_H + 2 * PAD;
    let y = if down { anchor[1] + anchor[3] + GAP } else { anchor[1] - GAP - h };
    let x = (anchor[0] + anchor[2] - w).min(wide - EDGE - w).max(EDGE);
    ([x, y.min(bottom - h).max(top), w, h], lines as usize)
}

/// The open list over everything drawn so far, which stops answering the mouse. The bars stay in
/// sight: they show the theme tried on best.
pub(super) fn draw(ui: &mut Ui, s: &State) {
    if ask::modal() {
        return;
    }
    let mut frame = None;
    OPEN.with_borrow_mut(|open| {
        let Some(o) = open else { return };
        let room = (lw(), lh(), DPI.load(Ordering::Relaxed));
        let there = ui.region(Hit::Own(Own::Drop(o.id))).map(|(at, _)| at);
        let count = o.names.len();
        let placed = o.anchor.filter(|(_, of)| *of == room);
        if placed.is_none() {
            let Some(anchor) = there.or(o.anchor.map(|(at, _)| at)) else {
                // (Its row is not there: nothing was tried on yet.)
                *open = None;
                return;
            };
            o.anchor = Some((anchor, room));
            let w = anchor[2].max(control_w(ui, o.id, &o.names) + BAR_W);
            (o.frame, o.lines) = place(anchor, w, count, [room.0, TOP_H + EDGE, bottom_y() - EDGE]);
            // It opens with the value in use in sight, in the middle where it can be.
            ui.scroll_put(VIEW, (o.tried as i32 - o.lines as i32 / 2) * ROW_H, (count - o.lines) as i32 * ROW_H);
        }
        frame = Some(o.frame);
        ui.cover();
        let at = o.frame;
        ui.c.round_argb([at[0] + 2, at[1] + 6, at[2], at[3]], 14, 0x50000000);
        ui.c.round_argb(at, 12, 0xff21172f);
        ui.c.stroke_round_argb(at, 12, 1.0, 0x33ffffff);
        let view = [at[0] + PAD, at[1] + PAD, at[2] - 2 * PAD, at[3] - 2 * PAD];
        let w = view[2] - if o.lines < count { BAR_W } else { 0 };
        let top = ui.scroll_begin(VIEW, view);
        for (n, name) in o.names.iter().enumerate() {
            let y = top + n as i32 * ROW_H;
            if !ui.visible(y, ROW_H) {
                continue;
            }
            let hover = ui.hit([view[0], y, w, ROW_H], Own::DropRow(n as u16));
            let ground = [view[0], y + 1, w, ROW_H - 2];
            if n == o.tried {
                ui.c.round_argb(ground, 8, with_alpha(ROSE, 0.18));
                ui.c.stroke_round_argb(ground, 8, 1.0, with_alpha(ROSE, 0.45));
            } else {
                ui.c.round_argb(ground, 8, with_alpha(0xffffff, 0.08 * hover));
            }
            let mut tx = view[0] + 10;
            if let Some(colours) = swatch_of(o.id, n) {
                swatch(ui, view[0] + 7, y + (ROW_H - SWATCH_H) / 2, colours);
                tx = view[0] + 7 + SWATCH_W + 10;
            }
            let end = view[0] + w - 28;
            #[cfg(test)]
            assert!(ui.c.text_width(name, 13, 600) <= end - tx, "{name:?} has {} in its line", end - tx);
            let ink = if n == o.tried || n == o.chosen { INK } else { SUBTEXT };
            ui.c.text(name, [tx, y - 1, end - tx, ROW_H], 13, 600, ink, LINE);
            if n == o.chosen {
                ui.icon(Icon::Check, [end, y, 20, ROW_H], 12, ROSE);
            }
        }
        ui.scroll_end(count as i32 * ROW_H);
    });
    // A text box under the list is a control that would stand over it.
    if let Some(at) = frame {
        s.edits.set(s.edits.get().map(|r| r.filter(|r| kit::meet(*r, at).is_none())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wherever the box stands and however large the window is, the list is inside, clear of the
    /// box, on the side with more room, and as long as it can be.
    #[test]
    fn a_list_opens_to_the_side_with_more_room() {
        for (wide, high) in [(1260, 760), (1920, 1080), (3840, 1600)] {
            let (top, bottom) = (TOP_H + EDGE, high - super::super::BOTTOM_H - EDGE);
            for count in [1, 2, 19, 60] {
                for y in (top..bottom - 32).step_by(7) {
                    for x in [0, 300, wide - 200] {
                        let anchor = [x, y, 200, 32];
                        let (at, lines) = place(anchor, 240, count, [wide, top, bottom]);
                        let what = format!("{wide} x {high}, {count} lines, box {anchor:?}: {at:?}");
                        assert!(at[0] >= EDGE && at[0] + at[2] <= wide - EDGE && at[1] >= top && at[1] + at[3] <= bottom, "{what}");
                        assert!(kit::meet(at, anchor).is_none(), "{what}");
                        assert_eq!(at[3], lines as i32 * ROW_H + 2 * PAD, "{what}");
                        let (over, under) = (y - top, bottom - y - 32);
                        if lines < count {
                            assert_eq!(at[1] > y, under >= over, "{what}");
                            assert!(over.max(under) - at[3] < ROW_H + GAP, "{what}: as long as it can be");
                        }
                    }
                }
            }
        }
    }
}
