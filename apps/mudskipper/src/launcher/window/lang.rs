//! The launcher's text in the display language (`mudskipper_core::i18n`,
//! `MUD_LANGUAGE`, as the F1 menu chose it): the widgets' names and help by
//! their catalog keys, and the status lines the launcher compares. The
//! English catalog holds the text the widgets had, so English reads as
//! before; the log and `launcher-output.txt` keep the English in the code.

use mudskipper_core::i18n::{self, text as t};

use super::{What, Widget};

/// The catalog keys of a widget's name and help.
fn keys(what: What) -> (&'static str, &'static str) {
    match what {
        What::TabHome => ("launcher.tab.home.label", "launcher.tab.home.help"),
        What::TabGraphics => ("launcher.tab.graphics.label", "launcher.tab.graphics.help"),
        What::TabPerformance => ("launcher.tab.performance.label", "launcher.tab.performance.help"),
        What::TabTools => ("launcher.tab.tools.label", "launcher.tab.tools.help"),
        // The Info tab and its links (2026-12-10).
        What::TabInfo => ("launcher.tab.info.label", "launcher.tab.info.help"),
        What::Discord => ("launcher.discord.label", "launcher.discord.help"),
        What::Github => ("launcher.github.label", "launcher.github.help"),
        // The launcher's own updates (2026-12-10, from vodka's updater).
        What::UpdateCheck => ("launcher.update_check.label", "launcher.update_check.help"),
        What::Minimize => ("launcher.minimize.label", "launcher.minimize.help"),
        What::Close => ("launcher.close.label", "launcher.close.help"),
        What::HomeHardware => ("launcher.home.hardware.label", "launcher.home.hardware.help"),
        What::HomeSettings => ("launcher.home.settings.label", "launcher.home.settings.help"),
        What::HomeSummary => ("launcher.home.summary.label", "launcher.home.summary.help"),
        What::Fsr => ("launcher.fsr.label", "launcher.fsr.help"),
        What::FsrVersion => ("launcher.fsr_version.label", "launcher.fsr_version.help"),
        What::Framegen => ("launcher.framegen.label", "launcher.framegen.help"),
        What::FramegenTimes => ("launcher.framegen_times.label", "launcher.framegen_times.help"),
        What::FramegenTarget => ("launcher.framegen_target.label", "launcher.framegen_target.help"),
        // Larp's own rows (2026-12-08).
        What::FramegenLevel => ("launcher.framegen_level.label", "launcher.framegen_level.help"),
        What::Reflex => ("launcher.reflex.label", "launcher.reflex.help"),
        What::AntiLag => ("launcher.antilag.label", "launcher.antilag.help"),
        What::Engine => ("launcher.engine.label", "launcher.engine.help"),
        What::PerfOverlay => ("launcher.perf_overlay.label", "launcher.perf_overlay.help"),
        What::Sharpen => ("launcher.sharpen.label", "launcher.sharpen.help"),
        What::Output => ("launcher.output.label", "launcher.output.help"),
        What::Cap => ("launcher.cap.label", "launcher.cap.help"),
        What::Console => ("launcher.console.label", "launcher.console.help"),
        What::Borderless => ("launcher.borderless.label", "launcher.borderless.help"),
        What::RayTracing => ("launcher.ray_tracing.label", "launcher.ray_tracing.help"),
        What::MediumGraphics => ("launcher.graphics.label", "launcher.graphics.help"),
        What::Fast => ("launcher.fast.label", "launcher.fast.help"),
        What::Stream => ("launcher.stream.label", "launcher.stream.help"),
        What::Soft => ("launcher.soft.label", "launcher.soft.help"),
        What::Log => ("launcher.log.label", "launcher.log.help"),
        What::GpuOpt => ("launcher.gpu_opt.label", "launcher.gpu_opt.help"),
        What::SlowCores => ("launcher.slow_cores.label", "launcher.slow_cores.help"),
        What::Safe => ("launcher.safe.label", "launcher.safe.help"),
        What::Defaults => ("launcher.defaults.label", "launcher.defaults.help"),
        // 2026-12-07, plan UI-11.
        What::Browse => ("launcher.browse.label", "launcher.browse.help"),
        What::Prepare => ("launcher.prepare.label", "launcher.prepare.help"),
        // The compile-before-play question's "Always do this" (2026-12-06).
        What::CompileFirst => ("launcher.compile_first.label", "launcher.compile_first.help"),
        What::Shaders => ("launcher.shaders.label", "launcher.shaders.help"),
        What::Warm => ("launcher.warm.label", "launcher.warm.help"),
        What::WarmAll => ("launcher.warm_all.label", "launcher.warm_all.help"),
        What::ToolsLogs => ("launcher.logs.label", "launcher.logs.help"),
        // The master plan's S3.7 (2026-12-06).
        What::BugReport => ("launcher.bug_report.label", "launcher.bug_report.help"),
        What::DlssFiles => ("launcher.dlss_files.label", "launcher.dlss_files.help"),
        What::StatusArea => ("launcher.status_area.label", "launcher.status_area.help"),
        What::Play => ("launcher.play.label", "launcher.play.help"),
    }
}

/// What the launcher calls `w`.
pub(super) fn label(w: &Widget) -> &'static str {
    t(keys(w.what).0)
}

/// `w`'s help (on hover, and in the inspector).
pub(super) fn help(w: &Widget) -> &'static str {
    t(keys(w.what).1)
}

/// `text` in capitals (for English as before: only its ASCII letters).
pub(super) fn upper(text: &str) -> String {
    if i18n::is_english() { text.to_ascii_uppercase() } else { text.to_uppercase() }
}

/// Whether the status line says the last job failed: "Ended with ..." or
/// "Not started." in the display language.
pub(super) fn is_error(status: &str) -> bool {
    let ended = t("launcher.status.ended");
    let (before, after) = ended.split_once("{0}").unwrap_or((ended, ""));
    (status.starts_with(before) && status.ends_with(after) && status.len() > before.len() + after.len())
        || status == t("launcher.status.not_started")
}

/// Whether the status line is the one shown with nothing to say ("Ready."
/// or "Choose the game's executable to begin.").
pub(super) fn is_idle(status: &str) -> bool {
    status.is_empty() || status == t("launcher.status.ready") || status == t("launcher.status.choose")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The English catalog is the widgets' own text, so the English
    /// launcher reads as it did.
    #[test]
    fn the_widgets_english_is_their_text() {
        for w in &super::super::WIDGETS {
            let (label, help) = keys(w.what);
            assert_eq!(i18n::english(label), Some(w.label), "{label}");
            assert_eq!(i18n::english(help), Some(w.help), "{help}");
        }
    }

    #[test]
    fn failed_and_idle_statuses_are_told_apart() {
        assert!(is_error("Ended with 0xC0000005. Check logs: launcher-output.txt and the newest play log."));
        assert!(is_error("Not started."));
        assert!(!is_error("Done.") && !is_error("Ended with"));
        assert!(is_idle("Ready.") && is_idle("Choose the game's executable to begin.") && !is_idle("Done."));
    }
}
