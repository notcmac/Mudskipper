//! The window's frame (2026-12-10, the launcher rework): what stands behind
//! the pages, the top bar with the name and the pages' tabs with their
//! number badges, and the slim left panel with the Console, the ways to
//! reach us and Info at its foot.
//!
//! PLAY and the state of things under it stand in the middle of the Play page
//! (`Page::Home`) and nowhere else (2026-12-30; a bar along the bottom held
//! both before, and the panel "Your PC" and "Next run"). That page has no bar
//! and no panel either: the tabs and the left buttons stand on its own ground.
//! On the others the left panel's top says what is worth saying from there
//! ([`state_aside`]), and opens the Play page.
//!
//! The tabs stand along the top, as the launcher had them before
//! (the first shape, the same evening, had the pages down the left).

use std::path::Path;
use std::sync::atomic::Ordering;

use mudskipper_core::i18n::{format as tf, text as t};
use windows_sys::Win32::Graphics::Gdi::{DT_CENTER, DT_END_ELLIPSIS, DT_RIGHT, DT_WORDBREAK};

use super::kit::{self, AMBER, Button, CHIP_H, DIM, FAINT, Face, INK, INK_DARK, Icon, LINE, NIGHT, ORANGE, ORANGE_HOT, ROSE, ROSE_BRIGHT, ROSE_HOT, Rect, SUBTEXT, Tone, Ui, mix, with_alpha};
use super::super::health::Summary;
use super::super::runtimes::{self, Id, Level};
use super::super::{BUSY, CacheHealth, PLAY_NOW_FITS, Progress};
use super::{Own, PLAYING, Page, SIDE_W, State, TOP_H, What, assets, engine_tag, lang, lh, lw, usable, version};

/// The top bar's and the left panel's ground, and the first setup's foot's:
/// a shade darker than the page. (The Play page has neither, 2026-12-30.)
pub(super) const SIDE_RGB: u32 = 0x110b1b;
pub(super) const BAR_RGB: u32 = 0x0e0916;
/// Close's red under the mouse.
const CLOSE_RGB: u32 = 0xd9385e;

/// PLAY's size on Home, and the height of what stands under it: the line of
/// state with what is wrong, or the running job.
pub(super) const PLAY_W: i32 = 230;
pub(super) const PLAY_H: i32 = 50;
pub(super) const STATE_H: i32 = 76;
/// The widest that gets, and a job's bar in it (as wide as the game's row).
pub(super) const STATE_W: i32 = 540;
const JOB_W: i32 = 470;
/// The widest PLAY's place gets on Home for a language's longer words.
const PLAY_MOST: i32 = 340;
/// The height of PLAY NOW and CANCEL, in the middle of PLAY's place.
const PAIR_H: i32 = 44;
/// The room between two halves of PLAY's place, and its corners.
pub(super) const HALVES: i32 = 6;
const PLAY_R: i32 = 10;
/// A tab that is its picture alone, with the gap after it.
pub(super) const SMALL_TAB_W: i32 = 42;

/// What stands behind everything, the top bar and the left buttons too: the
/// dusk-plum night with a soft rose glow from the top right and a plum one
/// from the bottom left (in the skin's own colours, `skin.rs`, since
/// 2026-12-18).
pub(super) fn backdrop(ui: &mut Ui) {
    use super::skin::{GLOW_FOOT, GLOW_TOP, HAZE};
    let c = ui.c;
    // (The layout as large as it is now, 2026-12-11.)
    let (width, height) = (lw(), lh());
    c.fill_rect_argb([0, 0, width, height], with_alpha(NIGHT, 1.0));
    c.gradient_v_argb([0, 0, width, height], with_alpha(HAZE, 0.19), with_alpha(HAZE, 0.0));
    c.radial_glow(width - 60, TOP_H - 80, 560, 380, 0x3400_0000 | GLOW_TOP);
    c.radial_glow(SIDE_W + 120, height + 120, 520, 320, 0x3000_0000 | GLOW_FOOT);
    super::cyber::edge(ui);
}

/// The tabs that are their picture alone so that all of them fit `room`: as
/// few as it takes, those used least first (2026-12-28, the eighth tab).
pub(super) fn small_tabs(width_of: impl Fn(Page) -> i32, room: i32) -> Vec<Page> {
    let mut left: i32 = Page::TABS.into_iter().map(&width_of).sum();
    let mut small = Vec::new();
    for page in [Page::Benchmark, Page::Achievements, Page::Saves] {
        if left <= room {
            break;
        }
        left -= width_of(page) - SMALL_TAB_W;
        small.push(page);
    }
    small
}

/// A page's picture on its tab.
pub(super) fn icon_of(page: Page) -> Icon {
    match page {
        // (The Play page since 2026-12-30: a house before.)
        Page::Home => Icon::Play,
        // 2026-12-17. Direct links for both libraries.
        Page::Saves => Icon::Folder,
        Page::Mods => Icon::Layers,
        Page::Market => Icon::Bag,
        Page::Achievements => Icon::Star,
        Page::Benchmark => Icon::Stopwatch,
        // (A checklist since 2026-12-11; the shield before.)
        Page::Checks => Icon::Checklist,
        Page::Settings => Icon::Settings,
        Page::Info => Icon::Info,
        Page::Console => Icon::Terminal,
        // (Components has no tab since 2026-12-11: its picture is its
        // page's empty state's.)
        Page::Runtimes => Icon::Layers,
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

/// The back arrow's width.
const BACK_W: i32 = 34;

/// The top bar: the logo, the name and the engine the next run plays, then
/// the pages' tabs (an icon, the name, a number where the page has things to
/// look at; the open one filled in the rose-to-orange accent), and the
/// window's buttons on the right. Its empty parts drag the window. (On the
/// Play page they stand on the page's own ground, no bar and no line under it.)
pub(super) fn top_bar(ui: &mut Ui, s: &State) {
    // (Across the layout's width now, 2026-12-11.)
    let width = lw();
    if s.page != Page::Home {
        ui.c.fill_rect_argb([0, 0, width, TOP_H], with_alpha(SIDE_RGB, 1.0));
        // (Its line over the page from the left panel's edge.)
        ui.c.fill_rect_argb([SIDE_W, TOP_H - 1, width - SIDE_W, 1], 0x16ffffff);
    }
    ui.c.image(assets().logo, [14, 8, 36, 36]);
    ui.c.heading("MUDSKIPPER", [58, 7, SIDE_W - 62, 22], 17, INK, LINE);
    // (Whole, up to the back arrow: the longer of the two names a little smaller.)
    let (tag, room) = (engine_tag(&s.choices), SIDE_W - 54 - BACK_W);
    let size = [12, 11].into_iter().find(|&size| ui.c.text_width(tag, size, 600) <= room).unwrap_or(10);
    ui.c.text(tag, [58, 28, room, 16], size, 600, ROSE, LINE);
    // One step back, before the tabs, on every page but Home (2026-12-23; not on Home
    // since 2026-12-30). Its place is kept where it does not show: nothing moves.
    if s.page != Page::Home {
        let at = [SIDE_W + 8 - BACK_W, 8, BACK_W, 36];
        let hover = ui.hit(at, Own::Back);
        ui.c.round_argb(at, 8, mix(0x12ffffff, 0x2affffff, hover));
        ui.icon(Icon::Left, at, 13, mix(0xff00_0000 | SUBTEXT, 0xff00_0000 | INK, hover) & 0x00ff_ffff);
    }

    let (checks, runtimes) = summaries(s);
    let mut x = SIDE_W + 16;
    // Every tab's name whole where they all fit before the window's buttons
    // (2026-12-18: "Ready Che..." with its badge was cut though
    // there was room); an equal share each, names cut, only where they do
    // not (a long language on a small layout).
    let room = width - 3 * 46 - 12 - x;
    let width_of = |page: Page| 38 + ui.c.text_width(t(page.name()), 14, 600) + 14 + if badge_of(page, checks, runtimes).0 > 0 { 30 } else { 0 } + 8;
    // Where they do not all fit, some are their picture alone and the others
    // keep their names (2026-12-22, the seventh tab).
    let smaller = small_tabs(width_of, room);
    let whole: i32 = Page::TABS.into_iter().map(|page| if smaller.contains(&page) { SMALL_TAB_W } else { width_of(page) }).sum();
    let small = |page: Page| smaller.contains(&page);
    for (n, page) in Page::TABS.into_iter().enumerate() {
        let name = t(page.name());
        let (count, tone) = badge_of(page, checks, runtimes);
        let badge_w = if count > 0 { 30 } else { 0 };
        // 2026-12-17. Reserve room for the badge and window controls in every locale.
        let cap = if whole <= room { i32::MAX } else { room / Page::TABS.len() as i32 - 58 - badge_w };
        let name_w = ui.c.text_width(name, 14, 600).min(cap);
        let small = small(page);
        let tab_w = if small { SMALL_TAB_W - 6 } else { 38 + name_w + 14 + badge_w };
        let at = [x, 8, tab_w, 36];
        let open = s.page == page || (s.page == Page::Runtimes && page == Page::Checks);
        let hover = ui.hit(at, Own::Nav(page));
        let ink = if open {
            ui.c.gradient_h_argb(at, 8, with_alpha(ROSE_BRIGHT, 1.0), with_alpha(ORANGE, 1.0));
            INK_DARK
        } else {
            ui.c.round_argb(at, 8, with_alpha(0xffffff, 0.09 * hover));
            mix(0xff00_0000 | SUBTEXT, 0xff00_0000 | INK, hover) & 0x00ff_ffff
        };
        if small {
            ui.icon(icon_of(page), at, 15, ink);
        } else {
            ui.icon(icon_of(page), [at[0] + 12, at[1], 18, at[3]], 15, ink);
            ui.c.text(name, [at[0] + 38, at[1] - 1, name_w + 4, at[3]], 14, 600, ink, LINE);
        }
        // (On the open tab's accent the number stands dark, to be read.)
        let (fill, text) = if open { (INK_DARK, INK) } else { (tone.rgb(), INK_DARK) };
        ui.badge_in(kit::key("nav.badge", n as u64), at[0] + at[2] - 10, at[1] + at[3] / 2, count, fill, text);
        x += at[2] + 6;
    }
    window_buttons(ui);
}

/// Minimise, maximise and close, top right. (Out of [`top_bar`] for the first
/// setup too, 2026-12-22.)
pub(super) fn window_buttons(ui: &mut Ui) {
    let width = lw();
    // Maximise shows the restore picture while the window fills the screen,
    // maximised or full screen (2026-12-11).
    let size_icon = if super::filled() { Icon::Restore } else { Icon::Maximize };
    for (n, (own, icon)) in [(Own::Close, Icon::Close), (Own::Maximize, size_icon), (Own::Minimize, Icon::Minimize)].into_iter().enumerate() {
        let at = [width - 46 * (n as i32 + 1), 0, 46, 32];
        let hover = ui.hit(at, own);
        let fill = if own == Own::Close { with_alpha(CLOSE_RGB, hover) } else { with_alpha(0xffffff, 0.12 * hover) };
        ui.c.fill_rect_argb(at, fill);
        ui.icon(icon, at, 10, mix(0xff00_0000 | SUBTEXT, 0xffffffff, hover) & 0x00ff_ffff);
    }
}

/// The left panel's margin at its sides, and the room under its foot: as
/// much as under the last things on Home, so that they stand on one line.
const SIDE_PAD: i32 = 12;
pub(super) const FOOT_PAD: i32 = 18;

/// One of the left buttons' height, and from one's top to the next one's.
const LEFT_H: i32 = 32;
const LEFT_STEP: i32 = 38;

/// The slim left panel (2026-12-30: always there, and no wider than its
/// buttons need in the longest language): at its foot the Console (marked
/// while its page is open), "Report a problem", Discord, GitHub and the small
/// Info button with the version, at the same place on every page. On the Play
/// page they stand on its own ground; on the others the panel has its own, and
/// what is worth saying at its top ([`state_aside`]).
pub(super) fn left_panel(ui: &mut Ui, s: &State, checks: &[Check; CHECKS]) {
    let bottom = lh();
    ui.bound([0, TOP_H, SIDE_W, bottom - TOP_H]);
    let (x, most) = (SIDE_PAD, SIDE_W - 2 * SIDE_PAD);
    if s.page != Page::Home {
        ui.c.fill_rect_argb([0, TOP_H, SIDE_W, bottom - TOP_H], with_alpha(SIDE_RGB, 1.0));
        ui.c.fill_rect_argb([SIDE_W - 1, TOP_H, 1, bottom - TOP_H], 0x16ffffff);
        state_aside(ui, s, checks, [x, TOP_H + 14, most]);
        // (A new install's block ends as Ready Check is seen, which this notices.)
        let _ = super::hub::required(s);
    }

    // The foot, from the top down: three buttons of one size, as wide as the
    // longest of them needs, GitHub, then Info beside the version.
    let foot = bottom - FOOT_PAD - CHIP_H - 32;
    let console = Button::secondary(t(Page::Console.name())).icon(Icon::Terminal).active(s.page == Page::Console);
    // (2026-12-26: a report is one click from every page.)
    let problem = Button::secondary(t("launcher.bug_report.label")).icon(Icon::Help);
    let discord = Button::secondary(t("launcher.nav.discord")).icon(Icon::Chat);
    let w = [&console, &problem, &discord].map(|b| ui.button_w(b)).into_iter().max().unwrap_or(most).min(most);
    let at = [3, 2, 1].map(|n| [x, foot - n * LEFT_STEP, w, LEFT_H]);
    ui.button(at[0], &console, Own::Nav(Page::Console));
    ui.button(at[1], &problem, Own::Problem);
    super::lit_after_a_crash(ui, at[1]);
    ui.button(at[2], &discord, Own::Discord);
    // (A quiet line while there was no link. Since 2026-12-12 late evening
    // the repository is public: the line opens it, brighter under the mouse.)
    // (And it shows the link itself since the same night: the repository's address in
    // the accent, as a link reads, at 13 px where it fits the panel, else
    // 12 px, else without its host.)
    let room = most - 40;
    match super::github_link() {
        Some(url) => {
            let full = url.trim_start_matches("https://");
            let (shown, size) = if ui.c.text_width(full, 13, 600) <= room {
                (full, 13)
            } else if ui.c.text_width(full, 12, 600) <= room {
                (full, 12)
            } else {
                (full.trim_start_matches("github.com/"), 13)
            };
            let hover = ui.hit([x, foot, (36 + ui.c.text_width(shown, size, 600) + 4).min(most), 26], Own::Do(What::Github));
            let ink = mix(0xff00_0000 | ROSE, 0xff00_0000 | ROSE_BRIGHT, hover) & 0x00ff_ffff;
            ui.icon(Icon::Code, [x + 12, foot, 16, 26], 14, ink);
            ui.c.text(shown, [x + 36, foot, room, 26], size, 600, ink, LINE);
        }
        None => {
            ui.icon(Icon::Code, [x + 12, foot, 16, 26], 14, FAINT);
            ui.c.text(t("launcher.nav.github"), [x + 36, foot, room, 26], 13, 400, DIM, LINE);
        }
    }
    let name = t(Page::Info.name());
    let name_w = ui.c.text_width(name, 12, 600);
    let info = [x, foot + 32, 10 + 14 + 6 + name_w + 12, CHIP_H];
    let hover = ui.hit(info, Own::Nav(Page::Info));
    let ink = if s.page == Page::Info {
        ui.c.gradient_h_argb(info, CHIP_H / 2, with_alpha(ROSE_BRIGHT, 1.0), with_alpha(ORANGE, 1.0));
        INK_DARK
    } else {
        ui.c.round_argb(info, CHIP_H / 2, mix(0x16ffffff, 0x2affffff, hover));
        ui.c.stroke_round_argb(info, CHIP_H / 2, 1.0, mix(0x2cffffff, 0x50ffffff, hover));
        mix(0xff00_0000 | SUBTEXT, 0xff00_0000 | INK, hover) & 0x00ff_ffff
    };
    ui.icon(Icon::Info, [info[0] + 10, info[1], 14, info[3]], 12, ink);
    ui.c.text(name, [info[0] + 30, info[1] - 1, name_w + 4, info[3]], 12, 600, ink, LINE);
    let after = info[0] + info[2] + 10;
    ui.c.text(version(), [after, info[1], x + w - 4 - after, info[3]], 12, 400, DIM, LINE | DT_RIGHT);
    ui.unbound();
}

/// One of the readiness checks: its name (a catalog key), how it stands, and
/// the page that fixes it.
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
    /// plays (cmac's, or Mudskipper's own); `None` until its look has it.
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

/// How many readiness checks there are (six until 2026-12-11).
pub(super) const CHECKS: usize = 5;

/// The worse of two chips' colours: red over amber over the grey of a look
/// not done over green (2026-12-11, for the Engine chip that took in the
/// Components chip's).
fn worse(a: Tone, b: Tone) -> Tone {
    let rank = |t: Tone| match t {
        Tone::Bad => 3,
        Tone::Warn => 2,
        Tone::Busy => 1,
        _ => 0,
    };
    if rank(b) > rank(a) { b } else { a }
}

/// The readiness checks, the same five on every card: the
/// game, the engine, the upscaler's files (DLSS's where it is chosen on an
/// NVIDIA RTX card, else AMD FidelityFX's), the PC checks and the shaders
/// (the shader cache, or cmac's pipelines). The engine's and the upscaler's
/// say what their rows on the Components page say, and open it (2026-12-10,
/// the shell's joins). The Components chip went on 2026-12-11: what it said, the rest of what the engine
/// needs to run, is in the Engine chip's colour since.
pub(super) fn readiness(seen: &Seen) -> [Check; CHECKS] {
    let upscaler = Check {
        name: if seen.dlss { "launcher.ready.dlss" } else { "launcher.ready.fsr" },
        tone: tone_of_row(seen.upscaler),
        opens: Page::Runtimes,
    };
    [
        // Without the game nothing plays: red, and Home's first step is to choose it.
        Check { name: "launcher.ready.game", tone: if seen.game { Tone::Good } else { Tone::Bad }, opens: Page::Home },
        Check { name: "launcher.ready.engine", tone: worse(tone_of_row(seen.engine), tone_of(seen.runtimes)), opens: Page::Runtimes },
        upscaler,
        Check { name: "launcher.ready.checks", tone: tone_of(seen.checks), opens: Page::Checks },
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
pub(super) fn headline(checks: &[Check; CHECKS]) -> (String, Tone) {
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
#[cfg_attr(not(test), allow(unused_variables))]
fn rows(s: &State, dlss: bool) -> [Option<Level>; 2] {
    #[cfg(test)]
    if let Some(sample) = s.sample {
        return sample.rows;
    }
    let engine = Id::Cmac;
    let upscaler = if dlss { Id::Dlss } else { Id::FidelityFx };
    [runtimes::level_of(engine), runtimes::level_of(upscaler)]
}

/// The line under PLAY, and its colour: the game running, a job working, or
/// the checks' own headline.
pub(super) fn line_now(checks: &[Check; CHECKS]) -> (String, Tone) {
    if is_playing() {
        (t("launcher.ready.playing").to_owned(), Tone::Accent)
    } else if BUSY.load(Ordering::Acquire) {
        (t("launcher.ready.working").to_owned(), Tone::Accent)
    } else {
        headline(checks)
    }
}

/// How long a job's bar stands before the line under it says why, in
/// milliseconds.
const STANDS_MS: u64 = 5_000;

/// 2026-12-23. Whether the job shown runs ahead, with nobody waiting for Play: the shaders
/// prepared as the launcher opens. They are a job of their own then, and its bar goes from
/// nothing to full with them. (It went by the time of all three steps, and the other two run
/// only at Play: this one worked for two minutes, came to 2% and was gone, "step 1 does
/// nothing".)
fn ahead() -> bool {
    !BUSY.load(Ordering::Acquire)
}

/// The job `p` in words over its bar: its step too, where it has several.
pub(super) fn job_title(p: &Progress) -> String {
    if p.steps > 1 && !ahead() { tf("launcher.bar.step", &[&p.step, &p.steps, &p.title]) } else { p.title.clone() }
}

/// The bar of the job `p`, `count` how far its step is ([`Ui::glide`]); the one under PLAY and
/// the first setup's.
pub(super) fn job_bar(ui: &mut Ui, p: &Progress, count: Option<f32>) -> kit::Glide {
    let (key, fed) = if ahead() {
        (1, kit::Fed { step: 1, steps: 1, count, left: None })
    } else {
        (0, kit::Fed { step: p.step, steps: p.steps, count, left: super::super::countdown::left() })
    };
    ui.glide(kit::key("job-progress", key), fed)
}

/// No job is shown: its bar starts afresh next time, where it is `over` too.
pub(super) fn job_bar_end(ui: &mut Ui, over: bool) {
    if over {
        ui.glide_end(kit::key("job-progress", 0));
    }
    ui.glide_end(kit::key("job-progress", 1));
}
/// The line under a job's bar (2026-12-22: the bar must never
/// stand still without saying why): the job's own `detail`, and before it,
/// once the bar has stood `still` milliseconds, the step's name (`title`)
/// and `why` the bar waits: no higher count for so many seconds, a count
/// that went back to an earlier point (another pass counts again, and the
/// bar never goes back), or a step that gives no count right now (one that
/// has yet to start counting, or one that saves what the step before made
/// and has none).
pub(super) fn under_bar(title: &str, detail: &str, why: kit::Stands, still: u64) -> String {
    if still < STANDS_MS {
        return detail.to_owned();
    }
    let why = match why {
        kit::Stands::Quiet => tf("launcher.bar.still", &[&title, &(still / 1_000)]),
        kit::Stands::Behind => tf("launcher.bar.again", &[&title]),
        kit::Stands::NoCount => tf("launcher.bar.no_count", &[&title]),
    };
    if detail.is_empty() { why } else { format!("{why}  \u{00b7}  {detail}") }
}

/// The running job as the lines under PLAY show it.
struct JobSeen {
    title: String,
    percent: String,
    ratio: Option<f32>,
    done: bool,
    /// What it counts and its time, or why the bar stands ([`under_bar`]).
    under: String,
}

impl JobSeen {
    fn ink(&self) -> u32 {
        if self.done { kit::TEAL } else { ROSE_BRIGHT }
    }
}

/// The running job, where one is shown; else its bar is put away. Once in a
/// paint: the bar moves on by it.
fn job_now(ui: &mut Ui, s: &State) -> Option<JobSeen> {
    let Some(p) = &s.progress else {
        // (Kept while a job prepares, 2026-12-22: between its stages a job has
        // no bar for a moment, and the next stage's goes on from where this
        // one stood. Gone once the game runs or the job is over.)
        job_bar_end(ui, !BUSY.load(Ordering::Acquire) || is_playing());
        return None;
    };
    // (The fill and its percent glide between the engine's few reports a
    // second at the screen's pace, 2026-12-20: they jumped to each one.)
    // One bar for the whole job since 2026-12-22 (never a
    // jump, never back, never standing without a word; `Ui::glide`):
    // each step's own count took the fill back to nothing at the next
    // step and at every new pass, and the step that saves the pipelines
    // showed 100% in teal for as long as it worked. Teal and full only
    // once the last step's count is at its end.
    let count = (p.total > 0).then(|| p.done.min(p.total) as f32 / p.total as f32);
    let bar = job_bar(ui, p, count);
    let done = bar.done();
    // (Nothing counted and nothing shown yet: the moving piece, as before.)
    let ratio = (count.is_some() || bar.shown > 0.0).then_some(bar.shown);
    let percent = ratio.map_or_else(|| t("launcher.ready.working").to_owned(), |r| format!("{}%", (r * 100.0 + 1e-3).floor() as u32));
    let still = if done { 0 } else { bar.still(ui.now()) };
    Some(JobSeen { title: job_title(p), percent, ratio, done, under: under_bar(&p.title, &p.detail, bar.stands(), still) })
}

/// What the launcher last said, where it is worth a line, and its colour.
fn last_said(s: &State) -> Option<(&str, u32)> {
    (!lang::is_idle(&s.status)).then(|| (s.status.as_str(), if lang::is_error(&s.status) { AMBER } else { SUBTEXT }))
}

/// Whether a check is one to look at.
fn is_wrong(check: &Check) -> bool {
    matches!(check.tone, Tone::Bad | Tone::Warn)
}

/// PLAY in the middle of Home, in `at`, and `under` it how things stand
/// (2026-12-30, both in a bar along the bottom before): the running job with
/// its bar, else one quiet line. Only where a check is not good its chip
/// stands under the line, and a click opens the page that fixes it. (The
/// game's own has none here: its row on the page asks for it.)
pub(super) fn large_play(ui: &mut Ui, s: &State, checks: &[Check; CHECKS], at: Rect, under: Rect) {
    play_button(ui, s, at);
    let [x, y, w, h] = under;
    if let Some(job) = job_now(ui, s) {
        let (x, w) = (x + (w - w.min(JOB_W)) / 2, w.min(JOB_W));
        let percent_w = ui.c.text_width(&job.percent, 14, 700) + 4;
        ui.dot(x + 6, y + 10, Tone::Accent, true);
        ui.c.text(&job.title, [x + 20, y, w - 32 - percent_w, 20], 14, 600, INK, LINE);
        ui.c.text(&job.percent, [x + w - percent_w, y, percent_w, 20], 14, 700, job.ink(), LINE | DT_RIGHT);
        ui.progress([x, y + 26, w, 8], job.ratio, job.done);
        ui.c.text(&job.under, [x, y + 40, w, h - 40], 13, 400, SUBTEXT, DT_WORDBREAK | DT_END_ELLIPSIS);
        return;
    }
    let (line, tone) = line_now(checks);
    let working = BUSY.load(Ordering::Acquire) && !is_playing();
    // The chips of what is wrong, as many as there is room for.
    let (mut chips, mut chips_w) = (Vec::new(), -8);
    for (n, check) in checks.iter().enumerate().filter(|(_, c)| is_wrong(c) && c.opens != Page::Home) {
        let chip_w = ui.chip_w(t(check.name));
        if chips_w + 8 + chip_w > w {
            break;
        }
        chips_w += 8 + chip_w;
        chips.push((n, check, chip_w));
    }
    // What the launcher last said stands under the line, or beside it where
    // the chips are under it.
    let said = last_said(s);
    let beside = said.filter(|_| !chips.is_empty());
    let line_w = ui.c.text_width(&line, 14, 600).min(w - 18);
    let beside_w = beside.map_or(0, |(text, _)| ui.c.text_width(text, 13, 400).min(w - 18 - line_w - 16).max(0));
    let from = x + (w - 18 - line_w - if beside_w > 0 { 16 + beside_w } else { 0 }) / 2;
    ui.dot(from + 6, y + 11, tone, working);
    ui.c.text(&line, [from + 18, y, line_w + 2, 22], 14, 600, SUBTEXT, LINE);
    if let Some((text, ink)) = beside {
        ui.c.text(text, [from + 18 + line_w + 16, y, beside_w + 2, 22], 13, 400, ink, LINE);
    } else if let Some((text, ink)) = said {
        ui.c.text(text, [x, y + 28, w, h - 28], 13, 400, ink, DT_CENTER | DT_WORDBREAK | DT_END_ELLIPSIS);
    }
    let mut cx = x + (w - chips_w) / 2;
    for (n, check, chip_w) in chips {
        let at = [cx, y + 34, chip_w, CHIP_H];
        let hover = ui.hit_round(at, Own::Chip(n as u8));
        ui.chip(cx, at[1], t(check.name), check.tone);
        ui.c.round_argb(at, CHIP_H / 2, with_alpha(0xffffff, 0.10 * hover));
        cx += chip_w + 8;
    }
}

/// How things stand at the top of the left panel, from `x`, `y` and `w` wide,
/// on every page but the Play page, which a press opens: the running job with
/// its bar, the game running or closing, a check that is not good, an error.
/// Nothing at all where there is nothing to say of these.
fn state_aside(ui: &mut Ui, s: &State, checks: &[Check; CHECKS], [x, y, w]: [i32; 3]) {
    const PAD: i32 = 10;
    let (left, room) = (x + PAD, w - 2 * PAD);
    let card = |ui: &mut Ui, h: i32| {
        let at = [x, y, w, h];
        let hover = ui.hit(at, Own::ToPlay);
        ui.c.round_argb(at, PLAY_R, mix(0x0effffff, 0x20ffffff, hover));
        ui.c.stroke_round_argb(at, PLAY_R, 1.0, mix(0x1cffffff, with_alpha(ROSE_BRIGHT, 0.60), hover));
    };
    if let Some(job) = job_now(ui, s) {
        let percent_w = ui.c.text_width(&job.percent, 12, 700) + 4;
        let under_w = room - percent_w - 6;
        let under_h = ui.c.text_height(&job.under, under_w, 12, 400).clamp(18, 64);
        // (The title whole, on as many lines as it needs: it is long in most languages.)
        let title_h = ui.c.text_height(&job.title, room, 12, 600).clamp(18, 54);
        card(ui, 8 + title_h + 5 + 5 + 6 + under_h + 9);
        ui.c.text(&job.title, [left, y + 8, room, title_h], 12, 600, INK, DT_WORDBREAK | DT_END_ELLIPSIS);
        let y = y + title_h - 18;
        ui.progress([left, y + 31, room, 5], job.ratio, job.done);
        ui.c.text(&job.percent, [x + w - PAD - percent_w, y + 41, percent_w, 18], 12, 700, job.ink(), LINE | DT_RIGHT);
        ui.c.text(&job.under, [left, y + 42, under_w, under_h], 12, 400, DIM, DT_WORDBREAK | DT_END_ELLIPSIS);
        return;
    }
    let runs = is_playing() || BUSY.load(Ordering::Acquire);
    let wrong = checks.iter().filter(|c| is_wrong(c)).count();
    let line = if is_playing() && matches!(stop_shown(), super::super::stop::Shown::Closing(_) | super::super::stop::Shown::Ending) {
        Some((t("launcher.hub.closing").to_owned(), Tone::Accent))
    } else if runs || wrong > 0 {
        let (line, tone) = line_now(checks);
        // (By its name where it is the only one.)
        let only = checks.iter().find(|c| is_wrong(c)).filter(|c| !runs && wrong == 1 && c.opens != Page::Home);
        Some((only.map_or(line, |c| t(c.name).to_owned()), tone))
    } else {
        None
    };
    // (What a run says of itself, the seconds left to close say; else an error alone.)
    let said = last_said(s).filter(|_| runs || lang::is_error(&s.status));
    if line.is_none() && said.is_none() {
        return;
    }
    let line_h = if line.is_some() { 20 } else { 0 };
    let said_h = said.map_or(0, |(text, _)| ui.c.text_height(text, room, 12, 400).min(80));
    card(ui, 7 + line_h + if said.is_some() { 2 + said_h } else { 0 } + 9);
    if let Some((label, tone)) = line {
        let label_w = room - 16 - 14;
        let size = [13, 12, 11].into_iter().find(|&size| ui.c.text_width(&label, size, 600) <= label_w).unwrap_or(11);
        ui.dot(left + 4, y + 18, tone, runs);
        ui.c.text(&label, [left + 16, y + 7, label_w + 2, 20], size, 600, if runs { INK } else { tone.rgb() }, LINE);
        ui.icon(Icon::Right, [x + w - PAD - 10, y + 8, 10, 20], 9, SUBTEXT);
    }
    if let Some((text, ink)) = said {
        ui.c.text(text, [left, y + 7 + line_h + 2, room, said_h], 12, 400, ink, DT_WORDBREAK | DT_END_ELLIPSIS);
    }
}

/// Whether the game is being played, as PLAY and the line under it show it.
fn is_playing() -> bool {
    #[cfg(test)]
    if SHOWN_FOR_TEST.get().is_some() {
        return true;
    }
    PLAYING.load(Ordering::Acquire)
}

/// What Stop is at while the game is played (`launcher::stop`).
fn stop_shown() -> super::super::stop::Shown {
    #[cfg(test)]
    if let Some(shown) = SHOWN_FOR_TEST.get() {
        return shown;
    }
    super::super::stop::shown()
}

#[cfg(test)]
thread_local! {
    /// For the pictures: PLAY as while the game is played, Stop at this.
    static SHOWN_FOR_TEST: std::cell::Cell<Option<super::super::stop::Shown>> = const { std::cell::Cell::new(None) };
}

/// For the pictures (tests only, this thread's alone): PLAY's place as
/// while the game is played, with Stop at `shown`; `None`: as it is.
#[cfg(test)]
pub(super) fn playing_for_test(shown: Option<super::super::stop::Shown>) {
    SHOWN_FOR_TEST.set(shown);
}

/// CANCEL's look, in PLAY's place: what a press there ends (a job, and since
/// 2026-12-22 the running game, `label` STOP).
fn ending_button(ui: &mut Ui, at: Rect, label: &str) {
    let at = place_for(ui, at, label);
    let hover = ui.hit(at, Own::Play);
    ui.c.round_argb(at, PLAY_R, mix(with_alpha(CLOSE_RGB, 0.20), with_alpha(CLOSE_RGB, 1.0), hover));
    ui.c.stroke_round_argb(at, PLAY_R, 1.0, mix(with_alpha(ROSE_BRIGHT, 0.80), 0xffffffff, hover));
    words(ui, at, label, mix(0xff00_0000 | ROSE_BRIGHT, 0xff00_0000 | INK, hover) & 0x00ff_ffff);
}

/// PLAY's place with nothing to press: `label` in grey.
fn resting_button(ui: &mut Ui, at: Rect, label: &str) {
    let at = place_for(ui, at, label);
    ui.c.round_argb(at, PLAY_R, 0xff2b1f3f);
    ui.c.stroke_round_argb(at, PLAY_R, 1.0, 0x24ffffff);
    words(ui, at, label, DIM);
}

/// The size of `label` where it has `room`: in the whole of PLAY's place or
/// smaller in a half of it (`at` is one or the other), smaller still where a
/// language's word is long.
fn fitting(ui: &Ui, at: Rect, label: &str, room: i32) -> i32 {
    let sizes: &[i32] = if at[3] == PLAY_H { &[20, 18, 16, 14] } else { &[15, 14, 13, 12] };
    let size = sizes.iter().copied().find(|&size| ui.c.width_in(Face::Heading, label, size, 600) <= room);
    #[cfg(test)]
    assert!(size.is_some(), "{label:?} is too long for {at:?}");
    size.unwrap_or(11)
}

/// The room `label` takes at `size`, the least it is made wider for, with its
/// margins.
fn wants(ui: &Ui, label: &str, size: i32) -> i32 {
    ui.c.width_in(Face::Heading, label, size, 600) + 20
}

/// PLAY's place `at`, wider about its middle where `label` needs it. (A half
/// of it stays as it is.)
fn place_for(ui: &Ui, at: Rect, label: &str) -> Rect {
    if at[3] == PLAY_H { widened(at, wants(ui, label, 16)) } else { at }
}

fn widened(at: Rect, wants: i32) -> Rect {
    let w = at[2].max(wants.min(PLAY_MOST));
    [at[0] - (w - at[2]) / 2, at[1], w, at[3]]
}

/// `label` in the middle of `at`, PLAY's place or a half of it.
fn words(ui: &mut Ui, at: Rect, label: &str, ink: u32) {
    ui.c.heading(label, at, fitting(ui, at, label, at[2] - 16), ink, LINE | DT_CENTER);
}

/// The accent PLAY and PLAY NOW stand on, brighter under the mouse.
fn accent(ui: &mut Ui, at: Rect, hover: f32) {
    ui.c.gradient_h_argb(at, PLAY_R, mix(with_alpha(ROSE_BRIGHT, 1.0), with_alpha(ROSE_HOT, 1.0), hover), mix(with_alpha(ORANGE, 1.0), with_alpha(ORANGE_HOT, 1.0), hover));
}

/// PLAY's place while the game runs (2026-12-22, `launcher::stop`): STOP
/// where the game can be asked to close (the NVIDIA engine's), in CANCEL's
/// look, since it ends something too; "Closing ..." in grey once it was
/// asked, with the seconds left in the line under it; "Playing" in grey, as
/// before, where the other engine plays (it has no Stop).
fn playing_button(ui: &mut Ui, at: Rect, shown: super::super::stop::Shown) {
    use super::super::stop::Shown;
    match shown {
        Shown::Running => ending_button(ui, at, t("launcher.hub.stop")),
        Shown::Closing(_) | Shown::Ending => resting_button(ui, at, t("launcher.hub.closing")),
        Shown::Nothing => resting_button(ui, at, t("launcher.hub.playing")),
    }
}

/// PLAY in `at`, in the rose-to-orange gradient, with the arrow that opens
/// the ways to start at its right end (`play_menu`); CANCEL while a job runs,
/// with PLAY NOW beside it while the pipelines are compiled before play.
fn play_button(ui: &mut Ui, s: &State, at: Rect) {
    if is_playing() {
        playing_button(ui, at, stop_shown());
        return;
    }
    // 2026-12-17. Early background discovery does not own the Play button.
    let has_progress = (s.compile.first || BUSY.load(Ordering::Acquire)) && s.progress.is_some();
    // Nothing runs that a start would have to wait for: the arrow is there.
    let rests = !has_progress && !BUSY.load(Ordering::Acquire);
    // 2026-12-17. On a first launch, send a blocking check to the relevant page.
    if rests && let Some(page) = super::hub::required(s) {
        let label = t("launcher.hub.finish");
        let at = place_for(ui, at, label);
        let hover = ui.hit(at, Own::Hub(super::hub::Action::Go(page)));
        accent(ui, at, hover);
        words(ui, at, label, INK_DARK);
        return;
    }
    // (A scene flight plays in the tool's hands, not in Play's: 2026-12-23.)
    if super::super::benchmark::running().is_some() && !has_progress {
        if super::super::benchmark::stopping() {
            resting_button(ui, at, t("launcher.hub.closing"));
        } else {
            ending_button(ui, at, t("launcher.hub.stop"));
        }
        return;
    }
    let on = usable(What::Play, &s.choices, has_progress);
    let cancel = |ui: &mut Ui, at: Rect| ending_button(ui, at, t("launcher.bar.cancel"));
    // 2026-12-19. The background shader pass at the launcher's start shows
    // its bar with no job running: Play there starts Play (which waits for
    // that pass, then makes the pipelines and starts the game), so it reads
    // PLAY, not the CANCEL it drew before while a press started Play.
    let has_progress = has_progress && !super::super::cmac::preparing_early();
    if has_progress && s.compile.first {
        // (Each as wide as its words need, the rest shared; the two wider than
        // PLAY only where a language's words are.)
        let (first, second) = (wants(ui, t("launcher.play.now"), 14), wants(ui, t("launcher.bar.cancel"), 14));
        let at = widened([at[0], at[1] + (at[3] - PAIR_H) / 2, at[2], PAIR_H], first + second + HALVES);
        let now_w = first + (at[2] - HALVES - first - second) / 2;
        let now = [at[0], at[1], now_w, at[3]];
        if PLAY_NOW_FITS.load(Ordering::Acquire) {
            let hover = ui.hit(now, Own::PlayNow);
            accent(ui, now, hover);
            words(ui, now, t("launcher.play.now"), INK_DARK);
        } else {
            // (Still clickable: the click says why it waits.)
            ui.hit(now, Own::PlayNow);
            ui.c.round_argb(now, PLAY_R, 0xff2b1f3f);
            ui.c.stroke_round_argb(now, PLAY_R, 1.0, 0x24ffffff);
            words(ui, now, t("launcher.play.now"), FAINT);
        }
        cancel(ui, [at[0] + now_w + HALVES, at[1], at[2] - now_w - HALVES, at[3]]);
    } else if has_progress {
        cancel(ui, at);
    } else if on {
        // The arrow's part, as wide as the button is high but for a little.
        let arrow_w = if rests { at[3] - 6 } else { 0 };
        let main = [at[0], at[1], at[2] - arrow_w, at[3]];
        let hover = ui.hit(main, Own::Play);
        // A soft glow under it, stronger under the mouse.
        ui.c.round_argb([at[0] - 3, at[1] - 3, at[2] + 6, at[3] + 6], PLAY_R + 3, with_alpha(ROSE_BRIGHT, 0.10 + 0.16 * hover));
        accent(ui, at, hover);
        ui.c.stroke_round_argb(at, PLAY_R, 1.0, mix(0x40ffffff, 0xa0ffffff, hover));
        // Its triangle as high as its letters.
        let label = t("launcher.play.label");
        let size = fitting(ui, at, label, main[2] - 48);
        let text_w = ui.c.width_in(Face::Heading, label, size, 600);
        let (tall, lead) = (size as f32 * 0.35, size + 4);
        let from = main[0] + (main[2] - text_w - lead) / 2;
        let (tx, ty) = (from as f32, at[1] as f32 + at[3] as f32 * 0.5);
        ui.c.triangle_argb([(tx, ty - tall), (tx, ty + tall), (tx + 1.7 * tall, ty)], with_alpha(INK_DARK, 1.0));
        ui.c.heading(label, [from + lead, at[1] + 1, text_w + 6, at[3]], size, INK_DARK, LINE);
        if rests {
            let arrow = [main[0] + main[2], at[1], arrow_w, at[3]];
            let open = super::play_menu::is_open();
            let over = ui.hit(arrow, Own::PlaySettings).max(if open { 1.0 } else { 0.0 });
            ui.c.round_argb([arrow[0] + 5, arrow[1] + 5, arrow[2] - 10, arrow[3] - 10], PLAY_R - 3, with_alpha(0xffffff, 0.28 * over));
            ui.c.fill_rect_argb([arrow[0], arrow[1] + 10, 1, arrow[3] - 20], with_alpha(INK_DARK, 0.30));
            ui.icon(if open { Icon::Up } else { Icon::Down }, arrow, 13, INK_DARK);
        }
    } else {
        resting_button(ui, at, t("launcher.bar.busy"));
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
    /// or FSR chosen on an RTX one); the same five checks either way.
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
        assert_eq!((checks[4].tone, checks[4].opens), (Tone::Warn, Page::Settings));
        assert_eq!(headline(&checks), ("2 things to look at".to_owned(), Tone::Warn));

        // A component the engine needs missing: the Engine chip is red and
        // opens the Components page (the Components chip's, until 2026-12-11).
        let problem = Seen { runtimes: Summary { known: true, problems: 1, recommended: 0 }, ..all_green(true) };
        let checks = readiness(&problem);
        assert_eq!((checks[1].tone, checks[1].opens), (Tone::Bad, Page::Runtimes));
        assert_eq!(headline(&checks).1, Tone::Bad, "red where something stops play");
        let worth = Seen { runtimes: Summary { known: true, problems: 0, recommended: 1 }, engine: Some(Level::Problem), ..all_green(true) };
        assert_eq!(readiness(&worth)[1].tone, Tone::Bad, "the worse of the two");
        assert!(!readiness(&all_green(true)).iter().any(|c| c.name == "launcher.ready.runtimes"), "no Components chip");

        let looking = Seen { checks: Summary::default(), engine: None, upscaler: None, cache: CacheHealth::Checking, ..all_green(false) };
        let checks = readiness(&looking);
        assert_eq!([checks[1].tone, checks[2].tone, checks[3].tone, checks[4].tone], [Tone::Busy; 4]);
        assert_eq!(headline(&checks), ("Checking your PC...".to_owned(), Tone::Busy));
        // Cmac's files not found: red, as the engine's row on the Components
        // page (amber until 2026-12-10, the shell's joins).
        assert_eq!(readiness(&Seen { engine: Some(Level::Problem), ..all_green(true) })[1].tone, Tone::Bad);
        // Shaders out of date or pipelines to warm: amber, never red.
        let stale = CacheHealth::NeedsWork(super::super::super::CacheCounts { shaders_any: true, used_missing: 12, ..Default::default() });
        assert_eq!(readiness(&Seen { cache: stale, ..all_green(false) })[4].tone, Tone::Warn);
    }

    /// The tabs' numbers: PC Checks and Components (the Runtimes page)
    /// alone, everything worth a look, red with a problem among them.
    #[test]
    fn badges_count_what_wants_a_look() {
        let checks = Summary { known: true, problems: 1, recommended: 2 };
        let runtimes = Summary { known: true, problems: 0, recommended: 4 };
        assert_eq!(badge_of(Page::Checks, checks, runtimes), (3, Tone::Bad));
        assert_eq!(badge_of(Page::Runtimes, checks, runtimes), (4, Tone::Warn));
        for page in [Page::Home, Page::Settings, Page::Info] {
            assert_eq!(badge_of(page, checks, runtimes).0, 0, "{page:?}");
        }
        assert_eq!(badge_of(Page::Checks, Summary::default(), runtimes).0, 0, "nothing until the look is done");
    }

    /// 2026-12-22. The line under a job's bar is the job's own until the bar
    /// has stood five seconds; from then on it says first which step waits
    /// and why, each reason in words of its own: no new count for so long, a
    /// count that went back, or no count so far.
    #[test]
    fn a_standing_bar_says_why() {
        let detail = "12 / 90 pipelines ready";
        let reasons = [kit::Stands::Quiet, kit::Stands::Behind, kit::Stands::NoCount];
        for why in reasons {
            assert_eq!(under_bar("Building pipelines", detail, why, STANDS_MS - 1), detail, "{why:?}: not yet");
        }
        let said = reasons.map(|why| under_bar("Building pipelines", detail, why, 12_400));
        for (n, line) in said.iter().enumerate() {
            assert!(line.starts_with("Building pipelines") && line.ends_with(detail) && line.len() > detail.len() + 30, "{line}");
            assert!(!said[..n].contains(line), "{said:?}");
        }
        assert!(said[0].contains("12 s") && !said[1].contains("12 s") && !said[2].contains("12 s"), "{said:?}");
        assert!(!under_bar("Starting the game", "", kit::Stands::NoCount, 9_000).contains('\u{00b7}'), "no detail: the reason alone");
        for key in ["launcher.bar.still", "launcher.bar.again", "launcher.bar.no_count"] {
            assert_ne!(t(key), key, "{key} is not in locales/en.json");
        }
    }
}
