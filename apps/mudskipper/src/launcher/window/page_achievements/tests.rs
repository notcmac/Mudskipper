//! The page's pictures are among the window's own (`window.rs`, `MUD_LAUNCHER_SHOTS`).

use std::cell::RefCell;
use std::ptr::null_mut;

use mudskipper_menu::achievements::sample;
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject, SetBkMode, TRANSPARENT,
};
use windows_sys::Win32::Graphics::GdiPlus::{GdipCreateFromHDC, GdipDeleteGraphics, GdipSetSmoothingMode, GdiplusStartup, GdiplusStartupInput, SmoothingModeAntiAlias};

use super::*;
use super::super::canvas::Canvas;
use kit::{Tables, meet};

thread_local! {
    /// What did not fit its place in this thread's paints.
    static CUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn fits(text: &str, needs: i32, room: i32) {
    if needs > room {
        CUT.with_borrow_mut(|cut| cut.push(format!("{text:?} needs {needs} of {room}")));
    }
}

fn plain() -> Stand {
    Stand { filter: Filter::All, order: Order::Game, open: None, picked: None, revealed: BTreeSet::new(), seen_h: 400, cols: 2 }
}

/// The page painted off screen with everything at rest: its regions, and what did not fit.
fn painted(v: &View, area: Rect) -> (Tables, Vec<String>) {
    drawn(area, |ui| {
        paint(ui, area, v);
    })
}

/// What `draw` draws into `area`, off screen. (The Marketplace's tests use it too, 2026-12-28.)
pub(in super::super) fn drawn(area: Rect, draw: impl FnOnce(&mut Ui)) -> (Tables, Vec<String>) {
    static GDIPLUS: std::sync::Once = std::sync::Once::new();
    GDIPLUS.call_once(|| {
        let mut token = 0;
        let startup = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        // SAFETY: GDI+ for this test process.
        assert_eq!(unsafe { GdiplusStartup(&mut token, &startup, null_mut()) }, GDIPLUS_OK);
    });
    CUT.with_borrow_mut(Vec::clear);
    let mut tables = Tables::default();
    // SAFETY: a picture of ours in memory, drawn through the page's own `paint`, and everything
    // made here released.
    unsafe {
        let screen = GetDC(null_mut());
        let dc = CreateCompatibleDC(screen);
        let (w, h) = (area[0] + area[2], area[1] + area[3]);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..Default::default() },
            ..Default::default()
        };
        let mut bits = null_mut();
        let dib = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let old = SelectObject(dc, dib);
        SetBkMode(dc, TRANSPARENT as i32);
        let mut graphics = null_mut();
        assert_eq!(GdipCreateFromHDC(dc, &mut graphics), GDIPLUS_OK);
        GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
        {
            let canvas = Canvas::new(graphics, dc);
            tables.instant = true;
            let mut ui = Ui::new(&canvas, &mut tables, 5_000);
            ui.bound(area);
            draw(&mut ui);
            ui.unbound();
            ui.finish();
        }
        GdipDeleteGraphics(graphics);
        SelectObject(dc, old);
        DeleteObject(dib);
        DeleteDC(dc);
        ReleaseDC(null_mut(), screen);
    }
    (tables, CUT.with_borrow_mut(std::mem::take))
}

/// Every state the page has.
fn states() -> Vec<(String, View)> {
    let store = Arc::new(sample());
    let view = |stand: Stand| View { store: Arc::clone(&store), stand, sub: t("launcher.achievements.recorded") };
    let mut all = Vec::new();
    for filter in Filter::EACH {
        for order in Order::EACH {
            all.push((format!("{filter:?} {order:?}"), view(Stand { filter, order, ..plain() })));
        }
    }
    // Each one opened, a secret one covered and shown.
    for row in shared::list(&store, Filter::All, Order::Game) {
        for revealed in [BTreeSet::new(), BTreeSet::from([row.id])] {
            all.push((format!("opened {} {}", row.id, revealed.len()), view(Stand { open: Some(row.id), revealed, ..plain() })));
        }
    }
    let nothing = View { store: Arc::default(), stand: Stand { filter: Filter::Unlocked, ..plain() }, sub: t("launcher.achievements.nothing") };
    all.push(("nothing".into(), nothing));
    // The most the words can hold: all complete.
    let mut full = sample();
    for e in &TABLE {
        full.seen.insert(e.id, shared::Seen { percent: 100, how: How::Unlocked(1_797_000_000) });
    }
    for open in [None, Some(CROWN)] {
        all.push((format!("all complete {open:?}"), View { store: Arc::new(full.clone()), stand: Stand { open, ..plain() }, sub: t("launcher.achievements.recorded") }));
    }
    all
}

/// Every state, painted: nothing to click outside the page or over another, the way back always
/// there, and no line cut.
fn check_all(tag: &str) {
    let area = super::super::PAGE;
    for (name, v) in states() {
        let (tables, cut) = painted(&v, area);
        assert!(cut.is_empty(), "{tag} {name}: {cut:?}");
        let regions = tables.regions();
        for (n, r) in regions.iter().enumerate() {
            assert_eq!(meet(r.at, area), Some(r.at), "{tag} {name}: {r:?} lies outside the page");
            for other in &regions[n + 1..] {
                assert_eq!(meet(r.at, other.at), None, "{tag} {name}: {r:?} and {other:?}");
            }
        }
        let has = |id: u32| regions.iter().any(|r| r.hit == Hit::Page(id));
        let tiles = regions.iter().filter(|r| matches!(r.hit, Hit::Page(id) if id >= TILE)).count();
        if v.stand.open.is_some() {
            assert!(has(BACK) && has(PREV) && has(NEXT) && tiles == 0, "{tag} {name}");
        } else {
            assert!(has(ORDER) && !has(BACK), "{tag} {name}");
            assert!(tiles >= v.rows().len().min(6), "{tag} {name}: {tiles} tiles in sight");
        }
    }
}

#[test]
fn every_state_is_painted_whole() {
    check_all("en");
}

/// The top bar's tabs have room for their whole names, this page's among them, with a number at
/// one of them (`shell::top_bar`'s own sum).
fn tabs_fit(tag: &str) {
    drawn(super::super::PAGE, |ui| {
        // (Some tabs are their picture alone where they do not all fit, 2026-12-22.)
        let room = super::super::WIDTH - 3 * 46 - 12 - super::super::SIDE_W - 16;
        let whole = |p: super::super::Page| 38 + ui.c.text_width(t(p.name()), 14, 600) + 14 + 8;
        let small = super::super::shell::small_tabs(whole, room - 30);
        let width = |p: super::super::Page| if small.contains(&p) { super::super::shell::SMALL_TAB_W } else { whole(p) };
        let names: i32 = super::super::Page::TABS.into_iter().map(width).sum();
        eprintln!("{tag}: the tabs take {} of {room}", names + 30);
        assert!(names + 30 <= room, "{tag}: the tabs take {} of {room}: their names are cut", names + 30);
    });
}

#[test]
fn the_tabs_have_room_for_this_one() {
    tabs_fit("en");
}

/// The same in every language. Not run with the others: the display language is one for the whole
/// test process, and other tests read English. Run it alone:
/// `cargo test -p mudskipper achievements_in_every_language -- --ignored`.
#[test]
#[ignore = "changes the display language of the whole test process: run it alone"]
fn achievements_in_every_language() {
    use mudskipper_core::i18n;
    let tags: Vec<&str> = i18n::languages().map(|(tag, _)| tag).collect();
    for tag in tags {
        i18n::set_language(tag);
        tabs_fit(tag);
        check_all(tag);
    }
    i18n::set_language("en");
}

#[test]
fn one_is_opened_stepped_through_and_left() {
    let store = sample();
    let mut s = Stand { filter: Filter::Started, ..plain() };
    let ids: Vec<u32> = s.rows(&store).iter().map(|r| r.id).collect();
    assert!(ids.len() > 3);
    assert!(!s.step(1, &store) && s.leave(&store).is_none(), "nothing is open");
    assert!(s.open_at(1, &store) && s.step(1, &store));
    assert_eq!((s.open, s.picked), (Some(ids[2]), Some(ids[2])));
    // Round at both ends.
    assert!(s.step(-1, &store) && s.step(-1, &store) && s.step(-1, &store));
    assert_eq!(s.open, ids.last().copied());
    assert!(s.step(1, &store));
    assert_eq!(s.open, Some(ids[0]));
    assert_eq!((s.leave(&store), s.open), (Some(0), None), "its place in the list");
    assert!(!s.open_at(ids.len(), &store), "past the end");
    // A secret's words are asked for, and covered again.
    s = Stand { open: Some(5), ..plain() };
    let row = shared::row(&store, 5);
    let covered = words_of(&row, false);
    s.reveal();
    assert!(s.revealed.contains(&5) && words_of(&row, true) != covered);
    s.reveal();
    assert!(s.revealed.is_empty());
    // Enter shows them where the button for it is: at a secret one, opened, not yet complete.
    assert!(s.has_reveal(&store) && !plain().has_reveal(&store));
    for row in plain().rows(&store) {
        assert_eq!(Stand { open: Some(row.id), ..plain() }.has_reveal(&store), row.covered(), "{}", row.id);
    }
}

#[test]
fn enter_with_the_focus_nowhere_shows_a_secrets_words() {
    let store = super::super::achievements::store();
    let rows = plain().rows(&store);
    let secret = rows.iter().find(|r| r.covered()).map(|r| r.id);
    let open = rows.iter().find(|r| !r.covered()).map(|r| r.id);
    super::super::controls::clear();
    let shown = |id: u32| stand().revealed.contains(&id);
    if let Some(id) = secret {
        stand().open = Some(id);
        for enter in [13, 32] {
            assert!(key(enter) && shown(id));
            assert!(key(enter) && !shown(id), "covered again");
        }
        // With the focus on a button, that one is pressed.
        super::super::controls::focus(Hit::Page(BACK));
        assert!(!key(13) && !shown(id));
        super::super::controls::clear();
    }
    stand().open = open;
    assert!(!key(13), "nothing is covered there");
    stand().open = None;
    assert!(!key(13));
}

#[test]
fn the_arrows_go_over_the_tiles_and_stay_in_the_list() {
    let (left, up, right, down) = (0x25, 0x26, 0x27, 0x28);
    // Two beside each other, seven in all: the last line has one.
    assert_eq!([left, up, right, down].map(|k| moved(0, k, 7, 2)), [None, None, Some(1), Some(2)]);
    assert_eq!([left, up, right, down].map(|k| moved(3, k, 7, 2)), [Some(2), Some(1), None, Some(5)]);
    assert_eq!([left, up, right, down].map(|k| moved(6, k, 7, 2)), [None, Some(4), None, Some(6)]);
    assert_eq!(moved(5, down, 7, 2), Some(6), "down to the shorter line's last");
    assert_eq!(moved(0, down, 1, 2), Some(0));
    // Three, in a wide window.
    let inner = |w: i32| w - 2 * kit::PAGE_PAD;
    assert_eq!([super::super::WIDTH, 1587, 1777].map(|w| columns(inner(w))), [2, 3, 3]);
    assert_eq!([left, up, right, down].map(|k| moved(4, k, 7, 3)), [Some(3), Some(1), Some(5), Some(6)]);
    assert_eq!([left, up, right, down].map(|k| moved(2, k, 7, 3)), [Some(1), None, None, Some(5)]);
}

/// The names have words, and one the table does not have says so.
#[test]
fn each_has_its_words() {
    for e in &TABLE {
        let (name, about) = words_of(&shared::row(&Store::default(), e.id), true);
        assert!(!name.contains("achievement") && !about.contains("achievement."), "{}: {name}", e.id);
        assert_ne!(name, tf("achievements.unknown", &[&e.id]));
    }
    assert_eq!(words_of(&shared::row(&Store::default(), 777), false).0, "Achievement 777");
}
