//! 2026-12-23. Where the game's shaders are, kept across runs.
//!
//! The preparation's first stage read every byte of the game (44 GB) each time it ran, to find
//! shaders that all stand in the last hundredths of it: 24 to 74 s on a fast disk with nothing
//! new to make, minutes on a slow one. Now each file is searched once; what was found is kept
//! with the file's size and time of change, and only a file that is new or changed is searched
//! again. What is read from those places is still checked and hashed as before
//! (`super::discovery::visit`), so a wrong place gives no shader, never a wrong one.

use super::discovery::{self, Span};
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Raise it when `discovery` looks for something else.
const MAGIC: &[u8; 8] = b"CMSRC001";
const NAME: &str = "game-sources-v1.bin";
/// How often a search under way is kept: ended early, the next goes on from there.
const KEEP_EVERY: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    len: u64,
    changed: u64,
    spans: Vec<Span>,
}

type Index = HashMap<String, Entry>;

/// A file that holds shaders, and where.
pub(super) struct Holder {
    pub path: PathBuf,
    pub spans: Vec<Span>,
}

impl Holder {
    /// The bytes to read of it.
    pub fn bytes(&self) -> u64 {
        self.spans.iter().map(|s| s.end - s.start).sum()
    }
}

/// The files of `files` (each with its size, under `root`) that hold shaders. Those not searched
/// before are searched now, `progress` told of the bytes gone through and all there are to go.
/// What is found is kept in the folder `keep`; where that fails it is only searched again.
pub(super) fn holders(root: &Path, files: &[(PathBuf, u64)], keep: &Path, mut progress: impl FnMut(u64, u64)) -> Result<Vec<Holder>> {
    let path = keep.join(NAME);
    let old = std::fs::read(&path).ok().and_then(|bytes| decode(&bytes)).unwrap_or_default();
    let name = |file: &Path| file.strip_prefix(root).unwrap_or(file).to_string_lossy().into_owned();
    let known: Vec<(String, u64, Option<&Entry>)> = files
        .iter()
        .map(|(file, len)| {
            let (name, changed) = (name(file), changed(file));
            let entry = old.get(&name).filter(|e| e.len == *len && e.changed == changed && changed != 0);
            (name, changed, entry)
        })
        .collect();
    let total: u64 = files.iter().zip(&known).filter(|(_, (.., entry))| entry.is_none()).map(|((_, len), _)| len).sum();
    let mut index: Index = known.iter().filter_map(|(name, _, entry)| Some((name.clone(), (*entry)?.clone()))).collect();
    let mut out = Vec::new();
    let (mut done, mut told, mut kept) = (0u64, Instant::now(), Instant::now());
    if total > 0 {
        progress(0, total);
    }
    for ((file, len), (name, changed, entry)) in files.iter().zip(&known) {
        let spans = match entry {
            Some(entry) => entry.spans.clone(),
            None => {
                let mut read = 0;
                let spans = discovery::find(file, |bytes| {
                    read += bytes;
                    if told.elapsed() >= Duration::from_millis(500) {
                        progress(done + read.min(*len), total);
                        told = Instant::now();
                    }
                })
                .context("searching a game file for shaders")?;
                done += len;
                index.insert(name.clone(), Entry { len: *len, changed: *changed, spans: spans.clone() });
                if kept.elapsed() >= KEEP_EVERY {
                    save(&path, &index);
                    kept = Instant::now();
                }
                spans
            }
        };
        if !spans.is_empty() {
            out.push(Holder { path: file.clone(), spans });
        }
    }
    if total > 0 {
        progress(total, total);
    }
    if total > 0 || index.len() != old.len() {
        save(&path, &index);
    }
    Ok(out)
}

/// `holders` as the kept list says them: names, sizes, times of change and places. None where a
/// file's size or time is not known.
pub(super) fn said(root: &Path, holders: &[Holder]) -> Option<Vec<u8>> {
    let mut index = Index::new();
    for holder in holders {
        let changed = Some(changed(&holder.path)).filter(|c| *c != 0)?;
        let name = holder.path.strip_prefix(root).unwrap_or(&holder.path).to_string_lossy().into_owned();
        index.insert(name, Entry { len: std::fs::metadata(&holder.path).ok()?.len(), changed, spans: holder.spans.clone() });
    }
    Some(encode(&index))
}

/// When `file` was changed last, in Windows' own ticks; 0 where it is not known.
fn changed(file: &Path) -> u64 {
    use std::os::windows::fs::MetadataExt;
    std::fs::metadata(file).map_or(0, |m| m.last_write_time())
}

/// Beside its place first and then put there: one cut short is never read.
fn save(path: &Path, index: &Index) {
    let part = path.with_extension("part");
    if let Err(error) = std::fs::write(&part, encode(index)).and_then(|()| std::fs::rename(&part, path)) {
        tracing::warn!(%error, "shaders: where the game's shaders are was not kept, they are searched for again next time");
        let _ = std::fs::remove_file(&part);
    }
}

fn encode(index: &Index) -> Vec<u8> {
    let mut names: Vec<&String> = index.keys().collect();
    names.sort();
    let mut out = MAGIC.to_vec();
    out.extend((names.len() as u32).to_le_bytes());
    for name in names {
        let entry = &index[name];
        out.extend((name.len() as u32).to_le_bytes());
        out.extend(name.as_bytes());
        out.extend(entry.len.to_le_bytes());
        out.extend(entry.changed.to_le_bytes());
        out.extend((entry.spans.len() as u32).to_le_bytes());
        for span in &entry.spans {
            out.extend(span.start.to_le_bytes());
            out.extend(span.end.to_le_bytes());
            out.push(u8::from(span.packed));
        }
    }
    let sum = blake3::hash(&out);
    out.extend(sum.as_bytes());
    out
}

/// `None` for another kind of file, one cut short or one with a byte changed.
fn decode(bytes: &[u8]) -> Option<Index> {
    let (body, sum) = bytes.split_at_checked(bytes.len().checked_sub(32)?)?;
    if blake3::hash(body).as_bytes() != sum {
        return None;
    }
    let mut rest = body.strip_prefix(MAGIC)?;
    fn take<'a>(rest: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
        let (head, tail) = rest.split_at_checked(n)?;
        *rest = tail;
        Some(head)
    }
    fn short(rest: &mut &[u8]) -> Option<usize> {
        Some(u32::from_le_bytes(take(rest, 4)?.try_into().ok()?) as usize)
    }
    fn long(rest: &mut &[u8]) -> Option<u64> {
        Some(u64::from_le_bytes(take(rest, 8)?.try_into().ok()?))
    }
    let mut index = Index::new();
    for _ in 0..short(&mut rest)? {
        let n = short(&mut rest)?;
        let name = String::from_utf8(take(&mut rest, n)?.to_vec()).ok()?;
        let (len, changed) = (long(&mut rest)?, long(&mut rest)?);
        let mut spans = Vec::new();
        for _ in 0..short(&mut rest)? {
            let (start, end) = (long(&mut rest)?, long(&mut rest)?);
            let packed = take(&mut rest, 1)?[0] == 1;
            if start >= end || end > len {
                return None;
            }
            spans.push(Span { start, end, packed });
        }
        index.insert(name, Entry { len, changed, spans });
    }
    rest.is_empty().then_some(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shader(id: u8) -> Vec<u8> {
        let mut data = vec![0; 32];
        data[..4].copy_from_slice(b"DXBC");
        data[4] = id;
        data[24..28].copy_from_slice(&32u32.to_le_bytes());
        data
    }

    fn list(root: &Path) -> Vec<(PathBuf, u64)> {
        let mut files: Vec<_> = std::fs::read_dir(root)
            .unwrap()
            .flatten()
            .filter(|e| e.file_type().unwrap().is_file())
            .map(|e| (e.path(), e.metadata().unwrap().len()))
            .collect();
        files.sort();
        files
    }

    /// What a pass reads to search, and the shaders it then gets.
    fn pass(root: &Path, keep: &Path) -> (u64, Vec<u8>) {
        let mut searched = 0;
        let holders = holders(root, &list(root), keep, |_, total| searched = total).unwrap();
        let mut ids = Vec::new();
        for holder in &holders {
            assert!(holder.bytes() > 0);
            discovery::visit(&holder.path, &holder.spans, |s| {
                ids.push(s[4]);
                true
            })
            .unwrap();
        }
        (searched, ids)
    }

    #[test]
    fn the_game_is_searched_once_and_only_what_changed_again() {
        let dir = std::env::temp_dir().join(format!("cmac-sources-{}", std::process::id()));
        let (root, keep) = (dir.join("game"), dir.join("cache"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&keep).unwrap();
        // A large file without any, a large one with two at its end, a small one with one.
        std::fs::write(root.join("a.bin"), vec![0; 3 << 20]).unwrap();
        let mut large = vec![0; 2 << 20];
        large.extend(shader(1));
        large.extend(shader(2));
        std::fs::write(root.join("b.bin"), &large).unwrap();
        std::fs::write(root.join("c.bin"), shader(3)).unwrap();
        let all: u64 = list(&root).iter().map(|(_, len)| len).sum();
        assert_eq!(pass(&root, &keep), (all, vec![1, 2, 3]), "the first time all of it");
        assert_eq!(pass(&root, &keep), (0, vec![1, 2, 3]), "then none of it, and the same shaders");
        // A file changed is searched again, it alone; one gone is let go.
        std::fs::write(root.join("c.bin"), [shader(4), vec![0; 8]].concat()).unwrap();
        std::fs::remove_file(root.join("a.bin")).unwrap();
        assert_eq!(pass(&root, &keep), (40, vec![1, 2, 4]));
        assert_eq!(pass(&root, &keep), (0, vec![1, 2, 4]));
        // One with a byte changed, or cut short, is not believed: all is searched again.
        let kept = std::fs::read(keep.join(NAME)).unwrap();
        let mut wrong = kept.clone();
        wrong[20] ^= 1;
        for bytes in [wrong, kept[..kept.len() - 1].to_vec(), Vec::new()] {
            std::fs::write(keep.join(NAME), bytes).unwrap();
            assert_eq!(pass(&root, &keep), ((2 << 20) + 64 + 40, vec![1, 2, 4]));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
