//! What the overlay shows: the compact HUD in the upper left corner and the
//! F1 on-screen menu (Performance, Game Settings, Lighting, Runtime, Tools,
//! and optional Cheats), built with egui from a [`Stats`] snapshot taken by
//! the presenter's panel (`host/panel.rs`).
//!
//! Visual style: matched to the game's native dusk-plum settings interface —
//! atmospheric violet-to-plum translucent backdrop, uppercase top tab bar with
//! a crisp white active tab block, flat hairline-separated setting rows with a
//! white-to-transparent horizontal selection bar, rose-pink toggles and inline
//! `< Value >` steppers, a right-hand contextual inspector with a fading rose
//! rule, and a sticky bottom keycap legend bar.

use std::collections::VecDeque;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};

use egui::epaint::{CornerRadius, Mesh, Shadow};
use egui::{
    Align, Align2, Color32, FontFamily, FontId, Key, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, pos2, vec2,
};

use mudskipper_menu::hud::{self, Spot};

use super::feed::TitleKnob;
use super::lang::{t, tf};
use crate::live::{Entry, Kind};

/// The Language row (Game Settings, Display).
mod lang_row;

/// egui has a text field's keyboard focus (Esc is then its, not the menu's).
static WANTS_KEYBOARD: AtomicBool = AtomicBool::new(false);

pub(crate) fn wants_keyboard() -> bool {
    WANTS_KEYBOARD.load(Relaxed)
}

pub(crate) fn set_wants_keyboard(wants: bool) {
    WANTS_KEYBOARD.store(wants, Relaxed);
}

/// The seconds of frames the graph shows.
pub(crate) const GRAPH_SECONDS: f32 = 10.0;

/// Const-friendly unmultiplied-to-premultiplied RGBA color constructor.
const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    let a16 = a as u16;
    Color32::from_rgba_premultiplied(
        ((r as u16 * a16 + 127) / 255) as u8,
        ((g as u16 * a16 + 127) / 255) as u8,
        ((b as u16 * a16 + 127) / 255) as u8,
        a,
    )
}

// Native dusk violet-plum palette inspired by the game's Settings & Pause UI.
const SCRIM: Color32 = rgba(14, 8, 24, 124);
const SHELL_TL: Color32 = rgba(46, 26, 66, 238);
const SHELL_TR: Color32 = rgba(102, 46, 90, 232);
const SHELL_BL: Color32 = rgba(28, 16, 44, 244);
const SHELL_BR: Color32 = rgba(70, 32, 68, 238);

const PANEL_DARK: Color32 = rgba(18, 10, 30, 126);
const PANEL_INNER: Color32 = rgba(14, 8, 24, 142);
const FOOTER_BG: Color32 = rgba(16, 9, 26, 138);
// The panel and its text from the one overlay look both engines share
// (`mudskipper_menu::hud`, 2026-12-07, plan UI-8b); the same values as before.
const HUD_BG: Color32 = rgba(hud::PANEL[0], hud::PANEL[1], hud::PANEL[2], hud::PANEL_ALPHA);

const INK_DARK: Color32 = Color32::from_rgb(24, 16, 32);
const TEXT: Color32 = Color32::from_rgb(246, 242, 250);
const SUBTEXT: Color32 = Color32::from_rgb(208, 196, 222);
const DIM: Color32 = Color32::from_rgb(176, 162, 194);
const FAINT: Color32 = Color32::from_rgb(144, 130, 164);

// Signature rose-pink accents + semantic telemetry colors.
const ROSE: Color32 = Color32::from_rgb(246, 138, 178);
const ROSE_TOGGLE: Color32 = Color32::from_rgb(248, 152, 182);
const ROSE_BRIGHT: Color32 = Color32::from_rgb(255, 114, 168);
const ORANGE: Color32 = Color32::from_rgb(255, 158, 92);
const TEAL: Color32 = Color32::from_rgb(68, 218, 202);
const AMBER: Color32 = Color32::from_rgb(255, 198, 96);
const BAD: Color32 = Color32::from_rgb(255, 102, 128);
const BLUE_ACCENT: Color32 = Color32::from_rgb(122, 180, 255);
const VIOLET_ACCENT: Color32 = Color32::from_rgb(184, 148, 255);

const HAIRLINE: Color32 = rgba(255, 255, 255, 36);
const HAIRLINE_SOFT: Color32 = rgba(255, 255, 255, 24);
const BORDER_CRISP: Color32 = rgba(255, 255, 255, 44);

const fn white_alpha(alpha: u8) -> Color32 {
    rgba(255, 255, 255, alpha)
}

/// The family of titles, tabs and headings (Bahnschrift where Windows has
/// it); the body is Segoe UI. The launcher and the NVIDIA engine's menu use
/// the same pair.
const HEADING_FAMILY: &str = "mudskipper heading";

fn heading_family() -> FontFamily {
    FontFamily::Name(HEADING_FAMILY.into())
}

/// A heading's font at `size`.
fn heading_font(size: f32) -> FontId {
    FontId::new(size, heading_family())
}

/// Heading text: [`heading_font`]'s family.
fn heading_text(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).size(size).family(heading_family())
}

/// The fonts: Segoe UI for the body and Bahnschrift for headings, read from
/// the Windows fonts folder once (nothing is shipped); where a file is
/// missing, egui's own font stands in.
fn fonts() -> egui::FontDefinitions {
    use std::sync::{Arc, OnceLock};
    static FONTS: OnceLock<egui::FontDefinitions> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut fonts = egui::FontDefinitions::default();
            let dir = std::env::var_os("WINDIR").map_or_else(|| std::path::PathBuf::from(r"C:\Windows"), Into::into).join("Fonts");
            let mut load = |name: &str, file: &str| -> bool {
                match std::fs::read(dir.join(file)) {
                    Ok(bytes) => {
                        fonts.font_data.insert(name.to_owned(), Arc::new(egui::FontData::from_owned(bytes)));
                        true
                    }
                    Err(_) => false,
                }
            };
            let body = load("Segoe UI", "segoeui.ttf");
            let heading = load("Bahnschrift", "bahnschrift.ttf");
            let defaults = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
            if body {
                fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "Segoe UI".to_owned());
            }
            let mut headings = defaults;
            if body {
                headings.insert(0, "Segoe UI".to_owned());
            }
            if heading {
                headings.insert(0, "Bahnschrift".to_owned());
            }
            fonts.families.insert(heading_family(), headings);
            if !body || !heading {
                tracing::info!(segoe_ui = body, bahnschrift = heading, "overlay: a Windows font is missing; egui's own stands in");
            }
            fonts
        })
        .clone()
}

thread_local! {
    /// The pending step of a row's control by keys (Left -1, Right or
    /// Enter +1): set by [`setting_row`] for the highlighted row only, while
    /// its control is built, and taken by the control ([`take_nav`]).
    static NAV: Cell<i32> = const { Cell::new(0) };
}

/// The step the keys ask of the control being built (0: none).
fn take_nav() -> i32 {
    NAV.with(|n| n.replace(0))
}

/// The menu shows the switches' variable names and its sync counts
/// ("Advanced details", Runtime tab; saved in `overlay.txt`). 0: not read.
static ADVANCED: AtomicU8 = AtomicU8::new(0);

fn advanced() -> bool {
    match ADVANCED.load(Relaxed) {
        0 => {
            let on = super::saved("menu_advanced").is_some_and(|v| v == "1");
            ADVANCED.store(1 + u8::from(on), Relaxed);
            on
        }
        v => v == 2,
    }
}

fn set_advanced(on: bool) {
    ADVANCED.store(1 + u8::from(on), Relaxed);
    super::save("menu_advanced", if on { "1" } else { "0" });
    tracing::info!("menu: advanced details = {}", u8::from(on));
}

/// The fonts for the display language: [`fonts`], and where the language is
/// Chinese the Windows font for it after them ([`super::lang::add_chinese`]).
fn fonts_for(script: Option<super::lang::Script>) -> egui::FontDefinitions {
    let mut fonts = fonts();
    if let Some(script) = script {
        super::lang::add_chinese(&mut fonts, script, &[FontFamily::Proportional, heading_family()]);
    }
    fonts
}

/// The script the context's fonts were set for (in its temporary data).
fn fonts_set_for() -> egui::Id {
    egui::Id::new("mudskipper fonts script")
}

/// Sets the context's fonts again where the display language now needs
/// others (a change in the menu's Language row; the next frame draws with
/// them). One compare a frame otherwise.
pub(crate) fn follow_language(ctx: &egui::Context) {
    let wanted = super::lang::script_needed();
    if ctx.data(|d| d.get_temp::<Option<super::lang::Script>>(fonts_set_for())) != Some(wanted) {
        ctx.set_fonts(fonts_for(wanted));
        ctx.data_mut(|d| d.insert_temp(fonts_set_for(), wanted));
    }
}

/// The overlay's look, put on a context once; the display language is
/// chosen here (`MUD_LANGUAGE`, [`crate::live::LANGUAGE`]) before anything
/// is drawn.
pub(crate) fn apply_style(ctx: &egui::Context) {
    use egui::TextStyle;
    ctx.set_visuals(egui::Visuals::dark());
    if !cfg!(test) {
        crate::live::LANGUAGE.get();
    }
    follow_language(ctx);
    ctx.style_mut(|s| {
        s.text_styles.insert(TextStyle::Heading, heading_font(19.0));
        s.text_styles.insert(TextStyle::Body, FontId::proportional(13.5));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(12.5));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(11.0));
        s.text_styles.insert(TextStyle::Monospace, FontId::monospace(11.5));
        let sp = &mut s.spacing;
        sp.item_spacing = vec2(8.0, 6.0);
        sp.button_padding = vec2(10.0, 5.0);
        sp.window_margin = Margin::same(0);
        sp.interact_size = vec2(32.0, 24.0);
        sp.slider_width = 130.0;
        sp.combo_width = 148.0;
        sp.icon_width = 14.0;
        sp.scroll.bar_width = 4.0;
        sp.scroll.floating = false;
        sp.scroll.foreground_color = false;

        let v = &mut s.visuals;
        v.window_fill = Color32::TRANSPARENT;
        v.panel_fill = Color32::TRANSPARENT;
        v.window_stroke = Stroke::NONE;
        v.window_corner_radius = CornerRadius::same(4);
        v.menu_corner_radius = CornerRadius::same(3);
        v.window_shadow = Shadow { offset: [0, 14], blur: 36, spread: 0, color: Color32::from_black_alpha(150) };
        v.popup_shadow = Shadow { offset: [0, 8], blur: 20, spread: 0, color: Color32::from_black_alpha(140) };
        v.extreme_bg_color = Color32::from_rgba_unmultiplied(16, 10, 26, 200);
        v.faint_bg_color = white_alpha(12);
        v.code_bg_color = white_alpha(16);
        v.hyperlink_color = ROSE;
        v.selection.bg_fill = ROSE.gamma_multiply(0.75);
        v.selection.stroke = Stroke::new(1.0f32, Color32::WHITE);
        v.slider_trailing_fill = true;
        v.handle_shape = egui::style::HandleShape::Circle;

        let radius = CornerRadius::same(2);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = PANEL_DARK;
        w.noninteractive.weak_bg_fill = PANEL_DARK;
        w.noninteractive.bg_stroke = Stroke::new(1.0f32, HAIRLINE);
        w.noninteractive.fg_stroke = Stroke::new(1.0f32, TEXT);
        w.noninteractive.corner_radius = radius;

        w.inactive.bg_fill = white_alpha(24);
        w.inactive.weak_bg_fill = white_alpha(20);
        w.inactive.bg_stroke = Stroke::new(1.0f32, white_alpha(44));
        w.inactive.fg_stroke = Stroke::new(1.0f32, TEXT);
        w.inactive.corner_radius = radius;

        w.hovered.bg_fill = white_alpha(44);
        w.hovered.weak_bg_fill = white_alpha(38);
        w.hovered.bg_stroke = Stroke::new(1.0f32, white_alpha(110));
        w.hovered.fg_stroke = Stroke::new(1.25f32, Color32::WHITE);
        w.hovered.corner_radius = radius;
        w.hovered.expansion = 0.0;

        w.active.bg_fill = Color32::WHITE;
        w.active.weak_bg_fill = Color32::WHITE;
        w.active.bg_stroke = Stroke::new(1.0f32, Color32::WHITE);
        w.active.fg_stroke = Stroke::new(1.5f32, INK_DARK);
        w.active.corner_radius = radius;
        w.active.expansion = 0.0;

        w.open = w.hovered;
    });
}

/// The translator threads' numbers, per frame over the last second
/// (`crate::list::thin`).
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Translators {
    pub(crate) calls: f64,
    pub(crate) ms: f64,
    pub(crate) lists: f64,
    pub(crate) abandoned: f64,
    pub(crate) late_lists: f64,
    pub(crate) late_ms: f64,
    pub(crate) latest_ms: f64,
}

/// Frame generation's rates over the last second (`crate::framegen`).
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(crate) struct Generation {
    /// Frames the swap chain presented, real and generated.
    pub(crate) presented_fps: f64,
    /// The game's own frames.
    pub(crate) real_fps: f64,
    /// `presented_fps` is the swap chain's count, not real frames times the
    /// share of them a frame was generated for.
    pub(crate) measured: bool,
    /// Frames generated for each real frame: up to 1 with FFX's, 2 with
    /// three for one (`crate::host::multi`).
    pub(crate) share: f64,
    /// The share of generated frames given the HUD-less picture (the
    /// title's UI kept out of interpolation).
    pub(crate) hudless: f64,
}

/// Whether textures are shown before their bytes are all there, and whether
/// draws wait for their pipelines (things that pop in or flicker as they
/// first appear).
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(crate) struct TextureArrival {
    /// Uploads that read a texture's memory while bytes were still being
    /// written into it (`crate::soft::read_coming`), since the start, and
    /// per second now.
    pub(crate) early: u64,
    pub(crate) early_per_s: f64,
    /// Looks of the texture pass that waited for those bytes instead
    /// (`MUD_COMING_WAITS=1`), since the start; and whether it is on.
    pub(crate) waited: u64,
    pub(crate) waits_on: bool,
    /// Slots showing the gray stand-in now, of them after a texture, and
    /// the longest (ms).
    pub(crate) standins: (u64, u64, u64),
    /// Draws and dispatches not run, per frame, by `crate::draw::Skip`:
    /// the ray-tracing builder (off), pipeline being made, pipeline
    /// refused, not bound, other.
    pub(crate) skipped: [f64; 5],
    /// Textures read through the kernel while the runtime remapped their
    /// memory (`MUD_TEXTURE_NO_WAIT`, "Don't wait for remaps"), per
    /// second; and whether that is on.
    pub(crate) remap_reads_per_s: f64,
    pub(crate) no_wait: bool,
}

/// The rows of [`TextureArrival`]: label, value, and whether to mark it.
pub(crate) fn arrival_rows(a: &TextureArrival) -> Vec<(&'static str, String, bool)> {
    let mut rows = vec![(
        "Read before data arrived",
        format!("{} · {:.1} / s", a.early, a.early_per_s),
        a.early_per_s > 0.0,
    )];
    if a.waits_on || a.waited > 0 {
        rows.push(("Waited for data (COMING_WAITS)", a.waited.to_string(), false));
    }
    let (now, after, longest) = a.standins;
    rows.push(("Gray stand-ins now", format!("{now} ({after} after a texture) · longest {longest} ms"), now > 0 && longest > 1_000));
    if a.no_wait || a.remap_reads_per_s > 0.0 {
        rows.push(("Read during remaps (no wait)", format!("{:.1} / s", a.remap_reads_per_s), a.remap_reads_per_s > 0.0));
    }
    let [builder, making, refused, unbound, other] = a.skipped;
    rows.push((
        "Skipped / frame",
        format!("RT builder {builder:.0} · compiling {making:.0} · failed {refused:.0} · unbound {unbound:.0} · other {other:.0}"),
        making + refused + unbound >= 1.0,
    ));
    rows
}

/// The rows of the card's time by shader: the summary, then the costliest
/// programs (name cut to `width` characters, kind) with ms and commands per
/// frame; `busy_ms`: the card's busy time a frame, to set them against.
pub(crate) fn cost_rows(c: &crate::host::costs::Shown, busy_ms: f64, width: usize) -> Vec<(String, String)> {
    let [draw, mesh, compute] = c.kinds_ms;
    let mut rows = vec![
        (
            "Timed (the game's commands)".to_owned(),
            format!("{:.1} of {busy_ms:.1} ms busy · {:.0} commands", c.total_ms, c.commands),
        ),
        ("By kind".to_owned(), format!("draws {draw:.1} · mesh {mesh:.1} · compute {compute:.1} ms")),
    ];
    if c.split_ms > 0.0 {
        rows.push((
            "Mesh split ×4 (vertex work 4 times)".to_owned(),
            format!("{:.1} ms · {:.0} commands", c.split_ms, c.split_commands),
        ));
    }
    if c.untimed + c.unwritten >= 0.5 {
        rows.push(("Not timed".to_owned(), format!("{:.0} past a list's room · {:.0} not written", c.untimed, c.unwritten)));
    }
    for (label, ms, n) in &c.families {
        if *n > 0 {
            rows.push((format!("  {label}"), format!("{ms:.2} ms · {n} programs")));
        }
    }
    for (name, kind, ms, n) in &c.top {
        let label: String = if name.chars().count() > width {
            name.chars().take(width.saturating_sub(1)).chain(['…']).collect()
        } else {
            name.to_string()
        };
        rows.push((format!("{label} [{}]", kind.short()), format!("{ms:.2} ms · {n:.0}")));
    }
    rows
}

/// The rows of the lighting readout (`crate::ambient::readout`, 32 floats).
pub(crate) fn readout_rows(d: &[f32; 32]) -> Vec<(String, String)> {
    let stage = match d[7].round() as i32 {
        1 => "the whole view counted out of doors: left as the game has it",
        2 => "sky: left as it is",
        3 => "this place counted out of doors: left as the game has it",
        4 => "sky the reflected way: left as the game has it",
        5 => "bounded to the room's light",
        6 => "under the bound: left as it is",
        7 => "below the horizon out of doors: toward the light around",
        _ => "not reached",
    };
    let mut rows = vec![
        ("Reflection here".to_owned(), stage.to_owned()),
        (
            "View".to_owned(),
            format!("out of doors {:.2} · sky seen {:.2} · game light {:.3} (sky-lit {:.2}, vs screen {:.2})", d[0], d[1], d[2], d[3], d[4]),
        ),
    ];
    if d[7] >= 3.0 {
        rows.push(("This place".to_owned(), format!("game light {:.3} · sky-lit {:.2} · out of doors {:.2}", d[5], d[6], d[8])));
    }
    if d[7] >= 4.0 {
        rows.push((
            "Reflected way".to_owned(),
            format!(
                "{}near sky {:.2} · far sky {:.2} · kept {:.2} · indoor rule {}",
                if d[27] > -2.0 { format!("height {:.2} · ", d[27]) } else { String::new() },
                d[9],
                d[10],
                d[11],
                if d[15] > 0.0 { format!("on ({:.2})", d[15] - 1.0) } else { "off".to_owned() }
            ),
        ));
    }
    if d[7].round() as i32 == 7 {
        rows.push(("Reflection".to_owned(), format!("game's {:.3} → {:.3} · light that way {:.3}", d[12], d[13], d[14])));
    } else if d[7] >= 5.0 {
        rows.push(("Reflection".to_owned(), format!("{:.3} · bound {:.3} · room light {:.3}", d[12], d[13], d[14])));
    }
    if d[31] > 0.0 {
        rows.push((
            "Indirect light".to_owned(),
            format!("game {:.3} · estimate {:.3} · screen mean {:.3} · bright (kept) {:.3} · out of doors {:.2}", d[16], d[17], d[18], d[19], d[20]),
        ));
        rows.push((
            "Floor".to_owned(),
            format!(
                "asked {:.2} · given {:.3} ({}) · light now {:.3} (game's {:.3}, raised {:.2})",
                d[25],
                d[21],
                if d[26] > 0.0 { "by bright light" } else { "by the mean" },
                d[22],
                d[24],
                d[23]
            ),
        ));
        rows.push((
            "Sky".to_owned(),
            format!(
                "{} · the game's light out under the sky {:.3} · none in view for a while {:.2}{}",
                if d[29] > 0.0 { "the game's sky probe read" } else { "the game's sky probe not read" },
                d[28],
                d[30],
                if d[30] >= 1.0 { " (a room)" } else { "" }
            ),
        ));
    }
    rows
}

/// What the overlay shows, taken a few times a second.
#[derive(Clone, Default)]
pub(crate) struct Stats {
    pub(crate) fps: f64,
    pub(crate) frame_ms: f64,
    pub(crate) p90_ms: f64,
    pub(crate) low1_fps: f64,
    pub(crate) max_ms: f64,
    /// The card's busy share (percent) and the milliseconds that is a frame.
    pub(crate) card_busy: f64,
    pub(crate) card_ms: f64,
    /// The card's work per frame by the title's queue, from its own stamps
    /// (`MUD_CARD_SPANS=1`; none otherwise).
    pub(crate) card_queues: Option<crate::host::spans::ByQueue>,
    /// The submitting thread's work per frame.
    pub(crate) submit_ms: f64,
    /// Copies and texture refreshes per frame (ms).
    pub(crate) copies_ms: f64,
    pub(crate) textures_ms: f64,
    /// Recording the title's lists into ours per frame, all threads
    /// (diagnostics builds: `crate::copystat`).
    pub(crate) record_ms: Option<f64>,
    pub(crate) draws: u64,
    pub(crate) dropped: u64,
    pub(crate) size: (u32, u32),
    pub(crate) gpu_name: String,
    pub(crate) cpu_name: String,
    pub(crate) cpu_pct: f32,
    pub(crate) cores_pct: Vec<f32>,
    /// Bytes. A failed query is `None`, not 0.
    pub(crate) vram_local: Option<(u64, u64)>,
    pub(crate) vram_reserved: Option<u64>,
    pub(crate) vram_dedicated: Option<u64>,
    pub(crate) vram_shared: Option<u64>,
    pub(crate) vram_parts: [u64; 4],
    /// Bytes of host ray tracing's structure memory (`crate::rt::sparse`,
    /// `MUD_RT_HOST=1`; 0 with it off).
    pub(crate) vram_rt_structures: u64,
    /// Bytes: the windows' card sides, title memory by address on the
    /// card, the most of both, windows in card memory the CPU maps
    /// (`crate::shadow::window_card_bytes`).
    pub(crate) vram_windows: [u64; 4],
    /// `[count, bytes]` of windows left in the PC's memory since the start,
    /// at the fifth of the budget kept free, at the most, and for other
    /// reasons (`crate::shadow::windows_refused`).
    pub(crate) vram_windows_refused: [u64; 6],
    pub(crate) vram_other: Option<u64>,
    /// Other processes on the same adapter: `(estimated_total_bytes, top_processes)`.
    pub(crate) vram_others: Option<(u64, Vec<(String, u64)>)>,
    /// The process's private commit: on this driver the card's own memory
    /// counts in it (29-39 GB in play), so it is not the RAM used.
    pub(crate) commit: u64,
    /// The process's RAM (2026-12-13, B5 of the memory plan): its private
    /// working set (Task Manager's number), and its private commit less the
    /// card's own memory in use (the census's measure, `crate::ram`).
    pub(crate) ram_working: u64,
    pub(crate) ram_less_card: u64,
    /// The VRAM tier of the 12 GB control, when it is on (`MUD_VRAM_TIERS`;
    /// `crate::host::panel`'s `vram_tier`).
    pub(crate) vram_tier: Option<String>,
    pub(crate) ram_used: u64,
    pub(crate) ram_total: u64,
    pub(crate) commit_used: u64,
    pub(crate) commit_total: u64,
    pub(crate) translators: Option<Translators>,
    /// The translating threads' slowest list, side work and, with
    /// `MUD_THIN_PROFILE=1`, time by kind of call.
    pub(crate) translator_detail: Option<crate::list::thin::Detail>,
    /// Slots, due, waiting for memory, partly uploaded, oldest due (frames);
    /// uploads and bytes since the start.
    pub(crate) texture_queue: [u64; 5],
    pub(crate) texture_uploads: (u64, u64),
    pub(crate) texture_arrival: TextureArrival,
    /// The card's time by shader over the last two seconds
    /// (`crate::host::costs`), and whether it is being measured.
    pub(crate) shader_costs: Option<crate::host::costs::Shown>,
    pub(crate) shader_costs_on: bool,
    /// With `MUD_MESH_REAL_COUNTS=1`: of the mesh programs this run drew
    /// with (some hundreds looked at), those whose translation gives the
    /// card their own counts, and those told the maxima.
    pub(crate) mesh_counts: Option<[u64; 2]>,
    /// Why those told the maxima are, the commonest first, and how many.
    pub(crate) mesh_counts_why: Vec<(String, u64)>,
    /// Being made; made, loaded, started early (since the start); by path
    /// (library, library recompiled, driver cache, fresh): count, us, longest
    /// us; shader cache hits and misses.
    pub(crate) pipelines_making: u64,
    pub(crate) pipelines: [u64; 3],
    pub(crate) pipeline_paths: [[u64; 3]; 4],
    pub(crate) shader_cache: (u64, u64),
    /// Our frame clock's interval and the title's (ms).
    pub(crate) interval_ms: Option<f64>,
    pub(crate) title_interval_ms: Option<f64>,
    /// Frame times (ms) and when (seconds since the overlay began).
    pub(crate) history: VecDeque<(f32, f32)>,
    pub(crate) now: f32,
    /// With FSR frame generation's swap chain: its rates (`fps` above is the
    /// game's frames).
    pub(crate) generation: Option<Generation>,
}

/// The frame rate the HUD shows big, and what it says under "FPS": the
/// presented frames while frames are generated (the game's below), else the
/// game's.
pub(crate) fn shown_rate(s: &Stats) -> (f64, Option<String>) {
    match s.generation {
        Some(g) if g.share > 0.0 => {
            let real = format!("{:.0}", g.real_fps);
            let key = if g.measured { "menu.hud.real" } else { "menu.hud.real_estimated" };
            (g.presented_fps, Some(tf(key, &[&real])))
        }
        _ => (s.fps, None),
    }
}

/// What the menu asks the presenter to do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Action {
    /// The counters to the log now.
    DumpCounters,
    /// The video memory's use to the log now.
    LogVideoMemory,
    /// The pipeline library saved now.
    SavePipelines,
    /// A frame recorded (`MUD_RECORD`'s trigger file).
    Record,
    /// The live recording of the numbers started or stopped
    /// (`super::record`).
    Recording,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum Tab {
    #[default]
    Stats,
    Title,
    Lighting,
    Switches,
    Diagnostics,
    Cheats,
}

/// The tabs and their names' catalog keys.
const TABS: [(Tab, &str); 6] = [
    (Tab::Stats, "menu.tab.performance"),
    (Tab::Title, "menu.tab.game_settings"),
    (Tab::Lighting, "menu.tab.lighting"),
    (Tab::Switches, "menu.tab.runtime"),
    (Tab::Diagnostics, "menu.tab.tools"),
    (Tab::Cheats, "menu.tab.cheats"),
];

/// The tabs shown: the Cheats tab only once it is switched on
/// (`MUD_CHEATS`, Runtime → Overlay).
fn shown_tabs() -> impl Iterator<Item = (Tab, &'static str)> {
    let cheats = crate::live::CHEATS.get();
    TABS.into_iter().filter(move |(t, _)| *t != Tab::Cheats || cheats).map(|(tab, key)| (tab, t(key)))
}

/// Right-hand contextual inspector content for the currently focused setting.
#[derive(Clone, Default)]
struct InspectorInfo {
    title: String,
    body: String,
    meta: Vec<(String, String, Color32)>,
    reset_entry: Option<&'static str>,
}

/// The menu's own state between frames.
#[derive(Default)]
pub(crate) struct MenuState {
    pub(crate) tab: Tab,
    pub(crate) note: Option<(String, f32)>,
    /// The title's levels chosen and not applied yet.
    pub(crate) title_edits: Vec<(&'static str, u32)>,
    /// Kept for compatibility with existing callers.
    pub(crate) content_height: f32,
    /// The FSR upscaler chosen for the next start: profile (`off`,
    /// `quality`, `balanced`, `performance`) and version (`3`, `4`), read
    /// from the saved settings once.
    pub(crate) fsr_next: Option<(String, String)>,
    /// Optional filter on the Runtime tab's launch variables list.
    pub(crate) env_filter: String,
    /// Last hovered or clicked item key on the active tab (drives both the
    /// white horizontal highlight bar and the right-hand inspector).
    pub(crate) selected_key: String,
    /// Tracks which tab `selected_key` belongs to so switching tabs resets cleanly.
    pub(crate) selected_tab: Tab,
    /// The rows' keys in the order this frame built them, and the last
    /// frame's (Up and Down move in it: [`row_keys`]).
    pub(crate) rows: Vec<String>,
    pub(crate) last_rows: Vec<String>,
    /// The keys' step for the highlighted row's control this frame.
    pub(crate) nav_step: i32,
    /// The keys chose a row: it is scrolled into view.
    pub(crate) nav_scroll: bool,
}

/// The FSR profiles the menu offers for the next start: saved value, the
/// label's catalog key.
/// (The render size a side as a share of the output: 4K out, Quality is
/// 1440p.) Ultra Quality (3/4 a side, 1620p at 4K) crashed the game and was
/// taken out on 2026-12-07 (the user's word); a saved one reads as off.
/// The upscaler pickers' values, also the shared menu's (2026-12-07, plan UI-5).
pub(crate) const FSR_PROFILES: [(&str, &str); 4] = [
    ("off", "menu.fsr.off"),
    ("quality", "menu.fsr.quality"),
    ("balanced", "menu.fsr.balanced"),
    ("performance", "menu.fsr.performance"),
];
pub(crate) const FSR_VERSIONS: [(&str, &str); 2] = [("3", "FSR 3.1"), ("4", "menu.fsr_version.auto")];

/// What the saved settings say for the next start (`fsr_profile`,
/// `fsr_version`), with the defaults (off, 3) for anything else.
pub(crate) fn fsr_next(profile: Option<&str>, version: Option<&str>) -> (String, String) {
    let pick = |v: Option<&str>, choices: &[(&str, &str)], default: &str| {
        let v = v.map(str::trim).unwrap_or(default);
        choices.iter().find(|(k, _)| *k == v).map_or(default, |(k, _)| *k).to_owned()
    };
    (pick(profile, &FSR_PROFILES, "off"), pick(version, &FSR_VERSIONS, "3"))
}

pub(crate) fn gib(bytes: u64) -> f64 {
    bytes as f64 / (1u64 << 30) as f64
}

fn gib_or(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| "N/A".to_owned(), |b| format!("{:.1}", gib(b)))
}

/// The video memory lines: the process's use against the system's budget,
/// and the card's capacity and the shared memory used.
pub(crate) fn video_memory_lines(local: Option<(u64, u64)>, dedicated: Option<u64>, shared: Option<u64>) -> [String; 2] {
    [
        format!("{} of {} GiB budget", gib_or(local.map(|s| s.0)), gib_or(local.map(|s| s.1))),
        format!("capacity {} GiB · shared {} GiB", gib_or(dedicated), gib_or(shared)),
    ]
}

/// Good, so so, bad: for frames a second.
fn fps_color(fps: f64) -> Color32 {
    if fps >= 28.0 {
        TEAL
    } else if fps >= 18.0 {
        AMBER
    } else {
        BAD
    }
}

/// For a frame time (ms).
fn frame_color(ms: f32) -> Color32 {
    if ms <= 38.0 {
        TEAL
    } else if ms <= 72.0 {
        AMBER
    } else {
        BAD
    }
}

/// For a share that is worse as it grows (percent): warn and bad from.
fn share_color(pct: f64, warn: f64, bad: f64) -> Color32 {
    if pct >= bad {
        BAD
    } else if pct >= warn {
        AMBER
    } else {
        TEXT
    }
}

/// A horizontal band from `left` to `right` colour.
fn gradient(painter: &egui::Painter, rect: Rect, left: Color32, right: Color32) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), left);
    mesh.colored_vertex(rect.right_top(), right);
    mesh.colored_vertex(rect.right_bottom(), right);
    mesh.colored_vertex(rect.left_bottom(), left);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

/// Four-corner gradient quad for the atmospheric dusk violet-to-plum backdrop.
fn quad_gradient(painter: &egui::Painter, rect: Rect, tl: Color32, tr: Color32, br: Color32, bl: Color32) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), tl);
    mesh.colored_vertex(rect.right_top(), tr);
    mesh.colored_vertex(rect.right_bottom(), br);
    mesh.colored_vertex(rect.left_bottom(), bl);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

/// Signature the game white-to-lavender horizontal highlight bar (crisp white on
/// the left fading smoothly to soft translucent mauve-white on the right).
fn paint_selection_bar(painter: &egui::Painter, rect: Rect) {
    let x0 = rect.left();
    let x1 = rect.left() + rect.width() * 0.56;
    let x2 = rect.left() + rect.width() * 0.78;
    let x3 = rect.right();
    let y0 = rect.top();
    let y1 = rect.bottom();

    let c0 = Color32::from_rgba_unmultiplied(255, 255, 255, 252);
    let c1 = Color32::from_rgba_unmultiplied(255, 255, 255, 248);
    let c2 = Color32::from_rgba_unmultiplied(238, 224, 242, 168);
    let c3 = Color32::from_rgba_unmultiplied(222, 198, 228, 128);

    let mut mesh = Mesh::default();
    for (x, c) in [(x0, c0), (x1, c1), (x2, c2), (x3, c3)] {
        mesh.colored_vertex(pos2(x, y0), c);
        mesh.colored_vertex(pos2(x, y1), c);
    }
    for i in 0..3u32 {
        let a = i * 2;
        mesh.add_triangle(a, a + 2, a + 1);
        mesh.add_triangle(a + 2, a + 3, a + 1);
    }
    painter.add(egui::Shape::mesh(mesh));
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0f32, white_alpha(120)), StrokeKind::Inside);
}

/// Signature fading rose-pink horizontal rule (used under Inspector titles &
/// section headers).
fn rose_rule(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.5), Sense::hover());
    gradient(ui.painter(), rect, ROSE_TOGGLE, Color32::TRANSPARENT);
}

/// Subtle translucent white horizontal hairline.
fn hairline(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, HAIRLINE);
}

/// Uppercase section heading matching the game's Settings screen (`SETUP`, `VOLUME`).
fn section_heading(ui: &mut egui::Ui, title: &str) {
    ui.add_space(6.0);
    ui.label(heading_text(title, 14.5).strong().color(TEXT));
    ui.add_space(3.0);
}

/// Keycap badge (crisp white rounded-square chip with dark charcoal text, like
/// the console/PC prompt icons in the bottom-right legend).
fn keycap(ui: &mut egui::Ui, key: &str) {
    egui::Frame::new()
        .fill(Color32::WHITE)
        .corner_radius(3.0)
        .inner_margin(Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(key).size(10.0).strong().color(INK_DARK));
        });
}

/// Clickable footer legend item (`LABEL [KEY]`). Must be called inside a
/// `right_to_left` row so emitting the keycap before the label places the
/// label on the left and the keycap badge on the right without expanding width.
fn legend_action(ui: &mut egui::Ui, label: &str, key: Option<&str>, emphasized: bool, enabled: bool) -> egui::Response {
    ui.add_enabled_ui(enabled, |ui| {
        let (fill, border, fg) = if !enabled {
            (Color32::TRANSPARENT, Stroke::NONE, FAINT)
        } else if emphasized {
            (Color32::WHITE, Stroke::new(1.0f32, Color32::WHITE), INK_DARK)
        } else {
            (white_alpha(20), Stroke::new(1.0f32, white_alpha(48)), TEXT)
        };
        let resp = egui::Frame::new()
            .fill(fill)
            .stroke(border)
            .corner_radius(2.0)
            .inner_margin(Margin::symmetric(9, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if let Some(k) = key {
                        if emphasized {
                            egui::Frame::new()
                                .fill(INK_DARK)
                                .corner_radius(2.0)
                                .inner_margin(Margin::symmetric(4, 1))
                                .show(ui, |ui| {
                                    ui.label(RichText::new(k).size(9.5).strong().color(Color32::WHITE));
                                });
                        } else {
                            keycap(ui, k);
                        }
                    }
                    ui.label(RichText::new(label).size(11.5).strong().color(fg));
                });
            })
            .response
            .interact(Sense::click());
        if resp.hovered() && enabled && !emphasized {
            ui.painter().rect_filled(resp.rect, 2.0, white_alpha(28));
        }
        resp
    })
    .inner
}

/// Compact pill button for presets and inline actions (active = crisp white block).
fn ui_chip(ui: &mut egui::Ui, text: &str, active: bool, enabled: bool) -> egui::Response {
    let (fill, stroke, color) = if !enabled {
        (white_alpha(10), Stroke::new(1.0f32, white_alpha(20)), FAINT)
    } else if active {
        (Color32::WHITE, Stroke::new(1.0f32, Color32::WHITE), INK_DARK)
    } else {
        (white_alpha(22), Stroke::new(1.0f32, white_alpha(48)), TEXT)
    };
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(text).size(11.5).strong().color(color))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(2.0)
            .min_size(vec2(0.0, 24.0)),
    )
}

/// Soft tinted notice banner inside inspector or list.
fn note(ui: &mut egui::Ui, text: &str, color: Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.14))
        .stroke(Stroke::new(1.0f32, color.gamma_multiply(0.38)))
        .corner_radius(3.0)
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(text).size(11.5).color(TEXT));
        });
}

/// the game pill toggle switch: soft rose-pink track with white knob when ON,
/// translucent track with white knob when OFF.
fn ui_toggle(ui: &mut egui::Ui, on: &mut bool, on_light: bool) -> egui::Response {
    let size = vec2(36.0, 18.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() || take_nav() != 0 {
        *on = !*on;
        response.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool_responsive(response.id, *on);
        let radius = rect.height() / 2.0;
        let off_fill = if on_light {
            rgba(64, 42, 74, 96)
        } else {
            white_alpha(46)
        };
        let fill = lerp_color(off_fill, ROSE_TOGGLE, t);
        let border = if *on {
            rgba(46, 20, 38, 145)
        } else if on_light {
            rgba(46, 28, 56, 150)
        } else {
            white_alpha(120)
        };
        let p = ui.painter();
        p.rect(rect, radius, fill, Stroke::new(1.0f32, border), StrokeKind::Inside);
        let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), t);
        let knob_r = radius - 2.5;
        p.circle(pos2(x, rect.center().y), knob_r, Color32::WHITE, Stroke::new(0.8f32, rgba(40, 22, 46, 120)));
    }
    response
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgba_premultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// Custom flat the game slider rail with rose-pink active fill and crisp white knob.
fn ui_slider(ui: &mut egui::Ui, value: &mut f32, min: f32, max: f32, on_light: bool) -> egui::Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(114.0, 20.0), Sense::click_and_drag());
    let span = (max - min).max(f32::EPSILON);
    if (response.dragged() || response.clicked())
        && let Some(pos) = response.interact_pointer_pos()
    {
        let t = ((pos.x - (rect.left() + 6.0)) / (rect.width() - 12.0)).clamp(0.0, 1.0);
        let next = min + t * span;
        if (next - *value).abs() > f32::EPSILON {
            *value = next;
            response.mark_changed();
        }
    }
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let t = ((*value - min) / span).clamp(0.0, 1.0);
        let rail = Rect::from_min_max(pos2(rect.left() + 6.0, rect.center().y - 2.0), pos2(rect.right() - 6.0, rect.center().y + 2.0));
        let track_bg = if on_light { rgba(44, 24, 54, 90) } else { white_alpha(52) };
        p.rect_filled(rail, 2.0, track_bg);
        let fill_x = rail.left() + rail.width() * t;
        if fill_x > rail.left() + 1.0 {
            let filled = Rect::from_min_max(rail.min, pos2(fill_x, rail.bottom()));
            p.rect_filled(filled, 2.0, ROSE_BRIGHT);
        }
        p.circle(
            pos2(fill_x, rect.center().y),
            5.5,
            Color32::WHITE,
            Stroke::new(1.0f32, rgba(36, 18, 44, 150)),
        );
    }
    response
}

/// Inline the game `<  >` stepper (`Value  i / N  < >`), returns `-1`, `0`, or `+1`.
fn ui_stepper(
    ui: &mut egui::Ui,
    value_text: &str,
    index_text: Option<&str>,
    on_light: bool,
    accent_value: bool,
    enabled: bool,
) -> i32 {
    let mut delta = 0;
    let fg = if !enabled {
        FAINT
    } else if accent_value {
        if on_light { Color32::from_rgb(176, 26, 92) } else { ROSE_BRIGHT }
    } else if on_light {
        INK_DARK
    } else {
        TEXT
    };
    let muted_fg = if on_light { Color32::from_rgba_unmultiplied(32, 20, 44, 175) } else { DIM };

    let arrow = |ui: &mut egui::Ui, glyph: &str| -> bool {
        let (r, resp) = ui.allocate_exact_size(vec2(18.0, 22.0), if enabled { Sense::click() } else { Sense::hover() });
        if resp.hovered() && enabled {
            ui.painter().rect_filled(r, 2.0, if on_light { Color32::from_rgba_unmultiplied(24, 16, 32, 28) } else { white_alpha(34) });
        }
        ui.painter().text(
            r.center(),
            Align2::CENTER_CENTER,
            glyph,
            FontId::proportional(14.0),
            if enabled { fg } else { FAINT },
        );
        resp.clicked() && enabled
    };

    // Drawn inside a right-to-left layout, so we emit right-to-left: `›`,
    // `i / N`, `‹`, `Value` (`Value  ‹ 2 / 4 ›`, as the launcher and the
    // NVIDIA engine's menu).
    if arrow(ui, "›") {
        delta = 1;
    }
    if let Some(idx) = index_text {
        ui.label(RichText::new(idx).size(11.5).color(muted_fg));
    }
    if arrow(ui, "‹") {
        delta = -1;
    }
    ui.add_space(6.0);
    let val_resp = ui.add(egui::Label::new(RichText::new(value_text).size(12.5).strong().color(fg)).sense(if enabled {
        Sense::click()
    } else {
        Sense::hover()
    }));
    if val_resp.clicked() && enabled {
        delta = 1;
    }
    let keys = take_nav();
    if keys != 0 && enabled {
        delta = keys;
    }
    delta
}

/// Core the game flat setting row: thin bottom hairline, full-width hover/select
/// hit area, signature white-to-transparent horizontal highlight bar with dark
/// text on the left, and custom right-side control.
fn setting_row(
    ui: &mut egui::Ui,
    state: &mut MenuState,
    key: &str,
    label: &str,
    modified: bool,
    control: impl FnOnce(&mut egui::Ui, bool),
) -> bool {
    if state.selected_key.is_empty() {
        state.selected_key = key.to_owned();
    }
    state.rows.push(key.to_owned());
    let width = ui.available_width();
    let height = 36.0;
    let (rect, row_resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    // (The mouse takes the row it moves over; resting, it leaves the row
    // the keys chose.)
    let pointer_moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO || i.raw_scroll_delta != egui::Vec2::ZERO);
    if (pointer_moved && ui.rect_contains_pointer(rect)) || row_resp.clicked() {
        state.selected_key = key.to_owned();
    }
    let highlighted = state.selected_key == key;
    if highlighted && std::mem::take(&mut state.nav_scroll) {
        ui.scroll_to_rect(rect, None);
    }

    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        if highlighted {
            paint_selection_bar(p, rect);
        } else {
            p.line_segment([pos2(rect.left(), rect.bottom()), pos2(rect.right(), rect.bottom())], Stroke::new(1.0f32, HAIRLINE));
        }
    }

    let inner = rect.shrink2(vec2(10.0, 0.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
    let fg = if highlighted { INK_DARK } else { TEXT };
    child.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(RichText::new(label).size(13.0).color(fg));
        if modified {
            let (dot, _) = ui.allocate_exact_size(vec2(6.0, 6.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 3.0, if highlighted { Color32::from_rgb(200, 32, 102) } else { ROSE_BRIGHT });
        }
    });
    let step = if highlighted { std::mem::take(&mut state.nav_step) } else { 0 };
    NAV.with(|n| n.set(step));
    child.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        control(ui, highlighted);
    });
    NAV.with(|n| n.set(0));
    highlighted
}

/// The menu's keys for its rows, before the tab is built: Up and Down
/// choose the row before or after (in the order the last frame built
/// them), Left steps the row's control back, Right and Enter forward; not
/// while a text field has the keyboard. (Esc closes the menu: `input.rs`.)
fn row_keys(ctx: &egui::Context, state: &mut MenuState) {
    state.last_rows = std::mem::take(&mut state.rows);
    state.nav_step = 0;
    if wants_keyboard() || ctx.wants_keyboard_input() {
        return;
    }
    let (up, down, left, right, enter) = ctx.input(|i| {
        (
            i.key_pressed(Key::ArrowUp),
            i.key_pressed(Key::ArrowDown),
            i.key_pressed(Key::ArrowLeft),
            i.key_pressed(Key::ArrowRight),
            i.key_pressed(Key::Enter),
        )
    });
    if (up || down) && !state.last_rows.is_empty() {
        let n = state.last_rows.len();
        let at = state.last_rows.iter().position(|k| *k == state.selected_key);
        let next = match (at, down) {
            (None, _) => 0,
            (Some(i), true) => (i + 1).min(n - 1),
            (Some(i), false) => i.saturating_sub(1),
        };
        state.selected_key = state.last_rows[next].clone();
        state.nav_scroll = true;
    }
    if left {
        state.nav_step = -1;
    } else if right || enter {
        state.nav_step = 1;
    }
}

/// Renders the right-hand contextual inspector (exact match to the game's
/// `MUTE LICENSED MUSIC` panel: uppercase heading + fading rose-pink rule +
/// clean description + optional key-value details and reset button).
fn render_inspector(ui: &mut egui::Ui, info: &InspectorInfo) {
    if info.title.is_empty() {
        return;
    }
    let title = if mudskipper_core::i18n::is_english() { info.title.to_ascii_uppercase() } else { info.title.to_uppercase() };
    ui.label(heading_text(title, 16.0).strong().color(TEXT));
    ui.add_space(1.0);
    rose_rule(ui);
    ui.add_space(8.0);
    if !info.body.is_empty() {
        ui.label(RichText::new(&info.body).size(12.5).color(SUBTEXT));
    }
    if !info.meta.is_empty() {
        ui.add_space(10.0);
        hairline(ui);
        ui.add_space(4.0);
        for (k, v, col) in info.meta.iter().filter(|(k, _, _)| k != t("menu.meta.variable") || advanced()) {
            ui.horizontal(|ui| {
                ui.label(RichText::new(k).size(11.5).color(DIM));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(v).size(11.5).color(*col));
                });
            });
        }
    }
    if let Some(entry_name) = info.reset_entry
        && let Some(e) = crate::live::entries().iter().find(|e| e.name() == entry_name)
        && e.changed()
    {
        ui.add_space(10.0);
        if ui_chip(ui, t("menu.restore_default"), false, true).clicked() {
            e.reset();
        }
    }
}

/// Clean translucent dusk-plum container used on the Performance dashboard.
fn dash_panel<R>(ui: &mut egui::Ui, title: &str, meta: Option<&str>, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(PANEL_DARK)
        .stroke(Stroke::new(1.0f32, HAIRLINE))
        .corner_radius(3.0)
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            if !title.is_empty() {
                ui.horizontal(|ui| {
                    ui.label(heading_text(title, 12.5).strong().color(TEXT));
                    if let Some(meta) = meta {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(meta).size(10.5).color(DIM));
                        });
                    }
                });
                rose_rule(ui);
                ui.add_space(1.0);
            }
            add(ui)
        })
        .inner
}

/// A row of a name (muted) and a value (right-aligned).
fn kv(ui: &mut egui::Ui, key: &str, value: impl Into<String>, color: Color32) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(key).size(12.0).color(DIM));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(value.into()).size(12.0).color(color));
        });
    });
}

/// Progress bar filled with `color`.
fn bar(ui: &mut egui::Ui, share: f64, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 5.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 2.0, white_alpha(24));
    let w = rect.width() * share.clamp(0.0, 1.0) as f32;
    if w >= 1.0 {
        let filled = Rect::from_min_size(rect.min, vec2(w, rect.height()));
        p.rect_filled(filled, 2.0, color);
    }
}

/// Stacked bar showing VRAM breakdown (targets, textures, buffers, BVH, other).
fn stacked_vram_bar(ui: &mut egui::Ui, parts: [u64; 4], other: u64, budget: u64) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 7.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 2.0, white_alpha(24));
    let denom = budget.max(1) as f64;
    let segments = [
        (parts[0], ROSE_BRIGHT),
        (parts[1], TEAL),
        (parts[2], BLUE_ACCENT),
        (parts[3], VIOLET_ACCENT),
        (other, white_alpha(150)),
    ];
    let mut x = rect.left();
    for (bytes, color) in segments {
        if bytes == 0 || x >= rect.right() {
            continue;
        }
        let w = (rect.width() * (bytes as f64 / denom) as f32).min(rect.right() - x);
        if w >= 1.0 {
            let seg = Rect::from_min_size(pos2(x, rect.top()), vec2(w, rect.height()));
            p.rect_filled(seg, 1.0, color);
            x += w;
        }
    }
}

/// Frame-time line graph styled in rose-pink over translucent dusk plum.
fn graph(ui: &mut egui::Ui, stats: &Stats, height: f32, guides: bool) {
    let width = ui.available_width().max(120.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect(rect, 2.0, PANEL_INNER, Stroke::new(1.0f32, HAIRLINE_SOFT), StrokeKind::Inside);
    let peak = stats.history.iter().map(|h| h.1).fold(40.0f32, f32::max).min(250.0);
    let top = [50.0f32, 100.0, 133.0, 200.0, 250.0].into_iter().find(|t| peak <= *t).unwrap_or(250.0);
    let y = |ms: f32| rect.bottom() - 4.0 - (ms / top).clamp(0.0, 1.0) * (rect.height() - 8.0);
    for (ms, text) in [(16.7f32, "60 FPS"), (33.3, "30 FPS"), (66.7, "15 FPS")] {
        if ms < top {
            let at = y(ms);
            painter.line_segment([pos2(rect.left() + 4.0, at), pos2(rect.right() - 4.0, at)], Stroke::new(1.0f32, white_alpha(26)));
            if guides && (ms / top > 0.16) {
                painter.text(pos2(rect.right() - 6.0, at - 2.0), Align2::RIGHT_BOTTOM, text, FontId::proportional(9.5), DIM);
            }
        }
    }
    let x = |t: f32| rect.right() - 3.0 - (stats.now - t) / GRAPH_SECONDS * (rect.width() - 6.0);
    let points: Vec<Pos2> = stats
        .history
        .iter()
        .filter(|(t, _)| stats.now - t <= GRAPH_SECONDS)
        .map(|&(t, ms)| pos2(x(t), y(ms)))
        .collect();
    if points.len() >= 2 {
        let mut fill = Mesh::default();
        let base = rect.bottom() - 2.0;
        for p in &points {
            fill.colored_vertex(*p, ROSE_BRIGHT.gamma_multiply(0.32));
            fill.colored_vertex(pos2(p.x, base), ROSE_BRIGHT.gamma_multiply(0.0));
        }
        for i in 0..points.len() as u32 - 1 {
            let (a, b, c, d) = (2 * i, 2 * i + 1, 2 * i + 2, 2 * i + 3);
            fill.add_triangle(a, b, c);
            fill.add_triangle(c, b, d);
        }
        painter.add(egui::Shape::mesh(fill));
        painter.add(egui::Shape::line(points, Stroke::new(1.6f32, ROSE)));
    }
    for &(t, ms) in stats.history.iter().filter(|(t, ms)| stats.now - t <= GRAPH_SECONDS && *ms > 72.0) {
        painter.circle_filled(pos2(x(t), y(ms)), 2.4, frame_color(ms));
    }
}

/// The compact HUD in the upper left corner (matching the Night minimap glass).
pub(crate) fn hud(ctx: &egui::Context, stats: &Stats) {
    egui::Area::new(egui::Id::new("mudskipper hud"))
        .anchor(spot(Spot::TopLeft).0, spot(Spot::TopLeft).1)
        .interactable(false)
        .order(egui::Order::Background)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(HUD_BG)
                .stroke(Stroke::new(1.0f32, BORDER_CRISP))
                .corner_radius(6.0)
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(214.0);
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.horizontal(|ui| {
                        let (fps, real) = shown_rate(stats);
                        ui.label(RichText::new(format!("{fps:.0}")).size(29.0).strong().color(fps_color(fps)));
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.add_space(if real.is_some() { 3.0 } else { 6.0 });
                            ui.label(RichText::new("FPS").size(10.0).strong().color(ROSE));
                            if let Some(real) = real {
                                ui.label(RichText::new(real).size(9.5).color(DIM));
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.vertical(|ui| {
                                ui.with_layout(Layout::top_down(Align::Max), |ui| {
                                    ui.label(RichText::new(format!("{:.1} ms", stats.frame_ms)).size(13.0).color(TEXT));
                                    ui.label(
                                        RichText::new(tf("menu.hud.p90_max", &[&format!("{:.0}", stats.p90_ms), &format!("{:.0}", stats.max_ms)]))
                                            .size(10.0)
                                            .color(DIM),
                                    );
                                });
                            });
                        });
                    });
                    graph(ui, stats, 34.0, false);
                    ui.add_space(3.0);
                    let row = |ui: &mut egui::Ui, key: &str, value: String, color: Color32| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(key).size(11.5).color(DIM));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(value).size(11.5).color(color));
                            });
                        });
                    };
                    row(ui, t("menu.hud.gpu_busy"), format!("{:.0}% · {:.1} ms", stats.card_busy, stats.card_ms), share_color(stats.card_busy, 90.0, 99.0));
                    row(ui, t("menu.hud.submit"), format!("{:.1} ms", stats.submit_ms), if stats.submit_ms > 30.0 { AMBER } else { TEXT });
                    if let Some((used, budget)) = stats.vram_local {
                        let pct = used as f64 * 100.0 / budget.max(1) as f64;
                        let warn = crate::vram::warn_percent() as f64;
                        row(ui, "VRAM", format!("{:.1} / {:.1} GB · {pct:.0}%", gib(used), gib(budget)), share_color(pct, warn, 100.0));
                    }
                    if let Some(t) = stats.translators {
                        row(ui, super::lang::t("menu.hud.late_lists"), format!("{:.1} · {:.0} ms", t.late_lists, t.latest_ms), if t.late_lists >= 1.0 { AMBER } else { TEXT });
                    }
                    if stats.pipelines_making > 0 {
                        row(ui, t("menu.hud.pipelines"), tf("menu.hud.compiling", &[&stats.pipelines_making]), AMBER);
                    }
                });
        });
}

/// The row of the memory sweep's waits for everything sent
/// (`crate::host::sweep_waits`): how many in the last ten seconds, their
/// mean and longest.
pub(crate) fn sweep_waits_text(waits: usize, mean: f32, most: f32, behind: usize) -> String {
    let waits = if waits == 0 {
        "none in the last 10 s".to_owned()
    } else {
        format!("{waits} in the last 10 s · {mean:.1} ms each, longest {most:.1}")
    };
    if behind == 0 { waits } else { format!("{waits} · {behind} sweeps without one") }
}

/// The small fps counter's lines ([`fps_counter`]): the rate shown, then
/// with frames generated the game's own and what makes them (`motion`: the
/// motion interpolation's, `Some(true)` from the game's motion vectors),
/// else that none are; and the real frame time.
pub(crate) fn counter_lines(s: &Stats, method: Option<&str>) -> (String, String) {
    let (fps, real) = shown_rate(s);
    let big = format!("{fps:.0} FPS");
    let small = match (real, s.generation) {
        (Some(_), Some(g)) => {
            let by = method.unwrap_or_else(|| t("menu.counter.fsr"));
            tf("menu.counter.generated", &[&format!("{:.0}", g.real_fps), &by, &format!("{:.1}", s.frame_ms)])
        }
        _ => tf("menu.counter.none", &[&format!("{:.1}", s.frame_ms)]),
    };
    (big, small)
}

/// The small fps counter at the top left ([`crate::live::FPS_COUNTER`]).
pub(crate) fn fps_counter(ctx: &egui::Context, stats: &Stats) {
    // (NVIDIA: DLSS's frame generation in place of Mudskipper's own names itself.)
    let (big, small) = counter_lines(stats, crate::nv::dlssg::method_label().or_else(crate::interp::method_label));
    let (fps, _) = shown_rate(stats);
    egui::Area::new(egui::Id::new("mudskipper fps counter"))
        .anchor(spot(Spot::TopLeft).0, spot(Spot::TopLeft).1)
        .interactable(false)
        .order(egui::Order::Background)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(HUD_BG)
                .stroke(Stroke::new(1.0f32, BORDER_CRISP))
                .corner_radius(6.0)
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new(big).size(20.0).strong().color(fps_color(fps)));
                    ui.label(RichText::new(small).size(10.5).color(DIM));
                });
        });
}

/// A place of the one overlay look (`mudskipper_menu::hud`, 2026-12-07, plan
/// UI-8b) as an egui anchor and its offset.
fn spot(s: Spot) -> (Align2, egui::Vec2) {
    let inset = hud::INSET as f32;
    match s {
        Spot::TopLeft => (Align2::LEFT_TOP, vec2(inset, inset)),
        Spot::TopMiddle => (Align2::CENTER_TOP, vec2(0.0, inset)),
        Spot::TopRight => (Align2::RIGHT_TOP, vec2(-inset, inset)),
        Spot::BottomRight => (Align2::RIGHT_BOTTOM, vec2(-inset, -inset)),
    }
}

/// The frame recording's mark in the upper right corner (diagnostics builds).
pub(crate) fn rec_mark(ctx: &egui::Context, text: &str) {
    egui::Area::new(egui::Id::new("mudskipper recording"))
        .anchor(spot(Spot::TopRight).0, spot(Spot::TopRight).1)
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::new().fill(HUD_BG).corner_radius(6.0).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                ui.label(RichText::new(text).size(18.0).strong().color(Color32::from_rgb(255, 70, 70)));
            });
        });
}

/// The system specs in the upper right corner (F5, [`super::specs`]): the
/// CPU, the GPU and the RAM by name, each with its load. (Plan UI-8b moved
/// them bottom right on 2026-12-07; put back top right the same day, the
/// user's word: the specs "as it was before", on larp too.)
pub(crate) fn specs(ctx: &egui::Context, stats: &Stats) {
    use super::specs::{gpu_pct, ram, ram_line, short_cpu, short_gpu};
    let named = |name: &str, none: &str, short: fn(&str) -> String| if name.is_empty() { none.to_owned() } else { short(name) };
    let cpu = named(&stats.cpu_name, "CPU", short_cpu);
    let gpu = named(&stats.gpu_name, "GPU", short_gpu);
    let gpu_pct = gpu_pct().map_or(stats.card_busy, f64::from);
    let ram_pct = stats.ram_used as f64 / stats.ram_total.max(1) as f64 * 100.0;
    let lines = [
        (cpu, f64::from(stats.cpu_pct), share_color(f64::from(stats.cpu_pct), 85.0, 97.0)),
        (gpu, gpu_pct, TEXT),
        (ram_line(ram(), stats.ram_total), ram_pct, share_color(ram_pct, 85.0, 95.0)),
    ];
    // The card's memory in use beside the GPU's load (the user's ask,
    // 2026-12-10): what the system counts of ours, against the card's own
    // memory (else the budget it gives us).
    let vram = specs_vram(stats.vram_local, stats.vram_dedicated);
    // Larp's rows beneath (2026-12-11, the user's request to bring larp's F1
    // to F11 keys and panels to the Mudskipper AMD build): the driver,
    // Windows, the output and upscaler, frame generation with the rate it
    // shows (FSR's, as larp shows its own) and the engine. What is not read
    // yet (`super::specs`' thread reads it) is left out, not waited for.
    let info = specs_info_rows(stats);
    egui::Area::new(egui::Id::new("mudskipper specs"))
        .anchor(spot(Spot::TopRight).0, spot(Spot::TopRight).1)
        .interactable(false)
        .order(egui::Order::Background)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(HUD_BG)
                .stroke(Stroke::new(1.0f32, BORDER_CRISP))
                .corner_radius(6.0)
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    egui::Grid::new("mudskipper specs lines").num_columns(2).spacing(vec2(10.0, 3.0)).show(ui, |ui| {
                        for (row, (name, pct, color)) in lines.into_iter().enumerate() {
                            ui.label(RichText::new(name).size(15.0).strong().color(SUBTEXT));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                // Right to left: on the GPU's row the card's
                                // memory goes to the right of its load.
                                if row == 1
                                    && let Some((text, vram_pct)) = &vram
                                {
                                    ui.label(RichText::new(text).size(15.0).strong().color(share_color(*vram_pct, 85.0, 95.0)));
                                }
                                ui.label(RichText::new(format!("({:.0}%)", pct.clamp(0.0, 100.0))).size(15.0).strong().color(color));
                            });
                            ui.end_row();
                        }
                    });
                    // (2026-12-11: larp's rows, smaller, beneath the loads.)
                    ui.add_space(4.0);
                    egui::Grid::new("mudskipper specs info").num_columns(2).spacing(vec2(10.0, 2.0)).show(ui, |ui| {
                        for (label, value) in &info {
                            ui.label(RichText::new(*label).size(12.0).color(DIM));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(value).size(12.0).color(SUBTEXT));
                            });
                            ui.end_row();
                        }
                    });
                });
        });
}

/// The specs' rows beneath the loads (2026-12-11, larp's: driver, Windows,
/// output and upscaler, frame generation, engine), each a label and its
/// value; those not read yet left out.
fn specs_info_rows(stats: &Stats) -> Vec<(&'static str, String)> {
    let mut rows = Vec::new();
    if let Some(a) = super::specs::adapter_read() {
        rows.push((t("perfpage.driver"), a.driver.clone()));
    }
    if let Some(w) = super::specs::windows_read() {
        rows.push((t("specs.windows"), w.to_owned()));
    }
    let size = if stats.size.0 > 0 { format!("{}×{}", stats.size.0, stats.size.1) } else { "-".to_owned() };
    let upscaler = super::upscaler().unwrap_or_else(|| t("perfpage.upscaler_own").to_owned());
    rows.push((t("perfpage.output"), format!("{size} · {upscaler}")));
    rows.push((t("perfpage.generation"), specs_generation_text(stats)));
    rows.push((t("specs.engine"), super::specs::ENGINE.to_owned()));
    rows
}

/// Frame generation as the specs say it: what makes the frames and the rate
/// shown with the game's own (`FSR frame generation · 120 FPS · real 60`),
/// or off (2026-12-11, as larp's specs and perf page show its rate).
fn specs_generation_text(stats: &Stats) -> String {
    match shown_rate(stats) {
        (fps, Some(real)) => {
            let by = crate::nv::dlssg::method_label().or_else(crate::interp::method_label).unwrap_or_else(|| t("menu.counter.fsr"));
            format!("{by} · {fps:.0} FPS · {real}")
        }
        (_, None) => t("menu.choice.off").to_owned(),
    }
}

/// The specs' card memory beside the GPU's load: `VRAM 18.1 GB (75%)`, ours
/// in use against the card's own memory (`dedicated`), or against the
/// budget the system gives us where the card's size is not known; `None`
/// before the first reading.
fn specs_vram(local: Option<(u64, u64)>, dedicated: Option<u64>) -> Option<(String, f64)> {
    let (used, budget) = local?;
    let of = dedicated.filter(|&d| d > 0).unwrap_or(budget).max(1);
    let pct = used as f64 * 100.0 / of as f64;
    Some((format!("VRAM {:.1} GB ({:.0}%)", used as f64 / (1u64 << 30) as f64, pct.clamp(0.0, 100.0)), pct))
}

/// Top KPI stat tile on the Performance tab.
fn kpi_tile(ui: &mut egui::Ui, width: f32, value: String, unit: &str, label: &str, accent: Color32) {
    ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
        let resp = egui::Frame::new()
            .fill(PANEL_DARK)
            .stroke(Stroke::new(1.0f32, HAIRLINE))
            .corner_radius(3.0)
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width((width - 24.0).max(60.0));
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    ui.label(RichText::new(value).size(22.0).strong().color(accent));
                    ui.label(RichText::new(unit).size(10.5).strong().color(DIM));
                });
                ui.label(RichText::new(label).size(10.0).strong().color(DIM));
            })
            .response;
        // Subtle top accent hairline matching the metric health color.
        let top_bar = Rect::from_min_size(resp.rect.left_top(), vec2(resp.rect.width(), 2.0));
        gradient(ui.painter(), top_bar, accent.gamma_multiply(0.95), Color32::TRANSPARENT);
    });
}

/// The labels of the frame time, 90th percentile and 1% low tiles: of the
/// game's real frames when frames are generated (the rate tile then counts
/// the generated ones too).
pub(crate) fn stat_labels(generated: bool) -> [&'static str; 3] {
    if generated {
        [t("menu.perf.real_frame_time"), t("menu.perf.real_p90"), t("menu.perf.real_low")]
    } else {
        [t("menu.perf.frame_time"), t("menu.perf.p90"), t("menu.perf.low")]
    }
}

fn stats_tab(ui: &mut egui::Ui, s: &Stats) {
    let gap = 8.0;
    let avail = ui.available_width();
    let tile_w = (avail - 3.0 * gap) / 4.0;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        // With frames generated the first tile counts every frame shown and
        // the others the game's own (real) frames, said so: 44 shown beside
        // a 45 ms frame time read as a mistake.
        let generated = matches!(shown_rate(s), (_, Some(_)));
        match shown_rate(s) {
            (fps, Some(_)) => kpi_tile(ui, tile_w, format!("{fps:.0}"), "FPS", t("menu.perf.presented"), fps_color(fps)),
            _ => kpi_tile(ui, tile_w, format!("{:.0}", s.fps), "FPS", t("menu.perf.frame_rate"), fps_color(s.fps)),
        }
        let [time, p90, low] = stat_labels(generated);
        kpi_tile(ui, tile_w, format!("{:.1}", s.frame_ms), "MS", time, frame_color(s.frame_ms as f32));
        kpi_tile(ui, tile_w, format!("{:.0}", s.p90_ms), "MS", p90, frame_color(s.p90_ms as f32));
        kpi_tile(ui, tile_w, format!("{:.0}", s.low1_fps), "FPS", low, fps_color(s.low1_fps));
    });

    let worst_meta = tf("menu.perf.history_meta", &[&format!("{GRAPH_SECONDS:.0}"), &format!("{:.0}", s.max_ms)]);
    dash_panel(ui, t("menu.perf.history"), Some(&worst_meta), |ui| {
        graph(ui, s, 66.0, true);
    });

    let col_gap = 10.0;
    let col_w = (ui.available_width() - col_gap) * 0.5;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = col_gap;
        ui.allocate_ui_with_layout(vec2(col_w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            dash_panel(ui, t("menu.perf.pipeline"), None, |ui| {
                let gpu_col = share_color(s.card_busy, 90.0, 99.0);
                kv(ui, t("menu.hud.gpu_busy"), format!("{:.0}% · {:.1} ms", s.card_busy, s.card_ms), gpu_col);
                bar(ui, s.card_busy / 100.0, if s.card_busy >= 95.0 { AMBER } else { ROSE_BRIGHT });
                if let Some(q) = s.card_queues {
                    // What async compute could overlap at most: the title's
                    // compute queue's share of the card's work.
                    let share = q.compute / q.busy.max(1e-6) * 100.0;
                    kv(
                        ui,
                        t("menu.perf.gpu_by_queue"),
                        format!(
                            "draw {:.1} · compute {:.1} ({share:.0}%) · joined {:.1} · copy {:.1} ms",
                            q.drawing, q.compute, q.joined, q.copy
                        ),
                        TEXT,
                    );
                    // Of that, our lists' stretches (uploads ahead of the
                    // title's lists, our steps, the compare) against the
                    // title's lists (with the barriers and clamps we put in
                    // them); and the card's time between those submissions:
                    // idle, waiting at a queue's wait (the up queue's,
                    // `upq`), or on submissions not stamped. "GPU busy"
                    // counts a wait as busy: something is queued.
                    let ours = q.ours / q.busy.max(1e-6) * 100.0;
                    kv(
                        ui,
                        t("menu.perf.gpu_ours"),
                        format!(
                            "ours {:.1} ms ({ours:.0}%) · game {:.1} · gaps {:.1} ms",
                            q.ours,
                            (q.busy - q.ours).max(0.0),
                            q.idle
                        ),
                        TEXT,
                    );
                }
                ui.add_space(2.0);
                kv(ui, t("menu.perf.submit_thread"), format!("{:.1} ms", s.submit_ms), if s.submit_ms > 30.0 { AMBER } else { TEXT });
                kv(ui, t("menu.perf.copies"), format!("{:.1} / {:.1} ms", s.copies_ms, s.textures_ms), TEXT);
                if let Some(ms) = s.record_ms {
                    kv(ui, t("menu.perf.list_recording"), format!("{ms:.1} ms (all threads)"), TEXT);
                }
                kv(ui, t("menu.perf.resolution"), format!("{}×{} · {}", s.size.0, s.size.1, s.draws), TEXT);
                kv(ui, t("menu.perf.upscaler"), super::upscaler().unwrap_or_else(|| t("menu.perf.native").to_owned()), TEXT);
                if let Some(g) = s.generation {
                    let presented = if g.measured { format!("{:.0}", g.presented_fps) } else { format!("~{:.0}", g.presented_fps) };
                    kv(ui, t("menu.perf.frame_generation"), format!("{presented} fps ({:.0} real · {:.1}×)", g.real_fps, 1.0 + g.share), TEAL);
                    if g.share > 0.0 {
                        kv(ui, t("menu.perf.hudless"), format!("{:.0}%", g.hudless * 100.0), if g.hudless < 0.5 { AMBER } else { DIM });
                    }
                }
                // (Not the ray-tracing structure builder's dispatches, left
                // out on purpose with host ray tracing off: draws skipped
                // for any other reason, as the recording's lines say.)
                let why = &s.texture_arrival.skipped;
                let skipped = if why.iter().all(|&n| n == 0.0) { s.dropped } else { why[1..].iter().sum::<f64>().round() as u64 };
                if skipped > 0 {
                    kv(ui, t("menu.perf.draws_skipped"), format!("{skipped} / frame"), AMBER);
                }
                let clock = match (s.interval_ms, s.title_interval_ms) {
                    (Some(now), Some(title)) if (now - title).abs() > 0.01 => format!("{now:.1} ms (game {title:.1})"),
                    (Some(now), _) => format!("{now:.2} ms"),
                    _ => t("menu.off").to_owned(),
                };
                kv(ui, t("menu.perf.frame_clock"), clock, DIM);
                let (waits, mean, most) = crate::host::sweep_waits();
                let behind = crate::host::sweeps_behind();
                kv(ui, t("menu.perf.sweep_waits"), sweep_waits_text(waits, mean, most, behind), if waits > 0 { AMBER } else { DIM });
                kv(ui, t("menu.perf.recording"), super::record::status(), if super::record::recording() { AMBER } else { DIM });
            });

            dash_panel(ui, t("menu.perf.translators"), None, |ui| match s.translators {
                Some(t) => {
                    kv(ui, super::lang::t("menu.perf.translated_calls"), format!("{:.0} ({:.1} ms)", t.calls, t.ms), TEXT);
                    kv(ui, super::lang::t("menu.perf.command_lists"), format!("{:.1} · {:.2} abandoned", t.lists, t.abandoned), TEXT);
                    kv(
                        ui,
                        super::lang::t("menu.perf.submitted_late"),
                        format!("{:.1} ({:.1} ms)", t.late_lists, t.late_ms),
                        if t.late_lists >= 1.0 { AMBER } else { TEXT },
                    );
                    kv(ui, super::lang::t("menu.perf.worst_late"), format!("{:.1} ms", t.latest_ms), if t.latest_ms >= 8.0 { AMBER } else { DIM });
                    if let Some(d) = &s.translator_detail {
                        let (ms, calls, draws, locks, kind) = d.slowest;
                        kv(
                            ui,
                            super::lang::t("menu.perf.slowest_list"),
                            format!("{ms:.1} ms · {calls} calls, {draws} draws · locks {locks:.1} ms · {kind}"),
                            if ms >= 8.0 { AMBER } else { DIM },
                        );
                        kv(ui, super::lang::t("menu.perf.waiting_thread"), format!("{:.1} ms", d.waited_for_thread_ms), DIM);
                        if !d.side.is_empty() {
                            let side: Vec<String> = d.side.iter().take(3).map(|(name, ms)| format!("{name} {ms:.1}")).collect();
                            kv(ui, super::lang::t("menu.perf.side_work"), format!("{} ms", side.join(" · ")), DIM);
                        }
                        // How much per-draw work was found done already.
                        let pct = |(hits, all): (f64, f64)| if all > 0.0 { hits / all * 100.0 } else { 0.0 };
                        let [entries, vertex, index, views, args] = d.memo;
                        kv(
                            ui,
                            super::lang::t("menu.perf.memo"),
                            format!(
                                "entries {:.0}% of {:.0} · vertex {:.0}% · index {:.0}% · root views {:.0}% · root args {:.0}%",
                                pct(entries),
                                entries.1,
                                pct(vertex),
                                pct(index),
                                pct(views),
                                pct(args)
                            ),
                            DIM,
                        );
                        if d.list_changes > 0.0 {
                            kv(ui, super::lang::t("menu.perf.list_changes"), format!("{:.0} / frame", d.list_changes), DIM);
                        }
                        // Argument clamp passes and why the batch before ended.
                        let [list_, stores, copy, wait, full, skipped] = d.clamp_passes;
                        kv(
                            ui,
                            super::lang::t("menu.perf.clamp_passes"),
                            format!(
                                "{:.0} / frame · new list {list_:.0} · stores {stores:.0} · copy {copy:.0} · wait {wait:.0} · full {full:.0} · no full wait {skipped:.0}",
                                list_ + stores + copy + wait + full
                            ),
                            DIM,
                        );
                        // With MUD_THIN_PROFILE=1: where the time goes,
                        // and the stages of the indirect executions.
                        for (name, calls, ms) in d.calls.iter().take(6) {
                            kv(ui, name, format!("{calls:.0} · {ms:.1} ms"), DIM);
                        }
                        for (name, times, ms) in &d.stages {
                            kv(ui, &format!("  {name}"), format!("{times:.0} · {ms:.1} ms"), FAINT);
                        }
                    }
                }
                None => {
                    ui.label(RichText::new(t("menu.perf.no_sample")).size(11.5).color(FAINT));
                }
            });

            dash_panel(ui, t("menu.perf.hardware"), None, |ui| {
                kv(ui, t("menu.perf.cpu_load"), format!("{:.0}%", s.cpu_pct), share_color(f64::from(s.cpu_pct), 80.0, 95.0));
                if !s.cpu_name.is_empty() {
                    ui.label(RichText::new(&s.cpu_name).size(10.5).color(FAINT));
                }
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
                let painter = ui.painter_at(rect);
                let n = s.cores_pct.len().max(1);
                let w = rect.width() / n as f32;
                for (i, pct) in s.cores_pct.iter().enumerate() {
                    let x = rect.left() + i as f32 * w;
                    let column = Rect::from_min_max(pos2(x + 1.0, rect.top()), pos2(x + w - 1.0, rect.bottom()));
                    painter.rect_filled(column, 1.0, white_alpha(18));
                    let h = column.height() * (*pct / 100.0).clamp(0.0, 1.0);
                    if h >= 1.0 {
                        let fill = Rect::from_min_max(pos2(column.left(), column.bottom() - h), column.max);
                        painter.rect_filled(fill, 1.0, if *pct >= 85.0 { ORANGE } else { ROSE });
                    }
                }
                if !s.gpu_name.is_empty() {
                    ui.add_space(2.0);
                    kv(ui, "GPU", s.gpu_name.clone(), DIM);
                }
            });
        });

        ui.allocate_ui_with_layout(vec2(col_w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            dash_panel(ui, t("menu.perf.memory"), None, |ui| {
                let [local, capacity] = video_memory_lines(s.vram_local, s.vram_dedicated, s.vram_shared);
                let vram_pct = s.vram_local.map_or(0.0, |(u, b)| u as f64 * 100.0 / b.max(1) as f64);
                let warn = crate::vram::warn_percent() as f64;
                kv(ui, "VRAM", local, share_color(vram_pct, warn, 100.0));
                if let Some((_, budget)) = s.vram_local {
                    stacked_vram_bar(ui, s.vram_parts, s.vram_other.unwrap_or(0), budget);
                }
                let [rt, tex, buf, bvh] = s.vram_parts;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 2.0);
                    let legend = |ui: &mut egui::Ui, dot: Color32, name: &str, val: String| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            let (r, _) = ui.allocate_exact_size(vec2(6.0, 6.0), Sense::hover());
                            ui.painter().circle_filled(r.center(), 3.0, dot);
                            ui.label(RichText::new(format!("{name} {val}")).size(10.5).color(DIM));
                        });
                    };
                    legend(ui, ROSE_BRIGHT, "RT", format!("{:.1}G", gib(rt)));
                    legend(ui, TEAL, "Tex", format!("{:.1}G", gib(tex)));
                    legend(ui, BLUE_ACCENT, "Buf", format!("{:.1}G", gib(buf)));
                    legend(ui, VIOLET_ACCENT, "BVH", format!("{:.1}G", gib(bvh)));
                    legend(ui, white_alpha(165), t("menu.perf.other"), format!("{}G", gib_or(s.vram_other)));
                });
                let cap_line = match s.vram_reserved {
                    Some(res) if res > 0 => format!("{capacity} · reserved {:.1} GiB", gib(res)),
                    _ => capacity,
                };
                ui.label(RichText::new(cap_line).size(10.5).color(FAINT));
                if let Some((others_bytes, top)) = &s.vram_others
                    && *others_bytes >= (64 << 20)
                {
                    let detail = if top.is_empty() {
                        tf("menu.perf.other_apps", &[&format!("{:.1}", gib(*others_bytes))])
                    } else {
                        let names = top.iter().map(|(n, b)| format!("{n} {:.1}G", gib(*b))).collect::<Vec<_>>().join(", ");
                        tf("menu.perf.other_apps_named", &[&format!("{:.1}", gib(*others_bytes)), &names])
                    };
                    let col = if *others_bytes >= (1536 << 20) { AMBER } else { DIM };
                    ui.label(RichText::new(detail).size(10.5).color(col));
                }
                ui.add_space(2.0);
                hairline(ui);
                ui.add_space(2.0);
                let ram_share = s.ram_used as f64 / s.ram_total.max(1) as f64;
                kv(ui, t("menu.perf.system_ram"), format!("{:.1} / {:.1} GiB", gib(s.ram_used), gib(s.ram_total)), TEXT);
                bar(ui, ram_share, if ram_share >= 0.9 { AMBER } else { BLUE_ACCENT });
                // (2026-12-13: the game's RAM as Task Manager counts it, and
                // without the card's memory the driver charges to its
                // commit; the commit itself stays below, dim.)
                kv(ui, t("perfpage.process_ram"), format!("{:.1} GiB", gib(s.ram_working)), TEXT);
                kv(ui, t("perfpage.ram_less_card"), format!("{:.1} GiB", gib(s.ram_less_card)), TEXT);
                if let Some(tier) = &s.vram_tier {
                    kv(ui, t("perfpage.vram_tier"), tier.clone(), TEXT);
                }
                kv(ui, t("menu.perf.process_commit"), format!("{:.1} GiB", gib(s.commit)), DIM);
                kv(ui, t("menu.perf.system_commit"), format!("{:.1} / {:.1} GiB", gib(s.commit_used), gib(s.commit_total)), DIM);
            });

            dash_panel(ui, t("menu.perf.textures"), None, |ui| {
                let q = s.texture_queue;
                kv(
                    ui,
                    t("menu.perf.texture_queue"),
                    format!("{} due · {} waiting · {} partial", q[1], q[2], q[3]),
                    if q[2] > 0 || q[1] > 500 { AMBER } else { TEXT },
                );
                kv(ui, t("menu.perf.oldest_due"), format!("{} frames", q[4]), if q[4] > 60 { AMBER } else { DIM });
                kv(ui, t("menu.perf.uploaded"), format!("{} ({:.1} GiB)", s.texture_uploads.0, gib(s.texture_uploads.1)), TEXT);
                for (label, value, mark) in arrival_rows(&s.texture_arrival) {
                    kv(ui, label, value, if mark { AMBER } else { TEXT });
                }
                ui.add_space(2.0);
                hairline(ui);
                ui.add_space(2.0);
                kv(
                    ui,
                    t("menu.perf.compiling_now"),
                    s.pipelines_making.to_string(),
                    if s.pipelines_making > 0 { AMBER } else { TEAL },
                );
                let [made, loaded, early] = s.pipelines;
                kv(ui, t("menu.hud.pipelines"), format!("{loaded} cached · {made} new · {early} early"), TEXT);
                kv(ui, t("menu.perf.shader_cache"), format!("{} hits · {} misses", s.shader_cache.0, s.shader_cache.1), TEXT);
                let names = [t("menu.perf.path_library"), t("menu.perf.path_recompiled"), t("menu.perf.path_driver"), t("menu.perf.path_fresh")];
                for (name, [n, us, most]) in names.iter().zip(s.pipeline_paths) {
                    if n > 0 {
                        kv(
                            ui,
                            name,
                            format!("{n} · {:.1} ms avg · {:.0} ms max", us as f64 / n as f64 / 1e3, most as f64 / 1e3),
                            FAINT,
                        );
                    }
                }
            });

            let meta = match (&s.shader_costs, s.shader_costs_on) {
                (_, true) => t("menu.perf.costs_measuring").to_owned(),
                (Some(c), false) => tf("menu.perf.costs_last", &[&c.frames]),
                (None, false) => t("menu.perf.costs_off").to_owned(),
            };
            dash_panel(ui, t("menu.perf.costs"), Some(&meta), |ui| {
                let label = if s.shader_costs_on { t("menu.perf.stop_measuring") } else { t("menu.perf.measure") };
                if ui_chip(ui, label, s.shader_costs_on, true).clicked() {
                    crate::live::SHADER_COSTS.set(!s.shader_costs_on);
                }
                if let Some([own, most]) = s.mesh_counts {
                    kv(ui, t("menu.perf.mesh_counts"), format!("{own} own · {most} maxima"), TEAL);
                    for (why, n) in &s.mesh_counts_why {
                        let why: String = if why.chars().count() > 90 {
                            why.chars().take(89).chain(['…']).collect()
                        } else {
                            why.clone()
                        };
                        kv(ui, &format!("  maxima: {why}"), n.to_string(), DIM);
                    }
                }
                match &s.shader_costs {
                    Some(c) => {
                        for (i, (name, value)) in cost_rows(c, s.card_ms, 64).into_iter().enumerate() {
                            kv(ui, &name, value, if i < 2 { TEXT } else { DIM });
                        }
                    }
                    None => {
                        ui.label(
                            RichText::new(t("menu.perf.costs_about"))
                            .size(11.0)
                            .color(FAINT),
                        );
                    }
                }
            });
        });
    });
}

/// Renders a live [`Entry`] as a the game setting row and populates `inspector`
/// when this row is currently selected/hovered.
fn entry_row(ui: &mut egui::Ui, state: &mut MenuState, e: &Entry, inspector: &mut InspectorInfo) {
    let mut changed = false;
    let key = e.name();
    let highlighted = setting_row(ui, state, key, super::lang::entry_label(e), e.changed(), |ui, on_light| {
        let val_fg = if on_light { INK_DARK } else { TEXT };
        match e.kind {
            Kind::Bool(b) => {
                let mut on = b.get();
                if ui_toggle(ui, &mut on, on_light).changed() {
                    b.set(on);
                    changed = true;
                }
                ui.label(RichText::new(if on { t("menu.on") } else { t("menu.off") }).size(12.5).color(val_fg));
            }
            Kind::Number { value, min, max, decimals, unit } => {
                let mut v = value.get();
                let keys = take_nav();
                if keys != 0 {
                    let unit_step = 10f32.powi(-(decimals as i32));
                    let step = ((max - min) / 20.0 / unit_step).round().max(1.0) * unit_step;
                    v = (v + keys as f32 * step).clamp(min, max);
                    value.store(v);
                    changed = true;
                    tracing::info!("menu: {} = {}", value.name, value.get());
                }
                let formatted = if e.name() == "MUD_FRAME_INTERVAL_MS" && v <= 0.05 {
                    t("menu.uncapped").to_owned()
                } else if unit.is_empty() {
                    format!("{v:.decimals$}")
                } else {
                    format!("{v:.decimals$} {unit}")
                };
                ui.allocate_ui_with_layout(vec2(66.0, 20.0), Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(formatted).size(12.0).strong().color(val_fg));
                });
                let resp = ui_slider(ui, &mut v, min, max, on_light);
                if resp.changed() {
                    // The drag's value rounds to the row's step (its shown
                    // decimals; it kept every fraction of the pointer's
                    // place), and is kept (saved) once the drag ends, not in
                    // every frame of it (master plan UI-0, 2026-12-07).
                    let unit_step = 10f32.powi(-(decimals as i32));
                    v = ((v / unit_step).round() * unit_step).clamp(min, max);
                    if resp.dragged() {
                        value.store_unkept(v);
                    } else {
                        value.store(v);
                    }
                    changed = true;
                }
                if resp.drag_stopped() {
                    value.store(value.get());
                }
                if resp.drag_stopped() || (resp.changed() && !resp.dragged()) {
                    tracing::info!("menu: {} = {}", value.name, value.get());
                }
            }
        }
    });
    if changed && let Some(apply) = e.apply {
        apply();
    }
    if highlighted {
        let mut meta = vec![(t("menu.meta.variable").to_owned(), e.name().to_owned(), DIM)];
        match e.kind {
            Kind::Bool(b) => {
                meta.push((t("menu.meta.current").to_owned(), if b.get() { t("menu.on") } else { t("menu.off") }.to_owned(), TEXT));
            }
            Kind::Number { value, decimals, unit, .. } => {
                let v = value.get();
                let s = if unit.is_empty() { format!("{v:.decimals$}") } else { format!("{v:.decimals$} {unit}") };
                meta.push((t("menu.meta.current").to_owned(), s, TEXT));
                if e.name() == "MUD_FRAME_INTERVAL_MS" {
                    let fps = if v > 0.05 { format!("{:.1} fps", 1000.0 / v) } else { t("menu.uncapped").to_owned() };
                    meta.push((t("menu.meta.target_rate").to_owned(), fps, ROSE));
                }
            }
        }
        if e.changed() {
            meta.push((t("menu.meta.status").to_owned(), t("menu.meta.modified").to_owned(), ROSE));
        }
        *inspector = InspectorInfo {
            title: super::lang::entry_label(e).to_owned(),
            body: super::lang::entry_about(e).to_owned(),
            meta,
            reset_entry: Some(e.name()),
        };
    }
}

fn entry_row_by_name(ui: &mut egui::Ui, state: &mut MenuState, name: &str, inspector: &mut InspectorInfo) {
    if let Some(e) = crate::live::entries().iter().find(|e| e.name() == name) {
        entry_row(ui, state, e, inspector);
    }
}

/// Two-column the game Settings layout: scrollable flat list on the left (`55%`),
/// clean vertical separator, and right-hand contextual inspector (`45%`).
fn split_settings_view<R>(
    ui: &mut egui::Ui,
    state: &mut MenuState,
    tab: Tab,
    body_h: f32,
    left: impl FnOnce(&mut egui::Ui, &mut MenuState) -> R,
    right: impl FnOnce(&mut egui::Ui, &mut MenuState, R),
) {
    let total_w = ui.available_width();
    let left_w = (total_w * 0.55).floor();
    let gap = 24.0;
    let right_w = (total_w - left_w - gap - 1.0).max(180.0);

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let out = ui
            .allocate_ui_with_layout(vec2(left_w, body_h), Layout::top_down(Align::Min), |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(("menu list", tab as u8))
                    .auto_shrink([false, false])
                    .min_scrolled_height(body_h)
                    .max_height(body_h)
                    .show(ui, |ui| {
                        ui.set_width((left_w - 10.0).max(160.0));
                        ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
                        let res = left(ui, state);
                        ui.add_space(12.0);
                        res
                    })
                    .inner
            })
            .inner;

        // Subtle vertical divider (matches the clean scrollbar/rail separator in the game).
        ui.add_space(gap * 0.45);
        let (sep, _) = ui.allocate_exact_size(vec2(1.0, (body_h - 8.0).max(40.0)), Sense::hover());
        ui.painter().rect_filled(sep, 0.0, HAIRLINE_SOFT);
        ui.add_space(gap * 0.55);

        ui.allocate_ui_with_layout(vec2(right_w, body_h), Layout::top_down(Align::Min), |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("menu inspector", tab as u8))
                .auto_shrink([false, false])
                .min_scrolled_height(body_h)
                .max_height(body_h)
                .show(ui, |ui| {
                    ui.set_width((right_w - 6.0).max(160.0));
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    ui.add_space(6.0);
                    right(ui, state, out);
                    ui.add_space(10.0);
                });
        });
    });
}

fn lighting_tab(ui: &mut egui::Ui, state: &mut MenuState, ambient_on: bool, body_h: f32) {
    split_settings_view(
        ui,
        state,
        Tab::Lighting,
        body_h,
        |ui, state| {
            let mut inspector = InspectorInfo::default();
            if !ambient_on {
                note(
                    ui,
                    t("menu.light.inactive"),
                    AMBER,
                );
                ui.add_space(6.0);
            }
            section_heading(ui, t("menu.light.readout"));
            if let Some(e) = crate::live::entries().iter().find(|e| e.name() == "MUD_AMBIENT_READOUT") {
                entry_row(ui, state, e, &mut inspector);
            }
            if let Some(d) = crate::ambient::readout() {
                for (key, value) in readout_rows(&d) {
                    kv(ui, &key, value, DIM);
                }
            }
            for (heading, names) in LIGHTING_SECTIONS {
                section_heading(ui, t(heading));
                for name in *names {
                    entry_row_by_name(ui, state, name, &mut inspector);
                }
            }
            inspector
        },
        |ui, _state, inspector| {
            render_inspector(ui, &inspector);
            ui.add_space(18.0);
            ui.label(heading_text(t("menu.light.hotkeys"), 13.0).strong().color(ROSE));
            ui.add_space(2.0);
            hairline(ui);
            ui.add_space(4.0);
            // Shift+F6 raises it since F7 became the first-person view's on
            // both engines (master plan UI-D4, 2026-12-07).
            kv(ui, t("menu.light.adjust"), "F6 / Shift+F6", TEXT);
            kv(ui, t("menu.light.toggle_creases"), "F8", TEXT);
            kv(ui, t("menu.light.restore"), "Shift+F9", TEXT);
        },
    );
}

/// The Lighting tab's sections (their headings' catalog keys) and their
/// settings by name (after the readout); every Lighting entry is in one
/// (`overlay::ui::tests::every_lighting_setting_is_shown`).
const LIGHTING_SECTIONS: &[(&str, &[&str])] = &[
    (
        "menu.section.indirect_light",
        &[
            "MUD_AMBIENT",
            "MUD_OUR_LIGHT",
            "MUD_OUR_LIGHT_EVERY",
            "MUD_AMBIENT_FLOOR",
            "MUD_AMBIENT_FLOOR_BRIGHT",
            "MUD_AMBIENT_FLOOR_KEEP",
            "MUD_AMBIENT_INDOOR_MOST",
            "MUD_AMBIENT_SKY_MEMORY",
            "MUD_AMBIENT_CAMERA",
            "MUD_AMBIENT_LIGHTS",
            "MUD_AMBIENT_SECONDARY",
            "MUD_AMBIENT_ALPHA",
            "MUD_AMBIENT_AIR",
            "MUD_AMBIENT_SETTLE ms",
            "MUD_AMBIENT_SETTLE jump",
        ],
    ),
    (
        "menu.section.shading",
        &[
            "MUD_AMBIENT_SHADE_INDOORS",
            "MUD_AMBIENT_SHADE_OUTDOORS",
            "MUD_AMBIENT_SHADE on",
            "MUD_AMBIENT_SHADE strength",
            "MUD_AMBIENT_SHADE radius",
        ],
    ),
    (
        "menu.section.indoor_reflections",
        &[
            "MUD_REFLECT_STANDIN",
            "MUD_REFLECT_GLASS",
            "MUD_REFLECT_WATER",
            "MUD_REFLECT_RAYMISS",
            "MUD_REFLECT_STANDIN_MOST",
            "MUD_REFLECT_STANDIN_LEAST",
            "MUD_REFLECT_SKYLIT",
            "MUD_AMBIENT_LOCAL_GATE",
            "MUD_REFLECT_ROOM",
            "MUD_REFLECT_RAYMISS_ROOM",
            "MUD_REFLECT_INDOOR_SKY",
        ],
    ),
    ("menu.section.outdoor_reflections", &["MUD_REFLECT_BELOW"]),
    ("menu.section.depth_standins", &["MUD_LASER_DEPTH", "MUD_PARTICLE_DEPTH"]),
];

/// The RUNTIME tab's FRAME PACING rows, in order: every "Frame pacing"
/// setting (`every_frame_pacing_setting_is_shown`).
const PACING_ROWS: [&str; 17] = [
    "MUD_FRAME_INTERVAL_MS set",
    "MUD_FRAME_INTERVAL_MS",
    "MUD_SWEEP_BEHIND",
    "MUD_CARD_AWAKE",
    "MUD_BATCH_PAST_WAITS",
    "MUD_SYNC_IN_JOB",
    "MUD_DEPTH_READ_BOTH",
    "MUD_STRIDES_ON_CARD",
    "MUD_CLAMP_TABLES_ON_CARD",
    "MUD_SKIP_EMPTY_LISTS",
    "MUD_PRELUDE_FOLD",
    "MUD_JOIN_PARTS",
    "MUD_JOIN_LISTS",
    "MUD_JOIN_BORROW",
    "MUD_CARD_REFRESH",
    "MUD_FILL_CLOSE",
    "MUD_SWEEP_SETTLE_MS",
];

/// The Runtime tab's settings still being tried, in its EXPERIMENTAL
/// section and not in their groups' (each is a Frame pacing, Textures or
/// Overlay setting: `every_experimental_setting_is_a_runtime_setting`).
const EXPERIMENTAL: [&str; 8] = [
    "MUD_BATCH_PAST_WAITS",
    "MUD_DEPTH_READ_BOTH",
    "MUD_STRIDES_ON_CARD",
    "MUD_PRELUDE_FOLD",
    "MUD_JOIN_BORROW",
    "MUD_BAKE_MORE",
    "MUD_READ_BACK_WORK",
    "MUD_READS_WATCH",
];

/// The groups of settings the menu shows by group (the Lighting tab's by
/// name, `LIGHTING_SECTIONS`; Frame pacing's by name, [`PACING_ROWS`]).
#[cfg(test)]
const SHOWN_GROUPS: [&str; 9] =
    ["Lighting", "Frame pacing", "Textures", "Pipelines", "Overlay", "Frame generation", "Upscaling", "Display", "Controls"];

fn switches_tab(ui: &mut egui::Ui, state: &mut MenuState, body_h: f32) {
    split_settings_view(
        ui,
        state,
        Tab::Switches,
        body_h,
        |ui, state| {
            let mut inspector = InspectorInfo::default();
            let tried = |name: &str| EXPERIMENTAL.contains(&name);
            section_heading(ui, t("menu.section.frame_pacing"));
            for name in PACING_ROWS.into_iter().filter(|n| !tried(n)) {
                entry_row_by_name(ui, state, name, &mut inspector);
            }

            for (heading, group) in [
                ("menu.section.textures", "Textures"),
                ("menu.section.pipelines", "Pipelines"),
                ("menu.section.overlay", "Overlay"),
                // Larp's mouse rows (2026-12-07, plan UI-7).
                ("look.tab.controls", "Controls"),
            ] {
                section_heading(ui, t(heading));
                for e in crate::live::entries().iter().filter(|e| e.group == group && !tried(e.name())) {
                    entry_row(ui, state, e, &mut inspector);
                }
            }
            let mut on = advanced();
            if setting_row(ui, state, "menu.advanced", t("menu.advanced.label"), on, |ui, on_light| {
                if ui_toggle(ui, &mut on, on_light).changed() {
                    set_advanced(on);
                }
                ui.label(RichText::new(if on { t("menu.on") } else { t("menu.off") }).size(12.5).color(if on_light { INK_DARK } else { TEXT }));
            }) {
                inspector = InspectorInfo {
                    title: t("menu.advanced.label").to_owned(),
                    body: t("menu.advanced.about").to_owned(),
                    meta: vec![],
                    reset_entry: None,
                };
            }

            section_heading(ui, t("menu.section.experimental"));
            ui.label(RichText::new(t("menu.experimental.about")).size(11.5).color(DIM));
            ui.add_space(2.0);
            for name in EXPERIMENTAL {
                entry_row_by_name(ui, state, name, &mut inspector);
            }
            inspector
        },
        |ui, state, inspector| {
            render_inspector(ui, &inspector);

            ui.add_space(16.0);
            ui.label(heading_text(t("menu.fps_cap"), 13.0).strong().color(ROSE));
            ui.add_space(2.0);
            hairline(ui);
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                let current_ms = crate::live::FRAME_INTERVAL_MS.get();
                let capped = crate::live::FRAME_INTERVAL_SET.get();
                for (label, ms) in [("30 FPS", 33.333f32), ("40 FPS", 25.0), ("60 FPS", 16.667), (t("menu.fps_cap.uncapped"), 0.0)] {
                    let active = capped && (current_ms - ms).abs() < 0.25;
                    if ui_chip(ui, label, active, true).clicked() {
                        crate::live::FRAME_INTERVAL_SET.set(true);
                        crate::live::FRAME_INTERVAL_MS.set(ms);
                        crate::frame::interval_changed();
                    }
                }
            });

            let env = crate::live::environment();
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                ui.label(heading_text(t("menu.env"), 13.0).strong().color(ROSE));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(tf("menu.env.active", &[&env.len()])).size(11.0).color(FAINT));
                });
            });
            ui.add_space(2.0);
            hairline(ui);
            ui.add_space(4.0);
            if env.is_empty() {
                ui.label(RichText::new(t("menu.env.none")).size(11.5).color(FAINT));
            } else {
                egui::CollapsingHeader::new(RichText::new(t("menu.env.inspect")).size(12.0).color(SUBTEXT))
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut state.env_filter)
                                    .hint_text(t("menu.env.filter"))
                                    .desired_width(190.0),
                            );
                            if !state.env_filter.is_empty() && ui_chip(ui, t("menu.env.clear"), false, true).clicked() {
                                state.env_filter.clear();
                            }
                        });
                        ui.add_space(4.0);
                        let needle = state.env_filter.trim().to_ascii_lowercase();
                        for (name, value) in env {
                            if !needle.is_empty()
                                && !name.to_ascii_lowercase().contains(&needle)
                                && !value.to_ascii_lowercase().contains(&needle)
                            {
                                continue;
                            }
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(name).size(10.5).monospace().color(DIM));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(RichText::new(value).size(10.5).monospace().color(TEXT));
                                });
                            });
                        }
                    });
            }
        },
    );
}

fn diagnostics_tab(ui: &mut egui::Ui, actions: &mut Vec<Action>, state: &mut MenuState, now: f32, body_h: f32) {
    let record_enabled = std::env::var_os("MUD_RECORD").is_some_and(|v| !v.is_empty());

    let tool_row = |ui: &mut egui::Ui,
                    state: &mut MenuState,
                    inspector: &mut InspectorInfo,
                    actions: &mut Vec<Action>,
                    key: &str,
                    title: &str,
                    desc: &str,
                    btn: &str,
                    action: Action,
                    enabled: bool| {
        let mut clicked = false;
        let highlighted = setting_row(ui, state, key, title, false, |ui, on_light| {
            let fg = if !enabled {
                DIM
            } else if on_light {
                INK_DARK
            } else {
                TEXT
            };
            let fill = if !enabled {
                white_alpha(12)
            } else if on_light {
                rgba(24, 16, 32, 28)
            } else {
                white_alpha(26)
            };
            let stroke = if enabled {
                Stroke::new(1.0f32, if on_light { rgba(24, 16, 32, 95) } else { white_alpha(70) })
            } else {
                Stroke::new(1.0f32, white_alpha(34))
            };
            if ui
                .add_enabled(
                    enabled,
                    egui::Button::new(RichText::new(btn).size(11.0).strong().color(fg))
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(2.0)
                        .min_size(vec2(78.0, 22.0)),
                )
                .clicked()
                || (enabled && take_nav() > 0)
            {
                clicked = true;
            }
        });
        if clicked {
            actions.push(action);
            state.note = Some((tf("menu.tool.written", &[&title]), now));
        }
        if highlighted {
            let mut meta = vec![(
                t("menu.meta.status").to_owned(),
                if enabled { t("menu.meta.ready") } else { t("menu.meta.requires_record") }.to_owned(),
                if enabled { TEAL } else { AMBER },
            )];
            if key == "tool.record" {
                meta.push((t("menu.meta.variable").to_owned(), "MUD_RECORD=<folder>".to_owned(), DIM));
            }
            *inspector = InspectorInfo {
                title: title.to_owned(),
                body: desc.to_owned(),
                meta,
                reset_entry: None,
            };
        }
    };

    split_settings_view(
        ui,
        state,
        Tab::Diagnostics,
        body_h,
        |ui, state| {
            let mut inspector = InspectorInfo::default();
            section_heading(ui, t("menu.section.telemetry"));
            tool_row(
                ui,
                state,
                &mut inspector,
                actions,
                "tool.counters",
                t("menu.tool.counters.label"),
                t("menu.tool.counters.about"),
                t("menu.tool.counters.button"),
                Action::DumpCounters,
                true,
            );
            tool_row(
                ui,
                state,
                &mut inspector,
                actions,
                "tool.vram",
                t("menu.tool.vram.label"),
                t("menu.tool.vram.about"),
                t("menu.tool.vram.button"),
                Action::LogVideoMemory,
                true,
            );
            section_heading(ui, t("menu.section.recording"));
            tool_row(
                ui,
                state,
                &mut inspector,
                actions,
                "tool.recording",
                t("menu.tool.recording.label"),
                t("menu.tool.recording.about"),
                if super::record::recording() { t("menu.tool.recording.stop") } else { t("menu.tool.recording.start") },
                Action::Recording,
                true,
            );
            if let Some(i) = actions.iter().position(|a| *a == Action::Recording) {
                actions.remove(i);
                super::record::toggle();
                state.note = Some((super::record::status(), now));
            }
            section_heading(ui, t("menu.section.caches"));
            tool_row(
                ui,
                state,
                &mut inspector,
                actions,
                "tool.pipelines",
                t("menu.tool.pipelines.label"),
                t("menu.tool.pipelines.about"),
                t("menu.tool.pipelines.button"),
                Action::SavePipelines,
                true,
            );
            if cfg!(feature = "diagnostics") {
                tool_row(
                    ui,
                    state,
                    &mut inspector,
                    actions,
                    "tool.record",
                    t("menu.tool.record.label"),
                    t("menu.tool.record.about"),
                    t("menu.tool.record.button"),
                    Action::Record,
                    record_enabled,
                );
            }
            inspector
        },
        |ui, state, inspector| {
            render_inspector(ui, &inspector);
            if let Some((text, at)) = &state.note
                && now - at < 4.5
            {
                ui.add_space(14.0);
                note(ui, text, TEAL);
            }
        },
    );
}

/// What the menu calls a quality level of the title's, and what its values
/// mean where that is known. (Crate-wide since 2026-12-11: the F1 sidebar's
/// Graphics groups show the title's levels by these words too, the user's
/// request to bring larp's F1 to this engine.)
pub(crate) fn knob_label(name: &str) -> &'static str {
    super::lang::knob_keys(name).map_or_else(|| field_text(name, "label"), |(label, _)| t(label))
}

pub(crate) fn knob_description(name: &str) -> &'static str {
    match super::lang::knob_keys(name) {
        Some((_, about)) => t(about.unwrap_or("menu.knob.default_about")),
        None => match field_text(name, "about") {
            "" => t("menu.knob.default_about"),
            about => about,
        },
    }
}

/// A field's `label` or `about` with no `menu.knob` text: larp's words for
/// it in the shared catalog (`setting.<key>.<part>`), or the field table's
/// English (the fields larp brought, 2026-12-07, plan UI-6); "" for none.
fn field_text(name: &str, part: &str) -> &'static str {
    let Some(f) = mudskipper_menu::fields::by_name(name) else { return "" };
    mudskipper_core::i18n::lookup(&format!("setting.{}.{part}", f.key)).unwrap_or(if part == "label" { f.label } else { f.about })
}

/// The text of value `v` of a field that is not a level (a float, an on/off,
/// a size): its choice's text or its number (2026-12-07, plan UI-6).
fn field_value(name: &str, v: u32) -> Option<String> {
    mudskipper_menu::fields::by_name(name).filter(|f| !f.is_level()).map(|f| f.text(v))
}

/// The text of value `v` of a level.
pub(crate) fn knob_value(name: &str, v: u32) -> String {
    match (name, v) {
        ("directionalShadowQuality", 0) => tf("menu.knob.cascades", &[&1536]),
        ("directionalShadowQuality", 1) => tf("menu.knob.cascades", &[&1280]),
        ("directionalShadowQuality", 2) => tf("menu.knob.cascades", &[&2048]),
        ("directionalShadowQuality", 3) => tf("menu.knob.cascades", &[&4096]),
        ("localShadowQuality", 0) => tf("menu.knob.tiles", &[&384]),
        ("localShadowQuality", 1 | 2) => tf("menu.knob.tiles_n", &[&512, &v]),
        ("localShadowQuality", 3) => tf("menu.knob.tiles", &[&1024]),
        _ => field_value(name, v).unwrap_or_else(|| tf("menu.knob.level", &[&v])),
    }
}

/// Short display label inside the compact inline stepper.
fn knob_short_value(name: &str, v: u32) -> String {
    match (name, v) {
        ("directionalShadowQuality", 0) => "1536 px".to_owned(),
        ("directionalShadowQuality", 1) => "1280 px".to_owned(),
        ("directionalShadowQuality", 2) => "2048 px".to_owned(),
        ("directionalShadowQuality", 3) => "4096 px".to_owned(),
        ("localShadowQuality", 0) => "384 px".to_owned(),
        ("localShadowQuality", 1 | 2) => format!("512 px ({v})"),
        ("localShadowQuality", 3) => "1024 px".to_owned(),
        _ => field_value(name, v).unwrap_or_else(|| tf("menu.knob.level", &[&v])),
    }
}

/// The values offered for a level: up to 3 (the values seen and decoded
/// stay within it), or up to what it holds or held. Another field's: its
/// table's choices, and what it holds or held if not one of them
/// (2026-12-07, plan UI-6). Crate-wide since 2026-12-11 for the F1
/// sidebar's level rows.
pub(crate) fn knob_choices(k: &TitleKnob) -> Vec<u32> {
    if !k.field.is_level() {
        let mut v = k.field.choice_bits();
        for x in [k.value, k.start] {
            if !v.contains(&x) {
                v.push(x);
            }
        }
        return v;
    }
    (0..=k.max.min(3).max(k.value).max(k.start)).collect()
}

fn title_tab(ui: &mut egui::Ui, state: &mut MenuState, body_h: f32) {
    let settings = super::feed::title_settings();
    let active_upscaler = super::upscaler().unwrap_or_else(|| t("menu.game.native").to_owned());
    let (fg_line, fg_live) = crate::framegen::status_line();

    let (profile, version) = state
        .fsr_next
        .get_or_insert_with(|| fsr_next(super::saved("fsr_profile").as_deref(), super::saved("fsr_version").as_deref()))
        .clone();
    let mut picked = (profile.clone(), version.clone());

    split_settings_view(
        ui,
        state,
        Tab::Title,
        body_h,
        |ui, state| {
            let mut inspector = InspectorInfo::default();
            section_heading(ui, t("menu.section.upscaling"));
            for e in crate::live::entries().iter().filter(|e| e.group == "Upscaling" || e.group == "Frame generation") {
                entry_row(ui, state, e, &mut inspector);
            }

            // PC FSR Profile inline stepper.
            let prof_idx = FSR_PROFILES.iter().position(|(k, _)| *k == picked.0).unwrap_or(0);
            let prof_highlighted = setting_row(ui, state, "fsr.profile", t("menu.fsr.label"), picked.0 != "off", |ui, on_light| {
                let idx_lbl = format!("{} / {}", prof_idx + 1, FSR_PROFILES.len());
                let delta = ui_stepper(ui, t(FSR_PROFILES[prof_idx].1), Some(&idx_lbl), on_light, false, true);
                if delta != 0 {
                    let next = (prof_idx as i32 + delta).rem_euclid(FSR_PROFILES.len() as i32) as usize;
                    picked.0 = FSR_PROFILES[next].0.to_owned();
                }
            });
            if prof_highlighted {
                let mut meta = vec![
                    (t("menu.meta.active_now").to_owned(), active_upscaler.clone(), TEXT),
                    (t("menu.meta.next_launch").to_owned(), t(FSR_PROFILES[prof_idx].1).to_owned(), ROSE),
                    (t("menu.meta.variables").to_owned(), "MUD_FSR_4K, MUD_FSR_VERSION".to_owned(), DIM),
                ];
                if let Some(live) = crate::upscale_live::status() {
                    meta.push((t("menu.meta.while_running").to_owned(), live.to_owned(), TEXT));
                }
                inspector = InspectorInfo {
                    title: t("menu.fsr.title").to_owned(),
                    body: t("menu.fsr.about").to_owned(),
                    meta,
                    reset_entry: None,
                };
            }

            // PC FSR Version inline stepper.
            let ver_idx = FSR_VERSIONS.iter().position(|(k, _)| *k == picked.1).unwrap_or(0);
            let ver_highlighted = setting_row(ui, state, "fsr.version", t("menu.fsr_version.label"), false, |ui, on_light| {
                let idx_lbl = format!("{} / {}", ver_idx + 1, FSR_VERSIONS.len());
                let delta = ui_stepper(ui, t(FSR_VERSIONS[ver_idx].1), Some(&idx_lbl), on_light, false, true);
                if delta != 0 {
                    let next = (ver_idx as i32 + delta).rem_euclid(FSR_VERSIONS.len() as i32) as usize;
                    picked.1 = FSR_VERSIONS[next].0.to_owned();
                }
            });
            if ver_highlighted {
                inspector = InspectorInfo {
                    title: t("menu.fsr_version.title").to_owned(),
                    body: t("menu.fsr_version.about").to_owned(),
                    meta: vec![
                        (t("menu.meta.selected").to_owned(), t(FSR_VERSIONS[ver_idx].1).to_owned(), TEXT),
                        (t("menu.meta.variable").to_owned(), "MUD_FSR_VERSION".to_owned(), DIM),
                    ],
                    reset_entry: None,
                };
            }

            section_heading(ui, t("menu.section.display"));
            for e in crate::live::entries().iter().filter(|e| e.group == "Display") {
                entry_row(ui, state, e, &mut inspector);
            }
            lang_row::language_row(ui, state, &mut inspector);

            section_heading(ui, t("menu.section.graphics_quality"));
            let Some(settings) = settings.as_ref() else {
                ui.add_space(6.0);
                ui.label(RichText::new(t("menu.game.waiting")).size(12.0).color(FAINT));
                return inspector;
            };
            let editable = settings.edit.is_ok();
            if let Err(why) = &settings.edit {
                note(ui, why, AMBER);
                ui.add_space(4.0);
            }
            for k in &settings.knobs {
                let chosen = state.title_edits.iter().find(|(n, _)| *n == k.name).map_or(k.value, |e| e.1);
                let edited = chosen != k.value;
                let nice = knob_label(k.name);
                let display = if nice.is_empty() { k.name } else { nice };
                let choices: Vec<u32> = knob_choices(k);
                let pos = choices.iter().position(|&v| v == chosen).unwrap_or(0);
                let idx_text = format!("{} / {}", pos + 1, choices.len());
                let short = knob_short_value(k.name, chosen);
                let mut next_pick = chosen;

                let highlighted = setting_row(ui, state, k.name, display, edited || k.value != k.start, |ui, on_light| {
                    let delta = ui_stepper(ui, &short, Some(&idx_text), on_light, edited, editable);
                    if delta != 0 && !choices.is_empty() {
                        let next_idx = (pos as i32 + delta).rem_euclid(choices.len() as i32) as usize;
                        next_pick = choices[next_idx];
                    }
                });
                if next_pick != chosen {
                    state.title_edits.retain(|(n, _)| *n != k.name);
                    if next_pick != k.value {
                        state.title_edits.push((k.name, next_pick));
                    }
                }
                if highlighted {
                    let mut meta = vec![
                        (t("menu.meta.live_value").to_owned(), knob_value(k.name, k.value), TEXT),
                        (t("menu.meta.at_launch").to_owned(), knob_value(k.name, k.start), DIM),
                        (t("menu.meta.engine_key").to_owned(), k.name.to_owned(), FAINT),
                    ];
                    if edited {
                        meta.insert(0, (t("menu.meta.pending").to_owned(), knob_value(k.name, chosen), ROSE_BRIGHT));
                    }
                    inspector = InspectorInfo {
                        title: display.to_owned(),
                        body: knob_description(k.name).to_owned(),
                        meta,
                        reset_entry: None,
                    };
                }
            }
            inspector
        },
        |ui, _state, inspector| {
            render_inspector(ui, &inspector);

            ui.add_space(16.0);
            ui.label(RichText::new(t("menu.session")).size(12.0).strong().color(ROSE));
            ui.add_space(2.0);
            hairline(ui);
            ui.add_space(4.0);
            kv(ui, t("menu.session.upscaler"), active_upscaler.clone(), TEXT);
            kv(
                ui,
                t("menu.perf.frame_generation"),
                if fg_live { t("menu.session.available") } else { t("menu.session.inactive") },
                if fg_live { TEAL } else { DIM },
            );
            if !fg_live {
                ui.label(RichText::new(&fg_line).size(11.0).color(FAINT));
            }
            if let Some(s) = settings.as_ref() {
                kv(ui, t("menu.session.knobs"), tf("menu.session.knobs_value", &[&s.knobs.len(), &format!("{:.0}", s.at.elapsed().as_secs_f32())]), DIM);
                if let Some((outcome, what, at)) = &s.done {
                    use super::feed::Outcome;
                    let age = at.elapsed().as_secs_f32();
                    match outcome {
                        Outcome::Waiting => {
                            ui.add_space(4.0);
                            note(ui, &format!("{what} ({age:.0} s)"), AMBER);
                        }
                        Outcome::Refused => {
                            ui.add_space(4.0);
                            note(ui, what, BAD);
                        }
                        Outcome::Applied if age < 20.0 => {
                            ui.add_space(4.0);
                            note(ui, what, TEAL);
                        }
                        Outcome::Applied => {}
                    }
                }
            }

            for (name, age, rows) in super::feed::sections() {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(name.to_ascii_uppercase()).size(11.5).strong().color(ROSE));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(tf("menu.ago", &[&format!("{age:.0}")])).size(10.5).color(FAINT));
                    });
                });
                hairline(ui);
                for (k, v) in &rows {
                    kv(ui, k, v.clone(), TEXT);
                }
            }
        },
    );

    if picked != (profile.clone(), version.clone()) {
        super::save("fsr_profile", &picked.0);
        super::save("fsr_version", &picked.1);
        if picked.1 != version {
            super::choose_fsr_version(&picked.1);
        }
        // In a run started with a profile and MUD_LIVE_UPSCALER=1, another
        // profile (not off) is also taken at the game's next frame reset.
        if picked.0 != profile && crate::upscale_live::ask_profile(&picked.0) {
            tracing::info!("menu: FSR profile {} asked while the game runs (MUD_LIVE_UPSCALER)", picked.0);
        }
        tracing::info!("menu: FSR for the next start = {} (version {})", picked.0, picked.1);
        state.fsr_next = Some(picked);
    }
}

/// What each cheat does, shown in the right-hand inspector.
fn cheat_description(cheat: super::feed::Cheat) -> &'static str {
    super::lang::cheat_about(cheat)
}

/// The hours the time-of-day buttons offer.
const CHEAT_HOURS: [(u8, &str); 4] = [(6, "06:00"), (12, "12:00"), (19, "19:00"), (0, "00:00")];

fn cheats_tab(ui: &mut egui::Ui, state: &mut MenuState, body_h: f32) {
    use super::feed::{Cheat, Outcome};
    let cheats = super::feed::cheats();
    let Some(each) = cheats.each.as_ref() else {
        note(
            ui,
            t("menu.cheats.verifying"),
            AMBER,
        );
        return;
    };

    let allowed_of = |c: Cheat| each.iter().find(|e| e.0 == c).map_or(Err(t("menu.cheats.not_checked").to_owned()), |e| e.1.clone());

    let cheat_row = |ui: &mut egui::Ui,
                     state: &mut MenuState,
                     inspector: &mut InspectorInfo,
                     focused_cheat: &mut Option<Cheat>,
                     key: &str,
                     c: Cheat,
                     btn: &str| {
        let allowed = allowed_of(c);
        let highlighted = setting_row(ui, state, key, super::lang::cheat_label(c), false, |ui, on_light| {
            let enabled = allowed.is_ok();
            let fg = if !enabled { FAINT } else if on_light { INK_DARK } else { TEXT };
            let fill = if !enabled { Color32::TRANSPARENT } else if on_light { rgba(24, 16, 32, 28) } else { white_alpha(26) };
            let stroke = Stroke::new(1.0f32, if on_light { rgba(24, 16, 32, 95) } else { white_alpha(64) });
            if ui
                .add_enabled(
                    enabled,
                    egui::Button::new(RichText::new(btn).size(11.0).strong().color(fg))
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(2.0)
                        .min_size(vec2(72.0, 22.0)),
                )
                .clicked()
                || (enabled && take_nav() > 0)
            {
                super::feed::request_cheat(c);
            }
        });
        if highlighted {
            *focused_cheat = Some(c);
            *inspector = InspectorInfo {
                title: super::lang::cheat_label(c).to_owned(),
                body: cheat_description(c).to_owned(),
                meta: vec![(
                    t("menu.meta.status").to_owned(),
                    if allowed.is_ok() { t("menu.meta.verified").to_owned() } else { t("menu.meta.unavailable").to_owned() },
                    if allowed.is_ok() { TEAL } else { BAD },
                )],
                reset_entry: None,
            };
        }
    };

    split_settings_view(
        ui,
        state,
        Tab::Cheats,
        body_h,
        |ui, state| {
            let mut inspector = InspectorInfo::default();
            let mut focused_cheat: Option<Cheat> = None;
            section_heading(ui, t("menu.section.player"));
            let god_allowed = allowed_of(Cheat::GodMode(false));
            let mut god = super::feed::god_mode();
            let god_hl = setting_row(ui, state, "cheat.god", super::lang::cheat_label(Cheat::GodMode(false)), god, |ui, on_light| {
                let fg = if on_light { INK_DARK } else { TEXT };
                ui.add_enabled_ui(god_allowed.is_ok(), |ui| {
                    if ui_toggle(ui, &mut god, on_light).changed() {
                        super::feed::request_cheat(Cheat::GodMode(god));
                    }
                    ui.label(RichText::new(if god { t("menu.on") } else { t("menu.off") }).size(12.5).color(fg));
                });
            });
            if god_hl {
                focused_cheat = Some(Cheat::GodMode(false));
                inspector = InspectorInfo {
                    title: super::lang::cheat_label(Cheat::GodMode(false)).to_owned(),
                    body: cheat_description(Cheat::GodMode(false)).to_owned(),
                    meta: vec![(
                        t("menu.meta.status").to_owned(),
                        if god_allowed.is_ok() { t("menu.meta.verified") } else { t("menu.meta.unavailable") }.to_owned(),
                        if god_allowed.is_ok() { TEAL } else { BAD },
                    )],
                    reset_entry: None,
                };
            }
            cheat_row(ui, state, &mut inspector, &mut focused_cheat, "cheat.heal", Cheat::Heal, t("menu.cheats.heal"));
            cheat_row(ui, state, &mut inspector, &mut focused_cheat, "cheat.cash", Cheat::AddCash, "+$100K");

            section_heading(ui, t("menu.section.wanted"));
            cheat_row(ui, state, &mut inspector, &mut focused_cheat, "cheat.clear_wanted", Cheat::ClearWanted, t("menu.cheats.clear"));
            cheat_row(ui, state, &mut inspector, &mut focused_cheat, "cheat.wanted_up", Cheat::WantedUp, t("menu.cheats.star_up"));
            cheat_row(ui, state, &mut inspector, &mut focused_cheat, "cheat.wanted_down", Cheat::WantedDown, t("menu.cheats.star_down"));

            section_heading(ui, t("menu.section.world"));
            cheat_row(ui, state, &mut inspector, &mut focused_cheat, "cheat.repair", Cheat::RepairVehicle, t("menu.cheats.repair"));
            cheat_row(ui, state, &mut inspector, &mut focused_cheat, "cheat.weather", Cheat::NextWeather, t("menu.cheats.next"));

            let time_allowed = allowed_of(Cheat::SetHour(0));
            let time_hl = setting_row(ui, state, "cheat.time", t("cheat.set_hour.label"), false, |ui, _| {
                for (hour, text) in CHEAT_HOURS.into_iter().rev() {
                    if ui_chip(ui, text, false, time_allowed.is_ok()).clicked() {
                        super::feed::request_cheat(Cheat::SetHour(hour));
                    }
                }
            });
            if time_hl {
                focused_cheat = Some(Cheat::SetHour(0));
                inspector = InspectorInfo {
                    title: t("menu.cheats.time_title").to_owned(),
                    body: cheat_description(Cheat::SetHour(0)).to_owned(),
                    meta: vec![],
                    reset_entry: None,
                };
            }

            section_heading(ui, t("menu.section.spawn"));
            let spawn_allowed = allowed_of(Cheat::SpawnVehicle(0));
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for (i, (_, text)) in super::feed::CHEAT_VEHICLES.iter().enumerate() {
                    let resp = ui_chip(ui, text, false, spawn_allowed.is_ok());
                    if resp.hovered() {
                        state.selected_key = "cheat.spawn".to_owned();
                    }
                    if resp.clicked() {
                        super::feed::request_cheat(Cheat::SpawnVehicle(i as u8));
                    }
                }
            });
            if state.selected_key == "cheat.spawn" {
                focused_cheat = Some(Cheat::SpawnVehicle(0));
                inspector = InspectorInfo {
                    title: t("menu.cheats.spawn_title").to_owned(),
                    body: cheat_description(Cheat::SpawnVehicle(0)).to_owned(),
                    meta: vec![],
                    reset_entry: None,
                };
            }
            (inspector, focused_cheat)
        },
        |ui, _state, (inspector, focused_cheat)| {
            render_inspector(ui, &inspector);
            if let Some(c) = focused_cheat {
                if let Err(why) = allowed_of(c) {
                    ui.add_space(10.0);
                    note(ui, &why, BAD);
                }
                if let Some((_, outcome, what, at)) = cheats.done.iter().find(|d| d.0.kind() == c) {
                    let age = at.elapsed().as_secs_f32();
                    match outcome {
                        Outcome::Waiting => {
                            ui.add_space(10.0);
                            note(ui, &format!("{what} ({age:.0} s)"), AMBER);
                        }
                        Outcome::Refused if age < 60.0 => {
                            ui.add_space(10.0);
                            note(ui, what, BAD);
                        }
                        Outcome::Applied if age < 60.0 => {
                            ui.add_space(10.0);
                            note(ui, what, TEAL);
                        }
                        _ => {}
                    }
                }
            }
            ui.add_space(16.0);
            ui.label(RichText::new(t("menu.cheats.story")).size(11.0).color(FAINT));
        },
    );
}

/// Top header: `MUDSKIPPER` title (with rose-pink `MUD`), live telemetry chip,
/// and the iconic the game horizontal uppercase tab strip with crisp white active tab.
fn top_header(ui: &mut egui::Ui, stats: &Stats, state: &mut MenuState, width: f32) {
    let shown: Vec<_> = shown_tabs().collect();
    if !shown.iter().any(|(t, _)| *t == state.tab) {
        state.tab = Tab::Stats;
    }

    // Q / E keyboard tab cycling when no text field is focused.
    if !wants_keyboard() {
        let prev = ui.input(|i| i.key_pressed(Key::Q));
        let next = ui.input(|i| i.key_pressed(Key::E));
        if (prev || next) && let Some(pos) = shown.iter().position(|(t, _)| *t == state.tab) {
            let delta = if next { 1i32 } else { -1 };
            let idx = (pos as i32 + delta).rem_euclid(shown.len() as i32) as usize;
            state.tab = shown[idx].0;
        }
    }

    egui::Frame::new()
        .fill(Color32::TRANSPARENT)
        .inner_margin(Margin { left: 22, right: 22, top: 16, bottom: 10 })
        .show(ui, |ui| {
            ui.set_width((width - 44.0).max(200.0));
            ui.spacing_mut().item_spacing.y = 10.0;

            // Row 1: Title + live FPS/VRAM status readout.
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.label(heading_text("MUD", 22.0).strong().color(ROSE_BRIGHT));
                ui.label(heading_text("SKIPPER", 22.0).strong().color(Color32::WHITE));
                ui.add_space(10.0);
                // Which engine runs (the NVIDIA engine's menu says "NVIDIA engine").
                egui::Frame::new()
                    .stroke(Stroke::new(1.0f32, white_alpha(70)))
                    .corner_radius(2.0)
                    .inner_margin(Margin::symmetric(6, 1))
                    .show(ui, |ui| {
                        ui.label(RichText::new(t("menu.engine")).size(11.0).color(SUBTEXT));
                    });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    if let Some((used, budget)) = stats.vram_local {
                        let pct = used as f64 * 100.0 / budget.max(1) as f64;
                        let warn = crate::vram::warn_percent() as f64;
                        ui.label(
                            RichText::new(format!("VRAM {:.1} / {:.1}G", gib(used), gib(budget)))
                                .size(11.5)
                                .strong()
                                .color(share_color(pct, warn, 100.0)),
                        );
                    }
                    let (fps, _) = shown_rate(stats);
                    ui.label(RichText::new(format!("{:.1} ms", stats.frame_ms)).size(11.5).color(SUBTEXT));
                    ui.label(RichText::new(format!("{fps:.0} FPS")).size(12.5).strong().color(fps_color(fps)));
                });
            });

            // Row 2: Horizontal the game uppercase tab strip with [Q] ... [E] caps.
            let pending_edits = state.title_edits.len();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;

                // [Q] previous tab button.
                let q_resp = egui::Frame::new()
                    .fill(Color32::WHITE)
                    .corner_radius(3.0)
                    .inner_margin(Margin::symmetric(6, 2))
                    .show(ui, |ui| {
                        ui.label(RichText::new("Q").size(10.5).strong().color(INK_DARK));
                    })
                    .response
                    .interact(Sense::click());
                if q_resp.clicked()
                    && let Some(pos) = shown.iter().position(|(t, _)| *t == state.tab)
                {
                    let idx = (pos as i32 - 1).rem_euclid(shown.len() as i32) as usize;
                    state.tab = shown[idx].0;
                }

                // Continuous translucent strip with crisp vertical dividers & solid white active tab.
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for (i, (tab, name)) in shown.iter().enumerate() {
                        let selected = state.tab == *tab;
                        let label = if *tab == Tab::Title && pending_edits > 0 {
                            format!("{name} ({pending_edits})")
                        } else {
                            (*name).to_owned()
                        };
                        let font = heading_font(13.0);
                        let text_w = ui.painter().layout_no_wrap(label.clone(), font.clone(), TEXT).size().x + 28.0;
                        let (rect, resp) = ui.allocate_exact_size(vec2(text_w.max(76.0), 25.0), Sense::click());
                        if resp.clicked() {
                            state.tab = *tab;
                        }
                        let p = ui.painter();
                        if selected {
                            p.rect_filled(rect, 2.0, Color32::WHITE);
                        } else {
                            let fill = if resp.hovered() { white_alpha(44) } else { white_alpha(20) };
                            p.rect_filled(rect, 0.0, fill);
                            if i > 0 && shown[i - 1].0 != state.tab {
                                p.line_segment([pos2(rect.left(), rect.top() + 4.0), pos2(rect.left(), rect.bottom() - 4.0)], Stroke::new(1.0f32, white_alpha(55)));
                            }
                        }
                        p.text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            label,
                            font,
                            if selected { INK_DARK } else { TEXT },
                        );
                    }
                });

                // [E] next tab button.
                let e_resp = egui::Frame::new()
                    .fill(Color32::WHITE)
                    .corner_radius(3.0)
                    .inner_margin(Margin::symmetric(6, 2))
                    .show(ui, |ui| {
                        ui.label(RichText::new("E").size(10.5).strong().color(INK_DARK));
                    })
                    .response
                    .interact(Sense::click());
                if e_resp.clicked()
                    && let Some(pos) = shown.iter().position(|(t, _)| *t == state.tab)
                {
                    let idx = (pos + 1) % shown.len();
                    state.tab = shown[idx].0;
                }
            });
        });
}

/// Sticky bottom action & keycap legend bar (matching the game's bottom-right bar).
fn bottom_bar(ui: &mut egui::Ui, state: &mut MenuState, width: f32, open: &mut bool) {
    hairline(ui);
    egui::Frame::new()
        .fill(FOOTER_BG)
        .corner_radius(CornerRadius { nw: 0, ne: 0, sw: 4, se: 4 })
        .inner_margin(Margin::symmetric(22, 9))
        .show(ui, |ui| {
            ui.set_width((width - 44.0).max(200.0));
            ui.horizontal(|ui| {
                // Left side: contextual status.
                match state.tab {
                    Tab::Title => {
                        let pending = state.title_edits.len();
                        if pending > 0 {
                            ui.label(
                                RichText::new(tf(if pending == 1 { "menu.foot.pending_one" } else { "menu.foot.pending_many" }, &[&pending]))
                                    .size(11.0)
                                    .strong()
                                    .color(ROSE_BRIGHT),
                            );
                        } else if advanced()
                            && let Some(s) = super::feed::title_settings()
                        {
                            let status = match s.update {
                                (0, _) | (_, None) => t("menu.foot.sync_idle").to_owned(),
                                (n, Some(ago)) if ago < 2.0 => tf("menu.foot.sync_active", &[&n]),
                                (n, Some(ago)) => tf("menu.foot.sync_last", &[&format!("{ago:.0}"), &n]),
                            };
                            ui.label(RichText::new(status).size(10.5).color(DIM));
                        }
                    }
                    Tab::Lighting => {
                        // (Less F6 and F8 where they free the mouse and centre
                        // the car camera, 2026-12-11, `crate::playkeys`.)
                        ui.label(RichText::new(t(crate::playkeys::lighting_keys_text())).size(10.5).color(DIM));
                    }
                    _ => {
                        ui.label(RichText::new(t("menu.foot.keys")).size(10.5).color(FAINT));
                    }
                }

                // Right side: crisp the game uppercase action legend.
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;

                    if legend_action(ui, t("menu.foot.back"), Some("ESC"), false, true).clicked() {
                        *open = false;
                    }

                    let hud_on = super::hud_shown();
                    if legend_action(ui, if hud_on { t("menu.foot.hud_on") } else { t("menu.foot.hud_off") }, Some("F3 / F9"), false, true).clicked() {
                        super::toggle_hud();
                    }

                    let specs_on = super::specs_shown();
                    if legend_action(ui, if specs_on { t("menu.foot.specs_on") } else { t("menu.foot.specs_off") }, Some("F5"), false, true).clicked() {
                        super::toggle_specs();
                    }

                    if state.tab == Tab::Lighting
                        && legend_action(ui, t("menu.foot.reset_lighting"), Some("SHIFT+F9"), false, true).clicked()
                    {
                        crate::ambient::reset();
                        tracing::info!("menu: lighting back to what the run started with");
                    }

                    if state.tab == Tab::Title {
                        let settings = super::feed::title_settings();
                        let editable = settings.as_ref().is_some_and(|s| s.edit.is_ok());
                        let waiting = settings.as_ref().is_some_and(|s| matches!(s.done, Some((super::feed::Outcome::Waiting, _, _))));
                        let changed_from_launch: Vec<(&'static str, u32)> = settings
                            .as_ref()
                            .map(|s| s.knobs.iter().filter(|k| k.value != k.start).map(|k| (k.name, k.start)).collect())
                            .unwrap_or_default();
                        let pending = state.title_edits.len();

                        let apply_lbl = if pending > 0 { tf("menu.foot.apply_n", &[&pending]) } else { t("menu.foot.apply").to_owned() };
                        if legend_action(ui, &apply_lbl, None, editable && pending > 0, editable && pending > 0).clicked() {
                            super::feed::request_title_settings(std::mem::take(&mut state.title_edits));
                        }
                        if pending > 0 && legend_action(ui, t("menu.foot.revert"), None, false, true).clicked() {
                            state.title_edits.clear();
                        }
                        if editable
                            && waiting
                            && !super::feed::title_settings_forced()
                            && legend_action(ui, t("menu.foot.force_apply"), None, false, true).clicked()
                        {
                            super::feed::force_title_settings();
                        }
                        if editable
                            && !changed_from_launch.is_empty()
                            && legend_action(ui, t("menu.foot.restore_all"), None, false, true).clicked()
                        {
                            super::feed::request_title_settings(changed_from_launch);
                        }
                    }
                });
            });
        });
}

/// The menu's width in points, as it was (`MUD_MENU_LARGE=0`).
pub(crate) const MENU_WIDTH: f32 = 980.0;
const MENU_HEIGHT: f32 = 648.0;
/// The most the menu takes when large (`MUD_MENU_LARGE`, on), in
/// points: most of a screen of 1920x1080 points (any 16:9 picture at the
/// overlay's size 1), so that more of the numbers fit with less scrolling.
const MENU_LARGE: [f32; 2] = [1560.0, 1000.0];

/// Whether the menu takes most of the screen ([`MENU_LARGE`]).
fn menu_large() -> bool {
    crate::toggled!("MUD_MENU_LARGE")
}

/// The menu's width and height on a screen of `screen` points: the most
/// it takes ([`MENU_LARGE`], or as it was), within margins of 24 points.
fn menu_size(screen: egui::Vec2, large: bool) -> [f32; 2] {
    let margin = 24.0;
    let most = if large { MENU_LARGE } else { [MENU_WIDTH, MENU_HEIGHT] };
    [most[0].min((screen.x - 2.0 * margin).max(600.0)), most[1].min((screen.y - 2.0 * margin).max(380.0))]
}

/// The menu; what it asks the presenter to do goes to `actions`. False once
/// closed by its button.
pub(crate) fn menu(ctx: &egui::Context, stats: &Stats, state: &mut MenuState, ambient_on: bool, actions: &mut Vec<Action>) -> bool {
    // The F11 mod menu's panel in the menu's place while it shows (2026-12-11,
    // the port of larp's mod menu at the user's request).
    if super::mod_menu_shown() {
        return super::modmenu::frame(ctx);
    }
    // The shared menu (larp's look, one row table for both engines): the
    // default since 2026-12-07 (later), the user's word that both engines
    // have one menu; this egui menu only with MUD_MENU=old (plan UI-5).
    if super::shared_menu::asked() {
        return super::shared_menu::menu(ctx, stats, actions);
    }
    let mut open = true;
    follow_language(ctx);
    let screen = ctx.content_rect();
    let [width, height] = menu_size(screen.size(), menu_large());

    // Subtle dusk-violet scrim BEHIND the menu window (Order::Background) so
    // the menu's pure white active tab and rose-pink controls stay full-bright.
    ctx.layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::new("mudskipper scrim")))
        .rect_filled(screen, 0.0, SCRIM);

    egui::Window::new("Mudskipper")
        .id(egui::Id::new("mudskipper menu"))
        .title_bar(false)
        .resizable(false)
        .movable(false)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .fixed_size(vec2(width, height))
        .frame(egui::Frame::window(&ctx.style()).inner_margin(Margin::same(0)))
        .show(ctx, |ui| {
            let shell = ui.max_rect();
            // Paint the signature dusk violet-to-plum atmospheric wash.
            quad_gradient(ui.painter(), shell, SHELL_TL, SHELL_TR, SHELL_BR, SHELL_BL);
            ui.painter().rect_stroke(shell, 4.0, Stroke::new(1.0f32, BORDER_CRISP), StrokeKind::Inside);

            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);

            // Top brand + horizontal the game tab bar.
            top_header(ui, stats, state, width);
            hairline(ui);

            // Reset selected row when switching tabs so each tab highlights its first item.
            if state.selected_tab != state.tab {
                state.selected_tab = state.tab;
                state.selected_key.clear();
                state.rows.clear();
            }
            row_keys(ui.ctx(), state);

            let header_used = (ui.cursor().top() - shell.top()).max(82.0);
            let footer_h = 44.0;
            let body_h = (height - header_used - footer_h).max(160.0);

            egui::Frame::new()
                .fill(Color32::TRANSPARENT)
                .inner_margin(Margin { left: 22, right: 22, top: 10, bottom: 8 })
                .show(ui, |ui| {
                    let inner_h = (body_h - 18.0).max(120.0);
                    ui.set_width((width - 44.0).max(200.0));
                    match state.tab {
                        Tab::Stats => {
                            let scrolled = egui::ScrollArea::vertical()
                                .id_salt("stats scroll")
                                .auto_shrink([false, false])
                                .min_scrolled_height(inner_h)
                                .max_height(inner_h)
                                .show(ui, |ui| {
                                    ui.set_width((width - 54.0).max(200.0));
                                    ui.spacing_mut().item_spacing = vec2(8.0, 9.0);
                                    stats_tab(ui, stats);
                                    ui.add_space(6.0);
                                });
                            state.content_height = scrolled.content_size.y;
                        }
                        Tab::Title => title_tab(ui, state, inner_h),
                        Tab::Lighting => lighting_tab(ui, state, ambient_on, inner_h),
                        Tab::Switches => switches_tab(ui, state, inner_h),
                        Tab::Diagnostics => diagnostics_tab(ui, actions, state, stats.now, inner_h),
                        Tab::Cheats => cheats_tab(ui, state, inner_h),
                    }
                });

            // (A step no row took: its row was not built this frame.)
            state.nav_step = 0;

            // Sticky bottom action & keycap legend bar.
            bottom_bar(ui, state, width, &mut open);
        });
    open
}

/// What the startup card says: from the first present until the title
/// draws its world (`host/panel.rs` decides when).
#[derive(Clone, Default, Debug)]
pub(crate) struct Startup {
    /// Seconds since the process began.
    pub(crate) elapsed: f32,
    /// Shaders found in the cache and translated, and how many a second
    /// became ready lately.
    pub(crate) shaders: (u64, u64),
    pub(crate) shaders_per_s: f64,
    /// Title pipelines started early, and how many the early list names.
    pub(crate) early: (u64, u64),
    /// Host pipelines made or loaded, those still being made, and those
    /// compiled afresh (not from a cache).
    pub(crate) pipelines_ready: u64,
    pub(crate) making: u64,
    pub(crate) compiled: u64,
    /// Bytes the title's DirectStorage reads delivered, and lately a second.
    pub(crate) data: u64,
    pub(crate) data_per_s: f64,
    /// Draws in the title's frames lately.
    pub(crate) draws: u64,
    /// The title's input waits for the pipelines (`MUD_PRELOAD_ALL`).
    pub(crate) held: bool,
    /// 1 shown; down to 0 as it goes.
    pub(crate) opacity: f32,
}

/// The step the start is at, and its progress (0..1) where a total is known.
pub(crate) fn startup_step(s: &Startup) -> (String, Option<f32>) {
    let mb = |b: f64| b / 1e6;
    let pipelines_total = s.pipelines_ready + s.making;
    if s.held {
        let progress = (pipelines_total > 0).then(|| s.pipelines_ready as f32 / pipelines_total as f32);
        return (tf("card.held", &[&s.making]), progress);
    }
    if s.making > 16 || (s.making > 0 && s.compiled > 0) {
        let progress = (pipelines_total > 0).then(|| s.pipelines_ready as f32 / pipelines_total as f32);
        return (tf("card.compiling", &[&s.making]), progress);
    }
    if s.shaders_per_s > 20.0 {
        let (hits, translated) = s.shaders;
        let progress = (s.early.1 > 0).then(|| (s.pipelines_ready as f32 / s.early.1 as f32).min(1.0));
        let text = if s.early.1 > 0 {
            tf("card.preparing_early", &[&(hits + translated), &translated, &s.pipelines_ready.min(s.early.1), &s.early.1])
        } else {
            tf("card.preparing", &[&(hits + translated), &translated])
        };
        return (text, progress);
    }
    if s.data_per_s > 1e6 {
        let (read, rate) = (format!("{:.0}", mb(s.data as f64)), format!("{:.0}", mb(s.data_per_s)));
        return (tf("card.loading_data", &[&read, &rate]), None);
    }
    if s.elapsed < 1.5 && s.draws == 0 && s.shaders == (0, 0) {
        return (t("card.starting_gpu").to_owned(), None);
    }
    if s.shaders == (0, 0) && s.pipelines_ready == 0 {
        return (t("card.loading_cache").to_owned(), None);
    }
    (t("card.game_starting").to_owned(), None)
}

/// A line on the caches: warm, or a first start that takes long.
pub(crate) fn startup_caches(s: &Startup) -> (&'static str, Color32) {
    if s.shaders.1 > 64 || s.compiled > 32 {
        (t("card.first_start"), AMBER)
    } else if s.shaders.0 > 0 || s.pipelines_ready > 0 {
        (t("card.caches_warm"), TEAL)
    } else {
        (t("card.reading_caches"), DIM)
    }
}

/// What the card the run found lacks ([`crate::hardware`]), top centre, for
/// the first seconds of the run.
pub(crate) fn hardware_notes(ctx: &egui::Context, notes: &[String], opacity: f32) {
    // Under the start-up card, which is at the top in the middle since
    // 2026-12-07 (plan UI-8b).
    egui::Area::new(egui::Id::new("mudskipper hardware"))
        .anchor(Align2::CENTER_TOP, vec2(0.0, 140.0))
        .interactable(false)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.multiply_opacity(opacity.clamp(0.0, 1.0));
            egui::Frame::new()
                .fill(HUD_BG)
                .stroke(Stroke::new(1.0f32, BORDER_CRISP))
                .corner_radius(5.0)
                .inner_margin(Margin::symmetric(12, 9))
                .show(ui, |ui| {
                    ui.set_width(460.0);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.label(RichText::new(t("card.this_pc")).size(12.0).strong().color(AMBER));
                    for note in notes {
                        ui.label(RichText::new(note).size(11.5).color(TEXT));
                    }
                });
        });
}

/// The line of the compile in play (2026-12-06, the master plan's S2.3,
/// `crate::pipeline::play_compile`): "Compiling pipelines N / M · about X
/// min left · there may be hitches until it finishes".
pub(crate) fn play_compile_text(s: &crate::pipeline::play_compile::Status) -> String {
    let (done, total) = (fmt_thousands(s.done), fmt_thousands(s.total));
    if s.paused {
        tf("card.play_compiling_paused", &[&done, &total])
    } else if let Some(minutes) = s.minutes_left {
        tf("card.play_compiling", &[&done, &total, &(minutes.ceil().max(1.0) as u64)])
    } else {
        tf("card.play_compiling_started", &[&done, &total])
    }
}

/// `n` with a comma every three digits (12,345).
fn fmt_thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// [`play_compile_text`] at the top of the screen, in the middle, while the
/// compile in play runs.
pub(crate) fn play_compile(ctx: &egui::Context, text: &str) {
    egui::Area::new(egui::Id::new("mudskipper play compile"))
        .anchor(spot(Spot::TopMiddle).0, spot(Spot::TopMiddle).1)
        .interactable(false)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(HUD_BG)
                .stroke(Stroke::new(1.0f32, BORDER_CRISP))
                .corner_radius(5.0)
                .inner_margin(Margin::symmetric(10, 5))
                .show(ui, |ui| {
                    ui.label(RichText::new(text).size(11.5).color(AMBER));
                });
        });
}

/// The "compile all" notice (2026-12-13, the user: a press of X or A while
/// the pipelines are still being made gives "a popup mudskipper style saying
/// you enabled complied all so we need to wait for it to finish to remove
/// stutters and hitching"; `crate::pipeline::hold_notice`): Mudskipper's name
/// in rose and `made` / `of` on its title row, what is on, why the game
/// waits, what to do once it is done, and the rose bar, at the top in the
/// middle over the startup card. The CMAC Engine's says the same in the same
/// order (`cmac-gpu` `pipeline::make::notice_panel`).
pub(crate) fn compile_all_notice(ctx: &egui::Context, made: u64, of: u64) {
    egui::Area::new(egui::Id::new("mudskipper compile all notice"))
        .anchor(spot(Spot::TopMiddle).0, spot(Spot::TopMiddle).1)
        .interactable(false)
        .order(egui::Order::Tooltip)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(HUD_BG)
                .stroke(Stroke::new(1.0f32, BORDER_CRISP))
                .corner_radius(5.0)
                .inner_margin(Margin::symmetric(14, 11))
                .show(ui, |ui| {
                    ui.set_width(440.0);
                    ui.spacing_mut().item_spacing.y = 5.0;
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("MUDSKIPPER").size(12.0).strong().color(ROSE_BRIGHT));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let count = format!("{} / {}", fmt_thousands(made), fmt_thousands(of));
                            ui.label(RichText::new(count).size(11.5).strong().color(TEXT));
                        });
                    });
                    ui.label(RichText::new(t("overlay.compile_all_title")).size(13.0).strong().color(TEXT));
                    ui.label(RichText::new(t("overlay.compile_all_text")).size(11.5).color(TEXT));
                    ui.label(RichText::new(t("overlay.compile_all_then")).size(11.0).color(DIM));
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(rect, 2.0, white_alpha(26));
                    let done = if of == 0 { 1.0 } else { made as f32 / of as f32 };
                    let fill = Rect::from_min_size(rect.min, vec2(rect.width() * done.clamp(0.0, 1.0), rect.height()));
                    if fill.width() >= 1.0 {
                        gradient(p, fill, ROSE_BRIGHT, ORANGE);
                    }
                });
        });
}

/// The startup card, small, at the top in the middle, where larp shows its
/// pipelines' progress (top right until 2026-12-07; plan UI-8b).
pub(crate) fn startup_card(ctx: &egui::Context, s: &Startup) {
    let time = ctx.input(|i| i.time) as f32;
    egui::Area::new(egui::Id::new("mudskipper startup"))
        .anchor(spot(Spot::TopMiddle).0, spot(Spot::TopMiddle).1)
        .interactable(false)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.multiply_opacity(s.opacity.clamp(0.0, 1.0));
            egui::Frame::new()
                .fill(HUD_BG)
                .stroke(Stroke::new(1.0f32, BORDER_CRISP))
                .corner_radius(5.0)
                .inner_margin(Margin::symmetric(12, 9))
                .show(ui, |ui| {
                    ui.set_width(300.0);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.label(RichText::new(format!("{} RE", t("card.starting"))).size(12.0).strong().color(TEXT));
                        ui.label(RichText::new("VI").size(12.0).strong().color(ROSE_BRIGHT));
                        ui.label(RichText::new("CTORY").size(12.0).strong().color(TEXT));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let t = s.elapsed.max(0.0) as u32;
                            ui.label(RichText::new(format!("{}:{:02}", t / 60, t % 60)).size(11.5).color(DIM));
                        });
                    });
                    let (text, progress) = startup_step(s);
                    ui.label(RichText::new(text).size(11.5).color(TEXT));
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(rect, 2.0, white_alpha(26));
                    match progress {
                        Some(done) => {
                            let fill = Rect::from_min_size(rect.min, vec2(rect.width() * done.clamp(0.0, 1.0), rect.height()));
                            if fill.width() >= 1.0 {
                                gradient(p, fill, ROSE_BRIGHT, ORANGE);
                            }
                        }
                        None => {
                            let width = rect.width() * 0.3;
                            let x = rect.left() - width + (time * 0.45).fract() * (rect.width() + width);
                            let band = Rect::from_min_max(pos2(x.max(rect.left()), rect.top()), pos2((x + width).min(rect.right()), rect.bottom()));
                            if band.width() >= 1.0 {
                                gradient(p, band, ROSE_BRIGHT.gamma_multiply(0.3), ORANGE);
                            }
                        }
                    }
                    let (hits, translated) = s.shaders;
                    ui.label(
                        RichText::new(tf(
                            "card.totals",
                            &[&(hits + translated), &s.pipelines_ready, &format!("{:.1}", s.data as f64 / 1e9)],
                        ))
                        .size(10.0)
                        .color(FAINT),
                    );
                    let (caches, color) = startup_caches(s);
                    ui.label(RichText::new(caches).size(10.0).color(color));
                });
        });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// F5's card memory beside the GPU's load: ours in use against the
    /// card's own memory, else the budget; nothing before a reading.
    #[test]
    fn the_specs_say_the_cards_memory_beside_its_load() {
        let gb = 1u64 << 30;
        let (text, pct) = specs_vram(Some((18 * gb, 22 * gb)), Some(24 * gb)).unwrap();
        assert_eq!(text, "VRAM 18.0 GB (75%)");
        assert!((pct - 75.0).abs() < 0.01);
        assert_eq!(specs_vram(Some((11 * gb, 22 * gb)), None).unwrap().0, "VRAM 11.0 GB (50%)");
        assert_eq!(specs_vram(None, Some(24 * gb)), None);
    }

    /// Every Frame pacing setting is a row of the RUNTIME tab's FRAME
    /// PACING section (one was left out once: "Memory copies in the game's
    /// call" could not be found), and every row is a setting.
    #[test]
    fn every_frame_pacing_setting_is_shown() {
        for e in crate::live::entries().iter().filter(|e| e.group == "Frame pacing") {
            let name = e.name();
            assert!(PACING_ROWS.contains(&name), "{name} ({}) is not on the RUNTIME tab", e.label);
        }
        for name in PACING_ROWS {
            assert!(crate::live::entries().iter().any(|e| e.name() == name), "{name} is not a setting");
        }
    }

    /// Every experimental setting is a setting of a group the Runtime tab
    /// lists (so it is shown once, in EXPERIMENTAL).
    #[test]
    fn every_experimental_setting_is_a_runtime_setting() {
        for name in EXPERIMENTAL {
            let e = crate::live::entries().iter().find(|e| e.name() == name);
            let group = e.map(|e| e.group);
            assert!(matches!(group, Some("Frame pacing" | "Textures" | "Overlay")), "{name}: {group:?}");
        }
    }

    /// Every setting's group is one the menu shows.
    #[test]
    fn every_settings_group_has_a_place_in_the_menu() {
        for e in crate::live::entries() {
            assert!(SHOWN_GROUPS.contains(&e.group), "{} ({}) is in group {:?}, which no tab shows", e.name(), e.label, e.group);
        }
    }

    /// The readout says how far the reflection's pass got and why.
    /// Every Lighting setting is in one of the tab's sections (the readout's
    /// switch has its own), so none is left out of the menu.
    #[test]
    fn every_lighting_setting_is_shown() {
        let listed: Vec<&str> = LIGHTING_SECTIONS.iter().flat_map(|(_, names)| names.iter().copied()).collect();
        for e in crate::live::entries().iter().filter(|e| e.group == "Lighting") {
            let name = e.name();
            assert!(name == "MUD_AMBIENT_READOUT" || listed.contains(&name), "{name} ({}) is not on the Lighting tab", e.label);
        }
        // And every name listed is a setting.
        for name in listed {
            assert!(crate::live::entries().iter().any(|e| e.name() == name), "{name} is listed but no setting");
        }
    }

    #[test]
    fn the_readout_says_why() {
        let mut d = [0.0f32; 32];
        d[7] = 1.0;
        d[0] = 1.0;
        let rows = readout_rows(&d);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].1.starts_with("the whole view counted out of doors"));
        d[7] = 5.0;
        d[15] = 1.25;
        d[31] = 1.0;
        d[26] = 1.0;
        d[27] = -9.0;
        let rows = readout_rows(&d);
        assert_eq!(rows[0].1, "bounded to the room's light");
        assert!(rows.iter().any(|r| r.0 == "Reflected way" && r.1.starts_with("near sky") && r.1.ends_with("indoor rule on (0.25)")));
        // Below the horizon out of doors: the way's height, and what the
        // game's reflection became.
        d[7] = 7.0;
        d[27] = -0.5;
        (d[12], d[13], d[14]) = (0.8, 0.12, 0.1);
        let rows = readout_rows(&d);
        assert_eq!(rows[0].1, "below the horizon out of doors: toward the light around");
        assert!(rows.iter().any(|r| r.0 == "Reflected way" && r.1.starts_with("height -0.50 · near sky")));
        assert!(rows.iter().any(|r| r.0 == "Reflection" && r.1 == "game's 0.800 → 0.120 · light that way 0.100"));
        d[7] = 5.0;
        assert!(rows.iter().any(|r| r.0 == "Floor" && r.1.contains("by bright light")));
        assert!(rows.iter().any(|r| r.0 == "Sky" && r.1.starts_with("the game's sky probe not read")));
        d[28] = 0.46;
        d[29] = 1.0;
        d[30] = 1.0;
        let rows = readout_rows(&d);
        assert!(rows.iter().any(|r| r.0 == "Sky" && r.1 == "the game's sky probe read · the game's light out under the sky 0.460 · none in view for a while 1.00 (a room)"));
    }

    /// The summary rows first, then the programs, a long name cut.
    #[test]
    fn the_costliest_shaders_are_listed_after_the_sums() {
        use crate::host::costs::{Kind, Shown};
        let c = Shown {
            total_ms: 30.5,
            commands: 14_000.0,
            kinds_ms: [3.0, 9.0, 18.5],
            split_ms: 0.0,
            split_commands: 0.0,
            top: vec![
                ("CS_ScreenProbes_ActivateRays".into(), Kind::Compute, 0.734, 1.0),
                ("MS_VS_TransformLit + PS_TexturedDeferred".into(), Kind::Mesh, 0.6, 38.0),
            ],
            families: vec![("Indirect light", 0.0, 0), ("Final gather", 0.0, 0)],
            untimed: 0.0,
            unwritten: 0.0,
            frames: 50,
            ours: Vec::new(),
            gaps: Default::default(),
            between_lists: Default::default(),
            between_before: Default::default(),
            before_calls: Default::default(),
            before_compare_calls: Default::default(),
            before_game_calls: Default::default(),
            window: 1,
            lists: Default::default(),
            behind_waits: 0.0,
            gaps_ended: Default::default(),
            detail: Default::default(),
        };
        let rows = cost_rows(&c, 38.1, 20);
        assert_eq!(rows[0].1, "30.5 of 38.1 ms busy · 14000 commands");
        assert_eq!(rows[1].1, "draws 3.0 · mesh 9.0 · compute 18.5 ms");
        assert_eq!(rows[2], ("CS_ScreenProbes_Act… [compute]".to_owned(), "0.73 ms · 1".to_owned()));
        assert_eq!(rows[3].1, "0.60 ms · 38");
        assert_eq!(rows.len(), 4);
        let short = Shown { untimed: 3.0, ..c.clone() };
        assert_eq!(cost_rows(&short, 38.1, 64)[2].1, "3 past a list's room · 0 not written");
        let split = Shown { split_ms: 2.5, split_commands: 366.0, ..c.clone() };
        assert_eq!(cost_rows(&split, 38.1, 64)[2].1, "2.5 ms · 366 commands");
        // A family that ran is a row of its own, after the sums.
        let fam = Shown { families: vec![("Indirect light", 2.61, 14), ("Final gather", 0.0, 0)], ..c };
        assert_eq!(cost_rows(&fam, 38.1, 64)[2], ("  Indirect light".to_owned(), "2.61 ms · 14 programs".to_owned()));
    }

    /// Textures read before their bytes arrived are marked while it
    /// happens; the wait's row only when it is on or has waited.
    #[test]
    fn the_arrival_rows_say_what_pops() {
        let quiet = TextureArrival { early: 41, standins: (3, 1, 420), skipped: [306.0, 0.0, 0.0, 0.0, 0.0], ..Default::default() };
        let rows = arrival_rows(&quiet);
        let labels: Vec<&str> = rows.iter().map(|r| r.0).collect();
        assert_eq!(labels, ["Read before data arrived", "Gray stand-ins now", "Skipped / frame"]);
        assert_eq!(rows[0].1, "41 · 0.0 / s");
        assert_eq!(rows[2].1, "RT builder 306 · compiling 0 · failed 0 · unbound 0 · other 0");
        // (The builder's are on purpose: not marked.)
        assert!(rows.iter().all(|r| !r.2));
        let busy = TextureArrival {
            early_per_s: 3.0,
            waits_on: true,
            standins: (2, 0, 1_500),
            skipped: [306.0, 4.0, 0.0, 0.0, 0.0],
            no_wait: true,
            remap_reads_per_s: 2.0,
            ..quiet
        };
        let rows = arrival_rows(&busy);
        let labels: Vec<&str> = rows.iter().map(|r| r.0).collect();
        assert_eq!(
            labels,
            ["Read before data arrived", "Waited for data (COMING_WAITS)", "Gray stand-ins now", "Read during remaps (no wait)", "Skipped / frame"]
        );
        assert!(rows[0].2 && rows[2].2 && rows[3].2 && rows[4].2);
        assert_eq!(rows[1], ("Waited for data (COMING_WAITS)", "0".to_owned(), false));
    }

    /// Large, the menu takes most of a 1080-point screen, within its
    /// margins on smaller ones; as it was otherwise.
    #[test]
    fn the_menu_takes_most_of_the_screen() {
        assert_eq!(menu_size(egui::vec2(1920.0, 1080.0), true), [1560.0, 1000.0]);
        assert_eq!(menu_size(egui::vec2(1280.0, 720.0), true), [1232.0, 672.0]);
        assert_eq!(menu_size(egui::vec2(1920.0, 1080.0), false), [MENU_WIDTH, MENU_HEIGHT]);
        assert_eq!(menu_size(egui::vec2(500.0, 300.0), true), [600.0, 380.0]);
    }

    /// A plausible frame's numbers for pictures of the overlay.
    pub(crate) fn sample_stats() -> Stats {
        let mut s = Stats {
            fps: 31.4,
            frame_ms: 31.8,
            p90_ms: 38.0,
            low1_fps: 17.0,
            max_ms: 81.0,
            card_busy: 88.0,
            card_ms: 28.0,
            submit_ms: 19.6,
            copies_ms: 1.4,
            textures_ms: 3.1,
            draws: 8903,
            size: (1920, 1080),
            gpu_name: "AMD Radeon RX 9070 XT".into(),
            cpu_name: "AMD Ryzen 7 9800X3D".into(),
            cpu_pct: 41.0,
            cores_pct: (0..16).map(|i| [62.0, 35.0, 91.0, 20.0, 48.0, 12.0, 70.0, 30.0][i % 8]).collect(),
            vram_local: Some((11_800 << 20, 13_400 << 20)),
            vram_reserved: Some(7_700 << 20),
            vram_dedicated: Some(16 << 30),
            vram_shared: Some(900 << 20),
            vram_parts: [2_900 << 20, 4_100 << 20, 1_300 << 20, 800 << 20],
            vram_other: Some(2_700 << 20),
            vram_others: None,
            commit: 33 << 30,
            ram_used: 41 << 30,
            ram_total: 64 << 30,
            commit_used: 52 << 30,
            commit_total: 80 << 30,
            translators: Some(Translators { calls: 61_000.0, ms: 14.2, lists: 23.0, abandoned: 0.1, late_lists: 0.4, late_ms: 1.3, latest_ms: 2.8 }),
            texture_queue: [4096, 12, 0, 3, 2],
            texture_uploads: (182_000, 31 << 30),
            texture_arrival: TextureArrival {
                early: 41,
                early_per_s: 2.5,
                standins: (3, 1, 420),
                skipped: [300.0, 2.0, 0.0, 1.0, 0.0],
                remap_reads_per_s: 12.0,
                no_wait: true,
                ..Default::default()
            },
            pipelines_making: 2,
            pipelines: [412, 6_900, 1_200],
            pipeline_paths: [[6_900, 6_900 * 2_000, 15_000], [0, 0, 0], [380, 380 * 9_000, 140_000], [32, 32 * 700_000, 1_900_000]],
            shader_cache: (7_350, 12),
            interval_ms: Some(33.333),
            title_interval_ms: Some(33.333),
            now: 12.0,
            ..Default::default()
        };
        s.history.extend((0..360).map(|i| {
            let t = 2.0 + i as f32 * (10.0 / 360.0);
            let wobble = ((i as f32) * 0.37).sin() * 3.0 + ((i as f32) * 0.11).cos() * 2.0;
            let spike = if i % 97 == 40 { 45.0 } else if i % 53 == 7 { 18.0 } else { 0.0 };
            (t, 31.5 + wobble + spike)
        }));
        s
    }

    #[test]
    fn video_memory_keeps_budget_capacity_and_usage_distinct() {
        let lines = video_memory_lines(Some((17 << 30, 16 << 30)), Some(24 << 30), Some(1 << 29));
        assert_eq!(lines, ["17.0 of 16.0 GiB budget", "capacity 24.0 GiB · shared 0.5 GiB"]);
        assert_eq!(video_memory_lines(None, None, Some(0))[0], "N/A of N/A GiB budget");
    }

    #[test]
    fn the_start_says_its_step() {
        let mut s = Startup { elapsed: 0.5, ..Default::default() };
        assert_eq!(startup_step(&s), ("Starting the GPU".to_owned(), None));
        s.elapsed = 3.0;
        assert_eq!(startup_step(&s).0, "Loading the pipeline cache");
        s.shaders = (900, 4);
        s.shaders_per_s = 500.0;
        s.early = (3000, 4000);
        s.pipelines_ready = 1000;
        let (text, progress) = startup_step(&s);
        assert_eq!(text, "Preparing shaders: 904 ready (4 translated) · pipelines 1000 of 4000");
        assert_eq!(progress, Some(0.25));
        s.making = 300;
        s.compiled = 5;
        assert_eq!(startup_step(&s), ("Compiling pipelines: 300 left".to_owned(), Some(1000.0 / 1300.0)));
        // The compile in play's line, as the plan words it (2026-12-06, S2.3).
        use crate::pipeline::play_compile::Status;
        let at = Status { done: 12_345, total: 88_479, minutes_left: Some(5.2), paused: false };
        assert_eq!(play_compile_text(&at), "Compiling pipelines 12,345 / 88,479 · about 6 min left · there may be hitches until it finishes");
        assert_eq!(
            play_compile_text(&Status { minutes_left: None, ..at }),
            "Compiling pipelines 12,345 / 88,479 · there may be hitches until it finishes"
        );
        assert!(play_compile_text(&Status { paused: true, ..at }).contains("waiting while the game needs the PC"));
        assert_eq!(fmt_thousands(999), "999");
        assert_eq!(fmt_thousands(1_000), "1,000");
        s.making = 0;
        s.shaders_per_s = 0.0;
        s.data = 2_000_000_000;
        s.data_per_s = 300e6;
        assert_eq!(startup_step(&s), ("The game is loading its data: 2000 MB read, 300 MB/s".to_owned(), None));
        assert_eq!(startup_caches(&s).1, TEAL);
        s.shaders.1 = 2000;
        assert_eq!(startup_caches(&s).1, AMBER);
    }

    #[test]
    fn levels_are_named() {
        assert_eq!(knob_value("directionalShadowQuality", 3), "4096 px cascades");
        assert_eq!(knob_value("treeQuality", 2), "Level 2");
        assert_eq!(knob_label("imposterQuality"), "Far trees");
        let tree = mudskipper_menu::fields::by_name("treeQuality").unwrap();
        let k = TitleKnob { name: "treeQuality", value: 5, start: 0, max: 7, field: tree };
        assert_eq!(knob_choices(&k), (0..=5).collect::<Vec<_>>());
        let k = TitleKnob { name: "treeQuality", value: 0, start: 1, max: 7, field: tree };
        assert_eq!(knob_choices(&k), (0..=3).collect::<Vec<_>>());
        // A field larp brought (2026-12-07, plan UI-6): its label, its
        // values' text and its choices.
        let lod = mudskipper_menu::fields::by_name("lodScale").unwrap();
        assert_eq!(knob_label("lodScale"), "Object detail distance");
        assert_eq!(knob_value("lodScale", 1.5f32.to_bits()), "1.5");
        assert_eq!(knob_value("vrsEnabled", 1), "on");
        let k = TitleKnob { name: "lodScale", value: 1.0f32.to_bits(), start: 3.0f32.to_bits(), max: 0, field: lod };
        assert_eq!(knob_choices(&k).len(), 8);
    }

    /// The HUD and every tab of the menu are built without a panic.
    #[test]
    fn every_tab_builds() {
        // (The menu is the shared one by default: its state is global.)
        let _serial = super::super::shared_menu::MENU_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let ctx = egui::Context::default();
        apply_style(&ctx);
        let stats = sample_stats();
        let mut state = MenuState::default();
        for (tab, _) in TABS {
            state.tab = tab;
            for _ in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 720.0))),
                    ..Default::default()
                };
                let out = ctx.run(input, |ctx| {
                    hud(ctx, &stats);
                    let mut actions = Vec::new();
                    assert!(menu(ctx, &stats, &mut state, false, &mut actions));
                });
                assert!(!out.shapes.is_empty());
            }
        }
        // The Cheats tab (shown only with MUD_CHEATS, a switch another
        // test changes: built here directly).
        let out = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| cheats_tab(ui, &mut state, 400.0));
        });
        assert!(!out.shapes.is_empty());
        // The HUD with frame generation's rates.
        let mut stats = stats;
        stats.generation = Some(Generation { presented_fps: 118.0, real_fps: 60.0, measured: true, share: 1.0, hudless: 1.0 });
        let out = ctx.run(egui::RawInput::default(), |ctx| hud(ctx, &stats));
        assert!(!out.shapes.is_empty());
        // The system specs (F5), and with no names known yet.
        let out = ctx.run(egui::RawInput::default(), |ctx| specs(ctx, &stats));
        assert!(!out.shapes.is_empty());
        let out = ctx.run(egui::RawInput::default(), |ctx| specs(ctx, &Stats::default()));
        assert!(!out.shapes.is_empty());
    }

    /// Generating, the big number is the presented frames and the game's
    /// are said under it; not generating, the game's as before.
    #[test]
    fn the_fps_shown_follows_frame_generation() {
        let mut s = sample_stats();
        assert_eq!(shown_rate(&s), (s.fps, None));
        s.generation = Some(Generation { presented_fps: 118.0, real_fps: 60.0, measured: true, share: 1.0, hudless: 1.0 });
        assert_eq!(shown_rate(&s), (118.0, Some("real 60".to_owned())));
        s.generation = Some(Generation { presented_fps: 90.0, real_fps: 60.0, measured: false, share: 0.5, hudless: 0.0 });
        assert_eq!(shown_rate(&s), (90.0, Some("real 60 · est.".to_owned())));
        // Its swap chain, generation switched off.
        s.generation = Some(Generation { presented_fps: 60.0, real_fps: 60.0, measured: true, share: 0.0, hudless: 0.0 });
        assert_eq!(shown_rate(&s), (s.fps, None));
        // The time tiles say they are of the real frames while frames are
        // generated.
        assert_eq!(stat_labels(true), ["REAL FRAME TIME", "REAL 90TH PERCENTILE", "REAL 1% LOW"]);
        assert_eq!(stat_labels(false), ["FRAME TIME", "90TH PERCENTILE", "1% LOW"]);
    }

    /// The sweep's waits: none, or how many with their mean and longest.
    #[test]
    fn the_sweep_waits_row_says_how_many_and_how_long() {
        assert_eq!(sweep_waits_text(0, 0.0, 0.0, 0), "none in the last 10 s");
        assert_eq!(sweep_waits_text(7, 9.25, 14.0, 0), "7 in the last 10 s · 9.2 ms each, longest 14.0");
        assert_eq!(sweep_waits_text(0, 0.0, 0.0, 10), "none in the last 10 s · 10 sweeps without one");
    }

    /// The counter says the frames shown, and with frames generated the
    /// game's own and what makes them.
    #[test]
    fn the_fps_counter_says_what_makes_the_frames() {
        let mut s = sample_stats();
        s.frame_ms = 45.0;
        let (big, small) = counter_lines(&s, None);
        assert_eq!(big, format!("{:.0} FPS", s.fps));
        assert_eq!(small, "no frame generation · 45.0 ms");
        s.generation = Some(Generation { presented_fps: 44.0, real_fps: 22.0, measured: true, share: 1.0, hudless: 1.0 });
        assert_eq!(counter_lines(&s, None), ("44 FPS".to_owned(), "22 real · FSR frame generation · 45.0 ms".to_owned()));
        assert_eq!(counter_lines(&s, Some("GDFG")).1, "22 real · GDFG · 45.0 ms");
        assert_eq!(counter_lines(&s, Some("window · picture search")).1, "22 real · window · picture search · 45.0 ms");
    }

    #[test]
    fn the_next_starts_fsr_choice_reads_back_with_defaults() {
        assert_eq!(fsr_next(None, None), ("off".to_owned(), "3".to_owned()));
        assert_eq!(fsr_next(Some("balanced"), Some("4")), ("balanced".to_owned(), "4".to_owned()));
        assert_eq!(fsr_next(Some(" performance "), Some("5")), ("performance".to_owned(), "3".to_owned()));
        assert_eq!(fsr_next(Some("ultra"), None), ("off".to_owned(), "3".to_owned()));
    }
}
