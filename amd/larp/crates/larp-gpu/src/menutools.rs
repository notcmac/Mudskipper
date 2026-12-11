// Ported from nvidia\larp (2026-12-11) to larp's AMD build: the F1 menu's Tools buttons.
//! The F1 menu's Tools buttons on larp, as Mudskipper's Tools tab has them
//! (2026-12-07, the user's word: Mudskipper's F1 menu items ported into
//! larp's menu, one menu on both engines). Each writes to the run's log at
//! once, when pressed; nothing here runs unless the button is pressed.
//!
//! - [`log_counters`]: Mudskipper's "Dump performance counters": the
//!   Performance tab's figures, every section, into the log;
//! - [`log_video_memory`]: Mudskipper's "Log video memory breakdown": the
//!   card's own memory and the PC's memory shared with it, budget and use;
//! - [`save_pipelines`]: Mudskipper's "Save pipeline library": the pipelines
//!   the title made that the list on disk lacks are listed for the next start
//!   now, not at the next 20 s save or the end.
//!
//! The fourth button, the recording (F2), is `overlay::record::toggle`.

/// Writes the Performance tab's figures to the log; false if there were none.
pub fn log_counters() -> bool {
    let sections = crate::overlay::perfpage::sections();
    let mut lines = 0;
    for section in &sections {
        for stat in &section.stats {
            tracing::info!(section = section.title, warn = stat.warn, "counters (menu): {}: {}", stat.label, stat.value);
            lines += 1;
        }
    }
    tracing::info!(lines, "counters (menu): written");
    lines > 0
}

/// Writes the card's memory as the system counts it to the log; false if
/// there is no device or the system did not say.
pub fn log_video_memory() -> bool {
    let Some([own_budget, own_use, shared_budget, shared_use]) = crate::host::host().and_then(|h| h.video_memory()) else {
        tracing::info!("video memory (menu): not known (no device yet)");
        return false;
    };
    tracing::info!(
        "video memory (menu): the card's own: budget {} MB, in use {} MB; the PC's shared with the card: budget {} MB, \
         in use {} MB",
        own_budget >> 20,
        own_use >> 20,
        shared_budget >> 20,
        shared_use >> 20,
    );
    true
}

/// Lists the pipelines made so far that the list on disk lacks, for the next
/// start, now; false if that failed.
pub fn save_pipelines() -> bool {
    crate::pipeline::save_lists_now()
}
