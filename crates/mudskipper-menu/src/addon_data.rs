//! Add-on data packs (2026-12-19): folders the game reads in place of its
//! own files, read-only, for players who make their own data.
//!
//! A pack is a folder `%LOCALAPPDATA%\mudskipper\addons\<pack>\` laid out like
//! the game's folder (the title's `G:` drive): `addons\<pack>\a\b.ext` is read
//! where the game opens `G:\a\b.ext`, and a file the game's folder lacks is
//! added. Packs are taken in name order (case ignored); where two hold the
//! same file the first wins and the other is named in the log. A file named
//! `disabled` at a pack's top turns that pack off. Links (junctions, symbolic
//! links, any reparse point) inside a pack are left out, and a pack that is a
//! link itself is not taken at all, so a pack never reaches outside its folder.
//!
//! This module only lists and plans: the launcher shows the packs, and each
//! engine's file layer (`cmac-hle`, `mudskipper-hle` `modules::addon_data`)
//! serves the plan. Nothing here writes into a pack but its `disabled` marker.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The packs' folder in the user's Mudskipper folder.
pub const DIR: &str = "addons";
/// The marker file that turns a pack off.
pub const DISABLED: &str = "disabled";
/// How deep a pack's folders are followed.
const DEPTH: usize = 32;
/// How many files a pack may hold before the rest is left out.
const MOST_FILES: usize = 200_000;

/// `%LOCALAPPDATA%\mudskipper\addons`.
pub fn root() -> Option<PathBuf> {
    crate::store::user_dir().map(|d| d.join(DIR))
}

/// A file of a pack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackFile {
    /// Its path in the pack, as on disk, `\` between the parts.
    pub rel: String,
    /// [`key_of`] its path: what the game's path is matched on.
    pub key: String,
    pub host: PathBuf,
    pub size: u64,
}

/// A pack as found on disk.
#[derive(Clone, Debug, Default)]
pub struct Pack {
    pub name: String,
    pub dir: PathBuf,
    /// No `disabled` marker.
    pub enabled: bool,
    /// The pack's folder is a link: it is never taken.
    pub refused: bool,
    pub files: Vec<PackFile>,
    /// Links found inside and left out (their paths in the pack).
    pub links: Vec<String>,
    /// More than [`MOST_FILES`] files, or folders deeper than [`DEPTH`]:
    /// the rest was left out.
    pub truncated: bool,
    pub bytes: u64,
}

impl Pack {
    /// Taken at the next start: on and not a link.
    pub fn mounts(&self) -> bool {
        self.enabled && !self.refused
    }
}

/// The game's path `path` (after the drive, `\` or `/` between the parts)
/// as a pack's files are matched: lower case, `\` between the parts, no
/// empty or `.` parts, `..` taking the part before it away (stopping at the
/// top, as the file layer's own clean-up does), no separator at either end.
pub fn key_of(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split(['\\', '/']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts.join("\\").to_lowercase()
}

/// Whether a file system entry is a link of any kind (a reparse point).
fn is_link(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || meta.file_type().is_symlink()
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

/// Every pack in `root`, in the order they are taken (name, case ignored).
/// A missing `root` has none.
pub fn list(root: &Path) -> Vec<Pack> {
    let mut packs: Vec<Pack> = Vec::new();
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_link(&meta) {
            // A link to a folder is refused whole; a link to a file at the
            // top is no pack.
            if entry.path().is_dir() {
                packs.push(Pack { name, dir: entry.path(), refused: true, enabled: !entry.path().join(DISABLED).exists(), ..Pack::default() });
            }
            continue;
        }
        if !meta.is_dir() {
            continue;
        }
        packs.push(scan(name, entry.path()));
    }
    packs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.name.cmp(&b.name)));
    packs
}

/// One pack's files.
fn scan(name: String, dir: PathBuf) -> Pack {
    let mut pack = Pack { enabled: !dir.join(DISABLED).exists(), name, dir: dir.clone(), ..Pack::default() };
    walk(&dir, "", 0, &mut pack);
    pack.files.sort_by(|a, b| a.key.cmp(&b.key));
    pack.bytes = pack.files.iter().map(|f| f.size).sum();
    pack
}

fn walk(dir: &Path, rel: &str, depth: usize, pack: &mut Pack) {
    if depth > DEPTH {
        pack.truncated = true;
        return;
    }
    let mut entries: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let child = if rel.is_empty() { name.clone() } else { format!("{rel}\\{name}") };
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        if is_link(&meta) {
            pack.links.push(child);
            continue;
        }
        if meta.is_dir() {
            walk(&path, &child, depth + 1, pack);
        } else if meta.is_file() {
            if rel.is_empty() && name.eq_ignore_ascii_case(DISABLED) {
                continue;
            }
            if pack.files.len() >= MOST_FILES {
                pack.truncated = true;
                return;
            }
            pack.files.push(PackFile { key: key_of(&child), rel: child, host: path, size: meta.len() });
        }
    }
}

/// Turns the pack in `dir` on (its `disabled` marker removed) or off (the
/// marker written).
pub fn set_enabled(dir: &Path, on: bool) -> std::io::Result<()> {
    let marker = dir.join(DISABLED);
    if on {
        match std::fs::remove_file(&marker) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    } else if marker.exists() {
        Ok(())
    } else {
        std::fs::write(marker, b"")
    }
}

/// A file the game reads from a pack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mapped {
    pub key: String,
    pub rel: String,
    pub host: PathBuf,
    /// Its pack, an index into [`Plan::mounted`].
    pub pack: usize,
    /// The game's folder has a file of that path, which this one replaces
    /// (always false when the plan was made without the game's folder).
    pub replaces: bool,
}

/// A name a pack adds to one of the game's folders (or to a folder only
/// packs have), for its listings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Extra {
    /// As on disk.
    pub name: String,
    pub dir: bool,
    pub host: PathBuf,
}

/// A pack taken.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mounted {
    pub name: String,
    pub dir: PathBuf,
    /// Its files the game reads (not those an earlier pack already serves).
    pub files: usize,
    /// Of those, the ones that replace a file of the game's.
    pub replaces: usize,
    /// Its files an earlier pack serves instead.
    pub lost: usize,
    pub links: usize,
}

/// Two packs with the same file: the first is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Collision {
    pub key: String,
    pub winner: String,
    pub loser: String,
}

/// What the game reads from the packs.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub mounted: Vec<Mounted>,
    /// By key.
    pub files: Vec<Mapped>,
    /// Folders only packs have: the key and the folder of the first pack
    /// that has it.
    pub dirs: Vec<(String, PathBuf)>,
    /// What packs add to each folder's listing, by the folder's key (`""`
    /// for the top).
    pub extras: BTreeMap<String, Vec<Extra>>,
    pub collisions: Vec<Collision>,
}

/// The plan for `packs` (in the order [`list`] gives them): every pack that
/// [`Pack::mounts`], the first holding a path winning it. `title` is the
/// game's folder, to tell replaced files from added ones and to list what
/// packs add; without it every file counts as added.
pub fn plan(packs: &[Pack], title: Option<&Path>) -> Plan {
    let mut out = Plan::default();
    let mut owner: HashMap<String, usize> = HashMap::new();
    let mut dirs: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut extras: BTreeMap<String, Vec<Extra>> = BTreeMap::new();
    let mut listed: HashSet<String> = HashSet::new();
    let in_title = |rel: &str, dir: bool| {
        title.is_some_and(|t| {
            let p = rel.split('\\').fold(t.to_path_buf(), |p, s| p.join(s));
            if dir { p.is_dir() } else { p.exists() }
        })
    };
    for pack in packs.iter().filter(|p| p.mounts()) {
        let index = out.mounted.len();
        let mut mounted = Mounted { name: pack.name.clone(), dir: pack.dir.clone(), links: pack.links.len(), ..Mounted::default() };
        for file in &pack.files {
            if let Some(&first) = owner.get(&file.key) {
                mounted.lost += 1;
                out.collisions.push(Collision { key: file.key.clone(), winner: out.mounted[first].name.clone(), loser: pack.name.clone() });
                continue;
            }
            owner.insert(file.key.clone(), index);
            let replaces = in_title(&file.rel, false);
            mounted.files += 1;
            mounted.replaces += usize::from(replaces);
            if !replaces {
                // The new name in its folder's listing, and every folder on
                // the way that the game's folder lacks in its parent's.
                let parts: Vec<&str> = file.rel.split('\\').collect();
                for depth in 1..=parts.len() {
                    let rel = parts[..depth].join("\\");
                    let key = key_of(&rel);
                    let is_dir = depth < parts.len();
                    if is_dir && in_title(&rel, true) {
                        continue;
                    }
                    if !listed.insert(key.clone()) {
                        continue;
                    }
                    let host = parts[..depth].iter().fold(pack.dir.clone(), |p, s| p.join(s));
                    if is_dir {
                        dirs.insert(key.clone(), host.clone());
                    }
                    let parent = key_of(&parts[..depth - 1].join("\\"));
                    extras.entry(parent).or_default().push(Extra { name: parts[depth - 1].to_owned(), dir: is_dir, host });
                }
            }
            out.files.push(Mapped { key: file.key.clone(), rel: file.rel.clone(), host: file.host.clone(), pack: index, replaces });
        }
        out.mounted.push(mounted);
    }
    out.files.sort_by(|a, b| a.key.cmp(&b.key));
    out.dirs = dirs.into_iter().collect();
    out.extras = extras;
    out
}

/// Whether a listing's name `name` matches the pattern `pattern` (the last
/// part of a `FindFirstFile` path): `*` any run, `?` one character, case
/// ignored; `*.*` and `*` match every name, as on Windows.
pub fn matches(pattern: &str, name: &str) -> bool {
    if pattern == "*" || pattern == "*.*" {
        return true;
    }
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    let (mut pi, mut ni) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A fresh empty folder under the system's temporary folder.
    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Temp {
            static N: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "addon-data-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Temp(dir)
        }

        fn file(&self, rel: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            path
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn keys_are_lower_case_with_one_separator_and_cannot_climb() {
        assert_eq!(key_of(r"\Data\Packs.RPF"), r"data\packs.rpf");
        assert_eq!(key_of("data//sub/./x.bin"), r"data\sub\x.bin");
        assert_eq!(key_of(r"..\..\Windows\win.ini"), r"windows\win.ini");
        assert_eq!(key_of(r"a\..\..\b"), "b");
        assert_eq!(key_of(r"\"), "");
        assert_eq!(key_of(r"dir\"), "dir");
    }

    #[test]
    fn patterns_match_as_find_first_file_does() {
        assert!(matches("*", "anything"));
        assert!(matches("*.*", "noext"));
        assert!(matches("*.rpf", "Packs.RPF"));
        assert!(!matches("*.rpf", "packs.rpf.bak"));
        assert!(matches("pa?ks.*", "packs.rpf"));
        assert!(!matches("pa?ks", "paks"));
        assert!(matches("a*b*c", "aXXbYYc"));
        assert!(!matches("a*b*c", "aXXbYY"));
        assert!(matches("exact.txt", "EXACT.TXT"));
    }

    #[test]
    fn packs_are_listed_in_name_order_with_their_files_and_switch() {
        let t = Temp::new();
        t.file(r"zeta\a.bin", b"z");
        t.file(r"Alpha\data\b.bin", b"bb");
        t.file(r"Alpha\disabled", b"");
        t.file("loose-file.txt", b"not a pack");
        let packs = list(&t.0);
        let names: Vec<&str> = packs.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "zeta"]);
        assert!(!packs[0].enabled, "the marker turns it off");
        assert!(packs[1].enabled);
        // The marker is not one of the pack's files.
        assert_eq!(packs[0].files.len(), 1);
        assert_eq!(packs[0].files[0].key, r"data\b.bin");
        assert_eq!(packs[0].files[0].rel, r"data\b.bin");
        assert_eq!(packs[0].bytes, 2);
        set_enabled(&packs[0].dir, true).unwrap();
        set_enabled(&packs[1].dir, false).unwrap();
        set_enabled(&packs[1].dir, false).unwrap();
        let packs = list(&t.0);
        assert!(packs[0].enabled && !packs[1].enabled);
        assert!(list(&t.0.join("missing")).is_empty());
    }

    #[test]
    fn the_first_pack_wins_a_shared_path_and_the_other_is_named() {
        let t = Temp::new();
        let title = t.0.join("title");
        t.file(r"title\data\stock.bin", b"stock");
        t.file(r"addons\a\Data\STOCK.bin", b"a");
        t.file(r"addons\b\data\stock.bin", b"b");
        t.file(r"addons\b\data\new.bin", b"b-new");
        t.file(r"addons\c\data\x.bin", b"c");
        t.file(r"addons\c\disabled", b"");
        let packs = list(&t.0.join("addons"));
        let plan = plan(&packs, Some(&title));
        assert_eq!(plan.mounted.len(), 2, "c is off");
        let stock = plan.files.iter().find(|f| f.key == r"data\stock.bin").unwrap();
        assert_eq!(plan.mounted[stock.pack].name, "a");
        assert!(stock.replaces);
        assert_eq!(plan.collisions, [Collision { key: r"data\stock.bin".into(), winner: "a".into(), loser: "b".into() }]);
        assert_eq!((plan.mounted[0].files, plan.mounted[0].replaces, plan.mounted[0].lost), (1, 1, 0));
        assert_eq!((plan.mounted[1].files, plan.mounted[1].replaces, plan.mounted[1].lost), (1, 0, 1));
        // Only the new file is added to the game's `data` listing.
        let names: Vec<&str> = plan.extras[r"data"].iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["new.bin"]);
        assert!(plan.dirs.is_empty(), "data is the game's own folder");
    }

    #[test]
    fn folders_only_packs_have_are_listed_and_mapped() {
        let t = Temp::new();
        let title = t.0.join("title");
        std::fs::create_dir_all(&title).unwrap();
        t.file(r"addons\p\newdir\sub\f.bin", b"f");
        let plan = plan(&list(&t.0.join("addons")), Some(&title));
        let dirs: Vec<&str> = plan.dirs.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(dirs, ["newdir", r"newdir\sub"]);
        assert_eq!(plan.extras[""], [Extra { name: "newdir".into(), dir: true, host: t.0.join(r"addons\p\newdir") }]);
        assert_eq!(plan.extras["newdir"][0].name, "sub");
        assert_eq!(plan.extras[r"newdir\sub"][0].name, "f.bin");
        assert!(!plan.files[0].replaces);
    }

    #[cfg(windows)]
    #[test]
    fn links_inside_a_pack_and_linked_packs_are_left_out() {
        let t = Temp::new();
        t.file(r"outside\secret.bin", b"s");
        t.file(r"addons\p\real.bin", b"r");
        let junction = |link: &Path, target: &Path| {
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .is_ok_and(|o| o.status.success())
        };
        if !junction(&t.0.join(r"addons\p\inside"), &t.0.join("outside"))
            || !junction(&t.0.join(r"addons\linked"), &t.0.join("outside"))
        {
            eprintln!("no junctions here; skipped");
            return;
        }
        let packs = list(&t.0.join("addons"));
        let linked = packs.iter().find(|p| p.name == "linked").unwrap();
        assert!(linked.refused && !linked.mounts());
        let p = packs.iter().find(|p| p.name == "p").unwrap();
        assert_eq!(p.links, ["inside"]);
        assert_eq!(p.files.iter().map(|f| f.key.as_str()).collect::<Vec<_>>(), ["real.bin"]);
        let plan = plan(&packs, None);
        assert_eq!(plan.mounted.len(), 1);
        assert!(plan.files.iter().all(|f| !f.key.contains("secret")));
    }
}
