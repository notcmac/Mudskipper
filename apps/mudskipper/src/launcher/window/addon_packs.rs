//! The add-on data packs on the Mods page (2026-12-19): each pack in
//! `%LOCALAPPDATA%\mudskipper\addons` with its files, an on/off switch (its
//! `disabled` marker) and an Open folder button, as the VISE group is drawn
//! (`library.rs`). Painted from a snapshot ([`refresh`]); a pack is only
//! listed, never read past its file names and sizes, and never changed but
//! for its marker. Both engines read the packs at their next start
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
    /// A pack's folder, by its place.
    Open(usize),
    /// The packs' folder (made where it is missing).
    OpenRoot,
}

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
    let switch = if super::super::cmac::chosen(c) { "CMAC_NO_ADDONS" } else { "MUD_NO_ADDONS" };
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
/// the controls may be used. (Until the Mods page in `library.rs` calls
/// it, nothing does.)
#[allow(dead_code)]
pub(super) fn draw_packs(ui: &mut Ui, x: i32, at: &mut i32, w: i32, idle: bool) {
    PACKS.with_borrow(|s| draw(ui, x, at, w, s, idle));
}

fn draw(ui: &mut Ui, x: i32, at: &mut i32, w: i32, s: &Snapshot, idle: bool) {
    let open = || Button::secondary(t("launcher.runtimes.open_folder")).icon(Icon::Folder);
    let root = s.root.as_ref().map(|r| r.display().to_string()).unwrap_or_default();
    let forced = s.forced.map(|sw| mudskipper_core::i18n::format("launcher.mods.forced", &[&sw]));
    let any_on = s.forced.is_none() && s.packs.iter().any(|p| p.on && !p.refused);
    let mut rows: Vec<(Row<'_>, Ctl<'_>)> = vec![(
        Row::new(t("launcher.mods.addons"))
            .dot(if any_on { Tone::Good } else { Tone::Idle }, false)
            .text(t("launcher.mods.addons.text"))
            .note(forced.as_deref().unwrap_or(&root)),
        Ctl { switch: None, buttons: vec![(open().enabled(idle && s.root.is_some()), Action::OpenRoot)] },
    )];
    // Each pack's words, kept while the rows borrow them.
    let words: Vec<(String, String, String)> = s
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
            (files, notes.join(" "), p.dir.display().to_string())
        })
        .collect();
    let inactive = t("launcher.mods.inactive");
    for (i, (p, (files, notes, dir))) in s.packs.iter().zip(&words).enumerate() {
        let mut r = Row::new(&p.name).tag(files, Tone::Idle).text(notes).note(dir);
        if p.refused || (p.lost > 0 && p.on) {
            r = r.dot(Tone::Warn, false);
        } else if p.on && s.forced.is_some() {
            r = r.tag(inactive, Tone::Idle);
        }
        rows.push((
            r,
            Ctl {
                switch: Some((p.on, idle && !p.refused, Action::Toggle(i))),
                buttons: vec![(open().enabled(idle), Action::Open(i))],
            },
        ));
    }
    if s.packs.is_empty() {
        rows.push((Row::new(t("launcher.mods.addons.none")).enabled(false), Ctl { switch: None, buttons: vec![] }));
    }
    group(ui, x, at, w, rows);
}

/// A button of the group: a pack turned on or off, or a folder opened.
pub(super) fn act(window: HWND, a: Action) {
    if BUSY.load(Ordering::Acquire) {
        return;
    }
    if let Err(e) = perform(window, a) {
        say(window, &format!("{e:#}"));
    }
    refresh(&chosen(window));
    again(window);
}

fn perform(window: HWND, a: Action) -> Result<()> {
    let open = |dir: &Path| {
        if !open_folder(window, dir) {
            say(window, &dir.display().to_string());
        }
    };
    match a {
        Action::Toggle(i) => {
            if let Some((dir, on)) = PACKS.with_borrow(|s| s.packs.get(i).map(|p| (p.dir.clone(), p.on))) {
                packs::set_enabled(&dir, !on)?;
            }
        }
        Action::Open(i) => {
            if let Some(dir) = PACKS.with_borrow(|s| s.packs.get(i).map(|p| p.dir.clone())) {
                open(&dir);
            }
        }
        Action::OpenRoot => {
            if let Some(root) = PACKS.with_borrow(|s| s.root.clone()) {
                std::fs::create_dir_all(&root)?;
                open(&root);
            }
        }
    }
    Ok(())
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
