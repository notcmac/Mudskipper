//! The window's frame with PLAY in it (2026-12-30): PLAY in the middle of
//! the Play page and the left buttons beside it, both there and nowhere else,
//! and the other pages from the window's left edge to its right one, at the
//! smallest window and at others, in every language, in every state.
//!
//! The pictures go where `MUD_LAUNCHER_SHOTS` says:
//! `cargo test -p mudskipper frame_in_every_language -- --ignored`.

use super::*;
use crate::launcher::health::Summary;
use crate::launcher::runtimes::Level;
use crate::launcher::stop::Shown;
use mudskipper_core::i18n;

/// The layout's sizes: the smallest, a tall window, a wide low one, a window that fills a screen
/// of 2560 x 1440, and one wider than the pages are laid out.
const SIZES: [(i32, i32); 5] = [(WIDTH, HEIGHT), (WIDTH, 1180), (1700, HEIGHT), (1777, 1000), (2560, 1440)];

/// The pages besides Play and Settings, and what fills each.
const FULL: [(Page, fn(u32)); 8] = [
    (Page::Benchmark, |_| {}),
    (Page::Saves, library::sample),
    (Page::Mods, library::sample),
    (Page::Market, page_market::sample),
    (Page::Achievements, page_achievements::sample),
    (Page::Checks, page_checks::sample),
    (Page::Console, page_console::sample),
    (Page::Info, page_info::sample),
];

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
    let home = page == Page::Home;
    assert_eq!(at(Own::Play).is_some(), home, "{name}: PLAY");
    assert_eq!(at(Own::PlaySettings).is_some(), home && !matches!(now, Now::Shaders | Now::Playing), "{name}: PLAY's arrow");
    assert_eq!(at(Own::PlayNow).is_some(), home && now == Now::Shaders, "{name}: PLAY NOW");
    let chips = regions.iter().filter(|r| matches!(r.hit, Hit::Own(Own::Chip(_)))).count();
    assert_eq!(chips, if home && now == Now::Wrong { 3 } else { 0 }, "{name}: the checks to look at");
    // The left buttons in their column there; the others have its room.
    let left = [Own::Nav(Page::Console), Own::Problem, Own::Discord, Own::Do(What::Github), Own::Nav(Page::Info)].map(at);
    assert!(left.iter().all(|at| at.is_some_and(|r| r[0] + r[2] <= SIDE_W) == home && at.is_some() == home), "{name}: {left:?}");
    // The middle of the Play page is the window's own, as long as the cards leave it that.
    if home && lw() >= 1700 {
        let left = at(Own::PlayNow).or(at(Own::Play)).unwrap();
        let right = at(Own::PlaySettings).or(at(Own::Play)).unwrap();
        let middle = (left[0] + right[0] + right[2]) / 2;
        assert!((middle - lw() / 2).abs() <= 1, "{name}: PLAY about {middle} of {}", lw());
    }
}

/// The left buttons' texts in the display language: each on its button with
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
    });
}

/// PLAY NOW and CANCEL beside it, whole at 14 in the places they were drawn in.
fn pair_fits(tag: &str, [first, second]: [Rect; 2], wrong: &mut Vec<String>) {
    assert_eq!(first[0] + first[2] + shell::HALVES, second[0], "{tag}: beside each other");
    println!("{tag}: the pair is {} x {}", second[0] + second[2] - first[0], first[3]);
    picture("frame-measure", &mut Tables::default(), |ui| {
        for (label, at) in [(t("launcher.play.now"), first), (t("launcher.bar.cancel"), second)] {
            let (needs, room) = (ui.c.width_in(kit::Face::Heading, label, 14, 600), at[2] - 16);
            println!("{tag}: {label:?} takes {needs} of {room}");
            if needs > room {
                wrong.push(format!("{tag}: {label:?} takes {needs} of {room}"));
            }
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
                    if page == Page::Home && now == Now::Shaders && (w, h) == SIZES[0] {
                        let of = |own: Own| tables.regions().iter().find(|r| r.hit == Hit::Own(own)).unwrap().at;
                        pair_fits(tag, [of(Own::PlayNow), of(Own::Play)], &mut wrong);
                    }
                }
                shell::playing_for_test(None);
                if page != Page::Home {
                    continue;
                }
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
            // The others, with something on each.
            for (page, sample) in FULL {
                sample(1);
                let name = format!("wide-{tag}-{page:?}@{w}x{h}").to_ascii_lowercase();
                let tables = shot(&name, &state(page, Now::Ready));
                check(&name, page, Now::Ready, &tables);
                sample(0);
            }
        }
        LAYOUT[0].store(WIDTH, Ordering::Relaxed);
        LAYOUT[1].store(HEIGHT, Ordering::Relaxed);
    }
    i18n::set_language("en");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The Play page has no bar and no panel: what stands on its own ground, the
/// haze and the two glows, is read there in every theme (4.5 is what WCAG asks
/// of small text).
#[test]
fn the_play_pages_ground_is_read_on_in_every_theme() {
    use mudskipper_menu::skins::{contrast, parts};
    gdiplus();
    for (n, skin) in skin::ALL.iter().enumerate() {
        picture(&format!("ground-{}", skin.id), &mut Tables::default(), |ui| {
            skin::set(n);
            // The least any of these inks has on the ground in `area`.
            let least = |ui: &Ui, [x, y, w, h]: Rect, inks: &[u32]| {
                let mut least = f32::MAX;
                for px in (x..x + w).step_by(8) {
                    for py in (y..y + h).step_by(6) {
                        // SAFETY: a pixel of the picture being drawn.
                        let c = unsafe {
                            GdipFlush(ui.c.graphics, FlushIntentionSync);
                            GetPixel(ui.c.dc, px, py)
                        };
                        let ground = [c as u8, (c >> 8) as u8, (c >> 16) as u8];
                        least = inks.iter().map(|&ink| contrast(parts(skin::rgb(ink)), ground)).fold(least, f32::min);
                    }
                }
                least
            };
            shell::backdrop(ui);
            let top = least(ui, [0, 0, WIDTH, TOP_H], &[kit::INK, kit::SUBTEXT, kit::ROSE]);
            let left = least(ui, [0, TOP_H, SIDE_W, HEIGHT - TOP_H], &[kit::INK, kit::SUBTEXT, kit::ROSE, kit::ROSE_BRIGHT, kit::DIM]);
            // (The buttons lay their own light on it: one drawn, beside its text.)
            let at = [12, HEIGHT - 200, 200, 32];
            ui.button(at, &kit::Button::secondary(""), Own::Problem);
            let button = least(ui, [at[0] + 6, at[1] + 6, at[2] - 12, at[3] - 12], &[kit::INK, kit::SUBTEXT]);
            println!("{}: top {top:.1}, left {left:.1}, buttons {button:.1}", skin.id);
            assert!(top >= 4.5 && left >= 4.5 && button >= 4.5, "{}: top {top}, left {left}, buttons {button}", skin.id);
            skin::set(0);
        });
    }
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
