//! 2026-12-30. The shader pass left out where it would only read what it finds (`CMAC_PRELOAD_SHADERS_KEPT=1`,
//! off unless set). After an update that leaves the translators alone the pass read some 27,000
//! kept translations and made none.
//!
//! A pass that finished leaves a mark beside the translations: what they follow from
//! (`cmac_gpu::pipeline::kept_translations_key`, with the game's shader files and the screen
//! effects left out) and how many there are. The next pass is left out only if the mark reads
//! whole, says the same and no fewer are there; anything else runs it as before. One left out
//! wrongly could show no wrong picture: every translation is still asked for by its own key, and
//! one that is missing is made when it is first wanted.

use std::path::Path;

const SWITCH: &str = "CMAC_PRELOAD_SHADERS_KEPT";
/// The translators' code, by the build (`build_support/translator_code.rs`).
const CODE: &str = env!("CMAC_TRANSLATOR_CODE");
/// Raise it with the mark's form.
const MAGIC: &[u8; 8] = b"CMKPT001";
const NAME: &str = "shaders-kept-v1.bin";

pub(super) type Key = [u8; 32];

/// What the translations of this run follow from, `also` with it; none with the switch off or
/// where any of it is not known.
pub(super) fn key(also: impl FnOnce() -> Option<Vec<u8>>) -> Option<Key> {
    if !cmac_core::switch::on(SWITCH) {
        return None;
    }
    let key = (!CODE.is_empty()).then(also).flatten().and_then(|also| cmac_gpu::pipeline::kept_translations_key(CODE, &also));
    if key.is_none() {
        println!("shaders: the pass runs, what the translations follow from is not known ({SWITCH})");
    }
    key
}

/// Whether the translations in `keep` are those of `key`, all there: how many, or why the pass runs.
pub(super) fn whole(keep: &Path, key: &Key) -> Result<u64, &'static str> {
    let mark = std::fs::read(keep.join(NAME)).map_err(|_| "no finished pass left its mark")?;
    let (of, count) = decode(&mark).ok_or("the mark of the last pass is damaged")?;
    if of != *key {
        return Err("something a translation follows from is another");
    }
    match entries(keep) {
        Some(now) if now >= count => Ok(now),
        _ => Err("translations are missing"),
    }
}

/// A pass for `key` finished: its mark. Beside its place first, so one cut short is never read.
pub(super) fn finished(keep: &Path, key: &Key) {
    let Some(count) = entries(keep).filter(|n| *n > 0) else { return };
    let (path, part) = (keep.join(NAME), keep.join(NAME).with_extension("part"));
    if let Err(error) = std::fs::write(&part, encode(key, count)).and_then(|()| std::fs::rename(&part, path)) {
        tracing::warn!(%error, "shaders: the finished pass left no mark, the next one runs");
        let _ = std::fs::remove_file(&part);
    }
}

/// The translations in `keep` (`cmac_pipeline::Cache`: `<2 digits>/<62 digits>`), none that is empty.
fn entries(keep: &Path) -> Option<u64> {
    let digits = |name: &std::ffi::OsStr, n: usize| name.to_str().is_some_and(|s| s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit()));
    let mut count = 0;
    for folder in std::fs::read_dir(keep).ok()? {
        let folder = folder.ok()?;
        if !digits(&folder.file_name(), 2) {
            continue;
        }
        for entry in std::fs::read_dir(folder.path()).ok()? {
            let entry = entry.ok()?;
            count += u64::from(digits(&entry.file_name(), 62) && entry.metadata().ok()?.len() > 0);
        }
    }
    Some(count)
}

fn encode(key: &Key, count: u64) -> Vec<u8> {
    let mut out = [&MAGIC[..], key, &count.to_le_bytes()].concat();
    let sum = blake3::hash(&out);
    out.extend(sum.as_bytes());
    out
}

fn decode(bytes: &[u8]) -> Option<(Key, u64)> {
    let (body, sum) = bytes.split_at_checked(bytes.len().checked_sub(32)?)?;
    if blake3::hash(body).as_bytes() != sum {
        return None;
    }
    let (key, count) = body.strip_prefix(MAGIC)?.split_at_checked(32)?;
    Some((key.try_into().ok()?, u64::from_le_bytes(count.try_into().ok()?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_mark_of_the_same_key_leaves_the_pass_out() {
        let dir = std::env::temp_dir().join(format!("cmac-shaders-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let entry = |n: u8| dir.join(format!("{n:02x}")).join(format!("{n:062x}"));
        for n in 0..3 {
            std::fs::create_dir_all(dir.join(format!("{n:02x}"))).unwrap();
            std::fs::write(entry(n), [n + 1]).unwrap();
        }
        // (No translations: the list of the game's shaders, and one being written.)
        std::fs::write(dir.join("game-sources-v1.bin"), b"x").unwrap();
        std::fs::write(dir.join("00").join(".tmp-1"), b"x").unwrap();
        let key = [7; 32];
        assert!(whole(&dir, &key).is_err(), "no mark");
        finished(&dir, &key);
        assert_eq!(whole(&dir, &key), Ok(3), "the same");
        assert!(whole(&dir, &[8; 32]).is_err(), "another key");
        // Damaged at any byte, cut short, longer or empty.
        let mark = std::fs::read(dir.join(NAME)).unwrap();
        let wrong = (0..mark.len()).map(|at| {
            let mut m = mark.clone();
            m[at] ^= 1;
            m
        });
        for bytes in wrong.chain([mark[..mark.len() - 1].to_vec(), [&mark[..], b"x"].concat(), Vec::new()]) {
            std::fs::write(dir.join(NAME), bytes).unwrap();
            assert!(whole(&dir, &key).is_err());
        }
        std::fs::write(dir.join(NAME), &mark).unwrap();
        assert_eq!(whole(&dir, &key), Ok(3));
        // One more is no harm (play makes some too); one gone or emptied is.
        std::fs::write(dir.join("00").join("f".repeat(62)), b"x").unwrap();
        assert_eq!(whole(&dir, &key), Ok(4));
        std::fs::write(entry(1), b"").unwrap();
        assert_eq!(whole(&dir, &key), Ok(3));
        std::fs::remove_file(entry(2)).unwrap();
        assert!(whole(&dir, &key).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_pass_without_translations_leaves_no_mark() {
        let dir = std::env::temp_dir().join(format!("cmac-shaders-none-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        finished(&dir, &[7; 32]);
        assert!(!dir.join(NAME).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn it_is_off_unless_set() {
        if std::env::var_os(SWITCH).is_none() {
            assert_eq!(key(|| panic!("nothing is read")), None);
        }
    }
}
