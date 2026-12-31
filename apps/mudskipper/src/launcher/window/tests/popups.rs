//! Every box the launcher can open, with samples in it (2026-12-22): what it
//! decides, that it fits, and its picture.
//!
//! The pictures go where `MUD_LAUNCHER_SHOTS` says, in the language of
//! `MUD_LANGUAGE`: `cargo test -p mudskipper popups`.

use super::*;
use crate::launcher::{addons, crash, pcchecks};
use mudskipper_core::i18n;
use std::path::PathBuf;

/// A box as a player meets it.
struct Sample {
    name: &'static str,
    /// The page behind it.
    page: Page,
    popup: ask::Popup,
    /// Its answers from left to right, and Enter's (every box: Escape leaves).
    decides: (&'static [i32], i32),
    line: Option<&'static str>,
    fault: String,
    unfolded: bool,
}

const YES_BACK: (&[i32], i32) = (&[IDYES, IDCANCEL], IDCANCEL);
const CLOSE: (&[i32], i32) = (&[IDOK], IDOK);
const NAME: (&[i32], i32) = (&[IDOK, IDCANCEL], IDOK);

fn sample(name: &'static str, page: Page, popup: ask::Popup, decides: (&'static [i32], i32)) -> Sample {
    Sample { name, page, popup, decides, line: None, fault: String::new(), unfolded: false }
}

/// The end of a run's log, as long as real ones are.
const LOG: &str = "\
[14:58:02] window 3840x2160, borderless
[14:58:03] device NVIDIA GeForce RTX 5070 Ti, driver 32.0.15.9597
[14:58:09] pipelines 60619 ready, 0 to make
[15:12:44] commit 38.2 of 47.9 GB, card 13.1 of 14.6 GB
[15:12:51] warning: the card's budget went from 14.6 to 11.2 GB
[15:12:52] error: DXGI_ERROR_DEVICE_REMOVED (0x887A0005), reason DXGI_ERROR_DEVICE_HUNG (0x887A0006) at frame 48213
[15:12:52] last pass: C:\\Users\\Player\\AppData\\Local\\mudskipper\\cmac-engine\\0123456789abcdef\\shaders\\reflection_resolve_quarter.hlsl
[15:12:52] unhandled exception 0x887A0005";

/// A report's file, as long as its name gets.
const REPORT: &str = r"C:\Users\Player\OneDrive\Desktop\bug-report-2026-12-26_rtx5070ti-1798264920.zip";

/// Every box, in the display language. (Whoever adds one adds it here.)
fn boxes() -> Vec<Sample> {
    let c = Choices { output: 3, graphics: 3, ray_tracing: true, extra: "graphics high".into(), ..timed_state(Page::Home).choices };
    let card = Some((0x10de, "NVIDIA GeForce RTX 4060", 7956 << 20));
    let (found, _) = doctor::before_play(&c, card);
    let users = [("Discord.exe".to_owned(), 5 << 30), ("chrome.exe".to_owned(), 1 << 30)];
    let shared: Vec<_> = doctor::sharing(&c, card, &users).into_iter().collect();
    let full = doctor::system(32 << 30, Some("C:\\pagefile.sys 32768 32768"), &[('C', 4 << 30)]);
    assert!(found.len() >= 3 && shared.len() == 1 && doctor::blocking(&full, || false).is_some(), "{found:?} {shared:?} {full:?}");
    let known = crash::cause_of(0x887A_0006, LOG, Maker::NvidiaRtx).expect("a cause for a hung card");
    let named = doctor::explain("unhandled exception 0x80000003 at +0x2237178", None).expect("a stop that is known");
    let parts = addons::samples::view_of(Maker::NvidiaRtx, 2).expect("the components' sample");
    let away: Vec<&addons::Row> = parts.optional.iter().collect();
    let built: Vec<&addons::Row> = parts.recommended.iter().take(2).collect();
    let fixes = [pcchecks::Fix::PageFile, pcchecks::Fix::Scheduling, pcchecks::Fix::GameMode];
    let changes = pcchecks::question(&fixes).expect("fixes that change this PC");
    let undone = [tf("launcher.checks.undo.page_file", &[&r"C:\pagefile.sys 16384 16384"]), t("launcher.checks.undo.hags").to_owned(), t("launcher.checks.undo.game_mode").to_owned()];
    let denied = anyhow::Error::from(std::io::Error::from_raw_os_error(5)).context(r"C:\Users\Player\AppData\Local\mudskipper\launcher.txt");
    let news = "A steadier frame rate in the city.\n\n- Fixed the black flicker that grew with play time\n- The launcher's boxes were rewritten\n- Add mudskipper.exe to Steam from Settings";
    let folder = r"D:\Games\Console backup\The whole game, extracted on the second of December";

    let mut all = vec![
        sample("welcome", Page::Home, hub::welcome_box(), CLOSE),
        sample("restart", Page::Checks, hub::restart_box(), YES_BACK),
        sample("fix-failed", Page::Checks, ask::Popup::trouble(t("launcher.pop.fix_failed")).text(t("launcher.checks.page.busy")).ok(t("launcher.pop.close")), CLOSE),
        sample("ready-missing", Page::Home, hub::ready_box(&["NVIDIA DLSS 310.9", "AMD FidelityFX 2.3"], false), (&[IDYES, IDNO], IDNO)),
        sample("ready-never", Page::Home, hub::ready_box(&[], false), (&[IDYES, IDNO], IDNO)),
        sample("first-run", Page::Home, hub::first_run_box(), CLOSE),
        sample("cannot-play", Page::Home, cannot_box(&full), CLOSE),
        sample("fix-first", Page::Home, fix_first_box(&found), (&[IDYES, IDNO, IDCANCEL], IDNO)),
        sample("warn-first", Page::Home, warn_first_box(&shared), (&[IDOK, IDCANCEL], IDCANCEL)),
        sample("crash-likely", Page::Home, crash_box(0x887A_0006, t(known.issue), t(known.fix), true, LOG), (&[IDHELP, IDRETRY, IDOK], IDOK)),
        sample("crash-named", Page::Home, crash_box(0x8000_0003, &named.issue, &named.fix, false, ""), (&[IDHELP, IDRETRY, IDOK], IDOK)),
        sample("update", Page::Home, update_box("2.2.0", Some(news)), YES_BACK),
        sample("update-page", Page::Home, update_page_box("2.2.0"), YES_BACK),
        sample("pc-game", Page::Home, pc_game_box(folder), CLOSE),
        sample("no-game", Page::Home, no_game_box(folder), YES_BACK),
        sample("game-gone", Page::Home, game_gone_box(), YES_BACK),
        sample("link", Page::Home, link_box("https://github.com/notcmac/mudskipper/releases/tag/v2.2.0"), CLOSE),
        sample("folder", Page::Settings, folder_box(Path::new(r"C:\Users\Player\AppData\Local\mudskipper\logs")), CLOSE),
        sample("problem", Page::Home, problem_box(false), NAME),
        sample("problem-send", Page::Home, problem_box(true), NAME),
        sample("problem-written", Page::Home, problem_box(true), NAME),
        sample("problem-words", Page::Home, problem_box(true), NAME),
        sample("problem-ready", Page::Home, problem_ready_box(REPORT, true, &Way::Paste), (&[IDIGNORE, IDCANCEL], IDIGNORE)),
        sample("problem-made", Page::Home, problem_ready_box(REPORT, false, &Way::Paste), (&[IDIGNORE, IDCANCEL], IDIGNORE)),
        sample("problem-sent", Page::Home, problem_ready_box(REPORT, false, &Way::Sent), CLOSE),
        sample("problem-limit", Page::Home, problem_ready_box(REPORT, true, &Way::Limit), (&[IDIGNORE, IDCANCEL], IDIGNORE)),
        sample("problem-not-sent", Page::Home, problem_ready_box(REPORT, true, &Way::NotSent("discord.com could not be reached (Windows error 12007)".into())), (&[IDIGNORE, IDCANCEL], IDIGNORE)),
        sample("stop", Page::Home, stop_box(), YES_BACK),
        // (The launcher-side merge's: Stop while the game runs, an earlier
        // version of the launcher, a colour of one's own.)
        sample("stop-game", Page::Home, stop_game_box(), YES_BACK),
        sample("earlier", Page::Settings, earlier_box("2.1.2", news, 0, 3), (&[IDYES, IDNO, IDCANCEL], IDNO)),
        sample("earlier-only", Page::Settings, earlier_box("2.1.2", "", 0, 1), YES_BACK),
        sample("colour", Page::Settings, profiles::colour_box(), NAME),
        sample("colour-bad", Page::Settings, profiles::colour_box(), NAME),
        sample("not-saved", Page::Settings, not_saved_box(&denied), CLOSE),
        sample("failed", Page::Settings, ask::failed(t("launcher.pop.failed.job"), &anyhow::anyhow!("access is denied").context("The shaders could not be written")), CLOSE),
        sample("failed-windows", Page::Settings, ask::failed(t("launcher.pop.failed.setting"), &denied), CLOSE),
        sample("steam", Page::Settings, profiles::steam_box(&tf("launcher.steam.failed", &[&r"C:\Program Files (x86)\Steam\userdata\1\config\shortcuts.vdf: access is denied (os error 5)"])), CLOSE),
        sample("name-save", Page::Settings, profiles::save_box(), NAME),
        sample("name-rename", Page::Settings, profiles::rename_box("Quiet nights"), NAME),
        sample("name-copy", Page::Settings, profiles::copy_box("Quiet nights"), NAME),
        sample("delete", Page::Settings, profiles::delete_box("Quiet nights", t("launcher.preset.medium")), YES_BACK),
        sample("replace", Page::Settings, profiles::replace_box(t("launcher.preset.potato")), YES_BACK),
        sample("renew-faster", Page::Home, profiles::renew_box(profiles::MEDIUM, Maker::NvidiaRtx, t("launcher.preset.medium")), YES_BACK),
        sample("renew-finer", Page::Home, profiles::renew_box(profiles::HIGH, Maker::NvidiaRtx, t("launcher.preset.high")), YES_BACK),
        sample("renew-best", Page::Home, profiles::renew_box(profiles::ULTRA, Maker::NvidiaRtx, t("launcher.preset.ultra")), YES_BACK),
        sample("renew-sharper", Page::Home, profiles::renew_box(profiles::POTATO, Maker::Amd, t("launcher.preset.potato")), YES_BACK),
        sample("reset-all", Page::Settings, profiles::reset_all_box(), YES_BACK),
        sample("rebuild", Page::Settings, profiles::rebuild_box(), YES_BACK),
        sample("import", Page::Settings, profiles::import_box("Quiet nights"), YES_BACK),
        sample("trust", Page::Mods, library::trust_box(r"D:\Mods\My collection"), YES_BACK),
        sample("market-add", Page::Market, page_market::add_box(), NAME),
        sample("fresh", Page::Saves, library::fresh_box(), YES_BACK),
        sample("restore", Page::Saves, library::restore_box(), YES_BACK),
        sample("parts-install", Page::Runtimes, page_checks::parts_box(&away, false), YES_BACK),
        sample("parts-built-in", Page::Runtimes, page_checks::parts_box(&built, false), YES_BACK),
        sample("parts-remove", Page::Runtimes, page_checks::parts_box(&away[..1], true), YES_BACK),
        sample("fix", Page::Checks, page_checks::fix_box(&changes), YES_BACK),
        sample("undo", Page::Checks, page_checks::undo_box(&undone), YES_BACK),
    ];
    for (name, popup) in ["import-older", "import-newer"].into_iter().zip(library::import_boxes()) {
        all.push(sample(name, Page::Saves, popup, YES_BACK));
    }
    // (2026-12-24: a mod from a ZIP file, and VISE's update.)
    for (name, popup) in ["zip-install", "zip-remove", "vise-update", "vise-back"].into_iter().zip(library::mod_boxes()) {
        all.push(sample(name, Page::Mods, popup, YES_BACK));
    }
    for s in &mut all {
        match s.name {
            "name-save" => s.line = Some("Quiet nights"),
            "name-rename" => (s.line, s.fault) = (Some("Balanced"), tf("launcher.profile.name_taken", &[&"Balanced"])),
            "name-copy" => s.line = Some("WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW"),
            "colour" => s.line = Some("#F97316"),
            "market-add" => s.line = Some("example.com/mods"),
            "problem" | "problem-send" => s.line = Some(""),
            "problem-words" => (s.line, s.fault) = (Some("..."), t("launcher.problem.words").to_owned()),
            "problem-written" => s.line = Some("Driving over the bridge by the docks in the rain, the road and the cars had blurry textures, and a second later the shadows beside the rail jumped. It happens every time I go faster than about 100."),
            "colour-bad" => (s.line, s.fault) = (Some("orange"), t("launcher.colour.bad").to_owned()),
            "crash-likely" | "failed-windows" => s.unfolded = true,
            _ => {}
        }
    }
    all
}

/// The window on `page`, the game in a place of nobody's in the pictures.
fn behind(page: Page, stop: bool) -> State {
    let mut s = timed_state(page);
    let public = std::env::var_os("PUBLIC").map(|p| PathBuf::from(p).join(r"Games\Mudskipper sample\game.exe")).filter(|p| p.is_file());
    if let Some(p) = public.filter(|_| std::env::var_os("MUD_LAUNCHER_SHOTS").is_some()) {
        s.choices.exe = p.to_string_lossy().into_owned();
    }
    if stop {
        s.progress = Some(Progress {
            step: 2,
            steps: 3,
            title: t("launcher.warm.label").to_owned(),
            done: 41_280,
            total: 60_619,
            detail: "41,280 / 60,619  \u{00b7}  12 min".into(),
        });
    }
    s
}

/// `s` open over its page: the picture's regions.
fn open(name: &str, s: &Sample) -> Tables {
    ask::open_for_test(Some(s.popup.clone()), s.line, s.unfolded, &s.fault);
    let tables = shot(name, &behind(s.page, s.name == "stop"));
    ask::open_for_test(None, None, false, "");
    tables
}

/// What stands in the box is inside the window, nothing lies on another, and
/// only the box answers the mouse.
fn check(name: &str, s: &Sample, tables: &Tables) {
    let regions = tables.regions();
    let ids: Vec<i32> = regions
        .iter()
        .filter_map(|r| match r.hit {
            Hit::Own(Own::Answer(id)) => Some(id),
            Hit::Own(Own::Thumb(_)) => None,
            other => panic!("{name}: under the box, {other:?} answers the mouse"),
        })
        .collect();
    let answers: Vec<i32> = ids.into_iter().filter(|&id| ask::is_answer(id)).collect();
    assert_eq!(answers, s.decides.0, "{name}: its answers, all of them to click");
    for r in regions {
        let [x, y, w, h] = r.at;
        assert!(x >= 100 && y >= 20 && x + w <= WIDTH - 100 && y + h <= HEIGHT - 20, "{name}: {r:?}");
        for other in regions {
            let [a, b, c, d] = other.at;
            let apart = x + w <= a || a + c <= x || y + h <= b || b + d <= y;
            assert!(r.hit == other.hit || apart || matches!(r.hit, Hit::Own(Own::Thumb(_))) || matches!(other.hit, Hit::Own(Own::Thumb(_))), "{name}: {r:?} over {other:?}");
        }
    }
}

/// The same choices as before the boxes were rewritten: a table a change of
/// which must be meant. Enter takes the way back or what changes nothing
/// wherever there is something to lose.
#[test]
fn every_box_decides_as_it_did() {
    for s in boxes() {
        let (answers, enter) = s.popup.decides();
        assert_eq!((answers.iter().map(|a| a.0).collect::<Vec<_>>().as_slice(), enter), s.decides, "{}", s.name);
        // The buttons say what they do.
        for (_, label) in answers {
            assert!(!["OK", "Yes", "No"].contains(&label), "{}: {label}", s.name);
        }
    }
}

/// Every box over its page, the toasts, the banners and a box on its way in,
/// in the pictures' language (English in a plain run).
#[test]
fn every_box_is_drawn_whole() {
    gdiplus();
    if std::env::var_os("MUD_LAUNCHER_SHOTS").is_some()
        && let Result::Ok(language) = std::env::var(i18n::LANGUAGE)
    {
        i18n::set_language(&language);
    }
    for s in boxes() {
        check(s.name, &s, &open(&format!("pop-{}", s.name), &s));
    }

    // Toasts: over the page, and never under a box that asks.
    let said = [
        (Tone::Busy, t("launcher.update.checking")),
        (Tone::Bad, t("launcher.pop.failed.report")),
        (Tone::Good, t("launcher.pop.toast.shortcut")),
    ];
    ask::toasts_for_test(&said);
    let tables = shot("pop-toasts", &behind(Page::Settings, false));
    let toasts: Vec<_> = tables.regions().iter().filter(|r| matches!(r.hit, Hit::Own(Own::Answer(id)) if !ask::is_answer(id))).collect();
    assert_eq!(toasts.len(), said.len());
    for r in &toasts {
        let [x, y, w, h] = r.at;
        assert!(x > WIDTH / 2 && x + w <= WIDTH && y > TOP_H && y + h <= HEIGHT, "{r:?}");
    }
    let restart = sample("restart", Page::Settings, hub::restart_box(), YES_BACK);
    check("restart over toasts", &restart, &open("pop-toasts-under-a-box", &restart));
    ask::toasts_for_test(&[]);

    // The banners, one of each tone.
    let mut tables = Tables::default();
    picture("pop-banners", &mut tables, |ui| {
        shell::backdrop(ui);
        let mut at = 60;
        for (tone, title, text) in [
            (Tone::Busy, "", t("launcher.checks.page.checking_text")),
            (Tone::Warn, "", t("launcher.checks.page.busy")),
            (Tone::Warn, t("launcher.pop.trust.title"), t("launcher.hub.trust")),
            (Tone::Bad, t("launcher.pop.failed.mods"), t("launcher.pop.reason")),
            (Tone::Good, "", t("launcher.pop.toast.shortcut")),
            (Tone::Accent, t("launcher.pop.first.title"), t("launcher.pop.first.note")),
        ] {
            at += ui.notice([60, at, 760], tone, title, text) + 14;
        }
        assert!(at < HEIGHT, "the banners end at {at}");
    });

    // On its way in: the card first, then what is on it.
    for (ms, name) in [(40, "pop-coming-1"), (90, "pop-coming-2")] {
        let mut tables = Tables::default();
        ask::comes_for_test(&mut tables, 5_000);
        let state = behind(Page::Settings, false);
        // (As in the window: the page alone, the box's first paint, and one
        // `ms` later. What moves begins to with the first paint that has it.)
        picture(name, &mut tables, |ui| {
            ui.moment(5_000);
            draw(ui, &state);
            ask::open_for_test(Some(profiles::reset_all_box()), None, false, "");
            draw(ui, &state);
            ui.moment(5_000 + ms);
            draw(ui, &state);
        });
        ask::open_for_test(None, None, false, "");
    }
}

/// Every box in every language: no word wider than its place, no answer past
/// the edge, no key and no placeholder left standing, all of it inside the
/// window. The display language is the whole process's and other tests read
/// English, so [`every_box_fits_in_every_language`] runs this one alone.
#[test]
#[ignore = "changes the display language of the whole test process: run by every_box_fits_in_every_language"]
fn boxes_in_every_language() {
    gdiplus();
    let mut wrong = Vec::new();
    let tags: Vec<&str> = i18n::languages().map(|(tag, _)| tag).collect();
    assert_eq!(tags.len(), 9);
    for tag in tags {
        i18n::set_language(tag);
        for s in boxes() {
            let name = format!("{tag} {}", s.name);
            for text in ask::words_of(&s.popup) {
                if text.starts_with("launcher.") || text.contains("{0}") || text.contains("{1}") {
                    wrong.push(format!("{name}: {text}"));
                }
            }
            let mut tables = Tables::default();
            picture(&name, &mut tables, |ui| wrong.extend(ask::misfits(ui, &s.popup).iter().map(|w| format!("{name}: {w} does not fit"))));
            // (Its details open, as tall as it gets.)
            let s = Sample { unfolded: true, ..s };
            check(&name, &s, &open(&name, &s));
        }
    }
    i18n::set_language("en");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn every_box_fits_in_every_language() {
    let run = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "launcher::window::tests::popups::boxes_in_every_language", "--ignored", "--nocapture"])
        .env_remove("MUD_LAUNCHER_SHOTS")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&run.stdout).into_owned() + &String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success() && said.contains("1 passed"), "{said}");
}
