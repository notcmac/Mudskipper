//! Each known pipeline's own fingerprint (B2 of the loading review,
//! 2026-12-12; `MUD_WARM_OWN`, on unset, `0`: as before).
//!
//! `mudskipper warm` counted a pipeline as made under one fingerprint of the
//! whole translator and the driver ([`super::fingerprint`]): any change of
//! the translator's version or settings made all 94,089 again (148 s), though
//! 97.6 % came from the driver's cache, their programs translated the same.
//! A host pipeline depends on the translations of its own programs, not on
//! the translator's version: its own fingerprint is the driver, the
//! pipeline's record (its key, its programs' containers and its graphics
//! state) and what the cache serves for each of its programs (the
//! translation, without the build of the translator that made it,
//! `shader_cache::served_output`). `warm-done.txt` keeps a line
//! `<own fingerprint>/own <key>` beside the whole one's: after a change,
//! only the pipelines one of whose programs translates differently are made
//! again.
//!
//! What would change a pipeline beside its programs' translations is in it
//! too: host ray tracing's replacement set (`MUD_RT_HOST`), and the whole
//! translator's key while the lifting is on (`MUD_RT_LIFT`, whose lifted
//! translations follow it). (Our own code that makes the host pipeline from
//! the translations is in neither fingerprint, as before.)
//!
//! What the cache serves for each program is read from its entry once and
//! kept in `own-outputs/<keyset>.txt` beside the book, with the entry's size
//! and written time: an entry written again since (translated again by a
//! later build) is read again. A program whose translation is not in the
//! cache gives its pipelines no own fingerprint: they count as not made.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// What a made line's fingerprint ends in (`<own fingerprint>/own <key>`).
pub const OWN: &str = "/own";

/// The form of the fingerprint.
const FORM: &[u8] = b"mudskipper own pipeline fingerprint 1\0";
/// The folder of the read outputs, beside the book.
const OUTPUTS: &str = "own-outputs";
/// The sets of read outputs kept (one a translator key).
const KEEP_SETS: usize = 8;

/// `MUD_WARM_OWN` (on unset; `0`: a pipeline counts as made only under the
/// whole translator's fingerprint, as before).
pub fn on() -> bool {
    std::env::var_os("MUD_WARM_OWN").is_none_or(|v| v != "0")
}

/// The own fingerprint of each pipeline known in `dir`, by its number (as
/// `super::keys`), `None` where one of its programs has no translation in
/// the cache now; nothing when off ([`on`]). The translations are looked up
/// in the cache `super::use_translations` named.
pub fn fingerprints(dir: &Path) -> Vec<Option<String>> {
    if !on() {
        return Vec::new();
    }
    let outputs = outputs(dir);
    let base = base();
    let mut all = Vec::new();
    super::walk_pipelines(dir, |_, entry| all.push(fingerprint_of(&base, entry, &outputs)));
    all
}

/// What every pipeline's own fingerprint holds: the form, the driver, and
/// what changes the host's programs beside their translations.
fn base() -> blake3::Hasher {
    let mut h = blake3::Hasher::new();
    h.update(FORM);
    if let Some(host) = crate::host::host() {
        h.update(&host.driver().to_le_bytes());
    }
    if let Some(set) = crate::rt::replace::key() {
        h.update(b"MUD_RT_HOST replacements\0");
        h.update(&set);
    }
    if crate::rt::lift::on() {
        h.update(b"MUD_RT_LIFT\0");
        h.update(&crate::shader_cache::lifted_translation());
    }
    h
}

/// The own fingerprint of the pipeline of record `entry` (`known-pipelines.bin`)
/// from `base` and its programs' `outputs`; `None` where one has none.
fn fingerprint_of(base: &blake3::Hasher, entry: &[u8], outputs: &HashMap<[u8; 32], [u8; 32]>) -> Option<String> {
    let mut h = base.clone();
    h.update(&(entry.len() as u64).to_le_bytes());
    h.update(entry);
    let (&count, mut rest) = entry.get(16..)?.split_first()?;
    for _ in 0..count {
        let (head, after) = rest.split_first_chunk::<33>()?;
        rest = after;
        let hash: [u8; 32] = head[1..].try_into().ok()?;
        h.update(outputs.get(&hash)?);
    }
    Some(h.finalize().to_hex()[..32].to_owned())
}

/// What was read of a program's cache entry.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Read {
    entry: PathBuf,
    len: u64,
    /// Its written time, in nanoseconds since 1970.
    written: u64,
    output: [u8; 32],
}

/// An entry's size and written time now.
fn stamp(m: &std::fs::Metadata) -> (u64, u64) {
    let written = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64);
    (m.len(), written)
}

impl Read {
    /// Whether the entry is as it was read.
    fn holds(&self) -> bool {
        std::fs::metadata(&self.entry).is_ok_and(|m| stamp(&m) == (self.len, self.written))
    }

    /// The entry at `entry`, read now; `None` where it is not there or does
    /// not read.
    fn of(entry: PathBuf) -> Option<Read> {
        use std::io::Read as _;
        let mut file = std::fs::File::open(&entry).ok()?;
        // (The size and time of the very bytes read.)
        let (len, written) = stamp(&file.metadata().ok()?);
        let mut bytes = Vec::with_capacity(len as usize);
        file.read_to_end(&mut bytes).ok()?;
        let output = crate::shader_cache::served_output(&bytes)?;
        Some(Read { entry, len, written, output })
    }

    fn line(&self, hash: &[u8; 32]) -> String {
        format!(
            "{} {} {} {} {}\n",
            blake3::Hash::from(*hash).to_hex(),
            self.len,
            self.written,
            blake3::Hash::from(self.output).to_hex(),
            self.entry.display()
        )
    }
}

fn parse_hash(hex: &str) -> Option<[u8; 32]> {
    blake3::Hash::from_hex(hex).ok().map(|h| *h.as_bytes())
}

/// The reads `text` keeps, by container hash (lines that do not read are
/// left out).
fn parse_reads(text: &str) -> HashMap<[u8; 32], Read> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let mut parts = line.splitn(5, ' ');
        let mut next = || parts.next();
        let (Some(hash), Some(len), Some(written), Some(output), Some(entry)) = (next(), next(), next(), next(), next()) else {
            continue;
        };
        let (Some(hash), Ok(len), Ok(written), Some(output)) =
            (parse_hash(hash), len.parse::<u64>(), written.parse::<u64>(), parse_hash(output))
        else {
            continue;
        };
        out.insert(hash, Read { entry: PathBuf::from(entry), len, written, output });
    }
    out
}

/// What the cache serves for each program known in `dir` (by its
/// container's hash), where it has one: read from the record of earlier
/// reads where the entry is as it was, else from the entry, on a few
/// threads; the record kept again where it changed.
fn outputs(dir: &Path) -> HashMap<[u8; 32], [u8; 32]> {
    let mut places = Vec::new();
    super::walk_shaders(dir, |_, hash, at, len| places.push((hash, at, len)));
    let sets = dir.join(OUTPUTS);
    let record = sets.join(format!("{}.txt", &blake3::Hash::from(crate::shader_cache::served_keyset()).to_hex()[..16]));
    let earlier = parse_reads(&std::fs::read_to_string(&record).unwrap_or_default());
    let file = std::fs::File::open(dir.join(super::SHADERS)).ok();
    let container = |at: u64, len: u32| -> Option<Vec<u8>> {
        use std::os::windows::fs::FileExt;
        let file = file.as_ref()?;
        let mut bytes = vec![0; len as usize];
        let mut done = 0;
        while done < bytes.len() {
            match file.seek_read(&mut bytes[done..], at + done as u64) {
                Ok(0) | Err(_) => return None,
                Ok(n) => done += n,
            }
        }
        Some(bytes)
    };
    let found = resolve(&places, &earlier, |at, len| {
        let bytes = container(at, len)?;
        Read::of(crate::shader_cache::served_path(&bytes)?)
    });
    let changed = found.len() != earlier.len() || found.iter().any(|(hash, read)| earlier.get(hash) != Some(read));
    if changed {
        let text: String = found.iter().map(|(hash, read)| read.line(hash)).collect();
        if std::fs::create_dir_all(&sets).is_ok() {
            let tmp = record.with_extension(format!("{}.tmp", std::process::id()));
            if std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &record)).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
            prune(&sets, KEEP_SETS);
        }
    }
    found.into_iter().map(|(hash, read)| (hash, read.output)).collect()
}

/// For each program of `places` (hash, place and length in the shaders'
/// file), its read: `earlier`'s where its entry holds, else `read_now`'s
/// (from its place and length); on a few threads.
fn resolve(
    places: &[([u8; 32], u64, u32)],
    earlier: &HashMap<[u8; 32], Read>,
    read_now: impl Fn(u64, u32) -> Option<Read> + Sync,
) -> HashMap<[u8; 32], Read> {
    let found = Mutex::new(HashMap::with_capacity(places.len()));
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 8);
    std::thread::scope(|s| {
        for part in places.chunks(places.len().div_ceil(threads).max(1)) {
            let (found, read_now) = (&found, &read_now);
            s.spawn(move || {
                let mut mine = Vec::with_capacity(part.len());
                for &(hash, at, len) in part {
                    let read = match earlier.get(&hash) {
                        Some(read) if read.holds() => Some(read.clone()),
                        _ => read_now(at, len),
                    };
                    if let Some(read) = read {
                        mine.push((hash, read));
                    }
                }
                found.lock().unwrap_or_else(|e| e.into_inner()).extend(mine);
            });
        }
    });
    found.into_inner().unwrap_or_else(|e| e.into_inner())
}

/// Takes all but the `keep` newest records out of `sets`.
fn prune(sets: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(sets) else { return };
    let mut all: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "txt"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    all.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (_, path) in all.into_iter().skip(keep) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pipeline record as `super::super::note` writes it: its key, its
    /// programs (stage, hash), and no graphics state (compute).
    fn record(key: u8, programs: &[(u8, [u8; 32])]) -> Vec<u8> {
        let mut entry = vec![key; 16];
        entry.push(programs.len() as u8);
        for (stage, hash) in programs {
            entry.push(*stage);
            entry.extend(hash);
        }
        entry.push(0);
        entry
    }

    #[test]
    fn a_pipeline_is_told_by_its_own_programs_translations() {
        let base = blake3::Hasher::new();
        let (a, b, c) = ([1u8; 32], [2u8; 32], [3u8; 32]);
        let outputs = HashMap::from([(a, [10u8; 32]), (b, [20u8; 32])]);
        let ab = record(7, &[(0, a), (1, b)]);
        let first = fingerprint_of(&base, &ab, &outputs).unwrap();
        assert_eq!(first.len(), 32);
        assert_eq!(fingerprint_of(&base, &ab, &outputs).as_ref(), Some(&first), "the same: the same");
        // One program translated differently: another fingerprint.
        let changed = HashMap::from([(a, [10u8; 32]), (b, [21u8; 32])]);
        assert_ne!(fingerprint_of(&base, &ab, &changed).unwrap(), first);
        // A program the pipeline does not have: the same.
        let more = HashMap::from([(a, [10u8; 32]), (b, [20u8; 32]), (c, [99u8; 32])]);
        assert_eq!(fingerprint_of(&base, &ab, &more).unwrap(), first);
        // Another record (key, stage or state): another fingerprint.
        assert_ne!(fingerprint_of(&base, &record(8, &[(0, a), (1, b)]), &outputs).unwrap(), first);
        assert_ne!(fingerprint_of(&base, &record(7, &[(5, a), (1, b)]), &outputs).unwrap(), first);
        // Another driver (or anything else in the base): another.
        let mut other = blake3::Hasher::new();
        other.update(b"driver 2");
        assert_ne!(fingerprint_of(&other, &ab, &outputs).unwrap(), first);
        // A program not in the cache: none.
        assert_eq!(fingerprint_of(&base, &record(7, &[(0, a), (1, c)]), &outputs), None);
        // A torn record: none.
        assert_eq!(fingerprint_of(&base, &ab[..20], &outputs), None);
    }

    #[test]
    fn reads_are_kept_while_their_entry_holds_and_read_again_after() {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("entry");
        std::fs::write(&entry, b"one").unwrap();
        let m = std::fs::metadata(&entry).unwrap();
        let (len, written) = stamp(&m);
        let kept = Read { entry: entry.clone(), len, written, output: [4; 32] };
        let (h1, h2) = ([1u8; 32], [2u8; 32]);
        let earlier = HashMap::from([(h1, kept.clone())]);
        // The record round-trips.
        let text = kept.line(&h1);
        assert_eq!(parse_reads(&text), earlier);
        assert_eq!(parse_reads("bad line\n").len(), 0);
        let reads = std::sync::atomic::AtomicUsize::new(0);
        let read_now = |at: u64, _: u32| {
            reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Some(Read { entry: entry.clone(), len: at, written: 0, output: [at as u8; 32] })
        };
        let places = [(h1, 11, 0), (h2, 12, 0)];
        let found = resolve(&places, &earlier, read_now);
        assert_eq!(found[&h1], kept, "its entry holds: not read again");
        assert_eq!(found[&h2].output, [12; 32]);
        assert_eq!(reads.load(std::sync::atomic::Ordering::Relaxed), 1);
        // The entry written again: read again.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&entry, b"two!").unwrap();
        assert!(!kept.holds());
        let found = resolve(&places, &earlier, read_now);
        assert_eq!(found[&h1].output, [11; 32]);
        assert_eq!(reads.load(std::sync::atomic::Ordering::Relaxed), 3);
        // None read now: left out.
        assert!(resolve(&places, &HashMap::new(), |_, _| None).is_empty());
    }

    #[test]
    fn an_entry_that_does_not_read_gives_no_output() {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("entry");
        std::fs::write(&entry, b"VSH2 broken").unwrap();
        assert_eq!(Read::of(entry), None);
        assert_eq!(Read::of(dir.path().join("missing")), None);
    }

    #[test]
    fn only_the_newest_sets_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..4 {
            std::fs::write(dir.path().join(format!("{n}.txt")), b"").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::fs::write(dir.path().join("other.tmp"), b"").unwrap();
        prune(dir.path(), 2);
        let mut left: Vec<String> =
            std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["2.txt", "3.txt", "other.tmp"]);
    }
}
