//! The Quick setup (2026-12-29): the presets across the top, and under them
//! the twelve settings in one list, at every size of the page, in every
//! language, by mouse and by the arrow keys (a controller's too: its buttons
//! come as keys, `controls::poll`).
//!
//! The pictures go where `MUD_LAUNCHER_SHOTS` says:
//! `cargo test -p mudskipper quick_setup -- --ignored`.

use super::*;
use kit::{Button, CHOICE_H, SWITCH_H, SWITCH_W};
use profiles::Action;
use settings::Id;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_LEFT, VK_RETURN, VK_RIGHT, VK_UP};
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_CHILD, WS_POPUP};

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
    kit::STEPPED.with_borrow_mut(Vec::clear);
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
        // It opens with whole rows only: as many as there is room for.
        let opens = settings::QUICK.into_iter().take_while(|&id| !regions_of(&tables, id).is_empty()).count();
        for (n, id) in settings::QUICK.into_iter().enumerate() {
            let found = regions_of(&tables, id);
            assert_eq!(found.is_empty(), n >= opens, "{name}: {id:?}");
            assert!(found.iter().all(|r| r[3] >= if is_switch(id, &c) { SWITCH_H } else { CHOICE_H - 6 }), "{name}: {id:?} is cut as the page opens: {found:?}");
        }
        assert!(opens >= 5, "{name}: {opens} rows");
        let top = cards(&tables);
        assert_eq!(top.len(), profiles::CUSTOM, "{name}: the presets");
        for pair in top.windows(2) {
            assert_eq!((pair[0][1], pair[0][2], pair[0][3]), (pair[1][1], pair[1][2], pair[1][3]), "{name}: equal cards in one row");
            assert!(pair[0][0] + pair[0][2] < pair[1][0], "{name}: side by side");
        }
        let buttons: Vec<Rect> = [Action::Undo, Action::Use(profiles::MEDIUM), Action::Create].into_iter().filter_map(|a| tables.regions().iter().find(|r| r.hit == profile(a)).map(|r| r.at)).collect();
        assert_eq!(buttons.len(), 3, "{name}: Undo, Reset, New profile");
        picture("quick-measure", &mut Tables::default(), |ui| {
            settings::draw(ui, area, &state(&c));
            for tool in [Action::Undo, Action::Use(profiles::MEDIUM), Action::Create] {
                assert_eq!(ui.region(profile(tool)).map(|(at, r)| (at[3], r)), Some((34, 17)), "{name}: {tool:?} has round ends");
            }
        });

        // Down the whole list, a third of a page at a time: each setting's place in it, and
        // what one between two arrows says.
        let mut at: Vec<Option<Vec<Rect>>> = vec![None; settings::QUICK.len()];
        let mut stepped = vec![None; settings::QUICK.len()];
        let mut scrolled = 0;
        loop {
            for (n, id) in settings::QUICK.into_iter().enumerate() {
                let found = regions_of(&tables, id);
                // (A part cut by the view's edge is lower than it is.)
                let whole = !found.is_empty() && found.iter().all(|r| r[3] >= if is_switch(id, &c) { SWITCH_H } else { CHOICE_H - 6 });
                if whole && at[n].is_none() {
                    stepped[n] = kit::STEPPED.with_borrow(|all| all.iter().find(|(r, _)| [r[0] + 3, r[1] + 3] == found[0][..2]).map(|(_, said)| said.clone()));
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
        let list_w = (area[2] - 2 * kit::PAGE_PAD - 226).min(820);
        let list_x = area[0] + kit::PAGE_PAD + 226 + (area[2] - 2 * kit::PAGE_PAD - 226 - list_w) / 2;
        // Every control ends 16 before the list does.
        let right = list_x + list_w - 16;
        if a == 2 {
            // (1920 wide: 820 in the middle of what is right of the places.)
            assert_eq!((list_x, right), (663, 1467), "{name}");
        }
        let mut names = Tables::default();
        for (n, id) in settings::QUICK.into_iter().enumerate() {
            let Some(at) = &at[n] else { panic!("{name}: {id:?} is not there") };
            let (l, r) = (at.iter().map(|r| r[0]).min().unwrap(), at.iter().map(|r| r[0] + r[2]).max().unwrap());
            let mid = at[0][1] + at[0][3] / 2;
            assert!(at.iter().all(|r| r[1] + r[3] / 2 == mid), "{name}: {id:?} on one line");
            // One under the other: never two on a line.
            if n > 0 {
                assert_eq!(mid - middle, 40, "{name}: {id:?} right under the one before");
            }
            middle = mid;
            assert!(l >= area[0] && r <= area[0] + area[2], "{name}: {id:?} in the page");
            if is_switch(id, &c) {
                assert_eq!((at.len(), at[0][2], at[0][3]), (1, SWITCH_W, SWITCH_H), "{name}: {id:?} is one small switch");
                assert_eq!(r, right, "{name}: {id:?} at the right end");
            }
            // Its name ends before its control begins, in its language. (The one chosen of a
            // few is no place to click: with what it takes.)
            picture("quick-measure", &mut names, |ui| {
                let (all, chosen) = settings::catalog::options(id, &c);
                let labels: Vec<&str> = all.iter().map(String::as_str).collect();
                let stepper = stepped[n].is_some();
                let begins = if stepper || is_switch(id, &c) { l } else { right - ui.segmented_w(&labels) };
                // (Its parts stand 3 inside it. The chosen one is no place to click: where that is
                // the last, by its first.)
                if stepper || !is_switch(id, &c) && chosen + 1 < labels.len() {
                    assert_eq!(r + 3, right, "{name}: {id:?} at the right end");
                } else if !is_switch(id, &c) {
                    assert_eq!(l - 3, begins, "{name}: {id:?} at the right end");
                }
                let ends = list_x + 16 + ui.c.text_width(settings::catalog::label(id), 14, 600);
                if ends + 17 > begins {
                    wrong.push(format!("{name}: {id:?}: its name ends at {ends}, its control begins at {begins}"));
                }
                if stepper {
                    let room = at[1][0] + at[1][2] - at[0][0] - 2 * (CHOICE_H - 6) - 10;
                    let most = (list_w - 32 - ui.c.text_width(settings::catalog::label(id), 14, 600) - 16).clamp(settings::QUICK_STEP_W, settings::QUICK_SIDE_W);
                    let (said, _) = settings::quick_words(ui, &labels, most);
                    assert!(said == labels || said.iter().all(|v| !v.contains(['(', '\u{ff08}'])), "{name}: {id:?}: some with brackets, some without: {said:?}");
                    assert_eq!(stepped[n].as_deref(), Some(said[chosen]), "{name}: {id:?}: what is drawn");
                    // (Whichever it has: every one of them has its room.)
                    for v in &said {
                        if ui.c.text_width(v, 13, 600) > room {
                            wrong.push(format!("{name}: {id:?}: {v:?} is wider than {room}"));
                        }
                    }
                    if area[2] == 1020 {
                        println!("{name}: {id:?} says {:?}", said[chosen]);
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
        // At the window's own size, with the left panel in and out: all of it at once in English.
        if a <= 1 {
            println!("{name}: cards {} high, {opens} rows as it opens, last seen after {scrolled}", top[0][3]);
            if tag == "en" {
                assert_eq!((top[0][3], opens, scrolled), (95, settings::QUICK.len(), 0), "{name}");
            }
        }
    }
    profiles::use_for_test(None, None);
    profiles::forget_undo();
}

/// The window's own size at every scaling of Windows, in one language: the
/// cards are as high with the left panel in, half way and out, and hold their
/// texts; and in English all twelve rows stand under them, none cut.
fn at_every_scaling(tag: &str) {
    let c = choices(Maker::NvidiaRtx);
    for percent in [100, 125, 150, 175, 200] {
        DPI.store(96 * percent / 100, Ordering::Relaxed);
        let high = [240, 120, 0].map(|side| {
            let name = format!("quick-{tag}-{percent}-{side}");
            let mut tables = Tables::default();
            kit::scroll_to(settings::ROWS, 0);
            let mut most = 0;
            let state = state(&c);
            let area = [side, TOP_H, 1260 - side, 628];
            picture(&name, &mut tables, |ui| {
                settings::draw(ui, area, &state);
                most = ui.scrolled(settings::ROWS).1;
                let card = ui.region(profile(Action::Pick(0))).unwrap().0;
                for words in ["launcher.preset.potato.for", "launcher.preset.low.for", "launcher.preset.medium.for", "launcher.preset.high.for", "launcher.preset.ultra.for"].map(t) {
                    // (60 down its card, and 5 left under it.)
                    let tall = ui.c.text_height(words, card[2] - 24, 12, 400);
                    assert!(60 + tall + 5 <= card[3], "{name}: {words:?} is {tall} high in {card:?}");
                }
            });
            let rows = settings::QUICK.into_iter().filter(|&id| regions_of(&tables, id).iter().any(|r| r[3] >= SWITCH_H)).count();
            let high = cards(&tables)[0][3];
            println!("{name}: cards {high} high, {rows} rows, {most} to scroll");
            if tag == "en" {
                assert_eq!((rows, most), (12, 0), "{name}: cards {high} high");
            }
            high
        });
        assert!(high.iter().all(|&h| h == high[0]), "{tag}, {percent} %: the cards are {high:?} high");
    }
    DPI.store(96, Ordering::Relaxed);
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

/// The parts of a choice and of a choice between arrows have round ends, half
/// their height: their corners' pixels show what is behind them, which a
/// button's corners would cover. And the keys' ring goes round them as they are.
fn shapes() {
    const AT: Rect = [100, 100, 330, CHOICE_H];
    const BEHIND: u32 = 0xff00_0000;
    let light = |ui: &Ui, x: i32, y: i32| {
        // SAFETY: the picture's own graphics and device, alive while it is drawn.
        let c = unsafe {
            GdipFlush(ui.c.graphics, FlushIntentionSync);
            GetPixel(ui.c.dc, x, y)
        };
        (c & 0xff) as i32 + (c >> 8 & 0xff) as i32 + (c >> 16 & 0xff) as i32
    };
    // The corner of `at` is as `ground` (what is round it), and its top's middle is lit.
    // (A corner of 8 covers most of that pixel; half the height's soft edge a tenth of it.)
    let round = |ui: &Ui, [x, y, w, h]: Rect, ground: &dyn Fn(i32, i32) -> i32, what: &str| {
        for (px, along) in [(x + 2, x + h / 2), (x + w - 3, x + w - 1 - h / 2)] {
            let full = light(ui, along, y + 2) - ground(along, y + 2);
            assert!(full > 20, "{what}: its top is not drawn at {along}: {full}");
            for py in [y + 2, y + h - 3] {
                let corner = light(ui, px, py) - ground(px, py);
                assert!(corner.abs() * 5 <= full, "{what}: the corner at {px}, {py}: {corner} of {full}");
            }
        }
    };
    let hit_of = |n: usize| Hit::Page(70 + n as u32);
    let options = ["", "", ""];
    // (The box alone, for what stands in it.)
    let mut bare = std::collections::HashMap::new();
    picture("quick-shapes", &mut Tables::default(), |ui| {
        ui.c.fill_rect_argb([0, 0, WIDTH, HEIGHT], BEHIND);
        ui.segmented(AT, &options, 9, true, hit_of);
        for x in AT[0]..AT[0] + AT[2] {
            for y in AT[1]..AT[1] + AT[3] {
                bare.insert((x, y), light(ui, x, y));
            }
        }
    });
    let in_box = |x: i32, y: i32| bare[&(x, y)];
    let behind = |_: i32, _: i32| 0;
    for (chosen, over) in [(0, 2), (1, 0), (2, 0), (1, 2)] {
        let mut tables = Tables::with_hot(hit_of(over));
        picture("quick-shapes", &mut tables, |ui| {
            ui.c.fill_rect_argb([0, 0, WIDTH, HEIGHT], BEHIND);
            ui.segmented(AT, &options, chosen, true, hit_of);
            round(ui, AT, &behind, "the choice's box");
            let places = ui.segments(AT, &options);
            round(ui, places[chosen], &in_box, "the one chosen");
            round(ui, places[over], &in_box, "the one under the mouse");
        });
    }
    let (back, fwd) = (hit_of(0), hit_of(1));
    picture("quick-shapes", &mut Tables::default(), |ui| {
        ui.c.fill_rect_argb([0, 0, WIDTH, HEIGHT], BEHIND);
        ui.stepper(AT, "", true, back, fwd);
        round(ui, AT, &behind, "the arrows' box");
        let side = CHOICE_H - 6;
        round(ui, [AT[0] + 3, AT[1] + 3, side, side], &in_box, "the left arrow");
        round(ui, [AT[0] + AT[2] - 3 - side, AT[1] + 3, side, side], &in_box, "the right arrow");
        assert_eq!((ui.region(back).unwrap().1, ui.region(fwd).unwrap().1), (side / 2, side / 2));

        let (switch, tool, button) = (hit_of(2), hit_of(3), hit_of(4));
        ui.switch([100, 200, SWITCH_W, SWITCH_H], false, true, switch);
        ui.button([200, 200, 90, profiles::TOOLS_H], &Button::secondary("").round(), tool);
        ui.button([300, 200, 90, profiles::TOOLS_H], &Button::secondary(""), button);
        assert_eq!([switch, tool, button].map(|hit| ui.region(hit).unwrap().1), [SWITCH_H / 2, profiles::TOOLS_H / 2, 8]);
        let before = light(ui, 102, 202);
        controls::focus(switch);
        controls::ring(ui);
        controls::clear();
        assert!((light(ui, 102, 202) - before).abs() <= 60, "no ring in the switch's corner");
        assert!(light(ui, 100 + SWITCH_W / 2, 200) > 400, "a ring over the switch");
    });
}

/// A window of the test's own with the launcher's text boxes, never shown.
struct Boxes(HWND);

impl Boxes {
    fn new() -> Boxes {
        // SAFETY: Windows' own classes, texts that end in 0 and outlive the calls.
        unsafe {
            let instance = GetModuleHandleW(null());
            let window = CreateWindowExW(0, wide("STATIC").as_ptr(), wide("").as_ptr(), WS_POPUP, 0, 0, 200, 100, null_mut(), null_mut(), instance, null());
            assert!(!window.is_null());
            for id in [EXE, EXTRA, TARGET] {
                assert!(!CreateWindowExW(0, wide("EDIT").as_ptr(), wide("").as_ptr(), WS_CHILD, 0, 0, 100, 20, window, id as usize as _, instance, null()).is_null());
            }
            Boxes(window)
        }
    }

    /// The launcher as it is with `c` on `tab`, on a card of `vram` GB, drawn in `area`.
    fn open(&self, c: &Choices, tab: Tab, vram: &'static str, area: Rect) {
        self.set(c, tab, vram);
        self.paint(area);
    }

    /// [`Boxes::open`] before its first paint.
    fn set(&self, c: &Choices, tab: Tab, vram: &'static str) {
        let state = timed_state(Page::Settings);
        let sample = state.sample.map(|s| Sample { vram, ..s });
        *STATE.lock().unwrap() = Some(State { choices: c.clone(), tab, sample, ..state });
        for (id, said) in [(EXE, &c.exe), (EXTRA, &c.extra), (TARGET, &c.target_fps)] {
            set_text(self.0, id, said);
        }
        controls::clear();
        kit::scroll_to(settings::ROWS, 0);
    }

    /// Returns how far the list is scrolled, and how far it can be.
    fn paint(&self, area: Rect) -> (i32, i32) {
        let mut at = (0, 0);
        picture("quick-press", &mut kit_tables(), |ui| {
            with(|s| settings::draw(ui, area, s));
            at = ui.scrolled(settings::ROWS);
        });
        at
    }

    /// A key as the window takes it, and the paint after it.
    fn key(&self, key: u16, area: Rect) -> (i32, i32) {
        if !settings::keys(self.0, key as WPARAM) {
            controls::key(self.0, usize::from(key));
        }
        self.paint(area)
    }

    /// Row `n` of the list in sight: its control's parts.
    fn row(&self, n: usize, area: Rect) -> Vec<Rect> {
        kit::scroll_to(settings::ROWS, n as i32 * settings::QUICK_H);
        self.paint(area);
        regions_of(&kit_tables(), settings::QUICK[n])
    }
}

impl Drop for Boxes {
    fn drop(&mut self) {
        *STATE.lock().unwrap() = None;
        // SAFETY: the test's own window, with its boxes.
        unsafe { DestroyWindow(self.0) };
    }
}

/// Which value each quick setting has.
fn all_of(c: &Choices) -> Vec<usize> {
    settings::QUICK.into_iter().map(|id| settings::catalog::options(id, c).1).collect()
}

fn now() -> Choices {
    with(|s| s.choices.clone()).unwrap()
}

fn shown_at(hit: Hit) -> Option<Rect> {
    kit_tables().regions().iter().find(|r| r.hit == hit).map(|r| r.at)
}

fn middle([x, y, w, h]: Rect) -> (i32, i32) {
    (x + w / 2, y + h / 2)
}

/// Every one of the twelve settings by the mouse, part by part of its control,
/// and by Enter on its last part: that setting changes, to the value pressed,
/// no other does, and it is kept.
fn presses(launcher: &Boxes, maker: Maker, area: Rect) {
    for (n, id) in settings::QUICK.into_iter().enumerate() {
        launcher.set(&choices(maker), Tab::Start, "16");
        let parts = launcher.row(n, area).len();
        assert!(parts > 0, "{maker:?}: {id:?} is there to press");
        for (part, enter) in (0..parts).map(|part| (part, false)).chain([(parts - 1, true)]) {
            // (From the start each time: what is pressed changes what there is to press.)
            launcher.set(&choices(maker), Tab::Start, "16");
            let (x, y) = middle(launcher.row(n, area)[part]);
            let was = all_of(&now());
            let count = settings::catalog::options(id, &now()).0.len();
            let hit = kit_tables().at(x, y).unwrap();
            let wanted = match hit {
                Hit::Own(Own::Toggle(_)) => 1 - was[n],
                Hit::Own(Own::Step(_, true)) => (was[n] + count - 1) % count,
                Hit::Own(Own::Step(_, false)) => (was[n] + 1) % count,
                Hit::Own(Own::Pick(_, to)) => usize::from(to),
                Hit::Own(Own::Hub(hub::Action::Profile(Action::Choose(_, to)))) => usize::from(to),
                other => panic!("{id:?}: {other:?}"),
            };
            assert_ne!(wanted, was[n], "{id:?}: a press changes something");
            if enter {
                controls::focus(hit);
                launcher.key(VK_RETURN, area);
            } else {
                clicked(launcher.0, hit, y, false);
            }
            let mut right = was.clone();
            right[n] = wanted;
            assert_eq!(all_of(&now()), right, "{maker:?}: {id:?}, part {part}, Enter {enter}: this one alone, to {wanted}");
            let home = crate::launcher::home().unwrap();
            let kept = Choices::read(&std::fs::read_to_string(home.join("launcher.txt")).unwrap(), &std::fs::read_to_string(home.join("overlay.txt")).unwrap());
            // (The card is looked for at every start, not kept.)
            let kept = Choices { maker, ..kept };
            assert_eq!(settings::catalog::options(id, &kept).1, wanted, "{id:?} is kept");
        }
    }
}

/// Left, Right and Enter (a controller's A) on a row of each kind of control.
fn enters(launcher: &Boxes, maker: Maker, area: Rect) {
    launcher.open(&choices(maker), Tab::Start, "16", area);
    let place = |id: Id| settings::QUICK.iter().position(|&q| q == id).unwrap();
    // From the presets down to the row of `id`.
    let go = |id: Id| {
        controls::focus(profile(Action::Pick(0)));
        for _ in 0..30 {
            launcher.key(VK_DOWN, area);
            let at = shown_at(controls::focused().unwrap()).unwrap();
            if regions_of(&kit_tables(), id).contains(&at) {
                return;
            }
        }
        panic!("{id:?} is not reached by Down");
    };
    let value = |id: Id| settings::catalog::options(id, &now()).1;

    // Two arrows: Enter on the right one goes on, on the left one back.
    let output = Id::Row(What::Output);
    let count = settings::catalog::options(output, &now()).0.len();
    let was = value(output);
    go(output);
    assert_eq!(controls::focused(), Some(Hit::Own(Own::Step(What::Output, false))));
    launcher.key(VK_RETURN, area);
    assert_eq!(value(output), (was + 1) % count);
    launcher.key(VK_LEFT, area);
    assert_eq!(controls::focused(), Some(Hit::Own(Own::Step(What::Output, true))));
    launcher.key(VK_RETURN, area);
    assert_eq!(value(output), was);
    launcher.key(VK_RIGHT, area);
    assert_eq!(controls::focused(), Some(Hit::Own(Own::Step(What::Output, false))));

    // A switch, twice: there and back.
    let vsync = place(Id::Key("CMAC_VSYNC"));
    go(Id::Key("CMAC_VSYNC"));
    let was = all_of(&now());
    launcher.key(VK_RETURN, area);
    let mut other = was.clone();
    other[vsync] = 1 - was[vsync];
    assert_eq!(all_of(&now()), other);
    launcher.key(VK_RETURN, area);
    assert_eq!(all_of(&now()), was, "the keys stayed on the switch");
    launcher.key(VK_LEFT, area);
    assert_eq!(controls::focused(), Some(Hit::Own(Own::SubTab(Tab::Start))), "out of the list");

    // Values side by side: the keys come in on the one it has.
    let textures = Id::Key("CMAC_TEXTURE_DETAIL");
    launcher.open(&choices(maker), Tab::Start, "16", area);
    let was = value(textures);
    let count = settings::catalog::options(textures, &now()).0.len();
    go(textures);
    let (step, to) = if was + 1 < count { (VK_RIGHT, was + 1) } else { (VK_LEFT, was - 1) };
    launcher.key(VK_RETURN, area);
    assert_eq!(value(textures), was, "it has that value already");
    launcher.key(step, area);
    assert_eq!(value(textures), was, "moving on changes nothing");
    launcher.key(VK_RETURN, area);
    assert_eq!(value(textures), to);
    launcher.key(if step == VK_RIGHT { VK_LEFT } else { VK_RIGHT }, area);
    launcher.key(VK_RETURN, area);
    assert_eq!(value(textures), was);
}

/// A setting that can not be changed now: Up and Down pass it by, and it takes no press.
fn passed_by(launcher: &Boxes, area: Rect) {
    let c = Choices { fsr: 0, ..choices(Maker::NvidiaRtx) };
    let at = settings::QUICK.iter().position(|&id| id == Id::Row(What::FramegenLevel)).unwrap();
    // (Where its control stands, while it can be changed.)
    launcher.open(&choices(Maker::NvidiaRtx), Tab::Start, "16", area);
    let places = launcher.row(at, area);
    assert!(!places.is_empty());
    launcher.open(&c, Tab::Start, "16", area);
    assert!(launcher.row(at, area).is_empty());
    for (x, y) in places.into_iter().map(middle) {
        assert_eq!(kit_tables().at(x, y), None);
    }
    for hit in [Hit::Own(Own::Pick(What::FramegenLevel, 1)), Hit::Own(Own::Step(What::FramegenLevel, false))] {
        clicked(launcher.0, hit, 0, false);
        assert_eq!(all_of(&now()), all_of(&c), "{hit:?}");
    }
    launcher.row(at - 1, area);
    controls::focus(Hit::Own(Own::Step(What::Fsr, false)));
    launcher.paint(area);
    launcher.key(VK_DOWN, area);
    let vsync = regions_of(&kit_tables(), Id::Key("CMAC_VSYNC"));
    assert!(vsync.contains(&shown_at(controls::focused().unwrap()).unwrap()), "{:?}", controls::focused());
    launcher.key(VK_UP, area);
    assert_eq!(controls::focused(), Some(Hit::Own(Own::Step(What::Fsr, false))));
}

/// The wheel anywhere on the page moves the list, over the presets and the
/// line under them too; and the memory's bar at its end is reached by the
/// wheel and by the keys, with its button and without one.
fn wheel_and_memory(launcher: &Boxes, area: Rect) {
    let mut c = choices(Maker::NvidiaRtx);
    c.ray_tracing = true;
    let output = Id::Row(What::Output);
    let four_k = settings::catalog::options(output, &c).0.iter().position(|v| v.starts_with("3840 \u{d7} 2160")).unwrap();
    settings::catalog::set(output, four_k, &mut c);
    let trim = profile(Action::Trim);
    for (vram, button) in [("8", true), ("4", false)] {
        launcher.open(&c, Tab::Start, vram, area);
        let end = launcher.paint(area).1;
        assert!(end > 0, "{area:?}, {vram} GB: the bar is under the list");
        let card = cards(&kit_tables())[2];
        let list = regions_of(&kit_tables(), Id::Row(What::Output))[0];
        for (x, y) in [middle(card), (card[0], card[1] + card[3] + 20), middle(list)] {
            kit::scroll_to(settings::ROWS, 0);
            launcher.paint(area);
            assert!(kit_tables().wheel(x, y, 30, 5_000));
            assert_eq!(launcher.paint(area).0, 30.min(end), "{area:?}: the wheel at {x}, {y}");
            for _ in 0..20 {
                kit_tables().wheel(x, y, 60, 5_000);
            }
            assert_eq!(launcher.paint(area).0, end, "{area:?}: to the end");
            assert_eq!(shown_at(trim).map(|r| r[3]), button.then_some(20), "{area:?}, {vram} GB: Trim, whole");
        }
        // Down the list, and on to the bar.
        kit::scroll_to(settings::ROWS, 0);
        launcher.paint(area);
        controls::focus(profile(Action::Pick(0)));
        let last = |hit: Hit| shown_at(hit).is_some_and(|at| regions_of(&kit_tables(), Id::Row(What::PerfOverlay)).contains(&at));
        for _ in 0..30 {
            launcher.key(VK_DOWN, area);
            if last(controls::focused().unwrap()) {
                break;
            }
        }
        let on = controls::focused().unwrap();
        assert!(last(on));
        assert_eq!(launcher.key(VK_DOWN, area).0, end, "{area:?}, {vram} GB: the bar is in sight");
        assert_eq!(controls::focused(), Some(if button { trim } else { on }));
        assert_eq!(shown_at(trim).map(|r| r[3]), button.then_some(20));
        if button {
            launcher.key(VK_UP, area);
            assert!(last(controls::focused().unwrap()), "{area:?}: back on the last row");
            // Pressed, the bar goes, and the keys are on the last row: up from there is the row
            // over it. (The press itself reads this PC's card: what it does is put here.)
            launcher.key(VK_DOWN, area);
            assert_eq!(controls::focused(), Some(trim));
            let trimmed = crate::launcher::memory::trim(&now(), 8 * 1024).unwrap();
            with(|s| s.choices = trimmed);
            // (Shorter now, the list is on its way back to its new end for one paint.)
            picture("quick-press", &mut kit_tables(), |ui| {
                with(|s| settings::draw(ui, area, s));
                ui.moment(5_000);
            });
            launcher.paint(area);
            assert_eq!(shown_at(trim), None);
            assert!(last(controls::focused().unwrap()), "{area:?}: on the last row once Trim is gone");
            launcher.key(VK_UP, area);
            let over = settings::QUICK[settings::QUICK.len() - 2];
            let at = shown_at(controls::focused().unwrap()).unwrap();
            assert!(regions_of(&kit_tables(), over).contains(&at), "{area:?}: {:?}", controls::focused());
        } else {
            assert!(!settings::keys(launcher.0, VK_DOWN as WPARAM), "{area:?}: on to what is under the page");
        }
    }
}

/// A button over the list that goes with its press: the keys go to another
/// there, else to the first row, and on from it.
fn tools_gone(launcher: &Boxes, area: Rect) {
    let mut c = choices(Maker::NvidiaRtx);
    profiles::preset(&mut c, profiles::MEDIUM);
    let mut changed = c.clone();
    let textures = Id::Key("CMAC_TEXTURE_DETAIL");
    settings::catalog::set(textures, (settings::catalog::options(textures, &c).1 + 1) % 3, &mut changed);
    let [undo, reset, create] = [Action::Undo, Action::Use(profiles::MEDIUM), Action::Create].map(profile);
    let open = |on: Hit| {
        profiles::use_for_test(Some(profiles::MEDIUM), None);
        launcher.open(&changed, Tab::Start, "16", area);
        controls::focus(on);
        launcher.paint(area);
        assert!(shown_at(on).is_some(), "{on:?}");
    };
    let on_first_row = |what: &str| {
        launcher.paint(area);
        let at = shown_at(controls::focused().unwrap());
        assert!(at.is_some_and(|at| regions_of(&kit_tables(), settings::QUICK[0]).contains(&at)), "{area:?}: {what}: {:?}", controls::focused());
        launcher.key(VK_DOWN, area);
        let at = shown_at(controls::focused().unwrap()).unwrap();
        assert!(regions_of(&kit_tables(), settings::QUICK[1]).contains(&at), "{area:?}: {what}, then down");
    };
    // Undo takes back what was changed: none of the three is left.
    profiles::keep_for_undo(&c);
    open(undo);
    launcher.key(VK_RETURN, area);
    assert!([undo, reset, create].into_iter().all(|hit| shown_at(hit).is_none()));
    on_first_row("Undo");
    // Enter held on from that press presses nothing where the keys went; pressed anew it does.
    launcher.key(VK_UP, area);
    let was = all_of(&now());
    let enter = |l: LPARAM| {
        // SAFETY: the window's own procedure, for a key on the test's window.
        unsafe { procedure(launcher.0, WM_KEYDOWN, usize::from(VK_RETURN), l) };
        launcher.paint(area);
    };
    enter(1 << 30 | 1);
    assert_eq!(all_of(&now()), was, "{area:?}: held");
    enter(1);
    assert_ne!(all_of(&now()), was, "{area:?}: pressed");
    // Reset leaves Undo.
    profiles::forget_undo();
    open(reset);
    launcher.key(VK_RETURN, area);
    assert!(shown_at(reset).is_none());
    assert_eq!(controls::focused(), Some(undo), "{area:?}: Reset");
    // No button left at all, by the rule alone: in the window New profile's box for the name takes
    // the keys' focus away before that (`ask::show`), and none is given back.
    profiles::forget_undo();
    open(create);
    profiles::use_for_test(None, Some((&changed, "One")));
    launcher.paint(area);
    assert!(shown_at(create).is_none());
    on_first_row("no button left");
    profiles::use_for_test(None, None);
    profiles::forget_undo();
}

/// On every other place of the Settings the keys go the window's own way
/// (`controls::next`), whatever was open before; so on My profiles from one
/// saved profile to the next.
fn elsewhere(launcher: &Boxes, area: Rect) {
    let c = choices(Maker::NvidiaRtx);
    profiles::use_for_test(Some(profiles::MEDIUM), None);
    profiles::add_for_test(&c, "One");
    profiles::add_for_test(&c, "Two");
    // (With every setting shown there is a tab more.)
    settings::advanced_as(true);
    launcher.open(&c, Tab::Start, "16", area);
    for tab in Tab::ALL.into_iter().filter(|&tab| tab != Tab::Start) {
        launcher.open(&c, tab, "16", area);
        let hits: Vec<Hit> = kit_tables().regions().iter().map(|r| r.hit).collect();
        assert!(hits.len() > 9, "{tab:?}");
        for hit in hits {
            for key in [VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT] {
                controls::focus(hit);
                assert!(!settings::keys(launcher.0, key as WPARAM), "{tab:?}: {hit:?}, key {key:#x}");
                assert_eq!(controls::focused(), Some(hit));
            }
        }
    }
    settings::advanced_as(false);
    launcher.open(&c, Tab::Profiles, "16", area);
    let use_of = |n: usize| profile(Action::Pick(profiles::CUSTOM + 1 + n));
    controls::focus(use_of(0));
    launcher.paint(area);
    launcher.key(VK_DOWN, area);
    assert_eq!(controls::focused(), Some(use_of(1)));
    launcher.key(VK_UP, area);
    assert_eq!(controls::focused(), Some(use_of(0)));
    profiles::use_for_test(None, None);
}

/// The name the folder of [`quick_setup_pressed`] begins with.
const HOME: &str = "mudskipper-quick-setup-test-";

#[test]
#[ignore = "keeps settings: run by the_quick_setup_works_by_mouse_and_keys, with a user folder of its own"]
fn quick_setup_pressed() {
    // (A press keeps the launcher's settings: never the player's own.)
    let home = crate::launcher::home().unwrap();
    let own = home.parent().and_then(|p| p.file_name()).is_some_and(|n| n.to_string_lossy().starts_with(HOME));
    assert!(own, "not in {}", home.display());
    gdiplus();
    settings::look_as("", false, None);
    let launcher = Boxes::new();
    // (Every press once at the window's own size, and once where the list scrolls.)
    for (maker, area) in [(Maker::NvidiaRtx, AREAS[4]), (Maker::Amd, AREAS[0])] {
        presses(&launcher, maker, area);
        enters(&launcher, maker, area);
    }
    for area in [AREAS[1], AREAS[4]] {
        passed_by(&launcher, area);
        wheel_and_memory(&launcher, area);
        tools_gone(&launcher, area);
    }
    elsewhere(&launcher, AREAS[0]);
}

#[test]
fn the_quick_setup_works_by_mouse_and_keys() {
    let home = tempfile::Builder::new().prefix(HOME).tempdir().unwrap();
    let run = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "launcher::window::tests::quick_setup::quick_setup_pressed", "--ignored", "--nocapture"])
        .env("LOCALAPPDATA", home.path())
        .env("MUD_PC_CHECKS", "0")
        .env_remove("MUD_SETTINGS_STORE")
        .env_remove("MUD_LAUNCHER_SHOTS")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&run.stdout).into_owned() + &String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success() && said.contains("1 passed"), "{said}");
}

#[test]
fn choices_and_arrows_have_round_ends() {
    gdiplus();
    shapes();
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
        at_every_scaling(tag);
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
