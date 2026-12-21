//! 2026-12-17. Settings shared by the two launch paths. Profiles contain
//! graphics values only. A profile can never target a path, load an
//! extension, queue save changes or inject free-form launch overrides.
use super::super::cmac;
use super::*;
use kit::{INK, mix, with_alpha};
use std::cell::RefCell;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::result::Result::Ok;
use std::sync::atomic::AtomicBool;

pub(super) static MINIMISE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(super) enum Action {
    Pick(usize),
    Create,
    Rename,
    /// A saved profile's file deleted, after a yes (2026-12-20).
    Delete,
    Import,
    Export,
    Rebuild,
    /// 2026-12-18, the Settings page's own (`settings::page_act`): a group
    /// opened or closed, a value chosen, set back to its default (one, a
    /// group's, all), the "changed" filter, the profile menu, the desktop
    /// shortcut.
    Open(settings::Group),
    Choose(settings::Id, u16),
    Reset(settings::Id),
    ResetGroup(settings::Group),
    ResetAll,
    Changed,
    Menu,
    Shortcut,
    /// 2026-12-19, vodka 0.8.0's transactional Undo: puts back what the
    /// last preset or console profile changed.
    Undo,
    /// "Trim to fit" under the video memory bar (2026-12-19, vodka 0.8.0).
    Trim,
}

/// The presets, then Custom ([`CUSTOM`]); saved profiles follow.
/// Max FPS first since 2026-12-19 (vodka 0.8.0's four presets).
const CHOICES: [&str; 6] = [
    "CMAC",
    "launcher.preset.max_fps",
    "launcher.settings.tab.performance",
    "menu.choice.balanced",
    "look.tab.quality",
    "menu.choice.custom",
];
/// The place of Custom in [`CHOICES`]: the presets are before it, the
/// saved profiles after it.
const CUSTOM: usize = CHOICES.len() - 1;

/// The PS5 Pro console profile (2026-12-19, vodka 0.8.0's `proDetail`,
/// launcher/src/graphics-presets.ts, adapted from recompdev/tequila v0.3.0
/// and LMB v0.6.3, skuza-oss/vodka, GPL-3.0-or-later): the Series X with
/// these of the title's own levels, handed to cmac's `settings.ini` as the
/// Experimental group's are (`ini.<key>`). By cmac's names for vodka's keys;
/// where cmac plays only.
pub(super) const PRO: [(&str, &str); 45] = [
    ("bvh_quality", "ultra"),
    ("rt_directional_shadows", "low"),
    ("rt_lod_light_shadows", "on"),
    ("rt_dynamic_shadows", "on"),
    ("global_illumination_quality", "high"),
    ("reflection_quality", "high"),
    ("mirror_quality", "high"),
    ("directional_shadow_quality", "high"),
    ("local_shadow_quality", "high"),
    ("shadow_soft_shadows", "high"),
    ("directional_screen_space_shadow_quality", "2"),
    ("lighting_quality", "high"),
    ("particle_quality", "high"),
    ("subsurface_scatter_quality", "high"),
    ("tessellation", "high"),
    ("texture_quality", "high"),
    ("volumetrics_quality", "medium"),
    ("water_quality", "high"),
    ("async_compute_enabled", "on"),
    ("damage_models_enabled", "on"),
    ("decal_quality", "high"),
    ("deepsurface_quality", "high"),
    ("fur_display_quality", "high"),
    ("hair_gpu_memory_budget", "high"),
    ("hair_simulation_quality", "high"),
    ("texture_streaming_quality", "medium"),
    ("people_texture_limit", "high"),
    ("people_props_texture_limit", "high"),
    ("pom_quality", "high"),
    ("shadow_alpha_shadow_quality", "high"),
    ("shadow_alpha_tinted_shadows", "on"),
    ("shadow_grass_shadows", "high"),
    ("shadow_long_shadows", "on"),
    ("shadow_particle_shadows", "on"),
    ("tree_tessellation_enabled", "off"),
    ("vehicle_texture_limit", "ultra"),
    ("vehicle_hd_count", "2"),
    ("volumetrics_lighting_quality", "medium"),
    ("volumetrics_raymarch_resolution_unclamped", "on"),
    ("water_lighting_quality", "high"),
    ("water_simulation_quality", "high"),
    ("water_surface_wave_sim_quality", "high"),
    ("weapon_texture_limit", "medium"),
    ("map_msaa", "on"),
    ("vrs_enabled", "on"),
];

fn pro_key(key: &str) -> String {
    format!("{}{key}", cmac::experimental::PREFIX)
}

/// Whether the PS5 Pro profile is in use: the Series X where cmac plays
/// with most of [`PRO`]'s levels (vodka's majority: a Pro with a level or
/// two changed by hand is still the Pro).
pub(super) fn pro_active(c: &Choices) -> bool {
    !c.series_s && cmac::chosen(c) && PRO.iter().filter(|(k, v)| extra(c, &pro_key(k)) == Some(*v)).count() * 2 > PRO.len()
}

/// The Console row's choice `at`: Series X, Series S, or (where cmac plays)
/// PS5 Pro. Leaving the Pro sets back those of its levels still at the
/// Pro's values; any changed by hand stay.
pub(super) fn console(c: &mut Choices, at: usize) {
    let was = pro_active(c);
    c.series_s = at == 1;
    if at == 2 && cmac::chosen(c) {
        for (k, v) in PRO {
            set(c, &pro_key(k), v);
        }
    } else if was {
        for (k, v) in PRO {
            if extra(c, &pro_key(k)) == Some(v) {
                set(c, &pro_key(k), "");
            }
        }
    }
}

// 2026-12-17. Typed entries have the same precedence as the Advanced box.
// Preserve everything unrelated, even entries this launcher cannot parse.
pub(super) fn extra<'a>(c: &'a Choices, key: &str) -> Option<&'a str> {
    c.extra
        .split([';', '\n'])
        .rev()
        .filter_map(|s| s.split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case(key))
        .map(|(_, v)| v.trim())
}
pub(super) fn set(c: &mut Choices, key: &str, value: &str) {
    let mut parts: Vec<String> = c
        .extra
        .split([';', '\n'])
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && !s
                    .split_once('=')
                    .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key))
        })
        .map(str::to_owned)
        .collect();
    if !value.is_empty() {
        parts.push(format!("{key}={value}"))
    }
    c.extra = parts.join("; ");
}

// The four presets as vodka v0.8.1 has them (launcher/src/graphics-presets.ts
// `profiles` and `graphicsPresets`, skuza-oss/vodka, GPL-3.0-or-later; the
// owner, 2026-12-19: "everything that they have, I want you to make sure it's
// copied over"): Max FPS, Performance, Balanced and Quality set the upscaler's
// mode (Performance, Balanced, Quality, Quality), the draw distance (50, 70,
// 80, 100%), crowds and traffic (40, 50, 75, 100%), textures a level down on
// Max FPS alone, and frame generation 2x. Like vodka's, they leave the console
// profile to its own row. On Mudskipper's engine, which has no draw distance or
// densities, Max FPS takes the game's Medium levels.
/// The CMAC profile (2026-12-20, the owner: "the current settings that are in my
/// launcher, make them default and make it a default profile called CMAC"): the
/// owner's settings of that evening, first of the presets and the launcher's
/// defaults ([`crate::launcher::choices::CMAC_EXTRA`]).
pub(super) fn cmac_profile(c: &mut Choices) {
    c.fsr = 1;
    c.framegen = false;
    c.framegen_times = 2;
    c.dlss = c.maker == Maker::NvidiaRtx;
    c.reflex = 1;
    c.ray_tracing = true;
    c.rt_level = 2;
    c.draw = 0;
    c.graphics = super::super::choices::CONSOLE_GRAPHICS;
    for part in super::super::choices::CMAC_EXTRA.split("; ") {
        if let Some((k, v)) = part.split_once('=') {
            set(c, k, v);
        }
    }
}

/// The preset `index` of [`CHOICES`]: CMAC first, then vodka's four.
fn preset(c: &mut Choices, index: usize) {
    if index == 0 {
        cmac_profile(c);
    } else {
        vodka_preset(c, index - 1);
    }
}

fn vodka_preset(c: &mut Choices, index: usize) {
    let nv = cmac::chosen(c);
    let index = index.min(3);
    c.fsr = [3, 2, 1, 1][index];
    c.framegen = true;
    c.framegen_times = 2;
    c.dlss = c.maker == Maker::NvidiaRtx;
    if c.dlss {
        c.reflex = 1;
    }
    if nv {
        for (name, values) in [
            ("CMAC_TEXTURE_DETAIL", ["1", "", "", ""]),
            ("CMAC_DRAW_SCALE", ["0.5", "0.7", "0.8", ""]),
            ("CMAC_CROWD_DENSITY", ["0.4", "0.5", "0.75", ""]),
            ("CMAC_TRAFFIC_DENSITY", ["0.4", "0.5", "0.75", ""]),
        ] {
            set(c, name, values[index]);
        }
    } else if index == 0 {
        c.graphics = 1;
    }
}
fn options(key: &str) -> &'static [&'static str] {
    match key {
        "CMAC_TEXTURE_DETAIL" => &["", "0", "1", "2"],
        // (Max FPS's values last, 2026-12-19: a saved profile keeps the
        // place of each value it has.)
        // (Settings' added steps after those, 2026-12-19, for the same reason.)
        "CMAC_DRAW_SCALE" => &["", "0.8", "1", "1.25", "0.5", "0.7", "0.2", "0.3", "0.4", "0.6", "0.9", "1.5"],
        "CMAC_TRAFFIC_DENSITY" | "CMAC_CROWD_DENSITY" => &["", "0.65", "1", "0.4", "0.5", "0.75", "0", "0.1", "0.25", "0.85", "1.25", "1.5"],
        "CMAC_MOTION_BLUR" => &["", "0", "1", "default"],
        "CMAC_DLSS_PRESET" => &["", "K", "L", "M", "J", "E", "D", "C", "B", "A"],
        "CMAC_DS_LIGHTBAR" => &["", "off", "blue", "red", "amber", "magenta", "white", "dynamic"],
        "MUD_DS_LIGHTBAR" => &["", "000000", "0000ff", "red", "amber", "magenta", "white"],
        "CMAC_DS_TRIGGER_STRENGTH" => &["", "strong", "medium", "weak", "off"],
        "MUD_PROMPTS" => &["", "playstation", "xbox"],
        "CMAC_PROMPTS" => &["", "playstation", "xbox", "keys"],
        "CMAC_GAME_LANGUAGE" => &[
            "", "en", "de", "es", "fr", "pl", "pt-BR", "tr", "zh-CN", "zh-TW", "it", "ru",
        ],
        _ => &["", "0", "1"],
    }
}

const KEYS: [&str; 9] = [
    "CMAC_TEXTURE_DETAIL",
    "CMAC_DRAW_SCALE",
    "CMAC_CROWD_DENSITY",
    "CMAC_TRAFFIC_DENSITY",
    "CMAC_MOTION_BLUR",
    "CMAC_DEPTH_OF_FIELD",
    "CMAC_DLSS_PRESET",
    "CMAC_VSYNC",
    "CMAC_AIM_VIGNETTE",
];

fn index(c: &Choices, key: &str) -> usize {
    options(key)
        .iter()
        .position(|v| Some(*v) == extra(c, key))
        .unwrap_or_default()
}

#[derive(Clone, Eq, PartialEq, Debug)]
struct Picture {
    fields: [usize; 14],
    overrides: [usize; 9],
    cap: String,
}

impl Picture {
    fn capture(c: &Choices) -> Picture {
        Picture {
            fields: [
                c.series_s as _,
                c.fsr,
                c.fsr4 as _,
                c.dlss as _,
                c.framegen as _,
                c.framegen_times as _,
                c.reflex,
                c.output,
                c.sharpen,
                c.borderless as _,
                c.ray_tracing as _,
                c.rt_level,
                c.graphics,
                c.antilag as _,
            ],
            overrides: KEYS.map(|k| index(c, k)),
            cap: c.cap.clone(),
        }
    }

    fn apply(&self, c: &mut Choices) {
        let [
            series,
            fsr,
            fsr4,
            dlss,
            fg,
            times,
            reflex,
            output,
            sharp,
            borderless,
            rt,
            level,
            graphics,
            anti,
        ] = self.fields;
        c.series_s = series != 0;
        c.fsr = if fsr < profiles_for(c) { fsr } else { 1 };
        c.fsr4 = fsr4 != 0 && c.maker == Maker::Amd;
        c.dlss = dlss != 0 && c.maker == Maker::NvidiaRtx;
        c.framegen = fg != 0;
        c.framegen_times = times as u8;
        c.reflex = reflex;
        c.output = output;
        c.sharpen = sharp;
        c.borderless = borderless != 0;
        c.ray_tracing = rt != 0;
        c.rt_level = level;
        c.graphics = graphics;
        c.antilag = anti != 0;
        c.cap.clone_from(&self.cap);
        if cmac::chosen(c) {
            for (key, n) in KEYS.into_iter().zip(self.overrides) {
                set(c, key, options(key)[n]);
            }
        }
    }

    fn encode(&self, name: &str) -> String {
        let numbers = self
            .fields
            .iter()
            .chain(&self.overrides)
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        format!("Mudskipper graphics 1\n{name}\n{numbers}\n{}\n", self.cap)
    }

    fn decode(text: &str) -> Option<(String, Self)> {
        let mut lines = text.lines();
        if lines.next()? != "Mudskipper graphics 1" {
            return None;
        }
        let name = lines.next()?.trim();
        if name.is_empty() || name.chars().count() > 32 || name.chars().any(char::is_control) {
            return None;
        }
        let numbers = lines
            .next()?
            .split_ascii_whitespace()
            .map(str::parse::<usize>)
            .collect::<std::result::Result<Vec<_>, _>>()
            .ok()?;
        let cap = lines.next()?;
        if cap.len() > 16
            || !cap.chars().all(|c| c.is_ascii_digit() || c == '.')
            || !(0.0..=1000.).contains(&cap.parse::<f64>().ok()?)
            || lines.next().is_some()
        {
            return None;
        }
        let bounds = [
            2,
            PROFILES.len(),
            2,
            2,
            2,
            5,
            REFLEX.len(),
            OUTPUTS.len(),
            SHARPEN.len(),
            2,
            2,
            RT_LEVELS.len(),
            GRAPHICS.len(),
            2,
        ];
        if numbers.len() != bounds.len() + KEYS.len()
            || numbers[5] < 2
            || numbers
                .iter()
                .zip(bounds.into_iter().chain(KEYS.map(|k| options(k).len())))
                .any(|(n, max)| *n >= max)
        {
            return None;
        }
        Some((
            name.to_owned(),
            Self {
                fields: numbers[..14].try_into().ok()?,
                overrides: numbers[14..].try_into().ok()?,
                cap: cap.to_owned(),
            },
        ))
    }
}

struct Named {
    path: PathBuf,
    name: String,
    picture: Picture,
}
/// What a preset or the console profile changed, as it was before: the
/// picture's fields and the PS5 Pro's levels (vodka 0.8.0's `presetUndo`:
/// only what that action owns).
struct Undo {
    picture: Picture,
    pro: Vec<String>,
}

impl Undo {
    fn capture(c: &Choices) -> Undo {
        Undo { picture: Picture::capture(c), pro: PRO.iter().map(|(k, _)| extra(c, &pro_key(k)).unwrap_or("").to_owned()).collect() }
    }

    fn apply(&self, c: &mut Choices) {
        self.picture.apply(c);
        for ((k, _), v) in PRO.iter().zip(&self.pro) {
            set(c, &pro_key(k), v);
        }
    }
}

#[derive(Default)]
struct List {
    saved: Vec<Named>,
    custom: Option<Picture>,
    active: Option<(usize, Picture)>,
    undo: Option<Undo>,
}

/// Keeps what `c` is now, for Undo, before a preset or the console profile
/// changes it.
pub(super) fn keep_for_undo(c: &Choices) {
    LIST.with_borrow_mut(|l| l.undo = Some(Undo::capture(c)));
}

/// Nothing to take back (the pictures after Undo's own).
#[cfg(test)]
pub(super) fn forget_undo() {
    LIST.with_borrow_mut(|l| l.undo = None);
}
thread_local! {static LIST:RefCell<List>=RefCell::new(List::default());}

fn read_profile(path: &Path) -> Option<(String, Picture)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 4096 {
        return None;
    }
    Picture::decode(&fs::read_to_string(path).ok()?)
}

pub(super) fn refresh() {
    let Ok(h) = home() else { return };
    MINIMISE.store(h.join("minimise-on-play").is_file(), Ordering::Release);
    let mut saved = vec![];
    for e in fs::read_dir(h.join("profiles"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let path = e.path();
        if path.extension().is_some_and(|x| x == "mudprofile")
            && let Some((name, picture)) = read_profile(&path)
        {
            saved.push(Named {
                path,
                name,
                picture,
            });
        }
    }
    saved.sort_by(|a, b| a.path.cmp(&b.path));
    LIST.with_borrow_mut(|l| {
        l.saved = saved;
        l.active = None;
    });
}

fn selected(l: &List, c: &Choices) -> usize {
    let now = Picture::capture(c);
    if let Some((index, p)) = &l.active
        && *p == now
    {
        return *index;
    }
    if let Some(i) = l.saved.iter().position(|p| p.picture == now) {
        return i + CUSTOM + 1;
    }
    for i in 0..CUSTOM {
        let mut copy = c.clone();
        preset(&mut copy, i);
        if Picture::capture(&copy) == now {
            return i;
        }
    }
    CUSTOM
}

pub(super) fn own(action: Action) -> Own {
    Own::Hub(hub::Action::Profile(action))
}

/// 2026-12-18, the launcher revamp. The presets and profiles in one slim
/// row (vodka 0.7.7's settings header, `settings-shell.ts`): Performance,
/// Balanced, Quality and Custom side by side, the profile in use between
/// two arrows beside them, and New profile, Rename, Delete, Import and Export in
/// the menu behind the last button ([`menu_items`]). Returns that button's
/// place, for the menu to open under it.
pub(super) fn bar(ui: &mut Ui, c: &Choices, [x, y, w]: [i32; 3], enabled: bool) -> Rect {
    const H: i32 = 34;
    let more = [x + w - H, y, H, H];
    LIST.with_borrow(|list| {
        let i = selected(list, c);
        let count = list.saved.len() + CUSTOM + 1;
        let title = if i <= CUSTOM { t(CHOICES[i]) } else { &list.saved[i - CUSTOM - 1].name };
        let labels = CHOICES.map(t);
        // Undo beside the menu button while a preset or the console
        // profile can be taken back (2026-12-19, vodka 0.8.0).
        let undo = kit::Button::quiet(t("launcher.preset.undo")).icon(kit::Icon::Left).enabled(enabled);
        let undo_w = if list.undo.is_some() { ui.button_w(&undo) + 8 } else { 0 };
        let seg_w = ui.segmented_w(&labels).max(w * 55 / 100).min(w - H - 220 - undo_w);
        ui.segmented([x, y, seg_w, H], &labels, i, enabled, |n| Hit::Own(own(Action::Pick(n))));
        let step = [x + seg_w + 10, y, w - seg_w - 10 - H - 8 - undo_w, H];
        ui.stepper(step, title, enabled, own(Action::Pick((i + count - 1) % count)), own(Action::Pick((i + 1) % count)));
        if undo_w > 0 {
            ui.button([more[0] - undo_w, y, undo_w - 8, H], &undo, Hit::Own(own(Action::Undo)));
        }
    });
    let hover = ui.hit(more, own(Action::Menu));
    ui.c.round_argb(more, 10, mix(0x12ffffff, 0x2affffff, hover));
    ui.c.stroke_round_argb(more, 10, 1.0, 0x22ffffff);
    for n in -1..=1 {
        ui.c.circle_f((more[0] + H / 2 + n * 6) as f32, (y + H / 2) as f32, 1.8, with_alpha(INK, 0.85));
    }
    more
}

/// The profile menu's entries: their names, what they do, and whether they
/// can be used now (Rename and Delete only for a saved profile).
pub(super) fn menu_items(c: &Choices) -> [(&'static str, Action, bool); 5] {
    let saved = LIST.with_borrow(|l| selected(l, c) > CUSTOM);
    [
        (t("launcher.hub.create"), Action::Create, true),
        (t("launcher.hub.rename"), Action::Rename, saved),
        (t("launcher.hub.delete"), Action::Delete, saved),
        (t("look.share.import.label"), Action::Import, true),
        (t("look.share.export.label"), Action::Export, true),
    ]
}

/// The saved profile `c` is now, if it is one.
fn saved_of<'l>(l: &'l List, c: &Choices) -> Option<&'l Named> {
    selected(l, c).checked_sub(CUSTOM + 1).and_then(|i| l.saved.get(i))
}

/// Deletes the saved profile at `path`: only a profile file of `dir`'s own
/// (the launcher's profiles folder), never anything else.
fn delete(dir: &Path, path: &Path) -> Result<()> {
    anyhow::ensure!(
        path.parent() == Some(dir) && path.extension().is_some_and(|x| x == "mudprofile") && read_profile(path).is_some(),
        "{}",
        t("launcher.hub.invalid")
    );
    fs::remove_file(path)?;
    Ok(())
}

// 2026-12-17. Use generated file names, including exports. A profile name
// is just a caption. Imports are validated before creating a local copy.
fn create(dir: &Path, name: &str, picture: &Picture) -> Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let path = dir.join(format!("Mudskipper-{id}.mudprofile"));
    let mut file = fs::File::create_new(&path)?;
    file.write_all(picture.encode(name).as_bytes())?;
    Ok(path)
}

fn perform(window: HWND, a: Action) -> Result<()> {
    let mut c = chosen(window);
    let root = home()?;
    let profiles = root.join("profiles");
    match a {
        Action::Rebuild => {
            if cmac::chosen(&c)
                && whole(Path::new(&c.exe))
                && yes(window, t("launcher.hub.rebuild"))
            {
                cmac::request_reprepare();
                start(window, vec![Job::WarmAll], c);
            }
            return Ok(());
        }
        Action::Pick(n) => {
            LIST.with_borrow_mut(|l| {
                if selected(l, &c) == CUSTOM {
                    l.custom = Some(Picture::capture(&c));
                }
                l.undo = Some(Undo::capture(&c));
                match n {
                    n if n < CUSTOM => preset(&mut c, n),
                    CUSTOM => {
                        if let Some(custom) = &l.custom {
                            custom.apply(&mut c)
                        }
                    }
                    _ => {
                        if let Some(saved) = l.saved.get(n - CUSTOM - 1) {
                            saved.picture.apply(&mut c)
                        }
                    }
                }
                l.active = Some((n, Picture::capture(&c)));
            });
        }
        Action::Trim => {
            let card = mudskipper_hle::maker::pc().card.as_ref().map(|&(_, _, bytes)| bytes >> 20);
            let Some(trimmed) = card.and_then(|card| super::super::memory::trim(&c, card)) else { return Ok(()) };
            keep_for_undo(&c);
            c = trimmed;
        }
        Action::Undo => {
            let Some(undo) = LIST.with_borrow_mut(|l| l.undo.take()) else { return Ok(()) };
            undo.apply(&mut c);
            LIST.with_borrow_mut(|l| l.active = None);
        }
        Action::Create | Action::Rename => {
            let Some(name) = hub::name(window, t("launcher.hub.name")) else {
                return Ok(());
            };
            let picture = Picture::capture(&c);
            if a == Action::Rename {
                // (The saved profiles' place after the presets and Custom:
                // it was a stale 4 from when there were three presets.)
                let path = LIST.with_borrow(|l| saved_of(l, &c).map(|p| p.path.clone()));
                if let Some(path) = path
                    && read_profile(&path).is_some()
                {
                    fs::write(path, picture.encode(&name))?;
                }
            } else {
                create(&profiles, &name, &picture)?;
            }
            refresh();
            return Ok(());
        }
        Action::Delete => {
            let Some((path, name)) = LIST.with_borrow(|l| saved_of(l, &c).map(|p| (p.path.clone(), p.name.clone()))) else {
                return Ok(());
            };
            if !yes(window, &format!("{}\n\n{name}", t("launcher.hub.delete_confirm"))) {
                return Ok(());
            }
            delete(&profiles, &path)?;
            refresh();
            // The settings stay as they are: no longer a saved profile's,
            // they are Custom's now (or a preset's, where they match one).
            LIST.with_borrow_mut(|l| l.custom = Some(Picture::capture(&c)));
            status(window, &format!("{}: {name}", t("launcher.hub.delete")));
            return Ok(());
        }
        Action::Import => {
            let Some(path) = pick_file(
                window,
                "Mudskipper\0*.mudprofile\0",
                t("look.share.import.label"),
            ) else {
                return Ok(());
            };
            let Some((name, picture)) = read_profile(Path::new(&path)) else {
                anyhow::bail!("{}", t("launcher.hub.invalid"))
            };
            if !yes(
                window,
                &format!("{}\n\n{}", t("look.share.import.label"), name),
            ) {
                return Ok(());
            }
            create(&profiles, &name, &picture)?;
            picture.apply(&mut c);
            refresh();
        }
        Action::Export => {
            if let Some(dir) = pick_folder(window, t("look.share.export.label")) {
                let name = LIST.with_borrow(|l| {
                    let i = selected(l, &c);
                    if i <= CUSTOM {
                        t(CHOICES[i]).to_owned()
                    } else {
                        l.saved[i - CUSTOM - 1].name.clone()
                    }
                });
                let file = create(Path::new(&dir), &name, &Picture::capture(&c))?;
                status(window, &file.display().to_string());
            }
            return Ok(());
        }
        Action::Choose(id, n) => {
            let n = usize::from(n);
            // (The console profile is one of Undo's, as in vodka 0.8.0.)
            if id == settings::Id::Row(What::Console) {
                keep_for_undo(&c);
            }
            match id {
                settings::Id::Mine(m) if settings::outside(m) => return settings::set_mine(m, n),
                _ => settings::catalog::set(id, n, &mut c),
            }
        }
        Action::Reset(id) => {
            let d = settings::catalog::defaults(&c);
            match id {
                settings::Id::Mine(m) if settings::outside(m) => return settings::set_mine(m, 0),
                _ => settings::catalog::set(id, settings::catalog::default_of(id, &d), &mut c),
            }
        }
        Action::ResetGroup(group) => settings::reset(&mut c, Some(group))?,
        Action::ResetAll => {
            if !yes(window, "Set every setting back to its default?") {
                return Ok(());
            }
            settings::reset(&mut c, None)?;
        }
        Action::Shortcut => {
            let file = settings::window_place::shortcut()?;
            status(window, &format!("Shortcut made: {}", file.display()));
            return Ok(());
        }
        // (The page's own, `act`.)
        Action::Open(_) | Action::Changed | Action::Menu => return Ok(()),
    }    show(window, c);
    saved(window);
    if matches!(
        a,
        Action::Choose(settings::Id::Mine(_), _) | Action::Pick(_) | Action::Undo | Action::Trim | Action::Import | Action::ResetAll | Action::ResetGroup(_)
    ) {
        refresh_cache(window);
    }
    Ok(())
}

pub(super) fn act(window: HWND, a: Action) {
    // (The Settings page's own: open while something runs too.)
    if settings::page_act(a) {
        again(window);
        return;
    }
    if BUSY.load(Ordering::Acquire) {
        return;
    }
    if let Err(e) = perform(window, a) {
        say(window, &format!("{e:#}"))
    }
    // (A skin chosen in Settings > Launcher: Windows' border follows it.)
    super::frame_border(window);
    again(window)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profiles_only_carry_graphics_fields() {
        let mut c = Choices {
            maker: Maker::NvidiaRtx,
            extra: "SECRET=test; cmac_draw_scale = 1".into(),
            ..Choices::default()
        };
        // (Indexes past CMAC, the first preset since 2026-12-20: 2 is Performance.)
        preset(&mut c, 2);
        assert_eq!(extra(&c, "CMAC_DRAW_SCALE"), Some("0.7"));
        assert_eq!(extra(&c, "SECRET"), Some("test"));
        assert_eq!(c.fsr, 2);
        let p = Picture::capture(&c);
        let text = p.encode("one");
        assert!(!text.contains("SECRET"));
        assert_eq!(Picture::decode(&text), Some(("one".into(), p)));
        assert!(Picture::decode(&format!("{text}exe=other\n")).is_none());
        preset(&mut c, 3);
        assert_eq!(extra(&c, "CMAC_TRAFFIC_DENSITY"), Some("0.75"));
        assert_eq!(extra(&c, "CMAC_DEPTH_OF_FIELD"), None);
        preset(&mut c, 4);
        // (Quality's 100% is the engine's own: not set, 2026-12-20.)
        assert_eq!(extra(&c, "CMAC_DRAW_SCALE"), None);
        assert_eq!(c.fsr, 1);
    }

    /// Max FPS as vodka 0.8.1 has it: Performance upscaling, half the draw
    /// distance, 40% crowds and traffic and textures a level down where cmac
    /// plays, the game's Medium levels where Mudskipper's engine does; the
    /// console left alone; each preset told apart from the others.
    #[test]
    fn max_fps_is_lighter_than_performance() {
        let mut c = Choices { maker: Maker::NvidiaRtx, series_s: false, ..Choices::default() };
        // (Max FPS is 1 since CMAC went first, 2026-12-20.)
        preset(&mut c, 1);
        assert_eq!(c.fsr, 3);
        assert!(!c.series_s, "a preset leaves the console alone");
        assert_eq!(extra(&c, "CMAC_DRAW_SCALE"), Some("0.5"));
        assert_eq!(extra(&c, "CMAC_CROWD_DENSITY"), Some("0.4"));
        assert_eq!(extra(&c, "CMAC_TEXTURE_DETAIL"), Some("1"));
        let p = Picture::capture(&c);
        assert_eq!(Picture::decode(&p.encode("max")), Some(("max".into(), p)));
        let list = List::default();
        for n in 0..CUSTOM {
            preset(&mut c, n);
            assert_eq!(selected(&list, &c), n, "preset {n}");
        }
        let mut amd = Choices { maker: Maker::Amd, ..Choices::default() };
        preset(&mut amd, 1);
        assert_eq!(amd.graphics, 1);
        assert_eq!(selected(&list, &amd), 1);
    }

    /// Delete removes a saved profile's own file, and nothing that is not
    /// one in the profiles folder; the menu offers it.
    #[test]
    fn delete_removes_only_a_saved_profile() {
        let root = std::env::temp_dir().join(format!("mudskipper-delete-{}", std::process::id()));
        let dir = root.join("profiles");
        let mut c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        preset(&mut c, 2);
        let p = Picture::capture(&c);
        assert!(Picture::decode(&p.encode("gone")).is_some());
        let path = create(&dir, "gone", &p).unwrap();
        let other = root.join("elsewhere.mudprofile");
        fs::write(&other, p.encode("kept")).unwrap();
        let stray = dir.join("notes.txt");
        fs::write(&stray, "kept").unwrap();
        assert!(delete(&dir, &other).is_err() && other.is_file(), "outside the profiles folder");
        assert!(delete(&dir, &stray).is_err() && stray.is_file(), "not a profile");
        delete(&dir, &path).unwrap();
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&root);
        assert!(menu_items(&Choices::default()).iter().any(|(_, a, _)| *a == Action::Delete));
    }

    /// The PS5 Pro is the Series X with the Pro's levels, each one cmac
    /// offers; leaving it takes back those still at the Pro's values, and
    /// Undo puts back what the console row or a preset changed.
    #[test]
    fn ps5_pro_profile_and_undo() {
        for (k, v) in PRO {
            let f = cmac::experimental::field(k).unwrap_or_else(|| panic!("{k}: no such field"));
            assert!(f.values.contains(&v), "{k}={v}");
        }
        let mut c = Choices { maker: Maker::NvidiaRtx, series_s: true, extra: "CMAC_VSYNC=1".into(), ..Choices::default() };
        if !cmac::chosen(&c) {
            return;
        }
        let before = Undo::capture(&c);
        console(&mut c, 2);
        assert!(!c.series_s && pro_active(&c));
        assert_eq!(extra(&c, "ini.bvh_quality"), Some("ultra"));
        set(&mut c, "ini.water_quality", "low");
        assert!(pro_active(&c), "one level changed by hand: still the Pro");
        console(&mut c, 0);
        assert!(!c.series_s && !pro_active(&c));
        assert_eq!(extra(&c, "ini.bvh_quality"), None);
        assert_eq!(extra(&c, "ini.water_quality"), Some("low"), "changed by hand: kept");
        before.apply(&mut c);
        assert!(c.series_s);
        assert_eq!(extra(&c, "ini.water_quality"), None);
        assert_eq!(extra(&c, "CMAC_VSYNC"), Some("1"));
    }
}
