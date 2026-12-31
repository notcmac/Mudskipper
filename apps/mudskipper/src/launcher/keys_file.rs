//! The files the keys in the game are kept in (2026-12-30): the engine's `controls.ini`, looked
//! for where the engine looks, and the settings of VISE's menu. A change writes its own lines and
//! leaves the rest of the file as it is.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use mudskipper_menu::keys::bind::{self, Edits, pad};

use super::settings_file::patiently;

const CONTROLS: &str = "controls.ini";
/// The game's folder in the engine's data folder.
const TITLE: &str = "7952987A";

/// Where the files are.
#[derive(Clone, Debug, Default)]
pub(super) struct Place {
    /// The launcher's own folder.
    pub(super) home: PathBuf,
    /// `CMAC_CONTROLS_INI` and `CMAC_DATA_DIR` as typed in the Extra settings.
    pub(super) named: Option<PathBuf>,
    pub(super) data: Option<PathBuf>,
    /// The folder the engine's program is in, once it is there.
    pub(super) engine: Option<PathBuf>,
    /// VISE's folder, whether or not it is there.
    pub(super) vise: Option<PathBuf>,
}

impl Place {
    /// The folder the engine works in: names without a folder are meant from there.
    fn own(&self) -> PathBuf {
        self.home.join("cmac")
    }

    /// The folder this launcher unpacks its engines into, each in one of its own that goes
    /// with the next update.
    fn engines(&self) -> PathBuf {
        self.home.join("cmac-engine")
    }

    fn root(&self) -> PathBuf {
        self.engine.as_deref().and_then(Path::parent).map_or_else(|| self.engines(), Path::to_path_buf)
    }

    /// The places the engine looks for a `controls.ini` in, in its order (`store` in the
    /// engine's `gameinput/mouse.rs`): the first that can be read is the one.
    fn looked_in(&self) -> Vec<PathBuf> {
        let (own, root) = (self.own(), self.root());
        let mut all: Vec<PathBuf> = self.named.iter().map(|named| own.join(named)).collect();
        all.push(root.join(CONTROLS));
        all.push(root.join("data").join(TITLE).join(CONTROLS));
        all.extend(self.engine.iter().map(|dir| dir.join(CONTROLS)));
        all.push(own.join(CONTROLS));
        let data = self.data.as_ref().map_or_else(|| own.join("data"), |data| own.join(data));
        all.push(data.join(TITLE).join(CONTROLS));
        all
    }

    /// The file the engine reads and what it holds. One that is there and can not be read is an
    /// error: it holds the player's keys, which another file would hide.
    fn found(&self, wait: bool) -> std::io::Result<Option<(PathBuf, Vec<u8>)>> {
        for path in self.looked_in() {
            if let Some(bytes) = read(&path, wait)? {
                return Ok(Some((path, bytes)));
            }
        }
        Ok(None)
    }

    /// The entries of the file the engine reads; none where there is no file. `wait`: a moment,
    /// where another program holds it (never in a paint).
    pub(super) fn entries(&self, wait: bool) -> std::io::Result<HashMap<String, String>> {
        Ok(self.found(wait)?.map(|(_, bytes)| bind::entries(&text_of(&bytes))).unwrap_or_default())
    }

    /// Makes `edits` in the file the engine reads, or in a new one in the first place it looks
    /// in. Returns whether a game that runs looks at that file.
    pub(super) fn change(&self, edits: &Edits) -> std::io::Result<bool> {
        let first = || self.named.as_ref().map_or_else(|| self.root().join(CONTROLS), |named| self.own().join(named));
        let (from, bytes) = self.found(true)?.map_or((None, Vec::new()), |(path, bytes)| (Some(path), bytes));
        // (Beside an engine this launcher unpacked, where the menu in the game wrote it until
        // 2026-12-30: that folder goes with the next update, so the file moves out of it. The
        // engine is told the same place, [`lasting`], and looks there while it runs.)
        let unpacked = self.root() == self.engines();
        let passing = |path: &Path| path.parent() == self.engine.as_deref() && unpacked;
        let (to, looked_at) = match from {
            Some(path) if !passing(&path) => (path, true),
            _ => (first(), unpacked || self.named.is_some()),
        };
        put(&to, &bind::edit_file(&bytes, edits))?;
        Ok(looked_at)
    }
}

/// The folder the engine `exe` is to keep its `controls.ini` in, for `MUD_CONTROLS_DIR`: where
/// this launcher unpacked it, the one over it, which stays. None for an engine of any other
/// place, which keeps it as it always did.
pub(super) fn lasting(home: &Path, exe: &Path) -> Option<PathBuf> {
    let engines = Place { home: home.to_owned(), ..Place::default() }.engines();
    (exe.parent()?.parent()? == engines).then_some(engines)
}

/// Before the engines' folders in `root` are cleared for another: the `controls.ini` the menu in
/// the game wrote into one of them until 2026-12-30 goes to where it stays, unless there is one.
/// Of several the last written, and one in the game's folder there before those, as the engine
/// has it. Returns the folder whose file could not be taken along.
pub(super) fn keep_controls(root: &Path) -> Option<PathBuf> {
    let to = root.join(CONTROLS);
    if to.exists() {
        return None;
    }
    let folders = std::fs::read_dir(root).ok()?.flatten().map(|e| e.path());
    let written = |dir: &PathBuf| std::fs::metadata(dir.join(CONTROLS)).ok().filter(|m| m.is_file())?.modified().ok();
    let titles = Some(root.join("data").join(TITLE)).filter(|dir| written(dir).is_some());
    let dir = titles.or_else(|| folders.filter_map(|dir| Some((written(&dir)?, dir))).max().map(|(_, dir)| dir))?;
    let kept = patiently(|| std::fs::read(dir.join(CONTROLS))).and_then(|bytes| put(&to, &bytes));
    kept.is_err().then_some(dir)
}

/// What the file `path` holds; none where there is none. `wait`: [`patiently`].
fn read(path: &Path, wait: bool) -> std::io::Result<Option<Vec<u8>>> {
    if !path.is_file() {
        return Ok(None);
    }
    let read = || std::fs::read(path);
    match if wait { patiently(read) } else { read() } {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        read => read.map(Some),
    }
}

/// The text of a `controls.ini` as the engine reads it.
fn text_of(bytes: &[u8]) -> String {
    let wide = |rest: &[u8], unit: fn([u8; 2]) -> u16| String::from_utf16_lossy(&rest.chunks_exact(2).map(|c| unit([c[0], c[1]])).collect::<Vec<_>>());
    match bytes {
        [0xFF, 0xFE, rest @ ..] => wide(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => wide(rest, u16::from_be_bytes),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Writes `bytes` as `path`, whole or not at all: beside it first, then put in its place. A file
/// its owner has locked against changes stays as it is.
fn put(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if std::fs::metadata(path).is_ok_and(|m| m.permissions().readonly()) {
        return Err(ErrorKind::PermissionDenied.into());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut staged = path.as_os_str().to_owned();
    staged.push(".new");
    let staged = PathBuf::from(staged);
    let done = std::fs::File::create(&staged)
        .and_then(|mut file| {
            std::io::Write::write_all(&mut file, bytes)?;
            file.sync_all()
        })
        .and_then(|()| patiently(|| std::fs::rename(&staged, path)));
    if done.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    done
}

// ---- VISE -----------------------------------------------------------------

/// The key and the buttons VISE's menu opens with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Vise {
    pub(super) key: u8,
    /// Which of [`VISE_COMBOS`].
    pub(super) combo: usize,
    /// Whether it opens on a controller at all.
    pub(super) pad: bool,
}

impl Default for Vise {
    /// VISE's own: Insert, RB and the d-pad's left.
    fn default() -> Vise {
        Vise { key: 0x2D, combo: 0, pad: true }
    }
}

/// The buttons VISE's menu knows, by its `gamepad_combo` (VISE 1.2.0).
pub(super) const VISE_COMBOS: [u32; 4] = [pad::RB | pad::LEFT, pad::RB | pad::A, pad::LB | pad::LEFT, pad::LB | pad::RIGHT];
/// Its last one opens the menu whichever is chosen.
pub(super) const VISE_ALWAYS: u32 = VISE_COMBOS[3];

fn vise_settings(dir: &Path) -> PathBuf {
    dir.join("plugins").join("vise-menu-settings.json")
}

impl Place {
    /// What VISE's menu opens with; none where VISE or its menu is not installed. `wait` as for
    /// [`Place::entries`].
    pub(super) fn vise(&self, wait: bool) -> std::io::Result<Option<Vise>> {
        let Some(dir) = self.vise.as_deref().filter(|dir| dir.join("vise_core.dll").is_file() && dir.join("plugins").join("vise-menu.asi").is_file()) else { return Ok(None) };
        Ok(Some(vise_of(&String::from_utf8_lossy(&read(&vise_settings(dir), wait)?.unwrap_or_default()))))
    }

    /// Writes what VISE's menu opens with. (VISE writes this file too while it runs: not then.)
    pub(super) fn change_vise(&self, to: Vise) -> std::io::Result<()> {
        let dir = self.vise.as_deref().ok_or(ErrorKind::NotFound)?;
        let path = vise_settings(dir);
        let mut text = match patiently(|| std::fs::read_to_string(&path)) {
            Err(e) if e.kind() == ErrorKind::NotFound => "{}".to_owned(),
            read => read?,
        };
        let was = vise_of(&text);
        let key = (to.key != was.key).then(|| ("toggle_vk", to.key.to_string()));
        let combo = (to.combo != was.combo).then(|| ("gamepad_combo", to.combo.to_string()));
        // (The buttons picked are to work.)
        let on = (to.pad != was.pad || combo.is_some()).then(|| ("gamepad_enabled", to.pad.to_string()));
        for (name, new) in [key, combo, on].into_iter().flatten() {
            text = with_value(&text, name, &new).ok_or(ErrorKind::InvalidData)?;
        }
        put(&path, text.as_bytes())
    }
}

/// What VISE's menu opens with by its settings `text`; its own where that says nothing.
fn vise_of(text: &str) -> Vise {
    let number = |name| value(text, name).and_then(|at| text[at].parse::<usize>().ok());
    let own = Vise::default();
    Vise {
        key: number("toggle_vk").and_then(|n| u8::try_from(n).ok()).filter(|&k| k != 0).unwrap_or(own.key),
        combo: number("gamepad_combo").filter(|&n| n < VISE_COMBOS.len()).unwrap_or(own.combo),
        pad: value(text, "gamepad_enabled").is_none_or(|at| &text[at] != "false"),
    }
}

/// Where the value of `name` stands in the JSON `text`: a number or a word.
fn value(text: &str, name: &str) -> Option<std::ops::Range<usize>> {
    let quoted = format!("\"{name}\"");
    let after = text.find(&quoted)? + quoted.len();
    let colon = after + text[after..].find(|c: char| !c.is_whitespace()).filter(|&n| text[after + n..].starts_with(':'))? + 1;
    let start = colon + text[colon..].find(|c: char| !c.is_whitespace())?;
    let end = start + text[start..].find(|c: char| !c.is_ascii_alphanumeric() && c != '-').unwrap_or(text.len() - start);
    (end > start).then_some(start..end)
}

/// `text` with the value of `name` among VISE's `ui` settings `new`; none where the file is not
/// one VISE writes.
fn with_value(text: &str, name: &str, new: &str) -> Option<String> {
    if let Some(at) = value(text, name) {
        return Some(format!("{}{new}{}", &text[..at.start], &text[at.end..]));
    }
    if text.contains(&format!("\"{name}\"")) {
        return None;
    }
    let (at, before, after) = match text.find("\"ui\"") {
        Some(ui) => (ui + text[ui..].find('{')? + 1, "", ""),
        None => (text.find('{')? + 1, "\"ui\":{", "}"),
    };
    let more = if text[at..].trim_start().starts_with('}') { "" } else { "," };
    Some(format!("{}{before}\"{name}\":{new}{after}{more}{}", &text[..at], &text[at..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mudskipper_menu::keys::bind::{Found, Hotkey, PadAction, resolve, resolve_pads};

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn place(home: &Path) -> Place {
        Place { home: home.to_owned(), engine: Some(home.join("cmac-engine").join("0123456789abcdef")), ..Place::default() }
    }

    /// A change goes into the file the engine reads first, and nothing else in it moves.
    #[test]
    fn a_change_keeps_every_other_line_of_the_players_file() {
        let dir = tempfile::tempdir().unwrap();
        let place = place(dir.path());
        let own = dir.path().join("cmac").join(CONTROLS);
        let text = "; my keys\r\n[mine]\r\nsensitivity = 1.25 ; fast\r\nHotkey_Specs = F5 ; the PC\r\nnobody_knows=this\r\njump = B";
        write(&own, text.as_bytes());
        let found = resolve(&place.entries(false).unwrap());
        assert_eq!(found.keys, Found::default().keys);
        let change = found.rebind(Hotkey::Specs, 0, b'K').unwrap();
        assert!(place.change(&change.edits).unwrap(), "the file the engine has");
        assert_eq!(std::fs::read_to_string(&own).unwrap(), text.replace("Hotkey_Specs = F5 ;", "hotkey_specs = K ;"));
        assert_eq!(resolve(&place.entries(false).unwrap()).shown(Hotkey::Specs), [b'K']);
        // A new line stands at the end, with the file's own line ends.
        let change = resolve_pads(&place.entries(false).unwrap()).rebind(PadAction::Menu, 0, pad::LB | pad::X).unwrap();
        place.change(&change.edits).unwrap();
        let now = std::fs::read_to_string(&own).unwrap();
        assert!(now.ends_with("jump = B\r\npad_menu = LB+X, LB+RB+View\r\n"), "{now:?}");
        assert!(!dir.path().join("cmac-engine").exists() && !own.with_extension("ini.new").exists());
    }

    #[test]
    fn the_first_file_the_engine_looks_for_is_the_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut place = place(dir.path());
        place.named = Some("keys/mine.ini".into());
        let all = place.looked_in();
        let from = |p: &Path| p.strip_prefix(dir.path()).unwrap().to_string_lossy().replace('\\', "/");
        assert_eq!(
            all.iter().map(|p| from(p)).collect::<Vec<_>>(),
            [
                "cmac/keys/mine.ini",
                "cmac-engine/controls.ini",
                "cmac-engine/data/7952987A/controls.ini",
                "cmac-engine/0123456789abcdef/controls.ini",
                "cmac/controls.ini",
                "cmac/data/7952987A/controls.ini",
            ]
        );
        for (n, path) in all.iter().enumerate().rev() {
            write(path, format!("hotkey_specs = {n}").as_bytes());
            assert_eq!(place.entries(false).unwrap()["hotkey_specs"], n.to_string());
        }
    }

    /// The engine is told the folder over its own, where this launcher unpacked it and only there.
    #[test]
    fn an_unpacked_engine_is_told_the_folder_that_stays() {
        let home = Path::new("D:/play/mudskipper");
        let engines = home.join("cmac-engine");
        assert_eq!(lasting(home, &engines.join("0123456789abcdef").join("cmac.exe")), Some(engines.clone()));
        for other in [engines.join("cmac.exe"), "D:/cmac/release/cmac.exe".into(), home.join("cmac/cmac.exe"), "cmac.exe".into()] {
            assert_eq!(lasting(home, &other), None, "{}", other.display());
        }
    }

    /// An update clears the engines' folders: the last keys set in the game are taken along.
    #[test]
    fn the_keys_of_an_engine_that_goes_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("cmac-engine");
        let stays = root.join(CONTROLS);
        assert_eq!(keep_controls(&root), None, "no folder yet");
        std::fs::create_dir_all(root.join("0")).unwrap();
        assert_eq!(keep_controls(&root), None);
        assert!(!stays.exists(), "none was set");
        write(&root.join("1").join(CONTROLS), b"jump = A\n");
        write(&root.join("2").join(CONTROLS), b"jump = B\n");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(root.join("2").join(CONTROLS)).unwrap().set_modified(old).unwrap();
        assert_eq!(keep_controls(&root), None);
        assert_eq!(std::fs::read(&stays).unwrap(), b"jump = A\n");
        std::fs::remove_file(&stays).unwrap();
        let titles = root.join("data").join(TITLE);
        write(&titles.join(CONTROLS), b"jump = C\n");
        assert_eq!(keep_controls(&root), None);
        assert_eq!(std::fs::read(&stays).unwrap(), b"jump = C\n");
        std::fs::remove_dir_all(root.join("data")).unwrap();
        // One that stays already is the player's.
        write(&stays, b"jump = E\n");
        assert_eq!(keep_controls(&root), None);
        assert_eq!(std::fs::read(&stays).unwrap(), b"jump = E\n");
        // It can not be written: the folder that holds the keys is named.
        std::fs::remove_file(&stays).unwrap();
        std::fs::create_dir_all(root.join("controls.ini.new")).unwrap();
        assert_eq!(keep_controls(&root), Some(root.join("1")));
    }

    /// None yet: made in the first place the engine looks in. One beside the unpacked engine
    /// moves there with all it holds, also under a game, which looks there.
    #[test]
    fn a_new_file_stands_where_an_update_leaves_it() {
        let dir = tempfile::tempdir().unwrap();
        let place = place(dir.path());
        let stays = dir.path().join("cmac-engine").join(CONTROLS);
        let edits: Edits = vec![("hotkey_specs", Some("K".to_owned()))];
        assert!(place.change(&edits).unwrap(), "a running game looks for it");
        assert_eq!(std::fs::read_to_string(&stays).unwrap(), "hotkey_specs = K\r\n");
        std::fs::remove_file(&stays).unwrap();
        let beside = place.engine.as_ref().unwrap().join(CONTROLS);
        write(&beside, b"jump = B\n");
        assert!(place.change(&edits).unwrap());
        assert_eq!(std::fs::read(&stays).unwrap(), b"jump = B\nhotkey_specs = K\n");
        assert_eq!(std::fs::read(&beside).unwrap(), b"jump = B\n");
        place.change(&vec![("hotkey_specs", None)]).unwrap();
        assert_eq!(std::fs::read(&stays).unwrap(), b"jump = B\n");
        // An engine of another folder keeps its file, and does not look for a new one.
        let other = Place { engine: Some(dir.path().join("tree/release")), ..place.clone() };
        assert!(!other.change(&edits).unwrap());
        std::fs::remove_file(dir.path().join("tree").join(CONTROLS)).unwrap();
        let its = dir.path().join("tree/release").join(CONTROLS);
        write(&its, b"");
        assert!(other.change(&edits).unwrap());
        assert_eq!(std::fs::read(&its).unwrap(), b"hotkey_specs = K\r\n");
    }

    #[test]
    fn a_locked_file_stays_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let place = place(dir.path());
        let path = dir.path().join("cmac-engine").join(CONTROLS);
        write(&path, b"jump = B\n");
        let lock = |on| {
            let mut may = std::fs::metadata(&path).unwrap().permissions();
            may.set_readonly(on);
            std::fs::set_permissions(&path, may).unwrap();
        };
        lock(true);
        assert!(place.change(&vec![("hotkey_specs", None)]).is_err());
        lock(false);
        assert_eq!(std::fs::read(&path).unwrap(), b"jump = B\n");
    }

    /// One another program keeps for itself is no reason for a second one, which would hide it.
    #[test]
    fn a_file_that_can_not_be_read_is_not_none() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let place = place(dir.path());
        let edits: Edits = vec![("hotkey_specs", Some("K".to_owned()))];
        let stays = dir.path().join("cmac-engine").join(CONTROLS);
        for path in [stays.clone(), dir.path().join("cmac").join(CONTROLS)] {
            write(&path, b"jump = B\n");
            let held = std::fs::File::options().read(true).share_mode(0).open(&path).unwrap();
            assert!(place.entries(false).is_err() && place.change(&edits).is_err(), "{}", path.display());
            drop(held);
            assert_eq!(std::fs::read(&path).unwrap(), b"jump = B\n");
            assert!(path == stays || !stays.exists());
            std::fs::remove_file(&path).unwrap();
        }
        assert!(place.entries(false).unwrap().is_empty());
    }

    /// VISE's file: its two numbers change, the rest of it stays.
    #[test]
    fn vises_keys_are_written_into_its_own_file() {
        let dir = tempfile::tempdir().unwrap();
        let vise = dir.path().join("VISE");
        let place = Place { vise: Some(vise.clone()), ..place(dir.path()) };
        assert_eq!(place.vise(false).unwrap(), None, "not installed");
        write(&vise.join("vise_core.dll"), b"MZ");
        write(&vise.join("plugins/vise-menu.asi"), b"MZ");
        assert_eq!(place.vise(false).unwrap(), Some(Vise::default()), "no settings yet");
        let file = vise_settings(&vise);
        for (text, after) in [
            ("{\n  \"ui\": {\n    \"toggle_vk\": 45,\n    \"gamepad_enabled\": false,\n    \"gamepad_combo\" : 0,\n    \"scale\": 1.5\n  },\n  \"x\": [1]\n}\n", None),
            ("{\"ui\":{\"toggle_vk\":45,\"gamepad_enabled\":true,\"gamepad_combo\":0}}", None),
            ("{\"ui\":{}}", Some("{\"ui\":{\"gamepad_enabled\":true,\"gamepad_combo\":1,\"toggle_vk\":118}}")),
            ("{}", Some("{\"ui\":{\"gamepad_enabled\":true,\"gamepad_combo\":1,\"toggle_vk\":118}}")),
        ] {
            write(&file, text.as_bytes());
            assert_eq!(place.vise(false).unwrap().unwrap().pad, !text.contains("false"));
            place.change_vise(Vise { key: 0x76, combo: 1, pad: true }).unwrap();
            let now = std::fs::read_to_string(&file).unwrap();
            let same = text.replace("45", "118").replace("combo\" : 0", "combo\" : 1").replace("combo\":0", "combo\":1").replace("false", "true");
            assert_eq!(now, after.map_or(same, str::to_owned));
            assert_eq!(place.vise(false).unwrap(), Some(Vise { key: 0x76, combo: 1, pad: true }));
        }
        write(&file, b"no settings");
        assert!(place.change_vise(Vise { key: 0x76, ..Vise::default() }).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"no settings");
        std::fs::remove_file(&file).unwrap();
        place.change_vise(Vise { key: 0x76, ..Vise::default() }).unwrap();
        assert_eq!(place.vise(false).unwrap(), Some(Vise { key: 0x76, ..Vise::default() }));
        // The controller alone: on with the buttons it has, and a new key leaves it off.
        write(&file, b"{\"ui\":{\"toggle_vk\":45,\"gamepad_enabled\":false,\"gamepad_combo\":2}}");
        let off = Vise { key: 0x2D, combo: 2, pad: false };
        for to in [Vise { key: 0x76, ..off }, Vise { pad: true, ..off }, off] {
            place.change_vise(to).unwrap();
            assert_eq!(place.vise(false).unwrap(), Some(to));
        }
    }
}
