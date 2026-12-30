//! The theme's drop-down on the Settings page: where its list stands at every interface size and
//! in every language, and what the mouse, the keys and a controller (its buttons come as keys,
//! `controls::poll`) do in it. The first setup's is in `setup::tests`.
//!
//! The pictures go where `MUD_LAUNCHER_SHOTS` says: `cargo test -p mudskipper drop_down`.

use super::*;
use crate::launcher::window::drop_down as list;
use settings::{Id, Mine};
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP};

const THEME: Id = Id::Mine(Mine::Skin);
const BOX: Hit = Hit::Own(Own::Drop(THEME));

fn line(n: usize) -> Hit {
    Hit::Own(Own::DropRow(n as u16))
}

fn page() -> State {
    State { tab: Tab::Launcher, ..timed_state(Page::Settings) }
}

fn place_of(tables: &Tables, hit: Hit) -> Option<Rect> {
    tables.regions().iter().find(|r| r.hit == hit).map(|r| r.at)
}

/// The list open with theme `n` in use: only it answers the mouse, all of it inside the window
/// and clear of its box, theme `n` whole in sight. Returns how many lines are.
fn check(name: &str, n: usize, state: &State) -> usize {
    skin::set(n);
    settings::look_as("", false, None);
    let mut tables = Tables::default();
    picture(name, &mut tables, |ui| draw(ui, state));
    let anchor = place_of(&tables, BOX).unwrap_or_else(|| panic!("{name}: the theme's box"));
    list::open(THEME, &state.choices);
    assert!(list::rows().iter().all(|(_, said)| !said.starts_with("launcher.")), "{name}: a theme without a name: {:?}", list::rows());
    picture(name, &mut tables, |ui| draw(ui, state));
    list::give_back(null_mut());
    skin::set(0);
    let mut lines = 0;
    for r in tables.regions() {
        assert!(matches!(r.hit, Hit::Own(Own::DropRow(_) | Own::Thumb(list::VIEW))), "{name}: under the list, {:?} answers the mouse", r.hit);
        let [x, y, w, h] = r.at;
        assert!(x >= 0 && y >= TOP_H && w > 0 && h > 0 && x >= SIDE_W && x + w <= WIDTH && y + h <= HEIGHT, "{name}: {r:?} is not in the window beside the left panel");
        assert!(kit::meet(r.at, anchor).is_none(), "{name}: {r:?} lies on the box");
        lines += usize::from(matches!(r.hit, Hit::Own(Own::DropRow(_))));
    }
    assert_eq!(place_of(&tables, line(n)).map(|at| at[3]), Some(list::ROW_H), "{name}: the one in use is in sight");
    assert!(lines < skin::ALL.len() && place_of(&tables, Hit::Own(Own::Thumb(list::VIEW))).is_some(), "{name}: longer than its room, with a bar");
    lines
}

#[test]
fn the_themes_open_as_a_list_in_the_window() {
    gdiplus();
    for (n, skin) in skin::ALL.iter().enumerate() {
        let lines = check(&format!("drop-{}", skin.id), n, &page());
        assert!(lines >= 10, "{}: {lines} lines", skin.id);
    }
}

/// A swatch is in its theme's own colours whatever theme is in use, Dusk's too.
#[test]
fn a_swatch_keeps_its_themes_colours() {
    for (n, skin) in skin::ALL.iter().enumerate() {
        assert_eq!(skin::swatch(n), [skin.colours[5], skin.colours[1], skin.colours[3]], "{}", skin.id);
    }
    gdiplus();
    let bar_of = |worn: usize, n: usize| {
        let mut pixels = [0; 3];
        picture("drop-swatch", &mut Tables::default(), |ui| {
            skin::set(worn);
            let names = vec![String::new(); skin::ALL.len()];
            list::control(ui, [100, 100, 220, kit::CHOICE_H], THEME, &names, n, true);
            // SAFETY: pixels of the picture being drawn.
            pixels = [(113, 116), (120, 116), (146, 116)].map(|(x, y)| unsafe {
                GdiFlush();
                GetPixel(ui.c.dc, x, y)
            });
            skin::set(0);
        });
        pixels
    };
    for n in 0..skin::ALL.len() {
        let own = bar_of(0, n);
        assert_eq!(own[0], colour(skin::swatch(n)[0]), "{}: its ground", skin::ALL[n].id);
        for worn in [1, 7, 15] {
            assert_eq!(bar_of(worn, n), own, "{} while {} is worn", skin::ALL[n].id, skin::ALL[worn].id);
        }
    }
}

/// The launcher in a window of the test's own, never shown.
struct Stage(HWND);

impl Stage {
    fn new() -> Stage {
        // SAFETY: Windows' own class, texts that end in 0 and outlive the call.
        let window = unsafe { CreateWindowExW(0, wide("STATIC").as_ptr(), wide("").as_ptr(), WS_POPUP, 0, 0, 200, 100, null_mut(), null_mut(), GetModuleHandleW(null()), null()) };
        assert!(!window.is_null());
        *STATE.lock().unwrap() = Some(page());
        kit_tables().instant = true;
        let stage = Stage(window);
        stage.paint();
        stage
    }

    /// As `window::paint` goes, until nothing moves any more.
    fn paint(&self) {
        for _ in 0..9 {
            list::follow(self.0);
            // SAFETY: a picture of ours standing for the window, released here.
            unsafe {
                let screen = GetDC(null_mut());
                let dc = CreateCompatibleDC(screen);
                let bitmap = CreateCompatibleBitmap(screen, 64, 64);
                let old = SelectObject(dc, bitmap);
                render(dc, px(WIDTH), px(HEIGHT), &mut kit_tables(), 5_000, |ui| {
                    with(|s| draw_over(ui, s));
                });
                SelectObject(dc, old);
                DeleteObject(bitmap);
                DeleteDC(dc);
                ReleaseDC(null_mut(), screen);
            }
            if kit_tables().motion() == kit::Motion::Still {
                return;
            }
        }
        panic!("something moves on and on");
    }

    fn send(&self, message: u32, w: usize, l: LPARAM) {
        // SAFETY: the window's own procedure, for a message to the test's window.
        unsafe { procedure(self.0, message, w, l) };
        self.paint();
    }

    fn key(&self, key: u16) {
        self.send(WM_KEYDOWN, usize::from(key), 1);
    }

    fn mouse(&self, message: u32, (x, y): (i32, i32)) {
        self.send(message, 0, ((px(y) + 1) << 16 | (px(x) + 1)) as LPARAM);
    }

    fn at(&self, hit: Hit) -> Option<(i32, i32)> {
        place_of(&kit_tables(), hit).map(|[x, y, w, h]| (x + w / 2, y + h / 2))
    }

    /// The list opened by a click on its box, with theme `n` in use.
    fn open(&self, n: usize) {
        skin::set(n);
        self.paint();
        let at = self.at(BOX).unwrap();
        self.mouse(WM_MOUSEMOVE, at);
        self.mouse(WM_LBUTTONDOWN, at);
        assert!(list::is_open());
        assert_eq!((list::tried(), skin::current()), (Some(n), n), "nothing tried on by opening it");
    }

    /// The list is put away, `n` in use, and nothing else happened.
    fn closed(&self, n: usize, what: &str) {
        assert!(!list::is_open(), "{what}");
        assert_eq!(skin::current(), n, "{what}");
        assert_eq!(with(|s| (s.page, s.tab)), Some((Page::Settings, Tab::Launcher)),"{what}: the page behind it");
        assert!(self.at(BOX).is_some(), "{what}: the page answers again");
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        *STATE.lock().unwrap() = None;
        // SAFETY: the test's own window.
        unsafe { DestroyWindow(self.0) };
    }
}

fn by_mouse(stage: &Stage) {
    stage.open(3);
    // The line under the mouse is tried on; a press keeps it.
    let two = stage.at(line(2)).unwrap();
    stage.mouse(WM_MOUSEMOVE, two);
    assert_eq!((list::tried(), skin::current()), (Some(2), 2));
    stage.mouse(WM_MOUSEMOVE, stage.at(line(5)).unwrap());
    assert_eq!(skin::current(), 5);
    stage.mouse(WM_LBUTTONDOWN, stage.at(line(5)).unwrap());
    stage.closed(5, "a line pressed");
    // A press anywhere else gives back what was in use, and does not go through: on another
    // page's tab, a place of the Settings, the Console, Discord, the box itself and the empty bottom.
    let nav = [Hit::Own(Own::Nav(Page::Mods)), Hit::Own(Own::SubTab(Tab::Display)), Hit::Own(Own::Nav(Page::Console)), Hit::Own(Own::Discord), BOX];
    for at in nav.map(|hit| stage.at(hit).unwrap_or_else(|| panic!("{hit:?}"))).into_iter().chain([(600, HEIGHT - 4)]) {
        for message in [WM_LBUTTONDOWN, WM_RBUTTONDOWN] {
            stage.open(5);
            stage.mouse(WM_MOUSEMOVE, stage.at(line(7)).unwrap());
            assert_eq!(skin::current(), 7);
            stage.mouse(message, at);
            stage.closed(5, &format!("a press at {at:?}"));
        }
    }
    // A press on the list's edge does nothing.
    stage.open(5);
    let [x, y, ..] = place_of(&kit_tables(), line(0)).unwrap();
    stage.mouse(WM_LBUTTONDOWN, (x - 3, y));
    assert!(list::is_open());
    // The wheel moves it, down to the last line and up to the first.
    for (turn, last) in [(-120i16, skin::ALL.len() - 1), (120, 0)] {
        for _ in 0..12 {
            stage.send(WM_MOUSEWHEEL, usize::from(turn as u16) << 16, 0);
        }
        assert_eq!(place_of(&kit_tables(), line(last)).map(|at| at[3]), Some(list::ROW_H), "line {last} by the wheel");
    }
    // The bar in hand moves it too, and lets go.
    let bar = Hit::Own(Own::Thumb(list::VIEW));
    let at = stage.at(bar).unwrap();
    stage.mouse(WM_LBUTTONDOWN, at);
    stage.mouse(WM_MOUSEMOVE, (at.0, at.1 + 400));
    stage.mouse(WM_LBUTTONUP, (at.0, at.1 + 400));
    assert!(list::is_open() && stage.at(line(skin::ALL.len() - 1)).is_some(), "the last line by the bar");
    // The mouse's back button.
    stage.send(WM_XBUTTONUP, usize::from(XBUTTON1) << 16, 0);
    stage.closed(5, "a step back");
}

fn by_keys(stage: &Stage) {
    let last = skin::ALL.len() - 1;
    let [up, down, enter, escape, home, end, page_up, page_down] = [0x26, 0x28, 13, 27, 0x24, 0x23, 0x21, 0x22];
    let whole = |n: usize| place_of(&kit_tables(), line(n)).map(|at| at[3]) == Some(list::ROW_H);
    skin::set(0);
    stage.paint();
    controls::focus(BOX);
    stage.key(enter);
    assert!(list::is_open());
    assert_eq!(controls::focused(), Some(line(0)), "the keys are in the list");
    // Enter held on from the press that opened it chooses nothing.
    stage.send(WM_KEYDOWN, usize::from(enter), 1 << 30 | 1);
    assert!(list::is_open());
    // Every line down and up, each in sight and tried on; the ends stop it.
    for n in (1..=last).chain([last]) {
        stage.key(down);
        assert_eq!((list::tried(), skin::current(), controls::focused(), whole(n)), (Some(n), n, Some(line(n)), true), "down to {n}");
    }
    for n in (0..last).rev().chain([0]) {
        stage.key(up);
        assert_eq!((list::tried(), skin::current(), whole(n)), (Some(n), n, true), "up to {n}");
    }
    for (key, to) in [(end, Some(last)), (home, Some(0)), (page_down, None), (page_up, Some(0))] {
        stage.key(key);
        assert!(to.is_none_or(|to| skin::current() == to) && whole(skin::current()), "{key:#x}: {}", skin::current());
        assert_eq!(skin::current() == 0, to == Some(0), "{key:#x}");
    }
    // The mouse resting on a line takes nothing from the keys; one that moves does.
    let four = stage.at(line(4)).unwrap();
    stage.mouse(WM_MOUSEMOVE, four);
    assert_eq!(skin::current(), 4);
    stage.key(down);
    stage.mouse(WM_MOUSEMOVE, four);
    assert_eq!(skin::current(), 5, "Windows says where the mouse is again: it has not moved");
    stage.mouse(WM_MOUSEMOVE, (four.0 + 9, four.1));
    assert_eq!(skin::current(), 4);
    // A letter goes to the next theme that begins with it. No key works behind the list.
    stage.send(WM_CHAR, usize::from(b't'), 1);
    assert!(t(skin::ALL[skin::current()].name).to_lowercase().starts_with('t'));
    let was = skin::current();
    for key in [0x51, 0x45, 9, 0x25, 0x27, 0xbf, 0x46, 0x74] {
        stage.key(key);
        assert!(list::is_open() && skin::current() == was, "{key:#x}");
    }
    // Escape, and a controller's B: what was in use, the keys back on the box.
    stage.key(escape);
    stage.closed(0, "Escape");
    assert_eq!(controls::focused(), Some(BOX));
    // The space opens it, and its own character chooses nothing; the next one does.
    let space = |stage: &Stage| {
        stage.key(32);
        stage.send(WM_CHAR, 32, 1);
    };
    space(stage);
    assert!(list::is_open());
    stage.key(down);
    space(stage);
    stage.closed(1, "the space");
    // Enter keeps the line that is lit, also where the wheel has moved it out of sight.
    stage.key(enter);
    stage.key(end);
    stage.key(enter);
    stage.closed(last, "Enter");
    assert_eq!(controls::focused(), Some(BOX));
    // Another page opened from elsewhere leaves it as Escape does.
    stage.key(enter);
    stage.key(home);
    assert_eq!(skin::current(), 0);
    switch_page(stage.0, Page::Info);
    assert!(!list::is_open() && skin::current() == last);
    // Enter with nothing chosen by the keys, and a press on how things stand,
    // open the Play page and start nothing (2026-12-30: PLAY is there alone).
    stage.paint();
    assert_eq!(controls::focused(), None);
    stage.key(enter);
    assert_eq!(with(|s| s.page), Some(Page::Home), "Enter");
    assert!(!BUSY.load(Ordering::Acquire));
    switch_page(stage.0, Page::Settings);
    if let Some(at) = stage.at(Hit::Own(Own::ToPlay)) {
        stage.mouse(WM_LBUTTONDOWN, at);
        assert_eq!(with(|s| s.page), Some(Page::Home), "how things stand");
        switch_page(stage.0, Page::Settings);
    }
}

/// The grounds of the last six themes tried on are kept while the list is open, each made once, and
/// only that of the one in use once it is closed.
fn grounds(stage: &Stage) {
    let shown = || {
        stage.paint();
        FRAMES.with_borrow(|f| f.as_ref().unwrap().grounds.iter().map(|(of, layer)| (*of, layer.dc as usize)).collect::<Vec<_>>())
    };
    stage.open(0);
    for n in 0..skin::ALL.len() {
        list::light(stage.0, n);
        let kept = shown();
        assert!(kept.len() <= 6 && kept.last().unwrap().0 == skin::look());
    }
    let kept = shown();
    assert_eq!(kept.len(), 6);
    list::light(stage.0, skin::ALL.len() - 4);
    assert_eq!(shown(), kept, "each made once");
    stage.key(27);
    let left = shown();
    assert!(left.len() == 1 && left[0].0 == skin::look(), "the one in use alone");
}

/// The name the folder of [`theme_list_pressed`] begins with.
const HOME: &str = "mudskipper-drop-down-test-";

#[test]
#[ignore = "keeps settings: run by the_theme_list_works_by_mouse_and_keys, with a user folder of its own"]
fn theme_list_pressed() {
    // (A press keeps the launcher's settings: never the player's own.)
    let home = crate::launcher::home().unwrap();
    let own = home.parent().and_then(|p| p.file_name()).is_some_and(|n| n.to_string_lossy().starts_with(HOME));
    assert!(own, "not in {}", home.display());
    gdiplus();
    settings::look_as("", false, None);
    let stage = Stage::new();
    by_mouse(&stage);
    by_keys(&stage);
    grounds(&stage);
}

#[test]
fn the_theme_list_works_by_mouse_and_keys() {
    let home = tempfile::Builder::new().prefix(HOME).tempdir().unwrap();
    let run = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "launcher::window::tests::drop_down::theme_list_pressed", "--ignored", "--nocapture"])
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
#[ignore = "changes the display language of the whole test process: run by the_theme_list_fits_in_every_language_and_size"]
fn theme_list_everywhere() {
    gdiplus();
    let tags: Vec<&str> = mudskipper_core::i18n::languages().map(|(tag, _)| tag).collect();
    assert_eq!(tags.len(), 9);
    for tag in tags {
        mudskipper_core::i18n::set_language(tag);
        for percent in crate::launcher::comfort::SIZES.map(|p| if p == 0 { 200 } else { p }) {
            DPI.store(96 * percent / 100, Ordering::Relaxed);
            for n in [0, 9, skin::ALL.len() - 1] {
                check(&format!("{tag}, {percent} %, theme {n}"), n, &page());
            }
        }
    }
    DPI.store(96, Ordering::Relaxed);
    mudskipper_core::i18n::set_language("en");
}

#[test]
fn the_theme_list_fits_in_every_language_and_size() {
    let run = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "launcher::window::tests::drop_down::theme_list_everywhere", "--ignored", "--nocapture"])
        .env_remove("MUD_LAUNCHER_SHOTS")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&run.stdout).into_owned() + &String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success() && said.contains("1 passed"), "{said}");
}

/// The time of a paint that tries a theme on for the first time, and again, at 100 % and at the
/// size of a 4K screen. Run by hand: `cargo test -p mudskipper theme_times -- --ignored --nocapture`.
#[test]
#[ignore = "measures paint times; run by hand with --nocapture"]
fn theme_times() {
    gdiplus();
    settings::look_as("", false, None);
    let state = page();
    for percent in [100, 200] {
        DPI.store(96 * percent / 100, Ordering::Relaxed);
        list::open(THEME, &state.choices);
        let mut tables = Tables::default();
        for round in ["first", "again"] {
            let mut times = Vec::new();
            for n in 0..skin::ALL.len() {
                skin::set(n);
                // SAFETY: as `paint_times`.
                unsafe {
                    let screen = GetDC(null_mut());
                    let dc = CreateCompatibleDC(screen);
                    let bitmap = CreateCompatibleBitmap(screen, px(WIDTH), px(HEIGHT));
                    let old = SelectObject(dc, bitmap);
                    let began = std::time::Instant::now();
                    render(dc, px(WIDTH), px(HEIGHT), &mut tables, 5_000, |ui| draw_over(ui, &state));
                    GdiFlush();
                    times.push(began.elapsed().as_secs_f64() * 1000.0);
                    SelectObject(dc, old);
                    DeleteObject(bitmap);
                    DeleteDC(dc);
                    ReleaseDC(null_mut(), screen);
                }
            }
            let (mean, median, slowest) = spread(&mut times);
            eprintln!("{percent} %, tried on {round}: mean {mean:.1} ms, median {median:.1} ms, slowest {slowest:.1} ms");
        }
        list::give_back(null_mut());
        skin::set(0);
    }
    DPI.store(96, Ordering::Relaxed);
}
