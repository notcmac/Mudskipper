//! The launcher's text in the display language (`mudskipper_core::i18n`,
//! `MUD_LANGUAGE`, as the F1 menu chose it): the rows' and buttons' names,
//! short explanations and full help by their catalog keys, and the status
//! lines the launcher compares. The log and `launcher-output.txt` keep the
//! English in the code.

use mudskipper_core::i18n::{self, text as t};

use super::What;

/// The stem of a row's or a button's catalog keys: its name is
/// `<stem>.label`, its one or two lines of plain explanation `<stem>.short`,
/// its full help `<stem>.help`, and a button's own text `<stem>.button`
/// (2026-12-10, the launcher rework: rows in the shape "name, a short
/// explanation, the control", the full help on asking).
fn stem(what: What) -> &'static str {
    match what {
        What::Discord => "launcher.discord",
        What::Github => "launcher.github",
        // The launcher's own updates (2026-12-10, from vodka's updater).
        What::UpdateCheck => "launcher.update_check",
        What::Fsr => "launcher.fsr",
        What::FsrVersion => "launcher.fsr_version",
        What::Framegen => "launcher.framegen",
        What::FramegenTimes => "launcher.framegen_times",
        What::FramegenTarget => "launcher.framegen_target",
        // Cmac's own rows (2026-12-08).
        What::FramegenLevel => "launcher.framegen_level",
        What::Reflex => "launcher.reflex",
        What::AntiLag => "launcher.antilag",
        // (`What::Engine` went with CMAC for AMD, 2026-12-11.)
        What::PerfOverlay => "launcher.perf_overlay",
        What::Sharpen => "launcher.sharpen",
        What::Neural => "launcher.neural",
        // DLSS 5's eight controls (2026-12-22, from vodka 10616aa).
        What::NeuralPasses => "launcher.neural_passes",
        What::NeuralStyle => "launcher.neural_style",
        What::NeuralStrength => "launcher.neural_strength",
        What::NeuralDetail => "launcher.neural_detail",
        What::NeuralLocalTone => "launcher.neural_local_tone",
        What::NeuralSkinDetail => "launcher.neural_skin_detail",
        What::NeuralAutoMask => "launcher.neural_auto_mask",
        What::NeuralPreset => "launcher.neural_preset",
        // The optional components' rows (2026-12-19).
        What::XessFg => "launcher.xess_fg",
        What::FgBackend => "launcher.fg_backend",
        What::MfgUnlocker => "launcher.mfg_unlocker",
        What::Int8 => "launcher.dlss_int8",
        What::Draw => "launcher.draw",
        What::Output => "launcher.output",
        What::Cap => "launcher.cap",
        What::Console => "launcher.console",
        What::Borderless => "launcher.borderless",
        What::RayTracing => "launcher.ray_tracing",
        // The sort of ray tracing (2026-12-13).
        What::RtParts => "launcher.rt_parts",
        What::MediumGraphics => "launcher.graphics",
        What::Fast => "launcher.fast",
        What::Stream => "launcher.stream",
        What::Soft => "launcher.soft",
        What::Log => "launcher.log",
        What::GpuOpt => "launcher.gpu_opt",
        What::SlowCores => "launcher.slow_cores",
        What::Safe => "launcher.safe",
        What::Defaults => "launcher.defaults",
        // (2026-12-10: the launch overrides, a row of its own.)
        What::Overrides => "launcher.overrides",
        // 2026-12-07, plan UI-11.
        What::Browse => "launcher.browse",
        What::Prepare => "launcher.prepare",
        // The compile-before-play question's "Always do this" (2026-12-06).
        What::CompileFirst => "launcher.compile_first",
        // The opening tune (2026-12-12).
        What::ThemeTune => "launcher.theme_tune",
        What::OpeningFilm => "launcher.opening_film",
        // The saves choice for the next Play (2026-12-12).
        What::FreshGame => "launcher.fresh_game",
        What::ImportSave => "launcher.import_save",
        What::Shaders => "launcher.shaders",
        What::Warm => "launcher.warm",
        What::WarmAll => "launcher.warm_all",
        // (`launcher.logs` and `launcher.bug_report`, the rows of Open logs
        // folder and Bug report, went to the Console tab's toolbar on
        // 2026-12-11.)
        What::DlssFiles => "launcher.dlss_files",
        What::Play => "launcher.play",
    }
}

/// The text of `<stem>.<part>`, or nothing where the catalogs have none.
fn part(what: What, part: &str) -> &'static str {
    i18n::lookup(&format!("{}.{part}", stem(what))).unwrap_or("")
}

/// What the launcher calls `what`.
pub(super) fn label(what: What) -> &'static str {
    part(what, "label")
}

/// `what`'s full help (shown when its row is opened).
pub(super) fn help(what: What) -> &'static str {
    part(what, "help")
}

/// One or two lines of plain explanation under `what`'s name.
pub(super) fn short(what: What) -> &'static str {
    part(what, "short")
}

/// The text on `what`'s button, where it is another than its name.
pub(super) fn button(what: What) -> &'static str {
    match part(what, "button") {
        "" => label(what),
        text => text,
    }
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
/// or "Choose the game's folder to begin.", the game's executable until
/// 2026-12-22, when Browse began to take the folder).
pub(super) fn is_idle(status: &str) -> bool {
    status.is_empty() || status == t("launcher.status.ready") || status == t("launcher.status.choose")
}

#[cfg(test)]
mod tests {
    use super::super::super::choices::{Choices, Maker};
    use super::super::Tab;
    use super::super::settings::{self, Item, Kind};
    use super::*;

    /// Every row the Settings page can show, on any card and engine, has a
    /// name, a short explanation and its full help in the catalog; a
    /// button's row has its button's text; a short explanation is short.
    #[test]
    fn every_row_has_its_name_its_short_explanation_and_its_help() {
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            // (One pass per card since CMAC for AMD went, 2026-12-11; with
            // ray tracing off and on since 2026-12-13, for the sort of ray
            // tracing's row, shown only while it is on.)
            for ray_tracing in [false, true] {
                let c = Choices { maker, ray_tracing, ..Choices::default() };
                let cmac = true;
                for tab in Tab::ALL {
                    for item in settings::items(tab, &c, cmac) {
                        let Item::Row(what) = item else { continue };
                        assert!(!label(what).is_empty(), "{what:?}: no name");
                        assert!(!short(what).is_empty(), "{what:?}: no short explanation");
                        assert!(short(what).chars().count() <= 110, "{what:?}: its short explanation is long: {}", short(what));
                        assert!(!help(what).is_empty(), "{what:?}: no help");
                        if settings::kind_of(what) == Kind::Button {
                            assert!(!button(what).is_empty(), "{what:?}: no button text");
                        }
                    }
                }
            }
        }
        // (`What::Engine` went with CMAC for AMD, 2026-12-11.)
        assert!(!label(What::Play).is_empty(), "{:?}", What::Play);
    }

    #[test]
    fn failed_and_idle_statuses_are_told_apart() {
        assert!(is_error("Ended with 0xC0000005. If it happens again, make a bug report."));
        assert!(is_error("Not started."));
        assert!(!is_error("Done.") && !is_error("Ended with"));
        assert!(is_idle("Ready.") && is_idle("Choose the game's folder to begin.") && !is_idle("Done."));
    }
}
