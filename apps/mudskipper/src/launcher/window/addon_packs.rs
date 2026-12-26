//! The add-on data packs on the Mods page (2026-12-19): each pack in
//! `%LOCALAPPDATA%\mudskipper\addons` with its files and an on/off switch (its
//! `disabled` marker), as the VISE group is drawn (`library.rs`), and Browse,
//! which copies a folder of the player's there as a new pack (2026-12-25; until
//! then the packs' folder was opened and its path shown). Painted from a
//! snapshot ([`refresh`]); a pack is only listed, never read past its file
//! names and sizes, and never changed but for its marker. Both engines read
//! the packs at their next start
//! (`mudskipper_menu::addon_data`, the engines' `modules::addon_data`).
//!
//! The Mods page draws it with [`draw_packs`]; the hub sends its buttons to
//! [`act`].
use super::*;
use kit::{Button, Icon, Row, SWITCH_H, SWITCH_W, Tone};
use mudskipper_menu::addon_data as packs;
use std::cell::RefCell;
use std::path::PathBuf;
// (`Ok` is the window kit's dialog result there.)
use std::result::Result::Ok;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Action {
    /// A pack on or off, by its place in the list.
    Toggle(usize),
    /// A folder of the player's copied in as a pack (2026-12-25).
    Add,
}

/// The pack being copied in, by name ([`Action::Add`]); one at a time.
static ADDING: Mutex<Option<String>> = Mutex::new(None);
/// One was copied: the next paint lists the packs again.
static ADDED: AtomicBool = AtomicBool::new(false);

/// A pack as the page shows it.
#[derive(Clone, Debug, Default)]
struct Shown {
    name: String,
    dir: PathBuf,
    on: bool,
    refused: bool,
    files: usize,
    bytes: u64,
    links: Vec<String>,
    truncated: bool,
    /// Its files an earlier pack serves instead.
    lost: usize,
}

#[derive(Clone, Debug, Default)]
struct Snapshot {
    root: Option<PathBuf>,
    packs: Vec<Shown>,
    /// The switch that turns every pack off, where one does.
    forced: Option<&'static str>,
}

thread_local! {
    static PACKS: RefCell<Snapshot> = RefCell::new(Snapshot::default());
}

/// The packs as they are on disk now; `c` says which engine plays (for its
/// off switch, `CMAC_NO_ADDONS` or `MUD_NO_ADDONS`).
pub(super) fn refresh(c: &Choices) {
    let switch = "CMAC_NO_ADDONS";
    let forced = c
        .settings(false)
        .get(switch)
        .cloned()
        .or_else(|| std::env::var(switch).ok())
        .is_some_and(|v| v.trim() == "1")
        .then_some(switch);
    let root = packs::root();
    PACKS.set(snapshot(root, forced));
}

fn snapshot(root: Option<PathBuf>, forced: Option<&'static str>) -> Snapshot {
    let list = root.as_deref().map(packs::list).unwrap_or_default();
    let plan = packs::plan(&list, None);
    let shown = list
        .iter()
        .map(|p| Shown {
            name: p.name.clone(),
            dir: p.dir.clone(),
            on: p.enabled,
            refused: p.refused,
            files: p.files.len(),
            bytes: p.bytes,
            links: p.links.clone(),
            truncated: p.truncated,
            lost: plan.mounted.iter().find(|m| m.dir == p.dir).map_or(0, |m| m.lost),
        })
        .collect();
    Snapshot { root, packs: shown, forced }
}

/// The packs that load at the next Play (Home's banner may count them).
#[allow(dead_code)]
pub(super) fn pack_count() -> usize {
    PACKS.with_borrow(|s| if s.forced.is_some() { 0 } else { s.packs.iter().filter(|p| p.on && !p.refused).count() })
}

/// `bytes` as a short size ("512 KB", "4.8 GB").
fn size_text(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b >= KB * KB * KB {
        format!("{:.1} GB", b / (KB * KB * KB))
    } else if b >= KB * KB {
        format!("{:.1} MB", b / (KB * KB))
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}

fn hit(a: Action) -> Own {
    Own::Hub(hub::Action::AddonPacks(a))
}

/// A row's controls: its switch (where it has one) and its buttons.
struct Ctl<'a> {
    switch: Option<(bool, bool, Action)>,
    buttons: Vec<(Button<'a>, Action)>,
}

/// Rows in one card, as `library.rs` draws its groups.
fn group(ui: &mut Ui, x: i32, at: &mut i32, w: i32, rows: Vec<(Row<'_>, Ctl<'_>)>) {
    let inner = w - 36;
    let rows: Vec<(Row<'_>, Ctl<'_>)> = rows
        .into_iter()
        .map(|(r, c)| {
            let width = c.switch.map_or(0, |_| SWITCH_W + 8) + c.buttons.iter().map(|(b, _)| ui.button_w(b) + 8).sum::<i32>();
            (if width > 0 { r.right(width) } else { r }, c)
        })
        .collect();
    let n = rows.len();
    let h: i32 = rows.iter().map(|(r, _)| ui.row_h(inner, r)).sum::<i32>() + 8;
    if ui.visible(*at, h) {
        ui.card([x, *at, w, h]);
    }
    let mut y = *at + 4;
    for (i, (r, c)) in rows.into_iter().enumerate() {
        let r = if i + 1 == n { r.last() } else { r };
        let p = ui.row(x + 18, y, inner, &r);
        let mut right = x + 18 + inner;
        if let Some((on, enabled, a)) = c.switch {
            right -= SWITCH_W;
            ui.switch([right, y + (p.h - SWITCH_H) / 2, SWITCH_W, SWITCH_H], on, enabled, hit(a));
            right -= 8;
        }
        for (b, a) in c.buttons.iter().rev() {
            right = ui.button_right(right, y + (p.h - kit::BUTTON_H) / 2, b, hit(*a));
        }
        y += p.h;
    }
    *at += h + 14;
}

/// The Add-on data group at `at`, `w` wide: the packs' folder, then each
/// pack with its switch and folder button. `idle`: nothing is running, so
/// the controls may be used. The Mods page draws it under VISE (2026-12-19).
pub(super) fn draw_packs(ui: &mut Ui, x: i32, at: &mut i32, w: i32, c: &Choices, idle: bool) {
    if ADDED.swap(false, Ordering::AcqRel) {
        refresh(c);
    }
    PACKS.with_borrow(|s| draw(ui, x, at, w, s, idle));
}

fn draw(ui: &mut Ui, x: i32, at: &mut i32, w: i32, s: &Snapshot, idle: bool) {
    let forced = s.forced.map(|sw| mudskipper_core::i18n::format("launcher.mods.forced", &[&sw]));
    let adding = ADDING.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let browse = Button::secondary(t("launcher.mods.import.folder")).icon(Icon::Folder).enabled(idle && s.root.is_some() && adding.is_none());
    let mut rows: Vec<(Row<'_>, Ctl<'_>)> = vec![(
        Row::new(t("launcher.mods.addons")).text(forced.as_deref().unwrap_or(t("launcher.mods.addons.text"))),
        Ctl { switch: None, buttons: vec![(browse, Action::Add)] },
    )];
    if let Some(name) = &adding {
        rows.push((Row::new(name).dot(Tone::Busy, true).text(t("launcher.mods.addons.adding")), Ctl { switch: None, buttons: vec![] }));
    }
    // Each pack's words, kept while the rows borrow them.
    let words: Vec<(String, String)> = s
        .packs
        .iter()
        .map(|p| {
            let files = mudskipper_core::i18n::format("launcher.mods.addons.files", &[&p.files, &size_text(p.bytes)]);
            let mut notes = vec![];
            if p.refused {
                notes.push(t("launcher.mods.addons.refused").to_owned());
            }
            if p.lost > 0 {
                notes.push(mudskipper_core::i18n::format("launcher.mods.addons.clash", &[&p.lost]));
            }
            if !p.links.is_empty() {
                notes.push(mudskipper_core::i18n::format("launcher.mods.addons.links", &[&p.links.join(", ")]));
            }
            if p.truncated {
                notes.push(t("launcher.mods.addons.truncated").to_owned());
            }
            (files, notes.join(" "))
        })
        .collect();
    let inactive = t("launcher.mods.inactive");
    for (i, (p, (files, notes))) in s.packs.iter().zip(&words).enumerate() {
        let mut r = Row::new(&p.name).tag(files, Tone::Idle).text(notes);
        if p.refused || (p.lost > 0 && p.on) {
            r = r.dot(Tone::Warn, false);
        } else if p.on && s.forced.is_some() {
            r = r.tag(inactive, Tone::Idle);
        }
        rows.push((
            r,
            Ctl {
                switch: Some((p.on, idle && !p.refused, Action::Toggle(i))),
                buttons: vec![],
            },
        ));
    }
    if s.packs.is_empty() && adding.is_none() {
        rows.push((Row::new(t("launcher.mods.addons.none")).enabled(false), Ctl { switch: None, buttons: vec![] }));
    }
    group(ui, x, at, w, rows);
}

/// A button of the group: a pack turned on or off, or one brought in.
pub(super) fn act(window: HWND, a: Action) {
    if BUSY.load(Ordering::Acquire) {
        return;
    }
    if let Err(e) = perform(window, a) {
        ask::tell(window, ask::failed(t("launcher.pop.failed.addons"), &e));
    }
    refresh(&chosen(window));
    again(window);
}

fn perform(window: HWND, a: Action) -> Result<()> {
    match a {
        Action::Toggle(i) => {
            if let Some((dir, on)) = PACKS.with_borrow(|s| s.packs.get(i).map(|p| (p.dir.clone(), p.on))) {
                packs::set_enabled(&dir, !on)?;
            }
        }
        Action::Add => {
            let Some(from) = pick_folder(window, t("launcher.mods.addons")).map(PathBuf::from) else { return Ok(()) };
            let Some(root) = PACKS.with_borrow(|s| s.root.clone()) else { return Ok(()) };
            let name = pack_name(&from, &root)?;
            *ADDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(name.clone());
            // (Packs can be gigabytes: copied off the window's thread.)
            let target = window as usize;
            std::thread::spawn(move || {
                let window = target as HWND;
                let done = bring(&from, &root, &name);
                *ADDING.lock().unwrap_or_else(|e| e.into_inner()) = None;
                ADDED.store(true, Ordering::Release);
                match done {
                    Ok(()) => ask::toast(window, Tone::Good, &mudskipper_core::i18n::format("launcher.mods.addons.added", &[&name])),
                    Err(e) => ask::tell(window, ask::failed(t("launcher.pop.failed.addons"), &e)),
                }
                again(window);
            });
        }
    }
    Ok(())
}

/// The name `from` gets as a pack under `root`: its own. Refused where there is
/// one of that name, or where one of the two folders is in the other.
fn pack_name(from: &Path, root: &Path) -> Result<String> {
    let name = from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let lower = |p: &Path| p.to_string_lossy().to_lowercase();
    let apart = !lower(from).starts_with(&lower(root)) && !lower(root).starts_with(&lower(from));
    anyhow::ensure!(!name.is_empty() && apart, "{}", t("launcher.mods.extra_bad"));
    anyhow::ensure!(!root.join(&name).exists(), "{}", mudskipper_core::i18n::format("launcher.mods.zip.taken", &[&name]));
    Ok(name)
}

/// Copies the folder `from` to `root\name`, whole or not at all: into a folder
/// beside `root` first, then moved. Links are left out, as the engine would.
fn bring(from: &Path, root: &Path, name: &str) -> Result<()> {
    let part = root.with_file_name("addons-part").join(name);
    let _ = std::fs::remove_dir_all(&part);
    let copied = copy_plain(from, &part).and_then(|files| {
        anyhow::ensure!(files > 0, "{}", t("launcher.hub.empty_folder"));
        std::fs::create_dir_all(root)?;
        Ok(std::fs::rename(&part, root.join(name))?)
    });
    let _ = std::fs::remove_dir_all(root.with_file_name("addons-part"));
    copied
}

fn copy_plain(from: &Path, to: &Path) -> Result<usize> {
    use std::os::windows::fs::MetadataExt as _;
    std::fs::create_dir_all(to)?;
    let mut files = 0;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let meta = std::fs::symlink_metadata(entry.path())?;
        if meta.file_attributes() & 0x400 != 0 {
            continue;
        }
        let to = to.join(entry.file_name());
        if meta.is_dir() {
            files += copy_plain(&entry.path(), &to)?;
        } else {
            std::fs::copy(entry.path(), &to)?;
            files += 1;
        }
    }
    Ok(files)
}

/// A sample snapshot for the pictures (tests only): 0, no packs; 1, packs
/// on, off, clashing and a link.
#[cfg(test)]
#[allow(dead_code)]
pub(super) fn sample(n: u32) {
    let at = |s: &str| PathBuf::from(format!(r"C:\Users\Player\AppData\Local\mudskipper\addons{s}"));
    let packs = if n == 0 {
        vec![]
    } else {
        vec![
            Shown { name: "car-pack".into(), dir: at(r"\car-pack"), on: true, files: 12, bytes: 5_150_000_000, ..Shown::default() },
            Shown { name: "lights-test".into(), dir: at(r"\lights-test"), on: true, files: 3, bytes: 40_000, lost: 1, ..Shown::default() },
            Shown { name: "old-try".into(), dir: at(r"\old-try"), on: false, files: 7, bytes: 2_000_000, links: vec!["shared".into()], ..Shown::default() },
            Shown { name: "linked".into(), dir: at(r"\linked"), on: true, refused: true, ..Shown::default() },
        ]
    };
    PACKS.set(Snapshot { root: Some(at("")), packs, forced: None });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_short() {
        assert_eq!(size_text(0), "0 KB");
        assert_eq!(size_text(1), "1 KB");
        assert_eq!(size_text(5 << 20), "5.0 MB");
        assert_eq!(size_text(5_150_000_000), "4.8 GB");
    }

    /// (2026-12-25) A folder is copied in whole as a pack of its own name, once.
    #[test]
    fn a_folder_becomes_a_pack() {
        let base = tempfile::tempdir().unwrap();
        let (from, root) = (base.path().join("Car Pack"), base.path().join("home").join("addons"));
        std::fs::create_dir_all(from.join("data")).unwrap();
        std::fs::write(from.join("data").join("car.bin"), b"car").unwrap();
        let name = pack_name(&from, &root).unwrap();
        assert_eq!(name, "Car Pack");
        bring(&from, &root, &name).unwrap();
        assert_eq!(std::fs::read(root.join("Car Pack").join("data").join("car.bin")).unwrap(), b"car");
        assert_eq!(std::fs::read_dir(root.parent().unwrap()).unwrap().count(), 1, "nothing is left beside the packs");
        assert_eq!(snapshot(Some(root.clone()), None).packs.len(), 1);
        assert!(pack_name(&from, &root).is_err(), "there already");
        assert!(pack_name(&root.join("Car Pack"), &root).is_err() && pack_name(base.path(), &root).is_err(), "one in the other");
        let empty = base.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(bring(&empty, &root, "empty").is_err() && !root.join("empty").exists());
    }

    #[test]
    fn a_snapshot_lists_packs_with_their_clashes() {
        let base = std::env::temp_dir().join(format!("addon-packs-launcher-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for (rel, bytes) in [(r"a\data\x.bin", &b"aa"[..]), (r"b\data\x.bin", b"b"), (r"b\data\y.bin", b"y"), (r"c\disabled", b"")] {
            let p = base.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        }
        let s = snapshot(Some(base.clone()), None);
        let names: Vec<&str> = s.packs.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "c"]);
        assert_eq!((s.packs[0].files, s.packs[0].bytes, s.packs[0].lost), (1, 2, 0));
        assert_eq!((s.packs[1].files, s.packs[1].lost), (2, 1));
        assert!(!s.packs[2].on && s.packs[2].files == 0);
        let _ = std::fs::remove_dir_all(&base);
    }
}
