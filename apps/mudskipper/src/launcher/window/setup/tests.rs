//! The first setup's tests and pictures: every step drawn off screen as the
//! window draws it, from samples of this thread's own (never this PC's, and
//! never the samples other tests share), in all nine languages. With
//! `MUD_LAUNCHER_SHOTS` naming a folder the English and German ones are
//! written there, in `setup`.

use std::cell::{Cell, RefCell};
use std::ptr::null_mut;

use super::super::super::addons::{Job as PartJob, Place, Row as Part, Status, Uses, View};
use super::super::super::{CacheCounts, pcchecks, runtimes};
use super::super::kit::Tables;
use super::*;

thread_local! {
    pub(super) static LOOKED: RefCell<Looked> = RefCell::new(Looked::default());
    static LANGUAGE: Cell<&'static str> = const { Cell::new("en") };
    /// The texts that did not fit their place in this thread's draws.
    static TIGHT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static REPORT: Cell<u32> = const { Cell::new(0) };
    static PARTS: RefCell<View> = RefCell::new(View::default());
    static CARD: RefCell<(String, Option<u64>)> = RefCell::new(("NVIDIA GeForce RTX 4070".to_owned(), Some(12 << 30)));
}

/// The text of `key` in this thread's language.
pub(super) fn text(key: &'static str) -> &'static str {
    i18n::messages(LANGUAGE.get()).and_then(|all| all.binary_search_by(|(k, _)| (*k).cmp(key)).ok().map(|n| all[n].1)).unwrap_or(key)
}

pub(super) fn language() -> &'static str {
    LANGUAGE.get()
}

/// Notes a text that does not fit in its `room`.
pub(super) fn fits(ui: &Ui, text: &str, room: i32, size: i32, weight: i32) {
    let width = ui.c.text_width(text, size, weight);
    if width > room {
        tight(format!("{text:?} is {width} wide in {room}"));
    }
}

pub(super) fn tight(what: String) {
    TIGHT.with_borrow_mut(|all| all.push(what));
}

pub(super) fn report(maker: Maker) -> pcchecks::Report {
    pcchecks::sample(maker, REPORT.get())
}

pub(super) fn parts() -> View {
    PARTS.with_borrow(Clone::clone)
}

pub(super) fn card() -> (String, Option<u64>) {
    CARD.with_borrow(Clone::clone)
}

pub(super) fn pc() -> [Option<String>; 4] {
    let (name, bytes) = card();
    [
        Some(format!("{name}  \u{b7}  {} GB", bytes.unwrap_or_default() >> 30)),
        Some("AMD Ryzen 7 7800X3D".to_owned()),
        Some("32 GB".to_owned()),
        Some(tf("launcher.found.screen_hz", &[&2560, &1440, &165])),
    ]
}

/// The components a card of `maker` plays with, the first `there` of the
/// recommended ones in place.
fn view(maker: Maker, there: usize) -> View {
    let (recommended, optional) = addons::plan(maker);
    let row = |p: &&'static addons::Package, there: bool| Part {
        id: p.id,
        title: p.title,
        detail: p.detail,
        status: if there { Status::Verified } else { Status::Missing },
        place: Place::Folder("D:\\Mudskipper\\addons".into()),
        missing: Vec::new(),
        mismatched: Vec::new(),
        uses: Uses::Engine,
        job: None,
    };
    View {
        known: true,
        looking: false,
        recommended: recommended.iter().enumerate().map(|(n, p)| row(p, n < there)).collect(),
        optional: optional.iter().map(|p| row(p, false)).collect(),
        folder: "D:\\Mudskipper\\addons".into(),
    }
}

/// The window with the choices of a card of `maker`.
fn state(maker: Maker) -> State {
    let c = Choices { maker, exe: "D:\\Games\\The game\\game.exe".into(), ..Choices::default() };
    let good = super::super::super::health::Summary { known: true, problems: 0, recommended: 0 };
    State {
        choices: c,
        page: Page::Home,
        trail: Trail::default(),
        sample: Some(Sample { checks: good, runtimes: good, rows: [Some(runtimes::Level::Good); 2], card: "NVIDIA GeForce RTX 4070", vram: "12" }),
        tab: Tab::Upscaling,
        edits: Cell::new(super::super::NO_EDITS),
        status: String::new(),
        cache: CacheHealth::Cold,
        progress: None,
        compile: CompileUi::default(),
        panel: false,
    }
}

/// The setup at `step`, everything before it answered.
fn flow(step: Step) -> Flow {
    let game = game::Look { exe: "D:\\Games\\The game\\game.exe".into(), place: game::Place::Whole, build: game::Build::MadeFor, refused: None };
    Flow { game, ..Flow::at(step, step, false) }
}

fn counts(used: usize, missing: usize) -> CacheCounts {
    CacheCounts { shaders_fresh: true, shaders_any: true, shaders_count: used, used_total: used, used_missing: missing, known_total: used, known_missing: missing, driver_cache_lost: false }
}

/// `draw` into a picture as the window is painted; written to the shots
/// folder as `name` where one is asked for. The regions it made.
fn picture(name: &str, keep: bool, draw: impl FnOnce(&mut Ui)) -> Tables {
    static GDIPLUS: std::sync::Once = std::sync::Once::new();
    GDIPLUS.call_once(|| {
        let mut token = 0;
        let startup = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        // SAFETY: GDI+ is started once for this process's tests.
        unsafe { assert_eq!(GdiplusStartup(&mut token, &startup, null_mut()), 0) };
    });
    let mut tables = Tables::default();
    tables.instant = true;
    // SAFETY: a 32-bit picture of ours with GDI+ on it, drawn into and
    // released here (as the window's own tests draw theirs).
    unsafe {
        let screen = GetDC(null_mut());
        let dc = CreateCompatibleDC(screen);
        let header = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: WIDTH, biHeight: -HEIGHT, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..Default::default() };
        let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
        let mut bits: *mut std::ffi::c_void = null_mut();
        let dib = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        assert!(!dib.is_null() && !bits.is_null());
        let old = SelectObject(dc, dib);
        SetBkMode(dc, TRANSPARENT as i32);
        let mut graphics = null_mut();
        assert_eq!(GdipCreateFromHDC(dc, &mut graphics), 0);
        GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
        GdipSetInterpolationMode(graphics, InterpolationModeHighQualityBicubic);
        {
            let canvas = Canvas::new(graphics, dc);
            let mut ui = Ui::new(&canvas, &mut tables, 5_000);
            draw(&mut ui);
            ui.finish();
        }
        GdipDeleteGraphics(graphics);
        GdiFlush();
        if let Some(dir) = std::env::var_os("MUD_LAUNCHER_SHOTS").filter(|_| keep).map(|dir| std::path::PathBuf::from(dir).join("setup")) {
            let _ = std::fs::create_dir_all(&dir);
            let raw = std::slice::from_raw_parts(bits as *const u8, (WIDTH * HEIGHT * 4) as usize);
            let _ = std::fs::write(dir.join(format!("{name}.bgra")), raw);
        }
        SelectObject(dc, old);
        DeleteObject(dib);
        DeleteDC(dc);
        ReleaseDC(null_mut(), screen);
    }
    tables
}

/// One of the setup's screens as a player meets it.
struct Scene {
    name: &'static str,
    state: State,
    flow: Flow,
    report: u32,
    parts: View,
    looked: Looked,
    card: (&'static str, u64),
}

fn scene(name: &'static str, maker: Maker, step: Step) -> Scene {
    Scene {
        name,
        state: state(maker),
        flow: flow(step),
        report: 0,
        parts: view(maker, 9),
        looked: Looked { steam: Some(steam::Seen::NotYet), shortcut: Some(false), time: Some(Time { seconds: 1_010.0, counted: true }) },
        card: if maker == Maker::Amd { ("AMD Radeon RX 9070 XT", 16) } else { ("NVIDIA GeForce RTX 4070", 12) },
    }
}

/// Every step, in each of the shapes it can take.
fn scenes() -> Vec<Scene> {
    use Maker::{Amd, NvidiaRtx as Nv};
    let mut all = Vec::new();
    let mut add = |mut s: Scene, change: &dyn Fn(&mut Scene)| {
        change(&mut s);
        all.push(s);
    };
    let place = |s: &mut Scene, place: game::Place, build: game::Build| {
        (s.flow.game.place, s.flow.game.build) = (place, build);
    };
    let nothing = |s: &mut Scene| {
        s.flow.game = game::Look::default();
        s.state.choices.exe.clear();
    };
    let running = |s: &mut Scene| {
        s.flow.shaders = Shaders::Started;
        s.state.progress = Some(Progress { step: 1, steps: 2, title: "Preparing shaders".into(), done: 3_120, total: 8_400, detail: "3,120 of 8,400, about 9 minutes left".into() });
    };
    let picked = |s: &mut Scene, chosen: bool| {
        CARD.set((s.card.0.to_owned(), Some(s.card.1 << 30)));
        s.flow.choices = choices_for(&s.state.choices, &card(), Some(1440), chosen);
        s.flow.pick = if chosen { 0 } else { s.flow.choices.iter().position(|c| c.advised).unwrap() };
    };
    let pad = |s: &mut Scene, pad: pads::Pad| s.flow.pad = Some(pad);

    add(scene("1-language", Nv, Step::Language), &|_| {});
    add(scene("1-language-again", Nv, Step::Language), &|s| {
        s.flow = Flow { step: Step::Language, ..flow(Step::Ready) };
        s.flow.again = true;
        pad(s, pads::Pad::Xbox);
        s.looked = Looked { steam: Some(steam::Seen::There), shortcut: Some(true), time: None };
        s.state.cache = CacheHealth::Warm(counts(8_400, 0));
        s.report = 1;
    });
    add(scene("2-game-none", Nv, Step::Game), &nothing);
    add(scene("2-game-refused", Nv, Step::Game), &|s| {
        nothing(s);
        s.flow.game.refused = Some(game::Refused::Nothing("D:\\Downloads\\Some other folder".into()));
    });
    add(scene("2-game-found", Nv, Step::Game), &|_| {});
    add(scene("2-game-alone", Nv, Step::Game), &|s| place(s, game::Place::Alone, game::Build::Other(Some("1.0.0.7".into()))));
    add(scene("3-pc-good", Nv, Step::Pc), &|_| {});
    add(scene("3-pc-look", Nv, Step::Pc), &|s| s.report = 1);
    add(scene("3-pc-amd", Amd, Step::Pc), &|s| s.report = 1);
    add(scene("3-pc-looking", Nv, Step::Pc), &|s| s.report = 2);
    add(scene("4-parts-missing", Nv, Step::Parts), &|s| s.parts = view(Nv, 1));
    add(scene("4-parts-installing", Nv, Step::Parts), &|s| {
        s.parts = view(Nv, 1);
        s.parts.recommended[1].job = Some(PartJob::Working(31 << 20, Some(50 << 20)));
    });
    add(scene("4-parts-failed", Nv, Step::Parts), &|s| {
        s.parts = view(Nv, 1);
        s.parts.recommended[1].job = Some(PartJob::Failed("the server did not answer (no internet connection?)".into()));
    });
    add(scene("4-parts-there", Amd, Step::Parts), &|_| {});
    add(scene("5-picture-nv", Nv, Step::Picture), &|s| picked(s, false));
    add(scene("5-picture-amd", Amd, Step::Picture), &|s| picked(s, false));
    add(scene("5-picture-small", Nv, Step::Picture), &|s| {
        s.card = ("NVIDIA GeForce RTX 3050 Laptop GPU", 6);
        picked(s, false);
    });
    add(scene("5-picture-kept", Nv, Step::Picture), &|s| {
        picked(s, true);
        s.flow.far = Step::Ready;
        running(s);
    });
    add(scene("6-pad-none", Nv, Step::Pad), &|_| {});
    add(scene("6-pad-dualsense", Nv, Step::Pad), &|s| pad(s, pads::Pad::DualSense));
    add(scene("6-pad-dualsense-amd", Amd, Step::Pad), &|s| pad(s, pads::Pad::DualSense));
    add(scene("6-pad-xbox", Nv, Step::Pad), &|s| pad(s, pads::Pad::Xbox));
    add(scene("7-extras", Nv, Step::Extras), &|_| {});
    add(scene("7-extras-done", Nv, Step::Extras), &|s| {
        s.flow.shortcut = Some(Said { ok: true, text: String::new() });
        s.flow.steam = Some(Said { ok: true, text: text("launcher.steam.added").to_owned() });
    });
    add(scene("8-shaders", Nv, Step::Shaders), &|_| {});
    add(scene("8-shaders-first", Nv, Step::Shaders), &|s| s.looked.time = Some(Time { seconds: 5_400.0, counted: false }));
    add(scene("8-shaders-amd", Amd, Step::Shaders), &|_| {});
    add(scene("8-shaders-running", Nv, Step::Shaders), &running);
    add(scene("8-shaders-stopped", Nv, Step::Shaders), &|s| s.flow.shaders = Shaders::Stopped);
    add(scene("8-shaders-done", Nv, Step::Shaders), &|s| {
        s.flow.shaders = Shaders::Done;
        s.state.cache = CacheHealth::Warm(counts(8_400, 0));
    });
    add(scene("8-shaders-partly", Nv, Step::Shaders), &|s| {
        s.flow.shaders = Shaders::Done;
        s.state.cache = CacheHealth::NeedsWork(counts(8_400, 900));
    });
    add(scene("8-shaders-no-game", Nv, Step::Shaders), &nothing);
    add(scene("9-ready", Nv, Step::Ready), &|s| {
        pad(s, pads::Pad::DualSense);
        s.flow.shaders = Shaders::Done;
        s.state.cache = CacheHealth::Warm(counts(8_400, 0));
        s.flow.card = true;
        s.flow.shortcut = Some(Said { ok: true, text: String::new() });
    });
    add(scene("9-ready-preparing", Nv, Step::Ready), &|s| {
        running(s);
        s.report = 1;
    });
    add(scene("9-ready-no-game", Amd, Step::Ready), &|s| {
        nothing(s);
        s.parts = view(Amd, 0);
        s.report = 1;
    });
    all
}

/// Draws `s` in `language`; the regions, and the texts that did not fit.
fn shot(s: &Scene, language: &'static str) -> (Tables, Vec<String>) {
    LANGUAGE.set(language);
    TIGHT.take();
    REPORT.set(s.report);
    PARTS.set(s.parts.clone());
    LOOKED.set(s.looked.clone());
    CARD.set((s.card.0.to_owned(), Some(s.card.1 << 30)));
    FLOW.set(Some(s.flow.clone()));
    let keep = matches!(language, "en" | "de");
    let tables = picture(&format!("{}-{language}", s.name), keep, |ui| super::super::draw(ui, &s.state));
    FLOW.take();
    LANGUAGE.set("en");
    (tables, TIGHT.take())
}

fn has(tables: &Tables, hit: Hit) -> bool {
    tables.regions().iter().any(|r| r.hit == hit)
}

/// Every step in every shape and language: no text is cut off, everything
/// that can be clicked lies in the window and clear of the rest, and no
/// screen is a trap: there is a way on and the window can be closed on each,
/// and a way back on all but the first. Nothing on any of them plays the
/// game but the last step's own button, and nothing of the page behind it
/// answers.
#[test]
fn every_step_fits_and_traps_nobody_in_every_language() {
    let mut wrong = Vec::new();
    for (language, _) in i18n::languages() {
        // (Some of what a scene shows is put into words as it is made.)
        LANGUAGE.set(language);
        for s in scenes() {
            let name = format!("{}-{language}", s.name);
            let (tables, tight) = shot(&s, language);
            wrong.extend(tight.into_iter().map(|t| format!("{name}: {t}")));
            let regions = tables.regions();
            for (n, r) in regions.iter().enumerate() {
                let [x, y, w, h] = r.at;
                assert!(x >= 0 && y >= 0 && w > 0 && h > 0 && x + w <= WIDTH && y + h <= HEIGHT, "{name}: {r:?} is not in the window");
                for other in &regions[n + 1..] {
                    // (A fold's row carries its own check's place.)
                    assert!(kit::meet(r.at, other.at).is_none(), "{name}: {r:?} lies over {other:?}");
                }
            }
            assert!(has(&tables, Hit::Page(NEXT)), "{name}: no way on");
            assert_eq!(has(&tables, Hit::Page(BACK)), s.flow.step != Step::Language, "{name}");
            assert!(has(&tables, Hit::Own(Own::Close)) && has(&tables, Hit::Own(Own::Minimize)), "{name}: the window cannot be closed");
            assert_eq!(has(&tables, Hit::Page(CLOSE)), s.flow.again, "{name}: only a setup run again is closed without its end");
            assert!(!regions.iter().any(|r| matches!(r.hit, Hit::Own(Own::Play | Own::Nav(_) | Own::PlaySettings | Own::Panel | Own::Chip(_)))), "{name}: something of the launcher behind it answers");
        }
    }
    assert!(wrong.is_empty(), "{} texts do not fit:\n{}", wrong.len(), wrong.join("\n"));
}

/// The theme's list over the extras, in every language: it alone answers, inside the window, and
/// the setup's own keys (Q, E, Enter and Escape are Back and Next there) stay the list's.
#[test]
fn the_themes_open_as_a_list_over_the_extras() {
    use super::super::settings::{Id, Mine};
    use super::super::skin;
    let theme = Id::Mine(Mine::Skin);
    for (language, _) in i18n::languages() {
        for n in [0, 7, skin::ALL.len() - 1] {
            skin::set(n);
            let s = scene("7-extras-themes", Maker::NvidiaRtx, Step::Extras);
            let (tables, _) = shot(&s, language);
            assert!(has(&tables, Hit::Own(Own::Drop(theme))), "{language}: the theme's box");
            FLOW.set(Some(s.flow.clone()));
            drop_down::open(theme, &s.state.choices);
            LANGUAGE.set(language);
            // (The box first: the list hangs on it, and is drawn in the same paint.)
            let tables = picture(&format!("7-extras-themes-{}-{language}", skin::ALL[n].id), matches!(language, "en" | "de"), |ui| super::super::draw(ui, &s.state));
            let lines = tables.regions().iter().filter(|r| matches!(r.hit, Hit::Own(Own::DropRow(_)))).count();
            assert!(lines >= 6 && has(&tables, Hit::Own(Own::DropRow(n as u16))), "{language}: {lines} lines, {n} in use");
            for r in tables.regions() {
                let [x, y, w, h] = r.at;
                assert!(matches!(r.hit, Hit::Own(Own::DropRow(_) | Own::Thumb(drop_down::VIEW))), "{language}: {r:?} answers under the list");
                assert!(x >= 0 && y >= 0 && x + w <= WIDTH && y + h <= HEIGHT, "{language}: {r:?}");
            }
            // SAFETY: Windows' own class, for a window that is never shown, gone below.
            unsafe {
                let class = wide("STATIC");
                let window = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), WS_POPUP, 0, 0, 200, 100, null_mut(), null_mut(), null_mut(), std::ptr::null());
                for key in [b'Q', b'E', 0x28] {
                    procedure(window, WM_KEYDOWN, usize::from(key), 1);
                    assert!(drop_down::is_open() && FLOW.with_borrow(|f| f.as_ref().is_some_and(|f| f.step == Step::Extras)), "{language}: {key:#x}");
                }
                assert_eq!(skin::current(), (n + 1).min(skin::ALL.len() - 1), "{language}: down tries the next one on");
                procedure(window, WM_KEYDOWN, usize::from(VK_ESCAPE), 1);
                DestroyWindow(window);
            }
            assert!(!drop_down::is_open() && skin::current() == n && FLOW.with_borrow(|f| f.as_ref().is_some_and(|f| f.step == Step::Extras)), "{language}: Escape leaves the list alone");
            FLOW.take();
            controls::clear();
        }
    }
    skin::set(0);
    LANGUAGE.set("en");
}

/// The offer to a player who had settings: a strip under Home with its two
/// buttons, on Home alone and never while the setup is open.
#[test]
fn the_offer_is_a_strip_under_home_alone() {
    let area = [0, 52, WIDTH, 620];
    assert_eq!(offer_room(Page::Home, area), area, "not offered: Home has all its room");
    OFFERED.set(true);
    let mut s = state(Maker::NvidiaRtx);
    let tables = picture("0-offer-en", true, |ui| super::super::draw(ui, &s));
    assert!(has(&tables, Hit::Page(OFFER_RUN)) && has(&tables, Hit::Page(OFFER_NO)));
    assert!(has(&tables, Hit::Own(Own::Play)), "the launcher is as it always is");
    s.page = Page::Info;
    let tables = picture("0-offer-info", false, |ui| super::super::draw(ui, &s));
    assert!(!has(&tables, Hit::Page(OFFER_RUN)));
    FLOW.set(Some(flow(Step::Game)));
    assert_eq!(offer_room(Page::Home, area), area);
    FLOW.take();
    // "No thanks": gone.
    click(null_mut(), OFFER_NO);
    assert_eq!(offer_room(Page::Home, area), area);
    assert!(!open());
}

/// Every text the setup's files name is in the English catalog (and so in
/// all nine: `mudskipper_core::i18n`'s own test).
#[test]
fn every_text_the_setup_names_is_in_the_catalog() {
    let mut seen = 0;
    for source in [include_str!("../setup.rs"), include_str!("steps.rs")] {
        for head in ["launcher.", "look."] {
            for piece in source.split(&format!("\"{head}")).skip(1) {
                let rest = piece.split('"').next().unwrap_or_default();
                // (A file's name is no text.)
                if rest == "txt" {
                    continue;
                }
                let key = format!("{head}{rest}");
                assert!(i18n::english(&key).is_some(), "{key} is not in locales/en.json");
                seen += 1;
            }
        }
    }
    assert!(seen > 130, "{seen}");
}

/// The steps in their order, each with a name of its own in the marker, and
/// Next and Back going through all of them.
#[test]
fn the_steps_go_on_and_back_through_all_nine() {
    let mut at = Step::Language;
    let mut seen = vec![at];
    while let Some(next) = at.next() {
        assert_eq!(next.before(), Some(at));
        at = next;
        seen.push(at);
    }
    assert_eq!(seen, Step::ALL);
    assert_eq!(Step::Language.before(), None);
    for step in Step::ALL {
        assert_eq!(Step::of(step.id()), Some(step));
    }
    assert_eq!(Step::of("play"), None);
}

/// The step opened is the one kept; the furthest stays the furthest where the
/// player goes back.
#[test]
fn going_back_keeps_how_far_the_player_was() {
    let mut f = Flow::at(Step::Language, Step::Language, false);
    f.open(Step::Game);
    f.open(Step::Pc);
    f.open(Step::Language);
    assert_eq!((f.step, f.far), (Step::Language, Step::Pc));
}

/// While the setup is open every key but F11 is its own (none reaches Play
/// or the page behind it), and the launcher's early shader pass waits until
/// the player has answered, on a first setup alone.
#[test]
fn no_key_gets_past_the_setup() {
    assert!(!keys(null_mut(), VK_RETURN.into(), 0), "no setup: the window's own keys");
    assert!(!holds());
    FLOW.set(Some(flow(Step::Language)));
    assert!(open() && holds());
    // (Held down, `1 << 30`: none of them moves the setup.)
    for key in [VK_RETURN, VK_ESCAPE, VK_TAB, u16::from(b'Q'), u16::from(b'E'), u16::from(b'H')] {
        assert!(keys(null_mut(), key.into(), 1 << 30), "{key:#x}");
    }
    assert!(!keys(null_mut(), VK_F11.into(), 0), "full screen works all the same");
    assert_eq!(FLOW.with_borrow(|f| f.as_ref().unwrap().step), Step::Language);
    // Play asked for in any other way does nothing.
    act(null_mut(), What::Play);
    assert!(!busy());
    FLOW.with_borrow_mut(|f| f.as_mut().unwrap().shaders = Shaders::Started);
    assert!(!holds(), "answered");
    FLOW.set(Some(Flow { again: true, ..flow(Step::Language) }));
    assert!(!holds(), "run again: the launcher prepares as it always does");
    FLOW.take();
}

/// What Next says where something is left: the setup goes on all the same
/// and says what that means.
#[test]
fn what_is_left_undone_is_said_and_stops_nobody() {
    let mut s = state(Maker::NvidiaRtx);
    let next = |s: &State, f: &Flow| {
        let way = way(s, f);
        (way.next, way.why.is_some())
    };
    let mut f = flow(Step::Game);
    assert_eq!(next(&s, &f), ("launcher.setup.next", false));
    f.game.place = game::Place::Alone;
    assert_eq!(next(&s, &f), ("launcher.setup.later", true), "its program alone cannot start");
    f.game = game::Look::default();
    assert_eq!(next(&s, &f), ("launcher.setup.later", true));
    f.step = Step::Ready;
    assert_eq!(next(&s, &f), ("launcher.setup.ready.open", true), "no game: no Play");
    PARTS.set(view(Maker::NvidiaRtx, 1));
    assert_eq!(next(&s, &flow(Step::Parts)), ("launcher.setup.go_on_without", true));
    PARTS.set(view(Maker::NvidiaRtx, 9));
    assert_eq!(next(&s, &flow(Step::Parts)), ("launcher.setup.next", false));
    assert_eq!(next(&s, &flow(Step::Shaders)), ("launcher.setup.shaders.skip", true));
    assert_eq!(next(&s, &flow(Step::Ready)), ("launcher.setup.ready.play", false));
    s.cache = CacheHealth::Warm(counts(8_400, 0));
    assert_eq!(next(&s, &flow(Step::Shaders)), ("launcher.setup.next", false), "all made already");
    s.progress = Some(Progress { step: 1, steps: 1, title: String::new(), done: 1, total: 2, detail: String::new() });
    assert_eq!(next(&s, &flow(Step::Ready)), ("launcher.setup.ready.play_when", true));
}

/// "Prepared" is said by the count after the job, not by the job's word: it
/// ends well too where its passes left something, or found no list.
#[test]
fn prepared_is_said_only_when_everything_is() {
    let mut s = state(Maker::NvidiaRtx);
    let mut f = flow(Step::Shaders);
    let answer = |s: &State, f: &Flow| steps::answer(Step::Shaders, s, f).unwrap().0;
    f.shaders = Shaders::Done;
    for (cache, all) in [
        (CacheHealth::Checking, true),
        (CacheHealth::Warm(counts(8_400, 0)), true),
        (CacheHealth::NeedsWork(counts(8_400, 900)), false),
        (CacheHealth::Warm(counts(0, 0)), false),
        (CacheHealth::Cold, false),
    ] {
        s.cache = cache;
        assert_eq!(answer(&s, &f) == text("launcher.setup.answer.shaders_done"), all, "{cache:?}");
        assert_eq!(steps::partly(&s, &f), !all, "{cache:?}");
        assert_eq!(way(&s, &f).next, "launcher.setup.next", "{cache:?}: Play does the rest");
    }
    f.shaders = Shaders::Stopped;
    assert!(!steps::partly(&s, &f));
    assert_eq!(answer(&s, &f), text("launcher.setup.answer.shaders_later"));
}

/// One starting point is the card's, by the card and not by its memory alone,
/// and it is what Ready Check recommends on top of a preset; a player who had
/// chosen before keeps that, first in the list.
#[test]
fn one_starting_point_is_the_cards() {
    let c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
    let gb = |n: u64| Some(n << 30);
    for (name, bytes) in [
        ("NVIDIA GeForce RTX 3050 Laptop GPU", gb(4)),
        ("NVIDIA GeForce RTX 2060", gb(6)),
        ("NVIDIA GeForce RTX 4060", gb(8)),
        ("NVIDIA GeForce RTX 4070", gb(12)),
        ("NVIDIA GeForce RTX 4090", gb(24)),
        ("", None),
    ] {
        let all = choices_for(&c, &(name.to_owned(), bytes), Some(1440), false);
        let advised: Vec<&Choice> = all.iter().filter(|x| x.advised).collect();
        assert_eq!(advised.len(), 1, "{name}");
        assert!(all.iter().all(|x| x.from != Origin::Kept), "{name}: nothing was chosen yet");
        assert!(all.iter().filter(|x| matches!(x.from, Origin::Preset(_))).count() >= 5, "{name}: every preset can be picked");
        assert!(all.iter().all(|x| !x.title.is_empty() && !x.sets.is_empty()), "{name}");
        if bytes.is_none() {
            assert!(matches!(advised[0].from, Origin::Preset(_)), "an unknown card: a preset as it is");
        }
        let kept = choices_for(&c, &(name.to_owned(), bytes), Some(1440), true);
        assert_eq!(kept[0].from, Origin::Kept, "{name}");
        assert_eq!(kept.len(), all.len() + 1, "{name}");
    }
    let base = |name: &str, n: u64| recommend::profile_for(recommend::card(name, n << 30), Some(1440));
    assert_eq!((base("NVIDIA GeForce RTX 2060", 6), base("NVIDIA GeForce RTX 4060", 8), base("NVIDIA GeForce RTX 4070", 12)), ("low", "low", "medium"));
    assert_eq!(base("NVIDIA GeForce GTX 1650", 4), "potato");
    // (The consoles' presets since 2026-12-24: Medium for every strong card, whoever made it.)
    assert_eq!((base("AMD Radeon RX 9070 XT", 16), base("AMD Radeon RX 7600", 8)), ("medium", "low"));
    assert_eq!((base("NVIDIA GeForce RTX 5070 Ti", 16), base("NVIDIA GeForce RTX 5090", 32)), ("medium", "high"));
}
