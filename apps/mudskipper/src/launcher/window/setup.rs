//! The guided first setup (2026-12-22, the owner: "when the user first
//! launches the launcher for the first time ever ... it forces you through
//! like a set of like setup screens"): nine full-window steps in the
//! launcher's own look, in the window itself, before Home is ever shown.
//!
//! That a launcher sets itself up in steps the first time, and that Play is
//! not to be had before them, is LARP More Better's (LMB v0.8.1, commit
//! 82a3657, GPL-3.0-or-later: `launcher/apps/larp-launcher/src/gui.rs`,
//! `Page::Setup` and `finish_setup`, drawn in `gui/paint.rs`: the game, a
//! preset by the card's memory, a last page with Steam). The steps, the
//! drawing and the code here are our own.
//!
//! - **When**: `marker.rs`. A new PC goes through it, and goes on at the same
//!   step after the launcher was closed; a player who had settings is offered
//!   it once, on Home ([`offer`]); Settings > Launcher runs it again
//!   ([`run_again`]).
//! - **What it changes**: nothing by itself. Every choice goes the way the
//!   Settings page and Ready Check take (`profiles::act`, `page_checks::click`,
//!   `addons::start`, `act`), when its button is pressed; a starting point for
//!   the picture is set as its step is left with Next.
//! - **Never a trap**: Back everywhere, the window's own buttons always there,
//!   and a step that cannot be done says why and lets the player go on.
//!
//! `draw` runs while the window's state is locked: it must not call the
//! window's functions that lock it; `click`, `tick` and the rest may. The
//! flow itself is this thread's ([`FLOW`]) and is never borrowed across one of
//! those calls: a question runs the window's messages meanwhile.

use std::cell::{Cell, RefCell};
use std::result::Result::{Err, Ok};

use mudskipper_core::i18n;

use super::super::{addons, cmac, pcchecks, recommend, steam};
use super::kit::{Button, Icon, LINE, NIGHT, Tone};
use super::*;

mod game;
mod marker;
mod pads;
mod steps;
#[cfg(test)]
mod tests;

/// The steps, in their order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Language,
    Game,
    Pc,
    Parts,
    Picture,
    Pad,
    Extras,
    Shaders,
    Ready,
}

impl Step {
    pub(super) const ALL: [Step; 9] =
        [Step::Language, Step::Game, Step::Pc, Step::Parts, Step::Picture, Step::Pad, Step::Extras, Step::Shaders, Step::Ready];

    /// Its name in the marker, the same for good.
    fn id(self) -> &'static str {
        match self {
            Step::Language => "language",
            Step::Game => "game",
            Step::Pc => "pc",
            Step::Parts => "parts",
            Step::Picture => "picture",
            Step::Pad => "pad",
            Step::Extras => "extras",
            Step::Shaders => "shaders",
            Step::Ready => "ready",
        }
    }

    fn of(id: &str) -> Option<Step> {
        Step::ALL.into_iter().find(|s| s.id() == id)
    }

    fn index(self) -> usize {
        self as usize
    }

    fn next(self) -> Option<Step> {
        Step::ALL.get(self.index() + 1).copied()
    }

    fn before(self) -> Option<Step> {
        self.index().checked_sub(1).map(|n| Step::ALL[n])
    }

    /// Its name on the left, its title, and the line under it.
    fn texts(self) -> [&'static str; 3] {
        match self {
            Step::Language => ["launcher.setup.language.name", "launcher.setup.language.title", "launcher.setup.language.sub"],
            Step::Game => ["launcher.setup.game.name", "launcher.setup.game.title", "launcher.setup.game.sub"],
            Step::Pc => ["launcher.setup.pc.name", "launcher.setup.pc.title", "launcher.setup.pc.sub"],
            Step::Parts => ["launcher.setup.parts.name", "launcher.setup.parts.title", "launcher.setup.parts.sub"],
            Step::Picture => ["launcher.setup.picture.name", "launcher.setup.picture.title", "launcher.setup.picture.sub"],
            Step::Pad => ["launcher.setup.pad.name", "launcher.setup.pad.title", "launcher.setup.pad.sub"],
            Step::Extras => ["launcher.setup.extras.name", "launcher.setup.extras.title", "launcher.setup.extras.sub"],
            Step::Shaders => ["launcher.setup.shaders.name", "launcher.setup.shaders.title", "launcher.setup.shaders.sub"],
            Step::Ready => ["launcher.setup.ready.name", "launcher.setup.ready.title", "launcher.setup.ready.sub"],
        }
    }
}

// The setup's clickable places. From [`BASE`] on, so that a click is never a
// page's own (`clicked`); what is under it is Ready Check's
// (`page_checks::click`), whose rows two of the steps show.
pub(super) const BASE: u32 = 1000;
const NEXT: u32 = BASE;
const BACK: u32 = BASE + 1;
const CLOSE: u32 = BASE + 2;
const PICK_GAME: u32 = BASE + 3;
const PICK_PROGRAM: u32 = BASE + 4;
const PARTS_INSTALL: u32 = BASE + 5;
const SHORTCUT: u32 = BASE + 6;
const STEAM: u32 = BASE + 7;
const START: u32 = BASE + 8;
const STOP: u32 = BASE + 9;
const OPEN: u32 = BASE + 10;
const OFFER_RUN: u32 = BASE + 11;
const OFFER_NO: u32 = BASE + 12;
/// A step in the list on the left, a language, a starting point.
const GO: u32 = BASE + 100;
const LANG: u32 = BASE + 200;
const CHOICE: u32 = BASE + 300;
/// A component's Install or Repair, by its place in `addons::PACKAGES`.
const PART: u32 = BASE + 400;

/// The timer while the setup is open: the controllers are looked for.
pub(super) const LOOK: usize = 61;

/// A starting point for the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    /// As it is now.
    Kept,
    /// The profile bar's preset of this place with Ready Check's recommended
    /// settings for the card on top.
    Card(usize),
    /// The profile bar's preset of this place.
    Preset(usize),
}

/// One of them as the step shows it.
#[derive(Clone, Debug)]
struct Choice {
    from: Origin,
    title: String,
    text: String,
    /// The one for this card.
    advised: bool,
    /// What it sets, as Home's "Next run" has it.
    sets: Vec<(String, String, u32)>,
    /// It turns frame generation on.
    generated: bool,
}

/// What a one-time action came to, for its row to say.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Said {
    ok: bool,
    text: String,
}

/// Where the preparing of the shaders is, as the player asked for it here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Shaders {
    #[default]
    NotAsked,
    Started,
    Done,
    Stopped,
    Failed,
}

/// The setup while it is open.
#[derive(Clone, Debug)]
struct Flow {
    step: Step,
    /// The furthest step seen: the ones up to it can be opened on the left.
    far: Step,
    /// Run again from Settings, or taken up from the offer: it can be closed
    /// at any step, and is not taken up again at the next start.
    again: bool,
    game: game::Look,
    pad: Option<pads::Pad>,
    choices: Vec<Choice>,
    /// The one picked of [`Flow::choices`].
    pick: usize,
    /// The starting point made for the card was put in place here: named so in
    /// the list and at the end (the profile bar has its preset's name).
    card: bool,
    shortcut: Option<Said>,
    steam: Option<Said>,
    shaders: Shaders,
}

impl Flow {
    fn at(step: Step, far: Step, again: bool) -> Flow {
        Flow { step, far, again, game: game::Look::default(), pad: None, choices: Vec::new(), pick: 0, card: false, shortcut: None, steam: None, shaders: Shaders::NotAsked }
    }

    /// `step` is the open one, and the furthest where it is.
    fn open(&mut self, step: Step) {
        self.step = step;
        if step.index() > self.far.index() {
            self.far = step;
        }
        // (What was wrong with a folder is said while its step is open.)
        self.game.refused = None;
    }

    /// Whether the game's program is there.
    fn has_game(&self) -> bool {
        self.game.place != game::Place::None
    }
}

/// What was looked up off the window's thread.
#[derive(Clone, Debug, Default, PartialEq)]
struct Looked {
    steam: Option<steam::Seen>,
    shortcut: Option<bool>,
    /// About how long the shaders take to prepare, in seconds.
    time: Option<Time>,
}

/// How long the shaders take to prepare on this PC.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Time {
    seconds: f64,
    /// By the list of what the game used here before; without one, by what
    /// other PCs with as many processor threads needed.
    counted: bool,
}

thread_local! {
    static FLOW: RefCell<Option<Flow>> = const { RefCell::new(None) };
    /// Offered on Home, this session only.
    static OFFERED: Cell<bool> = const { Cell::new(false) };
    /// "Play when it is ready" was pressed on the last step.
    static PLAY_AFTER: Cell<bool> = const { Cell::new(false) };
    /// No launcher was used here before: nothing saved, no choice of the player's
    /// (2026-12-24, [`new_pc`]).
    static NEW_PC: Cell<bool> = const { Cell::new(false) };
}

/// Whether this start is a new player's, with nothing saved before ([`begin`]): the
/// settings then start in a preset, Medium (`profiles::start_new`), not in Custom.
pub(super) fn new_pc() -> bool {
    NEW_PC.get()
}
static LOOKED: Mutex<Looked> = Mutex::new(Looked { steam: None, shortcut: None, time: None });

#[cfg(not(test))]
fn looked() -> Looked {
    LOOKED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[cfg(test)]
fn looked() -> Looked {
    tests::LOOKED.with_borrow(Clone::clone)
}

/// Something was looked up on a thread of ours: kept, and the window paints.
fn found(window: usize, keep: impl FnOnce(&mut Looked)) {
    keep(&mut LOOKED.lock().unwrap_or_else(|e| e.into_inner()));
    // SAFETY: a message posted to our window; Windows refuses a dead one.
    unsafe { PostMessageW(window as HWND, REFRESH, 0, 0) };
}

/// The setup's texts: the launcher's language, or the tests' own, a thread's
/// at a time.
#[cfg(not(test))]
fn t(key: &'static str) -> &'static str {
    i18n::text(key)
}

#[cfg(test)]
fn t(key: &'static str) -> &'static str {
    tests::text(key)
}

/// `key` with `args` in the places of its `{0}`, `{1}`.
fn tf(key: &'static str, args: &[&dyn std::fmt::Display]) -> String {
    let mut out = t(key).to_owned();
    for (n, arg) in args.iter().enumerate() {
        out = out.replace(&format!("{{{n}}}"), &arg.to_string());
    }
    out
}

/// Whether a job or the game runs: the choices are left alone meanwhile, as on
/// the Settings page (they are read again from their files when it is over).
fn busy() -> bool {
    BUSY.load(Ordering::Acquire)
}

// ---- When it runs -----------------------------------------------------------

/// Whether the setup stands in the window's place.
pub(super) fn open() -> bool {
    FLOW.with_borrow(Option::is_some)
}

/// Whether the launcher's own early shader pass waits: until the player was
/// told what it is and answered, on a first setup.
pub(super) fn holds() -> bool {
    FLOW.with_borrow(|f| f.as_ref().is_some_and(|f| !f.again && f.shaders == Shaders::NotAsked))
}

/// As the launcher starts, before it reads (and may write) its settings:
/// whether this is the first time ever (`marker::start`).
pub(super) fn begin() {
    let Ok(root) = home() else { return };
    // (Or anything else a used launcher leaves, 2026-12-22, `marker::used_before`:
    // settings that cannot be read for a moment are no new PC.)
    let settings = !super::super::read("launcher.txt").trim().is_empty() || marker::used_before(&root);
    NEW_PC.set(!settings);
    match marker::start(marker::read(&root).as_deref(), settings) {
        marker::Start::Setup { step, far } => {
            FLOW.set(Some(Flow::at(step, far, false)));
            kept_at(step, far);
        }
        marker::Start::Offer => {
            // (Offered once: said so now, whatever becomes of it.)
            OFFERED.set(true);
            keep_marker(marker::Kept::Offered);
        }
        marker::Start::Nothing => {}
    }
}

/// The window is there: the open step looks at what it shows.
pub(super) fn opened(window: HWND) {
    if open() {
        // SAFETY: a timer of our own window.
        unsafe { SetTimer(window, LOOK, 1000, None) };
        look_once(window);
        enter(window);
    }
}

/// "Run setup again" (Settings > Launcher), and the offer's "Run setup": from
/// the first step, every step open, closed at any of them.
pub(super) fn run_again(window: HWND) {
    if open() {
        return;
    }
    OFFERED.set(false);
    FLOW.set(Some(Flow::at(Step::ALL[0], Step::Ready, true)));
    play_menu::forget();
    controls::clear();
    // SAFETY: our own window: its timer, and the keys back from a text box.
    unsafe {
        SetTimer(window, LOOK, 1000, None);
        SetFocus(window);
    }
    look_once(window);
    enter(window);
    kit_tables().restart(page_key(), 0.0, now_ms());
    again(window);
}

/// Keeps `kept` as the marker. (Never by a test: the marker is this PC's.)
fn keep_marker(kept: marker::Kept) {
    if cfg!(test) {
        return;
    }
    if let Err(e) = home().and_then(|root| marker::keep(&root, kept).map_err(Into::into)) {
        tracing::warn!("the setup's step was not kept: {e:#}");
    }
}

fn kept_at(step: Step, far: Step) {
    keep_marker(marker::Kept::UnderWay { step, far });
}

/// The setup is over: Home, or the game. `play`: start it.
fn finish(window: HWND, play: bool) {
    let Some(flow) = FLOW.take() else { return };
    // SAFETY: a timer of our own window.
    unsafe { KillTimer(window, LOOK) };
    keep_marker(marker::Kept::Done);
    // (Ready Check's own first welcome has nothing left to say: the player
    // has been through it.)
    if !cfg!(test) && let Ok(root) = home() {
        let _ = std::fs::write(root.join("ready-check-v2.txt"), b"seen\n");
    }
    if !busy() {
        saved(window);
    }
    PLAY_AFTER.set(play && busy());
    with(|s| s.page = Page::Home);
    shut(window);
    if play && !busy() {
        return clicked(window, Hit::Own(Own::Play), 0, false);
    }
    // (The early pass held until now, `holds`.)
    if !flow.again && !busy() {
        refresh_cache(window);
    }
}

/// "Close setup", when it was run again: back to the page it was opened from,
/// and nothing more is changed.
fn close(window: HWND) {
    if FLOW.take().is_some() {
        // SAFETY: a timer of our own window.
        unsafe { KillTimer(window, LOOK) };
        shut(window);
    }
}

/// The page behind the setup opens as `switch_page` opens one.
fn shut(window: HWND) {
    if !cfg!(test) {
        library::refresh(&chosen(window));
    }
    controls::clear();
    kit_tables().restart(page_key(), 0.0, now_ms());
    again(window);
}

// ---- The steps' own looks ----------------------------------------------------

/// What the list on the left and the last step say of steps not opened yet
/// (the setup run again, or taken up in the middle): the controller, the
/// shortcut and the Steam library.
fn look_once(window: HWND) {
    let pad = pads::look();
    FLOW.with_borrow_mut(|f| {
        if let Some(f) = f {
            f.pad = pad;
        }
    });
    let target = window as usize;
    std::thread::spawn(move || {
        let there = settings::window_place::has_shortcut();
        found(target, |l| l.shortcut = Some(there));
        let seen = steam::seen();
        found(target, |l| l.steam = Some(seen));
    });
}

/// The step now open looks at what it shows. What takes a moment is looked up
/// on a thread and shown when it is there.
fn enter(window: HWND) {
    let Some((step, looked_before)) = FLOW.with_borrow(|f| f.as_ref().map(|f| (f.step, f.far.index() > Step::Picture.index() || f.again))) else { return };
    let c = chosen(window);
    // (The game is named on the last step and asked for by two others.)
    let look = game::look(&c.exe);
    FLOW.with_borrow_mut(|f| {
        if let Some(f) = f
            && f.game != look
        {
            let refused = if f.game.exe == look.exe { f.game.refused.take() } else { None };
            f.game = game::Look { refused, ..look };
        }
    });
    match step {
        Step::Pc => pcchecks::look(window, &c, false),
        Step::Parts => addons::look(window, c.maker, false),
        Step::Picture => {
            let choices = choices_for(&c, &card(), None, looked_before);
            let pick = if looked_before { 0 } else { choices.iter().position(|x| x.advised).unwrap_or(0) };
            FLOW.with_borrow_mut(|f| {
                if let Some(f) = f {
                    (f.choices, f.pick) = (choices, pick);
                }
            });
        }
        Step::Pad => tick(window),
        Step::Extras => look_once(window),
        Step::Shaders => {
            let target = window as usize;
            std::thread::spawn(move || {
                let time = home().ok().and_then(|root| {
                    let (seconds, counted) = cmac::expected(&cmac::find(&here()).ok()?, &c, &root);
                    Some(Time { seconds, counted })
                });
                found(target, |l| l.time = time);
            });
        }
        _ => {}
    }
}

/// The card's name and memory.
#[cfg(not(test))]
fn card() -> (String, Option<u64>) {
    crate::launcher::pc::pc().card.as_ref().map_or((String::new(), None), |(_, name, bytes)| (name.clone(), Some(*bytes)))
}

#[cfg(test)]
fn card() -> (String, Option<u64>) {
    tests::card()
}


/// The starting points for `c` on `card` with a screen of `screen_h` lines
/// (`None`: this PC's): what is set now where it was `chosen` before, the one
/// for the card, and the profile bar's presets.
fn choices_for(c: &Choices, card: &(String, Option<u64>), screen_h: Option<u32>, chosen: bool) -> Vec<Choice> {
    let presets = profiles::starts(c);
    let shown = |from: Origin, title: String, text: String, c: &Choices| Choice {
        from,
        title,
        text,
        advised: false,
        sets: settings_rows(c),
        generated: c.framegen && c.fsr != 0,
    };
    let mut all = Vec::new();
    if chosen {
        let (name, changed) = profiles::in_use_now(c);
        let text = if changed { tf("launcher.setup.picture.kept_changed", &[&name]) } else { tf("launcher.setup.picture.kept_text", &[&name]) };
        all.push(shown(Origin::Kept, t("launcher.setup.picture.kept").to_owned(), text, c));
    }
    let bytes = card.1.filter(|&b| b > 0);
    let screen_h = screen_h.or_else(|| super::super::choices::screen().map(|(_, h, _)| h));
    let base = bytes.map_or("medium", |b| recommend::profile_for(recommend::card(&card.0, b), screen_h));
    // The one for the card stands for itself where the card's own settings
    // differ from the preset's; else the preset carries the word.
    let mut advised_preset = Some(base);
    if let Some(start) = presets.iter().find(|p| p.id == base) {
        let mut fitted = start.choices.clone();
        let advice = recommend::advice(&fitted, &card.0, bytes, screen_h);
        if recommend::apply(&mut fitted, &advice) > 0 {
            let text = tf("launcher.setup.picture.card_text", &[&start.title, &card.0, &advice.vram_gb.unwrap_or_default()]);
            all.push(Choice { advised: true, ..shown(Origin::Card(start.index), t("launcher.setup.picture.card").to_owned(), text, &fitted) });
            advised_preset = None;
        }
    }
    for p in &presets {
        // (A preset another part of the launcher adds has no sentence of its
        // own here: what it sets stands beside it all the same.)
        let text = preset_text(p.id);
        all.push(Choice { advised: advised_preset == Some(p.id), ..shown(Origin::Preset(p.index), p.title.clone(), text, &p.choices) });
    }
    all
}

/// What a preset is, in a sentence.
fn preset_text(id: &str) -> String {
    let key = match id {
        "potato" => "launcher.setup.preset.potato",
        "low" => "launcher.setup.preset.low",
        "medium" => "launcher.setup.preset.medium",
        "high" => "launcher.setup.preset.high",
        "ultra" => "launcher.setup.preset.ultra",
        _ => return String::new(),
    };
    t(key).to_owned()
}

/// The timer, once a second: which controller is connected, on the step that
/// shows it.
pub(super) fn tick(window: HWND) {
    if FLOW.with_borrow(|f| f.as_ref().is_none_or(|f| f.step != Step::Pad)) {
        return;
    }
    let pad = pads::look();
    let changed = FLOW.with_borrow_mut(|f| f.as_mut().is_some_and(|f| std::mem::replace(&mut f.pad, pad) != pad));
    if changed {
        again(window);
    }
}

/// A job is over (`DONE`): what the preparing came to, and the game where it
/// was only waiting for it.
pub(super) fn after_job(window: HWND, code: u32) {
    FLOW.with_borrow_mut(|f| {
        if let Some(f) = f
            && f.shaders == Shaders::Started
        {
            f.shaders = match code {
                0 => Shaders::Done,
                CANCELLED_CODE => Shaders::Stopped,
                _ => Shaders::Failed,
            };
        }
    });
    if open() {
        enter(window);
    }
    if PLAY_AFTER.take() && code == 0 && !open() {
        clicked(window, Hit::Own(Own::Play), 0, false);
    }
}

// ---- Going through it --------------------------------------------------------

/// Opens `step`.
fn go(window: HWND, step: Step) {
    let Some((far, again_run)) = FLOW.with_borrow_mut(|f| {
        let f = f.as_mut()?;
        f.open(step);
        Some((f.far, f.again))
    }) else {
        return;
    };
    if !again_run {
        kept_at(step, far);
    }
    controls::clear();
    kit_tables().restart(page_key(), 0.0, now_ms());
    enter(window);
    again(window);
}

/// Next, or what stands in its place on the last step.
fn next(window: HWND) {
    let Some(flow) = FLOW.with_borrow(Clone::clone) else { return };
    match flow.step {
        // (Without a game Next reads "Choose it later".)
        Step::Picture if !busy() => {
            if let Some(from) = flow.choices.get(flow.pick).map(|c| c.from) {
                start_from(window, from);
            }
        }
        Step::Ready => return finish(window, flow.has_game()),
        _ => {}
    }
    if let Some(step) = flow.step.next() {
        go(window, step);
    }
}

pub(super) fn back(window: HWND) {
    let Some((step, again_run)) = FLOW.with_borrow(|f| f.as_ref().map(|f| (f.step, f.again))) else { return };
    match step.before() {
        Some(before) => go(window, before),
        None if again_run => close(window),
        None => {}
    }
}

/// Puts a starting point in place, through the profile bar's own way (its
/// Undo has what was there before).
fn start_from(window: HWND, from: Origin) {
    match from {
        Origin::Kept => {}
        Origin::Preset(n) => profiles::act(window, profiles::Action::Use(n)),
        Origin::Card(n) => {
            profiles::act(window, profiles::Action::Use(n));
            let mut c = chosen(window);
            let (name, bytes) = card();
            let advice = recommend::advice(&c, &name, bytes, None);
            if recommend::apply(&mut c, &advice) > 0 {
                show(window, c);
                saved(window);
                // (The preset with the card's own changes is no console's alone: Custom,
                // whose settings show as they are, 2026-12-24.)
                profiles::act(window, profiles::Action::Use(profiles::CUSTOM));
            }
        }
    }
    if from != Origin::Kept {
        FLOW.with_borrow_mut(|f| {
            if let Some(f) = f {
                f.card = matches!(from, Origin::Card(_));
            }
        });
    }
}

/// The language `tag` for the launcher, kept where the in-game menu keeps it
/// too (`MUD_LANGUAGE` of `overlay.txt`); everything already said is said
/// again in it.
fn speak(window: HWND, tag: &str) {
    let kept = home().and_then(|root| {
        std::fs::create_dir_all(&root)?;
        super::super::write_kept(&root, "overlay.txt", &super::super::choices::with_line(&super::super::read("overlay.txt"), i18n::LANGUAGE, tag))
    });
    if let Err(e) = kept {
        return ask::tell(window, not_saved_box(&e));
    }
    super::super::choose_language();
    let c = chosen(window);
    with(|s| s.status = i18n::text(if c.exe.is_empty() { "launcher.status.choose" } else { "launcher.status.ready" }).to_owned());
    for id in EDITS {
        let hint = wide(&edit_hint(id));
        // SAFETY: a control of our window, a text that outlives the call.
        unsafe { SendMessageW(GetDlgItem(window, id), EM_SETCUEBANNER, 1, hint.as_ptr() as LPARAM) };
    }
    look_again(window, true);
}

/// The game's folder asked for, as Home's card does (`browse`), with what is
/// wrong said in the step.
fn pick_game(window: HWND) {
    let Some(folder) = pick_folder(window, i18n::text("launcher.pick.game_title")) else { return };
    let refused = match picked_game(Path::new(&folder)) {
        Picked::Game(game) => {
            take_game(window, game.to_string_lossy().into_owned());
            None
        }
        Picked::PcGame => Some(game::Refused::PcGame(folder)),
        Picked::Nothing => Some(game::Refused::Nothing(folder)),
    };
    FLOW.with_borrow_mut(|f| {
        if let Some(f) = f {
            f.game.refused = refused;
        }
    });
    enter(window);
}

/// The game's program picked by hand, for a folder whose manifest is missing.
fn pick_program(window: HWND) {
    let filter = format!("{}\0*.exe\0", i18n::format("launcher.pick.game", &[&TITLE]));
    let Some(picked) = pick_file(window, &filter, i18n::text("launcher.pick.game_title")) else { return };
    take_game(window, picked);
    FLOW.with_borrow_mut(|f| {
        if let Some(f) = f {
            f.game.refused = None;
        }
    });
    enter(window);
}

/// "Start now": the shaders prepared for the choices as they stand, by the
/// job Settings' Warm runs.
fn prepare(window: HWND) {
    if busy() {
        return;
    }
    if cmac_all_made().is_some() {
        FLOW.with_borrow_mut(|f| {
            if let Some(f) = f {
                f.shaders = Shaders::Done;
            }
        });
        return;
    }
    act(window, What::Warm);
    if busy() {
        FLOW.with_borrow_mut(|f| {
            if let Some(f) = f {
                f.shaders = Shaders::Started;
            }
        });
    }
}

/// A click on one of the setup's places.
pub(super) fn click(window: HWND, id: u32) {
    // (The offer's two, on Home.)
    match id {
        OFFER_RUN => return run_again(window),
        OFFER_NO => return OFFERED.set(false),
        _ => {}
    }
    let Some(flow) = FLOW.with_borrow(Clone::clone) else { return };
    let set = |change: &dyn Fn(&mut Flow)| {
        FLOW.with_borrow_mut(|f| {
            if let Some(f) = f {
                change(f);
            }
        });
    };
    match id {
        NEXT => next(window),
        BACK => back(window),
        CLOSE if flow.again => close(window),
        OPEN => finish(window, false),
        PICK_GAME if !busy() => pick_game(window),
        PICK_PROGRAM if !busy() => pick_program(window),
        // A component's button installs it at once: the step says what it does
        // and from where.
        PARTS_INSTALL if !busy() => {
            addons::start(window, chosen(window).maker, addons::view().to_install(), false);
        }
        _ if id >= PART => {
            if let Some(package) = addons::PACKAGES.get((id - PART) as usize)
                && !busy()
            {
                addons::start(window, chosen(window).maker, vec![package.id], false);
            }
        }
        SHORTCUT => {
            let said = match settings::window_place::shortcut() {
                Ok(_) => Said { ok: true, text: t("launcher.setup.extras.shortcut_done").to_owned() },
                Err(e) => Said { ok: false, text: format!("{e:#}") },
            };
            set(&|f| f.shortcut = Some(said.clone()));
        }
        STEAM => {
            // (Done or not, it is said in the step's own row, 2026-12-22, the
            // pop-ups' merge: a reason's own paragraph follows on the line.)
            let (Ok(text) | Err(text)) = steam::add_this_launcher();
            let text = text.replace("\n\n", " ");
            let there = steam::seen() == steam::Seen::There;
            set(&|f| f.steam = Some(Said { ok: there, text: text.clone() }));
        }
        START => prepare(window),
        STOP => {
            if busy() {
                cancel();
                status(window, i18n::text("launcher.status.cancelling"));
            }
        }
        _ if id >= CHOICE => {
            let n = (id - CHOICE) as usize;
            if !busy() && n < flow.choices.len() {
                set(&|f| f.pick = n);
            }
        }
        _ if id >= LANG => {
            if let Some((tag, _)) = i18n::languages().nth((id - LANG) as usize) {
                speak(window, tag);
            }
        }
        _ if id >= GO => {
            if let Some(&step) = Step::ALL.get((id - GO) as usize)
                && step.index() <= flow.far.index()
            {
                go(window, step);
            }
        }
        _ if id >= BASE => {}
        // Ready Check's own, on "This PC".
        _ => page_checks::click(window, id, &chosen(window)),
    }
}

/// A key while the setup is open: whether it was the setup's (all are but
/// F11, so that no key reaches a page behind it, or Play). `l`: the message's,
/// whose bit 30 says that the key was held down before.
pub(super) fn keys(window: HWND, key: usize, l: LPARAM) -> bool {
    if !open() || hub::modal() || key == usize::from(VK_F11) {
        return false;
    }
    if OPENING.load(Ordering::Relaxed) != OPEN_IN {
        return true;
    }
    let held = l & (1 << 30) != 0;
    match key {
        _ if key == usize::from(VK_ESCAPE) || key == usize::from(b'Q') => {
            if !held {
                back(window);
            }
        }
        _ if key == usize::from(b'E') => {
            if !held {
                next_where_it_can(window);
            }
        }
        _ if key == usize::from(VK_RETURN) => {
            if !held && !controls::key(window, key) {
                next_where_it_can(window);
            }
        }
        _ => {
            controls::key(window, key);
        }
    }
    true
}

/// Next by a key: only where the button is there to press, and never past the
/// last step by accident (its Play is pressed, or Enter there).
fn next_where_it_can(window: HWND) {
    if kit_tables().regions().iter().any(|r| r.hit == Hit::Page(NEXT)) {
        next(window);
    }
}

// ---- The offer on Home -------------------------------------------------------

/// How high the offer's strip is, with the room over and under it.
const OFFER_H: i32 = 64;

/// Home's area less the offer's strip while it is made.
pub(super) fn offer_room(page: Page, area: Rect) -> Rect {
    if OFFERED.get() && page == Page::Home && !open() { [area[0], area[1], area[2], area[3] - OFFER_H] } else { area }
}

/// The one quiet offer to a player who had settings before: a strip under
/// Home, gone with either button and not made again.
pub(super) fn offer(ui: &mut Ui, page: Page, area: Rect) {
    if !OFFERED.get() || page != Page::Home || open() {
        return;
    }
    let at = [area[0] + kit::PAGE_PAD, area[1] + area[3] - OFFER_H + 4, area[2] - 2 * kit::PAGE_PAD, OFFER_H - 14];
    ui.card(at);
    let y = at[1] + (at[3] - kit::BUTTON_H) / 2;
    let right = at[0] + at[2] - 10;
    let left = ui.button_right(right, y, &Button::quiet(t("launcher.setup.offer.no")), OFFER_NO);
    let left = ui.button_right(left, y, &Button::secondary(t("launcher.setup.offer.run")), OFFER_RUN);
    ui.icon(Icon::Checklist, [at[0] + 14, at[1], 20, at[3]], 15, kit::ROSE);
    steps::line(ui, t("launcher.setup.offer.text"), [at[0] + 44, at[1], left - at[0] - 52, at[3] - 1], 13, 400, kit::SUBTEXT, LINE);
}

// ---- The window --------------------------------------------------------------

/// The list of steps on the left, and the bar with Back and Next.
const RAIL_W: i32 = 264;
const FOOT_H: i32 = 76;
/// A step's own room: from both sides, and the widest it gets.
const MARGIN: i32 = 44;
const MOST_W: i32 = 1040;

/// The whole window while the setup is open. (What lies over every page, a
/// question say, is drawn after it by `draw_over`.)
pub(super) fn draw(ui: &mut Ui, s: &State) {
    FLOW.with_borrow(|flow| {
        if let Some(f) = flow {
            frame(ui, s, f);
        }
    });
}

fn frame(ui: &mut Ui, s: &State, f: &Flow) {
    let (width, height) = (lw(), lh());
    // (The window is dragged by the list's empty parts, as by the left panel.
    // Not by a test's picture: the place is every thread's.)
    if !cfg!(test) {
        SIDE_NOW.store(RAIL_W, Ordering::Relaxed);
    }
    let room = [RAIL_W, 0, width - RAIL_W, height - FOOT_H];
    let w = (room[2] - 2 * MARGIN).min(MOST_W);
    let x = room[0] + (room[2] - w) / 2;
    let shown = ui.anim(page_key(), 1.0, kit::PAGE_MS);
    let slide = ((1.0 - shown) * 12.0).round() as i32;
    ui.bound(room);
    let [_, title, sub] = f.step.texts();
    let title = if f.step == Step::Ready && !f.has_game() { "launcher.setup.ready.title_no_game" } else { title };
    ui.c.text(&tf("launcher.setup.step", &[&(f.step.index() + 1), &Step::ALL.len()]), [x, 32 + slide, w, 18], 12, 700, kit::ROSE, LINE);
    steps::line(ui, t(title), [x, 50 + slide, w, 38], 26, 600, kit::INK, LINE);
    let sub = t(sub);
    let sub_h = ui.c.text_height(sub, w, 14, 400);
    ui.c.text(sub, [x, 92 + slide, w, sub_h], 14, 400, kit::SUBTEXT, DT_WORDBREAK);
    let top = 92 + sub_h + 20;
    steps::draw(ui, s, f, [x, top + slide, w, room[3] - top - 12]);
    ui.unbound();
    ui.sheet(room, NIGHT, 1.0 - shown);
    shell::window_buttons(ui);
    rail(ui, s, f, height);
    foot(ui, s, f, [RAIL_W, height - FOOT_H, width - RAIL_W, FOOT_H], x, w);
}

/// The list on the left: every step with its number, its mark once it is
/// done, and what was answered there; the ones already seen open on a click.
fn rail(ui: &mut Ui, s: &State, f: &Flow, height: i32) {
    const ROW_H: i32 = 54;
    ui.c.fill_rect_argb([0, 0, RAIL_W, height], kit::with_alpha(shell::SIDE_RGB, 1.0));
    ui.c.fill_rect_argb([RAIL_W - 1, 0, 1, height], 0x16ffffff);
    ui.c.image(assets().logo, [20, 20, 40, 40]);
    ui.c.heading("MUDSKIPPER", [70, 19, RAIL_W - 80, 24], 18, kit::INK, LINE);
    steps::line(ui, t("launcher.setup.head"), [70, 42, RAIL_W - 80, 18], 12, 600, kit::ROSE, LINE);
    let mut y = 84;
    for step in Step::ALL {
        let here = step == f.step;
        let seen = step.index() <= f.far.index();
        let at = [10, y, RAIL_W - 20, ROW_H - 4];
        let hover = if seen && !here { ui.hit(at, GO + step.index() as u32) } else { 0.0 };
        if here {
            ui.c.round_argb(at, 9, kit::with_alpha(kit::ROSE, 0.14));
            ui.c.stroke_round_argb(at, 9, 1.0, kit::with_alpha(kit::ROSE, 0.40));
        } else if hover > 0.0 {
            ui.c.round_argb(at, 9, kit::with_alpha(0xffffff, 0.07 * hover));
        }
        let answer = if seen && !here { steps::answer(step, s, f) } else { None };
        // Its mark: the number, a tick once it is behind the player, amber or
        // red where something is left there.
        let (cx, cy) = (at[0] + 22, at[1] + at[3] / 2);
        let mark = answer.as_ref().map(|(_, tone)| *tone);
        let number = (step.index() + 1).to_string();
        let number_at = [cx - 12, cy - 11, 24, 21];
        match mark {
            _ if here => {
                ui.c.gradient_h_argb([cx - 12, cy - 12, 24, 24], 12, kit::with_alpha(kit::ROSE_BRIGHT, 1.0), kit::with_alpha(kit::ORANGE, 1.0));
                ui.c.text(&number, number_at, 13, 700, kit::INK_DARK, LINE | DT_CENTER);
            }
            Some(tone) => {
                let rgb = tone.rgb();
                ui.c.circle_f(cx as f32, cy as f32, 12.0, kit::with_alpha(rgb, 0.16));
                let icon = if matches!(tone, Tone::Warn | Tone::Bad) { Icon::Warning } else { Icon::Check };
                ui.icon(icon, [cx - 12, cy - 12, 24, 24], 11, rgb);
            }
            None => {
                ui.c.ring_f(cx as f32, cy as f32, 11.5, 1.0, kit::with_alpha(kit::FAINT, 0.8));
                ui.c.text(&number, number_at, 12, 600, if seen { kit::SUBTEXT } else { kit::FAINT }, LINE | DT_CENTER);
            }
        }
        let ink = if here || seen { kit::INK } else { kit::DIM };
        let (tx, tw) = (at[0] + 44, at[2] - 54);
        let name = t(step.texts()[0]);
        match answer.filter(|(text, _)| !text.is_empty()) {
            Some((text, tone)) => {
                steps::line(ui, name, [tx, at[1] + 5, tw, 20], 14, 600, ink, LINE);
                // (An answer may be longer than the list is wide, a folder's
                // name say: cut with its dots, whole on the step itself.)
                ui.c.text(&text, [tx, at[1] + 25, tw, 18], 12, 400, if matches!(tone, Tone::Warn | Tone::Bad) { kit::AMBER } else { kit::DIM }, LINE);
            }
            None => steps::line(ui, name, [tx, at[1], tw, at[3] - 1], 14, 600, ink, LINE),
        }
        y += ROW_H;
    }
    let text = t(if f.again { "launcher.setup.foot_again" } else { "launcher.setup.foot" });
    let tw = RAIL_W - 40;
    let th = ui.c.text_height(text, tw, 12, 400);
    let mut bottom = height - 18;
    if f.again {
        let b = Button::secondary(t("launcher.setup.close")).icon(Icon::Close);
        ui.button([20, bottom - kit::BUTTON_H, tw, kit::BUTTON_H], &b, CLOSE);
        bottom -= kit::BUTTON_H + 12;
    }
    ui.c.text(text, [20, bottom - th, tw, th], 12, 400, kit::DIM, DT_WORDBREAK);
}

/// What the bar under a step offers: Next's word, whether it is the plain way
/// on (else a quieter button: something is left undone here), and a line
/// beside it that says why.
struct Way {
    next: &'static str,
    plain: bool,
    why: Option<&'static str>,
}

fn way(s: &State, f: &Flow) -> Way {
    let on = Way { next: "launcher.setup.next", plain: true, why: None };
    match f.step {
        // (A program alone is no game yet either: what is missing is said above.)
        Step::Game if f.game.place != game::Place::Whole => Way { next: "launcher.setup.later", plain: false, why: Some("launcher.setup.game.need") },
        Step::Pc if steps::report(s).checks.iter().any(|k| k.level == pcchecks::Level::Problem) => Way { next: "launcher.setup.go_on", plain: false, why: Some("launcher.setup.pc.problem") },
        Step::Parts => {
            let v = steps::parts();
            if v.known && !v.to_install().is_empty() && !addons_at_work(&v) {
                Way { next: "launcher.setup.go_on_without", plain: false, why: Some("launcher.setup.parts.missing") }
            } else {
                on
            }
        }
        Step::Shaders if f.has_game() && f.shaders != Shaders::Done && !steps::preparing(s) && !steps::all_ready(s, f) => {
            Way { next: "launcher.setup.shaders.skip", plain: false, why: Some("launcher.setup.shaders.later") }
        }
        Step::Ready if !f.has_game() => Way { next: "launcher.setup.ready.open", plain: true, why: Some("launcher.setup.ready.no_game") },
        Step::Ready if steps::preparing(s) => Way { next: "launcher.setup.ready.play_when", plain: true, why: Some("launcher.setup.ready.waiting") },
        Step::Ready => Way { next: "launcher.setup.ready.play", ..on },
        _ => on,
    }
}

/// Whether any component is being installed now.
fn addons_at_work(v: &addons::View) -> bool {
    v.recommended.iter().chain(&v.optional).any(|r| matches!(r.job, Some(addons::Job::Working(..))))
}

fn foot(ui: &mut Ui, s: &State, f: &Flow, at: Rect, x: i32, w: i32) {
    ui.c.fill_rect_argb(at, kit::with_alpha(shell::BAR_RGB, 1.0));
    ui.c.fill_rect_argb([at[0], at[1], at[2], 1], 0x1cffffff);
    let y = at[1] + (FOOT_H - 40) / 2;
    let mut left = x;
    if f.step.before().is_some() {
        let b = Button::secondary(t("launcher.setup.back")).icon(Icon::Left);
        let bw = ui.button_w(&b).max(104);
        ui.button([x, y, bw, 40], &b, BACK);
        left += bw + 20;
    }
    let way = way(s, f);
    let label = t(way.next);
    let play = f.step == Step::Ready && f.has_game();
    let b = if way.plain { Button::primary(label) } else { Button::secondary(label) };
    let b = if play { b.icon(Icon::Play) } else { b };
    let bw = ui.button_w(&b).max(if play { 190 } else { 150 });
    let mut right = x + w - bw;
    let next_at = [right, y, bw, 40];
    right -= 16;
    // (On the last step the launcher itself is the other way on.)
    if play {
        let b = Button::quiet(t("launcher.setup.ready.open"));
        let ow = ui.button_w(&b);
        ui.button([right - ow, y, ow, 40], &b, OPEN);
        right -= ow + 16;
    }
    let room = [left, y, right - left, 40];
    // The preparing goes on while the other steps are looked at.
    if steps::preparing(s) && f.step != Step::Shaders {
        steps::small_bar(ui, s, room, way.why.or(steps::locked(f.step)));
    } else if let Some(why) = way.why {
        let text = t(why);
        // (Three lines at most stand in the bar.)
        let h = ui.c.text_height(text, room[2].max(1), 12, 400);
        #[cfg(test)]
        if h > 54 || room[2] < 120 {
            tests::tight(format!("{text:?} is {h} high in {room:?}"));
        }
        let h = h.min(54);
        ui.c.text(text, [room[0], room[1] + (40 - h) / 2, room[2], h], 12, 400, kit::SUBTEXT, DT_WORDBREAK | DT_RIGHT);
    }
    // (Last: the first arrow of a keyboard or a controller lands here,
    // `controls::next`.)
    ui.button(next_at, &b, NEXT);
}
