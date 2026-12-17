//! 2026-12-17. Save management and installed extensions. Paint from a
//! snapshot. Never run or probe an executable while enumerating a folder.
use super::super::{backup, cmac, local_stamp, saves, saves_place};
use super::*;
use kit::{Button, INK, LINE, ROSE, SUBTEXT};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::PathBuf;
use std::result::Result::Ok;
use std::time::SystemTime;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Action {
    Refresh,
    Fresh,
    Copy,
    Import,
    Restore(usize),
    Cancel,
    Logs,
    Open(usize),
    Vise,
    Native,
    Extra,
}

#[derive(Default)]
struct Library {
    data: PathBuf,
    backups: Vec<PathBuf>,
    slots: Vec<String>,
    folders: Vec<PathBuf>,
    files: BTreeMap<String, Vec<usize>>,
    native: bool,
    extra: bool,
    vise: bool,
    menu: bool,
    scripts: bool,
    disabled: bool,
    forced: bool,
}

thread_local! {
    static LIB: RefCell<Library> = RefCell::new(Library::default());
}

pub(super) fn mod_count() -> usize {
    LIB.with_borrow(|l| usize::from(l.native) * l.files.len())
}

fn config() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("mudskipper"))
}

fn folders(c: &Choices, config: &Path) -> Vec<PathBuf> {
    let mut list = vec![];
    if cmac::chosen(c) {
        if let Ok(engine) = cmac::find(&here())
            && let Some(bin) = engine.exe.parent()
        {
            if let Some(root) = bin.parent() {
                list.push(root.join("mods"))
            }
            list.push(bin.join("mods"));
        }
    } else {
        list.push(config.join("mods"));
        list.push(here().join("mods"));
    }
    if let Some(local) = config.parent() {
        list.push(local.join("cmac").join("mods"));
    }
    list
}

fn native_names(dirs: &[PathBuf]) -> BTreeMap<String, Vec<usize>> {
    let mut files = BTreeMap::<String, Vec<usize>>::new();
    for (i, d) in dirs.iter().enumerate() {
        for e in fs::read_dir(d).into_iter().flatten().flatten() {
            let path = e.path();
            if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("dll") || e.eq_ignore_ascii_case("asi"))
                && path.is_file()
            {
                files
                    .entry(e.file_name().to_string_lossy().to_ascii_lowercase())
                    .or_default()
                    .push(i + 1);
            }
        }
    }
    files
}

pub(super) fn refresh(c: &Choices) {
    let (Ok(root), Some(config)) = (home(), config()) else {
        return;
    };
    let (engine, data) = saves_place(c, &root, cmac::chosen(c));
    let mut slots = vec![];
    for (_, dir) in backup::saves_of(&data) {
        for e in fs::read_dir(&dir).into_iter().flatten().flatten() {
            if let Ok(time) = e.metadata().and_then(|m| m.modified()) {
                slots.push(format!(
                    "{}    {}",
                    local_stamp(time),
                    e.file_name().to_string_lossy()
                ));
            }
        }
    }
    slots.sort_by(|a, b| b.cmp(a));
    let mut backups = vec![];
    for (base, marker) in [
        ("manual-backups", Some("complete")),
        ("save-backups", Some("fingerprint.txt")),
        ("save-backups/set-aside", None),
    ] {
        for e in fs::read_dir(root.join(base).join(engine))
            .into_iter()
            .flatten()
            .flatten()
        {
            let p = e.path();
            if marker.is_none_or(|m| p.join(m).is_file()) && !backup::saves_of(&p).is_empty() {
                backups.push(p)
            }
        }
    }
    backups.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    let mut folders = folders(c, &config);
    let extra = fs::read_to_string(config.join("native-mods.txt"))
        .ok()
        .map(|s| PathBuf::from(s.trim()))
        .filter(|d| d.is_absolute());
    folders.extend(extra.iter().cloned());
    let files = native_names(&folders);
    let switch = if cmac::chosen(c) {
        "CMAC_NO_MODS"
    } else {
        "MUD_NO_MODS"
    };
    let disabled = c
        .settings(false)
        .get(switch)
        .cloned()
        .or_else(|| std::env::var(switch).ok())
        .is_some_and(|v| v.trim() == "1");
    let native = !disabled && !config.join("native-mods.disabled").is_file();
    let bundle = here().join("VISE");
    let vise = bundle.join("vise_core.dll").is_file();
    let menu = bundle.join("plugins/vise-menu.asi").is_file();
    let scripts = bundle.join("plugins/vise-luau.asi").is_file();
    let off = bundle.join("disabled").exists();
    LIB.set(Library {
        data,
        backups,
        slots,
        folders,
        files,
        native,
        extra: extra.is_some(),
        vise,
        menu,
        scripts,
        disabled: off,
        forced: disabled,
    });
}

fn hit(a: Action) -> Own {
    Own::Hub(hub::Action::Library(a))
}

pub(super) fn draw(ui: &mut Ui, area: Rect, s: &State) {
    let mods = s.page == Page::Mods;
    let [x, y, w, h] = ui.page_header(
        area,
        if mods {
            t("launcher.hub.mods")
        } else {
            t("launcher.heading.saves")
        },
        if mods {
            t("launcher.hub.modtip")
        } else {
            t("launcher.hub.savetip")
        },
    );
    let idle = !BUSY.load(Ordering::Acquire);
    let r = ui.button_right(
        x + w,
        area[1] + 30,
        &Button::secondary(t("launcher.checks.page.again")),
        hit(Action::Refresh),
    );
    ui.button_right(
        r,
        area[1] + 30,
        &Button::secondary(if mods {
            t("launcher.logs.button")
        } else {
            t("launcher.hub.copy")
        })
        .enabled(idle),
        hit(if mods { Action::Logs } else { Action::Copy }),
    );
    let top = ui.scroll_begin(
        if mods { "hub.mods" } else { "hub.saves" },
        [x, y, w, h - 12],
    );
    let mut at = top;
    LIB.with_borrow(|l| {
        let mut row =
            |title: &str, detail: &str, warning: bool, button: Option<(&str, Action, bool)>| {
                if ui.visible(at, 64) {
                    ui.card([x, at, w - 16, 64]);
                    let end = if let Some((label, a, enabled)) = button {
                        ui.button_right(
                            x + w - 30,
                            at + 14,
                            &Button::secondary(label).enabled(idle && enabled),
                            hit(a),
                        )
                    } else {
                        x + w - 30
                    };
                    ui.c.text(
                        title,
                        [x + 18, at + 8, end - x - 26, 23],
                        15,
                        600,
                        if warning { ROSE } else { INK },
                        LINE,
                    );
                    ui.c.text(
                        detail,
                        [x + 18, at + 31, end - x - 26, 22],
                        13,
                        400,
                        SUBTEXT,
                        LINE,
                    );
                }
                at += 72;
            };
        let open = t("launcher.runtimes.open_folder");
        let cancel = t("launcher.recommend.review.cancel");
        let onoff = |v: bool| {
            if v {
                t("launcher.value.on")
            } else {
                t("launcher.value.off")
            }
        };
        if mods {
            let desc = if l.menu {
                "Insert   ·   LB / L1 + D-pad →   ·   RB / R1 + D-pad ←"
            } else {
                t("launcher.hub.absent")
            };
            row(
                "VISE",
                desc,
                false,
                Some((onoff(l.vise && !l.disabled), Action::Vise, l.vise)),
            );
            if l.vise {
                row(
                    "VISE  /  Plugins",
                    "*.asi",
                    false,
                    Some((open, Action::Open(usize::MAX), true)),
                );
                row(
                    "VISE  /  Scripts",
                    if l.scripts {
                        t("launcher.hub.reload")
                    } else {
                        "*.luau"
                    },
                    false,
                    Some((open, Action::Open(usize::MAX - 1), true)),
                );
            }
            row(
                &format!("{}   ·   {}", t("launcher.hub.mods"), l.files.len()),
                "*.dll   ·   *.asi",
                false,
                Some((onoff(l.native), Action::Native, !l.forced)),
            );
            for (i, p) in l.folders.iter().enumerate() {
                row(
                    &format!("{}  {}", t("launcher.meta.folder"), i + 1),
                    &p.display().to_string(),
                    false,
                    Some((open, Action::Open(i), true)),
                );
            }
            row(
                t("launcher.hub.extra"),
                t("launcher.hub.trust"),
                false,
                Some((
                    if l.extra {
                        cancel
                    } else {
                        t("launcher.meta.folder")
                    },
                    Action::Extra,
                    true,
                )),
            );
            for (name, places) in &l.files {
                let dup = places.len() > 1;
                row(
                    name,
                    &format!(
                        "{}  {places:?}",
                        if dup {
                            t("launcher.hub.duplicate")
                        } else {
                            t("launcher.meta.folder")
                        }
                    ),
                    dup,
                    None,
                );
            }
        } else {
            if s.choices.import_save || s.choices.fresh_game {
                row(
                    t("launcher.hub.pending"),
                    if s.choices.import_save {
                        &s.choices.import_from
                    } else {
                        t("launcher.fresh_game.label")
                    },
                    true,
                    Some((cancel, Action::Cancel, true)),
                );
            }
            row(
                &format!("{}  ·  {}", t("launcher.heading.saves"), l.slots.len()),
                &l.data.display().to_string(),
                false,
                Some((t("launcher.import_save.label"), Action::Import, true)),
            );
            for (i, b) in l.backups.iter().enumerate() {
                row(
                    &b.file_name().unwrap_or_default().to_string_lossy(),
                    &b.display().to_string(),
                    false,
                    Some((t("launcher.defaults.button"), Action::Restore(i), true)),
                );
            }
            if !s.choices.fresh_game {
                row(
                    t("launcher.fresh_game.label"),
                    t("launcher.hub.pending"),
                    false,
                    Some((t("launcher.fresh_game.label"), Action::Fresh, true)),
                );
            }
            for name in &l.slots {
                row(
                    name,
                    &l.data.display().to_string(),
                    false,
                    Some((open, Action::Open(usize::MAX - 2), true)),
                );
            }
        }
    });
    ui.scroll_end(at - top);
}

// Reject junctions and symlinks before following a tree. A partial copy
// has no completion marker and is never offered as a restore point.
fn checked_tree(path: &Path) -> std::io::Result<()> {
    let m = fs::symlink_metadata(path)?;
    if m.file_attributes() & 0x400 != 0 {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    if m.is_dir() {
        for e in fs::read_dir(path)? {
            checked_tree(&e?.path())?
        }
    }
    Ok(())
}

fn manual(root: &Path, engine: &str, data: &Path) -> Result<PathBuf> {
    let sources = backup::saves_of(data);
    anyhow::ensure!(!sources.is_empty(), "{}", t("launcher.hub.empty"));
    let parent = root.join("manual-backups").join(engine);
    fs::create_dir_all(&parent)?;
    let dir = parent.join(local_stamp(SystemTime::now()));
    fs::create_dir(&dir)?;
    let mut copied = 0;
    for (title, p) in sources {
        checked_tree(&p)?;
        copied += backup::copy_tree(&p, &dir.join(title).join("saves"))?;
    }
    anyhow::ensure!(copied > 0, "{}", t("launcher.hub.empty"));
    fs::write(dir.join("complete"), b"1")?;
    Ok(dir)
}

fn toggle(path: &Path) -> Result<()> {
    if path.is_file() {
        fs::remove_file(path)?
    } else {
        fs::File::create_new(path)?;
    }
    Ok(())
}

fn perform(window: HWND, a: Action) -> Result<()> {
    let root = home()?;
    let Some(config) = config() else {
        return Ok(());
    };
    let mut c = chosen(window);
    let (engine, data) = saves_place(&c, &root, cmac::chosen(&c));
    fs::create_dir_all(&config)?;
    match a {
        Action::Refresh => {}
        Action::Logs => open_logs(window),
        Action::Open(i) => {
            let folder = match usize::MAX - i {
                0 => here().join("VISE/plugins"),
                1 => here().join("VISE/scripts"),
                2 => data,
                _ => LIB
                    .with_borrow(|l| l.folders.get(i).cloned())
                    .ok_or_else(|| anyhow::anyhow!("{}", t("launcher.hub.empty")))?,
            };
            fs::create_dir_all(&folder)?;
            if !open_folder(window, &folder) {
                say(window, &folder.display().to_string())
            }
        }
        Action::Copy => say(window, &manual(&root, engine, &data)?.display().to_string()),
        Action::Fresh => {
            if yes(window, t("launcher.fresh_game.short")) {
                if !backup::saves_of(&data).is_empty() {
                    manual(&root, engine, &data)?;
                }
                // 2026-12-17. Use the same one-shot choice as earlier builds.
                toggle_saves(window, What::FreshGame);
                saved(window);
            }
        }
        Action::Cancel => {
            c.fresh_game = false;
            c.import_save = false;
            c.import_from.clear();
            show(window, c);
            saved(window)
        }
        Action::Restore(_) | Action::Import => {
            let src = if let Action::Restore(i) = a {
                LIB.with_borrow(|l| l.backups.get(i).cloned())
            } else {
                pick_folder(window, t("launcher.pick.save_title")).map(PathBuf::from)
            };
            let Some(src) = src else { return Ok(()) };
            let titles = saves::sources(&src).map_err(anyhow::Error::msg)?;
            for (_, p) in &titles {
                checked_tree(p)?;
                anyhow::ensure!(
                    fs::read_dir(p)?.next().is_some(),
                    "{}",
                    t("launcher.hub.empty")
                );
            }
            if yes(
                window,
                &format!("{}\n\n{}", t("launcher.hub.confirm"), src.display()),
            ) {
                // Use the existing move-aside / rollback path at Play.
                if !backup::saves_of(&data).is_empty() {
                    manual(&root, engine, &data)?;
                }
                c.fresh_game = false;
                c.import_save = true;
                c.import_from = src.display().to_string();
                show(window, c);
                saved(window)
            }
        }
        Action::Vise => toggle(&here().join("VISE/disabled"))?,
        Action::Native => toggle(&config.join("native-mods.disabled"))?,
        Action::Extra => {
            let p = config.join("native-mods.txt");
            if LIB.with_borrow(|l| l.extra) {
                fs::remove_file(p)?;
            } else if let Some(dir) = pick_folder(window, t("launcher.hub.extra"))
                && yes(window, &format!("{}\n\n{dir}", t("launcher.hub.trust")))
            {
                fs::write(p, dir)?;
            }
        }
    }
    Ok(())
}

pub(super) fn act(window: HWND, a: Action) {
    if BUSY.load(Ordering::Acquire) && a != Action::Refresh {
        return;
    }
    if let Err(e) = perform(window, a) {
        say(window, &format!("{e:#}"));
    }
    refresh(&chosen(window));
    again(window);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backups_are_isolated_and_mod_names_are_case_insensitive() {
        let root = std::env::temp_dir().join(format!("launcher-library-{}", std::process::id()));
        fs::create_dir_all(root.join("a/saves")).unwrap();
        fs::write(root.join("a/saves/slot"), b"one").unwrap();
        let copy = manual(&root, "test", &root).unwrap();
        assert_eq!(fs::read(copy.join("a/saves/slot")).unwrap(), b"one");
        assert!(copy.join("complete").is_file());
        fs::write(root.join("a/mod.dll"), b"").unwrap();
        fs::write(root.join("Mod.DLL"), b"").unwrap();
        let files = native_names(&[root.join("a"), root.clone()]);
        assert_eq!(files["mod.dll"], [1, 2]);
        fs::remove_dir_all(&root).unwrap();
    }
}
