//! The Quick setup (2026-12-29): the presets across the top, and under them
//! the twelve settings in one list, at every size of the page, in every
//! language, by mouse and by the arrow keys (a controller's too: its buttons
//! come as keys, `controls::poll`).
//!
//! The pictures go where `MUD_LAUNCHER_SHOTS` says:
//! `cargo test -p mudskipper quick_setup -- --ignored`.

use super::*;
use kit::{CHOICE_H, SWITCH_H, SWITCH_W};
use profiles::Action;
use settings::Id;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_LEFT, VK_RIGHT, VK_UP};

/// The page's areas: the window's own with the left panel in and out, a full
/// screen of 1920 x 1080 and of 3840 x 1600, and one too low for the list.
const AREAS: [Rect; 5] = [PAGE, [0, TOP_H, WIDTH, BOTTOM_Y - TOP_H], [0, TOP_H, 1920, 948], [240, TOP_H, 3600, 1468], [240, TOP_H, 1020, 420]];

fn choices(maker: Maker) -> Choices {
    let c = Choices { maker, fsr: 2, cap: "8.333".into(), ..timed_state(Page::Settings).choices };
    if maker == Maker::NvidiaRtx { c } else { Choices { dlss: false, ..c } }
}

fn state(c: &Choices) -> State {
    State { choices: c.clone(), tab: Tab::Start, ..timed_state(Page::Settings) }
}

/// The page alone, in `area`. Returns how far its list is scrolled.
fn page(name: &str, tables: &mut Tables, area: Rect, c: &Choices) -> i32 {
    let state = state(c);
    let mut scrolled = 0;
    picture(name, tables, |ui| {
        shell::backdrop(ui);
        settings::draw(ui, area, &state);
        scrolled = ui.scrolled(settings::ROWS).0;
    });
    scrolled
}

fn profile(a: Action) -> Hit {
    Hit::Own(Own::Hub(hub::Action::Profile(a)))
}

/// The regions of the setting `id`, in the order they were drawn.
fn regions_of(tables: &Tables, id: Id) -> Vec<Rect> {
    tables
        .regions()
        .iter()
        .filter(|r| match r.hit {
            Hit::Own(Own::Toggle(what) | Own::Step(what, _) | Own::Pick(what, _)) => Id::Row(what) == id,
            Hit::Own(Own::Hub(hub::Action::Profile(Action::Choose(of, _)))) => of == id,
            _ => false,
        })
        .map(|r| r.at)
        .collect()
}

fn cards(tables: &Tables) -> Vec<Rect> {
    (0..profiles::CUSTOM).filter_map(|n| tables.regions().iter().find(|r| r.hit == profile(Action::Pick(n))).map(|r| r.at)).collect()
}

/// Whether `id` is a setting that is only on or off.
fn is_switch(id: Id, c: &Choices) -> bool {
    settings::catalog::options(id, c).0 == [t("launcher.value.off"), t("launcher.value.on")]
}

/// The page in one language: the five cards in a row that stays, the settings
/// one under the other in their order, each control at the list's right end,
/// inside the page, clear of its name and of every other. What does not fit
/// goes to `wrong`.
fn check(tag: &str, maker: Maker, wrong: &mut Vec<String>) {
    let mut c = choices(maker);
    profiles::preset(&mut c, profiles::MEDIUM);
    // (Changed since, so that Undo, Reset and New profile are all there.)
    profiles::use_for_test(Some(profiles::MEDIUM), None);
    profiles::keep_for_undo(&c);
    let textures = Id::Key("CMAC_TEXTURE_DETAIL");
    let other = (settings::catalog::options(textures, &c).1 + 1) % 3;
    settings::catalog::set(textures, other, &mut c);
    for (a, area) in AREAS.into_iter().enumerate() {
        let name = format!("quick-{tag}-{maker:?}-{a}").to_ascii_lowercase();
        let mut tables = Tables::default();
        kit::scroll_to(settings::ROWS, 0);
        page(&name, &mut tables, area, &c);
        controls_lie_clear(&tables, &name);
        let top = cards(&tables);
        assert_eq!(top.len(), profiles::CUSTOM, "{name}: the presets");
        for pair in top.windows(2) {
            assert_eq!((pair[0][1], pair[0][2], pair[0][3]), (pair[1][1], pair[1][2], pair[1][3]), "{name}: equal cards in one row");
            assert!(pair[0][0] + pair[0][2] < pair[1][0], "{name}: side by side");
        }
        let buttons: Vec<Rect> = [Action::Undo, Action::Use(profiles::MEDIUM), Action::Create].into_iter().filter_map(|a| tables.regions().iter().find(|r| r.hit == profile(a)).map(|r| r.at)).collect();
        assert_eq!(buttons.len(), 3, "{name}: Undo, Reset, New profile");

        // Down the whole list, a third of a page at a time: each setting's place in it.
        let mut at: Vec<Option<Vec<Rect>>> = vec![None; settings::QUICK.len()];
        let mut scrolled = 0;
        loop {
            for (n, id) in settings::QUICK.into_iter().enumerate() {
                let found = regions_of(&tables, id);
                // (A part cut by the view's edge is lower than it is.)
                let whole = !found.is_empty() && found.iter().all(|r| r[3] >= if is_switch(id, &c) { SWITCH_H } else { CHOICE_H - 6 });
                if whole && at[n].is_none() {
                    at[n] = Some(found.into_iter().map(|r| [r[0], r[1] + scrolled, r[2], r[3]]).collect());
                }
            }
            if at.iter().all(Option::is_some) {
                break;
            }
            kit::scroll_to(settings::ROWS, scrolled + 40);
            let now = page(&name, &mut tables, area, &c);
            if now == scrolled {
                break;
            }
            scrolled = now;
            assert_eq!(cards(&tables), top, "{name}: the presets stay as the list scrolls");
            controls_lie_clear(&tables, &name);
        }
        let mut middle = 0;
        let mut right = None;
        let mut names = Tables::default();
        for (n, id) in settings::QUICK.into_iter().enumerate() {
            let Some(at) = &at[n] else { panic!("{name}: {id:?} is not there") };
            let (l, r) = (at.iter().map(|r| r[0]).min().unwrap(), at.iter().map(|r| r[0] + r[2]).max().unwrap());
            let mid = at[0][1] + at[0][3] / 2;
            assert!(at.iter().all(|r| r[1] + r[3] / 2 == mid), "{name}: {id:?} on one line");
            // One under the other: never two on a line.
            if n > 0 {
                assert_eq!(mid - middle, settings::QUICK_H, "{name}: {id:?} right under the one before");
            }
            middle = mid;
            assert!(l >= area[0] && r <= area[0] + area[2], "{name}: {id:?} in the page");
            if is_switch(id, &c) {
                assert_eq!((at.len(), at[0][2], at[0][3]), (1, SWITCH_W, SWITCH_H), "{name}: {id:?} is one small switch");
                assert_eq!(*right.get_or_insert(r), r, "{name}: {id:?} at the right end");
            }
            // Its name ends before its control begins, in its language. (The one chosen of a
            // few is no place to click: with what it takes.)
            picture("quick-measure", &mut names, |ui| {
                let list_w = (area[2] - 2 * kit::PAGE_PAD - 226).min(settings::QUICK_W);
                let list_x = area[0] + kit::PAGE_PAD + 226 + (area[2] - 2 * kit::PAGE_PAD - 226 - list_w) / 2;
                let (all, chosen) = settings::catalog::options(id, &c);
                let labels: Vec<&str> = all.iter().map(String::as_str).collect();
                let stepper = at.len() == 3 && at[0][2] == CHOICE_H - 6;
                let begins = if stepper || is_switch(id, &c) { l } else { list_x + list_w - 16 - ui.segmented_w(&labels) };
                let ends = list_x + 16 + ui.c.text_width(settings::catalog::label(id), 14, 600);
                if ends + 17 > begins {
                    wrong.push(format!("{name}: {id:?}: its name ends at {ends}, its control begins at {begins}"));
                }
                if stepper {
                    let room = at[1][0] + at[1][2] - at[0][0] - 2 * (CHOICE_H - 6) - 10;
                    let said = labels[chosen].split(['(', '\u{ff08}']).next().unwrap_or_default().trim_end();
                    if ui.c.text_width(said, 13, 600) > room {
                        wrong.push(format!("{name}: {id:?}: {said:?} is wider than {room}"));
                    }
                }
            });
        }
        // The line over the list: its title, what is in use and the buttons.
        picture("quick-measure", &mut names, |ui| {
            // Each card's name (alone where there is no room for the mark of the one in use).
            for preset in &profiles::CHOICES[..profiles::CUSTOM] {
                if ui.c.text_width(t(preset), 14, 700) > top[0][2] - 24 {
                    wrong.push(format!("{name}: {:?} is wider than its card", t(preset)));
                }
            }
            // (With the left panel in, the preset's name alone where the whole does not fit.)
            let name_only = t("launcher.preset.medium");
            let said = if area[2] > 1020 { tf("launcher.setup.picture.kept_changed", &[&name_only]) } else { name_only.to_owned() };
            let ends = top[0][0] + ui.c.text_width(t("launcher.settings.quick"), 17, 700) + 20 + ui.c.text_width(&said, 13, 600);
            let begins = buttons.iter().map(|r| r[0]).min().unwrap();
            if ends > begins {
                wrong.push(format!("{name}: {said:?} ends at {ends}, the buttons begin at {begins}"));
            }
        });
        // At the window's own size with the left panel out, as it opens, no line of it is far.
        if a == 1 {
            println!("{name}: cards {} high, last seen after {scrolled}", top[0][3]);
        }
    }
    profiles::use_for_test(None, None);
    profiles::forget_undo();
}

/// The arrow keys: down from a preset through every setting in its order to
/// the last, none left out, and up again; the list comes along where it is
/// lower than its rows; along a control and out of it; a press keeps its place.
fn keys() {
    let c = choices(Maker::NvidiaRtx);
    profiles::use_for_test(Some(profiles::MEDIUM), None);
    let id_at = |tables: &Tables, hit: Hit| settings::QUICK.into_iter().position(|id| regions_of(tables, id).iter().any(|at| tables.regions().iter().any(|r| r.hit == hit && r.at == *at)));
    for area in [PAGE, AREAS[4]] {
        let mut tables = Tables::default();
        kit::scroll_to(settings::ROWS, 0);
        controls::focus(profile(Action::Pick(0)));
        page("quick-keys", &mut tables, area, &c);
        let press = |tables: &mut Tables, key: u16| {
            let to = settings::quick_key(controls::focused(), key, tables.regions());
            if let Some(to) = to {
                controls::focus(to);
                page("quick-keys", tables, area, &c);
            }
            to
        };
        // (Past the buttons over the list, if any.)
        while let Some(hit) = press(&mut tables, VK_DOWN) {
            if id_at(&tables, hit).is_some() {
                break;
            }
        }
        let there = |tables: &Tables| {
            let hit = controls::focused().unwrap();
            let r = tables.regions().iter().find(|r| r.hit == hit).unwrap_or_else(|| panic!("{hit:?} is not in sight"));
            assert!(r.at[3] >= SWITCH_H, "{hit:?} is cut: {:?}", r.at);
            id_at(tables, hit).unwrap()
        };
        let mut seen = vec![there(&tables)];
        while press(&mut tables, VK_DOWN).is_some() {
            seen.push(there(&tables));
        }
        assert_eq!(seen, (0..settings::QUICK.len()).collect::<Vec<_>>(), "down, in {area:?}");
        while press(&mut tables, VK_UP).is_some() {
            seen.push(there(&tables));
        }
        assert_eq!(seen[settings::QUICK.len()..], (0..settings::QUICK.len() - 1).rev().collect::<Vec<_>>(), "up, in {area:?}");
        // On the first row, a choice between arrows: from the right one to the left one, then
        // to the places; and nowhere past the right one.
        assert_eq!(controls::focused(), Some(Hit::Own(Own::Step(What::Output, false))));
        assert_eq!(press(&mut tables, VK_RIGHT), Some(Hit::Own(Own::Step(What::Output, false))));
        assert_eq!(press(&mut tables, VK_LEFT), Some(Hit::Own(Own::Step(What::Output, true))));
        assert_eq!(press(&mut tables, VK_LEFT), Some(Hit::Own(Own::SubTab(Tab::Start))));
        assert_eq!(press(&mut tables, VK_DOWN), None, "the window's own way from there");
    }

    // A switch pressed: the keys stay on it, and it is the other way round.
    let mut c = c;
    let vsync = Id::Key("CMAC_VSYNC");
    let mut tables = Tables::default();
    kit::scroll_to(settings::ROWS, 0);
    page("quick-keys", &mut tables, PAGE, &c);
    let was = settings::catalog::options(vsync, &c).1;
    let press = profile(Action::Choose(vsync, u16::from(was == 0)));
    assert!(tables.regions().iter().any(|r| r.hit == press));
    controls::focus(press);
    settings::catalog::set(vsync, 1 - was, &mut c);
    page("quick-keys", &mut tables, PAGE, &c);
    assert_eq!(controls::focused(), Some(profile(Action::Choose(vsync, was as u16))));
    // On another page the keys go the window's own way.
    let other = State { tab: Tab::Display, ..state(&c) };
    picture("quick-keys", &mut tables, |ui| settings::draw(ui, PAGE, &other));
    assert_eq!(settings::quick_key(controls::focused(), VK_DOWN, tables.regions()), None);
    controls::clear();
    profiles::use_for_test(None, None);
}

/// The mouse: the switch answers in all of its 44 x 24 and nowhere beside it,
/// and a press is that setting's own.
fn mouse() {
    let c = choices(Maker::NvidiaRtx);
    let mut tables = Tables::default();
    kit::scroll_to(settings::ROWS, 0);
    page("quick-mouse", &mut tables, PAGE, &c);
    let switches: Vec<Id> = settings::QUICK.into_iter().filter(|&id| is_switch(id, &c)).collect();
    assert_eq!(switches, [Id::Row(What::Borderless), Id::Key("CMAC_VSYNC"), Id::Key("CMAC_MOTION_BLUR"), Id::Key("CMAC_DEPTH_OF_FIELD")]);
    for id in switches {
        let at = regions_of(&tables, id);
        let [x, y, w, h] = at[0];
        let hit = tables.at(x + w / 2, y + h / 2);
        assert!(hit.is_some());
        for (px, py) in [(x, y), (x + w - 1, y), (x, y + h - 1), (x + w - 1, y + h - 1)] {
            assert_eq!(tables.at(px, py), hit, "{id:?}: its corner {px}, {py}");
        }
        for (px, py) in [(x - 1, y + 2), (x + w, y + 2), (x + 2, y - 1), (x + 2, y + h)] {
            assert_eq!(tables.at(px, py), None, "{id:?}: beside it at {px}, {py}");
        }
    }
}

#[test]
#[ignore = "changes the display language of the whole test process: run by the_quick_setup_is_one_list_in_every_language"]
fn quick_setup_in_every_language() {
    gdiplus();
    settings::look_as("", false, None);
    keys();
    mouse();
    let mut wrong = Vec::new();
    let tags: Vec<&str> = mudskipper_core::i18n::languages().map(|(tag, _)| tag).collect();
    assert_eq!(tags.len(), 9);
    for tag in tags {
        mudskipper_core::i18n::set_language(tag);
        for maker in [Maker::NvidiaRtx, Maker::Amd, Maker::Other] {
            check(tag, maker, &mut wrong);
        }
    }
    mudskipper_core::i18n::set_language("en");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_quick_setup_is_one_list_in_every_language() {
    let run = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "launcher::window::tests::quick_setup::quick_setup_in_every_language", "--ignored", "--nocapture"])
        .env_remove("MUD_LAUNCHER_SHOTS")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&run.stdout).into_owned() + &String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success() && said.contains("1 passed"), "{said}");
}
