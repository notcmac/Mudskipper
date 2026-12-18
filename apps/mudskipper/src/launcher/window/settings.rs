//! The Settings page (2026-12-10, the launcher rework): what the Graphics,
//! Performance and Game & tools tabs were, as sub-tabs of one page. Each
//! row is its name in semibold, one or two lines of plain explanation, and
//! its control on the right; a click on a row's name opens its full help
//! with what else there is to know (the inspector that stood beside the
//! rows). The rows scroll, and the three text boxes follow theirs.
//!
//! Every card and engine has its own rows ([`items`]): none that means
//! nothing there.

use std::path::Path;

use mudskipper_core::i18n::{format as tf, text as t};
use windows_sys::Win32::Graphics::Gdi::{DT_RIGHT, DT_SINGLELINE, DT_WORDBREAK};

use super::kit::{self, AMBER, BUTTON_H, Button, CHOICE_H, DIM, FAINT, FIELD, Hit, INK, Icon, LINE, NIGHT, ORANGE, PAGE_MS, ROSE, ROSE_BRIGHT, Rect, Row, SUBTEXT, SWITCH_H, SWITCH_W, TEAL, Tone, Ui, centred, mix, with_alpha};
use super::super::choices::{Choices, Maker, share_rate_ms};
use super::super::{CacheHealth, fmt_num};
use super::{EDIT_SIZE, EDITS, Own, State, Tab, What, advanced, cache_summary, dlss_files, edit_hint, help_text, lang, passes, switch_of, usable, values};

/// What a row's control is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    /// A choice of several: side by side where they are few and short,
    /// else one at a time between two arrows.
    Step,
    Switch,
    /// A short text box on the right (the target frame rate).
    Field,
    Button,
    /// Where the game is: a wide text box under the row, and Browse.
    Path,
    /// The launch overrides: a wide text box under the row.
    Overrides,
    /// The launcher's skins: a swatch each (2026-12-18).
    Skin,
}

pub(super) fn kind_of(what: What) -> Kind {
    match what {
        What::Framegen
        | What::Borderless
        | What::Fast
        | What::Stream
        | What::Soft
        | What::Log
        | What::GpuOpt
        | What::SlowCores
        | What::Prepare
        | What::CompileFirst
        | What::ThemeTune
        // (The saves choice, 2026-12-12.)
        | What::FreshGame
        | What::ImportSave => Kind::Switch,
        What::FramegenTarget => Kind::Field,
        What::Browse => Kind::Path,
        What::Overrides => Kind::Overrides,
        What::Skin => Kind::Skin,
        What::Safe | What::Defaults | What::Shaders | What::Warm | What::WarmAll | What::DlssFiles => Kind::Button,
        _ => Kind::Step,
    }
}

/// One thing down a sub-tab: a section's heading (a catalog key), or a row.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Item {
    Heading(&'static str),
    Row(What),
}

/// What a sub-tab shows for the choices `c` with the engine the next run
/// plays (`cmac`: cmac's), from the top down. Each card and engine has its
/// own (2026-12-08, the user: "any setting that is not used by the nvidia
/// engine ... remove whats not used"; the brief of 2026-12-10: "never a row
/// that means nothing on that card"):
///
/// - Mudskipper's own renderer, shader translation and warming, its frame
///   generation's switch, count and target: where Mudskipper's engine plays.
/// - Frame generation as one row and the performance overlay: where cmac plays.
/// - NVIDIA Reflex and the DLSS files: on an NVIDIA RTX card. AMD Anti-Lag 2:
///   on an AMD card, either engine (it reaches both).
/// - The game's threads on E-cores: on a processor that has them.
/// - "Write a log": Mudskipper's engine (cmac always writes its own).
pub(super) fn items(tab: Tab, c: &Choices, cmac: bool) -> Vec<Item> {
    use Item::{Heading, Row};
    let (amd, rtx) = (c.maker == Maker::Amd, c.maker == Maker::NvidiaRtx);
    let mut all = Vec::new();
    match (tab, cmac) {
        (Tab::Graphics, false) => {
            all.push(Heading("launcher.heading.upscaling"));
            // (No sharpening: removed from Mudskipper's engine at the user's
            // word, 2026-12-13; cmac's row stays.)
            all.extend([What::Fsr, What::FsrVersion, What::Framegen, What::FramegenTimes, What::FramegenTarget].map(Row));
            if amd {
                all.push(Row(What::AntiLag));
            }
            all.push(Heading("launcher.heading.display"));
            all.extend([What::Output, What::Cap, What::Console, What::Borderless, What::RayTracing].map(Row));
            // The sort of ray tracing under Ray tracing, shown only while it
            // is on (2026-12-13, the user: "when the Ray tracing toggle is
            // on, show 3 more options"). Mudskipper's engine alone: cmac's
            // game settings have no such choice (`choices::RT_PARTS`), its
            // Ray tracing row has levels of its own.
            if c.ray_tracing {
                all.push(Row(What::RtParts));
            }
            all.push(Row(What::MediumGraphics));
        }
        (Tab::Graphics, true) => {
            all.push(Heading("launcher.heading.upscaling"));
            all.extend([What::Fsr, What::FsrVersion, What::Sharpen, What::FramegenLevel, What::Cap].map(Row));
            if rtx {
                all.push(Row(What::Reflex));
            }
            if amd {
                all.push(Row(What::AntiLag));
            }
            all.push(Heading("launcher.heading.display"));
            all.extend([What::Output, What::Console, What::Borderless, What::RayTracing, What::MediumGraphics].map(Row));
        }
        (Tab::Performance, false) => {
            all.push(Heading("launcher.heading.renderer"));
            all.extend([What::Fast, What::Stream, What::Soft, What::Log, What::GpuOpt].map(Row));
            if c.cpu.may_use_e_cores() {
                all.push(Row(What::SlowCores));
            }
            all.push(Heading("launcher.heading.presets"));
            all.extend([What::Safe, What::Defaults].map(Row));
            all.push(Heading("launcher.heading.overrides"));
            all.push(Row(What::Overrides));
        }
        (Tab::Performance, true) => {
            // (Cmac on an AMD card's own name, 2026-12-10, went with CMAC
            // for AMD on 2026-12-11.)
            all.push(Heading("launcher.heading.nvidia_engine"));
            all.push(Row(What::PerfOverlay));
            all.push(Heading("launcher.heading.presets"));
            all.push(Row(What::Defaults));
            all.push(Heading("launcher.heading.overrides"));
            all.push(Row(What::Overrides));
        }
        (Tab::Tools, _) => {
            // The launcher's skin (2026-12-18), on its own heading.
            all.push(Heading("launcher.heading.look"));
            all.push(Row(What::Skin));
            all.push(Heading("launcher.heading.sound"));
            all.push(Row(What::ThemeTune));
        }
        // The Console tab has no rows: it is the console (`draw`).
        (Tab::Controller | Tab::Console, _) => {}
    }
    // 2026-12-17. Advanced owns shader work and diagnostics. Home chooses
    // the game and Saves owns all save operations, including fresh starts.
    if tab == Tab::Performance {
        all.push(Heading("launcher.heading.before"));
        if !cmac { all.push(Row(What::Prepare)); }
        all.push(Row(What::CompileFirst));
        if !cmac {
            all.push(Heading("launcher.heading.cache"));
            all.extend([What::Shaders, What::Warm, What::WarmAll].map(Row));
        }
        if rtx {
            all.push(Heading("launcher.heading.dlss"));
            all.push(Row(What::DlssFiles));
        }
    }
    all
}

/// The sub-tab change's key: 0.0 as a sub-tab opens, 1.0 once its rows are
/// in place.
pub(super) fn tab_key() -> u64 {
    kit::key("settings.tab", 0)
}

/// A sub-tab's scroll view: each keeps its own place.
pub(super) fn scroll_key(tab: Tab) -> &'static str {
    match tab {
        Tab::Graphics => "settings.graphics",
        Tab::Controller => "settings.controller",
        Tab::Performance => "settings.performance",
        Tab::Tools => "settings.tools",
        // (Not scrolled by Settings: the console's log has its own view.)
        Tab::Console => "settings.console",
    }
}

/// The page: its header, the sub-tab strip with its sliding underline, and
/// the open sub-tab's rows in a scroll view.
pub(super) fn draw(ui: &mut Ui, area: Rect, s: &State) {
    let [x, y, w, h] = ui.page_header(area, t("launcher.nav.settings"), t("launcher.settings.sub"));

    let mut tx = x;
    let mut open_at = (x, 0);
    for tab in Tab::MAIN {
        let name = t(tab.name());
        let name_w = ui.c.text_width(name, 14, 600);
        let at = [tx, y, name_w + 28, 36];
        let open = s.tab == tab || (s.tab == Tab::Console && tab == Tab::Performance);
        let hover = ui.hit(at, Own::SubTab(tab));
        let ink = if open { INK } else { mix(0xff00_0000 | SUBTEXT, 0xff00_0000 | INK, hover) & 0x00ff_ffff };
        ui.c.text(name, [tx + 14, y - 1, name_w + 4, 34], 14, 600, ink, LINE);
        if open {
            open_at = (tx + 14, name_w);
        }
        tx += at[2] + 4;
    }
    ui.hairline(x, y + 37, w);
    // The mark under the open sub-tab slides to it.
    let ux = ui.anim(kit::key("settings.under", 0), open_at.0 as f32, PAGE_MS);
    let uw = ui.anim(kit::key("settings.under", 1), open_at.1 as f32, PAGE_MS);
    ui.c.gradient_h_argb([ux.round() as i32, y + 35, uw.round() as i32, 3], 1, with_alpha(ROSE_BRIGHT, 1.0), with_alpha(ORANGE, 1.0));

    let cmac = super::super::cmac::chosen(&s.choices);
    let view = [x - 12, y + 42, w + 28, h - 42];
    // A sub-tab's rows slide up a little and fade in as it opens.
    let came = ui.anim(tab_key(), 1.0, PAGE_MS);
    // The Console tab (2026-12-11): the console under the strip, with its
    // own toolbar and log, in place of rows.
    if s.tab == Tab::Console {
        let drop = ((1.0 - came) * 10.0).round() as i32;
        super::page_console::draw(ui, [x, y + 54 + drop, w, h - 54], &s.choices);
        ui.sheet(view, NIGHT, 1.0 - came);
        return;
    }
    let top = ui.scroll_begin(scroll_key(s.tab), view);
    let mut at = top + ((1.0 - came) * 10.0).round() as i32;
    // 2026-12-17. Keep user profiles and runtime-specific controls in the same viewport.
    at += super::profiles::draw(ui, s, [x, at, w], false);
    for (n, item) in items(s.tab, &s.choices, cmac).into_iter().enumerate() {
        match item {
            Item::Heading(key) => {
                at += if n == 0 { 4 } else { 14 };
                // The shader cache's state, on its heading's line.
                if key == "launcher.heading.cache" && ui.visible(at, 34) {
                    let (summary, ink) = cache_summary(s.cache);
                    ui.c.text(&summary, [x + w / 3, at + 8, w - w / 3, 24], 13, 600, ink, LINE | DT_RIGHT);
                }
                at += ui.section(x, at, w, t(key));
            }
            Item::Row(what) => at += row(ui, s, what, cmac, [x, at, w], view),
        }
    }
    if s.tab == Tab::Graphics && cmac {
        at += ui.section(x, at, w, t("look.tab.quality"));
        at += super::profiles::draw(ui, s, [x, at, w], true);
    }
    ui.scroll_end(at - top + 24);
    ui.sheet(view, NIGHT, 1.0 - came);
}

/// The width a stepper takes for the choices `all`: its widest text and
/// its two arrows.
fn stepper_w(ui: &Ui, all: &[String]) -> i32 {
    let widest = all.iter().map(|v| ui.c.text_width(v, 13, 600)).max().unwrap_or(0);
    (widest + 2 * (CHOICE_H - 6) + 36).clamp(200, 330)
}

/// What stands beside the target frame rate's box: what the typed rate does.
fn target_note(c: &Choices, on: bool) -> String {
    let times = u32::from(c.framegen_times.clamp(2, 4));
    match share_rate_ms(&c.target_fps, times) {
        Some(ms) if on => tf("launcher.target.note", &[&format!("{:.0}", 1000.0 / ms.parse::<f64>().unwrap_or(1000.0))]),
        _ if on => "fps".to_owned(),
        _ => t("launcher.target.needs").to_owned(),
    }
}

/// One row at `[x, y, w]`: its ground under the mouse, its name and text
/// (a click opens its full help), its control, the text box under it where
/// it has one, and its full help while that is open. Returns its height.
fn row(ui: &mut Ui, s: &State, what: What, cmac: bool, [x, y, w]: [i32; 3], view: Rect) -> i32 {
    let c = &s.choices;
    let on = usable(what, c, s.progress.is_some());
    let kind = kind_of(what);
    let open = s.expanded == Some(what);

    // The control's size first: the row's text has the rest.
    let choices = (kind == Kind::Step).then(|| values(what, c));
    let labels: Vec<&str> = choices.as_ref().map_or_else(Vec::new, |(all, _)| all.iter().map(String::as_str).collect());
    let side_by_side = !labels.is_empty() && labels.len() <= 4 && ui.segmented_w(&labels) <= 330;
    let note = (kind == Kind::Field).then(|| target_note(c, on));
    let button = Button::secondary(lang::button(what));
    let control_w = match kind {
        Kind::Step if side_by_side => ui.segmented_w(&labels).max(96),
        Kind::Step => stepper_w(ui, choices.as_ref().map_or(&[][..], |(all, _)| all)),
        Kind::Switch => SWITCH_W,
        Kind::Field => 110 + 12 + note.as_ref().map_or(0, |n| ui.c.text_width(n, 13, 400)),
        Kind::Button => ui.button_w(&button).max(132),
        Kind::Path | Kind::Overrides => 0,
        Kind::Skin => skin_swatches_w(),
    };

    // NVIDIA's DLSS files: whether they are in place, and where.
    let dlss = (what == What::DlssFiles).then(dlss_files);
    let dlss_state = dlss.as_ref().map(|(ready, dir, lacking)| {
        if *ready { (t("launcher.dlss.in_place").to_owned(), Tone::Good, dir.display().to_string()) } else { (tf("launcher.dlss.n_missing", &[&lacking.len()]), Tone::Warn, lacking.join(", ")) }
    });
    let mut look = Row::new(lang::label(what)).text(lang::short(what)).right(control_w).enabled(on).chevron(open).last();
    if let Some((word, tone, where_)) = &dlss_state {
        look = look.tag(word, *tone).note(where_);
    }
    let row_h = ui.row_h(w, &look);
    let below = if matches!(kind, Kind::Path | Kind::Overrides) { 38 + 10 } else { 0 };
    let opening = ui.anim(kit::key("settings.open", what as u64), if open { 1.0 } else { 0.0 }, 160);
    let detail = (opening > 0.0).then(|| Detail::of(ui, s, what, cmac, w));
    let detail_h = detail.as_ref().map_or(0, |d| (d.h as f32 * opening).round() as i32);
    let total = row_h + below + detail_h;

    // The row's ground lights up under the mouse, and stays lit while open.
    let lit = ui.hover([x - 12, y, w + 24, total], kit::key("settings.row", what as u64));
    if ui.visible(y, total) {
        ui.c.round_argb([x - 12, y + 1, w + 24, total - 2], 8, with_alpha(0xffffff, 0.035 * lit + 0.025 * opening));
    }
    let placed = ui.row(x, y, w, &look);
    ui.hit([placed.left[0], y, placed.left[2] - 12, row_h - 6], Own::Expand(what));

    match kind {
        Kind::Step => {
            let (all, at) = choices.as_ref().map_or((&[][..], 0), |(all, at)| (all.as_slice(), *at));
            let place = centred(placed.right, control_w, CHOICE_H);
            if side_by_side {
                // (A single choice is not one: it stands greyed.)
                ui.segmented(place, &labels, at, on && labels.len() > 1, |n| Hit::Own(Own::Pick(what, n as u8)));
            } else {
                ui.stepper(place, all.get(at).map_or("", String::as_str), on, Own::Step(what, true), Own::Step(what, false));
                // The choice itself steps on too; the right button steps back.
                if on {
                    ui.hit([place[0] + CHOICE_H, place[1], place[2] - 2 * CHOICE_H, place[3]], Own::Step(what, false));
                }
            }
        }
        Kind::Switch => {
            let set = switch_of(what, &mut c.clone()).is_some_and(|b| *b);
            ui.switch(centred(placed.right, SWITCH_W, SWITCH_H), set, on, Own::Toggle(what));
        }
        Kind::Field => {
            let frame = centred(placed.right, 110, 36);
            if let Some(note) = &note
                && ui.visible(y, row_h)
            {
                ui.c.text(note, [placed.right[0], y, control_w - 122, row_h], 13, 400, if on { DIM } else { FAINT }, LINE | DT_RIGHT);
            }
            field(ui, s, 2, frame, on, view);
        }
        Kind::Button => {
            // Amber where it is the thing to do: shaders out of date,
            // pipelines to warm, DLSS files missing.
            let wanted = on
                && match what {
                    What::Shaders => s.cache.needs_shaders(),
                    What::Warm => s.cache.needs_warm(),
                    What::DlssFiles => dlss.as_ref().is_some_and(|(ready, ..)| !ready),
                    _ => false,
                };
            let button = if wanted { button.tone(Tone::Warn) } else { button };
            ui.button(centred(placed.right, control_w, BUTTON_H), &button.enabled(on), Own::Do(what));
        }
        Kind::Path => {
            let browse = Button::secondary(lang::button(what)).icon(Icon::Folder);
            let browse_w = ui.button_w(&browse).max(120);
            field(ui, s, 0, [x, y + row_h - 4, w - browse_w - 10, 38], true, view);
            ui.button([x + w - browse_w, y + row_h - 4, browse_w, 38], &browse, Own::Do(What::Browse));
        }
        Kind::Overrides => field(ui, s, 1, [x, y + row_h - 4, w, 38], true, view),
        Kind::Skin => skin_swatches(ui, centred(placed.right, control_w, SWATCH_H + 20)),
    }

    // The full help opens under the row, its height easing in.
    if let Some(detail) = &detail
        && detail_h > 0
    {
        ui.clip_begin([x, y + row_h + below, w, detail_h]);
        detail.draw(ui, x, y + row_h + below, w);
        ui.clip_end();
    }
    ui.hairline(x, y + total - 1, w);
    total
}

/// A skin's swatch: its size, and the gap between two (2026-12-18).
const SWATCH_W: i32 = 52;
const SWATCH_H: i32 = 34;
const SWATCH_GAP: i32 = 10;

fn skin_swatches_w() -> i32 {
    let n = super::skin::ALL.len() as i32;
    n * SWATCH_W + (n - 1) * SWATCH_GAP
}

/// The five skins side by side in `at`, each a small picture of itself:
/// its night with its side bar down the left and its accent along the
/// bottom; the one in use ringed, its name under them. A click
/// paints with it at once (`Own::Pick(What::Skin, n)`).
fn skin_swatches(ui: &mut Ui, at: Rect) {
    let current = super::skin::current();
    for (n, skin) in super::skin::ALL.iter().enumerate() {
        let [accent_l, accent_r, night, side] = skin.swatch();
        let place = [at[0] + n as i32 * (SWATCH_W + SWATCH_GAP), at[1], SWATCH_W, SWATCH_H];
        let hover = ui.hit([place[0] - 2, place[1] - 2, place[2] + 4, place[3] + 22], Own::Pick(What::Skin, n as u8));
        // (Drawn in their own colours, past the skin in use: skin::raw.)
        let raw = super::skin::raw;
        ui.c.round_argb(place, 8, raw(night));
        ui.c.round_argb([place[0], place[1], 12, place[3]], 8, raw(side));
        ui.c.fill_rect_argb([place[0] + 6, place[1], 6, place[3]], raw(side));
        ui.c.gradient_h_argb([place[0] + 18, place[1] + place[3] - 12, place[2] - 26, 5], 2, raw(accent_l), raw(accent_r));
        let chosen = n == current;
        let edge = if chosen { 0xffffffff } else { mix(0x30ffffff, 0x80ffffff, hover) };
        ui.c.stroke_round_argb(place, 8, if chosen { 2.0 } else { 1.0 }, edge);
    }
    // The chosen one's name under them (one name: every language's fits).
    let name = t(super::skin::ALL[current].name);
    ui.c.text(name, [at[0], at[1] + SWATCH_H + 3, at[2], 18], 12, 600, DIM, LINE | windows_sys::Win32::Graphics::Gdi::DT_CENTER);
}

/// A text box's frame in `at`, for the box of place `n` in [`EDITS`] (the
/// game's place, the launch overrides, the target frame rate). The page
/// draws the box's own text in it, so that a picture and a row scrolled
/// half out of sight show it; where the whole frame is to be seen the real
/// control stands over it ([`State::edits`], `place_edits`), and a click on
/// the frame gives it the keys.
pub(super) fn field(ui: &mut Ui, s: &State, n: usize, at: Rect, on: bool, view: Rect) {
    if !ui.visible(at[1], at[3]) {
        return;
    }
    ui.c.round_argb(at, 8, with_alpha(FIELD, 1.0));
    ui.c.stroke_round_argb(at, 8, 1.0, if on { 0x34ffffff } else { 0x18ffffff });
    let inner = [at[0] + 12, at[1] + (at[3] - 20) / 2, at[2] - 24, 20];
    let text = match n {
        0 => &s.choices.exe,
        1 => &s.choices.extra,
        _ => &s.choices.target_fps,
    };
    let (shown, ink) = if text.is_empty() { (edit_hint(EDITS[n]), FAINT) } else { (text.as_str(), if on { INK } else { FAINT }) };
    ui.c.text(shown, inner, EDIT_SIZE, 400, ink, DT_SINGLELINE);
    if on {
        ui.hit(at, Own::Field(EDITS[n]));
        // (The control only where its whole frame shows: it cannot be cut.)
        if at[1] >= view[1] && at[1] + at[3] <= view[1] + view[3] {
            let mut edits = s.edits.get();
            edits[n] = Some(inner);
            s.edits.set(edits);
        }
    }
}

/// A row's full help: the text, and what else there is to know of it (what
/// it needs, where the game's own menu has it, the setting's name), each a
/// name and a value.
struct Detail {
    help: String,
    help_h: i32,
    more: Vec<(&'static str, String, u32)>,
    h: i32,
}

impl Detail {
    fn of(ui: &Ui, s: &State, what: What, cmac: bool, w: i32) -> Detail {
        let mut help = help_text(what, cmac);
        // What the next start passes, with the launch overrides
        // (2026-12-07, plan UI-11: it stood under Play's help).
        if what == What::Overrides {
            let passed = passes(&s.choices);
            if !passed.is_empty() {
                help = format!("{help}\n\n{passed}");
            }
        }
        let help_h = ui.c.text_height(&help, w - 40, 13, 400);
        let more = more(s, what, cmac);
        let h = 2 + help_h + if more.is_empty() { 0 } else { 10 + 22 * more.len() as i32 } + 16;
        Detail { help, help_h, more, h }
    }

    fn draw(&self, ui: &mut Ui, x: i32, y: i32, w: i32) {
        ui.c.text(&self.help, [x, y + 2, w - 40, self.help_h], 13, 400, SUBTEXT, DT_WORDBREAK);
        let mut at = y + 2 + self.help_h + 10;
        for (name, value, ink) in &self.more {
            ui.c.text(name, [x, at, 176, 20], 12, 600, DIM, LINE);
            ui.c.text(value, [x + 184, at, w - 224, 20], 13, 600, *ink, LINE);
            at += 22;
        }
    }
}

/// What else there is to know of a row, under its full help (the
/// inspector's lines beside the rows until 2026-12-10).
fn more(s: &State, what: What, cmac: bool) -> Vec<(&'static str, String, u32)> {
    let c = &s.choices;
    let mut more: Vec<(&'static str, String, u32)> = Vec::new();
    let shared = (t("launcher.meta.in_game_sync"), t("launcher.meta.shared_f1").to_owned(), ROSE);
    let series_x = (t("launcher.meta.requires"), t("launcher.meta.series_x").to_owned(), AMBER);
    match what {
        // (Cmac's frame generation row too, 2026-12-08.)
        What::Fsr | What::FsrVersion | What::Framegen | What::FramegenLevel => {
            more.push(if c.series_s { series_x } else { shared });
            if what == What::FsrVersion && c.maker == Maker::NvidiaRtx {
                let (ready, _, lacking) = dlss_files();
                let state = if ready { t("launcher.dlss.in_place").to_owned() } else { tf("launcher.dlss.missing", &[&lacking.join(", ")]) };
                more.push((t("launcher.meta.dlss_files"), state, if ready { TEAL } else { AMBER }));
            }
        }
        // (Reflex and AMD Anti-Lag 2 are in the F1 menu too, 2026-12-08 and 2026-12-10.)
        What::Cap | What::AntiLag | What::Reflex => more.push(shared),
        What::FramegenTimes | What::FramegenTarget => {
            more.push(if c.series_s { series_x } else { (t("launcher.meta.requires"), t("launcher.meta.needs_fg").to_owned(), SUBTEXT) });
        }
        // The folder Import a save copies from, while it is on (2026-12-12).
        What::ImportSave if c.import_save => more.push((t("launcher.meta.folder"), c.import_from.clone(), TEAL)),
        What::DlssFiles => {
            let (_, dir, _) = dlss_files();
            let folder = dir.file_name().map_or_else(|| "dlss".to_owned(), |n| n.to_string_lossy().into_owned());
            more.push((t("launcher.meta.folder"), tf("launcher.dlss.beside", &[&folder]), SUBTEXT));
        }
        // (Restore defaults where cmac plays: no renderer mode, which is
        // Mudskipper's engine's, 2026-12-08.)
        What::Defaults if cmac => {}
        What::Fast | What::Stream | What::Soft | What::GpuOpt | What::Safe | What::Defaults => {
            let mode = if c.safe() { (t("launcher.value.safe"), AMBER) } else { (t("launcher.value.fast"), TEAL) };
            more.push((t("launcher.meta.renderer_mode"), mode.0.to_owned(), mode.1));
            // An NVIDIA RTX card runs the title's graphics memory on its twin,
            // which the Fast settings tear: they are left out there
            // (`Choices::fast_in_effect`).
            if what == What::Fast && c.maker == Maker::NvidiaRtx {
                more.push((t("launcher.meta.this_card"), t("launcher.meta.not_on_nvidia").to_owned(), AMBER));
            }
            if what == What::GpuOpt && c.gpu_opt && !matches!(s.cache, CacheHealth::Warm(_)) {
                more.push((t("launcher.meta.cache"), t("launcher.meta.needs_warm").to_owned(), AMBER));
            }
        }
        What::Browse | What::Prepare | What::CompileFirst | What::Shaders | What::Warm | What::WarmAll => {
            let found = Path::new(&c.exe).is_file();
            more.push((
                t("launcher.meta.game_binary"),
                t(if found { "launcher.meta.located" } else { "launcher.meta.not_selected" }).to_owned(),
                if found { TEAL } else { AMBER },
            ));
            // (The shader cache's lines are Mudskipper's engine's: where cmac
            // plays its pipelines are its own, 2026-12-08.)
            match s.cache {
                _ if cmac => {}
                CacheHealth::Checking => more.push((t("launcher.meta.shaders"), t("launcher.meta.checking").to_owned(), SUBTEXT)),
                CacheHealth::Cold => {
                    more.push((t("launcher.meta.shaders"), t("launcher.meta.not_translated").to_owned(), AMBER));
                    more.push((t("launcher.meta.used_pipelines"), t("launcher.meta.none_recorded").to_owned(), DIM));
                }
                CacheHealth::NeedsWork(counts) | CacheHealth::Warm(counts) => {
                    let shaders = if counts.shaders_fresh {
                        (tf("launcher.meta.up_to_date_n", &[&fmt_num(counts.shaders_count)]), TEAL)
                    } else if counts.shaders_any {
                        (t("launcher.meta.rebuild").to_owned(), AMBER)
                    } else {
                        (t("launcher.meta.not_translated").to_owned(), AMBER)
                    };
                    more.push((t("launcher.meta.shaders"), shaders.0, shaders.1));
                    let pipelines = if counts.used_total == 0 {
                        (t("launcher.meta.none_yet").to_owned(), DIM)
                    } else if counts.used_missing > 0 {
                        (tf("launcher.meta.to_warm", &[&fmt_num(counts.used_missing), &fmt_num(counts.used_total)]), AMBER)
                    } else {
                        (tf("launcher.meta.warm_n", &[&fmt_num(counts.used_total), &fmt_num(counts.used_total)]), TEAL)
                    };
                    more.push((t("launcher.meta.used_pipelines"), pipelines.0, pipelines.1));
                }
            }
        }
        _ => {}
    }
    // The setting's own name, for who writes launch overrides.
    if let Some(name) = advanced(what, cmac) {
        more.push((t("launcher.meta.advanced"), name.to_owned(), SUBTEXT));
    }
    more
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(tab: Tab, c: &Choices) -> Vec<What> {
        let cmac = super::super::super::cmac::chosen(c);
        items(tab, c, cmac).into_iter().filter_map(|item| if let Item::Row(what) = item { Some(what) } else { None }).collect()
    }

    /// Each card and engine has its own rows, and none that means nothing
    /// there: Reflex and the DLSS files on an NVIDIA RTX card alone, Anti-Lag
    /// 2 on an AMD card, Mudskipper's renderer and shader cache only where
    /// its engine plays. (An AMD card with CMAC went with CMAC for AMD,
    /// 2026-12-11.)
    #[test]
    fn each_card_and_engine_has_its_own_rows() {
        let nvidia = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        let amd = Choices { maker: Maker::Amd, ..Choices::default() };
        let other = Choices { maker: Maker::Other, ..Choices::default() };

        let g = rows(Tab::Graphics, &nvidia);
        assert!(g.contains(&What::Reflex) && g.contains(&What::FramegenLevel));
        assert!(!g.contains(&What::AntiLag) && !g.contains(&What::Framegen) && !g.contains(&What::FramegenTarget));
        let g = rows(Tab::Graphics, &amd);
        assert!(g.contains(&What::AntiLag) && g.contains(&What::Framegen) && g.contains(&What::FramegenTimes) && g.contains(&What::FramegenTarget));
        assert!(!g.contains(&What::Reflex) && !g.contains(&What::FramegenLevel));
        let g = rows(Tab::Graphics, &other);
        assert!(!g.contains(&What::Reflex) && !g.contains(&What::AntiLag), "neither maker's own on another card");
        // Sharpening where cmac plays alone (Mudskipper's engine has none
        // since 2026-12-13, the user's word).
        assert!(!rows(Tab::Graphics, &amd).contains(&What::Sharpen));
        for c in [&nvidia, &other] {
            assert!(rows(Tab::Graphics, c).contains(&What::Sharpen), "{:?}", c.maker);
        }
        // The same eleven things to set on every one: only who upscales,
        // generates frames and shortens the delay differs.
        for c in [&nvidia, &amd, &other] {
            let g = rows(Tab::Graphics, c);
            for what in [What::Fsr, What::FsrVersion, What::Cap, What::Output, What::Console, What::Borderless, What::RayTracing, What::MediumGraphics] {
                assert!(g.contains(&what), "{:?}: {what:?}", c.maker);
            }
        }

        // The sort of ray tracing (2026-12-13): where Mudskipper plays, just
        // under Ray tracing and only while it is on; never where cmac plays.
        assert!(!rows(Tab::Graphics, &amd).contains(&What::RtParts), "hidden with ray tracing off");
        let amd_rt = Choices { ray_tracing: true, ..amd.clone() };
        let g = rows(Tab::Graphics, &amd_rt);
        let at = g.iter().position(|w| *w == What::RayTracing).unwrap();
        assert_eq!(g.get(at + 1), Some(&What::RtParts));
        for c in [&nvidia, &other] {
            for (ray_tracing, rt_level) in [(true, 3), (false, 0)] {
                let c = Choices { ray_tracing, rt_level, ..(*c).clone() };
                assert!(!rows(Tab::Graphics, &c).contains(&What::RtParts), "{:?}", c.maker);
            }
        }

        let p = rows(Tab::Performance, &amd);
        assert!(p.contains(&What::Fast) && p.contains(&What::Safe) && p.contains(&What::Log) && !p.contains(&What::PerfOverlay));
        for c in [&nvidia, &other] {
            let p = rows(Tab::Performance, c);
            assert_eq!(p[..3], [What::PerfOverlay, What::Defaults, What::Overrides], "{:?}", c.maker);
        }
        assert_eq!(items(Tab::Performance, &nvidia, true)[0], Item::Heading("launcher.heading.nvidia_engine"));

        let tools = rows(Tab::Performance, &nvidia);
        assert!(tools.contains(&What::DlssFiles) && tools.contains(&What::CompileFirst) && !tools.contains(&What::Shaders) && !tools.contains(&What::Prepare));
        let tools = rows(Tab::Performance, &amd);
        assert!(tools.contains(&What::Shaders) && tools.contains(&What::Warm) && tools.contains(&What::WarmAll) && tools.contains(&What::Prepare));
        assert!(!tools.contains(&What::DlssFiles), "no DLSS files on an AMD card");
        assert!(!rows(Tab::Tools, &other).contains(&What::Shaders));
        for c in [&nvidia, &amd, &other] {
            let tools = rows(Tab::Tools, c);
            assert_eq!(tools, [What::Skin, What::ThemeTune]);
        }
        // The Console tab has no rows: it is the console, with Open logs
        // folder and Bug report in its toolbar (2026-12-11).
        for c in [&nvidia, &amd, &other] {
            assert!(rows(Tab::Console, c).is_empty() && items(Tab::Console, c, true).is_empty());
        }
    }

    /// Every row has a control of its kind, and each row stands once.
    #[test]
    fn every_row_stands_once_and_has_a_kind() {
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            // (One pass per card since CMAC for AMD went, 2026-12-11; with
            // ray tracing off and on since 2026-12-13, for the rows shown
            // only while it is on.)
            for ray_tracing in [false, true] {
                let c = Choices { maker, ray_tracing, ..Choices::default() };
                let mut seen = Vec::new();
                for tab in Tab::ALL {
                    for what in rows(tab, &c) {
                        assert!(!seen.contains(&what), "{maker:?}: {what:?} twice");
                        seen.push(what);
                        match kind_of(what) {
                            Kind::Step => assert!(!values(what, &c).0.is_empty(), "{what:?} has no choices"),
                            Kind::Switch => assert!(switch_of(what, &mut c.clone()).is_some(), "{what:?} has no switch"),
                            Kind::Field | Kind::Button | Kind::Path | Kind::Overrides | Kind::Skin => {}
                        }
                    }
                }
            }
        }
    }
}
