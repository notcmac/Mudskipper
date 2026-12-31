//! The Home page (2026-12-10, the launcher rework; its tab says Play since 2026-12-30). Calm and clear, one screen, nothing to scroll:
//!
//! - **the hero**, in the middle of the window (2026-12-30; of the room left
//!   of the cards before): the logo over
//!   a soft glow, the name, and under it the engine the next run plays: where
//!   there are two, the choice between them (2026-12-28,
//!   Settings' row before), else its name with the version;
//! - **PLAY**, large, under the updater, and under it how things stand
//!   (2026-12-30; the console's button stood there, which is one of the left
//!   buttons since). The page gives them their places; `shell::large_play`
//!   draws them;
//! - **the game's row** at the bottom, under the hero: "Choose your game"
//!   (numbered, one sentence on what to pick, Browse) until the game is
//!   chosen, then one small line with where it is and a "Change" (2026-12-28;
//!   the page's whole width before);
//! - **three cards of one width**, each as high as what it says, one under the
//!   other in the bottom right corner (2026-12-30): the **extras**, a switch each for the Ultimate Edition and the
//!   Vice City Pack, off until the player says they own it; the
//!   **achievements** (`super::achievements`): how many the engine has recorded
//!   as complete, their score and share, a click opens their page
//!   (`page_achievements`); and the **last session** (`super::session`), once
//!   there is one.
//!
//! (The graphics preset's three choices stood above the extras on 2026-12-23
//! for a day. The presets are in Settings.)
//!
//! The page keeps no state of its own. `draw` runs while the window's state
//! is locked: it reads only what `window.rs` lists under "For the pages" as
//! safe in `draw`; `click` calls the ones that take the window.

use mudskipper_core::i18n::text as t;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{DRAW_TEXT_FORMAT, DT_CENTER, DT_PATH_ELLIPSIS, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK};

use super::achievements::Shown;
use super::super::choices::Choices;
use super::super::cmac::native;
use super::kit::{AMBER, BUTTON_H, Button, CHOICE_H, DIM, FAINT, Face, Hit, INK, INK_DARK, Icon, LINE, ORANGE, PAGE_PAD, RADIUS, ROSE, ROSE_BRIGHT, Rect, SUBTEXT, SWITCH_H, SWITCH_W, TEAL, Ui, mix, with_alpha};
use super::shell::{FOOT_PAD, PLAY_H, PLAY_W, STATE_H, STATE_W};

// The numbers of the page's clickable places (`click` gets them back).
/// Browse for the game, and "Change" once it is chosen.
const BROWSE: u32 = 1;
/// The updater's button (2026-12-18): Check for updates, Install, Retry or
/// Restart now, as the updater stands.
const UPDATE: u32 = 2;
/// The extras' switches (2026-12-21): this and the next, in `OWNED`'s order.
const EXTRA: u32 = 4;
const EXTRA_LAST: u32 = EXTRA + 1;
/// The achievements' card: opens their page (2026-12-22).
const ACHIEVEMENTS: u32 = 6;
/// The engine's two (2026-12-28): CMAC, and CMAC's native path.
const ENGINE: u32 = 8;
const ENGINE_NATIVE: u32 = ENGINE + 1;

/// The least room kept above and below the hero's column.
const EDGE: i32 = 16;
/// The logo is drawn in a square of this side at most and at least: as
/// large as the room left by what stands under it allows. (It is the first to
/// give way on a low page.)
const LOGO_MOST: i32 = 340;
const LOGO_LEAST: i32 = 110;
/// The band of the logo's square the mudskipper itself stands in, from the
/// square's top (the picture is clear above and below it): the hero is laid
/// out by this band, not by the square.
const LOGO_FROM: f32 = 0.27;
const LOGO_TO: f32 = 0.73;
/// The hero's lines: the room between the logo and the name, the name, and
/// the engine and version. (The line of state under them went, 2026-12-11.)
const NAME_ABOVE: i32 = 10;
const NAME_H: i32 = 38;
const TAG_H: i32 = 20;
/// The launcher's updater under the tag: the room above it and its height.
const UPDATE_ABOVE: i32 = 14;
const UPDATE_H: i32 = 36;
/// The choice of the engine in the tag's place: the room above it and all it takes.
const ENGINE_ABOVE: i32 = 6;
const ENGINE_H: i32 = ENGINE_ABOVE + CHOICE_H;
/// The room above PLAY, under the updater, and above what stands under PLAY.
const PLAY_ABOVE: i32 = 20;
const STATE_ABOVE: i32 = 14;
/// The engine's version on the NVIDIA engine's tag (2026-12-18:
/// "NVIDIA engine · 2.1", without the trial's mode). The release's own since 2026-12-21 (it said
/// 2.1 on 2.1.3).
const NV_VERSION: &str = env!("CARGO_PKG_VERSION");
/// The game's row: what stands left of its text (the card's edge, the
/// number, a gap), and its height once the game is chosen.
const STEP_LEAD: i32 = 16 + 28 + 14;
const DONE_H: i32 = 34;
/// The widest the game's row is once the game is chosen (2026-12-28), and
/// until it is.
const DONE_W: i32 = 470;
const ROW_MOST: i32 = 720;
/// The game's row along the page's bottom (2026-12-11): the room kept
/// between it and what stands above it. (Under it, and under the cards,
/// [`FOOT_PAD`].)
const ROW_ABOVE: i32 = 16;
/// The cards at the page's right end, one under the other and all of one width,
/// each as high as what it says (2026-12-30; all of one size, 330 wide,
/// before): their width, the room between two, and the least kept over the
/// first.
const CARDS_W: i32 = 264;
const CARDS_GAP: i32 = 12;
const CARDS_EDGE: i32 = 12;
/// The room at a card's sides, over its first line and under its last, its
/// first line's height, and that of a small line under it.
const CARD_PAD: i32 = 14;
const CARD_TOP: i32 = 10;
const CARD_FOOT: i32 = 12;
const HEAD_H: i32 = 22;
const SMALL_LINE: i32 = 18;
/// The heights of the extras' card (a switch's line in it), and of the
/// achievements' (what stands under its title).
const EXTRA_H: i32 = 30;
const EXTRAS_H: i32 = CARD_TOP + HEAD_H + SMALL_LINE + 4 + 2 * EXTRA_H + CARD_FOOT - 4;
const BADGE: i32 = 44;
const ACHIEVEMENTS_H: i32 = CARD_TOP + HEAD_H + 8 + BADGE + CARD_FOOT;
/// The least width the hero's column keeps clear beside the cards, and the
/// room between the two: its widest line is the updater's, which changes with
/// what it says, and the column must not move with that.
const COLUMN_LEAST: i32 = 340;
const COLUMN_GAP: i32 = 16;

/// Everything the page shows, gathered once per paint ([`View::of`]; the
/// tests make it by hand for every state). (The line of state, its colour
/// and PC Checks' count went with the line, 2026-12-11; the "Next run"
/// rows with their card to the left panel, the same day.)
struct View {
    /// The engine the next run plays, and the launcher's version.
    engine_tag: &'static str,
    version: &'static str,
    /// Where there are two engines to choose from, whether the native one is
    /// chosen (2026-12-28).
    native: Option<bool>,
    /// Where the chosen game is; `None` until it is chosen.
    game: Option<String>,
    /// The launcher's updater, as it stands (2026-12-18).
    update: Updater,
    /// The last session, beside the game's row (2026-12-18, `super::session`).
    session: Option<super::session::Session>,
    /// What that card says under its figures: how the session went and what
    /// held it back, a line each (2026-12-22, `super::session::recap`).
    recap: Vec<String>,
    /// The extras the player says they own, and whether the switches (and the
    /// engine's choice) can be used now (not while something runs: a change is
    /// not kept then).
    owned: [bool; 2],
    owned_enabled: bool,
    /// What the achievements' card says (2026-12-22, `super::achievements`).
    achievements: Shown,
}

/// Where the launcher's own update stands, for the updater under the hero
/// (2026-12-18; super::super::update).
#[derive(Clone, Debug, PartialEq)]
enum Updater {
    /// Updates are off (update::LIVE): the version alone.
    Off,
    Idle,
    Checking,
    UpToDate,
    Newer(String),
    /// The version, bytes so far and in all.
    Downloading(String, u64, u64),
    Ready(String),
    CheckFailed,
    InstallFailed,
}

impl Updater {
    /// As the updater module has it now. Safe in `draw`.
    fn now() -> Updater {
        use super::super::update::{self, Seen};
        if !update::LIVE {
            return Updater::Off;
        }
        match update::seen() {
            Seen::NotYet => Updater::Idle,
            Seen::Checking => Updater::Checking,
            Seen::UpToDate => Updater::UpToDate,
            Seen::Newer(_) if update::install_failed() => Updater::InstallFailed,
            Seen::Newer(release) => Updater::Newer(release.version),
            Seen::Failed => Updater::CheckFailed,
            Seen::Downloading => update::progress().map_or(Updater::Downloading(String::new(), 0, 0), |(v, done, total)| Updater::Downloading(v, done, total)),
            Seen::Ready(version) => Updater::Ready(version),
        }
    }
}

impl View {
    /// The page for the choices `c`, as things are now. Safe in `draw`:
    /// nothing here takes the window.
    fn of(c: &Choices) -> View {
        View {
            engine_tag: super::engine_tag(c),
            // 2026-12-17. Keep the requested comparison visible even if
            // the stored frame cap and generation settings differ.
            // ("NVIDIA engine · 1.6" since 2026-12-18: no trial mode
            // or frame cap in it; Mudskipper's own engine keeps its version.)
            version: NV_VERSION,
            native: native::offered(c).then(|| native::chosen(c)),
            game: super::game_chosen(c).then(|| c.exe.clone()),
            update: Updater::now(),
            session: super::session::last(),
            recap: super::session::recap::lines(),
            owned: c.owned,
            owned_enabled: !super::BUSY.load(std::sync::atomic::Ordering::Acquire),
            achievements: super::achievements::shown(),
        }
        .sampled()
    }

    /// The window's pictures show a last session (no log is read in tests).
    #[cfg(test)]
    fn sampled(self) -> View {
        let session = super::session::Session { began: "2026-12-18 21:14".into(), seconds: 4_380, average: 53.6, shown: Some(107.2), low: Some(40.0) };
        // (And a count where the NVIDIA engine plays: no store is read in tests either.)
        let count = Shown::Counts(mudskipper_menu::achievements::totals(&super::achievements::store()));
        let achievements = if self.achievements == Shown::NotYet { count } else { self.achievements };
        View { session: self.session.or(Some(session)), achievements, ..self }
    }

    #[cfg(not(test))]
    fn sampled(self) -> View {
        self
    }
}

/// Where the hero's column stands, from the top down: the logo's square and
/// the band of it the mudskipper is in, then each line's top.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Stack {
    /// The logo's square's side, and the height of the band seen.
    side: i32,
    seen: i32,
    /// The top of the band seen (the square begins above it).
    top: i32,
    name: i32,
    tag: i32,
    /// The updater's top (2026-12-18), PLAY's, and that of what stands under
    /// PLAY (2026-12-30).
    update: i32,
    play: i32,
    state: i32,
    /// Where the column ends.
    end: i32,
}

/// Lays the hero's column out in an area from `top`, `room` high: the logo
/// as large as the rest allows (between [`LOGO_LEAST`] and [`LOGO_MOST`]),
/// and the whole column a little over the middle, up and down, so that the
/// list PLAY's arrow opens has its room under it. `tag_h` is what stands
/// under the name: the engine's name, or the choice of it (2026-12-28).
fn stack(top: i32, room: i32, tag_h: i32) -> Stack {
    let words = NAME_ABOVE + NAME_H + tag_h + UPDATE_ABOVE + UPDATE_H + PLAY_ABOVE + PLAY_H + STATE_ABOVE + STATE_H;
    let band = LOGO_TO - LOGO_FROM;
    let side = (((room - 2 * EDGE - words) as f32 / band) as i32).clamp(LOGO_LEAST, LOGO_MOST);
    let seen = (side as f32 * band).round() as i32;
    let all = seen + words;
    let from = top + ((room - all) / 3).max(4);
    let name = from + seen + NAME_ABOVE;
    let tag = name + NAME_H;
    let update = tag + tag_h + UPDATE_ABOVE;
    let play = update + UPDATE_H + PLAY_ABOVE;
    Stack { side, seen, top: from, name, tag, update, play, state: play + PLAY_H + STATE_ABOVE, end: from + all }
}

/// Where everything on the page stands: the cards one under the other in the
/// bottom right corner; in the window's middle, as far as the cards and the
/// left buttons let it, the hero's column over the game's row at the bottom.
/// The row and the last card stand on one line.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Layout {
    /// The column's middle, and the width it has.
    cx: i32,
    column_w: i32,
    stack: Stack,
    /// The extras, the achievements and, once there is one, the last session.
    cards: Vec<Rect>,
    /// The game's row.
    row: Rect,
}

/// What the page's layout is made for: the game's row's height, the
/// updater's width, what stands under the name ([`stack`]), and how high the
/// last session's card is, once there is one.
#[derive(Clone, Copy)]
struct Wants {
    row_h: i32,
    update_w: i32,
    tag_h: i32,
    session_h: Option<i32>,
}

/// The middle of the hero's column in `area` and the width of the game's row
/// under it: the window's middle (the page ends where the window does), moved
/// only as far as what stands there needs to keep clear of the left buttons
/// and the cards.
fn middle(area: Rect, update_w: i32) -> (i32, i32) {
    let (left, right) = (area[0] + 4, area[0] + area[2] - PAGE_PAD - CARDS_W - COLUMN_GAP);
    let half = update_w.max(COLUMN_LEAST).max(STATE_W).min(right - left) / 2;
    let cx = ((area[0] + area[2]) / 2).clamp(left + half, right - half);
    (cx, (2 * (cx - left).min(right - cx)).min(ROW_MOST))
}

/// The page's layout in `area` (layout units).
fn layout(area: Rect, wants: Wants) -> Layout {
    let [ax, ay, aw, ah] = area;
    let Wants { row_h, update_w, tag_h, session_h } = wants;
    let (cx, w) = middle(area, update_w);
    let foot = ay + ah - FOOT_PAD;
    let row = [cx - w / 2, foot - row_h, w, row_h];
    let mut cards: Vec<Rect> = Vec::with_capacity(3);
    let mut under = foot;
    // (Only as high as the window leaves it, whatever a session had to say.)
    let most = foot - ay - CARDS_EDGE - ACHIEVEMENTS_H - EXTRAS_H - 2 * CARDS_GAP;
    for h in session_h.map(|h| h.min(most)).into_iter().chain([ACHIEVEMENTS_H, EXTRAS_H]) {
        cards.insert(0, [ax + aw - PAGE_PAD - CARDS_W, under - h, CARDS_W, h]);
        under -= h + CARDS_GAP;
    }
    Layout { cx, column_w: update_w.max(COLUMN_LEAST).min(w), stack: stack(ay, row[1] - ROW_ABOVE - ay, tag_h), cards, row }
}

#[cfg(test)]
thread_local! {
    /// The pictures' sample ([`sample`]), per thread: tests run side by side.
    static SAMPLE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// Single lines that did not fit their place in this thread's paints
    /// ([`line`]): a test in every language keeps it empty.
    static CUT: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// One line of text in `at`, cut with "..." where it does not fit. (The
/// tests note each one that is cut, so no language's text is cut unseen.)
fn line(ui: &Ui, text: &str, at: Rect, size: i32, weight: i32, rgb: u32, format: DRAW_TEXT_FORMAT) {
    #[cfg(test)]
    {
        let needs = ui.c.text_width(text, size, weight);
        if needs > at[2] {
            CUT.with_borrow_mut(|cut| cut.push(format!("{text:?} needs {needs} of {}", at[2])));
        }
    }
    ui.c.text(text, at, size, weight, rgb, format);
}

/// Draws the page in `area` (layout units: everything right of the left
/// buttons and under the top bar) for the choices `c`. Called at every paint.
/// Returns where PLAY stands, and what is under it (`shell::large_play`).
pub(super) fn draw(ui: &mut Ui, area: Rect, c: &Choices) -> [Rect; 2] {
    #[cfg(test)]
    let c = &sampled_choices(c);
    let view = View::of(c);
    super::cyber::lines(ui);
    paint(ui, area, &view)
}

/// The page for `v` in `area`: the hero's column over the game's row, and the
/// cards at the right of both. Returns as [`draw`].
fn paint(ui: &mut Ui, area: Rect, v: &View) -> [Rect; 2] {
    let session = v.session.as_ref().filter(|_| v.game.is_some()).map(|s| session_said(ui, s, &v.recap));
    let said = updater_says(ui, &v.update);
    let wants = Wants {
        row_h: step_height(ui, middle(area, said.w).1, v.game.is_some()),
        update_w: said.w,
        tag_h: if v.native.is_some() { ENGINE_H } else { TAG_H },
        session_h: session.as_ref().map(|s| s.h),
    };
    let l = layout(area, wants);

    hero(ui, l.cx - l.column_w / 2, l.column_w, &l.stack, v);
    updater(ui, l.cx, l.stack.update, &v.update, said);
    extras(ui, l.cards[0], v);
    achievements(ui, l.cards[1], v.achievements);
    if let (Some(session), Some(&at)) = (&session, l.cards.get(2)) {
        last_session(ui, at, session);
    }
    step(ui, l.row, v);
    let state_w = STATE_W.min(l.row[2]);
    [[l.cx - PLAY_W / 2, l.stack.play, PLAY_W, PLAY_H], [l.cx - state_w / 2, l.stack.state, state_w, STATE_H]]
}

/// A card's ground in `at`, `over` as far as the mouse is over one that opens something.
fn ground(ui: &Ui, at: Rect, over: f32) {
    ui.c.round_argb(at, RADIUS, mix(0x0affffff, 0x1cffffff, over));
    ui.c.stroke_round_argb(at, RADIUS, 1.0, mix(0x18ffffff, with_alpha(ROSE_BRIGHT, 0.75), over));
}

/// A card's first line: its picture and its title. Returns where the line's text ends.
fn headed(ui: &mut Ui, [x, y, ..]: Rect, icon: Icon, title: &str) -> i32 {
    ui.icon(icon, [x + CARD_PAD, y + CARD_TOP, 18, HEAD_H], 13, ROSE);
    let (left, title_w) = (x + CARD_PAD + 24, ui.c.text_width(title, 13, 600));
    line(ui, title, [left, y + CARD_TOP, title_w + 2, HEAD_H], 13, 600, INK, LINE);
    left + title_w
}

/// The game's paid extras in `at` (2026-12-21): what to do about them, then each one's name and
/// its switch, a line each.
fn extras(ui: &mut Ui, at: Rect, v: &View) {
    let [x, y, w, _] = at;
    ground(ui, at, 0.0);
    headed(ui, at, Icon::Add, t("launcher.home.owned.title"));
    let (left, right) = (x + CARD_PAD, x + w - CARD_PAD);
    let sub = y + CARD_TOP + HEAD_H;
    line(ui, t("launcher.home.owned.sub"), [left, sub, right - left, SMALL_LINE], 12, 400, DIM, LINE);
    for (n, name) in [t("launcher.home.owned.ultimate"), t("launcher.home.owned.vice_city")].into_iter().enumerate() {
        let top = sub + SMALL_LINE + 4 + n as i32 * EXTRA_H;
        line(ui, name, [left, top, right - SWITCH_W - 12 - left, EXTRA_H], 13, 600, if v.owned[n] { INK } else { SUBTEXT }, LINE);
        ui.switch([right - SWITCH_W, top + (EXTRA_H - SWITCH_H) / 2, SWITCH_W, SWITCH_H], v.owned[n], v.owned_enabled, Hit::Page(EXTRA + n as u32));
    }
}

/// The achievements' card in `at`: the way to their page beside the title; the crown's badge as
/// far as they have come; how many of the game's are complete, their score and share over a bar
/// of it, and "recorded on this PC", for it is this PC's record, not all the player has earned.
/// With nothing recorded one quiet line says so. A click opens their page.
fn achievements(ui: &mut Ui, at: Rect, shown: Shown) {
    use mudskipper_menu::badge::Kind;
    let [x, y, w, _] = at;
    let over = ui.hit(at, ACHIEVEMENTS);
    ground(ui, at, over);
    let titled = headed(ui, at, Icon::Star, t("launcher.home.achievements.title"));
    let lit = mix(0xff00_0000 | ROSE, 0xff00_0000 | ROSE_BRIGHT, over) & 0x00ff_ffff;
    let end = x + w - CARD_PAD;
    ui.icon(Icon::Right, [end - 12, y + CARD_TOP, 12, HEAD_H], 9, lit);
    let open = t("launcher.home.achievements.open");
    let open_w = ui.c.text_width(open, 12, 600);
    if titled + 12 + open_w + 16 <= end {
        line(ui, open, [end - 16 - open_w, y + CARD_TOP, open_w + 2, HEAD_H], 12, 600, lit, LINE);
    }
    let (kind, ratio) = match &shown {
        Shown::Counts(sums) => (super::page_achievements::crown_of(sums), Some(sums.percent() as f32 / 100.0)),
        _ => (Kind::Locked, None),
    };
    let mid = y + CARD_TOP + HEAD_H + 8 + BADGE / 2;
    super::page_achievements::badge(ui, kind, [x + CARD_PAD, mid - BADGE / 2, BADGE, BADGE]);
    let left = x + CARD_PAD + BADGE + 12;
    let (whose, count) = shown.words();
    // (The widest count of a long language a little smaller.)
    let fit = |weight: i32| if ui.c.text_width(&count, 13, weight) <= end - left { 13 } else { 12 };
    match ratio {
        Some(ratio) => {
            line(ui, &count, [left, mid - 25, end - left, 20], fit(600), 600, INK, LINE);
            ui.progress([left, mid - 2, end - left, 5], Some(ratio), true);
            line(ui, whose.unwrap_or(""), [left, mid + 6, end - left, SMALL_LINE], 12, 400, DIM, LINE);
        }
        None => line(ui, &count, [left, mid - 10, end - left, 20], fit(400), 400, DIM, LINE),
    }
}

/// What the last session's card says, and the height it takes for that.
struct SessionSaid {
    when: Vec<String>,
    stats: Vec<String>,
    recap: Vec<String>,
    h: i32,
}

/// The width of a card's lines.
const CARD_ROOM: i32 = CARDS_W - 2 * CARD_PAD;

/// `parts` in lines of a card, as many beside each other as fit, so that none
/// is broken in its middle.
fn lines_of(ui: &Ui, parts: Vec<String>, size: i32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for part in parts {
        if let Some(last) = lines.last_mut() {
            let both = format!("{last}  \u{b7}  {part}");
            if ui.c.text_width(&both, size, 400) <= CARD_ROOM {
                *last = both;
                continue;
            }
        }
        lines.push(part);
    }
    lines
}

/// The last session (2026-12-18, `super::session`): when it began, then how
/// long it ran, its average frame rate and its slowest 5%, as the engine
/// logged them. Under them, `recap`: how it went and what held it back,
/// whole sentences. All of it wrapped rather than cut.
fn session_said(ui: &Ui, s: &super::session::Session, recap: &[String]) -> SessionSaid {
    use mudskipper_core::i18n::format as tf;
    let minutes = s.seconds / 60;
    let played = if minutes >= 60 { tf("launcher.home.session.hours", &[&(minutes / 60), &(minutes % 60)]) } else { tf("launcher.home.session.minutes", &[&minutes.max(1)]) };
    // With frame generation the time goes beside the date, and the line under
    // it tells the frames drawn from those shown (2026-12-21).
    let mut when = vec![s.began.clone()];
    let mut parts = match s.shown {
        Some(shown) => {
            when.push(played);
            vec![
                tf("launcher.home.session.drawn", &[&format!("{:.0}", s.average)]),
                tf("launcher.home.session.shown", &[&format!("{shown:.0}")]),
            ]
        }
        None => vec![played, tf("launcher.home.session.average", &[&format!("{:.0}", s.average)])],
    };
    if let Some(low) = s.low {
        parts.push(tf("launcher.home.session.low", &[&format!("{low:.0}")]));
    }
    let (when, stats) = (lines_of(ui, when, 12), lines_of(ui, parts, 13));
    let lines = stats.iter().chain(recap).map(|l| 2 + ui.c.text_height(l, CARD_ROOM, 13, 400)).sum::<i32>();
    let h = CARD_TOP + HEAD_H + when.len() as i32 * SMALL_LINE + 2 + lines + CARD_FOOT;
    SessionSaid { when, stats, recap: recap.to_vec(), h }
}

/// The last session's card in `at`.
fn last_session(ui: &mut Ui, at: Rect, s: &SessionSaid) {
    let [x, y, _, h] = at;
    ground(ui, at, 0.0);
    headed(ui, at, Icon::Clock, t("launcher.home.session.title"));
    let left = x + CARD_PAD;
    let mut top = y + CARD_TOP + HEAD_H;
    for when in &s.when {
        line(ui, when, [left, top, CARD_ROOM, SMALL_LINE], 12, 400, DIM, LINE);
        top += SMALL_LINE;
    }
    top += 2;
    for (l, ink) in s.stats.iter().map(|l| (l, INK)).chain(s.recap.iter().map(|l| (l, SUBTEXT))) {
        let text_h = ui.c.text_height(l, CARD_ROOM, 13, 400);
        ui.c.text(l, [left, top + 2, CARD_ROOM, text_h], 13, 400, ink, DT_WORDBREAK);
        top += 2 + text_h;
    }
    #[cfg(test)]
    if top > y + h {
        CUT.with_borrow_mut(|cut| cut.push(format!("the last session needs {} of {h}", top - y)));
    }
    let _ = (top, h);
}

/// The launcher's name, as Home has it.
const NAME: &str = "MUDSKIPPER";

/// The hero, in the middle of the column from `x`, `w` wide: the logo over
/// a soft glow, the name, and the engine the next run plays with the
/// version. (The line of state and the sentence under it, which stood
/// here, went on 2026-12-11.)
fn hero(ui: &mut Ui, x: i32, w: i32, s: &Stack, v: &View) {
    let c = ui.c;
    let cx = x + w / 2;
    let glow = fish_glow(ui);
    // The glow: dusk rose behind the mudskipper, a warmer light where it
    // stands, and a thin horizon under it that fades out to both sides.
    // (Both lights rise and fall a little with the fish's glow, 2026-12-12;
    // much more since midday: from about half
    // to a third more than they were. Was 0.75 + 0.5 * glow.)
    let swell = 0.35 + 1.0 * glow;
    c.radial_glow(cx, s.top + s.seen / 2, s.side * 3 / 4, s.seen, with_alpha(ROSE_BRIGHT, 0x30 as f32 / 255.0 * swell));
    c.radial_glow(cx, s.top + s.seen, s.side / 2, s.seen / 2, with_alpha(ORANGE, 0x26 as f32 / 255.0 * swell));
    let (ground, half) = (s.top + s.seen + 1, s.side * 11 / 20);
    c.gradient_h_argb([cx - half, ground, half, 1], 0, with_alpha(ROSE_BRIGHT, 0.0), with_alpha(ROSE_BRIGHT, 0.60));
    c.gradient_h_argb([cx, ground, half, 1], 0, with_alpha(ROSE_BRIGHT, 0.60), with_alpha(ORANGE, 0.0));
    // The fish's own halo, in its shape, behind it (2026-12-12, `super::glow`).
    let fish = [cx - s.side / 2, s.top - (s.side as f32 * LOGO_FROM).round() as i32, s.side, s.side];
    super::glow::draw(c, super::logo(), fish, glow);
    // The fish itself breathes with its glow (2026-12-12 midday): a little larger at the glow's
    // brightest, about its middle (`glow::logo_scale`). (Since 2026-12-12
    // afternoon: drawn at fractions of a pixel from one copy made at its
    // largest, `Canvas::image_breathing`. It grew in whole layout units
    // before, about ten steps a breath, and each new size had the 1024-pixel
    // logo scaled again with GDI+'s best filter, about 11 ms, in a paint.)
    // (Anchored since 2026-12-12 evening: drawn as a still picture, its
    // square fixed by the layout alone, on whole pixels, the same size in the
    // same place at every paint; nothing of the glow reaches it. Only the
    // halo behind it and the lights around it breathe. It was drawn grown
    // about its middle by the glow, `Canvas::image_breathing`, now gone.)
    c.image(super::logo(), fish);

    // The name (the launcher's own, in its heading face), then the engine
    // and the version on one line, as a group in the middle.
    let name = [x, s.name, w, NAME_H];
    c.heading(NAME, name, 30, INK, LINE | DT_CENTER);
    // Two engines to choose from: the choice, with what it is of before it (2026-12-28). (The
    // version stands in the updater's pill under it.)
    if let Some(native_on) = v.native {
        let (label, both) = (t("launcher.engine.label"), [native::STANDARD, native::NAME]);
        let (label_w, both_w) = (c.text_width(label, 13, 600), ui.segmented_w(&both));
        let from = cx - (label_w + 12 + both_w) / 2;
        let top = s.tag + ENGINE_ABOVE;
        line(ui, label, [from, top - 1, label_w + 2, CHOICE_H], 13, 600, SUBTEXT, LINE);
        ui.segmented([from + label_w + 12, top, both_w, CHOICE_H], &both, usize::from(native_on), v.owned_enabled, |n| Hit::Page(ENGINE + n as u32));
        return;
    }
    let (tag_w, version_w) = (c.text_width(v.engine_tag, 13, 600), c.text_width(v.version, 13, 400));
    let from = cx - (tag_w + 22 + version_w) / 2;
    c.text(v.engine_tag, [from, s.tag, tag_w + 2, TAG_H], 13, 600, ROSE, LINE);
    c.text("\u{b7}", [from + tag_w, s.tag, 22, TAG_H], 13, 400, FAINT, LINE | DT_CENTER);
    c.text(v.version, [from + tag_w + 22, s.tag, version_w + 2, TAG_H], 13, 400, DIM, LINE);

}

/// The launcher's updater, centred on `cx` from `y`: a quiet pill with where the update
/// stands and its one button. The version running and Check for updates; checking; up to
/// date with Check again; a newer one with Install; downloading with its bar; ready with
/// Restart now; a failed check or install with Retry.
fn updater(ui: &mut Ui, cx: i32, y: i32, u: &Updater, said: Said) {
    let Said { icon, tint, text, button, text_w, button_w, w } = said;
    let icon_w = if icon.is_some() { UPDATE_ICON_W } else { 0 };
    let end = if button.as_ref().is_some_and(|(_, filled)| *filled) { 4 } else { 14 };
    let downloading = matches!(u, Updater::Downloading(..));
    let at = [cx - w / 2, y, w, UPDATE_H];
    ui.c.round_argb(at, UPDATE_H / 2, 0x0cffffff);
    ui.c.stroke_round_argb(at, UPDATE_H / 2, 1.0, 0x1cffffff);
    let mut x = at[0] + 14;
    let text_y = if downloading { y - 4 } else { y };
    if let Some(icon) = icon {
        ui.icon(icon, [x, text_y, 16, UPDATE_H], 12, tint);
        x += icon_w;
    }
    line(ui, &text, [x, text_y - 1, text_w + 2, UPDATE_H], 13, 600, if tint == DIM { SUBTEXT } else { INK }, LINE);
    if let Updater::Downloading(_, done, total) = u {
        let ratio = (*total > 0).then(|| (*done as f32 / *total as f32).clamp(0.0, 1.0));
        ui.progress([at[0] + 14, y + UPDATE_H - 11, w - 28, 4], ratio, false);
    }
    if let Some((b, _)) = button {
        ui.button([at[0] + w - end - button_w, y + 4, button_w, UPDATE_H - 8], &b, UPDATE);
    }
}

/// The room an icon at the updater's left takes.
const UPDATE_ICON_W: i32 = 24;

/// What [`updater`] says as it stands, and how wide it is for that (the
/// hero's column keeps clear of the cards by it, [`layout`]).
struct Said {
    icon: Option<Icon>,
    tint: u32,
    text: String,
    /// Its button, and whether that has a ground of its own.
    button: Option<(Button<'static>, bool)>,
    text_w: i32,
    button_w: i32,
    w: i32,
}

fn updater_says(ui: &Ui, u: &Updater) -> Said {
    use mudskipper_core::i18n::format as tf;
    let running = tf("launcher.home.update.running", &[&super::version()]);
    let (icon, tint, text, button): (Option<Icon>, u32, String, Option<(Button<'static>, bool)>) = match u {
        Updater::Off => (None, DIM, running, None),
        Updater::Idle => (Some(Icon::Sync), DIM, running, Some((Button::link(t("launcher.home.update.check")), false))),
        Updater::Checking => (Some(Icon::Sync), DIM, t("launcher.home.update.checking").to_owned(), None),
        Updater::UpToDate => (Some(Icon::Check), TEAL, format!("{running}  \u{b7}  {}", t("launcher.home.update.up_to_date")), Some((Button::link(t("launcher.home.update.again")), false))),
        Updater::Newer(v) => (Some(Icon::Down), ROSE, tf("launcher.home.update.newer", &[v]), Some((Button::primary(t("launcher.home.update.install")), true))),
        Updater::Downloading(v, done, total) => {
            let mb = |b: &u64| (b >> 20).to_string();
            (Some(Icon::Down), ROSE, tf("launcher.home.update.downloading", &[v, &mb(done), &mb(total)]), None)
        }
        Updater::Ready(v) => (Some(Icon::Check), TEAL, tf("launcher.home.update.ready", &[v]), Some((Button::primary(t("launcher.home.update.restart")), true))),
        Updater::CheckFailed => (Some(Icon::Warning), AMBER, t("launcher.home.update.failed").to_owned(), Some((Button::link(t("launcher.home.update.retry")), false))),
        Updater::InstallFailed => (Some(Icon::Warning), AMBER, t("launcher.home.update.install_failed").to_owned(), Some((Button::secondary(t("launcher.home.update.retry")), true))),
    };
    let text_w = ui.c.text_width(&text, 13, 600);
    let icon_w = if icon.is_some() { UPDATE_ICON_W } else { 0 };
    // (A button with a ground of its own stands 4 in from the pill's end; a
    // link as far in as the text.)
    let (button_w, end) = button.as_ref().map_or((0, 14), |(b, filled)| (ui.button_w(b), if *filled { 4 } else { 14 }));
    let downloading = matches!(u, Updater::Downloading(..));
    let w = (14 + icon_w + text_w + if button_w > 0 { 16 + button_w } else { 0 } + end).max(if downloading { 328 } else { 0 });
    Said { icon, tint, text, button, text_w, button_w, w }
}

/// How bright the fish's glow is in this paint (2026-12-12): after PLAY, while the game makes sound in
/// its first minutes (either engine, `super::super::music`), it follows the
/// music wherever the window can be seen; otherwise it breathes while the
/// launcher is in front. Anywhere else, or with Windows' animations off, it
/// stands still ([`super::glow::STILL`]), and where it would move but may not
/// the window looks again twice a second ([`super::glow_held`]).
fn fish_glow(ui: &mut Ui) -> f32 {
    use super::glow::{STILL, breath, brightness};
    let heard = super::super::music::heard().map(|h| (h.level, h.weight));
    // (Breathing wherever it can be seen unless a game runs, 2026-12-12.)
    let playing = super::PLAYING.load(std::sync::atomic::Ordering::Relaxed);
    if !super::glow_may_move(super::sight(), heard.is_some(), playing) {
        // (Looked at again twice a second: Windows does not always paint a
        // window brought back to the front. In the tests nothing is seen, so
        // the pictures stay still.)
        super::glow_held();
        return STILL;
    }
    // (About 60 frames a second whenever the launcher is in front since
    // 2026-12-12 afternoon; until then only for the opening tune with no game
    // running, else the slow tick, `Ui::glow_clock`.)
    match ui.glow_clock() {
        Some(now) => brightness(breath(now), heard),
        // (Not the music either: a level caught by one paint would stay.)
        None => STILL,
    }
}

/// Browse, the game's row's button.
fn browse_button() -> Button<'static> {
    Button::primary(t("launcher.home.game.browse")).icon(Icon::Folder)
}

/// The width the game's row's text has in a row `w` wide, beside Browse.
fn step_text_w(ui: &Ui, w: i32) -> i32 {
    (w - STEP_LEAD - 16 - ui.button_w(&browse_button()) - 16).max(120)
}

/// The game's row's height, `w` wide.
fn step_height(ui: &Ui, w: i32, chosen: bool) -> i32 {
    if chosen {
        return DONE_H;
    }
    let text_h = ui.c.text_height(t("launcher.home.game.text"), step_text_w(ui, w), 13, 400);
    (14 + 22 + 2 + text_h + 14).max(64)
}

/// The game's row in `at`, along the page's bottom. Until the game is
/// chosen: its number, "Choose your game", one sentence on what to pick,
/// and Browse, on the accent's tint (the one thing to do here). Once it is
/// chosen: done, quietly, with where the game is and a "Change".
fn step(ui: &mut Ui, at: Rect, v: &View) {
    let [x, y, w, h] = at;
    let Some(place) = &v.game else {
        ui.c.round_argb(at, RADIUS, with_alpha(ROSE, 0.09));
        ui.c.stroke_round_argb(at, RADIUS, 1.0, with_alpha(ROSE, 0.42));
        let number = [x + 16, y + 15, 28, 28];
        ui.c.gradient_h_argb(number, 8, with_alpha(ROSE_BRIGHT, 1.0), with_alpha(ORANGE, 1.0));
        ui.c.text("1", [number[0], number[1] - 1, number[2], number[3]], 14, 700, INK_DARK, LINE | DT_CENTER);
        let (text_x, text_w) = (x + STEP_LEAD, step_text_w(ui, w));
        line(ui, t("launcher.home.game.title"), [text_x, y + 14, text_w, 22], 15, 600, INK, LINE);
        ui.c.text(t("launcher.home.game.text"), [text_x, y + 38, text_w, h - 52], 13, 400, SUBTEXT, DT_WORDBREAK);
        let button = browse_button();
        let button_w = ui.button_w(&button);
        ui.button([x + w - 16 - button_w, y + (h - BUTTON_H) / 2, button_w, BUTTON_H], &button, BROWSE);
        return;
    };
    // Done: one small line in the middle (2026-12-28), as wide as what it says up to [`DONE_W`]:
    // a teal check, where the game is (a path is cut in its middle, its file name kept), and
    // "Change".
    let done = t("launcher.home.game.done");
    let done_w = ui.c.text_width(done, 12, 600);
    let change = Button::link(t("launcher.home.change"));
    let change_w = ui.button_w(&change);
    let (before, after) = (34 + done_w + 10, 12 + change_w + 14);
    let place_w = ui.c.width_in(Face::Mono, place, 11, 400) + 4;
    let all = (before + place_w + after).min(DONE_W).min(w);
    let x = x + (w - all) / 2;
    ui.c.round_argb([x, y, all, h], h / 2, 0x08ffffff);
    ui.c.stroke_round_argb([x, y, all, h], h / 2, 1.0, 0x14ffffff);
    ui.icon(Icon::Check, [x + 12, y, 16, h], 10, TEAL);
    line(ui, done, [x + 34, y - 1, done_w + 2, h], 12, 600, SUBTEXT, LINE);
    ui.c.mono(place, [x + before, y, (all - before - after).max(0), h], 11, DIM, DT_SINGLELINE | DT_VCENTER | DT_PATH_ELLIPSIS);
    ui.button([x + all - 14 - change_w, y, change_w, h], &change, BROWSE);
}

/// A click on one of this page's own regions: `id` is the number the page
/// gave when it drew it. The window paints again afterwards.
pub(super) fn click(window: HWND, id: u32, c: &Choices) {
    let _ = c;
    match id {
        BROWSE => super::browse(window),
        UPDATE => super::update_pressed(window),
        ACHIEVEMENTS => super::switch_page(window, super::Page::Achievements),
        EXTRA | EXTRA_LAST => {
            if super::BUSY.load(std::sync::atomic::Ordering::Acquire) {
                return;
            }
            let n = (id - EXTRA) as usize;
            super::with(|s| s.choices.owned[n] = !s.choices.owned[n]);
            super::saved(window);
        }
        // (The same setting as Settings > Game > Engine.)
        ENGINE | ENGINE_NATIVE if !super::BUSY.load(std::sync::atomic::Ordering::Acquire) => {
            super::with(|s| s.choices.native_engine = id == ENGINE_NATIVE);
            super::saved(window);
        }
        _ => {}
    }
}

/// The mouse wheel turned over this page: nothing here scrolls (the page is
/// one screen), so the kit is left to it.
pub(super) fn wheel(by: i32) -> bool {
    let _ = by;
    false
}

/// For the pictures (tests only): puts the page in its sample state `n`
/// before it is drawn, on this thread.
///
/// - 0, 1 and 2: as it is. (1 was CMAC chosen on an AMD card, 2 the engine
///   choice greyed: both went with CMAC for AMD on 2026-12-11; the window's
///   own pictures still ask for 1.)
/// - 3: the game not chosen yet.
///
/// (4, PC Checks with things to look at, went with the link to it,
/// 2026-12-11.)
#[cfg(test)]
pub(super) fn sample(n: u32) {
    SAMPLE.set(n);
}

/// The choices as the sample has them ([`sample`]).
#[cfg(test)]
fn sampled_choices(c: &Choices) -> Choices {
    let mut c = c.clone();
    if SAMPLE.get() == 3 {
        c.exe.clear();
    }
    c
}

#[cfg(test)]
mod tests {
    use std::ptr::null_mut;
    use std::sync::Once;

    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, ReleaseDC,
        SelectObject, SetBkMode, TRANSPARENT,
    };
    use windows_sys::Win32::Graphics::GdiPlus::{
        GdipCreateFromHDC, GdipDeleteGraphics, GdipSetInterpolationMode, GdipSetSmoothingMode, GdiplusStartup, GdiplusStartupInput,
        InterpolationModeHighQualityBicubic, SmoothingModeAntiAlias,
    };

    use super::super::super::choices::Maker;
    use super::super::kit::{Canvas, Hit, Motion, Tables, meet};
    use super::*;

    /// The window and the page's area in it, as the shell gives them: the
    /// window's own sizes since it grew to 1260 x 760 (2026-12-11; 1160 x
    /// 700 and the page at `[200, 52, 960, 568]` before).
    const WINDOW: (i32, i32) = (super::super::WIDTH, super::super::HEIGHT);
    const AREA: Rect = super::super::PLAY_PAGE;

    thread_local! {
        /// PLAY's place and what is under it, as the last [`picture`] had them.
        static PLACES: std::cell::Cell<[Rect; 2]> = const { std::cell::Cell::new([[0; 4]; 2]) };
    }

    /// What a picture is of: the page as the window draws it, or a view
    /// made by hand.
    enum Of<'a> {
        Choices(&'a Choices),
        View(&'a View),
    }

    /// The page alone, drawn off screen as the window draws it (every
    /// animation at rest) on the window's ground, with the mouse over the
    /// region `hot` if one is given. Written to the shots folder as
    /// `name`.bgra where one is asked for (`MUD_LAUNCHER_SHOTS`, as the
    /// window's own pictures; the window's size). Returns the regions it
    /// registered and the single lines that did not fit their place.
    fn picture(name: &str, hot: Option<u32>, area: Rect, of: Of) -> (Tables, Vec<String>) {
        static GDIPLUS: Once = Once::new();
        GDIPLUS.call_once(|| {
            let mut token = 0;
            let startup = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
            // SAFETY: GDI+ is started once for the test process.
            assert_eq!(unsafe { GdiplusStartup(&mut token, &startup, null_mut()) }, 0);
        });
        let (width, height) = WINDOW;
        let mut tables = hot.map_or_else(Tables::default, |id| Tables::with_hot(Hit::Page(id)));
        CUT.with_borrow_mut(Vec::clear);
        // SAFETY: a 32-bit picture of our own in memory, drawn through the
        // page's own `paint`, and everything made here released.
        unsafe {
            let screen = GetDC(null_mut());
            let dc = CreateCompatibleDC(screen);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = null_mut();
            let dib = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            assert!(!dib.is_null() && !bits.is_null());
            let old = SelectObject(dc, dib);
            SetBkMode(dc, TRANSPARENT as i32);
            let mut graphics = null_mut();
            assert_eq!(GdipCreateFromHDC(dc, &mut graphics), 0);
            GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
            GdipSetInterpolationMode(graphics, InterpolationModeHighQualityBicubic);
            {
                let canvas = Canvas::new(graphics, dc);
                tables.instant = true;
                let mut ui = Ui::new(&canvas, &mut tables, 5_000);
                // (On the window's own ground, which has no bars on this page.)
                super::super::shell::backdrop(&mut ui);
                ui.bound(area);
                let places = match of {
                    Of::Choices(c) => draw(&mut ui, area, c),
                    Of::View(v) => paint(&mut ui, area, v),
                };
                PLACES.set(places);
                ui.unbound();
                ui.finish();
            }
            GdipDeleteGraphics(graphics);
            GdiFlush();
            if let Some(dir) = std::env::var_os("MUD_LAUNCHER_SHOTS").map(std::path::PathBuf::from) {
                let _ = std::fs::create_dir_all(&dir);
                let raw = std::slice::from_raw_parts(bits as *const u8, (width * height * 4) as usize);
                let _ = std::fs::write(dir.join(format!("{name}.bgra")), raw);
            }
            SelectObject(dc, old);
            DeleteObject(dib);
            DeleteDC(dc);
            ReleaseDC(null_mut(), screen);
        }
        assert_eq!(tables.motion(), Motion::Still, "{name}: nothing moves once everything is at rest");
        (tables, CUT.with_borrow_mut(std::mem::take))
    }

    /// What the next run gets on a card of `maker`, as the window's own
    /// pictures have it.
    fn choices(maker: Maker) -> Choices {
        let here = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let c = Choices { exe: here, maker, fsr: 1, fsr4: true, framegen: true, cap: "16.667".into(), ..Choices::default() };
        if maker == Maker::NvidiaRtx { Choices { fsr: 2, dlss: true, cap: "8.333".into(), ..c } } else { c }
    }

    /// The page's view on a card of `maker`; the game chosen where `game`.
    fn view(maker: Maker, game: bool) -> View {
        let mut v = View::of(&choices(maker));
        v.game = game.then(|| r"D:\Games\Console library\The title\Programs\game.exe".to_owned());
        v
    }

    /// Whether the picture's regions hold one of the page's number `id`.
    fn has(tables: &Tables, id: u32) -> bool {
        tables.regions().iter().any(|r| r.hit == Hit::Page(id))
    }

    /// What every picture of the page must keep: its clickable places lie
    /// inside its area and none over another, Browse (or Change) is always
    /// there, Browse below everything else (the game's row is the
    /// page's bottom, 2026-12-11), and no single line of text is cut.
    fn check(name: &str, area: Rect, v: &View, tables: &Tables, cut: &[String]) {
        let regions = tables.regions();
        for (n, r) in regions.iter().enumerate() {
            assert_eq!(meet(r.at, area), Some(r.at), "{name}: {r:?} lies outside the page");
            for other in &regions[n + 1..] {
                assert_eq!(meet(r.at, other.at), None, "{name}: {r:?} and {other:?} overlap");
            }
        }
        assert!(has(tables, BROWSE), "{name}");
        // (The extras' switches, 2026-12-21: there in every state but while something runs.)
        assert!((0..2).all(|n| has(tables, EXTRA + n) == v.owned_enabled), "{name}: the extras");
        // The achievements' card opens their page, at the page's right end.
        let card = regions.iter().find(|r| r.hit == Hit::Page(ACHIEVEMENTS)).map(|r| r.at).expect("the achievements");
        assert_eq!((card[0] + card[2], card[2]), (area[0] + area[2] - PAGE_PAD, CARDS_W), "{name}: at the right end");
        // The game's row stands under everything left of the cards.
        let browse = regions.iter().find(|r| r.hit == Hit::Page(BROWSE)).map(|r| r.at[1]).unwrap_or_default();
        for r in regions.iter().filter(|r| r.hit != Hit::Page(BROWSE) && r.at[0] < card[0]) {
            assert!(r.at[1] + r.at[3] <= browse && r.at[0] + r.at[2] <= card[0], "{name}: {r:?} stands below the game's row or in the cards");
        }
        // PLAY's place and what is under it (2026-12-30) lie in the page, over the game's row,
        // and clear of everything that can be clicked.
        let [play, state] = PLACES.get();
        assert_eq!((play[2], play[3], state[3]), (PLAY_W, PLAY_H, STATE_H), "{name}");
        assert!(play[1] + play[3] < state[1] && state[1] + state[3] <= browse, "{name}: {play:?} {state:?}");
        for place in [play, state] {
            assert_eq!(meet(place, area), Some(place), "{name}: {place:?} lies outside the page");
            for r in regions {
                assert_eq!(meet(place, r.at), None, "{name}: {r:?} lies over {place:?}");
            }
        }
        // The other engine can be chosen where there are two, but not while something runs.
        assert_eq!(has(tables, ENGINE) || has(tables, ENGINE_NATIVE), v.native.is_some() && v.owned_enabled, "{name}: the engine");
        assert!(cut.is_empty(), "{name}: text cut: {cut:?}");
    }

    /// Every state the page has, on every kind of card: named, and as a
    /// view. (Since 2026-12-11 the line of state is not the page's: the
    /// states are the game chosen or not. An AMD card's CMAC and its greyed
    /// engine choice went with CMAC for AMD the same day.)
    fn states() -> Vec<(String, View)> {
        let mut all = Vec::new();
        for (card, maker) in [("nv", Maker::NvidiaRtx), ("amd", Maker::Amd), ("other", Maker::Other)] {
            all.push((format!("{card}-ready"), view(maker, true)));
            all.push((format!("{card}-choose"), view(maker, false)));
            // The last session beside the game (2026-12-18).
            let session = super::super::session::Session { began: "2026-12-18 21:14".into(), seconds: 4_380, average: 53.6, shown: Some(107.2), low: Some(40.0) };
            // And every line it can say under its figures (2026-12-22).
            let recap = vec![
                mudskipper_core::i18n::format("launcher.home.session.hitches", &[&147]),
                t("launcher.home.session.limit_card").to_owned(),
                t("launcher.home.session.ended_badly").to_owned(),
            ];
            all.push((format!("{card}-recap"), View { session: Some(session.clone()), recap, ..view(maker, true) }));
            all.push((format!("{card}-session"), View { session: Some(session), ..view(maker, true) }));
        }
        // The native engine chosen (2026-12-28).
        all.push(("engine-native".into(), View { native: Some(true), ..view(Maker::NvidiaRtx, true) }));
        // The extras on, and while something runs (2026-12-21).
        all.push(("extras-on".into(), View { owned: [true, true], ..view(Maker::NvidiaRtx, true) }));
        all.push(("extras-running".into(), View { owned: [true, false], owned_enabled: false, ..view(Maker::NvidiaRtx, true) }));
        // The achievements' card in each of its states (2026-12-22): nothing
        // recorded, not looked yet, one, and the widest count the engine's
        // store can hold. (The cards above show a usual count,
        // `View::sampled`.)
        let sums = |complete, score| mudskipper_menu::achievements::Totals { complete, total: 54, started: 0, score, score_total: 1000 };
        let (wide, one) = (sums(54, 1000), sums(1, 10));
        for (name, achievements) in [("none", Shown::Nothing), ("not-yet", Shown::NotYet), ("one", Shown::Counts(one)), ("widest", Shown::Counts(wide))] {
            all.push((format!("achievements-{name}"), View { achievements, ..view(Maker::NvidiaRtx, true) }));
        }
        // The updater in each of its states (2026-12-18).
        for (name, update) in [
            ("idle", Updater::Idle),
            ("checking", Updater::Checking),
            ("up-to-date", Updater::UpToDate),
            ("newer", Updater::Newer("2.0.0".into())),
            ("downloading", Updater::Downloading("2.0.0".into(), 31 << 20, 74 << 20)),
            ("ready", Updater::Ready("2.0.0".into())),
            ("check-failed", Updater::CheckFailed),
            ("install-failed", Updater::InstallFailed),
            ("off", Updater::Off),
        ] {
            all.push((format!("update-{name}"), View { update, ..view(Maker::NvidiaRtx, true) }));
        }
        all
    }

    /// The big line of state and the sentence under it are gone, texts and
    /// all (2026-12-11); the quiet line under PLAY is the shell's.
    #[test]
    fn the_line_of_state_is_gone_and_play_keeps_its_own() {
        use mudskipper_core::i18n;
        for key in ["launcher.home.sub.ready", "launcher.home.sub.choose", "launcher.home.sub.look", "launcher.home.sub.problem", "launcher.home.sub.checking", "launcher.home.checks.one", "launcher.home.checks.many"] {
            assert!(i18n::english(key).is_none(), "{key} is still in the catalog");
        }
        assert_eq!(i18n::english("launcher.ready.all"), Some("Ready to play"), "the line under PLAY");
        let source = include_str!("page_home.rs");
        let (code, _) = source.split_once("mod tests {").unwrap_or((source, ""));
        assert!(!code.contains("headline_now") && !code.contains("\"launcher.ready."), "Home draws no line of state");
    }

    /// The cards stand in the bottom right corner, one under the other, all of
    /// one width and each as high as what it says, on one line with the game's
    /// row (2026-12-30). The hero's column fits above that, in the middle of the
    /// window as long as it is clear of the cards and the left buttons; the logo
    /// is as large as the rest allows.
    #[test]
    fn the_cards_are_one_width_and_the_column_stands_in_the_windows_middle() {
        let wants = Wants { row_h: DONE_H, update_w: 300, tag_h: ENGINE_H, session_h: Some(130) };
        for (row_h, update_w, session_h) in [(DONE_H, 300, Some(130)), (64, 300, None), (110, 600, None), (DONE_H, 420, Some(300)), (64, 900, Some(90))] {
            let l = layout(AREA, Wants { row_h, update_w, session_h, ..wants });
            let [row_x, row_y, row_w, h] = l.row;
            assert_eq!((row_y + h, h), (AREA[1] + AREA[3] - FOOT_PAD, row_h), "{l:?}: at the page's bottom");
            let heights: Vec<i32> = l.cards.iter().map(|c| c[3]).collect();
            assert_eq!(heights, [EXTRAS_H, ACHIEVEMENTS_H].into_iter().chain(session_h).collect::<Vec<_>>());
            for card in &l.cards {
                assert_eq!((card[0], card[2]), (AREA[0] + AREA[2] - PAGE_PAD - CARDS_W, CARDS_W), "{l:?}");
            }
            assert!(l.cards.windows(2).all(|c| c[0][1] + c[0][3] + CARDS_GAP == c[1][1]), "{l:?}: the same gaps");
            let (first, last) = (l.cards[0], l.cards[l.cards.len() - 1]);
            assert_eq!(last[1] + last[3], row_y + h, "{l:?}: on one line with the row");
            assert!(first[1] - AREA[1] >= CARDS_EDGE, "{l:?}: room over them");
            assert!(l.stack.end + ROW_ABOVE <= row_y && l.stack.top >= AREA[1] + 4, "{l:?}: the column above the row");
            assert_eq!(row_x + row_w / 2, l.cx, "{l:?}: the row under the column");
            assert!(row_x > AREA[0] && row_x + row_w + COLUMN_GAP <= first[0] && l.column_w <= row_w, "{l:?}: clear of the buttons and the cards");
            if update_w <= 600 {
                assert_eq!(l.cx, WINDOW.0 / 2, "{l:?}: in the window's middle");
            }
        }
        // A session with more to say than there is room for keeps the cards in the window.
        let full = layout(AREA, Wants { session_h: Some(2_000), ..wants });
        assert_eq!(full.cards[0][1], AREA[1] + CARDS_EDGE);
        // In a narrower window it moves to the left, no further than it must.
        let narrow = [AREA[0], AREA[1], 920, AREA[3]];
        let (cx, w) = middle(narrow, 300);
        assert_eq!((cx + STATE_W / 2, w), (narrow[0] + narrow[2] - PAGE_PAD - CARDS_W - COLUMN_GAP, STATE_W));
        assert!(cx < (narrow[0] + narrow[2]) / 2);
        // Little in the column: the logo at its largest, a third of the room
        // that is left over the column and two under it.
        let roomy = layout(AREA, wants);
        assert_eq!(roomy.stack.side, LOGO_MOST);
        let room = roomy.row[1] - ROW_ABOVE - AREA[1];
        assert!((2 * (roomy.stack.top - AREA[1]) - (AREA[1] + room - roomy.stack.end)).abs() <= 2, "a little over the middle, up and down");
        // The lines follow each other, none over another.
        for (s, tag_h) in [(roomy.stack, ENGINE_H), (layout(AREA, Wants { row_h: 80, tag_h: TAG_H, ..wants }).stack, TAG_H), (stack(0, 400, TAG_H), TAG_H)] {
            assert!(s.top + s.seen <= s.name && s.name < s.tag && s.tag + tag_h <= s.update, "{s:?}");
            assert!(s.update + UPDATE_H < s.play && s.play + PLAY_H < s.state && s.state + STATE_H <= s.end, "{s:?}");
            assert_eq!(s.seen, (s.side as f32 * (LOGO_TO - LOGO_FROM)).round() as i32);
        }
        // On a low page the fish gives way before anything else does.
        let low = stack(0, 440, ENGINE_H);
        assert!(low.side < LOGO_MOST && low.end <= 440 && low.play - low.update == roomy.stack.play - roomy.stack.update, "{low:?}");
        assert_eq!(stack(0, 100, TAG_H).side, LOGO_LEAST, "never smaller than its least");
    }

    /// The engine is chosen on Home where there are two (2026-12-28), and only there.
    #[test]
    fn the_engine_is_chosen_where_there_are_two() {
        for (maker, native) in [(Maker::NvidiaRtx, Some(true)), (Maker::Amd, None), (Maker::Other, None)] {
            assert_eq!(view(maker, true).native, native, "{maker:?}");
        }
        let c = Choices { native_engine: false, ..choices(Maker::NvidiaRtx) };
        assert_eq!(View::of(&c).native, Some(false));
        // The one that is chosen is no button; the other is.
        for (on, other) in [(false, ENGINE_NATIVE), (true, ENGINE)] {
            let (tables, _) = picture("home-engine", None, AREA, Of::View(&View { native: Some(on), ..view(Maker::NvidiaRtx, true) }));
            assert_eq!([ENGINE, ENGINE_NATIVE].map(|id| has(&tables, id)), [ENGINE, ENGINE_NATIVE].map(|id| id == other));
        }
    }

    /// One engine since 2026-12-22, one count: the achievements' card has one on every card.
    #[test]
    fn the_achievements_are_counted_on_every_card() {
        for maker in [Maker::NvidiaRtx, Maker::Amd, Maker::Other] {
            assert!(matches!(view(maker, true).achievements, Shown::Counts(_)), "{maker:?}");
        }
    }

    /// Every state on every card, drawn: the pictures `home-...` (with
    /// `MUD_LAUNCHER_SHOTS`), and what each must keep.
    #[test]
    fn home_draws_every_state_on_every_card() {
        for (name, v) in states() {
            let (tables, cut) = picture(&format!("home-{name}"), None, AREA, Of::View(&v));
            check(&name, AREA, &v, &tables, &cut);
        }
        // A smaller area than the window gives: everything still inside it.
        let small = [40, 30, 860, 520];
        let v = view(Maker::Amd, false);
        let (tables, cut) = picture("home-small-area", None, small, Of::View(&v));
        check("small", small, &v, &tables, &cut);
        // The mouse over Browse.
        picture("home-hover-browse", Some(BROWSE), AREA, Of::View(&v));
    }

    /// What the last session's card says under its figures (2026-12-22): the
    /// card grows by its lines, and the others move up as they are
    /// (2026-12-30); the rest of the page stays where it is.
    #[test]
    fn the_last_card_grows_by_what_the_session_says() {
        let places = |name: &str, v: &View| {
            let (tables, cut) = picture(name, None, AREA, Of::View(v));
            check(name, AREA, v, &tables, &cut);
            let at = |id: u32| tables.regions().iter().find(|r| r.hit == Hit::Page(id)).map(|r| r.at).expect("there");
            (at(ACHIEVEMENTS), at(BROWSE), PLACES.get())
        };
        let (_, said) = states().into_iter().find(|(name, _)| name == "nv-recap").expect("the state");
        assert_eq!(said.recap.len(), 3, "every line it has");
        let quiet = View { recap: Vec::new(), ..view(Maker::NvidiaRtx, true) };
        let (short, tall) = (places("home-recap-none", &quiet), places("home-recap-all", &said));
        assert!(tall.0[3] == short.0[3] && tall.0[1] < short.0[1], "{short:?} {tall:?}");
        assert_eq!((short.1, short.2), (tall.1, tall.2), "the rest where it was");
    }

    /// The page as the window draws it, through `draw` and the samples the
    /// window's own pictures use.
    #[test]
    fn the_samples_show_what_they_say() {
        let amd = choices(Maker::Amd);
        let only_ours = |tables: &Tables| tables.regions().iter().all(|r| matches!(r.hit, Hit::Page(BROWSE | UPDATE | EXTRA | EXTRA_LAST | ACHIEVEMENTS | ENGINE | ENGINE_NATIVE)));
        for n in 0..=3 {
            sample(n);
            let (tables, _) = picture(&format!("home-sample-{n}"), None, AREA, Of::Choices(&amd));
            assert!(has(&tables, BROWSE) && only_ours(&tables), "sample {n}");
        }
        let (tables, _) = picture("home-sample-3-nv", None, AREA, Of::Choices(&choices(Maker::NvidiaRtx)));
        assert!(has(&tables, BROWSE) && only_ours(&tables));
        sample(0);
    }

    /// Every state on every card in every language: nothing clickable
    /// outside the page or over another, and no single line cut. The
    /// pictures are `home-<language>-...` (with `MUD_LAUNCHER_SHOTS`).
    ///
    /// Not run with the others: the display language is one for the whole
    /// test process, and the other tests read English. Run it alone:
    /// `cargo test -p mudskipper home_in_every_language -- --ignored`.
    #[test]
    #[ignore = "changes the display language of the whole test process: run it alone"]
    fn home_in_every_language() {
        use mudskipper_core::i18n;
        let tags: Vec<&str> = i18n::languages().map(|(tag, _)| tag).collect();
        assert_eq!(tags.len(), 9);
        for tag in tags {
            i18n::set_language(tag);
            for (name, v) in states() {
                let name = format!("{tag}-{name}");
                let (tables, cut) = picture(&format!("home-{name}"), None, AREA, Of::View(&v));
                check(&name, AREA, &v, &tables, &cut);
            }
        }
        i18n::set_language("en");
    }
}
