//! The window's frame (2026-12-10, the launcher rework): what stands behind
//! the pages, the top bar with the name and the pages' tabs with their
//! number badges, the slim left panel with "Your PC", Info and Discord, and
//! the bottom bar with the readiness checks and PLAY.
//!
//! The tabs stand along the top, as the launcher had them before (the
//! user, the same evening, on the first shape with the pages down the
//! left: "put the like tabs at the top like we had it before").

use std::path::Path;
use std::sync::atomic::Ordering;

use mudskipper_core::i18n::{format as tf, text as t};
use windows_sys::Win32::Graphics::Gdi::{DT_CENTER, DT_RIGHT, DT_WORDBREAK};

use super::kit::{self, AMBER, Button, CHIP_H, DIM, FAINT, INK, INK_DARK, Icon, LINE, NIGHT, ORANGE, ORANGE_HOT, ROSE, ROSE_BRIGHT, ROSE_HOT, Rect, SUBTEXT, Tone, Ui, mix, with_alpha};
use super::super::health::Summary;
use super::super::runtimes::{self, Id, Level};
use super::super::{BUSY, CacheHealth, PLAY_NOW_FITS};
use super::{BOTTOM_H, BOTTOM_Y, HEIGHT, Own, PLAYING, Page, SIDE_W, State, TOP_H, WIDTH, What, assets, engine_tag, intro_key, lang, short_cpu, usable, version};

/// The top bar's, the left panel's and the bottom bar's ground: a shade
/// darker than the page.
pub(super) const SIDE_RGB: u32 = 0x110b1b;
const BAR_RGB: u32 = 0x0e0916;
/// Close's red under the mouse.
const CLOSE_RGB: u32 = 0xd9385e;

/// PLAY, bottom right, and its two halves while the pipelines are compiled
/// before play: PLAY NOW, then CANCEL.
pub(super) const PLAY_AT: Rect = [WIDTH - 24 - 204, BOTTOM_Y + 14, 204, 52];
const PLAY_NOW_W: i32 = 100;

/// What stands behind everything: the dusk-plum night with a soft rose
/// glow from the top right and a plum one from the bottom left.
pub(super) fn backdrop(ui: &mut Ui) {
    let c = ui.c;
    c.fill_rect_argb([0, 0, WIDTH, HEIGHT], with_alpha(NIGHT, 1.0));
    c.gradient_v_argb([SIDE_W, TOP_H, WIDTH - SIDE_W, BOTTOM_Y - TOP_H], 0x30281a3c, 0x00281a3c);
    c.radial_glow(WIDTH - 60, TOP_H - 80, 560, 380, 0x34d8487e);
    c.radial_glow(SIDE_W + 120, BOTTOM_Y + 120, 520, 320, 0x305a2a8a);
}

/// A page's picture on its tab.
fn icon_of(page: Page) -> Icon {
    match page {
        Page::Home => Icon::Home,
        Page::Checks => Icon::Shield,
        Page::Settings => Icon::Settings,
        Page::Info => Icon::Info,
        Page::Runtimes => Icon::Layers,
        Page::Console => Icon::Terminal,
    }
}

/// The number beside a page's name and its colour: everything worth a look
/// there, red where something stops play.
fn badge_of(page: Page, checks: Summary, runtimes: Summary) -> (u32, Tone) {
    let summary = match page {
        Page::Checks => checks,
        Page::Runtimes => runtimes,
        _ => return (0, Tone::Warn),
    };
    (summary.attention(), if summary.problems > 0 { Tone::Bad } else { Tone::Warn })
}

/// The pages' summaries: their own modules', or the pictures' sample.
pub(super) fn summaries(s: &State) -> (Summary, Summary) {
    #[cfg(test)]
    if let Some(sample) = s.sample {
        return (sample.checks, sample.runtimes);
    }
    let _ = s;
    (super::super::pcchecks::summary(), super::super::runtimes::summary())
}

/// The top bar: the logo, the name and the engine the next run plays, then
/// the pages' tabs (an icon, the name, a number where the page has things to
/// look at; the open one filled in the rose-to-orange accent), and the
/// window's two buttons on the right. Its empty parts drag the window.
pub(super) fn top_bar(ui: &mut Ui, s: &State) {
    ui.c.fill_rect_argb([0, 0, WIDTH, TOP_H], with_alpha(SIDE_RGB, 1.0));
    ui.c.fill_rect_argb([SIDE_W, TOP_H - 1, WIDTH - SIDE_W, 1], 0x16ffffff);
    ui.c.image(assets().logo, [14, 8, 36, 36]);
    ui.c.heading("MUDSKIPPER", [58, 7, SIDE_W - 62, 22], 17, INK, LINE);
    ui.c.text(engine_tag(&s.choices), [58, 28, SIDE_W - 62, 16], 12, 600, ROSE, LINE);

    // The tabs come in one after the other when the window first shows.
    let intro = ui.anim(intro_key(), 1.0, 420);
    let (checks, runtimes) = summaries(s);
    let mut x = SIDE_W + 16;
    for (n, page) in Page::TABS.into_iter().enumerate() {
        let came = ((intro * 1.5 - n as f32 * 0.10) / 0.9).clamp(0.0, 1.0);
        let name = t(page.name());
        let (count, tone) = badge_of(page, checks, runtimes);
        let name_w = ui.c.text_width(name, 14, 600);
        let badge_w = if count > 0 { 30 } else { 0 };
        let at = [x, 8 + ((1.0 - came) * 8.0).round() as i32, 38 + name_w + 14 + badge_w, 36];
        let open = s.page == page;
        let hover = ui.hit(at, Own::Nav(page));
        let ink = if open {
            ui.c.gradient_h_argb(at, 8, with_alpha(ROSE_BRIGHT, 1.0), with_alpha(ORANGE, 1.0));
            INK_DARK
        } else {
            ui.c.round_argb(at, 8, with_alpha(0xffffff, 0.09 * hover));
            mix(0xff00_0000 | SUBTEXT, 0xff00_0000 | INK, hover) & 0x00ff_ffff
        };
        ui.icon(icon_of(page), [at[0] + 12, at[1], 18, at[3]], 15, ink);
        ui.c.text(name, [at[0] + 38, at[1] - 1, name_w + 4, at[3]], 14, 600, ink, LINE);
        // (On the open tab's accent the number stands dark, to be read.)
        let (fill, text) = if open { (INK_DARK, INK) } else { (tone.rgb(), INK_DARK) };
        ui.badge_in(kit::key("nav.badge", n as u64), at[0] + at[2] - 10, at[1] + at[3] / 2, count, fill, text);
        ui.sheet([at[0] - 2, at[1] - 2, at[2] + 4, at[3] + 12], SIDE_RGB, 1.0 - came);
        x += at[2] + 6;
    }

    // Minimise, maximise and close, top right. Maximise shows the restore
    // picture while the window fills the screen, maximised or full screen
    // (2026-12-11, the user: "add a full screen maximise option to launcher").
    let size_icon = if super::filled() { Icon::Restore } else { Icon::Maximize };
    for (n, (own, icon)) in [(Own::Close, Icon::Close), (Own::Maximize, size_icon), (Own::Minimize, Icon::Minimize)].into_iter().enumerate() {
        let at = [WIDTH - 46 * (n as i32 + 1), 0, 46, 32];
        let hover = ui.hit(at, own);
        let fill = if own == Own::Close { with_alpha(CLOSE_RGB, hover) } else { with_alpha(0xffffff, 0.12 * hover) };
        ui.c.fill_rect_argb(at, fill);
        ui.icon(icon, at, 10, mix(0xff00_0000 | SUBTEXT, 0xffffffff, hover) & 0x00ff_ffff);
    }
}

/// "Your PC" in the left panel: the graphics card with its memory, the
/// processor and the memory, as the launcher found them (Home's detected
/// hardware in short). Each a name and a value; amber where none was found.
pub(super) fn your_pc(s: &State) -> Vec<(String, String, u32)> {
    use mudskipper_hle::maker::{self, gigabytes};
    let pc = maker::pc();
    let mut rows = Vec::new();
    let card = pc.card.as_ref().map(|(_, name, memory)| (name.clone(), gigabytes(*memory).to_string()));
    #[cfg(test)]
    let card = s.sample.map_or(card, |sample| Some((sample.card.to_owned(), sample.vram.to_owned())));
    let _ = s;
    match card {
        Some((name, memory)) => rows.push((format!("{}  \u{b7}  {memory} GB", t("launcher.row.graphics_card")), without_maker(&name).to_owned(), INK)),
        None => rows.push((t("launcher.row.graphics_card").to_owned(), t("launcher.found.none").to_owned(), AMBER)),
    }
    rows.push((t("launcher.row.processor").to_owned(), without_maker(&short_cpu(&pc.cpu_name)).to_owned(), INK));
    if let Some(ram) = pc.ram {
        rows.push((t("launcher.row.memory").to_owned(), format!("{} GB", gigabytes(ram)), INK));
    }
    rows
}

/// A card's or a processor's name without its maker in front ("GeForce RTX
/// 5070 Ti", "Ryzen 7 9800X3D"): the family says who made it, and the slim
/// panel has room for one line. The whole name where nothing else is left.
fn without_maker(name: &str) -> &str {
    let name = name.trim();
    ["NVIDIA ", "AMD ", "Intel ", "ATI "]
        .iter()
        .find_map(|maker| name.strip_prefix(maker))
        .map(str::trim)
        .filter(|rest| !rest.is_empty())
        .unwrap_or(name)
}

/// The slim left panel: "Your PC" at its top; at its foot Info (marked
/// while its page is open), Discord (live), GitHub (not a link yet) and the
/// version.
pub(super) fn left_panel(ui: &mut Ui, s: &State) {
    ui.c.fill_rect_argb([0, TOP_H, SIDE_W, BOTTOM_Y - TOP_H], with_alpha(SIDE_RGB, 1.0));
    ui.c.fill_rect_argb([SIDE_W - 1, TOP_H, 1, BOTTOM_Y - TOP_H], 0x16ffffff);
    let (x, w) = (12, SIDE_W - 24);

    // Your PC, in a card: each value under its name, on two lines where it
    // is long.
    let rows = your_pc(s);
    let heights: Vec<i32> = rows.iter().map(|(_, value, _)| ui.c.text_height(value, w - 28, 13, 600).clamp(18, 36)).collect();
    let card_h = 42 + heights.iter().map(|h| 18 + h + 8).sum::<i32>() + 4;
    let top = TOP_H + 14;
    ui.card([x, top, w, card_h]);
    ui.icon(Icon::Pc, [x + 12, top + 10, 18, 22], 14, ROSE);
    ui.c.text(t("launcher.side.pc"), [x + 38, top + 10, w - 50, 22], 13, 700, ROSE, LINE);
    let mut y = top + 40;
    for ((name, value, ink), h) in rows.iter().zip(&heights) {
        ui.c.text(name, [x + 14, y, w - 28, 18], 12, 400, DIM, LINE);
        ui.c.text(value, [x + 14, y + 18, w - 28, *h], 13, 600, *ink, DT_WORDBREAK);
        y += 18 + h + 8;
    }

    // The foot, from the top down: Info, Discord, GitHub, the version.
    let foot = BOTTOM_Y - 170;
    let info = [x, foot, w, 40];
    let hover = ui.hit(info, Own::Nav(Page::Info));
    let ink = if s.page == Page::Info {
        ui.c.gradient_h_argb(info, 8, with_alpha(ROSE_BRIGHT, 1.0), with_alpha(ORANGE, 1.0));
        INK_DARK
    } else {
        ui.c.round_argb(info, 8, mix(0x16ffffff, 0x2affffff, hover));
        ui.c.stroke_round_argb(info, 8, 1.0, mix(0x2cffffff, 0x50ffffff, hover));
        INK
    };
    let name = t(Page::Info.name());
    let name_w = ui.c.text_width(name, 13, 600);
    let from = info[0] + (info[2] - name_w - 24) / 2;
    ui.icon(Icon::Info, [from, info[1], 16, info[3]], 15, ink);
    ui.c.text(name, [from + 24, info[1] - 1, name_w + 4, info[3]], 13, 600, ink, LINE);
    ui.button([x, foot + 48, w, 40], &Button::secondary(t("launcher.nav.discord")).icon(Icon::Chat), Own::Discord);
    // (Not a link yet, so not a button: a quiet line.)
    ui.icon(Icon::Code, [x + 12, foot + 96, 16, 30], 14, FAINT);
    ui.c.text(t("launcher.nav.github"), [x + 36, foot + 95, w - 40, 30], 13, 400, DIM, LINE);
    ui.c.text(version(), [x + 12, BOTTOM_Y - 34, w - 24, 20], 12, 400, FAINT, LINE);
}

/// One of the bottom bar's readiness checks: its name (a catalog key), how
/// it stands, and the page that fixes it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Check {
    pub(super) name: &'static str,
    pub(super) tone: Tone,
    pub(super) opens: Page,
}

/// What the readiness checks are made from.
#[derive(Clone, Copy, Debug)]
pub(super) struct Seen {
    /// The game's executable is chosen and there.
    pub(super) game: bool,
    /// The colour of the Components page's row of the engine the next run
    /// plays (larp's, or Mudskipper's own); `None` until its look has it.
    pub(super) engine: Option<Level>,
    /// The upscaler's chip is DLSS's: NVIDIA DLSS is chosen on an RTX card.
    /// Else it is FSR's (AMD FidelityFX does the work).
    pub(super) dlss: bool,
    /// The colour of that upscaler's row on the Components page.
    pub(super) upscaler: Option<Level>,
    // (2026-12-10, the shell's joins: the engine was looked for apart and
    // `dlss` said whether DLSS's files were there, which could disagree
    // with the page; the maker went with it.)
    pub(super) checks: Summary,
    pub(super) runtimes: Summary,
    pub(super) cache: CacheHealth,
}

/// A page's summary as a check's colour: grey with a pulse until it is
/// known, red where something stops play, amber where something is worth a
/// look, else green.
fn tone_of(summary: Summary) -> Tone {
    if !summary.known {
        Tone::Busy
    } else if summary.problems > 0 {
        Tone::Bad
    } else if summary.recommended > 0 {
        Tone::Warn
    } else {
        Tone::Good
    }
}

/// A Components page row's colour as a chip's: grey with a pulse until it
/// is known, else the row's own (an optional one missing, grey there, is
/// nothing to look at: green).
fn tone_of_row(level: Option<Level>) -> Tone {
    match level {
        None => Tone::Busy,
        Some(Level::Good | Level::Quiet) => Tone::Good,
        Some(Level::Recommended) => Tone::Warn,
        Some(Level::Problem) => Tone::Bad,
    }
}

/// The readiness checks along the bottom, the same six on every card: the
/// game, the engine, the upscaler's files (DLSS's where it is chosen on an
/// NVIDIA RTX card, else AMD FidelityFX's), the PC checks, the components
/// (the Runtimes page) and the shaders (the shader cache, or larp's
/// pipelines). The engine's and the upscaler's say what their rows on the
/// Components page say, and open it (2026-12-10, the shell's joins).
pub(super) fn readiness(seen: &Seen) -> [Check; 6] {
    let upscaler = Check {
        name: if seen.dlss { "launcher.ready.dlss" } else { "launcher.ready.fsr" },
        tone: tone_of_row(seen.upscaler),
        opens: Page::Runtimes,
    };
    [
        // Without the game nothing plays: red, and Home's first step is to choose it.
        Check { name: "launcher.ready.game", tone: if seen.game { Tone::Good } else { Tone::Bad }, opens: Page::Home },
        Check { name: "launcher.ready.engine", tone: tone_of_row(seen.engine), opens: Page::Runtimes },
        upscaler,
        Check { name: "launcher.ready.checks", tone: tone_of(seen.checks), opens: Page::Checks },
        Check { name: "launcher.ready.runtimes", tone: tone_of(seen.runtimes), opens: Page::Runtimes },
        // (Shaders to translate and pipelines to warm do not stop play:
        // they are made as it goes, or PLAY offers to compile first.)
        Check {
            name: "launcher.ready.shaders",
            tone: match seen.cache {
                CacheHealth::Checking => Tone::Busy,
                cache if cache.needs_shaders() || cache.needs_warm() => Tone::Warn,
                CacheHealth::Warm(_) => Tone::Good,
                CacheHealth::Cold | CacheHealth::NeedsWork(_) => Tone::Warn,
            },
            opens: Page::Settings,
        },
    ]
}

/// The line over the checks: "Ready to play" when all are green, else what
/// to do next in a few words, and its colour.
pub(super) fn headline(checks: &[Check; 6]) -> (String, Tone) {
    let wants = checks.iter().filter(|c| matches!(c.tone, Tone::Bad | Tone::Warn)).count();
    if checks[0].tone == Tone::Bad {
        (t("launcher.ready.choose").to_owned(), Tone::Bad)
    } else if wants > 0 {
        let tone = if checks.iter().any(|c| c.tone == Tone::Bad) { Tone::Bad } else { Tone::Warn };
        (if wants == 1 { t("launcher.ready.one").to_owned() } else { tf("launcher.ready.many", &[&wants]) }, tone)
    } else if checks.iter().any(|c| c.tone == Tone::Busy) {
        (t("launcher.ready.checking").to_owned(), Tone::Busy)
    } else {
        (t("launcher.ready.all").to_owned(), Tone::Good)
    }
}

/// What the checks are made from, as the window finds it now.
pub(super) fn seen(s: &State) -> Seen {
    let (checks, runtimes) = summaries(s);
    let dlss = s.choices.uses_dlss();
    let [engine, upscaler] = rows(s, dlss);
    Seen { game: Path::new(&s.choices.exe).is_file(), engine, dlss, upscaler, checks, runtimes, cache: s.cache }
}

/// The colours of the Components page's rows the "Engine" chip and the
/// upscaler's follow, as its last look found them (or the pictures'
/// sample): the engine the next run plays, and NVIDIA DLSS where `dlss`,
/// else AMD FidelityFX (2026-12-10, the shell's joins).
fn rows(s: &State, dlss: bool) -> [Option<Level>; 2] {
    #[cfg(test)]
    if let Some(sample) = s.sample {
        return sample.rows;
    }
    let engine = if super::super::larp::chosen(&s.choices) { Id::Larp } else { Id::Mudskipper };
    let upscaler = if dlss { Id::Dlss } else { Id::FidelityFx };
    [runtimes::level_of(engine), runtimes::level_of(upscaler)]
}

/// The line the bottom bar shows over its checks, and its colour: the
/// game running, a job working, or the checks' own headline.
pub(super) fn line_now(checks: &[Check; 6]) -> (String, Tone) {
    if PLAYING.load(Ordering::Acquire) {
        (t("launcher.ready.playing").to_owned(), Tone::Accent)
    } else if BUSY.load(Ordering::Acquire) {
        (t("launcher.ready.working").to_owned(), Tone::Accent)
    } else {
        headline(checks)
    }
}

/// The bottom bar, across the whole window: the readiness checks under
/// their headline on the left (or a job's progress), PLAY on the right.
/// ("Prepare shaders" stood beside PLAY in the first shape; taken out the
/// same evening at the user's word: PLAY already offers to compile first,
/// and Translate and Warm are under Settings, Game & tools.)
pub(super) fn bottom_bar(ui: &mut Ui, s: &State, checks: &[Check; 6]) {
    ui.c.fill_rect_argb([0, BOTTOM_Y, WIDTH, BOTTOM_H], with_alpha(BAR_RGB, 1.0));
    ui.c.fill_rect_argb([0, BOTTOM_Y, WIDTH, 1], 0x1cffffff);
    ui.c.gradient_h_argb([0, BOTTOM_Y, 420, 1], 0, with_alpha(ROSE_BRIGHT, 0.55), with_alpha(ROSE_BRIGHT, 0.0));

    let has_progress = s.progress.is_some();
    let (x, w) = (24, PLAY_AT[0] - 24 - 24);
    if let Some(p) = &s.progress {
        // A job runs: its step, percent, bar and detail.
        let top = BOTTOM_Y + 12;
        ui.dot(x + 6, top + 10, Tone::Accent, true);
        let title = if p.steps > 1 { tf("launcher.bar.step", &[&p.step, &p.steps, &p.title]) } else { p.title.clone() };
        ui.c.text(&title, [x + 20, top, w - 130, 20], 14, 600, INK, LINE);
        let done = p.total > 0 && p.done >= p.total;
        let percent = (p.done.min(p.total) * 100).checked_div(p.total).map_or_else(|| t("launcher.ready.working").to_owned(), |pct| format!("{pct}%"));
        ui.c.text(&percent, [x + w - 110, top, 110, 20], 14, 700, if done { kit::TEAL } else { ROSE_BRIGHT }, LINE | DT_RIGHT);
        let ratio = (p.total > 0).then(|| p.done.min(p.total) as f32 / p.total as f32);
        ui.progress([x, top + 27, w, 8], ratio, done);
        ui.c.text(&p.detail, [x, top + 40, w, 20], 13, 400, SUBTEXT, LINE);
    } else {
        let top = BOTTOM_Y + 11;
        let (line, tone) = line_now(checks);
        let working = BUSY.load(Ordering::Acquire) && !PLAYING.load(Ordering::Acquire);
        ui.dot(x + 6, top + 12, tone, working);
        let line_w = ui.c.text_width(&line, 16, 600).min(w - 20);
        ui.c.text(&line, [x + 20, top, line_w + 4, 24], 16, 600, INK, LINE);
        // What the launcher last said, beside it.
        if !lang::is_idle(&s.status) {
            let ink = if lang::is_error(&s.status) { AMBER } else { SUBTEXT };
            let from = x + 20 + line_w + 16;
            ui.c.text(&s.status, [from, top + 1, (x + w - from).max(0), 24], 13, 400, ink, LINE);
        }
        // The checks: a coloured dot and a name each; a click opens the
        // page that fixes it.
        let mut cx = x;
        for (n, check) in checks.iter().enumerate() {
            let label = t(check.name);
            let cw = ui.chip_w(label);
            if cx + cw > x + w {
                break;
            }
            let at = [cx, top + 32, cw, CHIP_H];
            let hover = ui.hit(at, Own::Chip(n as u8));
            ui.chip(cx, at[1], label, check.tone);
            ui.c.round_argb(at, CHIP_H / 2, with_alpha(0xffffff, 0.10 * hover));
            cx += cw + 8;
        }
    }

    play_button(ui, s, has_progress);
}

/// PLAY, large, in the rose-to-orange gradient; CANCEL while a job runs,
/// with PLAY NOW beside it while the pipelines are compiled before play.
fn play_button(ui: &mut Ui, s: &State, has_progress: bool) {
    let at = PLAY_AT;
    let on = usable(What::Play, &s.choices, has_progress);
    let cancel = |ui: &mut Ui, at: Rect| {
        let hover = ui.hit(at, Own::Play);
        ui.c.round_argb(at, 10, mix(with_alpha(CLOSE_RGB, 0.20), with_alpha(CLOSE_RGB, 1.0), hover));
        ui.c.stroke_round_argb(at, 10, 1.0, mix(with_alpha(ROSE_BRIGHT, 0.80), 0xffffffff, hover));
        ui.c.heading(t("launcher.bar.cancel"), at, 18, mix(0xff00_0000 | ROSE_BRIGHT, 0xff00_0000 | INK, hover) & 0x00ff_ffff, LINE | DT_CENTER);
    };
    if has_progress && s.compile.first {
        let now = [at[0], at[1], PLAY_NOW_W, at[3]];
        if PLAY_NOW_FITS.load(Ordering::Acquire) {
            let hover = ui.hit(now, Own::PlayNow);
            ui.c.gradient_h_argb(now, 10, mix(with_alpha(ROSE_BRIGHT, 1.0), with_alpha(ROSE_HOT, 1.0), hover), mix(with_alpha(ORANGE, 1.0), with_alpha(ORANGE_HOT, 1.0), hover));
            ui.c.heading("PLAY NOW", now, 15, INK_DARK, LINE | DT_CENTER);
        } else {
            // (Still clickable: the click says why it waits.)
            ui.hit(now, Own::PlayNow);
            ui.c.round_argb(now, 10, 0xff2b1f3f);
            ui.c.stroke_round_argb(now, 10, 1.0, 0x24ffffff);
            ui.c.heading("PLAY NOW", now, 15, FAINT, LINE | DT_CENTER);
        }
        cancel(ui, [at[0] + PLAY_NOW_W + 6, at[1], at[2] - PLAY_NOW_W - 6, at[3]]);
    } else if has_progress {
        cancel(ui, at);
    } else if on {
        let hover = ui.hit(at, Own::Play);
        // A soft glow under it, stronger under the mouse.
        ui.c.round_argb([at[0] - 3, at[1] - 3, at[2] + 6, at[3] + 6], 13, with_alpha(ROSE_BRIGHT, 0.10 + 0.16 * hover));
        ui.c.gradient_h_argb(at, 10, mix(with_alpha(ROSE_BRIGHT, 1.0), with_alpha(ROSE_HOT, 1.0), hover), mix(with_alpha(ORANGE, 1.0), with_alpha(ORANGE_HOT, 1.0), hover));
        ui.c.stroke_round_argb(at, 10, 1.0, mix(0x40ffffff, 0xa0ffffff, hover));
        let label = t("launcher.play.label");
        let text_w = ui.c.width_in(kit::Face::Heading, label, 23, 600);
        let from = at[0] + (at[2] - text_w - 26) / 2;
        let (tx, ty) = (from as f32, at[1] as f32 + at[3] as f32 * 0.5);
        ui.c.triangle_argb([(tx, ty - 8.0), (tx, ty + 8.0), (tx + 13.5, ty)], with_alpha(INK_DARK, 1.0));
        ui.c.heading(label, [from + 26, at[1] + 1, text_w + 6, at[3]], 23, INK_DARK, LINE);
    } else {
        ui.c.round_argb(at, 10, 0xff2b1f3f);
        ui.c.stroke_round_argb(at, 10, 1.0, 0x24ffffff);
        ui.c.heading(t("launcher.bar.busy"), at, 18, DIM, LINE | DT_CENTER);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Everything green; the upscaler's chip DLSS's where `dlss` (NVIDIA
    /// DLSS chosen on an RTX card), else FSR's.
    fn all_green(dlss: bool) -> Seen {
        let known = Summary { known: true, problems: 0, recommended: 0 };
        let warm = CacheHealth::Warm(super::super::super::CacheCounts { shaders_fresh: true, shaders_any: true, ..Default::default() });
        let good = Some(Level::Good);
        Seen { game: true, engine: good, dlss, upscaler: good, checks: known, runtimes: known, cache: warm }
    }

    /// All green reads "Ready to play", with DLSS and without (an AMD card,
    /// or FSR chosen on an RTX one); the same six checks either way.
    #[test]
    fn all_green_is_ready_to_play_on_every_card() {
        for dlss in [true, false] {
            let checks = readiness(&all_green(dlss));
            assert!(checks.iter().all(|c| c.tone == Tone::Good), "{dlss}: {checks:?}");
            assert_eq!(headline(&checks), ("Ready to play".to_owned(), Tone::Good));
            assert_eq!(checks[2].name == "launcher.ready.dlss", dlss);
        }
        // The engine's and the upscaler's chips say what their rows on the
        // Components page say, and open it (2026-12-10, the shell's joins):
        // DLSS's files missing where DLSS is chosen are amber there.
        let rtx = readiness(&Seen { upscaler: Some(Level::Recommended), ..all_green(true) });
        assert_eq!((rtx[2].tone, rtx[2].opens), (Tone::Warn, Page::Runtimes));
        assert_eq!(headline(&rtx).0, "1 thing to look at");
        let fsr = readiness(&Seen { upscaler: Some(Level::Problem), ..all_green(false) });
        assert_eq!((fsr[2].tone, fsr[2].opens), (Tone::Bad, Page::Runtimes));
    }

    /// The game not chosen comes first, whatever else there is; then the
    /// count of what wants a look; then "checking" until every look is done.
    #[test]
    fn the_headline_says_what_to_do_next() {
        let none = Seen { game: false, ..all_green(false) };
        let checks = readiness(&none);
        assert_eq!((checks[0].tone, checks[0].opens), (Tone::Bad, Page::Home));
        assert_eq!(headline(&checks), ("Choose your game".to_owned(), Tone::Bad));

        let two = Seen { checks: Summary { known: true, problems: 0, recommended: 3 }, cache: CacheHealth::Cold, ..all_green(false) };
        let checks = readiness(&two);
        assert_eq!((checks[3].tone, checks[3].opens), (Tone::Warn, Page::Checks));
        assert_eq!((checks[5].tone, checks[5].opens), (Tone::Warn, Page::Settings));
        assert_eq!(headline(&checks), ("2 things to look at".to_owned(), Tone::Warn));

        let problem = Seen { runtimes: Summary { known: true, problems: 1, recommended: 0 }, ..all_green(true) };
        let checks = readiness(&problem);
        assert_eq!((checks[4].tone, checks[4].opens), (Tone::Bad, Page::Runtimes));
        assert_eq!(headline(&checks).1, Tone::Bad, "red where something stops play");

        let looking = Seen { checks: Summary::default(), engine: None, upscaler: None, cache: CacheHealth::Checking, ..all_green(false) };
        let checks = readiness(&looking);
        assert_eq!([checks[1].tone, checks[2].tone, checks[3].tone, checks[5].tone], [Tone::Busy; 4]);
        assert_eq!(headline(&checks), ("Checking your PC...".to_owned(), Tone::Busy));
        // Larp's files not found: red, as the engine's row on the Components
        // page (amber until 2026-12-10, the shell's joins).
        assert_eq!(readiness(&Seen { engine: Some(Level::Problem), ..all_green(true) })[1].tone, Tone::Bad);
        // Shaders out of date or pipelines to warm: amber, never red.
        let stale = CacheHealth::NeedsWork(super::super::super::CacheCounts { shaders_any: true, used_missing: 12, ..Default::default() });
        assert_eq!(readiness(&Seen { cache: stale, ..all_green(false) })[5].tone, Tone::Warn);
    }

    #[test]
    fn your_pc_names_fit_the_slim_panel() {
        assert_eq!(without_maker("NVIDIA GeForce RTX 5070 Ti"), "GeForce RTX 5070 Ti");
        assert_eq!(without_maker("AMD Radeon RX 9070 XT"), "Radeon RX 9070 XT");
        assert_eq!(without_maker("AMD Ryzen 7 9800X3D"), "Ryzen 7 9800X3D");
        assert_eq!(without_maker("Intel Core i9-14900KF"), "Core i9-14900KF");
        assert_eq!(without_maker("Radeon RX 6800"), "Radeon RX 6800");
        assert_eq!(without_maker("AMD "), "AMD", "nothing but the maker: kept");
    }

    /// The tabs' numbers: PC Checks and Components (the Runtimes page)
    /// alone, everything worth a look, red with a problem among them.
    #[test]
    fn badges_count_what_wants_a_look() {
        let checks = Summary { known: true, problems: 1, recommended: 2 };
        let runtimes = Summary { known: true, problems: 0, recommended: 4 };
        assert_eq!(badge_of(Page::Checks, checks, runtimes), (3, Tone::Bad));
        assert_eq!(badge_of(Page::Runtimes, checks, runtimes), (4, Tone::Warn));
        for page in [Page::Home, Page::Settings, Page::Info, Page::Console] {
            assert_eq!(badge_of(page, checks, runtimes).0, 0, "{page:?}");
        }
        assert_eq!(badge_of(Page::Checks, Summary::default(), runtimes).0, 0, "nothing until the look is done");
    }
}
