//! The warm manifests of other settings, builds and drivers, kept beside the
//! one in use (`CMAC_KEEP_MANIFESTS`: how many, 8 unless set, 32 at most, `0`
//! none, as before 2026-12-22).
//!
//! There is one `warm-manifest-v1.bin` for all, which the launcher reads too:
//! a start under another identity ([`super::Parts`]) found it to be another's
//! and wrote its own over it, and the next start with the first settings
//! described every pipeline again, a minute or more. Now the one found is
//! copied to `warm-manifest-kept-<its identity>.bin` first, and a start whose
//! own identity was kept takes that copy back. A copy is read only by the
//! identity it was written under, as the manifest itself, and what it names is
//! still looked for on disk pipeline by pipeline.
//!
//! The copy: [`KEPT_MAGIC`], the manifest's bytes, their blake3 hash. The
//! copies used least lately go when there are more than asked for; the names
//! they had go into `warm-manifest-names-v1.bin` first, by which a clean-up
//! on request (`crate::cache_gc`) knows the files that were a pipeline's once.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0,
//! `crates/larp-gpu/src/pipeline/manifest.rs` (`KEEP_MANIFESTS`,
//! `trim_manifests`, and the graphics history of its `cache_gc.rs`, 6ab517f
//! and 1cf1023), which names every manifest by its identity; here the file in
//! use keeps its name and form for the launcher (2026-12-22).

use super::{Entries, HEADER, IDENTITY, MAGIC, RECORD, write_whole};
use crate::cache_gc::{Known, Name};
use std::collections::HashSet;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const PREFIX: &str = "warm-manifest-kept-";
const KEPT_MAGIC: &[u8; 8] = b"VICKEP01";
const NAMES_FILE: &str = "warm-manifest-names-v1.bin";
const NAMES_MAGIC: &[u8; 8] = b"VICNAM01";
/// The most names the names file holds (32 MB).
const MOST_NAMES: usize = 2_000_000;
/// A file longer than this is none of ours.
const MOST_BYTES: u64 = 64 << 20;

/// `CMAC_KEEP_MANIFESTS`.
pub(super) fn most_for(value: Option<&str>) -> usize {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("off" | "false" | "no") => 0,
        Some(v) => v.parse::<usize>().map_or(8, |n| n.min(32)),
        None => 8,
    }
}

fn path_of(dir: &Path, identity: &[u8; IDENTITY]) -> PathBuf {
    dir.join(format!("{PREFIX}{}.bin", blake3::Hash::from_bytes(*identity).to_hex()))
}

/// The identity a file's name says it is kept under.
fn identity_of(name: &str) -> Option<[u8; IDENTITY]> {
    let hex = name.strip_prefix(PREFIX)?.strip_suffix(".bin")?;
    Some(*blake3::Hash::from_hex(hex).ok()?.as_bytes())
}

/// A manifest's bytes read strictly: its identity and entries, `None` where
/// it is not whole or has none (the manifest in use is read with a torn end
/// left out; a copy is kept, or a file deleted, only by a whole one).
fn whole(manifest: &[u8]) -> Option<([u8; IDENTITY], Entries)> {
    let identity: [u8; IDENTITY] = manifest.get(MAGIC.len()..HEADER)?.try_into().ok()?;
    let records = &manifest[HEADER..];
    if records.is_empty() || !records.len().is_multiple_of(RECORD) {
        return None;
    }
    Some((identity, super::decode(manifest, &identity)?))
}

fn sealed(magic: &[u8; 8], body: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(magic.len() + body.len() + blake3::OUT_LEN);
    bytes.extend_from_slice(magic);
    bytes.extend_from_slice(body);
    bytes.extend_from_slice(blake3::hash(body).as_bytes());
    bytes
}

/// The body of a file [`sealed`] wrote, if it is that, byte for byte.
fn unsealed<'a>(magic: &[u8; 8], bytes: &'a [u8]) -> Option<&'a [u8]> {
    let (body, digest) = bytes.strip_prefix(magic)?.split_last_chunk::<{ blake3::OUT_LEN }>()?;
    (blake3::hash(body).as_bytes() == digest).then_some(body)
}

/// The entries kept under `identity` in the file at `path`.
fn read(path: &Path, identity: &[u8; IDENTITY]) -> Option<Entries> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MOST_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let (named, entries) = whole(unsealed(KEPT_MAGIC, &bytes)?)?;
    (named == *identity).then_some(entries)
}

/// The manifest in use (`manifest`, its file's bytes, if there is one) is not
/// `identity`'s: it is kept, and `identity`'s own is given back if it was
/// kept. Called once a run, before its pipelines are looked up and before the
/// world. A copy that cannot be written is only said: the start goes on as it
/// did without.
pub(super) fn exchange(dir: &Path, manifest: Option<&[u8]>, identity: &[u8; IDENTITY], most: usize) -> Option<Entries> {
    if most == 0 {
        return None;
    }
    let mut spared = vec![*identity];
    if let Some((theirs, manifest)) = manifest.and_then(|m| Some((whole(m)?.0, m)))
        && theirs != *identity
    {
        let path = path_of(dir, &theirs);
        match write_whole(&path, &sealed(KEPT_MAGIC, manifest)) {
            Ok(()) => spared.push(theirs),
            Err(e) => {
                tracing::warn!(error = %e, path = %path.display(), "pipeline warm manifest: the one of the last settings is not kept")
            }
        }
    }
    let path = path_of(dir, identity);
    let entries = read(&path, identity);
    if entries.is_some() {
        // Used now: the least lately used go first.
        let _ = File::options().write(true).open(&path).and_then(|f| f.set_modified(SystemTime::now()));
    }
    trim(dir, &spared, most);
    entries
}

/// The copies in `dir`: their files, identities and when they were used last.
fn copies(dir: &Path) -> std::io::Result<Vec<(SystemTime, PathBuf, [u8; IDENTITY])>> {
    let mut copies = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let Some(identity) = entry.file_name().to_str().and_then(identity_of) else { continue };
        copies.push((entry.metadata()?.modified()?, entry.path(), identity));
    }
    Ok(copies)
}

/// Leaves the `most` copies used last, and those of `spared` whatever their
/// time. The names of one that goes are written down first; where that fails
/// it stays.
fn trim(dir: &Path, spared: &[[u8; IDENTITY]], most: usize) {
    let Ok(mut copies) = copies(dir) else { return };
    if copies.len() <= most {
        return;
    }
    copies.sort_unstable_by(|a, b| b.cmp(a));
    let going: Vec<_> = copies.into_iter().skip(most).filter(|(_, _, id)| !spared.contains(id)).collect();
    let names: HashSet<Name> = going.iter().filter_map(|(_, path, id)| read(path, id)).flat_map(Entries::into_values).collect();
    if !names.is_empty() && let Err(why) = remember(dir, names) {
        tracing::warn!("pipeline warm manifest: the oldest kept ones stay, {why}");
        return;
    }
    for (_, path, _) in going {
        let _ = std::fs::remove_file(path);
    }
}

/// The names file's names; none without one.
fn names(dir: &Path) -> Result<HashSet<Name>, &'static str> {
    let path = dir.join(NAMES_FILE);
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashSet::new()),
        Ok(meta) if meta.is_file() && meta.len() <= MOST_BYTES => {}
        _ => return Err("the names file cannot be read"),
    }
    let bytes = std::fs::read(&path).map_err(|_| "the names file cannot be read")?;
    let body = unsealed(NAMES_MAGIC, &bytes).filter(|b| b.len().is_multiple_of(16)).ok_or("the names file is damaged")?;
    Ok(body.chunks_exact(16).map(|n| n.try_into().expect("sixteen bytes")).collect())
}

fn save_names(dir: &Path, names: HashSet<Name>) -> Result<(), &'static str> {
    if names.len() > MOST_NAMES {
        return Err("the names file is full");
    }
    let mut names: Vec<Name> = names.into_iter().collect();
    names.sort_unstable();
    write_whole(&dir.join(NAMES_FILE), &sealed(NAMES_MAGIC, names.as_flattened())).map_err(|_| "the names file cannot be written")
}

/// `more` names go into the names file.
fn remember(dir: &Path, more: HashSet<Name>) -> Result<(), &'static str> {
    let mut all = names(dir)?;
    let had = all.len();
    all.extend(more);
    if all.len() == had { Ok(()) } else { save_names(dir, all) }
}

/// What the manifests know of the files in `dir`, with `current` the names of
/// the one in use as this run has it. An error where one of them cannot be
/// read whole: then it is not known what is still wanted, and nothing may be
/// deleted.
pub(super) fn known(dir: &Path, current: HashSet<Name>) -> Result<Known, &'static str> {
    if current.is_empty() {
        return Err("this run's warm manifest names no pipeline");
    }
    let mut live = current;
    match std::fs::read(dir.join(super::FILE)) {
        Ok(bytes) => live.extend(whole(&bytes).ok_or("the warm manifest is damaged")?.1.into_values()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("the warm manifest cannot be read"),
    }
    for (_, path, identity) in copies(dir).map_err(|_| "the kept warm manifests cannot be listed")? {
        live.extend(read(&path, &identity).ok_or("a kept warm manifest is damaged")?.into_values());
    }
    let mut gone: Vec<Name> = names(dir)?.into_iter().filter(|name| !live.contains(name)).collect();
    gone.sort_unstable();
    Ok(Known { dir: dir.to_owned(), live, gone })
}

/// A clean-up went through `known`: the names file has the live names and
/// those `left` with a file.
pub(super) fn cleaned(known: &Known, left: &[Name]) -> Result<(), &'static str> {
    save_names(&known.dir, known.live.iter().chain(left).copied().collect())
}

#[cfg(test)]
mod tests {
    use super::super::encode;
    use super::*;
    use crate::cache_gc::{Mode, collect};
    use std::time::{Duration, Instant};

    struct Folder(PathBuf);

    impl Folder {
        fn new(what: &str) -> Folder {
            static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("cmac-kept-{what}-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn id(n: u8) -> [u8; IDENTITY] {
        [n; IDENTITY]
    }

    fn manifest(n: u8, pipelines: &[u8]) -> Vec<u8> {
        encode(&id(n), pipelines.iter().map(|p| ([*p; 16], [*p; 16])).collect())
    }

    fn written(path: &Path, when: SystemTime) {
        File::options().write(true).open(path).unwrap().set_modified(when).unwrap();
    }

    fn days_ago(days: u64) -> SystemTime {
        SystemTime::now() - Duration::from_secs(days * 86_400)
    }

    #[test]
    fn eight_are_kept_unless_set() {
        assert_eq!(most_for(None), 8);
        assert_eq!(most_for(Some("many")), 8);
        assert_eq!(most_for(Some(" 3 ")), 3);
        assert_eq!(most_for(Some("0")), 0);
        assert_eq!(most_for(Some("Off")), 0);
        assert_eq!(most_for(Some("500")), 32);
    }

    #[test]
    fn a_setting_turned_back_finds_its_manifest_again() {
        let folder = Folder::new("back");
        let dir = &folder.0;
        let (a, b) = (manifest(1, &[1, 2, 3]), manifest(2, &[4]));
        // B starts where A's lies: A's is kept, B has none yet.
        assert_eq!(exchange(dir, Some(&a), &id(2), 8), None);
        // A starts where B's lies: its own comes back, all of it, and B's is kept.
        let back = exchange(dir, Some(&b), &id(1), 8).expect("A's manifest was kept");
        assert_eq!(back, whole(&a).unwrap().1);
        assert_eq!(exchange(dir, Some(&a), &id(2), 8), Some(whole(&b).unwrap().1));
        // A third identity gets neither.
        assert_eq!(exchange(dir, Some(&b), &id(3), 8), None);
        // Without a manifest in use (deleted by hand) the kept one still serves.
        assert_eq!(exchange(dir, None, &id(1), 8), Some(whole(&a).unwrap().1));
    }

    #[test]
    fn with_none_kept_nothing_is_written_or_read() {
        let folder = Folder::new("none");
        let dir = &folder.0;
        assert_eq!(exchange(dir, Some(&manifest(1, &[1])), &id(2), 0), None);
        assert_eq!(std::fs::read_dir(dir).unwrap().count(), 0);
        exchange(dir, Some(&manifest(1, &[1])), &id(2), 8);
        assert_eq!(exchange(dir, None, &id(1), 0), None, "a copy there is not read either");
    }

    #[test]
    fn only_whole_manifests_are_kept_and_given_back() {
        let folder = Folder::new("whole");
        let dir = &folder.0;
        let good = manifest(1, &[1, 2]);
        let mut torn = good.clone();
        torn.pop();
        for bad in [&b"VICMAN01"[..], b"another kind's file that is long enough to have a header", &torn, &manifest(1, &[])] {
            exchange(dir, Some(bad), &id(9), 8);
            assert_eq!(std::fs::read_dir(dir).unwrap().count(), 0);
        }
        exchange(dir, Some(&good), &id(9), 8);
        let path = path_of(dir, &id(1));
        let bytes = std::fs::read(&path).unwrap();
        assert!(read(&path, &id(1)).is_some());
        for at in [0, 8, 20, HEADER + 10, bytes.len() - 1] {
            let mut damaged = bytes.clone();
            damaged[at] ^= 1;
            std::fs::write(&path, damaged).unwrap();
            assert_eq!(exchange(dir, None, &id(1), 8), None, "a changed byte at {at}");
        }
        // One under another's name is not taken for that one's.
        std::fs::write(path_of(dir, &id(5)), &bytes).unwrap();
        assert_eq!(exchange(dir, None, &id(5), 8), None);
    }

    /// After vodka's `publication_bounds_only_recognized_manifests`.
    #[test]
    fn the_least_lately_used_go_and_leave_their_names() {
        let folder = Folder::new("bounds");
        let dir = &folder.0;
        for n in 1..=5 {
            exchange(dir, Some(&manifest(n, &[n])), &id(99), 8);
            written(&path_of(dir, &id(n)), days_ago(100 - u64::from(n)));
        }
        let others = ["warm-manifest-v1.bin", "warm-manifest-kept-notes.bin", "created-pipelines.bin"];
        for other in others {
            std::fs::write(dir.join(other), b"not a kept one").unwrap();
        }
        // 1 is the oldest and in use again: it stays. 6 is new. Of the rest, 5 is the newest.
        assert!(exchange(dir, Some(&manifest(6, &[6])), &id(1), 3).is_some());
        let there: Vec<u8> = (1..=6).filter(|n| path_of(dir, &id(*n)).is_file()).collect();
        assert_eq!(there, [1, 5, 6]);
        assert!(others.iter().all(|o| dir.join(o).is_file()));
        assert_eq!(names(dir).unwrap(), HashSet::from([[2; 16], [3; 16], [4; 16]]));
        // A damaged names file: nothing goes, for its names would be lost.
        std::fs::write(dir.join(NAMES_FILE), b"VICNAM01 damaged").unwrap();
        exchange(dir, Some(&manifest(7, &[7])), &id(1), 3);
        assert!([1, 5, 6, 7].iter().all(|n| path_of(dir, &id(*n)).is_file()));
    }

    /// A pipeline's file, written thirty days ago.
    fn pipeline(dir: &Path, n: u8) -> PathBuf {
        let path = dir.join(format!("{n:02x}")).join(format!("{n:02x}").repeat(15));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut bytes = b"VICBLOB1".to_vec();
        bytes.extend(1u64.to_le_bytes());
        bytes.extend([0; 17]);
        std::fs::write(&path, bytes).unwrap();
        written(&path, days_ago(30));
        path
    }

    fn clean(known: &Known) -> usize {
        let done = collect(known, days_ago(7), Mode::Delete, Instant::now() + Duration::from_secs(60));
        cleaned(known, &done.left).unwrap();
        done.pipelines
    }

    /// After vodka's `profile_b_preserves_profile_a_compute_blobs_past_grace`: a live entry
    /// survives, of the settings in use and of every kept one, however old its file.
    #[test]
    fn pipelines_of_kept_settings_survive_a_clean_up_and_those_of_dropped_ones_go() {
        let folder = Folder::new("clean");
        let dir = &folder.0;
        let files: Vec<PathBuf> = (1..=5).map(|n| pipeline(dir, n)).collect();
        let there = || files.iter().map(|p| p.is_file()).collect::<Vec<_>>();
        // A named 1 and 2, B names 2 and 3, 4 is in the one in use; nobody ever named 5.
        exchange(dir, Some(&manifest(1, &[1, 2])), &id(2), 8);
        exchange(dir, Some(&manifest(2, &[2, 3])), &id(3), 8);
        std::fs::write(dir.join(super::super::FILE), manifest(3, &[4])).unwrap();
        let current = || HashSet::from([[4; 16]]);
        let all = known(dir, current()).unwrap();
        assert_eq!((all.live.len(), all.gone.len()), (4, 0));
        assert_eq!(clean(&all), 0);
        assert_eq!(there(), [true; 5]);
        // A's copy is dropped (B's was used since): 1 is nobody's now, 2 is still B's.
        written(&path_of(dir, &id(1)), days_ago(9));
        trim(dir, &[], 1);
        assert!(!path_of(dir, &id(1)).exists() && path_of(dir, &id(2)).is_file());
        let after = known(dir, current()).unwrap();
        assert_eq!(after.gone, [[1; 16]]);
        assert_eq!(clean(&after), 1);
        assert_eq!(there(), [false, true, true, true, true]);
        // And done with: the next one finds nothing.
        assert!(known(dir, current()).unwrap().gone.is_empty());
    }

    /// (The review, 2026-12-22.) Why a clean-up stands back after a preparation that left
    /// listed pipelines for later (`crate::cache_gc`'s `asked`): a new build's first manifest
    /// names only what that run made, and with none kept the rest of what it wants is nobody's.
    #[test]
    fn a_manifest_of_part_of_the_list_does_not_speak_for_the_rest() {
        let folder = Folder::new("part");
        let dir = &folder.0;
        let files: Vec<PathBuf> = (1..=3).map(|n| pipeline(dir, n)).collect();
        // The old build named 1, 2 and 3 and cleaned up once.
        let whole_list = manifest(1, &[1, 2, 3]);
        std::fs::write(dir.join(super::super::FILE), &whole_list).unwrap();
        let old = known(dir, HashSet::from([[1; 16], [2; 16], [3; 16]])).unwrap();
        assert_eq!(clean(&old), 0);
        // The new build wants the same three. With none kept (`CMAC_KEEP_MANIFESTS=0`), its
        // balanced preparation made 1, left 2 and 3 for later and wrote its manifest.
        assert_eq!(exchange(dir, Some(&whole_list), &id(2), 0), None);
        std::fs::write(dir.join(super::super::FILE), manifest(2, &[1])).unwrap();
        let part = known(dir, HashSet::from([[1; 16]])).unwrap();
        assert_eq!(part.gone, [[2; 16], [3; 16]], "to the manifests, the two left for later are nobody's");
        // With the old build's kept (the default) they are still its.
        std::fs::write(dir.join(super::super::FILE), &whole_list).unwrap();
        assert_eq!(exchange(dir, Some(&whole_list), &id(2), 8), None);
        std::fs::write(dir.join(super::super::FILE), manifest(2, &[1])).unwrap();
        assert!(known(dir, HashSet::from([[1; 16]])).unwrap().gone.is_empty());
        assert!(files.iter().all(|p| p.is_file()));
    }

    /// After vodka's `only_a_complete_live_union_authorizes_deletion`.
    #[test]
    fn without_every_manifest_whole_nothing_is_known() {
        let folder = Folder::new("union");
        let dir = &folder.0;
        let current = || HashSet::from([[4; 16]]);
        assert!(known(dir, HashSet::new()).is_err(), "this run's names nothing");
        assert!(known(dir, current()).is_ok());
        exchange(dir, Some(&manifest(1, &[1])), &id(2), 8);
        assert!(known(dir, current()).is_ok());
        let copy = path_of(dir, &id(1));
        let bytes = std::fs::read(&copy).unwrap();
        std::fs::write(&copy, &bytes[..bytes.len() - 1]).unwrap();
        assert!(known(dir, current()).is_err(), "a kept one is cut short");
        std::fs::write(&copy, &bytes).unwrap();
        let mut torn = manifest(3, &[4]);
        torn.pop();
        std::fs::write(dir.join(super::super::FILE), torn).unwrap();
        assert!(known(dir, current()).is_err(), "the one in use is cut short");
        std::fs::write(dir.join(super::super::FILE), manifest(3, &[4])).unwrap();
        remember(dir, HashSet::from([[8; 16]])).unwrap();
        assert_eq!(known(dir, current()).unwrap().gone, [[8; 16]]);
        let names = dir.join(NAMES_FILE);
        let mut bytes = std::fs::read(&names).unwrap();
        bytes[9] ^= 1;
        std::fs::write(&names, bytes).unwrap();
        assert!(known(dir, current()).is_err(), "the names file is damaged");
    }
}
