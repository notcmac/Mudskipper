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
}

const CHOICES: [&str; 4] = [
    "launcher.settings.tab.performance",
    "menu.choice.balanced",
    "look.tab.quality",
    "menu.choice.custom",
];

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

// Values transcribed from vodka v0.7.7,
// launcher/src/graphics-presets.ts, GPL-3.0-or-later (2026-12-17).
// No default changes. Never select an unsupported upscaler on another GPU.
fn preset(c: &mut Choices, index: usize) {
    let nv = cmac::chosen(c);
    c.series_s = index != 2;
    c.fsr = [3, 1, if nv { 5 } else { 1 }][index];
    c.framegen = true;
    c.framegen_times = 2;
    c.dlss = c.maker == Maker::NvidiaRtx;
    if c.dlss {
        c.reflex = 1;
    }
    if nv {
        for (name, values) in [
            ("CMAC_TEXTURE_DETAIL", ["1", "0", "0"]),
            ("CMAC_DRAW_SCALE", ["0.8", "1", "1.25"]),
            ("CMAC_CROWD_DENSITY", ["0.65", "1", "1"]),
            ("CMAC_TRAFFIC_DENSITY", ["0.65", "1", "1"]),
            ("CMAC_MOTION_BLUR", ["0", "default", "default"]),
            ("CMAC_DEPTH_OF_FIELD", ["0", "", ""]),
        ] {
            set(c, name, values[index]);
        }
    }
}

fn options(key: &str) -> &'static [&'static str] {
    match key {
        "CMAC_TEXTURE_DETAIL" => &["", "0", "1", "2"],
        "CMAC_DRAW_SCALE" => &["", "0.8", "1", "1.25"],
        "CMAC_TRAFFIC_DENSITY" | "CMAC_CROWD_DENSITY" => &["", "0.65", "1"],
        "CMAC_MOTION_BLUR" => &["", "0", "1", "default"],
        "CMAC_DLSS_PRESET" => &["", "K", "L", "M"],
        "CMAC_DS_LIGHTBAR" => &["", "off", "blue", "red", "amber", "magenta", "white"],
        "MUD_DS_LIGHTBAR" => &["", "000000", "0000ff", "red", "amber", "magenta", "white"],
        "CMAC_DS_TRIGGER_STRENGTH" => &["", "strong", "medium", "weak", "off"],
        "MUD_PROMPTS" | "CMAC_PROMPTS" => &["", "playstation", "xbox"],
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
#[derive(Default)]
struct List {
    saved: Vec<Named>,
    custom: Option<Picture>,
    active: Option<(usize, Picture)>,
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
        return i + 4;
    }
    for i in 0..3 {
        let mut copy = c.clone();
        preset(&mut copy, i);
        if Picture::capture(&copy) == now {
            return i;
        }
    }
    3
}

pub(super) fn own(action: Action) -> Own {
    Own::Hub(hub::Action::Profile(action))
}

/// 2026-12-18, the launcher revamp. The presets and profiles in one slim
/// row (vodka 0.7.7's settings header, `settings-shell.ts`): Performance,
/// Balanced, Quality and Custom side by side, the profile in use between
/// two arrows beside them, and New profile, Rename, Import and Export in
/// the menu behind the last button ([`menu_items`]). Returns that button's
/// place, for the menu to open under it.
pub(super) fn bar(ui: &mut Ui, c: &Choices, [x, y, w]: [i32; 3], enabled: bool) -> Rect {
    const H: i32 = 34;
    let more = [x + w - H, y, H, H];
    LIST.with_borrow(|list| {
        let i = selected(list, c);
        let count = list.saved.len() + 4;
        let title = if i < 4 { t(CHOICES[i]) } else { &list.saved[i - 4].name };
        let labels = CHOICES.map(t);
        let seg_w = ui.segmented_w(&labels).max(w * 55 / 100).min(w - H - 220);
        ui.segmented([x, y, seg_w, H], &labels, i, enabled, |n| Hit::Own(own(Action::Pick(n))));
        let step = [x + seg_w + 10, y, w - seg_w - 10 - H - 8, H];
        ui.stepper(step, title, enabled, own(Action::Pick((i + count - 1) % count)), own(Action::Pick((i + 1) % count)));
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
/// can be used now (Rename only for a saved profile).
pub(super) fn menu_items(c: &Choices) -> [(&'static str, Action, bool); 4] {
    let saved = LIST.with_borrow(|l| selected(l, c) >= 4);
    [
        (t("launcher.hub.create"), Action::Create, true),
        (t("launcher.hub.rename"), Action::Rename, saved),
        (t("look.share.import.label"), Action::Import, true),
        (t("look.share.export.label"), Action::Export, true),
    ]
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
                if selected(l, &c) == 3 {
                    l.custom = Some(Picture::capture(&c));
                }
                match n {
                    0..=2 => preset(&mut c, n),
                    3 => {
                        if let Some(custom) = &l.custom {
                            custom.apply(&mut c)
                        }
                    }
                    _ => {
                        if let Some(saved) = l.saved.get(n - 4) {
                            saved.picture.apply(&mut c)
                        }
                    }
                }
                l.active = Some((n, Picture::capture(&c)));
            });
        }
        Action::Create | Action::Rename => {
            let Some(name) = hub::name(window, t("launcher.hub.name")) else {
                return Ok(());
            };
            let picture = Picture::capture(&c);
            if a == Action::Rename {
                let path = LIST.with_borrow(|l| {
                    selected(l, &c)
                        .checked_sub(4)
                        .and_then(|i| l.saved.get(i))
                        .map(|p| p.path.clone())
                });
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
                    if i < 4 {
                        t(CHOICES[i]).to_owned()
                    } else {
                        l.saved[i - 4].name.clone()
                    }
                });
                let file = create(Path::new(&dir), &name, &Picture::capture(&c))?;
                say(window, &file.display().to_string());
            }
            return Ok(());
        }
        Action::Choose(id, n) => {
            let n = usize::from(n);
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
            say(window, &format!("Shortcut made: {}", file.display()));
            return Ok(());
        }
        // (The page's own, `act`.)
        Action::Open(_) | Action::Changed | Action::Menu => return Ok(()),
    }    show(window, c);
    saved(window);
    if matches!(
        a,
        Action::Choose(settings::Id::Mine(_), _) | Action::Pick(_) | Action::Import | Action::ResetAll | Action::ResetGroup(_)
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
        preset(&mut c, 0);
        assert_eq!(extra(&c, "CMAC_DRAW_SCALE"), Some("0.8"));
        assert_eq!(extra(&c, "SECRET"), Some("test"));
        assert_eq!(c.fsr, 3);
        let p = Picture::capture(&c);
        let text = p.encode("one");
        assert!(!text.contains("SECRET"));
        assert_eq!(Picture::decode(&text), Some(("one".into(), p)));
        assert!(Picture::decode(&format!("{text}exe=other\n")).is_none());
        preset(&mut c, 1);
        assert_eq!(extra(&c, "CMAC_TRAFFIC_DENSITY"), Some("1"));
        assert_eq!(extra(&c, "CMAC_DEPTH_OF_FIELD"), None);
        preset(&mut c, 2);
        assert_eq!(extra(&c, "CMAC_DRAW_SCALE"), Some("1.25"));
        assert_eq!(c.fsr, 5);
    }
}
