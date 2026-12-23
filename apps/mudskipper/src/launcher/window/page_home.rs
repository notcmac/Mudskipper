//! The Home page (2026-12-10, the launcher rework; the user: Home "should be
//! cleaned up and maybe reworked, keeping a similar style possible but made
//! sleeker cooler"). Calm and clear, one screen, nothing to scroll:
//!
//! - **the hero**, in the middle where the logo always stood: the logo over
//!   a soft glow, the name, and the engine the next run plays with the
//!   version;
//! - (the engine choice an AMD card had under the hero, Mudskipper or CMAC,
//!   went with CMAC for AMD on 2026-12-11, the user: "for amd, remove cmac+,
//!   all engine details everything, keep mudskipper and all engine details";
//!   the hero still names the engine the next run plays);
//! - (**"Next run"**, what the next run gets with a quiet "Change" that
//!   opens Settings, stood on the right until 2026-12-11; it is in the
//!   window's left panel under "Your PC" since, the user: "the next run
//!   detils go under your pc details on left side - keep the logo and info
//!   centred": the hero has the page's whole width, in its middle);
//! - **the game's row** along the bottom of the page, under all of it:
//!   "Choose your game" (numbered, one sentence on what to pick, Browse)
//!   until the game is chosen, then a quiet "Game chosen" line with where it
//!   is and a "Change";
//! - **the extras**, right above that row (2026-12-21, the owner: "make it
//!   easily visible ... like the home screen"): a switch each for the Ultimate
//!   Edition and the Vice City Pack, off until the player says they own it;
//! - **the picture**, above the extras (2026-12-23, the owner: "have like an easy option or easy
//!   way to turn on like really nice reflections and quality"): three presets of the profile
//!   bar as one choice, which of them suits the card, and a step to another one offered by how
//!   fast the last play ran ([`Look`]);
//! - **the achievements**, at the extras' right end, above the last session
//!   and PLAY (2026-12-22, `super::achievements`): how many the NVIDIA engine
//!   has recorded as complete, their score and share; a click opens their
//!   page (`page_achievements`).
//!
//! Reworked 2026-12-11 (the user: "put the game chosen to bottom; remove
//! everything is in place ready to play thing, too messy"): the big line of
//! state in the middle ("Ready to play" in its colour, with its dot) and the
//! sentence under it ("Everything is in place. Press PLAY to start.", or the
//! link to PC Checks) are gone in every state; the bottom bar's line and
//! checks say it. The game's row moved from under the hero to the bottom.
//!
//! "Your PC" stands in the window's left panel and the readiness checks in
//! its bottom bar, so Home repeats neither.
//!
//! The page keeps no state of its own. `draw` runs while the window's state
//! is locked: it reads only what `window.rs` lists under "For the pages" as
//! safe in `draw`; `click` calls the ones that take the window.

use mudskipper_core::i18n::text as t;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{DRAW_TEXT_FORMAT, DT_CENTER, DT_PATH_ELLIPSIS, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK};

use super::achievements::Shown;
use super::super::choices::Choices;
use super::kit::{AMBER, BUTTON_H, Button, CHOICE_H, DIM, FAINT, INK, INK_DARK, Icon, LINE, ORANGE, PAGE_PAD, RADIUS, ROSE, ROSE_BRIGHT, Rect, SUBTEXT, SWITCH_H, SWITCH_W, TEAL, Ui, mix, with_alpha};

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
/// The picture's three choices (2026-12-23): this and the next two, in
/// `profiles::LOOKS`' order.
const LOOK: u32 = 7;
const LOOK_LAST: u32 = LOOK + 2;
// (2, "Change" on the "Next run" card, went with the card to the left panel
// on 2026-12-11 (the shell's `Own::NextRun`); 3, the link to PC Checks under
// the line of state, went with that line, 2026-12-11; 10 and 11, the engine
// choice's halves, with CMAC for AMD the same day.)

// (`NEXT_W`, `GAP`, `NEXT_HEAD` and `ROW_STEP`, the "Next run" card's
// sizes, went with it to the left panel, 2026-12-11.)
/// The least room kept above and below the hero's column.
const EDGE: i32 = 16;
/// The logo is drawn in a square of this side at most and at least: as
/// large as the room left by what stands under it allows.
const LOGO_MOST: i32 = 300;
const LOGO_LEAST: i32 = 150;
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
/// The opening theme's credit under the engine and version (2026-12-12 late
/// evening, the user: "the credits to m3dw1g didnt go in like i asked", after
/// "in launcher add a credit to m3dw1g for opening theme for both amd and
/// nvidia": it stood on the Info page alone, three cards down): the room above
/// it and its line. Its room is kept whether it shows or not, so the hero
/// never moves when the theme is turned on or off.
const CREDIT_ABOVE: i32 = 6;
const CREDIT_H: i32 = 18;
/// The launcher's updater under the credit (2026-12-18, the launcher revamp,
/// from vodka's updater card): the room above it and its height.
const UPDATE_ABOVE: i32 = 14;
const UPDATE_H: i32 = 36;
/// The engine's version on the NVIDIA engine's tag (2026-12-18, the owner:
/// "NVIDIA engine · 2.1", without the trial's mode; 2.0 since 2026-12-18,
/// the owner: "let's go 2.0"). The release's own since 2026-12-21 (the owner: it said 2.1 on
/// 2.1.3).
const NV_VERSION: &str = env!("CARGO_PKG_VERSION");
/// The game's row: what stands left of its text (the card's edge, the
/// number, a gap), and its height once the game is chosen.
const STEP_LEAD: i32 = 16 + 28 + 14;
const DONE_H: i32 = 48;
/// The game's row along the page's bottom (2026-12-11): the room kept
/// between it and what stands above it, and under it (above the bottom bar).
const ROW_ABOVE: i32 = 20;
const ROW_BELOW: i32 = 24;
/// The extras' card above the game's row (2026-12-21): its height and the room
/// between the two.
const EXTRAS_H: i32 = 56;
const EXTRAS_GAP: i32 = 12;
/// The picture's card above the extras (2026-12-23), with the same room between.
const LOOK_H: i32 = 56;
/// The achievements' card at the extras' right end (2026-12-22): its width.
/// (Its longest line is Polish's title with "recorded on this PC", 239 of
/// the 250 its text has; the extras' card needs 592 at the most, French's,
/// of the 620 this leaves it at the window's own size. Measured in all nine
/// languages; `home_in_every_language` keeps both.)
const ACHIEVEMENTS_W: i32 = 316;

/// Everything the page shows, gathered once per paint ([`View::of`]; the
/// tests make it by hand for every state). (The line of state, its colour
/// and PC Checks' count went with the line, 2026-12-11; the "Next run"
/// rows with their card to the left panel, the same day.)
struct View {
    /// The engine the next run plays, and the launcher's version.
    engine_tag: &'static str,
    version: &'static str,
    /// Where the chosen game is; `None` until it is chosen.
    game: Option<String>,
    /// Whether the opening theme is on (Settings > Game & tools > Sound):
    /// its maker is credited under the hero while it is (2026-12-12 late
    /// evening, [`CREDIT_H`]).
    theme: bool,
    /// The launcher's updater, as it stands (2026-12-18).
    update: Updater,
    /// The last session, beside the game's row (2026-12-18, `super::session`).
    session: Option<super::session::Session>,
    /// What that card says under its figures: how the session went and what
    /// held it back, a line each (2026-12-22, `super::session::recap`).
    recap: Vec<String>,
    /// The extras the player says they own, and whether the switches can be
    /// used now (not while something runs: a change is not kept then).
    owned: [bool; 2],
    owned_enabled: bool,
    /// What the achievements' card says (2026-12-22, `super::achievements`).
    achievements: Shown,
    /// The picture's card (2026-12-23).
    look: Look,
}

/// The picture's card (2026-12-23): one plain choice in place of the many settings behind it.
/// Its three are presets of the profile bar (`profiles::LOOKS`), so Settings shows the same one
/// in use, and Undo there takes a click here back.
#[derive(Clone, Debug, PartialEq)]
struct Look {
    /// The one in use; `None` with another profile.
    chosen: Option<usize>,
    /// The one for this PC's card, where the card is known.
    suits: Option<usize>,
    /// What the one in use is, or what the last play says of it.
    text: String,
    /// The last play says it: another one is offered.
    offered: bool,
}

impl Look {
    /// The three, by the names shown.
    fn names() -> [&'static str; 3] {
        [t("launcher.settings.tab.performance"), t("menu.choice.balanced"), t("launcher.home.look.best")]
    }

    /// For the choices `c`, as things are now. Safe in `draw`.
    fn of(c: &Choices) -> Look {
        use super::super::recommend;
        let (chosen, name, changed) = super::profiles::look_in_use(c);
        let reflections = super::super::cmac::chosen(c) && recommend::ray_reconstruction_suits();
        let suits = recommend::profile_now().and_then(super::profiles::look_named);
        Look::told(chosen, &name, changed, reflections, suits, super::session::played())
    }

    /// `chosen` in use, of the profile `name`, its settings `changed` since or not; whether the
    /// better two have Ray Reconstruction's `reflections` here; the one that `suits` the card;
    /// and the last play.
    fn told(chosen: Option<usize>, name: &str, changed: bool, reflections: bool, suits: Option<usize>, played: Option<super::session::Played>) -> Look {
        use mudskipper_core::i18n::format as tf;
        let names = Look::names();
        let offer = chosen.filter(|_| !changed).and_then(|now| played.and_then(|p| p.offer(now).map(|to| (now, to, p.average))));
        let text = match (chosen, offer) {
            (_, Some((now, to, fps))) => {
                let key = if to < now { "launcher.home.look.lower" } else { "launcher.home.look.higher" };
                tf(key, &[&format!("{fps:.0}"), &names[to]])
            }
            (None, _) => tf("launcher.home.look.own", &[&name]),
            (Some(now), _) if changed => tf("launcher.setup.picture.kept_changed", &[&names[now]]),
            (Some(0), _) => t("launcher.setup.preset.performance").to_owned(),
            (Some(1), _) => t(if reflections { "launcher.home.look.balanced_text" } else { "launcher.setup.preset.balanced" }).to_owned(),
            (Some(_), _) => t(if reflections { "launcher.home.look.best_text" } else { "launcher.setup.preset.cmac" }).to_owned(),
        };
        Look { chosen, suits, text, offered: offer.is_some() }
    }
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
            // ("NVIDIA engine · 1.6" since 2026-12-18, the owner: no trial mode
            // or frame cap in it; Mudskipper's own engine keeps its version.)
            version: if super::super::cmac::chosen(c) { NV_VERSION } else { super::version() },
            game: super::game_chosen(c).then(|| c.exe.clone()),
            theme: c.theme_tune,
            update: Updater::now(),
            session: super::session::last(),
            recap: super::session::recap::lines(),
            owned: c.owned,
            owned_enabled: !super::BUSY.load(std::sync::atomic::Ordering::Acquire),
            achievements: super::achievements::shown(c),
            look: Look::of(c),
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
    /// The opening theme's credit's top (2026-12-12 late evening).
    credit: i32,
    /// The updater's top (2026-12-18).
    update: i32,
    /// Where the column ends.
    end: i32,
}

/// Lays the hero's column out in an area from `top`, `room` high: the logo
/// as large as the rest allows (between [`LOGO_LEAST`] and [`LOGO_MOST`]),
/// and the whole column in the middle, up and down. (The line of state and
/// the game's row no longer stand in the column, 2026-12-11; nor the engine
/// choice, with CMAC for AMD, the same day.)
fn stack(top: i32, room: i32) -> Stack {
    // (The opening theme's credit under the tag since 2026-12-12 late evening.)
    let words = NAME_ABOVE + NAME_H + TAG_H + CREDIT_ABOVE + CREDIT_H + UPDATE_ABOVE + UPDATE_H;
    let band = LOGO_TO - LOGO_FROM;
    let side = (((room - 2 * EDGE - words) as f32 / band) as i32).clamp(LOGO_LEAST, LOGO_MOST);
    let seen = (side as f32 * band).round() as i32;
    let all = seen + words;
    let from = top + ((room - all) / 2).max(4);
    let name = from + seen + NAME_ABOVE;
    let tag = name + NAME_H;
    let credit = tag + TAG_H + CREDIT_ABOVE;
    let update = credit + CREDIT_H + UPDATE_ABOVE;
    Stack { side, seen, top: from, name, tag, credit, update, end: from + all }
}

/// Where everything on the page stands (2026-12-11): the hero's column in
/// the middle of the room above the game's row, which runs along the page's
/// bottom the whole width. (Since the same day the column has the page's
/// whole width, centred: "Next run" beside it went to the left panel.)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Layout {
    /// The column's left and width.
    x: i32,
    column_w: i32,
    stack: Stack,
    /// The picture's card, right above the extras'.
    look: Rect,
    /// The extras' card, right above the game's row.
    extras: Rect,
    /// The game's row.
    row: Rect,
}

/// The page's layout in `area` (layout units) for a game's row `row_h`
/// high.
fn layout(area: Rect, row_h: i32) -> Layout {
    let [ax, ay, aw, ah] = area;
    let (x, w) = (ax + PAGE_PAD, aw - 2 * PAGE_PAD);
    let row = [x, ay + ah - ROW_BELOW - row_h, w, row_h];
    let extras = [x, row[1] - EXTRAS_GAP - EXTRAS_H, w, EXTRAS_H];
    let look = [x, extras[1] - EXTRAS_GAP - LOOK_H, w, LOOK_H];
    let room = look[1] - ROW_ABOVE - ay;
    Layout { x, column_w: w, stack: stack(ay, room), look, extras, row }
}

#[cfg(test)]
thread_local! {
    /// The pictures' sample ([`sample`]), per thread: tests run side by side.
    static SAMPLE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// Single lines that did not fit their place in this thread's paints
    /// ([`line`]): a test in every language keeps it empty.
    static CUT: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Where this thread's last paint drew the achievements' card, if it did.
    static ACHIEVEMENTS_AT: std::cell::Cell<Option<Rect>> = const { std::cell::Cell::new(None) };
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
/// panel, under the top bar and above the bottom bar) for the choices `c`.
/// Called at every paint.
pub(super) fn draw(ui: &mut Ui, area: Rect, c: &Choices) {
    #[cfg(test)]
    let c = &sampled_choices(c);
    let view = View::of(c);
    paint(ui, area, &view);
}

/// The page for `v` in `area`: the hero's column in the middle of the room
/// above the game's row along the bottom. ("Next run" on the right went to
/// the left panel, 2026-12-11.)
fn paint(ui: &mut Ui, area: Rect, v: &View) {
    let w = area[2] - 2 * PAGE_PAD;
    // (Beside the last session's card, two lines high, 2026-12-18.)
    let with_session = v.game.is_some() && v.session.is_some();
    // (Taller by what it says under its figures, 2026-12-22.)
    let row_h = if with_session { SESSION_H + recap_height(ui, session_room(w), &v.recap) } else { step_height(ui, w, v.game.is_some()) };
    let l = layout(area, row_h);

    hero(ui, l.x, l.column_w, &l.stack, v);
    updater(ui, l.x + l.column_w / 2, l.stack.update, &v.update);
    look(ui, l.look, v);
    // (The achievements' card at their right end, 2026-12-22.)
    let (owned, card) = beside_extras(l.extras, extras_least(ui));
    extras(ui, owned, v);
    #[cfg(test)]
    ACHIEVEMENTS_AT.set(card);
    if let Some(card) = card {
        achievements(ui, card, v.achievements);
    }
    match (&v.session, with_session) {
        (Some(session), true) => {
            let [x, y, w, h] = l.row;
            let session_w = (w * 9 / 20).min(SESSION_W);
            step(ui, [x, y, w - session_w - 12, h], v);
            last_session(ui, [x + w - session_w, y, session_w, h], session, &v.recap);
        }
        _ => step(ui, l.row, v),
    }
}

/// The picture's card in `at` (2026-12-23, [`Look`]): what it is for, the choice that suits the
/// card beside it, and under them what the one in use is or what the last play says of it; the
/// three choices on the right. A click takes the preset, as the profile bar's in Settings does.
fn look(ui: &mut Ui, at: Rect, v: &View) {
    let [x, y, w, h] = at;
    let offered = v.look.offered;
    ui.c.round_argb(at, RADIUS, if offered { with_alpha(ROSE, 0.09) } else { 0x08ffffff });
    ui.c.stroke_round_argb(at, RADIUS, 1.0, if offered { with_alpha(ROSE, 0.42) } else { 0x14ffffff });
    ui.icon(Icon::Screen, [x + 16, y, 22, h], 14, ROSE);
    let names = Look::names();
    let choices_w = ui.segmented_w(&names).max(330);
    let choices = [x + w - 12 - choices_w, y + (h - CHOICE_H) / 2, choices_w, CHOICE_H];
    ui.segmented(choices, &names, v.look.chosen.unwrap_or(names.len()), v.owned_enabled, |n| super::kit::Hit::Page(LOOK + n as u32));
    let (left, room) = (x + 50, choices[0] - 16 - x - 50);
    let title = t("launcher.setup.picture.title");
    let title_w = ui.c.text_width(title, 13, 600);
    line(ui, title, [left, y + 8, title_w + 2, 20], 13, 600, INK, LINE);
    if let Some(suits) = v.look.suits {
        let beside = mudskipper_core::i18n::format("launcher.home.look.for_card", &[&names[suits]]);
        line(ui, &beside, [left + title_w + 10, y + 9, room - title_w - 10, 20], 12, 400, FAINT, LINE);
    }
    line(ui, &v.look.text, [left, y + 28, room, 20], 12, 400, if offered { INK } else { DIM }, LINE);
}

/// The game's paid extras in `at` (2026-12-21): what the card is for on the
/// left, then each one's name and its switch on the right.
fn extras(ui: &mut Ui, at: Rect, v: &View) {
    let [x, y, w, h] = at;
    ui.c.round_argb(at, RADIUS, 0x08ffffff);
    ui.c.stroke_round_argb(at, RADIUS, 1.0, 0x14ffffff);
    ui.icon(Icon::Add, [x + 16, y, 22, h], 14, ROSE);
    let names = [t("launcher.home.owned.ultimate"), t("launcher.home.owned.vice_city")];
    let mut right = x + w - 18;
    for (n, name) in names.into_iter().enumerate().rev() {
        right -= SWITCH_W;
        ui.switch([right, y + (h - SWITCH_H) / 2, SWITCH_W, SWITCH_H], v.owned[n], v.owned_enabled, super::kit::Hit::Page(EXTRA + n as u32));
        let name_w = ui.c.text_width(name, 13, 600);
        right -= 12 + name_w;
        line(ui, name, [right, y - 1, name_w + 2, h], 13, 600, if v.owned[n] { INK } else { SUBTEXT }, LINE);
        right -= 30;
    }
    let (left, room) = (x + 50, right - x - 50);
    line(ui, t("launcher.home.owned.title"), [left, y + 8, room, 20], 13, 600, INK, LINE);
    line(ui, t("launcher.home.owned.sub"), [left, y + 28, room, 20], 12, 400, DIM, LINE);
}

/// The least width the extras' card needs, as [`extras`] lays it out: its
/// two lines on the left, each name with its switch on the right.
fn extras_least(ui: &Ui) -> i32 {
    let words = ui.c.text_width(t("launcher.home.owned.title"), 13, 600).max(ui.c.text_width(t("launcher.home.owned.sub"), 12, 400));
    let names: i32 = [t("launcher.home.owned.ultimate"), t("launcher.home.owned.vice_city")].iter().map(|name| 30 + ui.c.text_width(name, 13, 600) + 12 + SWITCH_W).sum();
    50 + words + names + 18
}

/// Where the extras' card and the achievements' stand in the extras' place
/// `band` (2026-12-22): the achievements at its right end, [`ACHIEVEMENTS_W`]
/// wide, above the last session and PLAY, where the extras keep the `least`
/// they need (at the window's own size, in every language); else the extras
/// alone, as before.
fn beside_extras(band: Rect, least: i32) -> (Rect, Option<Rect>) {
    let [x, y, w, h] = band;
    let rest = w - EXTRAS_GAP - ACHIEVEMENTS_W;
    if rest < least {
        return (band, None);
    }
    ([x, y, rest, h], Some([x + rest + EXTRAS_GAP, y, ACHIEVEMENTS_W, h]))
}

/// The achievements' card in `at` (2026-12-22, the owner, on LARP More
/// Better's summary beside its Play: "a Mudskipper-style start-screen
/// summary"; `super::achievements` reads and says what there is). The crown's
/// badge as far as they have come; the title with "recorded on this PC"
/// beside it: this PC's record, not all the player has earned; under it how
/// many of the game's are complete, their score and share. With nothing
/// recorded, or on the AMD engine (which records none), one quiet line says
/// so. A click opens their page.
fn achievements(ui: &mut Ui, at: Rect, shown: Shown) {
    use mudskipper_menu::badge::Kind;
    let [x, y, w, h] = at;
    let over = ui.hit(at, ACHIEVEMENTS);
    ui.c.round_argb(at, RADIUS, mix(0x08ffffff, 0x1cffffff, over));
    ui.c.stroke_round_argb(at, RADIUS, 1.0, mix(0x14ffffff, with_alpha(ROSE_BRIGHT, 0.75), over));
    let kind = if let Shown::Counts(sums) = &shown { super::page_achievements::crown_of(sums) } else { Kind::Locked };
    super::page_achievements::badge(ui, kind, [x + 10, y + (h - 34) / 2, 34, 34]);
    let counted = matches!(shown, Shown::Counts(_));
    let (left, room) = (x + 50, w - 50 - 16);
    let title = t("launcher.home.achievements.title");
    let title_w = ui.c.text_width(title, 13, 600);
    line(ui, title, [left, y + 8, title_w + 2, 20], 13, 600, INK, LINE);
    let (beside, under) = shown.words();
    if let Some(beside) = beside {
        line(ui, beside, [left + title_w + 10, y + 9, room - title_w - 10, 20], 12, 400, FAINT, LINE);
    }
    // The way in, at the second line's end: its word where there is room.
    let (size, ink) = if counted { (13, INK) } else { (12, DIM) };
    let under_w = ui.c.text_width(&under, size, 400);
    let lit = mix(0xff00_0000 | ROSE, 0xff00_0000 | ROSE_BRIGHT, over) & 0x00ff_ffff;
    let end = x + w - 12;
    ui.icon(Icon::Right, [end - 14, y + 28, 14, 20], 9, lit);
    let open = t("launcher.home.achievements.open");
    let open_w = ui.c.text_width(open, 12, 600);
    if left + under_w + 12 + open_w + 18 <= end {
        line(ui, open, [end - 18 - open_w, y + 28, open_w + 2, 20], 12, 600, lit, LINE);
    }
    line(ui, &under, [left, y + 28, end - 20 - left, 20], size, 400, ink, LINE);
}
/// The last session's card's height and its widest (2026-12-18).
const SESSION_H: i32 = 64;
const SESSION_W: i32 = 480;

/// The width the card's lines have, in a game's row `w` wide.
fn session_room(w: i32) -> i32 {
    (w * 9 / 20).min(SESSION_W) - 50 - 16
}

/// The height the card grows by for what it says under its figures
/// (2026-12-22): each line wrapped in `room`, 2 above it.
fn recap_height(ui: &Ui, room: i32, recap: &[String]) -> i32 {
    recap.iter().map(|l| 2 + ui.c.text_height(l, room, 13, 400)).sum()
}

/// The last session (2026-12-18, `super::session`): when it began, then how
/// long it ran, its average frame rate and its slowest 5%, as the engine
/// logged them. Under them, `recap`: how it went and what held it back,
/// whole sentences, wrapped rather than cut (2026-12-22).
fn last_session(ui: &mut Ui, at: Rect, s: &super::session::Session, recap: &[String]) {
    use mudskipper_core::i18n::format as tf;
    let [x, y, w, h] = at;
    ui.c.round_argb(at, RADIUS, 0x08ffffff);
    ui.c.stroke_round_argb(at, RADIUS, 1.0, 0x14ffffff);
    ui.icon(Icon::Clock, [x + 16, y, 22, h], 14, ROSE);
    let (left, room) = (x + 50, w - 50 - 16);
    let title = t("launcher.home.session.title");
    let title_w = ui.c.text_width(title, 13, 600);
    line(ui, title, [left, y + 11, title_w + 2, 20], 13, 600, SUBTEXT, LINE);
    let minutes = s.seconds / 60;
    let played = if minutes >= 60 { tf("launcher.home.session.hours", &[&(minutes / 60), &(minutes % 60)]) } else { tf("launcher.home.session.minutes", &[&minutes.max(1)]) };
    // With frame generation the time goes beside the date, and the line under
    // it tells the frames drawn from those shown (2026-12-21).
    let mut when = s.began.clone();
    let mut parts = match s.shown {
        Some(shown) => {
            when = format!("{when}  \u{b7}  {played}");
            vec![
                tf("launcher.home.session.drawn", &[&format!("{:.0}", s.average)]),
                tf("launcher.home.session.shown", &[&format!("{shown:.0}")]),
            ]
        }
        None => vec![played, tf("launcher.home.session.average", &[&format!("{:.0}", s.average)])],
    };
    line(ui, &when, [left + title_w + 10, y + 12, room - title_w - 10, 20], 12, 400, FAINT, LINE);
    if let Some(low) = s.low {
        parts.push(tf("launcher.home.session.low", &[&format!("{low:.0}")]));
    }
    // (Where a language's line is longer than the card, the slowest 5% is
    // left out rather than cut.)
    let mut stats = parts.join("  \u{b7}  ");
    while parts.len() > 2 && ui.c.text_width(&stats, 13, 400) > room {
        parts.pop();
        stats = parts.join("  \u{b7}  ");
    }
    let stats_w = ui.c.text_width(&stats, 13, 400);
    line(ui, &stats, [left, y + 33, stats_w.min(room) + 2, 20], 13, 400, INK, LINE);
    let mut top = y + 53;
    for l in recap {
        let text_h = ui.c.text_height(l, room, 13, 400);
        ui.c.text(l, [left, top + 2, room, text_h], 13, 400, SUBTEXT, DT_WORDBREAK);
        top += 2 + text_h;
    }
}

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
    // much more since midday, the user: "breathe way more": from about half
    // to a third more than they were. Was 0.75 + 0.5 * glow.)
    let swell = 0.35 + 1.0 * glow;
    c.radial_glow(cx, s.top + s.seen / 2, s.side * 3 / 4, s.seen, with_alpha(ROSE_BRIGHT, 0x30 as f32 / 255.0 * swell));
    c.radial_glow(cx, s.top + s.seen, s.side / 2, s.seen / 2, with_alpha(ORANGE, 0x26 as f32 / 255.0 * swell));
    let (ground, half) = (s.top + s.seen + 1, s.side * 11 / 20);
    c.gradient_h_argb([cx - half, ground, half, 1], 0, with_alpha(ROSE_BRIGHT, 0.0), with_alpha(ROSE_BRIGHT, 0.60));
    c.gradient_h_argb([cx, ground, half, 1], 0, with_alpha(ROSE_BRIGHT, 0.60), with_alpha(ORANGE, 0.0));
    // The fish's own halo, in its shape, behind it (2026-12-12, the user:
    // "can we make the fish glow?"; `super::glow`).
    let fish = [cx - s.side / 2, s.top - (s.side as f32 * LOGO_FROM).round() as i32, s.side, s.side];
    super::glow::draw(c, super::logo(), fish, glow);
    // The fish itself breathes with its glow (2026-12-12 midday, the to-do
    // list: "audio responsive logo too"): a little larger at the glow's
    // brightest, about its middle (`glow::logo_scale`). (Since 2026-12-12
    // afternoon, the user: "the logo is breathing in like 5 fps make it
    // smoother": drawn at fractions of a pixel from one copy made at its
    // largest, `Canvas::image_breathing`. It grew in whole layout units
    // before, about ten steps a breath, and each new size had the 1024-pixel
    // logo scaled again with GDI+'s best filter, about 11 ms, in a paint.)
    // (Anchored since 2026-12-12 evening, the user: "anchor it, and just make
    // the glow breathe keep the fish static": drawn as a still picture, its
    // square fixed by the layout alone, on whole pixels, the same size in the
    // same place at every paint; nothing of the glow reaches it. Only the
    // halo behind it and the lights around it breathe. It was drawn grown
    // about its middle by the glow, `Canvas::image_breathing`, now gone.)
    c.image(super::logo(), fish);

    // The name (the launcher's own, in its heading face), then the engine
    // and the version on one line, as a group in the middle.
    c.heading("MUDSKIPPER", [x, s.name, w, NAME_H], 30, INK, LINE | DT_CENTER);
    let (tag_w, version_w) = (c.text_width(v.engine_tag, 13, 600), c.text_width(v.version, 13, 400));
    let from = cx - (tag_w + 22 + version_w) / 2;
    c.text(v.engine_tag, [from, s.tag, tag_w + 2, TAG_H], 13, 600, ROSE, LINE);
    c.text("\u{b7}", [from + tag_w, s.tag, 22, TAG_H], 13, 400, FAINT, LINE | DT_CENTER);
    c.text(v.version, [from + tag_w + 22, s.tag, version_w + 2, TAG_H], 13, 400, DIM, LINE);

    // The opening theme's maker, quietly under them, while the theme is on
    // (2026-12-12 late evening, the user: "the credits to m3dw1g didnt go in
    // like i asked"; the same words and name as the Info page's credits,
    // `page_info::THEME_BY`, so both engines' players see it where the theme
    // plays). Still: it does not breathe with the glow.
    if v.theme {
        let (label, by) = (t("launcher.info.credits.theme_label"), super::page_info::THEME_BY.join(", "));
        let (label_w, by_w) = (c.text_width(label, 12, 400), c.text_width(&by, 12, 600));
        let from = cx - (label_w + 5 + by_w) / 2;
        line(ui, label, [from, s.credit, label_w + 2, CREDIT_H], 12, 400, DIM, LINE);
        line(ui, &by, [from + label_w + 5, s.credit, by_w + 2, CREDIT_H], 12, 600, SUBTEXT, LINE);
    }
}

/// The launcher's updater, centred on `cx` from `y` (2026-12-18, the launcher
/// revamp; from vodka's (skuza-oss/vodka, GPL-3.0-or-later) updater card,
/// `launcher/src/updates.ts`): a quiet pill with where the update stands and
/// its one button. The version running and Check for updates; checking; up
/// to date with Check again; a newer one with Install; downloading with its
/// bar; ready with Restart now; a failed check or install with Retry.
fn updater(ui: &mut Ui, cx: i32, y: i32, u: &Updater) {
    use mudskipper_core::i18n::format as tf;
    let running = tf("launcher.home.update.running", &[&super::version()]);
    let (icon, tint, text, button): (Option<Icon>, u32, String, Option<(Button, bool)>) = match u {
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
    let icon_w = if icon.is_some() { 24 } else { 0 };
    // (A button with a ground of its own stands 4 in from the pill's end; a
    // link as far in as the text.)
    let (button_w, end) = button.as_ref().map_or((0, 14), |(b, filled)| (ui.button_w(b), if *filled { 4 } else { 14 }));
    let downloading = matches!(u, Updater::Downloading(..));
    let w = (14 + icon_w + text_w + if button_w > 0 { 16 + button_w } else { 0 } + end).max(if downloading { 328 } else { 0 });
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

/// How bright the fish's glow is in this paint (2026-12-12, the user: "can we
/// make the fish glow? ... we launch game and it glows in line with music then
/// glows normally for all builds"): after PLAY, while the game makes sound in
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
    // 2026-12-12 afternoon, the user: "the logo is breathing in like 5 fps
    // make it smoother"; until then only for the opening tune with no game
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
    // Done: a shade quieter than a card, a teal check, where the game is
    // (a path is cut in its middle, its file name kept), and "Change".
    ui.c.round_argb(at, RADIUS, 0x08ffffff);
    ui.c.stroke_round_argb(at, RADIUS, 1.0, 0x14ffffff);
    let cy = y + h / 2;
    ui.c.circle_f(x as f32 + 28.0, cy as f32, 11.0, with_alpha(TEAL, 0.16));
    ui.icon(Icon::Check, [x + 17, cy - 11, 22, 22], 11, TEAL);
    let done = t("launcher.home.game.done");
    let done_w = ui.c.text_width(done, 13, 600);
    let change = Button::link(t("launcher.home.change"));
    let change_w = ui.button_w(&change);
    let right = x + w - 16 - change_w;
    line(ui, done, [x + 50, y - 1, (done_w + 2).min(right - 14 - x - 50), h], 13, 600, SUBTEXT, LINE);
    let from = x + 50 + done_w + 14;
    ui.c.mono(place, [from, y, (right - 14 - from).max(0), h], 12, DIM, DT_SINGLELINE | DT_VCENTER | DT_PATH_ELLIPSIS);
    ui.button([right, y + (h - BUTTON_H) / 2, change_w, BUTTON_H], &change, BROWSE);
}

// (The engine choice, `engine`, `engine_height` and `engine_sizes`, went with
// CMAC for AMD on 2026-12-11.)

// (`next_run`, the "Next run" card, went to the left panel on 2026-12-11:
// `shell::next_run`.)

/// A click on one of this page's own regions: `id` is the number the page
/// gave when it drew it. The window paints again afterwards.
pub(super) fn click(window: HWND, id: u32, c: &Choices) {
    let _ = c;
    // (SETTINGS, the card's "Change", is the left panel's since 2026-12-11:
    // Browse is the page's one place.)
    match id {
        BROWSE => super::browse(window),
        UPDATE => super::update_pressed(window),
        ACHIEVEMENTS => super::switch_page(window, super::Page::Achievements),
        // (Refused while something runs, as in Settings.)
        LOOK..=LOOK_LAST => super::profiles::act(window, super::profiles::Action::Pick(super::profiles::LOOKS[(id - LOOK) as usize])),
        EXTRA | EXTRA_LAST => {
            if super::BUSY.load(std::sync::atomic::Ordering::Acquire) {
                return;
            }
            let n = (id - EXTRA) as usize;
            super::with(|s| s.choices.owned[n] = !s.choices.owned[n]);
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
    use super::super::kit::{self, Canvas, Hit, Motion, Tables, meet};
    use super::*;

    /// The window and the page's area in it, as the shell gives them: the
    /// window's own sizes since it grew to 1260 x 760 (2026-12-11; 1160 x
    /// 700 and the page at `[200, 52, 960, 568]` before).
    const WINDOW: (i32, i32) = (super::super::WIDTH, super::super::HEIGHT);
    const AREA: Rect = super::super::PAGE;
    /// The window's bars, drawn as plain bands round the page.
    const BARS: (i32, i32, i32) = (super::super::TOP_H, super::super::SIDE_W, super::super::BOTTOM_H);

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
                // The window's ground (as the shell's backdrop has it), and
                // its three bars as plain dark bands.
                let (top, side, bottom) = BARS;
                ui.c.fill_rect_argb([0, 0, width, height], with_alpha(kit::NIGHT, 1.0));
                ui.c.gradient_v_argb([side, top, width - side, height - top - bottom], 0x30281a3c, 0x00281a3c);
                ui.c.radial_glow(width - 60, -28, 560, 380, 0x34d8487e);
                ui.c.radial_glow(320, height + 40, 520, 320, 0x305a2a8a);
                ui.bound(area);
                match of {
                    Of::Choices(c) => draw(&mut ui, area, c),
                    Of::View(v) => paint(&mut ui, area, v),
                }
                ui.unbound();
                // (Only round the window's own area: another is a test of fit alone.)
                if area == AREA {
                    for band in [[0, 0, width, top], [0, top, side, height - top - bottom], [0, height - bottom, width, bottom]] {
                        ui.c.fill_rect_argb(band, 0xff110b1b);
                    }
                }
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
    /// there (the way to Settings went with "Next run" to the left panel,
    /// 2026-12-11), Browse below everything else (the game's row is the
    /// page's bottom, 2026-12-11), and no single line of text is cut. (The
    /// engine choice's halves went with CMAC for AMD, 2026-12-11: no region
    /// of theirs is left, `the_samples_show_what_they_say`.)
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
        // (The picture's choices, 2026-12-23: every one but the one in use, while nothing runs.)
        for n in 0..3 {
            assert_eq!(has(tables, LOOK + n), v.owned_enabled && v.look.chosen != Some(n as usize), "{name}: the picture's choice {n}");
        }
        let browse = regions.iter().find(|r| r.hit == Hit::Page(BROWSE)).map(|r| r.at[1]).unwrap_or_default();
        for r in regions.iter().filter(|r| r.hit != Hit::Page(BROWSE)) {
            assert!(r.at[1] + r.at[3] <= browse, "{name}: {r:?} stands below the game's row");
        }
        assert!(cut.is_empty(), "{name}: text cut: {cut:?}");
        // The achievements' card (2026-12-22): there at the window's own
        // size in every state (the words and switches of the extras keep
        // their room beside it), inside the page, above the game's row and
        // over none of the page's other clickable places; all of it opens
        // their page.
        let card = ACHIEVEMENTS_AT.take();
        assert!(card.is_some() || area != AREA, "{name}: no achievements' card");
        if let Some(card) = card {
            assert_eq!(meet(card, area), Some(card), "{name}: the achievements' card lies outside the page");
            assert!(card[1] + card[3] <= browse, "{name}: the achievements' card stands below the game's row");
            assert_eq!(card[0] + card[2], area[0] + area[2] - PAGE_PAD, "{name}: at the right end");
            for r in regions {
                let own = r.hit == Hit::Page(ACHIEVEMENTS);
                assert_eq!(meet(r.at, card), own.then_some(card), "{name}: {r:?} under the achievements' card");
            }
            assert!(has(tables, ACHIEVEMENTS), "{name}: the card opens their page");
        }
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
            // (The Series S's own state, the longest "Next run", went with
            // the card to the left panel, 2026-12-11.)
        }
        // The extras on, and while something runs (2026-12-21).
        all.push(("extras-on".into(), View { owned: [true, true], ..view(Maker::NvidiaRtx, true) }));
        all.push(("extras-running".into(), View { owned: [true, false], owned_enabled: false, ..view(Maker::NvidiaRtx, true) }));
        // The picture's card in each of its states (2026-12-23): each choice in use, changed, with
        // and without the reflections; another profile, its name as long as it may be; and each
        // offer of the last play. For the card as long a name as there is.
        let played = |look, average| Some(super::super::session::Played { look, average, low: Some(average * 0.7), card: true });
        for (name, look) in [
            ("performance", Look::told(Some(0), "", false, true, Some(2), None)),
            ("balanced", Look::told(Some(1), "", false, true, Some(1), None)),
            ("best", Look::told(Some(2), "", false, true, Some(2), None)),
            ("balanced-plain", Look::told(Some(1), "", false, false, Some(2), None)),
            ("best-plain", Look::told(Some(2), "", false, false, Some(2), None)),
            ("changed", Look::told(Some(2), "", true, true, Some(1), played(2, 27.0))),
            ("own", Look::told(None, "My evening settings for the rain", false, true, Some(1), None)),
            ("slow", Look::told(Some(2), "", false, true, Some(1), played(2, 27.0))),
            ("slower", Look::told(Some(1), "", false, true, Some(1), played(1, 27.0))),
            ("room", Look::told(Some(1), "", false, true, Some(1), played(1, 144.0))),
        ] {
            assert_eq!(look.offered, matches!(name, "slow" | "slower" | "room"), "{name}");
            all.push((format!("look-{name}"), View { look, ..view(Maker::NvidiaRtx, true) }));
        }
        // The achievements' card in each of its states (2026-12-22): nothing
        // recorded, not looked yet, the AMD engine's, one, and the widest
        // count the engine's store can hold. (The cards above show a usual
        // count where the NVIDIA engine plays, `View::sampled`.)
        let sums = |complete, score| mudskipper_menu::achievements::Totals { complete, total: 54, started: 0, score, score_total: 1000 };
        let (wide, one) = (sums(54, 1000), sums(1, 10));
        for (name, achievements) in [("none", Shown::Nothing), ("not-yet", Shown::NotYet), ("amd", Shown::NotRecorded), ("one", Shown::Counts(one)), ("widest", Shown::Counts(wide))] {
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
    /// all (2026-12-11, the user: "remove everything is in place ready to
    /// play thing, too messy"); the bottom bar keeps its own line.
    #[test]
    fn the_line_of_state_is_gone_and_the_bottom_bar_keeps_its_own() {
        use mudskipper_core::i18n;
        for key in ["launcher.home.sub.ready", "launcher.home.sub.choose", "launcher.home.sub.look", "launcher.home.sub.problem", "launcher.home.sub.checking", "launcher.home.checks.one", "launcher.home.checks.many"] {
            assert!(i18n::english(key).is_none(), "{key} is still in the catalog");
        }
        assert_eq!(i18n::english("launcher.ready.all"), Some("Ready to play"), "the bottom bar's line");
        let source = include_str!("page_home.rs");
        let (code, _) = source.split_once("mod tests {").unwrap_or((source, ""));
        assert!(!code.contains("headline_now") && !code.contains("\"launcher.ready."), "Home draws no line of state");
    }

    /// The game's row runs along the page's bottom, under the hero's column
    /// (2026-12-11, the user: "put the game chosen to bottom"); the column
    /// fits above it and stands in the middle of the room there, and of the
    /// page's width ("keep the logo and info centred", the same day); the
    /// logo is as large as the rest allows.
    #[test]
    fn the_game_row_is_at_the_bottom_and_the_column_fits_above_it() {
        for row_h in [DONE_H, 64, 80] {
            let l = layout(AREA, row_h);
            let [row_x, row_y, row_w, h] = l.row;
            assert_eq!((row_y + h, h), (AREA[1] + AREA[3] - ROW_BELOW, row_h), "{l:?}: at the page's bottom");
            assert_eq!(row_w, AREA[2] - 2 * PAGE_PAD, "{l:?}: the whole width");
            assert_eq!(l.extras, [row_x, row_y - EXTRAS_GAP - EXTRAS_H, row_w, EXTRAS_H], "{l:?}: the extras between");
            assert_eq!(l.look, [row_x, l.extras[1] - EXTRAS_GAP - LOOK_H, row_w, LOOK_H], "{l:?}: the picture above those");
            assert!(l.stack.end + ROW_ABOVE <= l.look[1], "{l:?}: the column above them");
            assert!(l.stack.top >= AREA[1] + 4, "{l:?}");
            // The column is the page's width: the logo in the page's middle.
            assert_eq!((l.x, l.column_w), (row_x, row_w), "{l:?}: centred");
            assert_eq!(l.x + l.column_w / 2, AREA[0] + AREA[2] / 2, "{l:?}: the page's middle");
        }
        // Little in the column: the logo at its largest, in the middle of
        // the room above the row.
        let roomy = layout(AREA, DONE_H);
        assert_eq!(roomy.stack.side, LOGO_MOST);
        let room = roomy.look[1] - ROW_ABOVE - AREA[1];
        assert_eq!(roomy.stack.top - AREA[1], AREA[1] + room - roomy.stack.end, "in the middle, up and down");
        // The lines follow each other, none over another.
        for s in [roomy.stack, layout(AREA, 80).stack, stack(0, 400)] {
            // (The opening theme's credit under the tag, 2026-12-12 late evening.)
            assert!(s.top + s.seen <= s.name && s.name < s.tag && s.tag + TAG_H <= s.credit && s.credit + CREDIT_H <= s.update && s.update + UPDATE_H <= s.end, "{s:?}");
            assert_eq!(s.seen, (s.side as f32 * (LOGO_TO - LOGO_FROM)).round() as i32);
        }
        assert_eq!(stack(0, 100).side, LOGO_LEAST, "never smaller than its least");
    }

    /// The achievements' card stands at the extras' right end, as high as
    /// they are, where they keep the width they need; else they stand alone
    /// (2026-12-22). And the card says what the engine that plays records:
    /// a count on the NVIDIA engine, that there is none on the AMD engine.
    #[test]
    fn the_achievements_stand_beside_the_extras_where_there_is_room() {
        let band = layout(AREA, DONE_H).extras;
        let (owned, card) = beside_extras(band, 500);
        let card = card.expect("room at the window's own size");
        assert_eq!(card, [band[0] + band[2] - ACHIEVEMENTS_W, band[1], ACHIEVEMENTS_W, band[3]], "the right end, as high");
        assert_eq!(owned, [band[0], band[1], band[2] - ACHIEVEMENTS_W - EXTRAS_GAP, band[3]], "the rest, a gap between");
        // Above PLAY: the card's right half is over the button (the bottom bar's, `shell::play_at`).
        let play = super::super::shell::play_at();
        assert!(card[0] + card[2] / 2 >= play[0] && card[0] + card[2] <= play[0] + play[2], "{card:?} {play:?}");
        // To the unit: enough is enough, one less is not.
        assert_eq!(beside_extras(band, owned[2]), (owned, Some(card)));
        assert_eq!(beside_extras(band, owned[2] + 1), (band, None));
        assert_eq!(beside_extras([0, 0, ACHIEVEMENTS_W, 56], 1), ([0, 0, ACHIEVEMENTS_W, 56], None));

        let tally = |v: &View| matches!(v.achievements, Shown::Counts(_));
        assert!(tally(&view(Maker::NvidiaRtx, true)) && tally(&view(Maker::Other, false)), "the NVIDIA engine's count");
        assert_eq!(view(Maker::Amd, true).achievements, Shown::NotRecorded, "the AMD engine records none");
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
    /// card grows by its lines and the game's row with it, so "Change", in
    /// the row's middle, stands higher by half of what they take; and the
    /// column above keeps its room.
    #[test]
    fn the_session_card_grows_by_what_it_says() {
        let change = |name: &str, v: &View| {
            let (tables, cut) = picture(name, None, AREA, Of::View(v));
            check(name, AREA, v, &tables, &cut);
            let at = tables.regions().iter().find(|r| r.hit == Hit::Page(BROWSE)).map(|r| r.at);
            at.expect("Change")
        };
        let (_, said) = states().into_iter().find(|(name, _)| name == "nv-recap").expect("the state");
        assert_eq!(said.recap.len(), 3, "every line it has");
        let quiet = View { recap: Vec::new(), ..view(Maker::NvidiaRtx, true) };
        let (short, tall) = (change("home-recap-none", &quiet), change("home-recap-all", &said));
        // (Three lines of 13 and the 2 above each, at the least.)
        assert!(short[1] - tall[1] >= 3 * (2 + 13) / 2, "{short:?} {tall:?}");
        assert_eq!((short[0], short[2], short[3]), (tall[0], tall[2], tall[3]), "moved up alone");
        // Every line there (three of 22): the logo still at its largest. Every line wrapped once
        // (six): smaller, since the picture's card (2026-12-23), and the column clear of it.
        assert_eq!(layout(AREA, SESSION_H + 3 * 22).stack.side, LOGO_MOST);
        let l = layout(AREA, SESSION_H + 6 * 22);
        assert!(l.stack.side >= LOGO_LEAST && l.stack.end + ROW_ABOVE <= l.look[1], "{l:?}");
    }

    /// The page as the window draws it, through `draw` and the samples the
    /// window's own pictures use.
    #[test]
    fn the_samples_show_what_they_say() {
        let amd = choices(Maker::Amd);
        // No card has an engine to choose since 2026-12-11 (CMAC for AMD
        // removed), and "Next run" with its way to Settings is the left
        // panel's since the same day: Home's only place is Browse.
        // (And the updater's button since 2026-12-18.)
        let only_ours = |tables: &Tables| tables.regions().iter().all(|r| matches!(r.hit, Hit::Page(BROWSE | UPDATE | EXTRA | EXTRA_LAST | ACHIEVEMENTS | LOOK..=LOOK_LAST)));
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
