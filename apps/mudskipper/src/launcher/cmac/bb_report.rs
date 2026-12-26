//! The AMD speed plan's sc-streaming-25 (cache-async lane): the previous run's black-box report
//! is written by the launcher just before it starts the game, on an AMD card with
//! `CMAC_AMD_BB_REPORT_AT_START` typed in Extra. Nothing otherwise: off, and on every other
//! card, the game writes it as it does today.
//!
//! Why [read in code]: a run ended by force (Stop, the scene tool's end of a flight, a test
//! script's kill) writes no report; the next game's black box writes it a minute in
//! (`cmac-gpu` `blackbox::report_missing_later`, a LOWEST thread that reads the whole session,
//! 0.3-1.6 MB on disk and about 20 times that in memory). That lands about 60 s into every
//! Benchmark flight after the first. Here the launcher writes it before the game exists, and
//! hands the game [`DONE`] so that the game skips its own (`amd_speed::cache_async`).
//!
//! Its black box: the game records `bb.report_missing` (745) with the launcher's word, and logs
//! "previous run's report written by the launcher, N ms"; the launcher's own line ([`Done::line`])
//! goes to its log, and to the run's output on Play.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The switch, typed in Extra. The plan's proposed name.
pub(in crate::launcher) const SWITCH: &str = "CMAC_AMD_BB_REPORT_AT_START";

/// What the launcher hands the game: `<outcome>,<ms>` ([`Done::mark`]). The game reads it in
/// `cmac-gpu` `amd_speed::cache_async::REPORT_DONE` (same name, same form).
pub(in crate::launcher) const DONE: &str = "CMAC_AMD_BB_REPORT_DONE";

/// AMD's PCI vendor id.
const AMD: u32 = 0x1002;

/// Whether the switch is on: typed in `extra` with an on word and the card's vendor 0x1002.
/// Off by default and on every other card. Pure.
pub(in crate::launcher) fn on(extra: &str, vendor: Option<u32>) -> bool {
    vendor == Some(AMD) && super::typed(extra).get(SWITCH).is_some_and(|v| super::bench_drain::word_on(v))
}

/// Just before a game is started: with the switch on (AMD), the previous run's missing report
/// written in the black box's folder, and the word for the game; `None` with the switch off or
/// another card, where nothing at all is done (no folder read, no word, no log line).
pub(in crate::launcher) fn before_start(extra: &str, vendor: Option<u32>) -> Option<Done> {
    if !on(extra, vendor) {
        return None;
    }
    let done = write_in(&mudskipper_blackbox::store::default_dir());
    tracing::info!("{}", done.line());
    Some(done)
}

/// What came of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::launcher) enum Outcome {
    /// Every session had its report already (or there is none).
    None,
    /// The newest session without one got it.
    Written,
    /// It could not be written (too large, unreadable): the game keeps its own later try.
    Failed,
}

impl Outcome {
    fn word(self) -> &'static str {
        match self {
            Outcome::None => "none",
            Outcome::Written => "written",
            Outcome::Failed => "failed",
        }
    }
}

/// The launcher's write and its time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::launcher) struct Done {
    pub outcome: Outcome,
    pub took: Duration,
    pub page: Option<PathBuf>,
    pub why: Option<String>,
}

impl Done {
    /// The word handed to the game in [`DONE`].
    pub(in crate::launcher) fn mark(&self) -> String {
        format!("{},{}", self.outcome.word(), self.took.as_millis())
    }

    /// The launcher's line (the plan row's).
    pub(in crate::launcher) fn line(&self) -> String {
        let ms = self.took.as_millis();
        match (self.outcome, &self.page, &self.why) {
            (Outcome::Written, Some(p), _) => {
                format!("black box: previous run's report written by the launcher, {ms} ms ({SWITCH}): {}", p.display())
            }
            (Outcome::Failed, _, why) => format!(
                "black box: previous run's report not written by the launcher, {ms} ms ({SWITCH}): {}; the game tries",
                why.as_deref().unwrap_or("unknown")
            ),
            _ => format!("black box: previous run's report: none missing, {ms} ms ({SWITCH})"),
        }
    }
}

/// The missing report of `dir`'s newest session, written now: the game is not started yet, so
/// the newest session is the previous run's (`write_missing(dir, None)`). A folder that is not
/// there has nothing missing.
pub(in crate::launcher) fn write_in(dir: &Path) -> Done {
    let began = Instant::now();
    let r = if dir.is_dir() { mudskipper_blackbox::report::write_missing(dir, None) } else { Ok(None) };
    let took = began.elapsed();
    match r {
        Ok(Some(page)) => Done { outcome: Outcome::Written, took, page: Some(page), why: None },
        Ok(None) => Done { outcome: Outcome::None, took, page: None, why: None },
        Err(e) => Done { outcome: Outcome::Failed, took, page: None, why: Some(e.to_string()) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mudskipper_blackbox::{Col, Config, FrameRec, Pump, Recorder};
    use std::sync::Arc;

    #[test]
    fn off_unless_an_amd_card_and_asked() {
        for vendor in [Some(0x10DE), Some(0x8086), Some(0x1414), None] {
            assert!(!on("CMAC_AMD_BB_REPORT_AT_START=1", vendor), "{vendor:?}: another card is never touched");
            assert!(before_start("CMAC_AMD_BB_REPORT_AT_START=1", vendor).is_none(), "{vendor:?}: nothing done, no word");
        }
        assert!(!on("", Some(AMD)), "unset: off on AMD too");
        assert!(before_start("", Some(AMD)).is_none());
        assert!(!on("CMAC_AMD_BB_REPORT_AT_START=0", Some(AMD)));
        assert!(!on("CMAC_AMD_BB_REPORT_AT_START=off", Some(AMD)));
        assert!(on("CMAC_AMD_BB_REPORT_AT_START=1", Some(AMD)));
        assert!(on("CMAC_FRAME_RATE=uncapped; cmac_amd_bb_report_at_start = on", Some(AMD)));
    }

    /// A short session in `dir` that ended without a report (as a killed run's).
    fn killed_session(dir: &Path) -> PathBuf {
        let mut cfg = Config::new("test-build");
        cfg.dir = dir.to_owned();
        cfg.ring_bytes = 8 << 20;
        let rec = Arc::new(Recorder::new(8 << 20));
        let mut pump = Pump::create(rec.clone(), cfg).unwrap();
        let mut t = 0u64;
        for n in 0..120u64 {
            let mut f = FrameRec::ZERO;
            t += 16_000;
            f.set(Col::Frame, n);
            f.set(Col::TimeUs, t);
            f.set(Col::FrameUs, 16_000);
            rec.frame(&f);
        }
        pump.tick(&mut []).unwrap();
        pump.path()
    }

    #[test]
    fn the_launcher_writes_the_missing_page_once() {
        let dir = tempfile::tempdir().unwrap();
        let bb = killed_session(dir.path());
        let session = bb.file_stem().unwrap().to_string_lossy().into_owned();
        let done = write_in(dir.path());
        assert_eq!(done.outcome, Outcome::Written, "{done:?}");
        let page = done.page.clone().unwrap();
        assert_eq!(page.file_name().unwrap().to_string_lossy(), format!("{session}.html"));
        assert!(page.exists());
        assert!(done.mark().starts_with("written,"), "{}", done.mark());
        assert!(done.line().starts_with("black box: previous run's report written by the launcher, "), "{}", done.line());
        // Written once: the next start has nothing to do.
        let again = write_in(dir.path());
        assert_eq!(again.outcome, Outcome::None);
        assert!(again.mark().starts_with("none,"));
    }

    #[test]
    fn no_folder_or_a_bad_session() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(write_in(&dir.path().join("absent")).outcome, Outcome::None);
        std::fs::write(dir.path().join("session-100.bb"), b"not a session").unwrap();
        let bad = write_in(dir.path());
        assert_eq!(bad.outcome, Outcome::Failed);
        assert!(bad.mark().starts_with("failed,"));
        assert!(bad.line().contains("the game tries"), "{}", bad.line());
    }

    #[test]
    fn the_word_is_the_games_form() {
        let d = Done { outcome: Outcome::Written, took: Duration::from_millis(37), page: None, why: None };
        assert_eq!(d.mark(), "written,37");
        assert_eq!(DONE, "CMAC_AMD_BB_REPORT_DONE");
    }
}
