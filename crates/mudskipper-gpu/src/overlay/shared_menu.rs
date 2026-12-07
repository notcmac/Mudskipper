//! Mudskipper on the shared menu (plan UI-5, made 2026-12-07): the F1 menu
//! drawn by larp's painter from the shared row table, so that both engines'
//! menus look and work alike.
//!
//! Its rows are the menu's live settings (`crate::live::entries`, 78 of them)
//! through [`MudRows`], the shared `Backend`: each placed by its group in
//! the plan's 15 tabs, a switch or a fine-step number, dimmed with "Fixed by
//! MUD_..." where a variable sets it. Keys: up and down pick, left and right
//! step, Q and E turn the tab, Enter switches, Space resets the row, F the
//! tab, Esc closes: larp's keys, as its foot buttons show them. A mouse clicks tabs, rows, arrows and foot buttons, drags
//! a slider (saved on release) and scrolls with the wheel. The picture is
//! painted again only when what it shows changes, and is shown through the
//! overlay's own painter, with its colour handling (sRGB, FP16, PQ).
//!
//! The default F1 menu since 2026-12-07 (later), the user's word: one menu
//! for both engines ([`asked`]); `MUD_MENU=old` brings back the egui menu.
//! (It was only with `MUD_MENU=shared` before, off by rule 1.)
//! Since 2026-12-07 (later) it also has the egui menu's other rows
//! ([`extra`]): the language, upscaler and FSR version pickers, the Cheats
//! tab, the Tools tab's buttons and the Performance tab's figures.

use std::sync::Mutex;

use mudskipper_menu::input::{self, Hit, Hits};
use mudskipper_menu::rows::{Availability, Backend, Effect, Kind, Row, Tab};
use mudskipper_menu::view::{Control, Line, View, Words};

use crate::live::{self, Entry};

/// Whether F1 opens the shared menu: by default since 2026-12-07 (later),
/// `MUD_MENU=old` (or `egui`) for the egui menu.
///
/// Changed 2026-12-07 on the user's word: a friend on an AMD card opened F1
/// and got the old Mudskipper menu while NVIDIA's larp showed the shared one
/// ("WE NEED ONE UNIVERSAL MENU"). The parity rule's off-until-checked
/// default gave way to that: both engines now open the same menu, as AMD and
/// NVIDIA are not to differ unless the user says so. (Before: on only with
/// `MUD_MENU=shared`, plan UI-5.)
pub(crate) fn asked() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = choose(std::env::var("MUD_MENU").ok().as_deref());
        if on {
            tracing::info!("overlay: the F1 menu is the shared menu, both engines' one (MUD_MENU=old for the egui menu)");
        } else {
            tracing::info!("overlay: the F1 menu is the egui menu (MUD_MENU=old)");
        }
        on
    })
}

/// The shared menu unless `MUD_MENU` names the old one (`old` or `egui`);
/// `shared` or anything else keeps the shared one (2026-12-07).
fn choose(value: Option<&str>) -> bool {
    !value.is_some_and(|v| ["old", "egui"].iter().any(|old| v.trim().eq_ignore_ascii_case(old)))
}

/// The tab of a live setting's group.
fn tab_of(group: &str) -> Tab {
    match group {
        "Display" => Tab::Display,
        // Larp's mouse rows (2026-12-07, plan UI-7).
        "Controls" => Tab::Controls,
        "Upscaling" => Tab::Upscaling,
        "Frame generation" | "Frame pacing" => Tab::Frames,
        "Textures" => Tab::Textures,
        "Lighting" => Tab::Lighting,
        "Overlay" => Tab::Hud,
        "Pipelines" => Tab::Engine,
        _ => Tab::Tools,
    }
}

/// A tab's name in the display language: the catalog's `look.tab.*`, the
/// words larp's menu shows (one catalog for both engines since 2026-12-07,
/// plan UI-10).
fn tab_name(tab: Tab) -> &'static str {
    super::lang::t(match tab {
        Tab::Display => "look.tab.display",
        Tab::Controls => "look.tab.controls",
        Tab::Upscaling => "look.tab.upscaling",
        Tab::Frames => "look.tab.frames",
        Tab::Quality => "look.tab.quality",
        Tab::Shadows => "look.tab.shadows",
        Tab::Textures => "look.tab.textures",
        Tab::Water => "look.tab.water",
        Tab::Lighting => "look.tab.lighting",
        Tab::Memory => "look.tab.memory",
        Tab::Hud => "look.tab.hud",
        Tab::Engine => "look.tab.engine",
        Tab::Tools => "look.tab.tools",
        Tab::Cheats => "look.tab.cheats",
        Tab::Performance => "look.tab.performance",
    })
}

fn entry(key: &str) -> Option<&'static Entry> {
    live::entries().iter().find(|e| e.name() == key)
}

/// The variable a setting's name stands for ("MUD_AMBIENT_SHADE strength" is
/// one of `MUD_AMBIENT_SHADE`'s values).
fn variable(name: &str) -> &str {
    name.split_whitespace().next().unwrap_or(name)
}

/// Whether the launcher chose `var` itself (`MUD_LAUNCHER_SET`), not the
/// player by hand in its Extra box: such a row stays free in the menu, as in
/// the egui one. On the 2026-12-07 AMD runs the shared menu held every one
/// (frame generation, the frame cap, the ambient light, HDR...), so the
/// Frames tab's rows did not move. `MUD_MENU_LAUNCHER_FREE=0`: held again.
fn launcher_chose(var: &str) -> bool {
    static SET: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    if !crate::toggled!("MUD_MENU_LAUNCHER_FREE") {
        return false;
    }
    SET.get_or_init(|| launcher_set(std::env::var("MUD_LAUNCHER_SET").ok().as_deref())).iter().any(|k| k == var)
}

/// The names in `MUD_LAUNCHER_SET`'s value.
fn launcher_set(value: Option<&str>) -> Vec<String> {
    value.unwrap_or_default().split(',').map(str::trim).filter(|k| !k.is_empty()).map(str::to_uppercase).collect()
}

fn number_text(v: f32, decimals: usize, unit: &str) -> String {
    if unit.is_empty() { format!("{v:.decimals$}") } else { format!("{v:.decimals$} {unit}") }
}

fn value_text(e: &Entry) -> String {
    match e.kind {
        live::Kind::Bool(b) => if b.get() { "on" } else { "off" }.to_owned(),
        live::Kind::Number { value, decimals, unit, .. } => number_text(value.get(), decimals, unit),
    }
}

/// Mudskipper's answers about its rows for the shared menu.
pub(crate) struct MudRows;

impl Backend for MudRows {
    fn rows(&self) -> Vec<Row> {
        let mut rows: Vec<Row> = live::entries()
            .iter()
            .map(|e| Row {
                key: e.name().to_owned(),
                tab: tab_of(e.group),
                section: e.group,
                label: e.label.to_owned(),
                help: e.description.to_owned(),
                kind: match e.kind {
                    live::Kind::Bool(_) => Kind::Switch,
                    live::Kind::Number { min, max, decimals, unit, .. } => {
                        Kind::Number { min, max, step: 10f32.powi(-(decimals as i32)), unit: unit.to_owned() }
                    }
                },
                default: match e.kind {
                    live::Kind::Bool(b) => if b.start() { "on" } else { "off" }.to_owned(),
                    live::Kind::Number { value, decimals, unit, .. } => number_text(value.start(), decimals, unit),
                },
                effect: Effect::Now,
            })
            .collect();
        // The egui menu's other rows (2026-12-07, plan UI-5).
        rows.extend(extra::rows());
        // Frame generation first on the Frames tab, before the pacing rows
        // (the user's word, 2026-12-07); each section's rows keep their order.
        rows.sort_by_key(|r| !(r.tab == Tab::Frames && r.section == "Frame generation"));
        rows
    }

    fn get(&self, key: &str) -> Option<String> {
        if extra::is(key) {
            return extra::get(key);
        }
        entry(key).map(value_text)
    }

    fn set(&mut self, key: &str, value: &str) -> bool {
        let Some(e) = entry(key) else { return false };
        if self.fixed_by(key).is_some() {
            return false;
        }
        match e.kind {
            live::Kind::Bool(b) => b.set(matches!(value.trim(), "on" | "1" | "true")),
            live::Kind::Number { value: v, min, max, .. } => {
                let Some(n) = value.split_whitespace().next().and_then(|t| t.parse::<f32>().ok()) else { return false };
                v.set(n.clamp(min, max));
            }
        }
        if let Some(apply) = e.apply {
            apply();
        }
        true
    }

    fn availability(&self, key: &str) -> Availability {
        if extra::is(key) {
            return extra::availability(key);
        }
        match (entry(key), self.fixed_by(key)) {
            (None, _) => Availability::Hidden,
            (Some(_), Some(by)) => Availability::Dimmed(format!("Fixed by {by}")),
            (Some(_), None) => Availability::Shown,
        }
    }

    fn fixed_by(&self, key: &str) -> Option<String> {
        let var = variable(key);
        (live::environment().iter().any(|(k, _)| k == var) && !launcher_chose(var)).then(|| var.to_owned())
    }

    fn readout(&self, key: &str) -> Option<String> {
        key.starts_with("*perf.").then(|| extra::get(key)).flatten()
    }
}

/// What the menu keeps between frames.
#[derive(Default)]
struct Menu {
    tab: usize,
    picked: usize,
    /// The number row whose slider the mouse holds.
    dragging: Option<usize>,
    /// The view last painted, at what size, and its places for the mouse.
    shown: Option<(View, [u32; 2])>,
    hits: Hits,
    texture: Option<egui::TextureHandle>,
}

static MENU: Mutex<Option<Menu>> = Mutex::new(None);

/// The tabs that have rows, in order.
fn tabs(rows: &[Row]) -> Vec<Tab> {
    Tab::ALL.into_iter().filter(|t| rows.iter().any(|r| r.tab == *t)).collect()
}

/// The view of tab `tab` with the row at line `picked`, and each line's key
/// (none for a heading).
fn view(rows: &[Row], tab: usize, picked: usize) -> (View, Vec<Option<String>>, usize) {
    let all = tabs(rows);
    let shown = all[tab.min(all.len() - 1)];
    let mut lines = Vec::new();
    let mut keys = Vec::new();
    let mut section = "";
    for r in rows.iter().filter(|r| r.tab == shown && MudRows.availability(&r.key) != Availability::Hidden) {
        if r.section != section {
            lines.push(Line::Heading(r.section.to_uppercase()));
            keys.push(None);
            section = r.section;
        }
        let e = entry(&r.key);
        let control = match e.map(|e| &e.kind) {
            Some(live::Kind::Bool(b)) => Control::Switch(b.get()),
            Some(&live::Kind::Number { value, min, max, .. }) => Control::Number((value.get() - min) / (max - min).max(f32::EPSILON)),
            // The egui menu's other rows (2026-12-07, plan UI-5).
            None if r.kind == Kind::Switch => Control::Switch(MudRows.get(&r.key).as_deref() == Some("on")),
            None => Control::Choice,
        };
        let values = match &r.kind {
            Kind::Choice(values) => values.clone(),
            _ => Vec::new(),
        };
        let dim = !matches!(MudRows.availability(&r.key), Availability::Shown);
        lines.push(Line::Row {
            label: r.label.clone(),
            value: MudRows.get(&r.key).unwrap_or_default(),
            values,
            control,
            dim,
            pending: false,
        });
        keys.push(Some(r.key.clone()));
    }
    let picked = if keys.get(picked).is_some_and(Option::is_some) { picked } else { input::wheel(&lines, 0, 0) };
    let row = keys.get(picked).and_then(Option::as_ref).and_then(|k| rows.iter().find(|r| &r.key == k));
    let (help_title, help_text) = match row {
        Some(r) => {
            let why = match MudRows.availability(&r.key) {
                Availability::Dimmed(why) => format!("\n\n{why}."),
                _ => String::new(),
            };
            (r.label.to_uppercase(), format!("{}{why}", r.help))
        }
        None => (String::new(), String::new()),
    };
    let view = View {
        chinese: false,
        title: "MUDSKIPPER".to_owned(),
        engine: "AMD engine".to_owned(),
        tabs: all.iter().map(|&t| tab_name(t).to_owned()).collect(),
        tab: tab.min(all.len() - 1),
        lines,
        picked,
        help_title,
        help_text,
        options: Vec::new(),
        choosing: None,
        notes: Vec::new(),
        foot_note: None,
        pad: false,
        ask_reset: false,
        see: 10,
        text: 1.0,
        words: Words {
            options: "Options".to_owned(),
            buttons: [('Y', "RESET TAB"), ('X', "RESET"), ('T', "TAB"), ('A', "SELECT"), ('B', "BACK")].map(|(k, w)| (w.to_owned(), k)),
            reset_title: "RESET?".to_owned(),
            reset_text: String::new(),
            yes: "YES".to_owned(),
            no: "NO".to_owned(),
            on: "On".to_owned(),
            off: "Off".to_owned(),
        },
    };
    (view, keys, picked)
}

/// Steps the row `key` one step (`right`: up), or switches it.
fn step(key: &str, right: bool) {
    if extra::is(key) {
        extra::step(key, right);
        return;
    }
    let Some(e) = entry(key) else { return };
    match e.kind {
        live::Kind::Bool(b) => {
            MudRows.set(key, if b.get() { "off" } else { "on" });
        }
        live::Kind::Number { value, min, max, decimals, .. } => {
            let s = 10f32.powi(-(decimals as i32));
            let to = ((value.get() / s).round() + if right { 1.0 } else { -1.0 }) * s;
            MudRows.set(key, &to.clamp(min, max).to_string());
        }
    }
}

/// The row `key`'s slider held at `at` (0 to 1): shown at once, kept only
/// when the mouse lets go (`done`), as the plan asks of number rows.
fn slide(key: &str, at: f32, done: bool) {
    let Some(e) = entry(key) else { return };
    if MudRows.fixed_by(key).is_some() {
        return;
    }
    if let live::Kind::Number { value, min, max, decimals, .. } = e.kind {
        let s = 10f32.powi(-(decimals as i32));
        let to = ((min + at * (max - min)) / s).round() * s;
        if done {
            MudRows.set(key, &to.clamp(min, max).to_string());
        } else {
            value.store_unkept(to.clamp(min, max));
        }
    }
}

/// The shared menu for this frame; false once closed (Esc, Back). The Tools
/// rows' actions go to `actions`, as the egui menu's do.
pub(crate) fn menu(ctx: &egui::Context, stats: &super::ui::Stats, actions: &mut Vec<super::ui::Action>) -> bool {
    extra::take_stats(stats);
    let mut guard = MENU.lock().unwrap_or_else(|e| e.into_inner());
    let m = guard.get_or_insert_with(Menu::default);
    let rows = MudRows.rows();
    let n_tabs = tabs(&rows).len().max(1);
    let (mut v, mut keys, picked) = view(&rows, m.tab, m.picked);
    m.picked = picked;
    let key_at = |keys: &[Option<String>], i: usize| keys.get(i).cloned().flatten();

    // Keys.
    let mut open = true;
    let (mut turn, mut move_by) = (0i32, 0i32);
    let (mut left, mut right, mut select, mut reset_row, mut reset_tab) = (false, false, false, false, false);
    ctx.input(|i| {
        use egui::Key;
        move_by += i32::from(i.key_pressed(Key::ArrowDown)) - i32::from(i.key_pressed(Key::ArrowUp));
        turn += i32::from(i.key_pressed(Key::E)) - i32::from(i.key_pressed(Key::Q));
        left |= i.key_pressed(Key::ArrowLeft);
        right |= i.key_pressed(Key::ArrowRight);
        // Larp's keys, as the foot buttons name them (2026-12-07).
        select |= i.key_pressed(Key::Enter);
        reset_row |= i.key_pressed(Key::Space);
        reset_tab |= i.key_pressed(Key::F);
        open &= !(i.key_pressed(Key::Escape) || i.key_pressed(Key::Backspace));
    });

    // The mouse, on the picture last painted (its pixels are the screen's).
    let ppp = ctx.pixels_per_point();
    let (pos, pressed, down, released, wheel) = ctx.input(|i| {
        (
            i.pointer.interact_pos().map(|p| (p.x * ppp, p.y * ppp)),
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.primary_released(),
            i.raw_scroll_delta.y,
        )
    });
    if let Some((x, y)) = pos {
        if wheel != 0.0 && m.hits.over_list(x, y) {
            move_by -= (wheel / 40.0).round().clamp(-5.0, 5.0) as i32;
            if move_by == 0 {
                move_by = if wheel > 0.0 { -1 } else { 1 };
            }
        }
        if let Some(line) = m.dragging {
            if let Hit::Track { line: l, at } = m.hits.at(x, y)
                && l == line
                && let Some(k) = key_at(&keys, line)
            {
                slide(&k, at, released);
            }
            if released || !down {
                if let Some(k) = key_at(&keys, line) {
                    let at = m.hits.tracks.iter().find(|(_, l)| *l == line).map(|(r, _)| ((x - r.x0) / (r.x1 - r.x0).max(1.0)).clamp(0.0, 1.0));
                    if let Some(at) = at {
                        slide(&k, at, true);
                    }
                }
                m.dragging = None;
            }
        } else if pressed {
            match m.hits.at(x, y) {
                Hit::Tab(t) => {
                    m.tab = t;
                    m.picked = 0;
                }
                Hit::Row(l) => {
                    m.picked = l;
                    // A switch, or an extra row's button (a cheat, a tool).
                    if matches!(v.lines.get(l), Some(Line::Row { control: Control::Switch(_), .. }))
                        || key_at(&keys, l).is_some_and(|k| extra::is(&k) && extra::place(&k).is_none())
                    {
                        select = true;
                    }
                }
                Hit::Arrow { line, right: r } => {
                    m.picked = line;
                    if let Some(k) = key_at(&keys, line) {
                        step(&k, r);
                    }
                }
                Hit::Track { line, at } => {
                    m.picked = line;
                    m.dragging = Some(line);
                    if let Some(k) = key_at(&keys, line) {
                        slide(&k, at, false);
                    }
                }
                Hit::Button(b) => match b {
                    0 => reset_tab = true,
                    1 => reset_row = true,
                    2 => turn += 1,
                    3 => select = true,
                    _ => open = false,
                },
                Hit::Nothing => {}
            }
        }
    }

    // What the keys and the mouse asked.
    if turn != 0 {
        m.tab = (m.tab as i32 + turn).rem_euclid(n_tabs as i32) as usize;
        m.picked = 0;
    }
    if move_by != 0 {
        m.picked = input::wheel(&v.lines, m.picked, move_by);
    }
    if let Some(k) = key_at(&keys, m.picked) {
        if left || right {
            step(&k, right);
        }
        if select && extra::is(&k) {
            extra::select(&k);
        } else if select && matches!(v.lines.get(m.picked), Some(Line::Row { control: Control::Switch(_), .. })) {
            step(&k, true);
        }
        if reset_row && let Some(e) = entry(&k) {
            e.reset();
        }
    }
    if reset_tab {
        for k in keys.iter().flatten() {
            if let Some(e) = entry(k) {
                e.reset();
            }
        }
    }
    (v, keys, m.picked) = view(&rows, m.tab, m.picked);
    let _ = &keys;

    // The picture: painted again only when what it shows or its size changed.
    let screen = ctx.content_rect();
    let size = [(screen.width() * ppp).round().max(64.0) as u32, (screen.height() * ppp).round().max(36.0) as u32];
    let stale = m.shown.as_ref().is_none_or(|(old, at)| *old != v || *at != size);
    if stale && let Some((w, h, px, hits)) = mudskipper_menu::paint::paint_hits(&v, size[0], size[1]) {
        let bytes: Vec<u8> = px.into_iter().flatten().collect();
        let image = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &bytes);
        match &mut m.texture {
            Some(t) => t.set(image, egui::TextureOptions::LINEAR),
            None => m.texture = Some(ctx.load_texture("mudskipper shared menu", image, egui::TextureOptions::LINEAR)),
        }
        m.hits = hits;
        m.shown = Some((v, size));
    }
    if let Some(t) = &m.texture {
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("mudskipper shared menu")))
            .image(t.id(), screen, uv, egui::Color32::WHITE);
    }
    if !open {
        m.dragging = None;
    }
    extra::take_actions(actions);
    open
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One menu for both engines by default; the egui one only when named
    /// (2026-12-07, the user's word).
    #[test]
    fn the_shared_menu_is_the_default_and_old_brings_back_the_egui_one() {
        assert!(choose(None));
        assert!(choose(Some("shared")));
        assert!(choose(Some("")));
        assert!(!choose(Some("old")));
        assert!(!choose(Some(" EGUI ")));
    }

    /// One frame of the menu at 1920x1080 points and `ppp` pixels a point,
    /// with `events`, as `host::panel` runs it.
    fn frame(ctx: &egui::Context, ppp: f32, events: Vec<egui::Event>) {
        let stats = crate::overlay::ui::Stats::default();
        let points = egui::vec2(1920.0, 1080.0);
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, points)),
            events,
            focused: true,
            max_texture_side: Some(8192),
            ..Default::default()
        };
        raw.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(ppp);
        let _ = ctx.run(raw, |ctx| {
            menu(ctx, &stats, &mut Vec::new());
        });
    }

    fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() }
    }

    /// A click switches a switch row and a drag moves a slider, at the
    /// overlay's sizes (2026-12-07: "the sliders and toggles dont work").
    #[test]
    fn clicks_switch_and_drags_slide() {
        let ppp = 1.5;
        let ctx = egui::Context::default();
        frame(&ctx, ppp, Vec::new());
        let shown = || {
            let g = MENU.lock().unwrap();
            let m = g.as_ref().unwrap();
            (m.hits.clone(), m.shown.as_ref().unwrap().0.clone())
        };
        let control = |v: &View, l: usize| match &v.lines[l] {
            Line::Row { control, .. } => *control,
            _ => Control::Choice,
        };
        let (hits, v) = shown();
        let free = |v: &View, l: usize| matches!(&v.lines[l], Line::Row { dim: false, .. });
        let (r, line) = hits.rows.iter().copied().find(|&(_, l)| free(&v, l) && matches!(control(&v, l), Control::Switch(_))).expect("a switch row");
        let at = egui::pos2((r.x0 + r.x1) / 2.0 / ppp, (r.y0 + r.y1) / 2.0 / ppp);
        frame(&ctx, ppp, vec![egui::Event::PointerMoved(at)]);
        frame(&ctx, ppp, vec![button(at, true)]);
        frame(&ctx, ppp, vec![button(at, false)]);
        let (hits, after) = shown();
        assert_ne!(control(&v, line), control(&after, line), "the click did not switch the row");
        let (r, line) = hits.tracks.iter().copied().find(|&(_, l)| free(&after, l) && matches!(control(&after, l), Control::Number(n) if n < 0.99)).expect("a slider");
        let (from, to) = (egui::pos2((r.x0 + 2.0) / ppp, (r.y0 + r.y1) / 2.0 / ppp), egui::pos2((r.x1 - 2.0) / ppp, (r.y0 + r.y1) / 2.0 / ppp));
        frame(&ctx, ppp, vec![egui::Event::PointerMoved(from)]);
        frame(&ctx, ppp, vec![button(from, true)]);
        frame(&ctx, ppp, vec![egui::Event::PointerMoved(to)]);
        frame(&ctx, ppp, vec![button(to, false)]);
        frame(&ctx, ppp, Vec::new());
        let (_, slid) = shown();
        assert!(matches!(control(&slid, line), Control::Number(n) if n > 0.9), "the drag did not move the slider {:?}", match &slid.lines[line] { Line::Row { label, value, .. } => format!("{label}={value}"), _ => String::new() });
        // Back as they were for the other tests.
        for e in live::entries() {
            e.reset();
        }
    }

    /// Frame generation heads the Frames tab (the user's word, 2026-12-07).
    #[test]
    fn frame_generation_heads_the_frames_tab() {
        let rows = MudRows.rows();
        let frames = tabs(&rows).iter().position(|&t| t == Tab::Frames).unwrap();
        let (v, keys, _) = view(&rows, frames, 0);
        assert!(matches!(&v.lines[0], Line::Heading(h) if h == "FRAME GENERATION"));
        let first = keys[1].as_deref().unwrap();
        assert_eq!(entry(first).unwrap().label, "Frame generation");
    }

    #[test]
    fn the_launchers_settings_are_read_by_name() {
        assert_eq!(launcher_set(Some("MUD_HDR, mud_ambient,,")), ["MUD_HDR", "MUD_AMBIENT"]);
        assert!(launcher_set(None).is_empty());
    }

    #[test]
    fn every_live_setting_is_a_row_on_a_tab() {
        let rows = MudRows.rows();
        let live_rows: Vec<&Row> = rows.iter().filter(|r| !extra::is(&r.key)).collect();
        assert_eq!(live_rows.len(), live::entries().len());
        assert!(live_rows.iter().all(|r| r.tab != Tab::Tools), "a group without its tab");
        let shown = tabs(&rows);
        assert!(shown.contains(&Tab::Lighting) && shown.contains(&Tab::Frames));
    }

    /// A picture of the Lighting tab in `MUD_MENU_SHOT` (a .ppm file), to look
    /// at beside larp's `LARP_MENU_SHOT` (2026-12-07, plan UI-5).
    #[test]
    #[ignore = "writes a picture; run with MUD_MENU_SHOT"]
    fn menu_picture() {
        let Some(path) = std::env::var_os("MUD_MENU_SHOT") else { return };
        let rows = MudRows.rows();
        let lighting = tabs(&rows).iter().position(|&t| t == Tab::Lighting).unwrap();
        let (v, _, _) = view(&rows, lighting, 0);
        let (w, h, px, hits) = mudskipper_menu::paint::paint_hits(&v, 1920, 1080).unwrap();
        assert!(!hits.rows.is_empty() && !hits.tabs.is_empty());
        let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
        for p in px {
            ppm.extend_from_slice(&p[..3]);
        }
        std::fs::write(path, ppm).unwrap();
    }

    #[test]
    fn a_view_picks_a_row_and_names_it() {
        let rows = MudRows.rows();
        let (v, keys, picked) = view(&rows, 0, 0);
        assert!(keys[picked].is_some());
        assert!(matches!(v.lines[picked], Line::Row { .. }));
        assert!(!v.help_title.is_empty());
    }

    /// The egui menu's other rows are there (2026-12-07, plan UI-5): the
    /// language with every catalog, the FSR pickers, the cheats, the tools.
    #[test]
    fn the_egui_menus_other_rows_are_rows() {
        let rows = MudRows.rows();
        let find = |key: &str| rows.iter().find(|r| r.key == key).unwrap_or_else(|| panic!("{key}"));
        assert!(matches!(&find("*language").kind, Kind::Choice(v) if v.len() == 1 + mudskipper_core::i18n::count()));
        assert_eq!(find("*fsr_profile").tab, Tab::Upscaling);
        assert_eq!(find("*fsr_version").tab, Tab::Upscaling);
        for key in ["*cheat.god", "*cheat.heal", "*cheat.time", "*cheat.spawn"] {
            assert_eq!(find(key).tab, Tab::Cheats);
        }
        for key in ["*tool.counters", "*tool.vram", "*tool.recording", "*tool.pipelines"] {
            assert_eq!(find(key).tab, Tab::Tools);
            assert!(extra::get(key).is_some_and(|b| !b.is_empty()), "{key}");
        }
        // The hour row steps around its four hours.
        let first = extra::get("*cheat.time");
        for _ in 0..4 {
            extra::step("*cheat.time", true);
        }
        assert_eq!(extra::get("*cheat.time"), first);
    }
}
// ------------------------------------------------------- the egui menu's rows

/// The rows beyond the live settings (2026-12-07, plan UI-5): the egui
/// menu's language, upscaler and FSR version pickers, the Cheats tab, the
/// Tools tab's buttons and the Performance tab's figures, so the shared menu
/// has every row the egui one has. Their keys start with `*`.
mod extra {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    use mudskipper_core::i18n;
    use mudskipper_menu::rows::{Availability, Effect, Kind, Row, Tab};

    use crate::overlay::feed::{self, CHEAT_VEHICLES, Cheat};
    use crate::overlay::lang::t;
    use crate::overlay::ui::{Action, FSR_PROFILES, FSR_VERSIONS, Stats};

    /// The cheats run by Enter or a click, by key.
    const CHEAT_ACTIONS: [(&str, Cheat); 7] = [
        ("*cheat.heal", Cheat::Heal),
        ("*cheat.cash", Cheat::AddCash),
        ("*cheat.clear_wanted", Cheat::ClearWanted),
        ("*cheat.wanted_up", Cheat::WantedUp),
        ("*cheat.wanted_down", Cheat::WantedDown),
        ("*cheat.repair", Cheat::RepairVehicle),
        ("*cheat.weather", Cheat::NextWeather),
    ];

    /// The hours the time-of-day row offers, as the egui menu's buttons.
    const HOURS: [(u8, &str); 4] = [(6, "06:00"), (12, "12:00"), (19, "19:00"), (0, "00:00")];

    /// The Tools tab's buttons, by key: the action and its words.
    const TOOLS: [(&str, Action, &str); 4] = [
        ("*tool.counters", Action::DumpCounters, "counters"),
        ("*tool.vram", Action::LogVideoMemory, "vram"),
        ("*tool.recording", Action::Recording, "recording"),
        ("*tool.pipelines", Action::SavePipelines, "pipelines"),
    ];

    /// The hour and the vehicle picked on their rows (taken by Enter).
    static HOUR: AtomicUsize = AtomicUsize::new(0);
    static VEHICLE: AtomicUsize = AtomicUsize::new(0);

    /// The Performance figures of the last frame the menu was drawn on.
    static FIGURES: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

    /// The Tools tab's actions asked for since the menu last handed them on.
    static ASKED: Mutex<Vec<Action>> = Mutex::new(Vec::new());

    /// The figures from `s` (the egui menu's four tiles and the card's share).
    pub(super) fn take_stats(s: &Stats) {
        let (fps, generated) = crate::overlay::ui::shown_rate(s);
        let [time, p90, low] = crate::overlay::ui::stat_labels(generated.is_some());
        let first = if generated.is_some() { t("menu.perf.presented") } else { t("menu.perf.frame_rate") };
        let rate = if generated.is_some() { fps } else { s.fps };
        *FIGURES.lock().unwrap_or_else(|e| e.into_inner()) = vec![
            (first.to_owned(), format!("{rate:.0} fps")),
            (time.to_owned(), format!("{:.1} ms", s.frame_ms)),
            (p90.to_owned(), format!("{:.0} ms", s.p90_ms)),
            (low.to_owned(), format!("{:.0} fps", s.low1_fps)),
            (t("menu.hud.gpu_busy").to_owned(), format!("{:.0}% · {:.1} ms", s.card_busy, s.card_ms)),
        ];
    }

    /// The actions the Tools rows asked for, handed on to the overlay.
    pub(super) fn take_actions(into: &mut Vec<Action>) {
        into.append(&mut ASKED.lock().unwrap_or_else(|e| e.into_inner()));
    }

    // A row's eight parts, as the shared table has them.
    #[allow(clippy::too_many_arguments)]
    fn row(key: &str, tab: Tab, section: &'static str, label: &str, help: &str, kind: Kind, default: &str, effect: Effect) -> Row {
        Row {
            key: key.to_owned(),
            tab,
            section,
            label: label.to_owned(),
            help: help.to_owned(),
            kind,
            default: default.to_owned(),
            effect,
        }
    }

    fn languages() -> Vec<String> {
        let auto = crate::overlay::lang::tf("language.auto", &[&i18n::language_name(i18n::system_language()).unwrap_or("English")]);
        std::iter::once(auto).chain(i18n::languages().map(|(_, name)| name.to_owned())).collect()
    }

    fn fsr_next() -> (String, String) {
        crate::overlay::ui::fsr_next(
            crate::overlay::saved("fsr_profile").as_deref(),
            crate::overlay::saved("fsr_version").as_deref(),
        )
    }

    /// Every extra row, in the egui menu's order.
    pub(super) fn rows() -> Vec<Row> {
        let mut out = vec![
            row(
                "*language",
                Tab::Display,
                "Display",
                t("language.row.label"),
                t("language.row.about"),
                Kind::Choice(languages()),
                &languages()[0],
                Effect::Now,
            ),
            row(
                "*fsr_profile",
                Tab::Upscaling,
                "Upscaling",
                t("menu.fsr.label"),
                t("menu.fsr.about"),
                Kind::Choice(FSR_PROFILES.iter().map(|(_, k)| t(k).to_owned()).collect()),
                t(FSR_PROFILES[0].1),
                Effect::NextStart,
            ),
            row(
                "*fsr_version",
                Tab::Upscaling,
                "Upscaling",
                t("menu.fsr_version.label"),
                t("menu.fsr_version.about"),
                Kind::Choice(FSR_VERSIONS.iter().map(|(_, k)| t(k).to_owned()).collect()),
                t(FSR_VERSIONS[0].1),
                Effect::Now,
            ),
        ];
        let player = t("menu.section.player");
        out.push(row(
            "*cheat.god",
            Tab::Cheats,
            player,
            crate::overlay::lang::cheat_label(Cheat::GodMode(false)),
            crate::overlay::lang::cheat_about(Cheat::GodMode(false)),
            Kind::Switch,
            "off",
            Effect::Now,
        ));
        for (key, cheat) in CHEAT_ACTIONS {
            let section = match cheat {
                Cheat::Heal | Cheat::AddCash => player,
                Cheat::ClearWanted | Cheat::WantedUp | Cheat::WantedDown => t("menu.section.wanted"),
                _ => t("menu.section.world"),
            };
            let label = crate::overlay::lang::cheat_label(cheat);
            out.push(row(key, Tab::Cheats, section, label, crate::overlay::lang::cheat_about(cheat), Kind::Choice(vec![label.to_owned()]), label, Effect::Now));
        }
        out.push(row(
            "*cheat.time",
            Tab::Cheats,
            t("menu.section.world"),
            t("cheat.set_hour.label"),
            crate::overlay::lang::cheat_about(Cheat::SetHour(0)),
            Kind::Choice(HOURS.iter().map(|(_, h)| (*h).to_owned()).collect()),
            HOURS[0].1,
            Effect::Now,
        ));
        out.push(row(
            "*cheat.spawn",
            Tab::Cheats,
            t("menu.section.spawn"),
            t("menu.cheats.spawn_title"),
            crate::overlay::lang::cheat_about(Cheat::SpawnVehicle(0)),
            Kind::Choice(CHEAT_VEHICLES.iter().map(|(_, v)| (*v).to_owned()).collect()),
            CHEAT_VEHICLES[0].1,
            Effect::Now,
        ));
        for (key, _, words) in TOOLS {
            let section = match words {
                "recording" => t("menu.section.recording"),
                "pipelines" => t("menu.section.caches"),
                _ => t("menu.section.telemetry"),
            };
            let (label, about) = tool_words(words);
            out.push(row(key, Tab::Tools, section, label, about, Kind::Choice(vec![tool_button(words)]), "", Effect::Now));
        }
        for (i, (label, _)) in FIGURES.lock().unwrap_or_else(|e| e.into_inner()).iter().enumerate() {
            out.push(row(&format!("*perf.{i}"), Tab::Performance, "Performance", label, "", Kind::Readout, "", Effect::Now));
        }
        out
    }

    fn tool_words(words: &str) -> (&'static str, &'static str) {
        match words {
            "counters" => (t("menu.tool.counters.label"), t("menu.tool.counters.about")),
            "vram" => (t("menu.tool.vram.label"), t("menu.tool.vram.about")),
            "recording" => (t("menu.tool.recording.label"), t("menu.tool.recording.about")),
            _ => (t("menu.tool.pipelines.label"), t("menu.tool.pipelines.about")),
        }
    }

    fn tool_button(words: &str) -> String {
        match words {
            "counters" => t("menu.tool.counters.button"),
            "vram" => t("menu.tool.vram.button"),
            "recording" if crate::overlay::record::recording() => t("menu.tool.recording.stop"),
            "recording" => t("menu.tool.recording.start"),
            _ => t("menu.tool.pipelines.button"),
        }
        .to_owned()
    }

    /// Whether `key` is one of these rows.
    pub(super) fn is(key: &str) -> bool {
        key.starts_with('*')
    }

    /// The row's value as shown.
    pub(super) fn get(key: &str) -> Option<String> {
        Some(match key {
            "*language" => languages()[crate::live::LANGUAGE.get().map_or(0, |n| n + 1)].clone(),
            "*fsr_profile" => {
                let p = fsr_next().0;
                t(FSR_PROFILES.iter().find(|(k, _)| *k == p).map_or(FSR_PROFILES[0].1, |(_, w)| w)).to_owned()
            }
            "*fsr_version" => {
                let v = fsr_next().1;
                t(FSR_VERSIONS.iter().find(|(k, _)| *k == v).map_or(FSR_VERSIONS[0].1, |(_, w)| w)).to_owned()
            }
            "*cheat.god" => if feed::god_mode() { "on" } else { "off" }.to_owned(),
            "*cheat.time" => HOURS[HOUR.load(Relaxed) % HOURS.len()].1.to_owned(),
            "*cheat.spawn" => CHEAT_VEHICLES[VEHICLE.load(Relaxed) % CHEAT_VEHICLES.len()].1.to_owned(),
            k if k.starts_with("*cheat.") => CHEAT_ACTIONS.iter().find(|(c, _)| *c == k).map(|(_, c)| crate::overlay::lang::cheat_label(*c).to_owned())?,
            k if k.starts_with("*tool.") => TOOLS.iter().find(|(c, _, _)| *c == k).map(|(_, _, w)| tool_button(w))?,
            k if k.starts_with("*perf.") => {
                let i: usize = k["*perf.".len()..].parse().ok()?;
                FIGURES.lock().unwrap_or_else(|e| e.into_inner()).get(i)?.1.clone()
            }
            _ => return None,
        })
    }

    /// Where the row's value is among its values, and how many there are.
    pub(super) fn place(key: &str) -> Option<(usize, usize)> {
        Some(match key {
            "*language" => (crate::live::LANGUAGE.get().map_or(0, |n| n + 1), 1 + i18n::count()),
            "*fsr_profile" => {
                let p = fsr_next().0;
                (FSR_PROFILES.iter().position(|(k, _)| *k == p).unwrap_or(0), FSR_PROFILES.len())
            }
            "*fsr_version" => {
                let v = fsr_next().1;
                (FSR_VERSIONS.iter().position(|(k, _)| *k == v).unwrap_or(0), FSR_VERSIONS.len())
            }
            "*cheat.time" => (HOUR.load(Relaxed) % HOURS.len(), HOURS.len()),
            "*cheat.spawn" => (VEHICLE.load(Relaxed) % CHEAT_VEHICLES.len(), CHEAT_VEHICLES.len()),
            _ => return None,
        })
    }

    /// Whether the row is shown, dimmed (with why) or hidden.
    pub(super) fn availability(key: &str) -> Availability {
        if key.starts_with("*cheat.") {
            if !crate::live::CHEATS.get() {
                return Availability::Hidden;
            }
            let cheats = feed::cheats();
            let Some(each) = cheats.each.as_ref() else { return Availability::Dimmed(t("menu.cheats.verifying").to_owned()) };
            let kind = match key {
                "*cheat.god" => Cheat::GodMode(false),
                "*cheat.time" => Cheat::SetHour(0),
                "*cheat.spawn" => Cheat::SpawnVehicle(0),
                k => CHEAT_ACTIONS.iter().find(|(c, _)| *c == k).map_or(Cheat::Heal, |(_, c)| *c),
            };
            return match each.iter().find(|e| e.0 == kind).map(|e| e.1.clone()) {
                Some(Ok(())) => Availability::Shown,
                Some(Err(why)) => Availability::Dimmed(why),
                None => Availability::Dimmed(t("menu.cheats.not_checked").to_owned()),
            };
        }
        if key == "*fsr_version" && std::env::var_os("MUD_FSR_VERSION").is_some() {
            return Availability::Dimmed("Fixed by MUD_FSR_VERSION".to_owned());
        }
        Availability::Shown
    }

    /// The row moved one step (`right`: on); actions are run by [`select`].
    pub(super) fn step(key: &str, right: bool) {
        let next = |at: usize, n: usize| (at as i32 + if right { 1 } else { -1 }).rem_euclid(n.max(1) as i32) as usize;
        match key {
            "*language" => {
                let (at, n) = place(key).unwrap_or((0, 1));
                crate::live::LANGUAGE.set(next(at, n).checked_sub(1));
            }
            "*fsr_profile" | "*fsr_version" => {
                if !matches!(availability(key), Availability::Shown) {
                    return;
                }
                let (profile, version) = fsr_next();
                let (at, n) = place(key).unwrap_or((0, 1));
                let to = next(at, n);
                if key == "*fsr_profile" {
                    let picked = FSR_PROFILES[to].0;
                    crate::overlay::save("fsr_profile", picked);
                    if picked != profile && crate::upscale_live::ask_profile(picked) {
                        tracing::info!("menu: FSR profile {picked} asked while the game runs (MUD_LIVE_UPSCALER)");
                    }
                    tracing::info!("menu: FSR for the next start = {picked} (version {version})");
                } else {
                    let picked = FSR_VERSIONS[to].0;
                    crate::overlay::save("fsr_version", picked);
                    if picked != version {
                        crate::overlay::choose_fsr_version(picked);
                    }
                    tracing::info!("menu: FSR for the next start = {profile} (version {picked})");
                }
            }
            "*cheat.time" => HOUR.store(next(HOUR.load(Relaxed), HOURS.len()), Relaxed),
            "*cheat.spawn" => VEHICLE.store(next(VEHICLE.load(Relaxed), CHEAT_VEHICLES.len()), Relaxed),
            "*cheat.god" => select(key),
            _ => {}
        }
    }

    /// Enter or a click on the row: a cheat or a tool run, the hour or the
    /// vehicle picked taken, god mode switched.
    pub(super) fn select(key: &str) {
        if !matches!(availability(key), Availability::Shown) {
            return;
        }
        match key {
            "*cheat.god" => feed::request_cheat(Cheat::GodMode(!feed::god_mode())),
            "*cheat.time" => feed::request_cheat(Cheat::SetHour(HOURS[HOUR.load(Relaxed) % HOURS.len()].0)),
            "*cheat.spawn" => feed::request_cheat(Cheat::SpawnVehicle((VEHICLE.load(Relaxed) % CHEAT_VEHICLES.len()) as u8)),
            k if k.starts_with("*cheat.") => {
                if let Some((_, c)) = CHEAT_ACTIONS.iter().find(|(c, _)| *c == k) {
                    feed::request_cheat(*c);
                }
            }
            k if k.starts_with("*tool.") => {
                match TOOLS.iter().find(|(c, _, _)| *c == k) {
                    // The recording is started and stopped here, as the
                    // egui menu's Tools tab does.
                    Some((_, Action::Recording, _)) => crate::overlay::record::toggle(),
                    Some((_, action, _)) => ASKED.lock().unwrap_or_else(|e| e.into_inner()).push(*action),
                    None => {}
                }
            }
            _ => {}
        }
    }
}
