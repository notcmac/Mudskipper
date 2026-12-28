//! The window's frame (2026-12-10, the launcher rework): what stands behind
//! the pages, the top bar with the name and the pages' tabs with their
//! number badges, the slim left panel with "Your PC", Info and Discord, and
//! the bottom bar with the readiness checks and PLAY.
//!
//! The tabs stand along the top, as the launcher had them before (the
//! user, the same evening, on the first shape with the pages down the
//! left: (words left out)).

use std::path::Path;
use std::sync::atomic::Ordering;

use mudskipper_core::i18n::{format as tf, text as t};
use windows_sys::Win32::Graphics::Gdi::{DT_CENTER, DT_RIGHT, DT_WORDBREAK};

use super::kit::{self, AMBER, Button, CHIP_H, DIM, FAINT, INK, INK_DARK, Icon, LINE, NIGHT, ORANGE, ORANGE_HOT, ROSE, ROSE_BRIGHT, ROSE_HOT, Rect, SUBTEXT, Tone, Ui, mix, with_alpha};
use super::super::health::Summary;
use super::super::runtimes::{self, Id, Level};
use super::super::{BUSY, CacheHealth, PLAY_NOW_FITS, Progress};
use super::{BOTTOM_H, Own, PLAYING, Page, SIDE_W, State, TOP_H, What, assets, bottom_y, engine_tag, intro_key, lang, lh, lw, short_cpu, usable, version};

/// The top bar's, the left panel's and the bottom bar's ground: a shade
/// darker than the page.
pub(super) const SIDE_RGB: u32 = 0x110b1b;
pub(super) const BAR_RGB: u32 = 0x0e0916;
/// Close's red under the mouse.
const CLOSE_RGB: u32 = 0xd9385e;

/// PLAY, bottom right, and its two halves while the pipelines are compiled
/// before play: PLAY NOW, then CANCEL.
/// (At the layout's bottom right as it is now: the screen's corner where the
/// window fills it, 2026-12-11.)
pub(super) fn play_at() -> Rect {
    [lw() - 24 - 204, bottom_y() + 14, 204, 52]
}
const PLAY_NOW_W: i32 = 100;
/// A tab that is its picture alone, with the gap after it.
pub(super) const SMALL_TAB_W: i32 = 42;

/// What stands behind everything: the dusk-plum night with a soft rose
/// glow from the top right and a plum one from the bottom left (in the
/// skin's own colours, `skin.rs`, since 2026-12-18).
pub(super) fn backdrop(ui: &mut Ui) {
    use super::skin::{GLOW_FOOT, GLOW_TOP, HAZE};
    let c = ui.c;
    // (The layout as large as it is now, 2026-12-11.)
    let (width, height, bottom) = (lw(), lh(), bottom_y());
    c.fill_rect_argb([0, 0, width, height], with_alpha(NIGHT, 1.0));
    // (From the left edge since 2026-12-12: the panel slides out of the way.)
    c.gradient_v_argb([0, TOP_H, width, bottom - TOP_H], with_alpha(HAZE, 0.19), with_alpha(HAZE, 0.0));
    c.radial_glow(width - 60, TOP_H - 80, 560, 380, 0x3400_0000 | GLOW_TOP);
    c.radial_glow(SIDE_W + 120, bottom + 120, 520, 320, 0x3000_0000 | GLOW_FOOT);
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
        Page::Home => Icon::Home,
        // 2026-12-17. Direct links for both libraries.
        Page::Saves => Icon::Folder,
        Page::Mods => Icon::Layers,
        Page::Market => Icon::Bag,
        Page::Achievements => Icon::Star,
        Page::Benchmark => Icon::Stopwatch,
        // (A checklist since 2026-12-11, the user asking for new icons
        // beside PC Checks and Components; the shield before.)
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
/// window's two buttons on the right. Its empty parts drag the window.
pub(super) fn top_bar(ui: &mut Ui, s: &State, side: i32) {
    // (Across the layout's width now, 2026-12-11.)
    let width = lw();
    ui.c.fill_rect_argb([0, 0, width, TOP_H], with_alpha(SIDE_RGB, 1.0));
    // (Its line over the page from the left panel's edge, as far as the
    // panel is slid in, 2026-12-12.)
    ui.c.fill_rect_argb([side, TOP_H - 1, width - side, 1], 0x16ffffff);
    ui.c.image(assets().logo, [14, 8, 36, 36]);
    ui.c.heading("MUDSKIPPER", [58, 7, SIDE_W - 62, 22], 17, INK, LINE);
    // (Whole, up to the back arrow: the longer of the two names a little smaller.)
    let (tag, room) = (engine_tag(&s.choices), SIDE_W - 54 - BACK_W);
    let size = [12, 11].into_iter().find(|&size| ui.c.text_width(tag, size, 600) <= room).unwrap_or(10);
    ui.c.text(tag, [58, 28, room, 16], size, 600, ROSE, LINE);
    // One step back, before the tabs, on every page there is somewhere to go
    // back from (2026-12-23, the owner: (words left out)
    //). Its place is kept where it does not show: nothing moves.
    if s.trail.leads_back(s.page) {
        let at = [SIDE_W + 8 - BACK_W, 8, BACK_W, 36];
        let hover = ui.hit(at, Own::Back);
        ui.c.round_argb(at, 8, mix(0x12ffffff, 0x2affffff, hover));
        ui.icon(Icon::Left, at, 13, mix(0xff00_0000 | SUBTEXT, 0xff00_0000 | INK, hover) & 0x00ff_ffff);
    }

    // The tabs come in one after the other when the window first shows.
    let intro = ui.anim(intro_key(), 1.0, 420);
    let (checks, runtimes) = summaries(s);
    let mut x = SIDE_W + 16;
    // Every tab's name whole where they all fit before the window's buttons
    // (2026-12-18, the user: (words left out) with its badge was cut though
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
        let came = ((intro * 1.5 - n as f32 * 0.10) / 0.9).clamp(0.0, 1.0);
        let name = t(page.name());
        let (count, tone) = badge_of(page, checks, runtimes);
        let badge_w = if count > 0 { 30 } else { 0 };
        // 2026-12-17. Reserve room for the badge and window controls in every locale.
        let cap = if whole <= room { i32::MAX } else { room / Page::TABS.len() as i32 - 58 - badge_w };
        let name_w = ui.c.text_width(name, 14, 600).min(cap);
        let small = small(page);
        let tab_w = if small { SMALL_TAB_W - 6 } else { 38 + name_w + 14 + badge_w };
        let at = [x, 8 + ((1.0 - came) * 8.0).round() as i32, tab_w, 36];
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
        ui.sheet([at[0] - 2, at[1] - 2, at[2] + 4, at[3] + 12], SIDE_RGB, 1.0 - came);
        x += at[2] + 6;
    }
    window_buttons(ui);
}

/// Minimise, maximise and close, top right. (Out of [`top_bar`] for the first
/// setup too, 2026-12-22.)
pub(super) fn window_buttons(ui: &mut Ui) {
    let width = lw();
    // Maximise shows the restore picture while the window fills the screen,
    // maximised or full screen (2026-12-11, the user: (words left out)
    //).
    let size_icon = if super::filled() { Icon::Restore } else { Icon::Maximize };
    for (n, (own, icon)) in [(Own::Close, Icon::Close), (Own::Maximize, size_icon), (Own::Minimize, Icon::Minimize)].into_iter().enumerate() {
        let at = [width - 46 * (n as i32 + 1), 0, 46, 32];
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
    use crate::launcher::pc::{self as maker, gigabytes};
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
        // (What is fitted since 2026-12-22, `pcchecks::memory_gb`: 32 GB stood here as 31.)
        let fitted = super::super::pcchecks::memory_gb(ram, super::super::pcchecks::fitted_memory_kb());
        rows.push((t("launcher.row.memory").to_owned(), format!("{fitted} GB"), INK));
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

/// The left panel's foot's height (2026-12-11: Discord, GitHub, then the
/// small Info button with the version beside it; 170 with a large Info
/// button on top before; "Report a problem" over them since 2026-12-26).
const FOOT_H: i32 = 158;

/// The heading of one of the left panel's cards (Your PC, Next run): an
/// icon and the name in the rose, from `top` in the card at `x`, `w` wide.
const SIDE_HEAD: i32 = 34;

/// One "Next run" row's height: the name and the value on one line where
/// both fit `room` side by side, else the value under the name
/// (2026-12-11).
fn next_row_h(ui: &Ui, name: &str, value: &str, room: i32) -> i32 {
    if ui.c.text_width(name, 12, 400) + 10 + ui.c.text_width(value, 12, 600) <= room { 22 } else { 38 }
}

/// The left panel's handle's width past the panel's edge (2026-12-12).
const HANDLE_W: i32 = 20;

/// The left panel's handle (2026-12-12, the user: (words left out)
///): a tab on the
/// panel's edge near its top, at the window's left edge while the panel is
/// out, with an arrow the way a click slides it.
pub(super) fn panel_handle(ui: &mut Ui, s: &State, side: i32) {
    let (y, h) = (TOP_H + 14, 60);
    let hover = ui.hit([side, y, HANDLE_W, h], Own::Panel);
    // (Its inner end under the panel, where the panel is in.)
    let tab = [side - 10, y, HANDLE_W + 10, h];
    ui.c.round_argb(tab, 9, mix(0xff00_0000 | SIDE_RGB, 0xff2c1d40, hover));
    ui.c.stroke_round_argb(tab, 9, 1.0, mix(0x2cffffff, 0x60ffffff, hover));
    let arrow = if s.panel { Icon::Left } else { Icon::Right };
    ui.icon(arrow, [side, y, HANDLE_W, h], 12, mix(0xff00_0000 | ROSE, 0xff00_0000 | ROSE_BRIGHT, hover) & 0x00ff_ffff);
}

/// The slim left panel: "Your PC" at its top, "Next run" under it
/// (2026-12-11); at its foot Discord (live), GitHub (not a link yet), and
/// the small Info button (marked while its page is open) with the version.
/// It stands `side` wide: slid out to the left as far as it is not
/// (2026-12-12), and not drawn at all where it is out.
pub(super) fn left_panel(ui: &mut Ui, s: &State, side: i32) {
    if side <= 0 {
        return;
    }
    // (Down to the bottom bar as it is now, 2026-12-11.)
    let bottom = bottom_y();
    // Everything stands `shift` to the left while it slides (2026-12-12),
    // cut at the window's left edge.
    let shift = side - SIDE_W;
    ui.bound([0, TOP_H, side, bottom - TOP_H]);
    ui.c.fill_rect_argb([shift, TOP_H, SIDE_W, bottom - TOP_H], with_alpha(SIDE_RGB, 1.0));
    ui.c.fill_rect_argb([shift + SIDE_W - 1, TOP_H, 1, bottom - TOP_H], 0x16ffffff);
    let (x, w) = (shift + 12, SIDE_W - 24);
    let foot = bottom - FOOT_H + 42;

    // Your PC, in a card: each value under its name, on two lines where it
    // is long. (A little tighter since 2026-12-11, for "Next run" under it.)
    let rows = your_pc(s);
    let heights: Vec<i32> = rows.iter().map(|(_, value, _)| ui.c.text_height(value, w - 28, 13, 600).clamp(18, 36)).collect();
    let card_h = SIDE_HEAD + 4 + heights.iter().map(|h| 16 + h + 6).sum::<i32>() + 4;
    let top = TOP_H + 12;
    ui.card([x, top, w, card_h]);
    ui.icon(Icon::Pc, [x + 12, top + 8, 18, 22], 14, ROSE);
    ui.c.text(t("launcher.side.pc"), [x + 38, top + 8, w - 50, 22], 13, 700, ROSE, LINE);
    let mut y = top + SIDE_HEAD + 4;
    for ((name, value, ink), h) in rows.iter().zip(&heights) {
        ui.c.text(name, [x + 14, y, w - 28, 16], 12, 400, DIM, LINE);
        ui.c.text(value, [x + 14, y + 16, w - 28, *h], 13, 600, *ink, DT_WORDBREAK);
        y += 16 + h + 6;
    }

    // "Next run" under it (2026-12-11, the user: (words left out)
    //; Home's right side before): what
    // the next run gets, each name with its value in the value's colour,
    // and a quiet "Change" that opens Settings. It ends over the foot,
    // whatever is left out at the end where a language's rows are long.
    let next = top + card_h + 10;
    next_run(ui, [x, next, w, foot - 42 - 12 - next], &super::next_run_rows(&s.choices));

    // (2026-12-26, the user: a report that is (words left out): one click from
    // every page.)
    ui.button([x, foot - 42, w, 36], &Button::secondary(t("launcher.bug_report.label")).icon(Icon::Help), Own::Problem);
    // The foot, from the top down: Discord, GitHub, then Info, small as the
    // bottom bar's chips, beside the version (2026-12-11, the user: (words left out)
    //;
    // a large Info button on top before).
    ui.button([x, foot, w, 36], &Button::secondary(t("launcher.nav.discord")).icon(Icon::Chat), Own::Discord);
    // (A quiet line while there was no link. Since 2026-12-12 late evening
    // the repository is public, the user: (words left out)
    //: the line opens it, brighter under the mouse.)
    // (And it shows the link itself, the user the same night: (words left out)
    //: the repository's address in
    // the accent, as a link reads, at 13 px where it fits the panel, else
    // 12 px, else without its host.)
    let github = [x, foot + 42, w, 26];
    let room = w - 40;
    match super::github_link() {
        Some(url) => {
            let hover = ui.hit(github, Own::Do(What::Github));
            let full = url.trim_start_matches("https://");
            let (shown, size) = if ui.c.text_width(full, 13, 600) <= room {
                (full, 13)
            } else if ui.c.text_width(full, 12, 600) <= room {
                (full, 12)
            } else {
                (full.trim_start_matches("github.com/"), 13)
            };
            let ink = mix(0xff00_0000 | ROSE, 0xff00_0000 | ROSE_BRIGHT, hover) & 0x00ff_ffff;
            ui.icon(Icon::Code, [x + 12, foot + 42, 16, 26], 14, ink);
            ui.c.text(shown, [x + 36, foot + 42, room, 26], size, 600, ink, LINE);
        }
        None => {
            ui.icon(Icon::Code, [x + 12, foot + 42, 16, 26], 14, FAINT);
            ui.c.text(t("launcher.nav.github"), [x + 36, foot + 42, room, 26], 13, 400, DIM, LINE);
        }
    }
    let name = t(Page::Info.name());
    let name_w = ui.c.text_width(name, 12, 600);
    let info = [x, foot + 76, 10 + 14 + 6 + name_w + 12, CHIP_H];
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
    ui.c.text(version(), [after, info[1], x + w - after, info[3]], 12, 400, FAINT, LINE | DT_RIGHT);
    ui.unbound();
}

/// "Next run" in `at` (the left panel's, 2026-12-11; Home's right side
/// before): a card headed with its name and a quiet "Change" that opens
/// Settings, then the rows of `rows` (name, value, the value's colour) as
/// many as fit its height.
fn next_run(ui: &mut Ui, at: Rect, rows: &[(String, String, u32)]) {
    let [x, y, w, room] = at;
    let inner = w - 28;
    let heights: Vec<i32> = rows.iter().map(|(name, value, _)| next_row_h(ui, name, value, inner)).collect();
    // As many rows as the room takes, whole.
    let mut card_h = SIDE_HEAD + 6;
    let mut shown = 0;
    for h in &heights {
        if card_h + h + 2 > room {
            break;
        }
        card_h += h;
        shown += 1;
    }
    card_h += 2;
    if room < SIDE_HEAD + 8 {
        return;
    }
    ui.card([x, y, w, card_h]);
    let change = Button::link(t("launcher.home.change"));
    let change_w = ui.button_w(&change);
    ui.icon(Icon::Play, [x + 12, y + 8, 18, 22], 12, ROSE);
    ui.c.text(t("launcher.home.next.title"), [x + 38, y + 8, w - 50 - change_w, 22], 13, 700, ROSE, LINE);
    ui.button([x + w - 8 - change_w, y + 2, change_w, 32], &change, Own::NextRun);
    let mut row_y = y + SIDE_HEAD + 4;
    for ((name, value, ink), h) in rows.iter().zip(&heights).take(shown) {
        if *h == 22 {
            ui.c.text(name, [x + 14, row_y, inner, 22], 12, 400, DIM, LINE);
            ui.c.text(value, [x + 14, row_y, inner, 22], 12, 600, *ink, LINE | DT_RIGHT);
        } else {
            ui.c.text(name, [x + 14, row_y + 1, inner, 18], 12, 400, DIM, LINE);
            ui.c.text(value, [x + 14, row_y + 18, inner, 18], 12, 600, *ink, LINE);
        }
        row_y += h;
    }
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

/// How many readiness checks the bottom bar has (six until 2026-12-11).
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

/// The readiness checks along the bottom, the same five on every card: the
/// game, the engine, the upscaler's files (DLSS's where it is chosen on an
/// NVIDIA RTX card, else AMD FidelityFX's), the PC checks and the shaders
/// (the shader cache, or cmac's pipelines). The engine's and the upscaler's
/// say what their rows on the Components page say, and open it (2026-12-10,
/// the shell's joins). The Components chip went on 2026-12-11 (the user:
/// (words left out)): what it said, the rest of what the engine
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

/// The line the bottom bar shows over its checks, and its colour: the
/// game running, a job working, or the checks' own headline.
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

/// The bar of the job `p`, `count` how far its step is ([`Ui::glide`]); the bottom bar's and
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
/// The line under a job's bar (2026-12-22, the owner: the bar must never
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

/// The bottom bar, across the whole window: the readiness checks under
/// their headline on the left (or a job's progress), PLAY on the right.
/// ("Prepare shaders" stood beside PLAY in the first shape; taken out the
/// same evening at the user's word: PLAY already offers to compile first,
/// and Translate and Warm are under Settings, Game & tools.)
pub(super) fn bottom_bar(ui: &mut Ui, s: &State, checks: &[Check; CHECKS]) {
    // (Across the layout's width, at its bottom, as it is now: 2026-12-11.)
    let (width, bottom) = (lw(), bottom_y());
    ui.c.fill_rect_argb([0, bottom, width, BOTTOM_H], with_alpha(BAR_RGB, 1.0));
    ui.c.fill_rect_argb([0, bottom, width, 1], 0x1cffffff);
    ui.c.gradient_h_argb([0, bottom, 420, 1], 0, with_alpha(ROSE_BRIGHT, 0.55), with_alpha(ROSE_BRIGHT, 0.0));

    // 2026-12-17. Early background discovery does not own the Play button.
    let has_progress = (s.compile.first || BUSY.load(Ordering::Acquire)) && s.progress.is_some();
    // Play settings stands left of PLAY (2026-12-18, play_menu): the
    // line and the checks have the rest.
    let settings_w = super::play_menu::button_w(ui);
    let settings_at = [play_at()[0] - 10 - settings_w, play_at()[1], settings_w, play_at()[3]];
    let (x, w) = (24, settings_at[0] - 24 - 24);
    if let Some(p) = &s.progress {
        // A job runs: its step, percent, bar and detail.
        let top = bottom + 12;
        ui.dot(x + 6, top + 10, Tone::Accent, true);
        let title = job_title(p);
        ui.c.text(&title, [x + 20, top, w - 130, 20], 14, 600, INK, LINE);
        // (The fill and its percent glide between the engine's few reports a
        // second at the screen's pace, 2026-12-20: they jumped to each one.)
        // One bar for the whole job since 2026-12-22 (the owner: never a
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
        ui.c.text(&percent, [x + w - 110, top, 110, 20], 14, 700, if done { kit::TEAL } else { ROSE_BRIGHT }, LINE | DT_RIGHT);
        ui.progress([x, top + 27, w, 8], ratio, done);
        let still = if done { 0 } else { bar.still(ui.now()) };
        ui.c.text(&under_bar(&p.title, &p.detail, bar.stands(), still), [x, top + 40, w, 20], 13, 400, SUBTEXT, LINE);
    } else {
        // (Kept while a job prepares, 2026-12-22: between its stages a job has
        // no bar for a moment, and the next stage's goes on from where this
        // one stood. Gone once the game runs or the job is over.)
        job_bar_end(ui, !BUSY.load(Ordering::Acquire) || is_playing());
        let top = bottom + 11;
        let (line, tone) = line_now(checks);
        let working = BUSY.load(Ordering::Acquire) && !is_playing();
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

    // (Greyed where PLAY is not PLAY: while the game runs, a job runs or a
    // first start's checks wait.)
    let plain = !is_playing() && !has_progress && !BUSY.load(Ordering::Acquire) && super::hub::required(s).is_none() && usable(What::Play, &s.choices, false);
    let open = super::play_menu::is_open();
    let button = Button::secondary(t("launcher.play_menu.button")).icon(Icon::Settings).active(open).enabled(plain);
    ui.button(settings_at, &button, Own::PlaySettings);
    play_button(ui, s, has_progress);
}

/// Whether the game is being played, as the bar shows it.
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
    /// For the pictures: the bar as while the game is played, Stop at this.
    static SHOWN_FOR_TEST: std::cell::Cell<Option<super::super::stop::Shown>> = const { std::cell::Cell::new(None) };
}

/// For the pictures (tests only, this thread's alone): the bottom bar as
/// while the game is played, with Stop at `shown`; `None`: as it is.
#[cfg(test)]
pub(super) fn playing_for_test(shown: Option<super::super::stop::Shown>) {
    SHOWN_FOR_TEST.set(shown);
}

/// CANCEL's look, in PLAY's place: what a press there ends (a job, and since
/// 2026-12-22 the running game, `label` STOP).
fn ending_button(ui: &mut Ui, at: Rect, label: &str) {
    let hover = ui.hit(at, Own::Play);
    ui.c.round_argb(at, 10, mix(with_alpha(CLOSE_RGB, 0.20), with_alpha(CLOSE_RGB, 1.0), hover));
    ui.c.stroke_round_argb(at, 10, 1.0, mix(with_alpha(ROSE_BRIGHT, 0.80), 0xffffffff, hover));
    ui.c.heading(label, at, 18, mix(0xff00_0000 | ROSE_BRIGHT, 0xff00_0000 | INK, hover) & 0x00ff_ffff, LINE | DT_CENTER);
}

/// PLAY's place with nothing to press: `label` in grey.
fn resting_button(ui: &mut Ui, at: Rect, label: &str) {
    ui.c.round_argb(at, 10, 0xff2b1f3f);
    ui.c.stroke_round_argb(at, 10, 1.0, 0x24ffffff);
    ui.c.heading(label, at, 18, DIM, LINE | DT_CENTER);
}

/// PLAY's place while the game runs (2026-12-22, `launcher::stop`): STOP
/// where the game can be asked to close (the NVIDIA engine's), in CANCEL's
/// look, since it ends something too; "Closing ..." in grey once it was
/// asked, with the seconds left in the line beside it; "Playing" in grey, as
/// before, where the other engine plays (it has no Stop).
fn playing_button(ui: &mut Ui, at: Rect, shown: super::super::stop::Shown) {
    use super::super::stop::Shown;
    match shown {
        Shown::Running => ending_button(ui, at, t("launcher.hub.stop")),
        Shown::Closing(_) | Shown::Ending => resting_button(ui, at, t("launcher.hub.closing")),
        Shown::Nothing => ui.button(at, &Button::secondary(t("launcher.hub.playing")).enabled(false), Own::Play),
    }
}

/// PLAY, large, in the rose-to-orange gradient; CANCEL while a job runs,
/// with PLAY NOW beside it while the pipelines are compiled before play.
fn play_button(ui: &mut Ui, s: &State, has_progress: bool) {
    let at = play_at();
    if is_playing() {
        playing_button(ui, at, stop_shown());
        return;
    }
    // 2026-12-17. On a first launch, send a blocking check to the relevant page.
    if !has_progress && !BUSY.load(Ordering::Acquire) && let Some(page) = super::hub::required(s) {
        ui.button(at, &Button::primary(t("launcher.hub.finish")), Own::Hub(super::hub::Action::Go(page)));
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
        // (PLAY on every page, the Benchmark page's too since 2026-12-25.)
        let label = t("launcher.play.label");
        let size = [23, 20, 17, 15, 13].into_iter().find(|&size| ui.c.width_in(kit::Face::Heading, label, size, 600) <= at[2] - 56).unwrap_or(12);
        let text_w = ui.c.width_in(kit::Face::Heading, label, size, 600);
        let from = at[0] + (at[2] - text_w - 26) / 2;
        let (tx, ty) = (from as f32, at[1] as f32 + at[3] as f32 * 0.5);
        ui.c.triangle_argb([(tx, ty - 8.0), (tx, ty + 8.0), (tx + 13.5, ty)], with_alpha(INK_DARK, 1.0));
        ui.c.heading(label, [from + 26, at[1] + 1, text_w + 6, at[3]], size, INK_DARK, LINE);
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
