//! The window's frame with PLAY in it (2026-12-30): PLAY in the middle of
//! Home and small at the top of the left panel on every other page, at the
//! smallest window and at others, in every language, in every state it has.
//!
//! The pictures go where `MUD_LAUNCHER_SHOTS` says:
//! `cargo test -p mudskipper frame_in_every_language -- --ignored`.

use super::*;
use crate::launcher::health::Summary;
use crate::launcher::runtimes::Level;
use crate::launcher::stop::Shown;
use mudskipper_core::i18n;

/// The layout's sizes: the smallest, a tall window, a wide low one, a screen.
const SIZES: [(i32, i32); 4] = [(WIDTH, HEIGHT), (WIDTH, 1180), (1700, HEIGHT), (1920, 1080)];

/// What PLAY and the line under it can have to say.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Now {
    Ready,
    Wrong,
    NoGame,
    Shaders,
    Playing,
}

fn state(page: Page, now: Now) -> State {
    let s = State { cache: CacheHealth::Warm(Default::default()), ..timed_state(page) };
    match now {
        Now::Ready | Now::Playing => s,
        Now::Wrong => State {
            sample: Some(Sample {
                checks: Summary { known: true, problems: 1, recommended: 2 },
                runtimes: Summary { known: true, problems: 1, recommended: 1 },
                rows: [Some(Level::Problem), Some(Level::Recommended)],
                vram: "16",
            }),
            ..s
        },
        Now::NoGame => State { choices: Choices { exe: String::new(), ..s.choices.clone() }, status: t("launcher.status.choose").into(), ..s },
        Now::Shaders => State {
            progress: Some(Progress { step: 2, steps: 3, title: t("launcher.warm.label").to_owned(), done: 41_280, total: 60_619, detail: "41,280 / 60,619  \u{00b7}  12 min".into() }),
            compile: CompileUi { first: true },
            ..s
        },
    }
}

/// Everything there is to click inside the window and clear of all the rest,
/// and what must be there, there.
fn check(name: &str, page: Page, now: Now, tables: &Tables) {
    let regions = tables.regions();
    for (n, r) in regions.iter().enumerate() {
        let [x, y, w, h] = r.at;
        assert!(x >= 0 && y >= 0 && x + w <= lw() && y + h <= lh(), "{name}: {r:?} is outside");
        for other in &regions[n + 1..] {
            let [a, b, c, d] = other.at;
            assert!(x + w <= a || a + c <= x || y + h <= b || b + d <= y, "{name}: {r:?} over {other:?}");
        }
    }
    let at = |own: Own| regions.iter().find(|r| r.hit == Hit::Own(own)).map(|r| r.at);
    let play = at(Own::Play).unwrap_or_else(|| panic!("{name}: PLAY"));
    assert_eq!(play[0] + play[2] <= SIDE_W, page != Page::Home, "{name}: {play:?}");
    assert_eq!(at(Own::PlaySettings).is_some(), !matches!(now, Now::Shaders | Now::Playing), "{name}: PLAY's arrow");
    assert_eq!(at(Own::PlayNow).is_some(), now == Now::Shaders, "{name}: PLAY NOW");
    let chips = regions.iter().filter(|r| matches!(r.hit, Hit::Own(Own::Chip(_)))).count();
    let wanted = match (page, now) {
        (Page::Home, Now::Wrong) => 3,
        (Page::Home, _) | (_, Now::Ready | Now::Shaders | Now::Playing) => 0,
        _ => 1,
    };
    assert_eq!(chips, wanted, "{name}: the checks to look at");
}

/// The left panel's texts in the display language: each on its button with
/// room at both ends.
fn panel_fits(tag: &str, wrong: &mut Vec<String>) {
    picture("frame-measure", &mut Tables::default(), |ui| {
        for label in [t(Page::Console.name()), t("launcher.bug_report.label"), t("launcher.nav.discord")] {
            let (needs, room) = (ui.c.text_width(label, 13, 600) + 24, SIDE_W - 24);
            println!("{tag}: {label:?} takes {needs} of {room}");
            // (`Ui::button` keeps 10 free at each end.)
            if needs + 20 > room {
                wrong.push(format!("{tag}: {label:?} takes {needs} of {room}"));
            }
        }
        for key in ["launcher.play.label", "launcher.hub.finish", "launcher.hub.playing", "launcher.play_menu.prepare"] {
            let label = t(key);
            // (The smallest it is drawn in the left panel.)
            if key != "launcher.play_menu.prepare" && ui.c.width_in(kit::Face::Heading, label, 12, 600) > SIDE_W - 24 - 16 {
                wrong.push(format!("{tag}: {label:?} is too long for PLAY's place"));
            }
        }
        // (PLAY NOW has the wider half of that place, and is drawn at 11 at the least.)
        let label = t("launcher.play.now");
        let (needs, room) = (ui.c.width_in(kit::Face::Heading, label, 11, 600), (SIDE_W - 24 - shell::HALVES) * 11 / 20 - 16);
        println!("{tag}: {label:?} takes {needs} of {room}");
        if needs > room {
            wrong.push(format!("{tag}: {label:?} takes {needs} of {room}"));
        }
    });
}

#[test]
#[ignore = "changes the size of the layout and the display language of the whole test process: run by play_stands_right_in_every_window"]
fn frame_in_every_language() {
    gdiplus();
    let mut wrong = Vec::new();
    let tags: Vec<&str> = i18n::languages().map(|(tag, _)| tag).collect();
    assert_eq!(tags.len(), 9);
    for tag in tags {
        i18n::set_language(tag);
        panel_fits(tag, &mut wrong);
        for (w, h) in SIZES {
            LAYOUT[0].store(w, Ordering::Relaxed);
            LAYOUT[1].store(h, Ordering::Relaxed);
            for page in [Page::Home, Page::Settings, Page::Mods] {
                for now in [Now::Ready, Now::Wrong, Now::NoGame, Now::Shaders, Now::Playing] {
                    shell::playing_for_test((now == Now::Playing).then_some(Shown::Running));
                    let name = format!("frame-{tag}-{page:?}-{now:?}@{w}x{h}").to_ascii_lowercase();
                    let tables = shot(&name, &state(page, now));
                    check(&name, page, now, &tables);
                }
                shell::playing_for_test(None);
                // The ways to start, open: inside the window, clear of PLAY.
                let name = format!("frame-{tag}-{page:?}-menu@{w}x{h}").to_ascii_lowercase();
                let ready = state(page, Now::Ready);
                let play = shot(&name, &ready).regions().iter().find(|r| r.hit == Hit::Own(Own::Play)).unwrap().at;
                play_menu::set_open(true);
                let tables = shot(&name, &ready);
                play_menu::set_open(false);
                let choices: Vec<Rect> = tables.regions().iter().filter(|r| matches!(r.hit, Hit::Own(Own::PlayChoice(_)))).map(|r| r.at).collect();
                assert_eq!(choices.len(), 4, "{name}");
                for [x, y, cw, ch] in choices {
                    assert!(x >= 0 && x + cw <= w && y >= play[1] + play[3] && y + ch <= h, "{name}: {:?} under {play:?}", [x, y, cw, ch]);
                }
            }
        }
        LAYOUT[0].store(WIDTH, Ordering::Relaxed);
        LAYOUT[1].store(HEIGHT, Ordering::Relaxed);
    }
    i18n::set_language("en");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn play_stands_right_in_every_window() {
    let run = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "launcher::window::tests::frame::frame_in_every_language", "--ignored", "--nocapture"])
        .env_remove("MUD_LAUNCHER_SHOTS")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&run.stdout).into_owned() + &String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success() && said.contains("1 passed"), "{said}");
}
