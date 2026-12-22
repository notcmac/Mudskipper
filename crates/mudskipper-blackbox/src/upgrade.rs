//! Sessions recorded before schema 3, read as if they had its memory
//! columns (2026-12-18).
//!
//! Schema 2's live sessions recorded `vram_ours` as the textures, tiles and
//! targets alone (about 7 GB short at the peak: session-1797606772 said
//! "ours 11.26 GB" of 19.06 GB in use while the VRAM ledger noted about
//! 18 GB as ours) and RAM as the private working set, not the goal's
//! private commit less the card's own memory. Their run log has both, in
//! the ledger's and the RAM census's lines every ten seconds: [`open`]
//! finds the log of the same run beside the black box's folder and fills
//! the frames' memory columns from it (`vram_ours` = the system's count
//! less the unknown, the owners, `vram_unknown`, `ram_commit`,
//! `ram_commit_less_card`), each frame taking the last line before it.
//! Without the log, the session reads as recorded (the report says ours is
//! not split).

use crate::import;
use crate::read::{MetaEntry, Session};
use crate::schema::Col;
use std::io;
use std::path::{Path, PathBuf};

/// The columns a log fills.
const FILLED: &[Col] = &[
    Col::VramOurs,
    Col::VramUnknown,
    Col::VramPcShared,
    Col::RamCommit,
    Col::RamCommitLessCard,
    Col::VramOwnBlocks,
    Col::VramOwnTiles,
    Col::VramOwnTitleTextures,
    Col::VramOwnTargets,
    Col::VramOwnAlias,
    Col::VramOwnShaderWritten,
    Col::VramOwnCopies,
    Col::VramOwnHashes,
    Col::VramOwnWindows,
    Col::VramOwnTwin,
    Col::VramOwnCpuWritten,
    Col::VramOwnDescriptors,
    Col::VramOwnRt,
    Col::VramOwnOther,
    Col::VramOwnSwap,
];

/// The meta key that names the log a session's memory came from.
pub const META_KEY: &str = "upgrade.memory_from_log";

/// [`Session::open`], then [`upgrade`] with the run logs' folder beside
/// the session's (`…\mudskipper\logs` for `…\mudskipper\blackbox`).
pub fn open(path: &Path) -> io::Result<Session> {
    let mut s = Session::open(path)?;
    if let Some(logs) = logs_dir_for(path) {
        let _ = upgrade(&mut s, &logs);
    }
    Ok(s)
}

/// The run logs' folder for a session at `path`.
pub fn logs_dir_for(path: &Path) -> Option<PathBuf> {
    let dir = std::path::absolute(path).ok()?.parent()?.to_owned();
    let logs = dir.parent()?.join("logs");
    logs.is_dir().then_some(logs)
}

/// Whether `s` needs its memory from a log: recorded live before schema 3.
pub fn needs(s: &Session) -> bool {
    s.header.schema < 3 && !s.meta.iter().any(|m| m.key.starts_with("import.")) && s.meta_value(META_KEY).is_none()
}

/// The log of the same run in `logs`: `play-<unix seconds>.log` within 30 s
/// of the session's start (its name or header), the nearest.
pub fn find_log(s: &Session, logs: &Path) -> Option<PathBuf> {
    let started = (s.header.started_unix_ms / 1000) as i64;
    let started = if started > 0 {
        started
    } else {
        s.header.session.strip_prefix("session-")?.parse().ok()?
    };
    std::fs::read_dir(logs)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_owned();
            let secs: i64 = name.strip_prefix("play-")?.strip_suffix(".log")?.parse().ok()?;
            let off = (secs - started).abs();
            (off <= 30).then_some((off, e.path()))
        })
        .min()
        .map(|(_, p)| p)
}

/// Fills `s`'s memory columns from its run's log in `logs` ([`needs`]); the
/// log used, if any.
pub fn upgrade(s: &mut Session, logs: &Path) -> io::Result<Option<PathBuf>> {
    if !needs(s) {
        return Ok(None);
    }
    let Some(log) = find_log(s, logs) else { return Ok(None) };
    let samples = import::memory_from_log(&log)?;
    if !apply(s, &samples) {
        return Ok(None);
    }
    s.meta.push(MetaEntry { us: 0, key: META_KEY.into(), value: log.display().to_string() });
    Ok(Some(log))
}

/// Each frame of `s` takes, per filled column, the last of `samples` (unix
/// µs, column, value; in time order) at or before it. Whether any frame
/// changed.
pub fn apply(s: &mut Session, samples: &[(i64, Col, u64)]) -> bool {
    let t0 = (s.header.started_unix_ms * 1000) as i64;
    let mut last: Vec<Option<u64>> = vec![None; FILLED.len()];
    let mut at = 0;
    let mut changed = false;
    for f in s.frames_mut() {
        let us = t0 + f.time_us() as i64;
        while at < samples.len() && samples[at].0 <= us {
            let (_, col, v) = samples[at];
            if let Some(k) = FILLED.iter().position(|c| *c == col) {
                last[k] = Some(v);
            }
            at += 1;
        }
        for (k, v) in last.iter().enumerate() {
            if let Some(v) = v {
                f.set(FILLED[k], *v);
                changed = true;
            }
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::FrameRec;

    /// Real sessions' reports through [`open`], printed (a check by hand:
    /// `BLACKBOX_CHECK_SESSIONS=<a.bb>;<b.bb> cargo test -p mudskipper-blackbox
    /// real_sessions -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn real_sessions() {
        let Ok(list) = std::env::var("BLACKBOX_CHECK_SESSIONS") else { return };
        for p in list.split(';').filter(|p| !p.is_empty()) {
            let s = open(Path::new(p)).unwrap();
            println!("==== {p}: schema {}, memory from {:?}", s.header.schema, s.meta_value(META_KEY));
            let peak = |c: Col| s.frames().iter().map(|f| f.get(c)).max().unwrap_or(0) as f64 / (1u64 << 30) as f64;
            println!(
                "peaks GB: in use {:.2}, ours {:.2}, unknown {:.2}, ram commit less card {:.2}, ram private {:.2}",
                peak(Col::VramInUse),
                peak(Col::VramOurs),
                peak(Col::VramUnknown),
                peak(Col::RamCommitLessCard),
                peak(Col::RamPrivate)
            );
            let r = crate::report::build(&s);
            println!("{}", crate::report::md::summary(&r));
        }
    }

    #[test]
    fn frames_take_the_last_line_before_them() {
        let mut s = Session::empty_for_tests(2, 1_000_000);
        let frames: Vec<FrameRec> = (0..5)
            .map(|i| {
                let mut f = FrameRec::ZERO;
                f.set(Col::TimeUs, i * 10_000_000);
                f.set(Col::VramOurs, 11 << 30);
                f
            })
            .collect();
        *s.frames_vec_mut() = frames;
        assert!(needs(&s));
        let t0 = 1_000_000_000i64;
        let samples = [
            (t0 + 5_000_000, Col::VramOurs, 17u64 << 30),
            (t0 + 5_000_000, Col::RamCommitLessCard, 15u64 << 30),
            (t0 + 25_000_000, Col::VramOurs, 18u64 << 30),
        ];
        assert!(apply(&mut s, &samples));
        let ours: Vec<u64> = s.frames().iter().map(|f| f.get(Col::VramOurs) >> 30).collect();
        assert_eq!(ours, [11, 17, 17, 18, 18], "the first frame before any line keeps its own");
        assert_eq!(s.frames()[4].get(Col::RamCommitLessCard), 15 << 30);
    }
}
