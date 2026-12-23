//! What each step of the first setup shows (2026-12-22): one decision a
//! screen, in the kit's own widgets. Only drawing: what a click does is
//! `setup::click`'s, or the Settings page's and Ready Check's own.

use super::super::super::{CacheHealth, compile, pcchecks};
use super::super::kit::{self, BUTTON_H, Button, CHOICE_H, Icon, LINE, Row, SWITCH_H, SWITCH_W, Tone, centred, with_alpha};
use super::super::profiles::{self, Action};
use super::super::settings::{self, Id, Mine};
use super::*;

const PAD: i32 = 20;
const GAP: i32 = 14;

/// A line of text that is to fit in its room (the tests ask, in every
/// language); cut with dots where it does not.
pub(super) fn line(ui: &mut Ui, text: &str, at: Rect, size: i32, weight: i32, rgb: u32, flags: DRAW_TEXT_FORMAT) {
    #[cfg(test)]
    super::tests::fits(ui, text, at[2], size, weight);
    ui.c.text(text, at, size, weight, rgb, flags);
}

/// A paragraph at `[x, y, w]`; its height.
fn words(ui: &mut Ui, text: &str, [x, y, w]: [i32; 3], size: i32, rgb: u32) -> i32 {
    let h = ui.c.text_height(text, w, size, 400);
    ui.c.text(text, [x, y, w, h], size, 400, rgb, DT_WORDBREAK);
    h
}

pub(super) fn draw(ui: &mut Ui, s: &State, f: &Flow, at: Rect) {
    match f.step {
        Step::Language => language(ui, at),
        Step::Game => game_step(ui, f, at),
        Step::Pc => pc(ui, s, at),
        Step::Parts => parts_step(ui, at),
        Step::Picture => picture(ui, f, at),
        Step::Pad => pad(ui, s, f, at),
        Step::Extras => extras(ui, s, f, at),
        Step::Shaders => shaders(ui, s, f, at),
        Step::Ready => ready(ui, s, f, at),
    }
}

// ---- What the steps are drawn from -------------------------------------------

/// Ready Check's last look; a sample PC's in the tests, never this one's.
#[cfg(not(test))]
pub(super) fn report(_s: &State) -> pcchecks::Report {
    pcchecks::report()
}

#[cfg(test)]
pub(super) fn report(s: &State) -> pcchecks::Report {
    super::tests::report(s.choices.maker)
}

#[cfg(not(test))]
pub(super) fn parts() -> addons::View {
    addons::view()
}

#[cfg(test)]
pub(super) fn parts() -> addons::View {
    super::tests::parts()
}

/// This PC in six places: the card with its memory, its driver, the
/// processor, the memory, the screen, and the engine the card plays.
#[cfg(not(test))]
fn found_pc() -> [Option<String>; 4] {
    use mudskipper_hle::maker::{gigabytes, pc};
    let pc = pc();
    [
        pc.card.as_ref().map(|(_, name, memory)| format!("{name}  \u{b7}  {} GB", gigabytes(*memory))),
        Some(short_cpu(&pc.cpu_name)).filter(|n| !n.is_empty()),
        pc.ram.map(|ram| format!("{} GB", pcchecks::memory_gb(ram, pcchecks::fitted_memory_kb()))),
        super::super::screen().map(|(w, h, hz)| if hz > 0 { tf("launcher.found.screen_hz", &[&w, &h, &hz]) } else { format!("{w} \u{d7} {h}") }),
    ]
}

#[cfg(test)]
fn found_pc() -> [Option<String>; 4] {
    super::tests::pc()
}

/// The first version number a check's sentence names (`572.16`).
fn version_of(found: &str) -> Option<String> {
    let mut words = found.split(|c: char| !c.is_ascii_digit() && c != '.').map(|w| w.trim_matches('.'));
    words.find(|w| w.contains('.')).map(str::to_owned)
}

/// Whether the shaders are being prepared now, by the setup's own button or
/// by the launcher as it opened.
pub(super) fn preparing(s: &State) -> bool {
    !PLAYING.load(Ordering::Acquire) && (busy() || s.progress.is_some())
}

/// Whether everything the game is known to use is prepared already.
pub(super) fn all_ready(s: &State, f: &Flow) -> bool {
    f.has_game() && matches!(s.cache, CacheHealth::Warm(c) if c.used_total > 0)
}

/// Whether the preparing the player asked for ended well and left something all
/// the same: a pass that made nothing more, or found no list to go by, ends as
/// one that made everything does (`cmac::preload`). The count after it knows.
pub(super) fn partly(s: &State, f: &Flow) -> bool {
    f.shaders == Shaders::Done && s.cache != CacheHealth::Checking && !all_ready(s, f)
}

/// Why a step's choices are greyed while something runs.
pub(super) fn locked(step: Step) -> Option<&'static str> {
    matches!(step, Step::Game | Step::Picture | Step::Pad | Step::Extras).then_some("launcher.setup.busy")
}

/// The answer a step was given, for the list on the left and the last step,
/// and what it is worth.
pub(super) fn answer(step: Step, s: &State, f: &Flow) -> Option<(String, Tone)> {
    let c = &s.choices;
    Some(match step {
        Step::Language => (language_now().1.to_owned(), Tone::Good),
        Step::Game => match f.game.place {
            game::Place::None => (t("launcher.setup.answer.no_game").to_owned(), Tone::Warn),
            place => {
                let folder = Path::new(&f.game.exe).parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                (folder, if place == game::Place::Whole { Tone::Good } else { Tone::Warn })
            }
        },
        Step::Pc => {
            let r = report(s);
            let bad = |level: pcchecks::Level| r.checks.iter().filter(|k| k.level == level).count();
            let (problems, more) = (bad(pcchecks::Level::Problem), bad(pcchecks::Level::Recommended));
            if r.off || !r.looked {
                return None;
            }
            match problems + more {
                0 => (t("launcher.checks.page.good").to_owned(), Tone::Good),
                1 => (t("launcher.checks.page.attention_one").to_owned(), if problems > 0 { Tone::Bad } else { Tone::Warn }),
                n => (tf("launcher.checks.page.attention_many", &[&n]), if problems > 0 { Tone::Bad } else { Tone::Warn }),
            }
        }
        Step::Parts => {
            let v = parts();
            if !v.known {
                return None;
            }
            match v.to_install().len() {
                _ if addons_at_work(&v) => (t("launcher.setup.parts.installing").to_owned(), Tone::Busy),
                0 => (t("launcher.setup.answer.parts").to_owned(), Tone::Good),
                n => (tf("launcher.setup.parts.to_get", &[&n]), Tone::Warn),
            }
        }
        Step::Picture => (if f.card { t("launcher.setup.picture.card").to_owned() } else { profiles::in_use_now(c).0 }, Tone::Good),
        Step::Pad => (f.pad.map_or_else(|| t("launcher.setup.answer.keyboard").to_owned(), |p| pad_name(p).to_owned()), Tone::Good),
        Step::Extras => {
            let seen = looked();
            let mut done = Vec::new();
            if f.shortcut.as_ref().map_or(seen.shortcut == Some(true), |said| said.ok) {
                done.push(t("launcher.setup.extras.shortcut"));
            }
            if f.steam.as_ref().map_or(seen.steam == Some(steam::Seen::There), |said| said.ok) {
                done.push("Steam");
            }
            (if done.is_empty() { t("launcher.setup.answer.extras_none").to_owned() } else { done.join(", ") }, Tone::Good)
        }
        Step::Shaders => {
            if preparing(s) {
                (t("launcher.setup.answer.shaders_running").to_owned(), Tone::Busy)
            } else if partly(s, f) {
                (t("launcher.setup.answer.shaders_partly").to_owned(), Tone::Idle)
            } else if f.shaders == Shaders::Done || all_ready(s, f) {
                (t("launcher.setup.answer.shaders_done").to_owned(), Tone::Good)
            } else {
                (t("launcher.setup.answer.shaders_later").to_owned(), Tone::Idle)
            }
        }
        Step::Ready => return None,
    })
}

/// The launcher's language now: its tag and its own name.
fn language_now() -> (&'static str, &'static str) {
    #[cfg(not(test))]
    let tag = i18n::language();
    #[cfg(test)]
    let tag = super::tests::language();
    (tag, i18n::language_name(tag).unwrap_or(tag))
}

// ---- 1: the language ---------------------------------------------------------

fn language(ui: &mut Ui, [x, y, w, _]: Rect) {
    const CARD_H: i32 = 78;
    let cw = (w - 2 * GAP) / 3;
    let (now, _) = language_now();
    #[cfg(not(test))]
    let windows = i18n::system_language();
    #[cfg(test)]
    let windows = "en";
    let mut bottom = y;
    for (n, (tag, name)) in i18n::languages().enumerate() {
        let at = [x + (cw + GAP) * (n as i32 % 3), y + (CARD_H + GAP) * (n as i32 / 3), cw, CARD_H];
        let chosen = tag == now;
        let hover = ui.hit(at, LANG + n as u32);
        choice_card(ui, at, chosen, hover);
        let note = tag == windows;
        let top = at[1] + if note { 17 } else { 28 };
        line(ui, name, [at[0] + 56, top, cw - 72, 22], 16, 600, kit::INK, LINE);
        if note {
            line(ui, t("launcher.setup.language.windows"), [at[0] + 56, top + 23, cw - 72, 18], 12, 400, kit::DIM, LINE);
        }
        bottom = at[1] + CARD_H;
    }
    let place = format!("{} > {} > {}", t("launcher.nav.settings"), t("launcher.hub.launcher"), t("launcher.setup.again.label"));
    words(ui, &tf("launcher.setup.language.hint", &[&place]), [x, bottom + 22, w], 13, kit::DIM);
}

/// A card one of several is picked by: its ring filled where it is the one.
fn choice_card(ui: &mut Ui, at: Rect, chosen: bool, hover: f32) {
    if chosen {
        ui.c.round_argb(at, kit::RADIUS, with_alpha(kit::ROSE, 0.13 + 0.05 * hover));
        ui.c.stroke_round_argb(at, kit::RADIUS, 1.5, with_alpha(kit::ROSE_BRIGHT, 0.85));
    } else {
        ui.c.round_argb(at, kit::RADIUS, kit::mix(kit::CARD_ARGB, 0x1cffffff, hover));
        ui.c.stroke_round_argb(at, kit::RADIUS, 1.0, kit::mix(kit::CARD_EDGE_ARGB, 0x48ffffff, hover));
    }
    let (cx, cy) = ((at[0] + 29) as f32, (at[1] + at[3] / 2) as f32);
    ui.c.ring_f(cx, cy, 9.0, 1.5, if chosen { with_alpha(kit::ROSE_BRIGHT, 1.0) } else { with_alpha(kit::DIM, 0.9) });
    if chosen {
        ui.c.circle_f(cx, cy, 5.0, with_alpha(kit::ROSE_BRIGHT, 1.0));
    }
}

// ---- 2: the game -------------------------------------------------------------

fn game_step(ui: &mut Ui, f: &Flow, [x, y, w, _]: Rect) {
    let on = !busy();
    let mut at = y;
    // A folder just picked that is not the game's: said first.
    if let Some(refused) = &f.game.refused {
        let (text, by_hand) = match refused {
            game::Refused::PcGame(folder) => (tf("launcher.pick.pc_game", &[folder]), false),
            game::Refused::Nothing(folder) => (tf("launcher.setup.game.no_game", &[folder]), true),
        };
        let b = Button::link(t("launcher.setup.game.by_hand")).enabled(on);
        let text_w = w - 76;
        let th = ui.c.text_height(&text, text_w, 13, 400);
        let h = 16 + th + if by_hand { 8 + 26 } else { 0 } + 16;
        ui.banner([x, at, w, h], Tone::Warn);
        ui.icon(Icon::Warning, [x + 18, at + 14, 24, 22], 16, kit::AMBER);
        ui.c.text(&text, [x + 54, at + 16, text_w, th], 13, 400, kit::INK, DT_WORDBREAK);
        if by_hand {
            let bw = ui.button_w(&b);
            ui.button([x + 54, at + 16 + th + 8, bw, 26], &b, PICK_PROGRAM);
        }
        at += h + GAP;
    }
    match f.game.place {
        game::Place::None => {
            const H: i32 = 270;
            ui.empty([x, at, w, H - 44], Icon::Folder, t("launcher.setup.game.none"), t("launcher.setup.game.none_text"));
            let b = Button::primary(t("launcher.setup.game.pick")).icon(Icon::Folder).enabled(on);
            let bw = ui.button_w(&b).max(200);
            ui.button([x + (w - bw) / 2, at + H - 24, bw, 40], &b, PICK_GAME);
        }
        place => {
            let whole = place == game::Place::Whole;
            let tone = if whole { Tone::Good } else { Tone::Warn };
            let folder = Path::new(&f.game.exe).parent().map(|p| p.display().to_string()).unwrap_or_default();
            let b = Button::secondary(t("launcher.setup.game.change")).icon(Icon::Folder).enabled(on);
            let bw = ui.button_w(&b);
            let text_w = w - 2 * PAD - 44 - bw - 16;
            let alone_h = if whole { 0 } else { ui.c.text_height(t("launcher.setup.game.alone"), w - 2 * PAD - 44, 13, 400) + 10 };
            let head_h = 18 + 48 + alone_h + 12;
            // The version the program itself says it is.
            let (made_for, name, text) = match &f.game.build {
                game::Build::MadeFor => (true, tf("launcher.setup.game.version", &[&game::MADE_FOR.2]), t("launcher.setup.game.made_for").to_owned()),
                game::Build::Other(Some(v)) => (false, tf("launcher.setup.game.version", &[v]), tf("launcher.setup.game.other", &[&game::MADE_FOR.2])),
                game::Build::Other(None) | game::Build::Unknown => (false, t("launcher.setup.game.version_unknown").to_owned(), tf("launcher.setup.game.other", &[&game::MADE_FOR.2])),
            };
            let row = Row::new(&name).text(&text).dot(if made_for { Tone::Good } else { Tone::Warn }, false).last();
            let rw = w - 2 * PAD;
            let total = head_h + ui.row_h(rw, &row) + 6;
            ui.card([x, at, w, total]);
            let (cx, cy) = (x + PAD + 14, at + 18 + 22);
            ui.c.circle_f(cx as f32, cy as f32, 16.0, with_alpha(tone.rgb(), 0.16));
            ui.icon(if whole { Icon::Check } else { Icon::Warning }, [cx - 16, cy - 16, 32, 32], 15, tone.rgb());
            let title = t(if whole { "launcher.setup.game.found" } else { "launcher.setup.game.alone_title" });
            line(ui, title, [x + PAD + 44, at + 18, text_w, 24], 16, 600, kit::INK, LINE);
            ui.c.mono(&folder, [x + PAD + 44, at + 43, text_w, 20], 12, kit::SUBTEXT, LINE);
            ui.button([x + w - PAD - bw, at + 22, bw, BUTTON_H], &b, PICK_GAME);
            if !whole {
                words(ui, t("launcher.setup.game.alone"), [x + PAD + 44, at + 72, w - 2 * PAD - 44], 13, kit::AMBER);
            }
            ui.hairline(x + PAD, at + head_h - 1, rw);
            ui.row(x + PAD, at + head_h, rw, &row);
        }
    }
}

// ---- 3: this PC --------------------------------------------------------------

fn pc(ui: &mut Ui, s: &State, [x, y, w, h]: Rect) {
    const CELL_H: i32 = 54;
    let r = report(s);
    let driver = r.checks.iter().find(|k| k.id == pcchecks::Id::Driver);
    let version = driver.and_then(|k| version_of(&k.found));
    let driver_ink = if driver.is_some_and(|k| k.level > pcchecks::Level::Info) { kit::AMBER } else { kit::INK };
    let [card, processor, memory, screen] = found_pc();
    let none = || (t("launcher.found.none").to_owned(), kit::AMBER);
    let or_dash = |v: Option<String>| v.map_or_else(|| ("\u{2013}".to_owned(), kit::DIM), |v| (v, kit::INK));
    let cells = [
        ("launcher.row.graphics_card", card.map_or_else(none, |c| (c, kit::INK))),
        ("launcher.setup.pc.driver", version.map_or_else(|| ("\u{2013}".to_owned(), kit::DIM), |v| (v, driver_ink))),
        ("launcher.ready.engine", (t(if cmac::chosen(&s.choices) { "launcher.engine.nvidia" } else { "launcher.engine.amd" }).to_owned(), kit::ROSE)),
        ("launcher.row.processor", or_dash(processor)),
        ("launcher.row.memory", or_dash(memory)),
        ("launcher.row.screen", or_dash(screen)),
    ];
    let card_h = 2 * CELL_H + 16;
    ui.card([x, y, w, card_h]);
    let widths = [w * 44 / 100, w * 28 / 100, w * 28 / 100];
    for (n, (name, (value, ink))) in cells.into_iter().enumerate() {
        let (col, row) = (n % 3, n as i32 / 3);
        let cx = x + PAD + widths[..col].iter().sum::<i32>();
        let cy = y + 8 + CELL_H * row;
        let cw = widths[col] - PAD - 4;
        line(ui, t(name), [cx, cy + 6, cw, 18], 12, 400, kit::DIM, LINE);
        ui.c.text(&value, [cx, cy + 24, cw, 22], 14, 600, ink, LINE);
    }
    let view = [x, y + card_h + GAP, w + 14, h - card_h - GAP];
    let top = ui.scroll_begin("setup.pc", view);
    let height = page_checks::pc_card(ui, x, top, w, &r);
    ui.scroll_end(height + 4);
}

// ---- 4: the components -------------------------------------------------------

fn parts_step(ui: &mut Ui, [x, y, w, h]: Rect) {
    let v = parts();
    let working = addons_at_work(&v);
    let missing = v.to_install().len();
    let failed = v.recommended.iter().any(|r| matches!(r.job, Some(addons::Job::Failed(_))));
    let view = [x, y, w + 14, h];
    let top = ui.scroll_begin("setup.parts", view);
    let rw = w - 2 * PAD;
    let locked = busy() || v.looking || addons::busy();
    let install = tf("launcher.setup.parts.install_all", &[&missing]);
    let b = Button::primary(&install).icon(Icon::Add).enabled(!locked);
    let bw = if missing > 0 && !working { ui.button_w(&b) + 16 } else { 0 };
    let (text, tone) = if !v.known {
        (t("launcher.setup.parts.looking").to_owned(), Tone::Busy)
    } else if working {
        (t("launcher.setup.parts.installing_text").to_owned(), Tone::Accent)
    } else if missing == 0 {
        (t("launcher.setup.parts.all_there").to_owned(), Tone::Good)
    } else if failed {
        (t("launcher.setup.parts.failed").to_owned(), Tone::Bad)
    } else {
        (tf("launcher.setup.parts.to_get", &[&missing]), Tone::Warn)
    };
    let text_w = rw - 24 - bw;
    let text_h = ui.c.text_height(&text, text_w, 14, 600);
    let head_h = (18 + text_h + 18).max(18 + BUTTON_H + 18);
    let rows_h: i32 = v.recommended.iter().map(|r| ui.row_h(rw, &component_row(r, &component_line(r)))).sum();
    let total = head_h + rows_h + if v.recommended.is_empty() { 0 } else { 6 };
    ui.card([x, top, w, total]);
    ui.dot(x + PAD + 6, top + head_h / 2, tone, working);
    ui.c.text(&text, [x + PAD + 24, top + (head_h - text_h) / 2, text_w, text_h], 14, 600, kit::INK, DT_WORDBREAK);
    if bw > 0 {
        ui.button([x + w - PAD - bw + 16, top + (head_h - BUTTON_H) / 2, bw - 16, BUTTON_H], &b, PARTS_INSTALL);
    }
    let mut at = top + head_h;
    if !v.recommended.is_empty() {
        ui.hairline(x + PAD, at - 1, rw);
    }
    let count = v.recommended.len();
    for (n, r) in v.recommended.iter().enumerate() {
        let text = component_line(r);
        let row = component_row(r, &text);
        let placed = ui.row(x + PAD, at, rw, &if n + 1 == count { row.last() } else { row });
        at += placed.h;
        if let Some(addons::Job::Working(done, total)) = &r.job {
            ui.progress(centred(placed.right, COMPONENT_W, 6), total.map(|t| *done as f32 / t.max(1) as f32), false);
        } else if r.status != addons::Status::Verified {
            let index = addons::PACKAGES.iter().position(|p| p.id == r.id).unwrap_or(0) as u32;
            let b = match r.status {
                addons::Status::NeedsRepair => Button::secondary(t("launcher.setup.parts.repair")).icon(Icon::Repair),
                _ => Button::secondary(t("launcher.setup.parts.install")).icon(Icon::Add),
            };
            let bw = ui.button_w(&b);
            ui.button(centred(placed.right, bw, BUTTON_H), &b.enabled(!locked), PART + index);
        }
    }
    at = top + total + 14;
    if !v.optional.is_empty() {
        at += words(ui, &tf("launcher.setup.parts.optional", &[&t("launcher.nav.checks")]), [x, at, w], 13, kit::DIM);
    }
    ui.scroll_end(at - top + 4);
}

/// The room for a component's button or its bar.
const COMPONENT_W: i32 = 180;

/// A component's row, as Ready Check has it, less its Remove: nothing is
/// taken out in a first setup.
fn component_row<'a>(r: &'a addons::Row, text: &'a str) -> Row<'a> {
    let (tone, moves) = match (&r.job, r.status) {
        (Some(addons::Job::Working(..)), _) => (Tone::Busy, true),
        (Some(addons::Job::Failed(_)), _) => (Tone::Bad, false),
        (_, addons::Status::Verified) => (Tone::Good, false),
        (_, addons::Status::NeedsRepair) => (Tone::Warn, false),
        (_, addons::Status::Missing) => (Tone::Idle, false),
    };
    Row::new(r.title).text(text).dot(tone, moves).tag(r.word(), tone).right(COMPONENT_W)
}

/// What a component is, or why its last job failed.
fn component_line(r: &addons::Row) -> String {
    match &r.job {
        Some(addons::Job::Failed(why)) => tf("launcher.setup.parts.why", &[why]),
        _ => r.detail.to_string(),
    }
}

// ---- 5: the picture ----------------------------------------------------------

fn picture(ui: &mut Ui, f: &Flow, [x, y, w, h]: Rect) {
    let on = !busy();
    let side_w = w * 40 / 100;
    let list_w = w - side_w - 26;
    let view = [x, y, list_w + 14, h];
    let top = ui.scroll_begin("setup.picture", view);
    let mut at = top;
    for (n, c) in f.choices.iter().enumerate() {
        let text_w = list_w - 56 - 18;
        let text_h = if c.text.is_empty() { 0 } else { ui.c.text_height(&c.text, text_w, 13, 400) };
        let card_h = 14 + 22 + if text_h > 0 { text_h + 3 } else { 0 } + 14;
        let card = [x, at, list_w, card_h];
        let chosen = n == f.pick;
        let hover = if on { ui.hit(card, CHOICE + n as u32) } else { 0.0 };
        if ui.visible(at, card_h) {
            choice_card(ui, card, chosen, hover);
            let ink = if on || chosen { kit::INK } else { kit::DIM };
            let title_w = ui.c.text_width(&c.title, 15, 600).min(text_w);
            ui.c.text(&c.title, [x + 56, at + 13, title_w + 2, 22], 15, 600, ink, LINE);
            if c.advised {
                let word = t("launcher.checks.level.recommended");
                let tx = x + 56 + title_w + 12;
                if tx + ui.tag_w(word) <= x + list_w - 12 {
                    ui.tag(tx, at + 14, word, Tone::Good);
                }
            }
            if text_h > 0 {
                ui.c.text(&c.text, [x + 56, at + 38, text_w, text_h], 13, 400, kit::SUBTEXT, DT_WORDBREAK);
            }
        }
        at += card_h + 10;
    }
    ui.scroll_end(at - 10 - top);

    // What the one picked sets, beside the list.
    const ROW_H: i32 = 29;
    let Some(c) = f.choices.get(f.pick) else { return };
    let sx = x + w - side_w;
    let inner = side_w - 2 * PAD;
    let note = c.generated.then(|| t("launcher.setup.picture.generated"));
    let note_h = note.map_or(0, |n| ui.c.text_height(n, inner, 12, 400) + 14);
    let card_h = 12 + 34 + 6 + ROW_H * c.sets.len() as i32 + note_h + 14;
    ui.card([sx, y, side_w, card_h]);
    let mut at = y + 12;
    at += ui.section(sx + PAD, at, inner, t("launcher.setup.picture.sets")) + 6;
    for (n, (name, value, rgb)) in c.sets.iter().enumerate() {
        if n > 0 {
            ui.hairline(sx + PAD, at, inner);
        }
        let name_w = ui.c.text_width(name, 13, 400);
        ui.c.text(name, [sx + PAD, at, name_w + 2, ROW_H], 13, 400, kit::SUBTEXT, LINE);
        ui.c.text(value, [sx + PAD + name_w + 12, at, inner - name_w - 12, ROW_H], 13, 600, *rgb, LINE | DT_RIGHT);
        at += ROW_H;
    }
    if let Some(note) = note {
        words(ui, note, [sx + PAD, at + 12, inner], 12, kit::DIM);
    }
}

// ---- 6: the controller -------------------------------------------------------

fn pad_name(pad: pads::Pad) -> &'static str {
    match pad {
        pads::Pad::DualSense => "DualSense",
        pads::Pad::DualSenseEdge => "DualSense Edge",
        pads::Pad::DualShock4 => "DualShock 4",
        pads::Pad::Xbox => t("launcher.setup.pad.xbox"),
        pads::Pad::Other => t("launcher.setup.pad.other"),
    }
}

/// A choice of the Settings page as a row here: its name and its sentence in
/// the player's language, its values as that page has them.
#[derive(Clone, Copy)]
struct Setting {
    id: Id,
    name: &'static str,
    text: &'static str,
    /// The first value's word, where that page has it in English alone.
    first: Option<&'static str>,
}

/// How a setting's values are picked, and how wide that is.
enum Control {
    Switch,
    Beside(i32),
    Stepper(i32),
}

impl Control {
    fn w(&self) -> i32 {
        match self {
            Control::Switch => SWITCH_W,
            Control::Beside(w) | Control::Stepper(w) => *w,
        }
    }
}

impl Setting {
    const fn new(id: Id, name: &'static str, text: &'static str) -> Setting {
        Setting { id, name, text, first: None }
    }

    /// Its values, the one chosen, and the control for a row `w` wide.
    fn values(&self, ui: &Ui, c: &Choices, w: i32) -> (Vec<String>, usize, Control) {
        let (mut values, chosen) = settings::catalog::options(self.id, c);
        if let (Some(first), Some(v)) = (self.first, values.first_mut()) {
            *v = t(first).to_owned();
        }
        let labels: Vec<&str> = values.iter().map(String::as_str).collect();
        let beside = ui.segmented_w(&labels);
        let control = if matches!(self.id, Id::Mine(Mine::Minimise | Mine::Remember)) {
            Control::Switch
        } else if labels.len() <= 4 && beside <= w / 2 {
            Control::Beside(beside)
        } else {
            let widest = labels.iter().map(|v| ui.c.text_width(v, 13, 600)).max().unwrap_or(0);
            Control::Stepper((widest + 2 * CHOICE_H + 24).clamp(200, 330))
        };
        (values, chosen, control)
    }

    fn row(&self, control: &Control) -> Row<'static> {
        Row::new(t(self.name)).text(t(self.text)).right(control.w())
    }

    fn h(&self, ui: &Ui, c: &Choices, w: i32) -> i32 {
        ui.row_h(w, &self.row(&self.values(ui, c, w).2))
    }

    /// The row at `[x, y, w]`; its height.
    fn draw(&self, ui: &mut Ui, c: &Choices, [x, y, w]: [i32; 3], last: bool) -> i32 {
        let (values, chosen, control) = self.values(ui, c, w);
        let on = !busy();
        let id = self.id;
        let pick = |n: usize| Hit::Own(profiles::own(Action::Choose(id, n as u16)));
        let row = self.row(&control);
        let placed = ui.row(x, y, w, &if last { row.last() } else { row });
        match control {
            Control::Switch => ui.switch(centred(placed.right, SWITCH_W, SWITCH_H), chosen == 1, on, pick(usize::from(chosen == 0))),
            Control::Beside(cw) => {
                let labels: Vec<&str> = values.iter().map(String::as_str).collect();
                ui.segmented(centred(placed.right, cw, CHOICE_H), &labels, chosen, on, pick);
            }
            Control::Stepper(cw) => {
                let n = values.len().max(1);
                ui.stepper(centred(placed.right, cw, CHOICE_H), values.get(chosen).map_or("", String::as_str), on, pick((chosen + n - 1) % n), pick((chosen + 1) % n));
            }
        }
        placed.h
    }
}

fn pad(ui: &mut Ui, s: &State, f: &Flow, [x, y, w, h]: Rect) {
    let c = &s.choices;
    let nvidia = cmac::chosen(c);
    let (title, text, tone) = match f.pad {
        None => (t("launcher.setup.pad.none").to_owned(), t("launcher.setup.pad.none_text"), Tone::Idle),
        Some(p) if p.has_triggers() => (tf("launcher.setup.pad.seen", &[&pad_name(p)]), t("launcher.setup.pad.seen_dualsense"), Tone::Good),
        Some(p) => (tf("launcher.setup.pad.seen", &[&pad_name(p)]), t("launcher.setup.pad.seen_text"), Tone::Good),
    };
    let text_w = w - 76 - PAD;
    let text_h = ui.c.text_height(text, text_w, 13, 400);
    let head_h = 18 + 24 + text_h + 18;
    if tone == Tone::Good { ui.banner([x, y, w, head_h], tone) } else { ui.card([x, y, w, head_h]) }
    ui.icon(Icon::Game, [x + 18, y, 40, head_h], 24, if tone == Tone::Good { kit::TEAL } else { kit::DIM });
    line(ui, &title, [x + 76, y + 16, text_w, 24], 16, 600, kit::INK, LINE);
    ui.c.text(text, [x + 76, y + 42, text_w, text_h], 13, 400, kit::SUBTEXT, DT_WORDBREAK);

    let key = |nv: &'static str, amd: &'static str| Id::Key(if nvidia { nv } else { amd });
    let prompts = Setting::new(key("CMAC_PROMPTS", "MUD_PROMPTS"), "launcher.hub.prompts", "launcher.setup.pad.prompts_text");
    let mut rows = vec![Setting { first: Some("launcher.setup.pad.auto"), ..prompts }];
    if f.pad.is_some_and(pads::Pad::has_triggers) {
        if nvidia {
            rows.push(Setting::new(Id::Key("CMAC_DS_TRIGGER_STRENGTH"), "look.start.ds_trigger_strength.label", "launcher.setup.pad.triggers_text"));
            rows.push(Setting::new(Id::Key("CMAC_DS_TRIGGER_RUMBLE"), "look.start.ds_trigger_rumble.label", "launcher.setup.pad.rumble_text"));
        } else {
            rows.push(Setting::new(Id::Key("MUD_DS_TRIGGERS"), "look.start.ds_triggers.label", "launcher.setup.pad.triggers_text"));
        }
    }
    if f.pad.is_some_and(pads::Pad::has_light) {
        rows.push(Setting::new(key("CMAC_DS_LIGHTBAR", "MUD_DS_LIGHTBAR"), "launcher.setup.pad.light", "launcher.setup.pad.light_text"));
    }
    let view = [x, y + head_h + GAP, w + 14, h - head_h - GAP];
    let top = ui.scroll_begin("setup.pad", view);
    let rw = w - 2 * PAD;
    let rows_h: i32 = rows.iter().map(|r| r.h(ui, c, rw)).sum();
    ui.card([x, top, w, rows_h + 8]);
    let mut at = top + 4;
    for (n, r) in rows.iter().enumerate() {
        at += r.draw(ui, c, [x + PAD, at, rw], n + 1 == rows.len());
    }
    ui.scroll_end(rows_h + 12);
}

// ---- 7: the extras -----------------------------------------------------------

fn extras(ui: &mut Ui, s: &State, f: &Flow, [x, y, w, h]: Rect) {
    let c = &s.choices;
    let seen = looked();
    let rw = w - 2 * PAD;
    let view = [x, y, w + 14, h];
    let top = ui.scroll_begin("setup.extras", view);

    // The two that are done once, with what came of them.
    let shortcut_there = f.shortcut.as_ref().map_or(seen.shortcut == Some(true), |said| said.ok);
    let shortcut_text = f.shortcut.as_ref().filter(|said| !said.ok).map_or_else(|| t("launcher.setup.extras.shortcut_text").to_owned(), |said| said.text.clone());
    let steam_there = f.steam.as_ref().map_or(seen.steam == Some(steam::Seen::There), |said| said.ok);
    let steam_text = match (&f.steam, seen.steam) {
        (Some(said), _) => said.text.clone(),
        (None, Some(steam::Seen::NoSteam)) => t("launcher.steam.not_found").to_owned(),
        (None, Some(steam::Seen::There)) => t("launcher.steam.already").to_owned(),
        (None, _) => t("launcher.steam.help").to_owned(),
    };
    let no_steam = f.steam.is_none() && seen.steam == Some(steam::Seen::NoSteam);
    let make = Button::secondary(t("launcher.setup.extras.shortcut_button"));
    let add = Button::secondary(t("launcher.steam.button")).enabled(!no_steam);
    let bw = ui.button_w(&make).max(ui.button_w(&add)).max(132);
    let done = t("launcher.setup.extras.done");
    let once = [
        (t("launcher.setup.extras.shortcut"), shortcut_text, shortcut_there, make, SHORTCUT, f.shortcut.as_ref().is_some_and(|said| !said.ok)),
        (t("launcher.steam.label"), steam_text, steam_there, add, STEAM, f.steam.as_ref().is_some_and(|said| !said.ok)),
    ];
    let set = [
        Setting::new(Id::Mine(Mine::Skin), "launcher.hub.theme", "launcher.setup.extras.theme_text"),
        Setting::new(Id::Mine(Mine::Minimise), "launcher.hub.minimise", "launcher.setup.extras.minimise_text"),
        Setting::new(Id::Mine(Mine::Remember), "launcher.setup.extras.remember", "launcher.setup.extras.remember_text"),
    ];
    let own = [What::ThemeTune, What::ImportSave];
    let once_h: i32 = once.iter().map(|(name, text, ..)| ui.row_h(rw, &Row::new(name).text(text).right(bw))).sum();
    let set_h: i32 = set.iter().map(|r| r.h(ui, c, rw)).sum();
    let own_h: i32 = own.iter().map(|what| ui.row_h(rw, &Row::new("").text(what_text(*what)).right(SWITCH_W))).sum();

    ui.card([x, top, w, once_h + 8]);
    let mut at = top + 4;
    for (n, (name, text, there, button, id, failed)) in once.iter().enumerate() {
        let mut row = Row::new(name).text(text).right(bw);
        if *there {
            row = row.tag(done, Tone::Good);
        } else if *failed {
            row = row.dot(Tone::Warn, false);
        }
        let placed = ui.row(x + PAD, at, rw, &if n == 1 { row.last() } else { row });
        if !there {
            ui.button(centred(placed.right, bw, BUTTON_H), button, *id);
        }
        at += placed.h;
    }
    at = top + once_h + 8 + GAP;
    ui.card([x, at, w, set_h + own_h + 8]);
    at += 4;
    for r in &set {
        at += r.draw(ui, c, [x + PAD, at, rw], false);
    }
    for (n, what) in own.into_iter().enumerate() {
        let row = Row::new(what_name(what)).text(what_text(what)).right(SWITCH_W);
        let placed = ui.row(x + PAD, at, rw, &if n == 1 { row.last() } else { row });
        let is_on = switch_of(what, &mut c.clone()).is_some_and(|b| *b);
        ui.switch(centred(placed.right, SWITCH_W, SWITCH_H), is_on, !busy(), Own::Toggle(what));
        at += placed.h;
    }
    ui.scroll_end(at + 8 - top);
}

/// A switch of the launcher's own rows in the setup's language (`lang::label`
/// and `short` have them for the window's).
fn what_name(what: What) -> &'static str {
    t(if what == What::ThemeTune { "launcher.theme_tune.label" } else { "launcher.import_save.label" })
}

fn what_text(what: What) -> &'static str {
    t(if what == What::ThemeTune { "launcher.theme_tune.short" } else { "launcher.import_save.short" })
}

// ---- 8: the shaders ----------------------------------------------------------

/// `seconds` in the player's words, whole minutes up.
fn length(seconds: f64) -> String {
    let minutes = (seconds / 60.0).ceil().max(1.0) as u64;
    if minutes < 60 { tf("launcher.setup.time.minutes", &[&minutes]) } else { tf("launcher.setup.time.hours", &[&(minutes / 60), &(minutes % 60)]) }
}

/// How long the preparing takes on this PC, in a sentence.
fn how_long(s: &State) -> String {
    let time = if cmac::chosen(&s.choices) {
        looked().time
    } else {
        // (Mudskipper's engine keeps what it used and what is missing: the
        // rate this PC made them at, or another PC's scaled to its threads.)
        match s.cache {
            CacheHealth::NeedsWork(c) | CacheHealth::Warm(c) if c.known_missing > 0 => {
                let (rate, _) = home().map_or((1.0, false), |h| compile::rate(&h, compile::Engine::Mudskipper));
                Some(Time { seconds: compile::minutes(c.known_missing as u64, rate) * 60.0, counted: true })
            }
            _ => None,
        }
    };
    match time.filter(|t| t.seconds >= 1.0) {
        Some(Time { seconds, counted: true }) => tf("launcher.setup.shaders.time", &[&length(seconds)]),
        Some(Time { seconds, counted: false }) => tf("launcher.setup.shaders.time_first", &[&length(seconds)]),
        None => t("launcher.setup.shaders.time_unknown").to_owned(),
    }
}

/// The running job's bar, the same as the bottom bar's (one bar for the whole
/// job, `Ui::glide`): how far it is, in words too, and whether it is done.
fn job(ui: &mut Ui, s: &State) -> (Option<f32>, String, bool, String) {
    let key = kit::key("job-progress", 0);
    let Some(p) = &s.progress else {
        if !busy() {
            ui.glide_end(key);
        }
        return (None, t("launcher.ready.working").to_owned(), false, String::new());
    };
    let count = (p.total > 0).then(|| p.done.min(p.total) as f32 / p.total as f32);
    let bar = ui.glide(key, kit::Fed { step: p.step, steps: p.steps, count });
    let done = bar.done();
    let ratio = (count.is_some() || bar.shown > 0.0).then_some(bar.shown);
    let percent = ratio.map_or_else(|| t("launcher.ready.working").to_owned(), |r| format!("{}%", (r * 100.0 + 1e-3).floor() as u32));
    let still = if done { 0 } else { bar.still(ui.now()) };
    (ratio, percent, done, shell::under_bar(&p.title, &p.detail, bar.stands(), still))
}

/// The preparing while another step is open, in the bar under it.
pub(super) fn small_bar(ui: &mut Ui, s: &State, [x, y, w, h]: Rect, note: Option<&'static str>) {
    if w < 160 {
        return;
    }
    let (ratio, percent, done, _) = job(ui, s);
    let top = y + (h - if note.is_some() { 48 } else { 32 }) / 2;
    line(ui, t("launcher.setup.answer.shaders_running"), [x, top, w - 90, 18], 12, 600, kit::INK, LINE);
    ui.c.text(&percent, [x + w - 90, top, 90, 18], 12, 700, if done { kit::TEAL } else { kit::ROSE_BRIGHT }, LINE | DT_RIGHT);
    ui.progress([x, top + 21, w, 6], ratio, done);
    if let Some(note) = note {
        line(ui, t(note), [x, top + 30, w, 18], 12, 400, kit::DIM, LINE);
    }
}

fn shaders(ui: &mut Ui, s: &State, f: &Flow, [x, y, w, _]: Rect) {
    let inner = w - 2 * PAD;
    if !f.has_game() {
        ui.empty([x, y, w, 226], Icon::Folder, t("launcher.setup.shaders.needs_game"), t("launcher.setup.shaders.needs_game_text"));
        let b = Button::secondary(t("launcher.setup.game.pick")).icon(Icon::Folder);
        let bw = ui.button_w(&b).max(200);
        ui.button([x + (w - bw) / 2, y + 246, bw, 40], &b, GO + Step::Game.index() as u32);
        return;
    }
    let mut at = y;
    if preparing(s) {
        let (ratio, percent, done, under) = job(ui, s);
        ui.card([x, at, w, 152]);
        let step = s.progress.as_ref().map(|p| if p.steps > 1 { tf("launcher.bar.step", &[&p.step, &p.steps, &p.title]) } else { p.title.clone() });
        ui.dot(x + PAD + 6, at + 30, Tone::Accent, true);
        ui.c.text(step.as_deref().unwrap_or(t("launcher.ready.working")), [x + PAD + 22, at + 18, inner - 122, 24], 15, 600, kit::INK, LINE);
        ui.c.text(&percent, [x + w - PAD - 100, at + 18, 100, 24], 16, 700, if done { kit::TEAL } else { kit::ROSE_BRIGHT }, LINE | DT_RIGHT);
        ui.progress([x + PAD, at + 54, inner, 10], ratio, done);
        ui.c.text(&under, [x + PAD, at + 72, inner, 20], 13, 400, kit::SUBTEXT, LINE);
        // (Away from where "Start now" stood: a second press lands on nothing.)
        let b = Button::quiet(t("launcher.setup.shaders.stop")).icon(Icon::Cancel);
        let bw = ui.button_w(&b);
        ui.button([x + w - PAD - bw, at + 104, bw, BUTTON_H], &b, STOP);
        at += 152 + 16;
        words(ui, t("launcher.setup.shaders.meanwhile"), [x, at, w], 13, kit::SUBTEXT);
        return;
    }
    let partly = partly(s, f);
    if !partly && (f.shaders == Shaders::Done || all_ready(s, f)) {
        let text = t("launcher.setup.shaders.done_text");
        let th = ui.c.text_height(text, inner - 56, 13, 400);
        let h = 20 + 26 + th + 20;
        ui.banner([x, at, w, h], Tone::Good);
        ui.icon(Icon::Check, [x + 18, at, 36, h], 20, kit::TEAL);
        line(ui, t("launcher.setup.shaders.done"), [x + 68, at + 18, w - 68 - PAD, 24], 16, 600, kit::INK, LINE);
        ui.c.text(text, [x + 68, at + 46, inner - 56, th], 13, 400, kit::SUBTEXT, DT_WORDBREAK);
        return;
    }
    if let Some((text, tone)) = match f.shaders {
        Shaders::Stopped => Some((t("launcher.setup.shaders.stopped"), Tone::Warn)),
        Shaders::Failed => Some((t("launcher.setup.shaders.failed"), Tone::Bad)),
        Shaders::Done if partly => Some((t("launcher.setup.shaders.partly"), Tone::Warn)),
        _ => None,
    } {
        let th = ui.c.text_height(text, inner - 40, 13, 400);
        ui.banner([x, at, w, th + 28], tone);
        ui.icon(Icon::Warning, [x + 16, at, 28, th + 28], 15, tone.rgb());
        ui.c.text(text, [x + 56, at + 14, inner - 40, th], 13, 400, kit::INK, DT_WORDBREAK);
        at += th + 28 + GAP;
    }
    let time = how_long(s);
    let play = t("launcher.setup.shaders.play");
    let b = Button::primary(t("launcher.setup.shaders.start")).icon(Icon::Bolt).enabled(!busy());
    let bw = ui.button_w(&b).max(170);
    let text_w = inner - 56 - bw - 24;
    let time_h = ui.c.text_height(&time, text_w, 16, 600);
    let play_h = ui.c.text_height(play, text_w, 13, 400);
    let h = (22 + time_h + 8 + play_h + 22).max(96);
    ui.card([x, at, w, h]);
    let (cx, cy) = (x + PAD + 20, at + h / 2);
    ui.c.circle_f(cx as f32, cy as f32, 22.0, with_alpha(kit::ROSE, 0.12));
    ui.icon(Icon::Clock, [cx - 22, cy - 22, 44, 44], 20, kit::ROSE);
    let top = at + (h - time_h - 8 - play_h) / 2;
    ui.c.text(&time, [x + PAD + 56, top, text_w, time_h], 16, 600, kit::INK, DT_WORDBREAK);
    ui.c.text(play, [x + PAD + 56, top + time_h + 8, text_w, play_h], 13, 400, kit::SUBTEXT, DT_WORDBREAK);
    ui.button([x + w - PAD - bw, at + (h - 44) / 2, bw, 44], &b, START);
}

// ---- 9: ready ----------------------------------------------------------------

fn ready(ui: &mut Ui, s: &State, f: &Flow, [x, y, w, h]: Rect) {
    const ROW_H: i32 = 48;
    let steps = &Step::ALL[..Step::ALL.len() - 1];
    let view = [x, y, w + 14, h];
    let top = ui.scroll_begin("setup.ready", view);
    ui.card([x, top, w, ROW_H * steps.len() as i32 + 8]);
    let names = steps.iter().map(|step| ui.c.text_width(t(step.texts()[0]), 14, 600)).max().unwrap_or(0) + 28;
    let change = Button::link(t("launcher.setup.ready.change"));
    let bw = ui.button_w(&change);
    let mut at = top + 4;
    for (n, step) in steps.iter().enumerate() {
        let (text, tone) = answer(*step, s, f).unwrap_or_else(|| (t("launcher.setup.answer.not_looked").to_owned(), Tone::Idle));
        ui.dot(x + PAD + 6, at + ROW_H / 2, tone, false);
        line(ui, t(step.texts()[0]), [x + PAD + 26, at, names, ROW_H - 1], 14, 600, kit::INK, LINE);
        let ink = if matches!(tone, Tone::Warn | Tone::Bad) { kit::AMBER } else { kit::SUBTEXT };
        let from = x + PAD + 26 + names;
        ui.c.text(&text, [from, at, x + w - PAD - bw - 16 - from, ROW_H - 1], 14, 400, ink, LINE);
        ui.button([x + w - PAD - bw, at + (ROW_H - 28) / 2, bw, 28], &change, GO + step.index() as u32);
        if n + 1 < steps.len() {
            ui.hairline(x + PAD, at + ROW_H - 1, w - 2 * PAD);
        }
        at += ROW_H;
    }
    ui.scroll_end(at + 8 - top);
}
