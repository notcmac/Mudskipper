//! Every pop-up of the launcher, in one family (2026-12-22).
//! There were 36 boxes, each a block of text under the launcher's
//! name with Yes, No or OK under it, and as many messages in a status line
//! that nobody sees while a job's bar stands in its place. Now:
//!
//! - **A box** ([`Popup`]) for what needs an answer, or must be read: a title
//!   that says what happened or what is asked, a sentence or two, buttons that
//!   name what they do, and what is technical folded away under Details.
//!   [`ask`] waits for the answer; [`tell`] can be called from any thread and
//!   waits its turn where another box is open ([`LATER`]).
//! - **A toast** ([`toast`]) for what needs no answer ("Saved"): it comes at
//!   the bottom right, goes by itself, and never takes the keys.
//! - **A banner** ([`kit::Ui::notice`]) for a state that lasts, on the page
//!   it is about.
//!
//! The rules every box follows:
//!
//! - The answers stand at the bottom right, what is done first and the way
//!   back last, at the right edge. What cannot be taken back is red.
//! - Enter and a controller's A take the answer with the light ring, which is
//!   the safe one wherever there is something to lose. Escape and B leave.
//!   The arrows and Tab move the ring, and it stays in the box.
//! - A key held down answers nothing, nor does anything pressed in the first
//!   moment ([`SETTLE_MS`]): a press meant for the page behind is not an
//!   answer.
//! - Nothing opens over a box: a second question asked meanwhile is answered
//!   with its way back, and a message waits.
//!
//! (The compile-before-play question, which this file drew from 2026-12-06,
//! had not been asked since 2026-12-19, when Play began to prepare everything
//! without asking; it went on 2026-12-22.)

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

use windows_sys::Win32::System::Threading::GetCurrentThreadId;

use super::kit::{BUTTON_H, Button, Canvas, DIM, Face, Fed, FIELD, HAIRLINE_ARGB, Icon, INK, LINE, Rect, ROSE, ROSE_BRIGHT, SUBTEXT, TEAL, Tone, Ui, with_alpha};
use super::*;

/// Wakes the window's thread for the next message that waits ([`tell`]).
pub(super) const NOTICE: u32 = WM_APP + 62;
/// Wakes it for a toast from another thread, or for a job that ended.
pub(super) const WAKE: u32 = WM_APP + 63;
/// The toasts' timer: it runs only while one is shown.
pub(super) const TOAST_TICK: usize = 8;
const TOAST_EVERY_MS: u32 = 250;

/// The scroll view of a box's text (`clicked` lets its thumb through).
pub(super) const VIEW: &str = "hub.dialog";

/// A box takes no answer before it has been there this long.
const SETTLE_MS: u64 = 350;
const IN_MS: u32 = 170;
const OUT_MS: u32 = 120;

/// What a box's own small buttons are among [`Own::Answer`]'s numbers (its
/// answers are Windows' own, 1 to 11), and where the toasts' begin.
const DETAILS: i32 = 100;
const COPY: i32 = 101;
const PLACE: i32 = 102;
const TOASTS: i32 = 1000;

/// The box's ground and the night over the page behind it (both in every skin).
const CARD: u32 = 0xff21_172f;
const NIGHT_OVER: u32 = 0x06_0412;
const RADIUS: i32 = 16;
const WIDTH_MIN: i32 = 580;
const WIDTH_MOST: i32 = 760;
const PAD: i32 = 26;
/// The mark at the top left, and where the text begins beside it.
const MARK: i32 = 40;
const TEXT_AT: i32 = PAD + MARK + 16;
const GAP: i32 = 14;
const BETWEEN: i32 = 10;
/// A name's most characters (`profiles::NAME_MOST`).
const TYPED_MOST: usize = 32;
/// The most of a player's own words about a problem ([`Popup::story`]), and
/// the lines of them in sight.
const STORY_MOST: usize = 600;
const STORY_LINES: usize = 4;
const STORY_STEP: i32 = 21;

/// How an answer looks: what it does, what it takes away, or neither.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Go,
    Danger,
    Plain,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Answer {
    id: i32,
    label: String,
    kind: Kind,
}

/// A box: [`Popup::question`], [`Popup::danger`], [`Popup::info`],
/// [`Popup::warning`] or [`Popup::trouble`], then what else it has.
#[derive(Clone, PartialEq, Debug)]
pub(super) struct Popup {
    tone: Tone,
    icon: Icon,
    title: String,
    text: String,
    lines: Vec<(String, String)>,
    note: String,
    place: String,
    details: String,
    answers: Vec<Answer>,
    enter: i32,
    job: bool,
    /// The line to type in is a few lines for one's own words, and this
    /// stands in it, quietly, while nothing is written.
    story: String,
}

impl Popup {
    fn new(tone: Tone, icon: Icon, title: impl Into<String>) -> Popup {
        Popup {
            tone,
            icon,
            title: title.into(),
            text: String::new(),
            lines: Vec::new(),
            note: String::new(),
            place: String::new(),
            details: String::new(),
            answers: Vec::new(),
            enter: IDCANCEL,
            job: false,
            story: String::new(),
        }
    }

    /// Something to decide.
    pub(super) fn question(title: impl Into<String>) -> Popup {
        Popup::new(Tone::Accent, Icon::Help, title)
    }

    /// Something to decide that takes something away.
    pub(super) fn danger(title: impl Into<String>) -> Popup {
        Popup::new(Tone::Bad, Icon::Warning, title)
    }

    /// Something to know.
    pub(super) fn info(title: impl Into<String>) -> Popup {
        Popup::new(Tone::Accent, Icon::Info, title)
    }

    /// Something that needs the player before it can go on.
    pub(super) fn warning(title: impl Into<String>) -> Popup {
        Popup::new(Tone::Warn, Icon::Warning, title)
    }

    /// Something that did not work.
    pub(super) fn trouble(title: impl Into<String>) -> Popup {
        Popup::new(Tone::Bad, Icon::Error, title)
    }

    /// A box from one text, for a caller that has nothing more: its first
    /// paragraph is the title where it is short enough to be one.
    pub(super) fn plain(text: &str) -> Popup {
        let text = text.trim();
        let (title, rest) = match text.split_once("\n\n") {
            Some((head, rest)) if head.chars().count() <= 70 && !head.contains('\n') => (head, rest),
            None if text.chars().count() <= 60 && !text.contains('\n') => (text, ""),
            _ => ("Mudskipper", text),
        };
        Popup::info(title.trim_end_matches(['.', ':'])).text(rest)
    }

    /// The sentence or two under the title.
    pub(super) fn text(mut self, text: impl Into<String>) -> Popup {
        self.text = text.into();
        self
    }

    /// One of several things: its name, and a sentence about it (or nothing).
    pub(super) fn line(mut self, name: impl Into<String>, about: impl Into<String>) -> Popup {
        self.lines.push((name.into(), about.into()));
        self
    }

    /// What is said last and quietest: when it takes effect, how to go back.
    pub(super) fn note(mut self, note: impl Into<String>) -> Popup {
        self.note = note.into();
        self
    }

    /// A folder, a file or an address, with a button that copies it.
    pub(super) fn place(mut self, place: impl Into<String>) -> Popup {
        self.place = place.into();
        self
    }

    /// What is technical, folded away until it is asked for.
    pub(super) fn details(mut self, details: impl Into<String>) -> Popup {
        self.details = details.into().trim().to_owned();
        self
    }

    pub(super) fn icon(mut self, icon: Icon) -> Popup {
        self.icon = icon;
        self
    }

    /// The running job's step and bar in the box, which goes by itself once
    /// the job is over ([`job_over`]).
    pub(super) fn with_job(mut self) -> Popup {
        self.job = true;
        self
    }

    /// Room for a few lines of one's own words instead of a name's one line;
    /// `hint` stands in it while it is empty.
    pub(super) fn story(mut self, hint: impl Into<String>) -> Popup {
        self.story = hint.into();
        self
    }

    /// The answer `id` (Windows' own numbers), to the right of those before.
    fn answer(mut self, id: i32, label: impl Into<String>, kind: Kind) -> Popup {
        self.answers.push(Answer { id, label: label.into(), kind });
        self
    }

    /// Yes: what the box is about, done.
    pub(super) fn yes(self, label: impl Into<String>) -> Popup {
        self.answer(IDYES, label, Kind::Go)
    }

    /// Yes where that takes something away: red.
    pub(super) fn yes_danger(self, label: impl Into<String>) -> Popup {
        self.answer(IDYES, label, Kind::Danger)
    }

    /// No, and Enter's answer.
    pub(super) fn no(mut self, label: impl Into<String>) -> Popup {
        self.enter = IDNO;
        self.answer(IDNO, label, Kind::Plain)
    }

    /// The way back, which Escape is too. Enter's answer where the box has no
    /// other ([`Popup::no`]).
    pub(super) fn cancel(self, label: impl Into<String>) -> Popup {
        self.answer(IDCANCEL, label, Kind::Plain)
    }

    /// The only answer, or the one that goes on (a name that is typed): Enter's.
    pub(super) fn ok(mut self, label: impl Into<String>) -> Popup {
        self.enter = IDOK;
        let kind = if self.answers.is_empty() { Kind::Go } else { Kind::Plain };
        self.answer(IDOK, label, kind)
    }

    /// Goes on although something was said: never Enter's.
    pub(super) fn go_on(self, label: impl Into<String>) -> Popup {
        self.answer(IDOK, label, Kind::Plain)
    }

    /// "Open Discord" (`IDIGNORE`): Enter's too.
    pub(super) fn discord(mut self) -> Popup {
        self.enter = IDIGNORE;
        self.answer(IDIGNORE, t("launcher.problem.discord"), Kind::Go)
    }

    /// "Report this problem" (`IDHELP`), beside the answer that closes.
    pub(super) fn report(self) -> Popup {
        self.answer(IDHELP, t("launcher.crash.report"), Kind::Go)
    }

    /// "Copy diagnostics" (`IDRETRY`) beside it: the short text for a chat,
    /// as Settings > Console's button makes it (`super::copy_report`).
    pub(super) fn copy_report(self) -> Popup {
        self.answer(IDRETRY, t("launcher.console.copy_report"), Kind::Plain)
    }

    /// Its answers as (number, words), and Enter's, for the tests.
    #[cfg(test)]
    pub(super) fn decides(&self) -> (Vec<(i32, &str)>, i32) {
        (self.answers.iter().map(|a| (a.id, a.label.as_str())).collect(), self.enter)
    }
}

/// An error as a box: `title` says what did not work, the reason is under it
/// and everything that led to it under Details.
pub(super) fn failed(title: impl Into<String>, e: &anyhow::Error) -> Popup {
    let (first, whole) = (e.to_string(), format!("{e:#}"));
    let popup = Popup::trouble(title).ok(t("launcher.pop.close"));
    // (What Play is refused for in the display language, its English under Details.)
    if let Some(refused) = e.downcast_ref::<super::super::Refused>() {
        let said = refused.shown();
        let popup = popup.text(said.as_str());
        return if whole == said { popup } else { popup.details(whole) };
    }
    // (Windows' own words, "Access is denied. (os error 5)", are no sentence
    // to start with: they go under Details whole.)
    if e.downcast_ref::<std::io::Error>().is_some() || first.contains("os error") {
        return popup.text(t("launcher.pop.reason")).details(whole);
    }
    let popup = popup.text(first.as_str());
    if whole == first { popup } else { popup.details(whole) }
}

/// The box that is open: its [`Popup`] and what was done in it so far.
struct Card {
    popup: Popup,
    typed: Option<String>,
    /// What is wrong with what was typed.
    fault: String,
    unfolded: bool,
    /// Which small button copied something ([`COPY`], [`PLACE`]).
    copied: Option<i32>,
    since: u64,
    result: Option<i32>,
}

impl Card {
    fn new(popup: Popup, typed: Option<String>, since: u64) -> Card {
        Card { popup, typed, fault: String::new(), unfolded: false, copied: None, since, result: None }
    }
}

thread_local! {
    static OPEN: RefCell<Option<Card>> = const { RefCell::new(None) };
    /// Where the box was drawn last, and the shape of one that is going.
    static LAST: Cell<Rect> = const { Cell::new([0; 4]) };
    static GOING: Cell<Option<Rect>> = const { Cell::new(None) };
    static SHOWN: RefCell<Vec<Toast>> = const { RefCell::new(Vec::new()) };
    static NEXT_TOAST: Cell<i32> = const { Cell::new(0) };
}

/// The messages that wait for the box now open, the first one first.
static LATER: Mutex<VecDeque<Popup>> = Mutex::new(VecDeque::new());
/// Toasts from other threads, until the window's own takes them.
static SENT: Mutex<Vec<Sent>> = Mutex::new(Vec::new());

enum Sent {
    Show(Option<&'static str>, Tone, String),
    Gone(&'static str),
}

fn in_key() -> u64 {
    kit::key("pop.in", 0)
}
fn out_key() -> u64 {
    kit::key("pop.out", 0)
}
fn fold_key() -> u64 {
    kit::key("pop.fold", 0)
}

/// Whether a box is open.
pub(super) fn modal() -> bool {
    OPEN.with_borrow(Option::is_some)
}

/// Whether this is another thread than the window's.
fn away(window: HWND) -> bool {
    // SAFETY: only asks whose window it is.
    unsafe { GetWindowThreadProcessId(window, null_mut()) != GetCurrentThreadId() }
}

/// The answer to `popup`: `IDCANCEL` for Escape, and where it cannot be asked
/// (another box open, another thread).
pub(super) fn ask(window: HWND, popup: Popup) -> i32 {
    show(window, popup, None, &|_| None).0
}

/// Whether the answer to `popup` was Yes.
pub(super) fn yes(window: HWND, popup: Popup) -> bool {
    ask(window, popup) == IDYES
}

/// `popup` with a line to type in, `start` in it: what was typed, or nothing
/// where the box was left. While `wrong` says something about it, that stands
/// under the line and the box stays.
pub(super) fn ask_text(window: HWND, popup: Popup, start: &str, wrong: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let (id, typed) = show(window, popup, Some(start.to_owned()), wrong);
    typed.map(|s| s.trim().to_owned()).filter(|_| id == IDOK)
}

/// `popup` said, now or once the box that is open has been answered. From any
/// thread. The same message does not wait twice.
pub(super) fn tell(window: HWND, popup: Popup) {
    if away(window) || modal() {
        queue(&mut LATER.lock().unwrap_or_else(|e| e.into_inner()), popup);
        // SAFETY: only a wakeup, never a pointer across threads.
        unsafe {
            PostMessageW(window, NOTICE, 0, 0);
        }
    } else {
        said(window, popup);
    }
}

/// A message shown; its "Report this problem" makes a report
/// ([`Popup::report`]), its "Copy diagnostics" the short text
/// ([`Popup::copy_report`]), its "Open Discord" leads there.
fn said(window: HWND, popup: Popup) {
    match ask(window, popup) {
        IDHELP => bug_report(window),
        IDRETRY => copy_report(window, &chosen(window)),
        IDIGNORE => open_link(window, DISCORD_URL),
        _ => {}
    }
}

fn queue(later: &mut VecDeque<Popup>, popup: Popup) {
    if !later.contains(&popup) {
        later.push_back(popup);
    }
}

/// The next message that waits ([`NOTICE`]).
pub(super) fn notice(window: HWND) {
    if modal() {
        return;
    }
    let next = LATER.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
    if let Some(popup) = next {
        said(window, popup);
    }
}

/// Opens the box and waits for its answer, as the callers need it (they go on
/// from the answer). The nested pump owns no State or Tables guard.
fn show(window: HWND, popup: Popup, typed: Option<String>, wrong: &dyn Fn(&str) -> Option<String>) -> (i32, Option<String>) {
    if modal() || away(window) {
        return (IDCANCEL, None);
    }
    controls::clear();
    let now = now_ms();
    {
        let mut tables = kit_tables();
        tables.restart(in_key(), 0.0, now);
        tables.restart(fold_key(), 0.0, now);
    }
    GOING.set(None);
    OPEN.set(Some(Card::new(popup, typed, now)));
    kit::scroll_to(VIEW, 0);
    again(window);
    let open = || OPEN.with_borrow(|c| c.as_ref().is_some_and(|c| c.result.is_none()));
    // SAFETY: Win32 dispatch on the window thread. Repost quit for the
    // main loop and avoid acting on a destroyed or hidden HWND.
    unsafe {
        SetFocus(window);
        UpdateWindow(window);
        let mut msg = MSG::default();
        while open() && IsWindow(window) != 0 {
            let code = GetMessageW(&mut msg, null_mut(), 0, 0);
            if code <= 0 {
                if code == 0 {
                    PostQuitMessage(msg.wParam as i32);
                }
                break;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
            if OPEN.with_borrow_mut(|c| c.as_mut().is_some_and(|c| refused(c, wrong))) {
                again(window);
            }
        }
        if !LATER.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
            PostMessageW(window, NOTICE, 0, 0);
        }
    }
    controls::clear();
    let (id, typed) = OPEN.take().map(|c| (c.result.unwrap_or(IDCANCEL), c.typed)).unwrap_or_default();
    {
        let mut tables = kit_tables();
        if !tables.instant {
            tables.restart(out_key(), 1.0, now_ms());
            GOING.set(Some(LAST.get()));
        }
    }
    hub::box_closed(window);
    again(window);
    (id, typed)
}

/// What was typed cannot be used: the box stays and says why.
fn refused(card: &mut Card, wrong: &dyn Fn(&str) -> Option<String>) -> bool {
    if card.result != Some(IDOK) {
        return false;
    }
    let Some(why) = card.typed.as_deref().and_then(|typed| wrong(typed.trim())) else { return false };
    card.fault = why;
    card.result = None;
    true
}

/// An answer, or a small button of the box or a toast, was pressed.
pub(super) fn pressed(window: HWND, id: i32) {
    if id >= TOASTS {
        SHOWN.with_borrow_mut(|all| all.iter_mut().filter(|t| t.id == id).for_each(|t| t.going = true));
        return again(window);
    }
    match id {
        DETAILS => OPEN.with_borrow_mut(|c| c.iter_mut().for_each(|c| c.unfolded = !c.unfolded)),
        COPY | PLACE => {
            let text = OPEN.with_borrow(|c| c.as_ref().map(|c| if id == COPY { copied_text(&c.popup) } else { c.popup.place.clone() }));
            if text.is_some_and(|text| kit::copy_text(window, &text)) {
                OPEN.with_borrow_mut(|c| c.iter_mut().for_each(|c| c.copied = Some(id)));
            }
        }
        _ => OPEN.with_borrow_mut(|c| c.iter_mut().for_each(|c| answered(c, id, now_ms()))),
    }
    again(window);
}

/// What Copy beside the details puts on the clipboard: what the box says too,
/// so that it makes sense where it is pasted.
fn copied_text(p: &Popup) -> String {
    [p.title.as_str(), p.text.as_str(), p.details.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n").replace('\n', "\r\n")
}

/// `id` is the answer, unless the box has only just come ([`SETTLE_MS`]).
/// Escape always leaves.
fn answered(card: &mut Card, id: i32, now: u64) {
    if card.result.is_none() && (id == IDCANCEL || now.saturating_sub(card.since) >= SETTLE_MS) {
        card.result = Some(id);
    }
}

/// The region Enter would press, where the arrows start from.
pub(super) fn enters() -> Option<Hit> {
    OPEN.with_borrow(|c| c.as_ref().map(|c| Hit::Own(Own::Answer(c.popup.enter))))
}

/// A key while a box is open. `held`: it repeats because it is held down.
pub(super) fn key(window: HWND, msg: u32, key: usize, held: bool) {
    if msg == WM_CLOSE {
        return pressed(window, IDCANCEL);
    }
    if msg == WM_CHAR {
        // (Ctrl+V, where there is room for more than a name.)
        const PASTE: usize = 0x16;
        if key == PASTE && OPEN.with_borrow(|c| c.as_ref().is_some_and(|c| c.typed.is_some() && !c.popup.story.is_empty())) {
            let text = kit::pasted_text(window).unwrap_or_default();
            OPEN.with_borrow_mut(|c| c.iter_mut().for_each(|c| words_put(c, &text)));
            return again(window);
        }
        OPEN.with_borrow_mut(|c| c.iter_mut().for_each(|c| typed(c, key as u32)));
        return again(window);
    }
    const SPACE: usize = 0x20;
    let (enter, escape) = (usize::from(VK_RETURN), usize::from(VK_ESCAPE));
    match key {
        _ if held && (key == enter || key == escape || key == SPACE) => {}
        _ if key == escape => pressed(window, IDCANCEL),
        _ if key == usize::from(VK_TAB) => {
            // SAFETY: the key's state as this message found it.
            let back = unsafe { GetKeyState(i32::from(VK_SHIFT)) < 0 };
            let order: Vec<Hit> = kit_tables().regions().iter().map(|r| r.hit).filter(|h| matches!(h, Hit::Own(Own::Answer(_)))).collect();
            if let Some(to) = round(&order, controls::focused().or_else(enters), back) {
                controls::focus(to);
                again(window);
            }
        }
        // (A space is typed where there is a line to type in.)
        SPACE if OPEN.with_borrow(|c| c.as_ref().is_some_and(|c| c.typed.is_some())) => {}
        // (Page Up and Down, and a controller's triggers.)
        0x21 | 0x22 => {
            kit_tables().scroll_by(VIEW, if key == 0x21 { -180 } else { 180 }, now_ms());
            again(window);
        }
        _ if controls::key(window, key) => {}
        _ if key == enter => {
            if let Some(Hit::Own(Own::Answer(id))) = enters() {
                pressed(window, id);
            }
        }
        _ => {}
    }
}

/// The next of `order` after `from`, round and round.
fn round(order: &[Hit], from: Option<Hit>, back: bool) -> Option<Hit> {
    let n = order.len();
    if n == 0 {
        return None;
    }
    let at = from.and_then(|from| order.iter().position(|h| *h == from));
    Some(order[match (at, back) {
        (Some(at), true) => (at + n - 1) % n,
        (Some(at), false) => (at + 1) % n,
        (None, _) => 0,
    }])
}

/// A character typed in the box's line.
fn typed(card: &mut Card, key: u32) {
    let most = if card.popup.story.is_empty() { TYPED_MOST } else { STORY_MOST };
    let Some(s) = card.typed.as_mut() else { return };
    if key == 8 {
        s.pop();
    } else if let Some(ch) = char::from_u32(key).filter(|ch| !ch.is_control())
        && s.chars().count() < most
    {
        s.push(ch);
    } else {
        return;
    }
    card.fault.clear();
}

/// Words put in at once (pasted): every break and tab in them is a space.
fn words_put(card: &mut Card, text: &str) {
    for word in text.split_whitespace() {
        if card.typed.as_ref().is_some_and(|s| !s.is_empty() && !s.ends_with(' ')) {
            typed(card, ' ' as u32);
        }
        word.chars().for_each(|ch| typed(card, ch as u32));
    }
}

/// The job is over, or its bar is gone (the game is starting): a box about
/// it ([`Popup::with_job`]) has nothing left to ask. On the window's thread.
pub(super) fn job_over() {
    OPEN.with_borrow_mut(|c| {
        if let Some(c) = c.as_mut().filter(|c| c.popup.job && c.result.is_none()) {
            c.result = Some(IDCANCEL);
        }
    });
}

// ---- drawing ---------------------------------------------------------------

/// The box over the window, or what is left to see of the one that went.
/// Draw it last; while one is open nothing under it answers the mouse.
pub(super) fn draw(ui: &mut Ui, job: Option<&Progress>) {
    let open = modal();
    let over = ui.anim(kit::key("pop.over", 0), if open { 1.0 } else { 0.0 }, IN_MS);
    if open {
        ui.cover();
    }
    ui.sheet([0, 0, lw(), lh()], NIGHT_OVER, 0.70 * over);
    if !open {
        if let Some(at) = GOING.get() {
            let left = ui.anim(out_key(), 0.0, OUT_MS);
            if left > 0.02 { shape(ui, at, left) } else { GOING.set(None) }
        }
        return;
    }
    OPEN.with_borrow(|card| {
        let Some(card) = card else { return };
        let come = ui.anim(in_key(), 1.0, IN_MS);
        card_at(ui, card, job, come);
    });
}

/// The box's ground: a soft shadow, the card and its edge, `shown` of them.
fn shape(ui: &mut Ui, [x, y, w, h]: Rect, shown: f32) {
    for (grow, alpha) in [(26, 0.07), (15, 0.10), (6, 0.14)] {
        ui.c.round_argb([x - grow, y - grow + 10, w + 2 * grow, h + 2 * grow], RADIUS + grow, with_alpha(0, alpha * shown));
    }
    ui.c.round_argb([x, y, w, h], RADIUS, with_alpha(CARD, shown));
    ui.c.stroke_round_argb([x, y, w, h], RADIUS, 1.0, with_alpha(0xff_ffff, 0.20 * shown));
}

fn button_of(a: &Answer) -> Button<'_> {
    match a.kind {
        Kind::Go => Button::primary(&a.label),
        Kind::Danger => Button::secondary(&a.label).tone(Tone::Bad),
        Kind::Plain => Button::secondary(&a.label),
    }
}

/// The answers' widths, the card's, and whether they stand under one another
/// (side by side they would be wider than the widest card).
fn answers_of(ui: &Ui, p: &Popup) -> (Vec<i32>, i32, bool) {
    let widths: Vec<i32> = p.answers.iter().map(|a| (ui.button_w(&button_of(a)) + 14).max(112)).collect();
    let all = widths.iter().sum::<i32>() + BETWEEN * (widths.len().max(1) as i32 - 1) + 2 * PAD;
    (widths, all.clamp(WIDTH_MIN, WIDTH_MOST), all > WIDTH_MOST)
}

fn card_at(ui: &mut Ui, card: &Card, job: Option<&Progress>, come: f32) {
    let p = &card.popup;
    let (widths, w, stacked) = answers_of(ui, p);
    let column = w - TEXT_AT - PAD;
    let title = soft(ui.c, &p.title, column, 19, 600);
    let title_h = ui.c.text_height(&title, column, 19, 600);
    let head = PAD + title_h.max(MARK);
    // (A unit above and two below: the edge of a card or a field at the view's
    // own is drawn half outside it.)
    let body = match body(ui, card, [0, 0, column], job, false) {
        0 => 0,
        h => h + 3,
    };
    let rows = if stacked { widths.len() as i32 } else { 1 };
    let foot = 16 + rows * (BUTTON_H + BETWEEN) - BETWEEN + 16;
    let gap = if body > 0 { 10 } else { 0 };
    let view = body.min(lh() - 96 - head - gap - 22 - foot);
    let h = head + gap + view + 22 + foot;
    let (x, y) = ((lw() - w) / 2, (lh() - h) / 2 + ((1.0 - come) * 14.0).round() as i32);
    LAST.set([x, y, w, h]);
    // (Text has no alpha of its own: the card comes first, then what is on it
    // from under a sheet of the card's colour.)
    let (ground, content) = ((come / 0.45).min(1.0), ((come - 0.45) / 0.55).clamp(0.0, 1.0));
    shape(ui, [x, y, w, h], ground);
    if content <= 0.0 {
        return;
    }

    // The mark, in a soft light of its colour.
    let (cx, cy) = (x + PAD + MARK / 2, y + PAD + MARK / 2 - 2);
    ui.clip_begin([x, y, w, h]);
    ui.c.radial_glow(cx, cy, 92, 92, with_alpha(p.tone.rgb(), 0.17));
    ui.clip_end();
    ui.c.circle_argb(cx, cy, MARK / 2, with_alpha(p.tone.rgb(), 0.16));
    ui.c.ring_f(cx as f32, cy as f32, (MARK / 2) as f32, 1.0, with_alpha(p.tone.rgb(), 0.45));
    ui.icon(p.icon, [cx - MARK / 2, cy - MARK / 2, MARK, MARK], 18, p.tone.rgb());
    let title_y = y + PAD - 2 + (MARK - title_h).max(0) / 2;
    ui.c.text(&title, [x + TEXT_AT, title_y, column, title_h], 19, 600, INK, DT_WORDBREAK);

    // (The view reaches into the margin on the right: its thumb stands there.)
    if view > 0 {
        let top = y + head + gap;
        let from = ui.scroll_begin(VIEW, [x + TEXT_AT - 4, top, column + 4 + PAD - 6, view]);
        self::body(ui, card, [x + TEXT_AT, from + 1, column], job, true);
        ui.scroll_end(body);
    }

    // The answers on a ground of their own.
    let fy = y + h - foot;
    ui.clip_begin([x, fy, w, foot]);
    ui.c.round_argb([x, y, w, h], RADIUS, 0x2400_0000);
    ui.clip_end();
    ui.c.fill_rect_argb([x + 1, fy, w - 2, 1], HAIRLINE_ARGB);
    let mut at = [x + w - PAD - widths.iter().sum::<i32>() - BETWEEN * (widths.len().max(1) as i32 - 1), fy + 16];
    for (a, &bw) in p.answers.iter().zip(&widths) {
        let place = if stacked { [x + PAD, at[1], w - 2 * PAD, BUTTON_H] } else { [at[0], at[1], bw, BUTTON_H] };
        ui.button(place, &button_of(a), Own::Answer(a.id));
        // (What Enter takes. The keys' own ring stands there instead once
        // they have moved it.)
        if a.id == p.enter && p.answers.len() > 1 && controls::focused().is_none() {
            let [bx, by, bw, bh] = place;
            ui.c.stroke_round_argb([bx - 3, by - 3, bw + 6, bh + 6], 11, 1.5, with_alpha(INK, 0.50));
        }
        if stacked { at[1] += BUTTON_H + BETWEEN } else { at[0] += bw + BETWEEN }
    }
    if content < 1.0 {
        ui.c.round_argb([x, y, w, h], RADIUS, with_alpha(CARD, 1.0 - content));
    }
}

/// What stands between the title and the answers, from `y` down, `w` wide:
/// its height; drawn where `paint`.
fn body(ui: &mut Ui, card: &Card, [x, y, w]: [i32; 3], job: Option<&Progress>, paint: bool) -> i32 {
    let p = &card.popup;
    let mut at = y;
    if !p.text.is_empty() {
        at += words(ui, &p.text, [x, at, w], 15, 400, SUBTEXT, paint) + GAP;
    }
    if !p.lines.is_empty() {
        at += list(ui, p, [x, at, w], paint) + GAP;
    }
    if !p.place.is_empty() {
        let copied = card.copied == Some(PLACE);
        let b = Button::secondary(t(if copied { "launcher.pop.copied" } else { "launcher.pop.copy" })).icon(if copied { Icon::Check } else { Icon::Copy });
        let bw = ui.button_w(&b);
        let field = w - bw - 8;
        let lines = folded(ui.c, &p.place, field - 24, 13);
        let h = (lines.len() as i32 * 18 + 18).max(BUTTON_H);
        if paint {
            well(ui, [x, at, field, h]);
            mono(ui, &lines, [x + 12, at + (h - lines.len() as i32 * 18) / 2, field - 24], 13, 18);
            ui.button([x + w - bw, at, bw, BUTTON_H], &b, Own::Answer(PLACE));
        }
        at += h + GAP;
    }
    if let Some(typed) = &card.typed {
        let h = if p.story.is_empty() { 40 } else { STORY_LINES as i32 * STORY_STEP + 22 };
        if paint && p.story.is_empty() {
            input(ui, typed, [x, at, w, h], !card.fault.is_empty());
        } else if paint {
            story(ui, typed, &p.story, [x, at, w, h]);
        }
        at += h;
        if card.fault.is_empty() {
            at += GAP;
        } else {
            at += 8 + words(ui, &card.fault, [x, at + 8, w], 13, 600, kit::RED, paint) + GAP;
        }
    }
    if p.job {
        at += running(ui, job, [x, at, w], paint) + GAP;
    }
    if !p.note.is_empty() {
        at += words(ui, &p.note, [x, at, w], 13, 400, DIM, paint) + GAP;
    }
    if !p.details.is_empty() {
        at += details(ui, card, [x, at, w], paint) + GAP;
    }
    (at - y - GAP).max(0)
}

/// Wrapped text at `x`, `y`, `w` wide; its height.
fn words(ui: &mut Ui, text: &str, [x, y, w]: [i32; 3], size: i32, weight: i32, rgb: u32, paint: bool) -> i32 {
    let text = soft(ui.c, text, w, size, weight);
    let h = ui.c.text_height(&text, w, size, weight);
    if paint && ui.visible(y, h) {
        ui.c.text(&text, [x, y, w, h], size, weight, rgb, DT_WORDBREAK);
    }
    h
}

/// A name is heavier than what is said about it; a whole sentence in its place
/// is not (three heavy lines are hard to read).
fn heavy(name: &str, about: &str) -> i32 {
    if about.is_empty() || name.ends_with(['.', '\u{3002}']) { 500 } else { 600 }
}

/// Several things, one under the other, on a card.
fn list(ui: &mut Ui, p: &Popup, [x, y, w]: [i32; 3], paint: bool) -> i32 {
    let inner = w - 46;
    let heights: Vec<(i32, i32)> = p
        .lines
        .iter()
        .map(|(name, about)| {
            let name_h = words(ui, name, [0, 0, inner], 14, heavy(name, about), INK, false);
            (name_h, if about.is_empty() { 0 } else { 3 + words(ui, about, [0, 0, inner], 13, 400, SUBTEXT, false) })
        })
        .collect();
    let row = |(name, about): (i32, i32)| name + about + 22;
    let all = heights.iter().map(|&h| row(h)).sum();
    if !paint {
        return all;
    }
    ui.card([x, y, w, all]);
    let mut at = y;
    for (n, ((name, about), &(name_h, about_h))) in p.lines.iter().zip(&heights).enumerate() {
        if n > 0 {
            ui.hairline(x + 1, at, w - 2);
        }
        ui.dot(x + 18, at + 21, p.tone, false);
        words(ui, name, [x + 34, at + 11, inner], 14, heavy(name, about), INK, true);
        if about_h > 0 {
            words(ui, about, [x + 34, at + 11 + name_h + 3, inner], 13, 400, SUBTEXT, true);
        }
        at += row((name_h, about_h));
    }
    all
}

/// A dark field: a path, the details.
fn well(ui: &mut Ui, at: Rect) {
    ui.c.round_argb(at, 8, 0x5a00_0000);
    ui.c.stroke_round_argb(at, 8, 1.0, 0x18ff_ffff);
}

fn mono(ui: &mut Ui, lines: &[String], [x, y, w]: [i32; 3], size: i32, step: i32) {
    for (n, line) in lines.iter().enumerate() {
        let at = y + n as i32 * step;
        if ui.visible(at, step) {
            ui.c.mono(line, [x, at, w + 8, step], size, SUBTEXT, LINE);
        }
    }
}

/// The line to type in: the end of what was typed is always in sight.
fn input(ui: &mut Ui, typed: &str, at: Rect, wrong: bool) {
    let [x, y, w, h] = at;
    ui.c.round_argb(at, 8, with_alpha(FIELD, 1.0));
    ui.c.round_argb(at, 8, 0x4000_0000);
    ui.c.stroke_round_argb(at, 8, 1.5, with_alpha(if wrong { kit::RED } else { ROSE }, 0.75));
    let (room, text_w) = (w - 28, ui.c.text_width(typed, 15, 500));
    let from = x + 14 - (text_w + 2 - room).max(0);
    ui.clip_begin([x + 12, y, w - 24, h]);
    ui.c.text(typed, [from, y, text_w + 8, h], 15, 500, INK, LINE);
    ui.c.fill_rect_argb([from + text_w + 1, y + 10, 2, h - 20], with_alpha(ROSE_BRIGHT, 1.0));
    ui.clip_end();
}

/// The room for one's own words: their last [`STORY_LINES`] lines, or `hint`
/// while there are none.
fn story(ui: &mut Ui, typed: &str, hint: &str, at: Rect) {
    let [x, y, w, h] = at;
    ui.c.round_argb(at, 8, with_alpha(FIELD, 1.0));
    ui.c.round_argb(at, 8, 0x4000_0000);
    ui.c.stroke_round_argb(at, 8, 1.5, with_alpha(ROSE, 0.75));
    let room = w - 32;
    if typed.is_empty() {
        ui.c.text(hint, [x + 16, y + 11, room, h - 22], 15, 400, DIM, DT_WORDBREAK);
    }
    let lines = wrapped(ui.c, typed, room, 15, 500);
    let shown = &lines[lines.len().saturating_sub(STORY_LINES)..];
    for (n, line) in shown.iter().enumerate() {
        ui.c.text(line, [x + 14, y + 11 + n as i32 * STORY_STEP, room + 8, STORY_STEP], 15, 500, INK, LINE);
    }
    // The place where the next letter goes.
    let (n, end) = shown.last().map_or((0, 0), |line| (shown.len() as i32 - 1, ui.c.text_width(line, 15, 500)));
    ui.c.fill_rect_argb([x + 14 + end, y + 12 + n * STORY_STEP, 2, STORY_STEP - 3], with_alpha(ROSE_BRIGHT, 1.0));
}

/// `text`'s lines, each no wider than `width`, broken between its words
/// where it can be. Every character is in one of them, the spaces too.
fn wrapped(c: &Canvas, text: &str, width: i32, size: i32, weight: i32) -> Vec<String> {
    let fits = |s: &str| c.text_width(s.trim_end(), size, weight) <= width;
    let mut lines = vec![String::new()];
    for word in text.split_inclusive(' ') {
        let line = lines.last_mut().expect("one line at least");
        let longer = format!("{line}{word}");
        if fits(&longer) {
            *line = longer;
            continue;
        }
        let pieces = if fits(word) { vec![word.to_owned()] } else { cut(word, fits) };
        if line.is_empty() {
            lines.pop();
        }
        lines.extend(pieces);
    }
    lines
}

/// The running job: its step, how far it is and its bar, as under PLAY
/// (`shell::job_now`; the same bar, so it never says another number). The
/// height is the same whatever the job says, so that nothing moves.
fn running(ui: &mut Ui, job: Option<&Progress>, [x, y, w]: [i32; 3], paint: bool) -> i32 {
    const H: i32 = 26 + 8 + 10 + 36;
    let Some(p) = job.filter(|_| paint) else { return H };
    let title = if p.steps > 1 { tf("launcher.bar.step", &[&p.step, &p.steps, &p.title]) } else { p.title.clone() };
    let count = (p.total > 0).then(|| p.done.min(p.total) as f32 / p.total as f32);
    let bar = ui.glide(kit::key("job-progress", 0), Fed { step: p.step, steps: p.steps, count, left: super::super::countdown::left() });
    let done = bar.done();
    let ratio = (count.is_some() || bar.shown > 0.0).then_some(bar.shown);
    let percent = ratio.map_or_else(|| t("launcher.ready.working").to_owned(), |r| format!("{}%", (r * 100.0 + 1e-3).floor() as u32));
    let percent_w = ui.c.text_width(&percent, 14, 700) + 4;
    ui.c.text(&title, [x, y, w - percent_w - 12, 20], 14, 600, INK, LINE);
    ui.c.text(&percent, [x + w - percent_w, y, percent_w, 20], 14, 700, if done { TEAL } else { ROSE_BRIGHT }, LINE);
    ui.progress([x, y + 26, w, 8], ratio, done);
    let still = if done { 0 } else { bar.still(ui.now()) };
    ui.c.text(&shell::under_bar(&p.title, &p.detail, bar.stands(), still), [x, y + 44, w, 36], 13, 400, DIM, DT_WORDBREAK | DT_END_ELLIPSIS);
    H
}

/// "Show details" and what is under it.
fn details(ui: &mut Ui, card: &Card, [x, y, w]: [i32; 3], paint: bool) -> i32 {
    const ROW: i32 = 24;
    let open = ui.anim(fold_key(), if card.unfolded { 1.0 } else { 0.0 }, 150);
    let lines = if open > 0.0 { folded(ui.c, &card.popup.details, w - 28, 12) } else { Vec::new() };
    let field = ((lines.len() as i32 * 17 + 22) as f32 * open).round() as i32;
    let h = ROW + if open > 0.0 { 8 + field } else { 0 };
    if !paint {
        return h;
    }
    let b = Button::link(t(if card.unfolded { "launcher.pop.details_hide" } else { "launcher.pop.details_show" })).icon(if card.unfolded { Icon::Up } else { Icon::Down });
    ui.button([x, y, ui.button_w(&b), ROW], &b, Own::Answer(DETAILS));
    if open > 0.0 {
        let copied = card.copied == Some(COPY);
        let b = Button::link(t(if copied { "launcher.pop.copied" } else { "launcher.pop.copy" })).icon(if copied { Icon::Check } else { Icon::Copy });
        let bw = ui.button_w(&b);
        ui.button([x + w - bw, y, bw, ROW], &b, Own::Answer(COPY));
        let at = [x, y + ROW + 8, w, field];
        well(ui, at);
        ui.clip_begin(at);
        mono(ui, &lines, [x + 14, at[1] + 11, w - 28], 12, 17);
        ui.clip_end();
    }
    h
}

/// `text` with a break put into every word wider than `width` (a path, a
/// link), which the system would cut off. Writing without spaces between its
/// words is left alone: the system breaks it anywhere.
fn soft(c: &Canvas, text: &str, width: i32, size: i32, weight: i32) -> String {
    let fits = |s: &str| c.text_width(s, size, weight) <= width;
    let wide = |word: &str| word.len() > 12 && !word.chars().any(|ch| ch as u32 >= 0x2e80) && !fits(word);
    if !text.split([' ', '\n']).any(wide) {
        return text.to_owned();
    }
    let word = |word: &str| if wide(word) { cut(word, fits).join("\n") } else { word.to_owned() };
    let line = |line: &str| line.split(' ').map(word).collect::<Vec<_>>().join(" ");
    text.split('\n').map(line).collect::<Vec<_>>().join("\n")
}

/// `text`'s lines in the monospace face, each no wider than `width`.
fn folded(c: &Canvas, text: &str, width: i32, size: i32) -> Vec<String> {
    let fits = |s: &str| c.width_in(Face::Mono, s, size, 400) <= width;
    text.lines().map(|l| l.trim_end().replace('\t', "    ")).flat_map(|line| if fits(&line) { vec![line] } else { cut(&line, fits) }).collect()
}

/// `text` in pieces that each fit, broken after a mark or a space where one
/// is near the end.
fn cut(text: &str, fits: impl Fn(&str) -> bool) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut pieces = Vec::new();
    let mut from = 0;
    while from < chars.len() {
        let piece = |n: usize| chars[from..from + n].iter().collect::<String>();
        let most = chars.len() - from;
        let (mut low, mut high) = (1, most);
        while low < high {
            let middle = (low + high).div_ceil(2);
            if fits(&piece(middle)) { low = middle } else { high = middle - 1 }
        }
        let nice = (low < most).then(|| (low / 2..low).rev().find(|&n| matches!(chars[from + n], '\\' | '/' | ' ' | '-' | '_' | '.' | ',' | '&' | ';')).map(|n| n + 1)).flatten();
        let n = nice.unwrap_or(low);
        pieces.push(piece(n));
        from += n;
    }
    pieces
}

// ---- toasts ----------------------------------------------------------------

struct Toast {
    id: i32,
    /// What it is about: a newer one takes the place of an older.
    about: Option<&'static str>,
    tone: Tone,
    text: String,
    /// The time it still has, in milliseconds.
    left: i64,
    going: bool,
}

/// How many are shown at once: the oldest makes room.
const TOASTS_MOST: usize = 3;

/// How long `text` stays: long enough to read twice. What went wrong stays
/// longer; what is still being done stays until something says it is over
/// ([`toast_gone`], or a newer one about the same thing), two minutes at most.
fn stays(tone: Tone, text: &str) -> i64 {
    let read = 3_600 + 50 * text.chars().count() as i64;
    match tone {
        Tone::Busy => 120_000,
        Tone::Bad | Tone::Warn => (read + 2_000).clamp(6_500, 12_000),
        _ => read.clamp(4_500, 9_000),
    }
}

/// Says `text` at the bottom right for a few seconds. For what needs no
/// answer; from any thread.
pub(super) fn toast(window: HWND, tone: Tone, text: &str) {
    send(window, Sent::Show(None, tone, text.to_owned()));
}

/// [`toast`] in place of the last one about the same thing.
pub(super) fn toast_about(window: HWND, about: &'static str, tone: Tone, text: &str) {
    send(window, Sent::Show(Some(about), tone, text.to_owned()));
}

/// What was said about `about` is over.
pub(super) fn toast_gone(window: HWND, about: &'static str) {
    send(window, Sent::Gone(about));
}

fn send(window: HWND, what: Sent) {
    if away(window) {
        SENT.lock().unwrap_or_else(|e| e.into_inner()).push(what);
        // SAFETY: only a wakeup, never a pointer across threads.
        unsafe {
            PostMessageW(window, WAKE, 0, 0);
        }
        return;
    }
    if SHOWN.with_borrow_mut(|all| take(all, what)) {
        // SAFETY: a timer of our own window.
        unsafe {
            SetTimer(window, TOAST_TICK, TOAST_EVERY_MS, None);
        }
    }
    again(window);
}

/// The window's thread woken ([`WAKE`]): what other threads sent; `ended`,
/// a job's bar is gone.
pub(super) fn wake(window: HWND, ended: bool) {
    if ended {
        job_over();
        return again(window);
    }
    let sent = std::mem::take(&mut *SENT.lock().unwrap_or_else(|e| e.into_inner()));
    for what in sent {
        send(window, what);
    }
}

/// `what` done to the toasts shown; whether any is shown now.
fn take(all: &mut Vec<Toast>, what: Sent) -> bool {
    match what {
        Sent::Gone(about) => all.iter_mut().filter(|t| t.about == Some(about)).for_each(|t| t.going = true),
        Sent::Show(about, tone, text) => {
            let left = stays(tone, &text);
            let same = all.iter_mut().find(|t| !t.going && if about.is_some() { t.about == about } else { t.about.is_none() && t.text == text });
            if let Some(t) = same {
                (t.tone, t.text, t.left) = (tone, text, left);
                return true;
            }
            let id = NEXT_TOAST.get();
            NEXT_TOAST.set((id + 1) % 100_000);
            all.push(Toast { id: TOASTS + id, about, tone, text, left, going: false });
            let more = all.iter().filter(|t| !t.going).count().saturating_sub(TOASTS_MOST);
            all.iter_mut().filter(|t| !t.going).take(more).for_each(|t| t.going = true);
        }
    }
    !all.is_empty()
}

/// The toasts' time goes on ([`TOAST_TICK`]): only while they can be seen,
/// and not under a box, nor for the one the mouse is on.
pub(super) fn tick(window: HWND) {
    // SAFETY: only asks about our window.
    let seen = unsafe { IsWindowVisible(window) != 0 && IsIconic(window) == 0 } && !modal();
    let (hot, instant) = {
        let tables = kit_tables();
        (tables.hot, tables.instant)
    };
    let (left, changed) = SHOWN.with_borrow_mut(|all| {
        let changed = seen && older(all, i64::from(TOAST_EVERY_MS), hot);
        if instant {
            all.retain(|t| !t.going);
        }
        (all.len(), changed)
    });
    if left == 0 {
        // SAFETY: the timer `send` set.
        unsafe {
            KillTimer(window, TOAST_TICK);
        }
    }
    if changed {
        again(window);
    }
}

/// `ms` less for every toast but the one under the mouse; whether one goes.
fn older(all: &mut [Toast], ms: i64, hot: Option<Hit>) -> bool {
    let mut changed = false;
    for t in all.iter_mut().filter(|t| !t.going && hot != Some(Hit::Own(Own::Answer(t.id)))) {
        t.left -= ms;
        t.going = t.left <= 0;
        changed |= t.going;
    }
    changed
}

/// The toasts, the newest lowest, over the page's bottom right corner.
/// Returns the place they take, for the text boxes, which are controls of
/// their own and would stand over them.
pub(super) fn toasts(ui: &mut Ui) -> Option<Rect> {
    const MOST_W: i32 = 400;
    const SIDE: i32 = 18;
    SHOWN.with_borrow_mut(|all| {
        let mut bottom = lh() - 16;
        let mut taken: Option<Rect> = None;
        all.retain(|toast| {
            let shown = ui.anim_from(kit::key("toast", toast.id as u64), 0.0, if toast.going { 0.0 } else { 1.0 }, if toast.going { OUT_MS } else { 220 });
            if toast.going && shown < 0.02 {
                return false;
            }
            true
        });
        for toast in all.iter().rev() {
            let key = kit::key("toast", toast.id as u64);
            let shown = ui.anim(key, if toast.going { 0.0 } else { 1.0 }, if toast.going { OUT_MS } else { 220 });
            let room = MOST_W - 2 * SIDE - 26 - 20;
            let text = soft(ui.c, &toast.text, room, 14, 500);
            let text_w = text.lines().map(|l| ui.c.text_width(l, 14, 500)).max().unwrap_or(0).min(room) + 2;
            let text_h = ui.c.text_height(&text, text_w, 14, 500);
            let (w, h) = (text_w + 2 * SIDE + 26 + 20, text_h.max(20) + 28);
            let x = lw() - 20 - w + ((1.0 - shown) * if toast.going { 0.0 } else { 26.0 }).round() as i32;
            let top = ui.anim(key ^ 1, (bottom - h) as f32, 160).round() as i32;
            let at = [x, top, w, h];
            bottom -= h + 10;
            taken = Some(taken.map_or(at, |[tx, ty, tw, th]| {
                let (l, u) = (tx.min(x), ty.min(top));
                [l, u, (tx + tw).max(x + w) - l, (ty + th).max(top + h) - u]
            }));
            let rgb = toast.tone.rgb();
            for (grow, alpha) in [(12, 0.10), (5, 0.16)] {
                ui.c.round_argb([x - grow, top - grow + 6, w + 2 * grow, h + 2 * grow], 12 + grow, with_alpha(0, alpha * shown));
            }
            ui.c.round_argb(at, 12, with_alpha(CARD, shown));
            ui.c.round_argb(at, 12, with_alpha(rgb, 0.07 * shown));
            ui.c.stroke_round_argb(at, 12, 1.0, with_alpha(rgb, 0.42 * shown));
            if toast.going || shown < 0.45 {
                continue;
            }
            let hover = ui.hit(at, Own::Answer(toast.id));
            ui.c.round_argb(at, 12, with_alpha(0xff_ffff, 0.06 * hover));
            let mark = [x + SIDE - 2, top, 20, h];
            match toast.tone {
                Tone::Busy | Tone::Idle => ui.dot(mark[0] + 10, top + h / 2, toast.tone, true),
                Tone::Good => ui.icon(Icon::Check, mark, 15, rgb),
                Tone::Warn => ui.icon(Icon::Warning, mark, 15, rgb),
                Tone::Bad => ui.icon(Icon::Error, mark, 15, rgb),
                Tone::Accent => ui.icon(Icon::Info, mark, 15, rgb),
            }
            ui.c.text(&text, [x + SIDE + 26, top + (h - text_h) / 2, text_w + 2, text_h], 14, 500, INK, DT_WORDBREAK);
            // (The way to close it lights up under the mouse; a click anywhere does.)
            ui.icon(Icon::Close, [x + w - SIDE - 8, top, 16, h], 9, kit::mix(0xff00_0000 | kit::FAINT, 0xff00_0000 | INK, hover) & 0x00ff_ffff);
            if shown < 1.0 {
                ui.c.round_argb(at, 12, with_alpha(CARD, 1.0 - (shown - 0.45) / 0.55));
            }
        }
        taken
    })
}

// ---- pictures and tests ----------------------------------------------------

/// `popup` open or none, for the pictures: `typed` in its line, its details
/// `unfolded`, `fault` under the line.
#[cfg(test)]
pub(super) fn open_for_test(popup: Option<Popup>, line: Option<&str>, unfolded: bool, fault: &str) {
    OPEN.set(popup.map(|p| Card { unfolded, fault: fault.to_owned(), ..Card::new(p, line.map(str::to_owned), 0) }));
}

/// The box began to come at `at` ([`kit::Ui::moment`]).
#[cfg(test)]
pub(super) fn comes_for_test(tables: &mut Tables, at: u64) {
    tables.restart(in_key(), 0.0, at);
}

/// The answers' own numbers beside the box's small buttons' and the toasts'.
#[cfg(test)]
pub(super) fn is_answer(id: i32) -> bool {
    id < DETAILS
}

/// Every text of `popup`.
#[cfg(test)]
pub(super) fn words_of(p: &Popup) -> Vec<&str> {
    let lines = p.lines.iter().flat_map(|(name, about)| [name.as_str(), about.as_str()]);
    [p.title.as_str(), &p.text, &p.note, &p.place, &p.details, &p.story].into_iter().chain(lines).chain(p.answers.iter().map(|a| a.label.as_str())).filter(|s| !s.is_empty()).collect()
}

/// Toasts for the pictures; none: no toast.
#[cfg(test)]
pub(super) fn toasts_for_test(all: &[(Tone, &str)]) {
    SHOWN.with_borrow_mut(|shown| {
        shown.clear();
        for (tone, text) in all {
            take(shown, Sent::Show(None, *tone, (*text).to_owned()));
        }
    });
}

/// What of `popup` would not fit in its box: a word wider than its column, or
/// answers past the card's edge. Nothing, in every language.
#[cfg(test)]
pub(super) fn misfits(ui: &mut Ui, popup: &Popup) -> Vec<String> {
    let (widths, w, stacked) = answers_of(ui, popup);
    let column = w - TEXT_AT - PAD;
    let mut found = Vec::new();
    let mut words = |text: &str, width: i32, size: i32, weight: i32| {
        for word in text.split_whitespace().filter(|word| !word.chars().any(|ch| ch as u32 >= 0x2e80)) {
            if ui.c.text_width(word, size, weight) > width {
                found.push(word.to_owned());
            }
        }
    };
    words(&popup.title, column, 19, 600);
    words(&popup.text, column, 15, 400);
    words(&popup.note, column, 13, 400);
    words(&popup.story, column - 32, 15, 400);
    for (name, about) in &popup.lines {
        words(name, column - 46, 14, 600);
        words(about, column - 46, 13, 400);
    }
    if stacked && widths.iter().any(|&bw| bw > w - 2 * PAD) || !stacked && widths.iter().sum::<i32>() > w - 2 * PAD {
        found.push("the answers".to_owned());
    }
    if ui.c.text_height(&popup.story, column - 32, 15, 400) > STORY_LINES as i32 * STORY_STEP {
        found.push("the hint".to_owned());
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(popup: Popup, typed: Option<&str>) -> Card {
        Card::new(popup, typed.map(str::to_owned), 1_000)
    }

    /// Enter's answer is the way back wherever there is something to decide,
    /// and the only answer where there is one.
    #[test]
    fn enter_takes_the_safe_answer() {
        assert_eq!(Popup::danger("Delete?").yes_danger("Delete").cancel("Keep").enter, IDCANCEL);
        assert_eq!(Popup::question("Fix?").yes("Fix").no("As it is").cancel("Back").enter, IDNO);
        assert_eq!(Popup::warning("Go on?").go_on("Start anyway").cancel("Back").enter, IDCANCEL);
        assert_eq!(Popup::info("Saved").ok("Close").enter, IDOK);
        assert_eq!(Popup::trouble("Crashed").report().ok("Close").enter, IDOK, "not the report");
        // Every box has the answer Enter takes.
        for p in [Popup::question("a").yes("b").cancel("c"), Popup::question("a").yes("b").no("c"), Popup::info("a").ok("b")] {
            assert!(p.answers.iter().any(|a| a.id == p.enter), "{p:?}");
        }
    }

    /// Nothing pressed in the first moment is an answer, except leaving.
    #[test]
    fn a_box_takes_no_answer_in_its_first_moment() {
        let mut c = card(Popup::question("a").yes("b").cancel("c"), None);
        answered(&mut c, IDYES, 1_000 + SETTLE_MS - 1);
        assert_eq!(c.result, None);
        answered(&mut c, IDYES, 1_000 + SETTLE_MS);
        assert_eq!(c.result, Some(IDYES));
        // The first answer stays.
        answered(&mut c, IDCANCEL, 9_000);
        assert_eq!(c.result, Some(IDYES));
        let mut c = card(Popup::question("a").yes("b").cancel("c"), None);
        answered(&mut c, IDCANCEL, 1_000);
        assert_eq!(c.result, Some(IDCANCEL));
    }

    /// A name that cannot be used keeps the box open and says why under it;
    /// typing on takes the fault away.
    #[test]
    fn a_name_that_cannot_be_used_keeps_the_box_open() {
        let wrong = |s: &str| s.is_empty().then(|| "empty".to_owned());
        let mut c = card(Popup::question("Name").ok("Save").cancel("Cancel"), Some("  "));
        c.result = Some(IDOK);
        assert!(refused(&mut c, &wrong));
        assert_eq!((c.result, c.fault.as_str()), (None, "empty"));
        typed(&mut c, u32::from('N'));
        assert_eq!((c.typed.as_deref(), c.fault.as_str()), (Some("  N"), ""));
        c.result = Some(IDOK);
        assert!(!refused(&mut c, &wrong));
        // Leaving is never refused.
        let mut c = card(Popup::question("Name").ok("Save").cancel("Cancel"), Some(""));
        c.result = Some(IDCANCEL);
        assert!(!refused(&mut c, &wrong));
    }

    /// The line takes 32 characters and no control characters; Backspace
    /// takes the last one away.
    #[test]
    fn the_line_takes_a_name() {
        let mut c = card(Popup::question("Name").ok("Save"), Some(""));
        for ch in "a\u{9}\u{e9}".chars() {
            typed(&mut c, ch as u32);
        }
        assert_eq!(c.typed.as_deref(), Some("a\u{e9}"));
        typed(&mut c, 8);
        for _ in 0..50 {
            typed(&mut c, u32::from('x'));
        }
        assert_eq!(c.typed.as_deref().map(|s| s.chars().count()), Some(TYPED_MOST));
    }

    /// Messages come in the order they were sent, the same one once.
    /// One's own words: more of them than a name has, broken between the
    /// words, and what is pasted is one run of words.
    #[test]
    fn a_story_takes_a_few_lines() {
        let mut c = card(Popup::info("What went wrong?").story("For example").ok("Make").cancel("Back"), Some(""));
        assert_eq!(c.popup.enter, IDOK);
        "black windows ".chars().for_each(|ch| typed(&mut c, ch as u32));
        words_put(&mut c, "in the rain,\r\n\tby the  docks");
        assert_eq!(c.typed.as_deref(), Some("black windows in the rain, by the docks"));
        words_put(&mut c, &"w".repeat(2 * STORY_MOST));
        assert_eq!(c.typed.as_ref().map(|s| s.chars().count()), Some(STORY_MOST));
        // A name's line stays a name's.
        let mut c = card(Popup::info("Name").ok("Save"), Some(""));
        "w".repeat(99).chars().for_each(|ch| typed(&mut c, ch as u32));
        assert_eq!(c.typed.as_ref().map(|s| s.chars().count()), Some(TYPED_MOST));
    }

    #[test]
    fn messages_wait_their_turn() {
        let mut later = VecDeque::new();
        for title in ["one", "two", "one"] {
            queue(&mut later, Popup::info(title).ok("Close"));
        }
        assert_eq!(later.iter().map(|p| p.title.as_str()).collect::<Vec<_>>(), ["one", "two"]);
    }

    /// Tab goes round the box's buttons and never out of it.
    #[test]
    fn tab_stays_in_the_box() {
        let order = [DETAILS, IDYES, IDCANCEL].map(|id| Hit::Own(Own::Answer(id)));
        assert_eq!(round(&order, Some(order[2]), false), Some(order[0]));
        assert_eq!(round(&order, Some(order[0]), true), Some(order[2]));
        assert_eq!(round(&order, Some(order[0]), false), Some(order[1]));
        assert_eq!(round(&order, None, false), Some(order[0]));
        assert_eq!(round(&[], None, false), None);
    }

    /// A box about a job goes with the job, as its way back; any other stays.
    #[test]
    fn a_box_about_a_job_goes_with_it() {
        open_for_test(Some(Popup::question("Stop?").with_job().yes_danger("Stop").cancel("Go on")), None, false, "");
        job_over();
        assert_eq!(OPEN.with_borrow(|c| c.as_ref().and_then(|c| c.result)), Some(IDCANCEL));
        open_for_test(Some(Popup::question("Delete?").yes_danger("Delete").cancel("Keep")), None, false, "");
        job_over();
        assert_eq!(OPEN.with_borrow(|c| c.as_ref().and_then(|c| c.result)), None);
        open_for_test(None, None, false, "");
    }

    /// A text from a caller with nothing more: its short first paragraph is
    /// the title.
    #[test]
    fn a_plain_text_finds_its_title() {
        let p = Popup::plain("The game cannot start yet:\n\nFree some space.");
        assert_eq!((p.title.as_str(), p.text.as_str()), ("The game cannot start yet", "Free some space."));
        let p = Popup::plain("Nothing to do.");
        assert_eq!((p.title.as_str(), p.text.as_str()), ("Nothing to do", ""));
        let long = "A sentence that is much too long to be a title, and so is the text of the box.";
        let p = Popup::plain(long);
        assert_eq!((p.title.as_str(), p.text.as_str()), ("Mudskipper", long));
    }

    /// An error's reason is said, what led to it is under Details; Windows'
    /// own words are only there.
    #[test]
    fn an_errors_details_are_folded_away() {
        let e = anyhow::anyhow!("the pack is damaged").context("The add-on could not be read");
        let p = failed("Not changed", &e);
        assert_eq!((p.text.as_str(), p.details.as_str()), ("The add-on could not be read", "The add-on could not be read: the pack is damaged"));
        assert!(failed("Not changed", &anyhow::anyhow!("Just this")).details.is_empty());
        let e = anyhow::Error::from(std::io::Error::from_raw_os_error(5));
        let p = failed("Not changed", &e);
        assert_eq!(p.text, t("launcher.pop.reason"));
        assert!(p.details.contains("os error 5"), "{}", p.details);
        // (A refused Play says what it is, Windows' words in it or not.)
        let p = failed("Not started", &super::super::super::Refused::new("launcher.pop.failed.play.saves", &e).into());
        assert!(p.text != t("launcher.pop.reason") && p.text.contains("os error 5"), "{}", p.text);
    }

    /// Three toasts at most, the oldest going first; one about the same thing
    /// takes the older one's place, and the same words are not said twice.
    #[test]
    fn toasts_make_room_and_take_each_others_place() {
        let mut all = Vec::new();
        let show = |all: &mut Vec<Toast>, about, text: &str| take(all, Sent::Show(about, Tone::Good, text.to_owned()));
        for text in ["1", "2", "2", "3", "4"] {
            show(&mut all, None, text);
        }
        assert_eq!(all.iter().map(|t| (t.text.as_str(), t.going)).collect::<Vec<_>>(), [("1", true), ("2", false), ("3", false), ("4", false)]);
        all.clear();
        show(&mut all, Some("update"), "Checking");
        show(&mut all, Some("update"), "Up to date");
        show(&mut all, Some("report"), "Up to date");
        assert_eq!(all.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(), ["Up to date", "Up to date"]);
        take(&mut all, Sent::Gone("update"));
        assert_eq!(all.iter().map(|t| t.going).collect::<Vec<_>>(), [true, false]);
    }

    /// A toast goes once its time is up, not while the mouse is on it.
    #[test]
    fn a_toast_goes_by_itself() {
        let mut all = Vec::new();
        take(&mut all, Sent::Show(None, Tone::Good, "Saved".to_owned()));
        let hot = Some(Hit::Own(Own::Answer(all[0].id)));
        for _ in 0..100 {
            assert!(!older(&mut all, 250, hot));
        }
        let ticks = (1..100).find(|_| older(&mut all, 250, None)).unwrap();
        assert_eq!(ticks * 250, 4_500);
        assert!(all[0].going);
        assert!(stays(Tone::Bad, "Saved") > stays(Tone::Good, "Saved"));
        assert!(stays(Tone::Busy, "Checking") > 60_000);
    }

    /// Long words are broken where they fit, after a mark where one is near.
    #[test]
    fn long_words_are_broken() {
        let fits = |s: &str| s.chars().count() <= 10;
        assert_eq!(cut(r"C:\Users\Player\saves", fits), [r"C:\Users\", r"Player\", "saves"]);
        assert_eq!(cut("abcdefghijklmnopqrstuvwxyz", fits), ["abcdefghij", "klmnopqrst", "uvwxyz"]);
        assert_eq!(cut("short", fits), ["short"]);
    }
}
