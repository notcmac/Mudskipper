//! The sheet's tests: its steps at fixed times (no clock is read for a result), where a mouse
//! can go against what is painted, and its pictures written out where `MUD_MENU_SHOT` names a
//! folder (the opening, a glide, a switch, a pushed arrow, a nudge, a page, the closing), drawn
//! by the stage itself over a picture in place of the game's.

use std::time::{Duration, Instant};

use mudskipper_menu::input::{Hit, Rect};
use mudskipper_menu::side::{Ask, SideLine, SideView, SideWords};
use mudskipper_menu::view::Control;

use cmac_gpu::overlay::stage::{Piece, Shape};

use super::draw::{CAP_DOWN, CAP_RIGHT, LIST_BOTTOM, LIST_TOP};
use super::*;

pub(super) fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn row(label: &str, value: &str, values: &[&str], control: Control) -> SideLine {
    SideLine::Row {
        label: label.to_owned(),
        value: value.to_owned(),
        values: values.iter().map(|v| (*v).to_owned()).collect(),
        control,
        dim: false,
        pending: false,
        default: false,
    }
}

fn words() -> Words {
    Words {
        live: "Live".into(),
        restart: "Restart".into(),
        restart_needed: "Restart required".into(),
        applied: "Applied live".into(),
        saved: "Saved - restart to apply".into(),
        undo: "Undo".into(),
    }
}

/// A page of `n` rows of every kind under two headings, its `picked`th row picked.
pub(super) fn scene(n: usize, picked: usize) -> Scene {
    let mut lines = vec![SideLine::Heading("DISPLAY".into())];
    for i in 0..n {
        if i == n / 2 {
            lines.push(SideLine::Heading("ADVANCED".into()));
        }
        lines.push(match i % 4 {
            0 => row(&format!("Sharper shadows {i}"), "On", &["On", "Off"], Control::Switch(true)),
            1 => row(&format!("Upscaling quality {i}"), "Balanced", &["Quality", "Balanced", "Performance"], Control::Choice),
            2 => row(&format!("Export settings {i}"), "Save a file", &["Save a file"], Control::Choice),
            // (Every other one of these a slider.)
            _ if i % 8 == 7 => row(&format!("Brightness {i}"), "40 %", &[], Control::Number(0.4)),
            _ => row(&format!("Frame rate cap {i}"), "120 fps", &["120 fps"], Control::Input(false)),
        });
    }
    let picked = lines.iter().enumerate().filter(|(_, l)| matches!(l, SideLine::Row { .. })).nth(picked).map_or(1, |x| x.0);
    let marks = lines
        .iter()
        .enumerate()
        .map(|(i, l)| match l {
            SideLine::Row { .. } if i % 3 == 0 => Mark::Restart,
            SideLine::Row { .. } => Mark::Live,
            _ => Mark::None,
        })
        .collect();
    let mut view = SideView {
        chinese: false,
        title: "MUDSKIPPER".into(),
        engine: "NVIDIA engine".into(),
        pages: vec!["Game".into(), "Graphics".into(), "Controls".into(), "System".into()],
        page: 1,
        in_pages: false,
        heading: "Graphics".into(),
        lines,
        picked,
        scroll: 0.0,
        help_title: "Upscaling quality".into(),
        help_text: "How much of the picture is made by the upscaler. Quality keeps the most detail; Performance gives the most frames.".into(),
        options: vec![("Quality".into(), false), ("Balanced".into(), true), ("Performance".into(), false)],
        choosing: None,
        notes: vec!["Needs an RTX card.\tApplies at once.".into()],
        foot_note: None,
        pad: false,
        ask: None,
        see: 20,
        text: 1.0,
        words: SideWords {
            options: "OPTIONS".into(),
            buttons: vec![("RESET ALL".into(), 'Y'), ("RESET".into(), 'X'), ("SELECT".into(), 'A'), ("BACK".into(), 'B')],
            on: "On".into(),
            off: "Off".into(),
            default: "DEFAULT".into(),
            pages_hint: "Switch page".into(),
        },
    };
    view.scroll = draw::scroll_of(&view);
    let tools = vec![Tool { cap: "/", word: "Search".into(), button: FIND }, Tool { cap: "M", word: "Open all".into(), button: OPEN_ALL }];
    Scene { side: Side::Right, view, marks, words: words(), glyphs: Glyphs::Keys, find: None, waiting: None, tools }
}

/// `s` with the value of its picked row changed.
fn changed(mut s: Scene) -> Scene {
    let picked = s.view.picked;
    if let SideLine::Row { value, control, .. } = &mut s.view.lines[picked] {
        match control {
            Control::Switch(yes) => {
                *yes = !*yes;
                *value = if *yes { "On".into() } else { "Off".into() };
            }
            Control::Number(at) => {
                *at = 0.9;
                *value = "90 %".into();
            }
            _ => *value = "Quality".into(),
        }
    }
    s
}

/// The output as the overlay has it: what was put, as the card's buffer would hold it.
#[derive(Default)]
pub(super) struct Screen {
    size: (u32, u32),
    pub(super) px: Vec<Px>,
    pub(super) puts: usize,
    /// How many pixels were sent in all.
    pub(super) sent: usize,
    /// The other pictures of the sheet's, from the second on.
    pub(super) over: Vec<Screen>,
}

impl Screen {
    fn put_to(&mut self, which: usize, size: (u32, u32), px: &[Px], areas: Option<&[[u32; 4]]>) {
        if which == 0 {
            return self.put(size, px, areas);
        }
        self.over.resize_with(SHEETS - 1, Self::default);
        self.over[which - 1].put(size, px, areas);
    }

    fn put(&mut self, size: (u32, u32), px: &[Px], areas: Option<&[[u32; 4]]>) {
        self.puts += 1;
        let whole = [[0, 0, size.0, size.1]];
        let areas = if self.size == size { areas.unwrap_or(&whole) } else { &whole };
        if self.size != size {
            self.size = size;
            self.px = vec![[0; 4]; px.len()];
        }
        for a in areas {
            for y in a[1]..a[3] {
                let row = (y * size.0) as usize;
                self.px[row + a[0] as usize..row + a[2] as usize].copy_from_slice(&px[row + a[0] as usize..row + a[2] as usize]);
            }
            self.sent += ((a[2] - a[0]) * (a[3] - a[1])) as usize;
        }
    }
}

/// Paints what is due at `now`, as the painter's thread would; whether something was.
pub(super) fn painted(sh: &mut Sheet, now: Instant) -> bool {
    match sh.plan(now) {
        Plan::Paint(work) => {
            sh.done(work.paint());
            true
        }
        Plan::Wait(_) => false,
    }
}

/// The same with a painter that takes no time, as the pictures of a motion want it.
fn painted_at_once(sh: &mut Sheet, now: Instant) -> bool {
    let Plan::Paint(work) = sh.plan(now) else { return false };
    let mut work = work.paint();
    match &mut work {
        Work::Menu(job) => job.took = Duration::ZERO,
        Work::Page(job) => job.took = Duration::ZERO,
        Work::Medal(job) => job.took = Duration::ZERO,
    }
    sh.done(work);
    true
}

/// A present at `now`.
pub(super) fn present(sh: &mut Sheet, on: &mut Screen, w: u32, h: u32, now: Instant) -> Option<Vec<Part>> {
    let fresh = [on.puts == 0, on.over.first().is_none_or(|o| o.size == (0, 0)), on.over.get(1).is_none_or(|o| o.size == (0, 0))];
    sh.present((w, h), fresh, now, &mut |which, size, px, areas| on.put_to(which, size, px, areas))
}

/// Where everything painted stands at `now`.
fn pose_at(m: &Motion, now: Instant) -> Pose {
    m.pose(now, None, m.lit(now))
}

/// The sheet's scene painted whole in the pose its picture shows.
fn whole(sh: &Sheet) -> Vec<Px> {
    let (scene, pose, g) = sh.painted.as_ref().expect("a picture");
    let (pw, ph) = g.size();
    let mut c = Canvas::new(pw, ph);
    draw::paint(&mut c, *g, &sh.face.ground.as_ref().expect("a ground").1, scene, pose);
    c.px
}

/// A sheet opened with `scene` and come to rest, what the overlay has of it, and the time.
pub(super) fn opened(scene: Scene, w: u32, h: u32) -> (Sheet, Screen, Instant) {
    let t0 = Instant::now();
    let (mut sh, mut on) = (Sheet::new(), Screen::default());
    sh.take(scene, t0, || None);
    assert_eq!(present(&mut sh, &mut on, w, h, t0), Some(Vec::new()), "nothing to show yet");
    assert!(painted(&mut sh, t0));
    assert!(!present(&mut sh, &mut on, w, h, t0).expect("it shows").is_empty());
    // (The details set off at the first present after they are due.)
    present(&mut sh, &mut on, w, h, t0 + anim::CARD_AFTER);
    let rest = t0 + ms(1200);
    present(&mut sh, &mut on, w, h, rest);
    painted(&mut sh, rest);
    present(&mut sh, &mut on, w, h, rest);
    (sh, on, rest)
}

pub(super) fn same(a: &[Px], b: &[Px], w: usize, what: &str) {
    assert_eq!(a.len(), b.len());
    if let Some(i) = a.iter().zip(b).position(|(x, y)| x != y) {
        panic!("{what}: differs first at ({}, {}): {:?} against {:?}", i % w, i / w, a[i], b[i]);
    }
}

/// The two drawers among a present's parts, by the part of the canvas each shows: where the
/// first stands, and the second if it is out.
fn drawers(parts: &[Part]) -> (Piece, Option<Piece>) {
    let pieces: Vec<Piece> = parts.iter().filter_map(|p| if let Part::Piece(p) = p { (p.of == 0).then_some(*p) } else { None }).collect();
    let main = *pieces.iter().find(|p| p.from[0] == 0.0).expect("the first drawer");
    (main, pieces.iter().find(|p| p.from[0] > 0.0 && p.from[1] > 0.0).copied())
}

/// The focus outline among a present's parts.
pub(super) fn outline(parts: &[Part]) -> Option<Shape> {
    parts.iter().rev().find_map(|p| if let Part::Shape(s) = p { (s.glow[3] > 0.0).then_some(*s) } else { None })
}

#[test]
fn it_pulls_out_of_the_edge_and_the_details_follow() {
    if !canvas::ready() {
        return;
    }
    let (w, h) = (1920, 1080);
    let t0 = Instant::now();
    let (mut sh, mut on) = (Sheet::new(), Screen::default());
    sh.take(scene(12, 1), t0, || None);
    // Presents before the first painting show nothing and do not start the motion.
    assert_eq!(present(&mut sh, &mut on, w, h, t0 + ms(5)), Some(Vec::new()));
    assert!(painted(&mut sh, t0 + ms(6)));
    let t = t0 + ms(30);
    let mut last = f32::MAX;
    let mut out_at = None;
    for at in (0..900u64).step_by(4) {
        let parts = present(&mut sh, &mut on, w, h, t + ms(at)).expect("it shows");
        let (main, card) = drawers_or_none(&parts);
        let Some(main) = main else {
            assert!(at < 8, "hidden only at its first instant: {at} ms");
            continue;
        };
        if at < 300 {
            assert!(main.to[0] <= last + 0.01, "it comes in from the right without going back: {at} ms");
        }
        last = main.to[0];
        if card.is_some() && out_at.is_none() {
            out_at = Some(at);
        }
        if let Some(card) = card {
            assert!(card.clip[2] <= main.to[0] + 0.01, "the details show only beside the first drawer");
        }
    }
    let began = out_at.expect("the details came out");
    assert!((100..200).contains(&began), "they follow, they do not come along: {began} ms");
    let parts = present(&mut sh, &mut on, w, h, t + ms(1000)).unwrap();
    let (main, card) = drawers(&parts);
    let card = card.expect("the details are out");
    // At rest: the first at the edge with its margin, the second beside it, both whole.
    assert_eq!((main.to[0], main.alpha), (1920.0 - 24.0 - 960.0, 1.0));
    assert_eq!((card.to[0], card.alpha), (1920.0 - 24.0 - 960.0 - 16.0 - 400.0, 1.0));
    // One painting for all of it: the way in was the card's.
    assert_eq!(on.puts, 1);
    // The page list has the keys: the details go behind the first drawer again.
    let mut pages = scene(12, 1);
    pages.view.in_pages = true;
    sh.take(pages, t + ms(1000), || None);
    painted(&mut sh, t + ms(1000));
    let parts = present(&mut sh, &mut on, w, h, t + ms(1600)).unwrap();
    assert!(drawers(&parts).1.is_none());
}

fn drawers_or_none(parts: &[Part]) -> (Option<Piece>, Option<Piece>) {
    if parts.is_empty() || !parts.iter().any(|p| matches!(p, Part::Piece(x) if x.from[0] == 0.0 && x.alpha > 0.0)) {
        return (None, None);
    }
    let (a, b) = drawers(parts);
    (Some(a), b)
}

#[test]
fn nothing_is_painted_or_sent_while_nothing_changes() {
    if !canvas::ready() {
        return;
    }
    let (w, h) = (1280, 720);
    let (mut sh, mut on, t) = opened(scene(12, 1), w, h);
    let puts = on.puts;
    for at in 0..50 {
        assert!(!painted(&mut sh, t + ms(20 + at * 20)));
        assert!(present(&mut sh, &mut on, w, h, t + ms(20 + at * 20)).is_some());
    }
    assert_eq!(on.puts, puts);
    assert!(matches!(sh.plan(t + ms(2000)), Plan::Wait(Some(_))), "the header's figures are read again");
    // A step down: only the rows it touches and what counts them are painted, not the canvas.
    sh.pressed = crate::settings::DOWN;
    sh.take(scene(12, 2), t + ms(2000), || None);
    on.sent = 0;
    assert!(painted(&mut sh, t + ms(2000)));
    present(&mut sh, &mut on, w, h, t + ms(2000));
    let all = on.px.len();
    assert!(on.sent > 0 && on.sent * 5 < all, "{} of {all} pixels for a step down", on.sent);
    // Not more than sixty paintings a second while something painted moves.
    sh.keys(crate::settings::DOWN, t + ms(2001));
    assert!(!painted(&mut sh, t + ms(2004)));
    let pace = sh.face.pace;
    assert!(painted(&mut sh, t + ms(2000) + pace));
    // A present that has lost its copy (the overlay was made anew) gets all of it.
    on = Screen::default();
    present(&mut sh, &mut on, w, h, t + ms(2100));
    assert_eq!((on.puts, on.sent), (1, all));
    // Another output: painted anew, and the old picture is not shown in its place.
    let parts = present(&mut sh, &mut on, 1920, 1080, t + ms(2200));
    assert!(parts.is_some());
    assert!(painted(&mut sh, t + ms(2300)));
    present(&mut sh, &mut on, 1920, 1080, t + ms(2300));
    assert_eq!(on.size, (1376, 1032));
}

#[test]
fn a_part_painted_again_is_the_whole_painted_again() {
    if !canvas::ready() {
        return;
    }
    let (w, h) = (1600, 900);
    let (mut sh, mut on, mut now) = opened(scene(26, 2), w, h);
    fn figures() -> Option<Live> {
        static TURN: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
        let n = TURN.fetch_add(1, Atomic::Relaxed);
        Some(Live { fps: 60 + n % 7, shown: (n % 5 > 2).then_some(118 + n), tenths: 166 - n % 9, top: 33.0, spike: 25.0, output: (0, 0) })
    }
    sh.live_from = figures;
    let pw = sh.face.canvas.as_ref().unwrap().w as usize;
    use crate::settings::{CONFIRM, DOWN, LEFT, NEXT_PAGE, RIGHT};
    let page = |n: usize, name: &str, rows: usize| {
        let mut s = scene(rows, 0);
        s.view.page = n;
        s.view.heading = name.into();
        s
    };
    let group = |open: bool| {
        let mut s = scene(6, 1);
        let rows = s.view.lines.split_off(1);
        s.view.lines = vec![SideLine::Group { title: "Upscaling".into(), open: false, count: "6 settings".into() }];
        s.view.lines.push(SideLine::Group { title: "Ray tracing".into(), open, count: "9 settings".into() });
        if open {
            s.view.lines.extend(rows);
        }
        s.view.lines.push(SideLine::Group { title: "Memory".into(), open: false, count: "3 settings".into() });
        s.marks = vec![Mark::Live; s.view.lines.len()];
        s.view.picked = 1;
        s
    };
    let mut chosen = scene(26, 5);
    chosen.view.choosing = Some(2);
    let mut noted = scene(26, 5);
    noted.view.foot_note = Some("Some changes apply when the game restarts.".into());
    let mut pages = scene(26, 5);
    pages.view.in_pages = true;
    let mut ask = scene(26, 5);
    ask.view.ask = Some(Ask { title: "Restart?".into(), text: "Now or later.".into(), items: vec![], yes: "NOW".into(), no: "LATER".into() });
    // Down a row; a value changed (its toast, its pulse); down past the list's end (it
    // scrolls); a press that changes nothing (the nudge); a switch flipped; a value chosen from
    // the list; a note in the footer; the page list; a question; other pages; a group opened
    // and closed.
    let turns: Vec<(u32, Scene)> = vec![
        (DOWN, scene(26, 3)),
        (RIGHT, changed(scene(26, 3))),
        (DOWN, scene(26, 25)),
        (LEFT, scene(26, 25)),
        (RIGHT, scene(26, 4)),
        (RIGHT, changed(scene(26, 4))),
        (CONFIRM, chosen),
        (CONFIRM, noted),
        (LEFT, pages),
        (0, ask),
        (0, scene(26, 5)),
        (NEXT_PAGE, page(2, "Controls", 26)),
        (NEXT_PAGE, page(3, "System", 5)),
        (NEXT_PAGE, group(false)),
        (CONFIRM, group(true)),
        (CONFIRM, group(false)),
    ];
    for (n, (keys, next)) in turns.into_iter().enumerate() {
        now += ms(1400);
        sh.pressed = keys;
        sh.keys(keys, now);
        sh.take(next, now, || Some(60.0));
        for (i, later) in [0, 17, 34, 51, 85, 119, 170, 300, 560].into_iter().enumerate() {
            if i == 2 {
                sh.keys(0, now + ms(30));
            }
            painted(&mut sh, now + ms(later));
            let what = format!("turn {n} after {later} ms");
            same(&sh.face.canvas.as_ref().unwrap().px, &whole(&sh), pw, &what);
            present(&mut sh, &mut on, w, h, now + ms(later));
            same(&on.px, &sh.face.canvas.as_ref().unwrap().px, pw, &format!("{what}: what the overlay has"));
        }
    }
}

#[test]
fn it_goes_the_way_it_came_and_has_a_hard_limit() {
    if !canvas::ready() {
        return;
    }
    let (w, h) = (1280, 720);
    let (mut sh, mut on, rest) = opened(scene(8, 0), w, h);
    let at_rest = drawers(&present(&mut sh, &mut on, w, h, rest).unwrap());
    let t = rest + ms(100);
    assert!(sh.close(t));
    assert!(!sh.close(t + ms(1)), "it is already on its way: the caller takes it away then");
    // (That second asking took it at once; closed again for the way out.)
    let (mut sh, mut on, rest) = opened(scene(8, 0), w, h);
    let t = rest + ms(100);
    assert!(sh.close(t));
    let mut gone = None;
    let mut last = at_rest.0.to[0] - 1.0;
    for at in (0..600u64).step_by(8) {
        match present(&mut sh, &mut on, w, h, t + ms(at)) {
            Some(parts) => {
                assert!(!painted(&mut sh, t + ms(at)), "nothing is painted on the way out");
                let (main, card) = drawers(&parts);
                assert!(main.to[0] >= last - 0.01, "it goes to the right, {at} ms");
                last = main.to[0];
                if at == 32 {
                    let card = card.expect("still going behind");
                    assert!(card.to[0] > at_rest.1.unwrap().to[0], "the details go first");
                    assert!((main.to[0] - at_rest.0.to[0]).abs() < 0.5, "the first drawer has not left yet");
                }
            }
            None => {
                gone = Some(at);
                break;
            }
        }
    }
    let gone = gone.expect("it went");
    assert!((120..=500).contains(&gone), "gone after {gone} ms");
    assert!(!sh.shown && sh.face.canvas.is_none() && sh.closing.is_none(), "and its memory with it");
    assert!(present(&mut sh, &mut on, w, h, t + ms(700)).is_none());
    // Where no present comes at all, the menu's poll takes it away.
    let (mut sh, _, rest) = opened(scene(8, 0), w, h);
    assert!(sh.close(rest));
    assert!(!sh.overdue(rest + anim::CLOSE_LIMIT - ms(1)));
    assert!(sh.overdue(rest + anim::CLOSE_LIMIT));
    assert!(sh.closing.is_none() && !sh.shown && !sh.overdue(rest + ms(5000)));
    // Opened again on its way out: it comes back from where it had got, at once.
    let (mut sh, mut on, rest) = opened(scene(8, 0), w, h);
    assert!(sh.close(rest));
    present(&mut sh, &mut on, w, h, rest + ms(46));
    let half = drawers(&present(&mut sh, &mut on, w, h, rest + ms(110)).unwrap()).0;
    assert!(half.to[0] > at_rest.0.to[0] + 20.0);
    sh.take(scene(8, 0), rest + ms(110), || None);
    assert!(sh.closing.is_none());
    let back = drawers(&present(&mut sh, &mut on, w, h, rest + ms(111)).unwrap()).0;
    assert!((back.to[0] - half.to[0]).abs() < 14.0, "{} then {}", half.to[0], back.to[0]);
    let there = drawers(&present(&mut sh, &mut on, w, h, rest + ms(1200)).unwrap()).0;
    assert_eq!(there.to[0], at_rest.0.to[0]);
    // Never shown at all (no present came): nothing is left to go.
    let mut sh = Sheet::new();
    sh.take(scene(8, 0), rest, || None);
    assert!(!sh.close(rest + ms(5)));
}

#[test]
fn the_outline_flies_from_the_page_list_to_the_row_and_stretches_on_its_way() {
    if !canvas::ready() {
        return;
    }
    let (w, h) = (1920, 1080);
    let mut pages = scene(14, 9);
    pages.view.in_pages = true;
    let (mut sh, mut on, t) = opened(pages, w, h);
    let ring = |sh: &mut Sheet, on: &mut Screen, now: Instant| outline(&present(sh, on, w, h, now).unwrap()).expect("an outline").frame;
    let on_page = ring(&mut sh, &mut on, t);
    sh.pressed = crate::settings::RIGHT;
    sh.take(scene(14, 9), t, || None);
    painted(&mut sh, t);
    let mid = ring(&mut sh, &mut on, t + ms(45));
    let on_row = ring(&mut sh, &mut on, t + ms(900));
    assert!(on_page[0] < mid[0] && mid[0] < on_row[0], "{on_page:?} {mid:?} {on_row:?}");
    assert!(on_page[1] < mid[1] && mid[1] < on_row[1]);
    // On its way down its lower edge is ahead of its upper one.
    let down = |a: f32, b: f32, c: f32| (b - a) / (c - a);
    assert!(down(on_page[3], mid[3], on_row[3]) > down(on_page[1], mid[1], on_row[1]) + 0.05);
    assert!(on_row.iter().all(|v| v.fract() == 0.0), "at rest on whole pixels: {on_row:?}");
    // The row it stands on is the one a click would pick.
    let picked = sh.scene.as_ref().unwrap().view.picked;
    assert!(matches!(sh.hits.at((on_row[0] + on_row[2]) / 2.0 - 200.0, (on_row[1] + on_row[3]) / 2.0), Hit::Row(i) if i == picked));
}

#[test]
fn a_click_finds_what_is_under_the_pointer_wherever_the_drawers_stand() {
    if !canvas::ready() {
        return;
    }
    for side in [Side::Right, Side::Left, Side::Centre] {
        for (w, h) in [(1280, 720), (2560, 1080), (2560, 1440)] {
            let mut s = scene(12, 1);
            s.side = side;
            let (mut sh, mut on, t) = opened(s, w, h);
            let parts = present(&mut sh, &mut on, w, h, t).unwrap();
            let (main, card) = drawers(&parts);
            let card = card.expect("a row has the keys");
            let g = sh.painted.as_ref().unwrap().2;
            let what = format!("{side:?} at {w}x{h}");
            // Each target, where the present puts its pixels.
            let of_canvas = draw::hits_of(g, sh.scene.as_ref().unwrap());
            for ((r, i), (there, j)) in of_canvas.rows.iter().zip(&sh.hits.rows) {
                assert_eq!(i, j);
                assert!((there.x0 - r.x0 - main.to[0]).abs() < 0.01 && (there.y0 - r.y0 - main.to[1]).abs() < 0.01, "{what}");
            }
            let option = |hits: &Hits| hits.buttons.iter().find(|b| b.1 >= mudskipper_menu::side::OPTION_BUTTON).expect("an option").0;
            let (a, b) = (option(&of_canvas), option(&sh.hits));
            assert!((b.x0 - (a.x0 - card.from[0] + card.to[0])).abs() < 0.01, "{what}");
            assert!((b.y0 - (a.y0 - card.from[1] + card.to[1])).abs() < 0.01, "{what}");
            // The pointer over a row lights it; over the game nothing.
            let row = sh.hits.rows[3].0;
            sh.pointer = Some(((row.x0 + row.x1) / 2.0 - 100.0 * g.k, (row.y0 + row.y1) / 2.0));
            let lit = |parts: &[Part]| parts.iter().any(|p| matches!(p, Part::Shape(s) if s.radius == 9.0 * g.k));
            present(&mut sh, &mut on, w, h, t + ms(10));
            assert!(lit(&present(&mut sh, &mut on, w, h, t + ms(200)).unwrap()), "{what}");
            sh.pointer = Some((w as f32 / 2.0, 2.0));
            present(&mut sh, &mut on, w, h, t + ms(210));
            assert!(!lit(&present(&mut sh, &mut on, w, h, t + ms(600)).unwrap()), "{what}");
            assert!(sh.drawers[0].contains(main.to[0] + 5.0, main.to[1] + 5.0) && !sh.drawers.iter().any(|d| d.contains(w as f32 / 2.0, 2.0)));
        }
    }
}

#[test]
fn what_was_pressed_and_what_changed_show() {
    if !canvas::ready() {
        return;
    }
    use crate::settings::{DOWN, LEFT, RIGHT};
    let (w, h) = (1280, 720);
    let (mut sh, _, t) = opened(scene(12, 1), w, h);
    let pose = |sh: &Sheet, at: Instant| pose_at(sh.motion.as_ref().unwrap(), at);
    // Down held: its cap is lit; let go, it fades and goes dark.
    assert!(sh.keys(DOWN, t));
    assert_eq!(pose(&sh, t + ms(500)).caps[CAP_DOWN], 1.0);
    assert!(!sh.keys(DOWN, t + ms(20)), "nothing new");
    assert!(sh.keys(0, t + ms(50)));
    let lit = pose(&sh, t + ms(100)).caps[CAP_DOWN];
    assert!(lit > 0.0 && lit < 1.0, "{lit}");
    sh.motion.as_mut().unwrap().tick(t + ms(50) + anim::CAP);
    assert!(!sh.motion.as_ref().unwrap().paints(t + ms(50) + anim::CAP));
    // Right on a choice that changed: the arrow is pushed, the row pulses, the toast says
    // that it applied (the row applies at once), and the frame rate is asked for a second on.
    let t = t + ms(1000);
    let picked = sh.scene.as_ref().unwrap().view.picked;
    sh.pressed = RIGHT;
    sh.take(changed(scene(12, 1)), t, || Some(60.0));
    let m = sh.motion.as_ref().unwrap();
    assert_eq!(m.arrow.map(|a| (a.0, a.1)), Some((picked, true)));
    assert_eq!(m.pulse.map(|p| p.0), Some(picked));
    assert!(m.bump.is_none());
    let toast = m.toast.as_ref().expect("a toast");
    assert_eq!((toast.text.as_str(), toast.sign, toast.fps_before), ("Applied live", Sign::Applied, Some(60.0)));
    assert!(pose_at(m, t + ms(30)).caps[CAP_RIGHT] == 0.0, "a cap is lit by the key held, not by the scene");
    assert!(m.toast.as_ref().unwrap().drop.value(t + ms(2000)) > 0.99, "the toast is still up");
    sh.motion.as_mut().unwrap().tick(t + anim::TOAST_FOR + ms(1));
    assert!(sh.motion.as_ref().unwrap().toast.as_ref().unwrap().leaving);
    sh.motion.as_mut().unwrap().tick(t + anim::TOAST_FOR + ms(900));
    assert!(sh.motion.as_ref().unwrap().toast.is_none());
    // Left that changed nothing: the row is nudged to the left, and comes back.
    let t = t + ms(4000);
    sh.pressed = LEFT;
    sh.take(changed(scene(12, 1)), t, || None);
    let m = sh.motion.as_ref().unwrap();
    assert_eq!(m.bump.map(|b| (b.0, b.1)), Some((picked, (-1.0, 0.0))));
    let by = pose_at(m, t + ms(60)).bump.unwrap().1;
    assert!(by < -2.0 && by > -anim::BUMP_BY * 1.7, "{by}");
    assert!(pose_at(m, t + anim::BUMP).bump.unwrap().1.abs() < 0.01);
    // A switch flipped: its knob slides from on towards off; a restart row's toast says so.
    let t = t + ms(1000);
    sh.take(scene(12, 4), t, || None);
    sh.pressed = crate::settings::CONFIRM;
    sh.take(changed(scene(12, 4)), t + ms(600), || None);
    let m = sh.motion.as_ref().unwrap();
    let knob = pose_at(m, t + ms(630)).knob.expect("a knob").1;
    assert!(knob < 1.0 && knob > 0.0, "{knob}");
    assert_eq!(pose_at(m, t + ms(600) + ms(1500)).knob.map(|k| k.1), Some(0.0));
    assert!(matches!(m.toast.as_ref().map(|x| x.sign), Some(Sign::Applied | Sign::Saved)));
    // A slider moved: its fill eases from where it was to where it is, never past it.
    let t = t + ms(4000);
    sh.take(scene(12, 7), t, || None);
    sh.pressed = RIGHT;
    sh.take(changed(scene(12, 7)), t + ms(600), || None);
    let m = sh.motion.as_ref().unwrap();
    let mut last = 0.4;
    for at in [10, 30, 60, 100, 200] {
        let fill = pose_at(m, t + ms(600 + at)).knob.expect("the slider's fill").1;
        assert!(fill >= last && fill <= 0.9, "{at} ms: {fill} after {last}");
        last = fill;
    }
    assert!(last > 0.85, "{last}");
    // A value that changes by itself (the Performance page's figures, once a second): the
    // picture follows, and nothing flashes, slides or is announced.
    let t = t + ms(8000);
    sh.take(scene(12, 4), t, || None);
    for at in [3000, 3500, 4000] {
        sh.motion.as_mut().unwrap().tick(t + ms(at));
    }
    sh.take(changed(scene(12, 4)), t + ms(4000), || None);
    let m = sh.motion.as_ref().unwrap();
    assert!(m.pulse.is_none() && m.knob.is_none() && m.toast.is_none() && m.arrow.is_none() && m.bump.is_none());
}

/// The search open with `text` typed and `rows` of the page found.
fn searching(text: &str, rows: usize) -> Scene {
    let mut s = scene(12, 1);
    s.view.lines.clear();
    if rows > 0 {
        s.view.lines.push(SideLine::Heading("GRAPHICS".into()));
        s.view.lines.extend((0..rows).map(|i| row(&format!("Upscaling sharpness {i}"), "Balanced", &["Quality", "Balanced", "Performance"], Control::Choice)));
    }
    s.marks = s.view.lines.iter().map(|l| if matches!(l, SideLine::Row { .. }) { Mark::Live } else { Mark::None }).collect();
    s.view.picked = usize::from(rows > 0);
    s.view.scroll = draw::scroll_of(&s.view);
    s.find = Some(Find {
        text: text.into(),
        hint: "Type to search every page".into(),
        count: match rows {
            _ if text.is_empty() => "Any setting, by its name".into(),
            0 => "Nothing found".into(),
            _ => format!("Found: {rows}"),
        },
        none: rows == 0 && !text.is_empty(),
        words: text.to_lowercase().split_whitespace().map(str::to_owned).collect(),
    });
    s.tools.clear();
    s
}

/// Three changes waiting for a restart, said over the keys with the two answers.
fn restarting(mut s: Scene) -> Scene {
    s.waiting = Some(Waiting { text: "Waiting for a restart: 3".into(), now: "RESTART NOW".into(), later: "LATER".into() });
    s
}

#[test]
fn the_toast_has_a_sign_for_each_outcome_and_can_be_clicked_to_undo() {
    if !canvas::ready() {
        return;
    }
    let (w, h) = (1920, 1080);
    let (mut sh, mut on, t) = opened(scene(12, 1), w, h);
    let mut say = |sh: &mut Sheet, sign: Sign, text: &str, undo: bool, t: Instant| {
        sh.said = Some((sign, text.to_owned()));
        sh.undo = undo;
        sh.take(scene(12, 1), t, || None);
        painted(sh, t);
        present(sh, &mut on, w, h, t + ms(600));
        let toast = sh.motion.as_ref().unwrap().toast.as_ref().expect("a toast");
        (toast.sign, toast.text.clone(), toast.undo.clone())
    };
    assert_eq!(say(&mut sh, Sign::Applied, "Settings changed: 4", true, t), (Sign::Applied, "Settings changed: 4".into(), Some("Undo".into())));
    assert_eq!(say(&mut sh, Sign::Undone, "Undone: Upscaling quality", false, t + ms(1000)), (Sign::Undone, "Undone: Upscaling quality".into(), None));
    let refused = say(&mut sh, Sign::Refused, "Cannot be changed here", true, t + ms(2000));
    assert_eq!((refused.0, refused.2), (Sign::Refused, None), "nothing changed: nothing to take back");
}

#[test]
fn two_more_rows_still_lay_out_scroll_and_take_clicks() {
    if !canvas::ready() {
        return;
    }
    // Rows are whatever the menu's tables hold: nothing here counts them. A page with two
    // rows more is two rows longer, scrolls to its last row and is clicked where it is.
    for n in [9, 11, 16, 18] {
        let s = scene(n, n - 1);
        let v = &s.view;
        let (ys, end) = draw::tops(&v.lines);
        assert_eq!(ys.len(), n + 2, "{n} rows and two headings");
        let (two, _) = draw::tops(&scene(n + 2, 0).view.lines);
        assert_eq!(two.len(), ys.len() + 2);
        let scroll = draw::scroll_of(v);
        let last = ys[v.picked];
        if end > LIST_BOTTOM {
            assert!((last.1 - scroll - LIST_BOTTOM).abs() < 0.01, "{n}: the last row stands at the list's end");
        } else {
            assert_eq!(scroll, 0.0, "{n}: all of it shows");
        }
        for (w, h) in [(1920, 1080), (1366, 768)] {
            let g = Geo::of(w, h, v);
            let hits = draw::hits_of(g, &s);
            let (r, _) = hits.rows.iter().find(|(_, i)| *i == v.picked).expect("the last row can be clicked");
            assert!(r.y1 <= LIST_BOTTOM * g.k + 0.5 && r.y0 >= LIST_TOP * g.k - 0.5);
            // Every row that shows whole is there once; none of them outside the list.
            let shown = ys
                .iter()
                .zip(&v.lines)
                .filter(|(y, l)| matches!(l, SideLine::Row { .. }) && (y.1 - scroll).min(LIST_BOTTOM) - (y.0 - scroll).max(LIST_TOP) >= (y.1 - y.0) * draw::SHOWS)
                .count();
            assert_eq!(hits.rows.len(), shown, "{n} at {w}x{h}");
            checked(&s, w, h, &if w == 1920 && n >= 16 { format!("rows-{n}") } else { String::new() });
        }
    }
}

/// `scene` painted at rest for an output `w` x `h`: everything a mouse can go to has something
/// painted in it and is found at its own middle, and the picked row's target is what the focus
/// outline stands round. Written as a picture where `MUD_MENU_SHOT` names a folder.
pub(super) fn checked(scene: &Scene, w: u32, h: u32, name: &str) {
    if !canvas::ready() {
        return;
    }
    let v = &scene.view;
    let g = Geo::of(w, h, v);
    let (pw, ph) = g.size();
    let ground = draw::ground(g, v.see);
    let mut c = Canvas::new(pw, ph);
    draw::paint(&mut c, g, &ground.px, scene, &Pose::rest(scene));
    let hits = draw::hits_of(g, scene);
    let painted = |r: &Rect| {
        let (x0, y0) = ((r.x0.floor() as i32).max(0), (r.y0.floor() as i32).max(0));
        let (x1, y1) = ((r.x1.ceil() as i32).min(pw), (r.y1.ceil() as i32).min(ph));
        (y0..y1).flat_map(|y| (x0..x1).map(move |x| (y * pw + x) as usize)).filter(|&i| c.px[i] != ground.px[i]).count()
    };
    let at = |r: &Rect| hits.at((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
    if v.ask.is_some() {
        assert_eq!(hits.buttons.len(), 2, "{name}: a question has its two answers and nothing else");
        assert!(hits.rows.is_empty() && hits.tabs.is_empty() && hits.arrows.is_empty());
    }
    let ring = draw::ring_of(v).map(|x| x * g.k);
    let around = |r: &Rect| {
        let (x, y) = ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
        ring[0] < x && x < ring[2] && ring[1] < y && y < ring[3]
    };
    for (r, i) in &hits.tabs {
        assert!(painted(r) > 20, "{name}: page {i} has nothing painted in its target");
        assert_eq!(at(r), Hit::Tab(*i), "{name}");
        assert_eq!(around(r), v.in_pages && *i == v.page, "{name}: page {i} and the focus outline");
    }
    for (r, i) in &hits.rows {
        // (A figure's row with no figure yet is a dash and nothing else.)
        assert!(painted(r) > 4, "{name}: line {i} has nothing painted in its target");
        let hit = at(r);
        assert!(hit == Hit::Row(*i) || matches!(hit, Hit::Arrow { line, .. } if line == *i), "{name}: line {i} gives {hit:?}");
        assert!(r.y0 >= LIST_TOP * g.k - 0.5 && r.y1 <= LIST_BOTTOM * g.k + 0.5, "{name}: line {i} is clicked outside the list");
        assert_eq!(around(r), !v.in_pages && *i == v.picked, "{name}: line {i} and the focus outline");
    }
    for (r, line, right) in &hits.arrows {
        assert!(painted(r) > 4, "{name}: line {line}'s arrow has nothing painted in its target");
        assert_eq!(at(r), Hit::Arrow { line: *line, right: *right }, "{name}");
    }
    for (r, i) in &hits.buttons {
        assert!(painted(r) > 4, "{name}: button {i} has nothing painted in its target");
        assert_eq!(at(r), Hit::Button(*i), "{name}");
    }
    if v.ask.is_none() {
        assert!(!hits.tabs.is_empty() && hits.list.is_some(), "{name}");
        assert_eq!(hits.tabs.len(), v.pages.len(), "{name}: every page can be clicked");
    }
    if !name.is_empty() && folder().is_some() {
        let (sh, _, t) = opened(scene.clone(), w, h);
        Film::new(sh, w, h).shot(name, t);
    }
}

// ---------------------------------------------------------------- pictures

pub(super) fn folder() -> Option<std::path::PathBuf> {
    std::env::var_os("MUD_MENU_SHOT").map(Into::into)
}

/// Something like the game behind the menu: a sky, a sun, a row of houses with lit windows, a
/// road with its markings. Sharp edges everywhere, so that the glass can be judged.
fn city(w: u32, h: u32) -> Vec<Px> {
    let mut px = Vec::with_capacity((w * h) as usize);
    let (fw, fh) = (w as f32, h as f32);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x as f32 / fw * 16.0, y as f32 / fh * 9.0);
            let sun = (1.0 - ((u - 11.5).hypot(v - 2.6) / 2.6).min(1.0)).powi(2);
            let mut rgb = [96.0 + v * 26.0 + sun * 150.0, 132.0 + v * 14.0 + sun * 110.0, 196.0 - v * 12.0 + sun * 40.0];
            let house = u.floor();
            let top = 3.2 + ((house * 7.3).sin() * 1.4) + ((house * 2.1).cos() * 0.6);
            if v > top && v < 6.6 {
                let shade = 40.0 + (house * 3.7).sin().abs() * 36.0;
                rgb = [shade * 1.05, shade * 0.98, shade * 1.1];
                let (a, b) = ((u * 5.0).fract(), (v * 4.0).fract());
                let lit = ((u * 5.0).floor() * 12.9898 + (v * 4.0).floor() * 78.233).sin().abs();
                if a > 0.25 && a < 0.75 && b > 0.3 && b < 0.8 {
                    rgb = if lit > 0.55 { [236.0, 196.0, 120.0] } else { [70.0, 84.0, 110.0] };
                }
            } else if v >= 6.6 {
                let d = (v - 6.6) / 2.4;
                rgb = [58.0 + d * 24.0, 58.0 + d * 24.0, 64.0 + d * 26.0];
                let across = (u - 8.0) / (0.25 + d);
                if across.abs() < 0.12 && ((1.0 / (d + 0.08)) * 3.0).fract() > 0.45 {
                    rgb = [226.0, 214.0, 170.0];
                }
            }
            px.push([rgb[0].clamp(0.0, 255.0) as u8, rgb[1].clamp(0.0, 255.0) as u8, rgb[2].clamp(0.0, 255.0) as u8, 255]);
        }
    }
    px
}

/// A sheet whose presents are drawn over that picture by the stage itself, as in the engine, and
/// written out.
pub(super) struct Film {
    sheet: Mutex<(Sheet, Instant)>,
    card: Option<cmac_gpu::overlay::stage::proof::Proof>,
    behind: Vec<Px>,
    size: (u32, u32),
}

impl Staged for Film {
    fn step(&self, output: (u32, u32), fresh: [bool; SHEETS], put: Put) -> Option<Vec<Part>> {
        let mut held = self.sheet.lock().unwrap();
        let now = held.1;
        held.0.present(output, fresh, now, put)
    }
}

impl Film {
    pub(super) fn new(sheet: Sheet, w: u32, h: u32) -> Self {
        Self { sheet: Mutex::new((sheet, Instant::now())), card: cmac_gpu::overlay::stage::proof::Proof::new(), behind: city(w, h), size: (w, h) }
    }

    /// The present at `now`, with what was due painted before it: written as `name.bmp`.
    pub(super) fn shot(&mut self, name: &str, now: Instant) {
        {
            let held = self.sheet.get_mut().unwrap();
            held.1 = now;
            // (A test's painter is a slow build: its time must not hold back the next painting.)
            while painted_at_once(&mut held.0, now) {}
        }
        let Some(mut card) = self.card.take() else { return };
        let (w, h) = self.size;
        let px = card.present(self.size, &self.behind, (1.0, 1.0), self).unwrap_or_else(|| self.behind.clone());
        self.card = Some(card);
        let Some(dir) = folder() else { return };
        let mut out = Vec::with_capacity(54 + px.len() * 4);
        out.extend_from_slice(b"BM");
        for v in [54 + w * h * 4, 0, 54, 40, w, h.wrapping_neg(), 1 | 32 << 16, 0, w * h * 4, 2835, 2835, 0, 0] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend(px.iter().flat_map(|p| [p[2], p[1], p[0], 255]));
        let _ = std::fs::write(dir.join(format!("{name}.bmp")), out);
    }

    pub(super) fn sheet(&mut self) -> &mut Sheet {
        &mut self.sheet.get_mut().unwrap().0
    }
}

#[test]
fn the_sample_pages_take_clicks_where_they_are_painted() {
    let mut pad = scene(12, 5);
    pad.view.pad = true;
    pad.glyphs = Glyphs::Xbox;
    // (A pad has no such keys: the menu gives none.)
    pad.tools.clear();
    pad.view.foot_note = Some("Some changes apply when the game restarts.".into());
    if let SideLine::Row { pending, default, .. } = &mut pad.view.lines[4] {
        *pending = true;
        *default = true;
    }
    let mut ps = pad.clone();
    ps.glyphs = Glyphs::PlayStation;
    ps.view.choosing = Some(2);
    let mut pages = scene(12, 3);
    pages.view.in_pages = true;
    let mut ask = scene(12, 3);
    ask.view.ask = Some(Ask {
        title: "Restart the game?".into(),
        text: "These changes apply when the game starts again. Restart now, or keep playing and restart later.".into(),
        items: vec!["Ray tracing".into(), "Shader heap".into()],
        yes: "RESTART NOW".into(),
        no: "LATER".into(),
    });
    let mut large = scene(30, 29);
    large.view.text = 1.4;
    large.view.see = 60;
    let mut chinese = scene(12, 2);
    chinese.view.chinese = true;
    chinese.view.heading = "图形".into();
    chinese.view.help_title = "升采样质量".into();
    chinese.view.help_text = "升采样器生成画面的比例。质量保留最多细节，性能提供最多帧数。".into();
    if let SideLine::Row { label, .. } = &mut chinese.view.lines[3] {
        *label = "升采样质量".into();
    }
    let mut groups = scene(6, 1);
    groups.view.lines.insert(0, SideLine::Group { title: "Upscaling".into(), open: true, count: "6 settings".into() });
    groups.view.lines.push(SideLine::Group { title: "Ray tracing".into(), open: false, count: "9 settings".into() });
    groups.view.lines.push(SideLine::Graph { label: "Frame time".into(), value: "6.9 ms".into(), points: (0..60).map(|i| 5.0 + (i % 7) as f32).collect() });
    groups.marks = vec![Mark::Live; groups.view.lines.len()];
    groups.view.picked = groups.view.lines.len() - 2;
    // The search: its field, what it found with the letters marked, nothing found, nothing typed.
    for (name, s) in [("find", searching("up sharp", 7)), ("find-none", searching("zebra", 0)), ("find-empty", searching("", 0))] {
        checked(&s, 1920, 1080, &format!("sample-{name}"));
        checked(&s, 1280, 720, "");
    }
    // What waits for a restart, and its two answers.
    let s = restarting(scene(12, 1));
    let g = Geo::of(1920, 1080, &s.view);
    let hits = draw::hits_of(g, &s);
    for button in [RESTART_NOW, RESTART_LATER, FIND, OPEN_ALL] {
        assert!(hits.buttons.iter().any(|b| b.1 == button), "{button}");
    }
    checked(&s, 1920, 1080, "sample-waiting");
    checked(&s, 1280, 720, "");
    for (name, s) in [("keys", scene(12, 1)), ("xbox", pad), ("playstation", ps), ("pages", pages), ("ask", ask), ("large", large), ("chinese", chinese), ("groups", groups)] {
        for (w, h) in [(1920, 1080), (1280, 720), (3440, 1440)] {
            // (A picture of each at 1080p; the other sizes are only checked.)
            checked(&s, w, h, &if w == 1920 { format!("sample-{name}") } else { String::new() });
        }
    }
}

#[test]
fn paint_times() {
    if !canvas::ready() {
        return;
    }
    let time = |f: &mut dyn FnMut()| {
        let began = Instant::now();
        f();
        began.elapsed().as_secs_f64() * 1000.0
    };
    let most = |v: &[f64]| v.iter().copied().fold(0.0, f64::max);
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
    for (w, h) in [(1920, 1080), (2560, 1440), (3840, 2160)] {
        let (mut sh, mut on, t) = opened(scene(26, 2), w, h);
        let paint = |sh: &mut Sheet, now: Instant| time(&mut || {
            painted(sh, now);
        });
        // The canvas painted whole, as at an opening (the ground is kept) and with it.
        let whole = (1..=5u64)
            .map(|i| {
                sh.painted = None;
                paint(&mut sh, t + ms(100 * i))
            })
            .fold(f64::MAX, f64::min);
        sh.face.ground = None;
        let first = paint(&mut sh, t + ms(600));
        // A step down: what the painter does for a key press.
        let steps: Vec<f64> = (0..6u64)
            .map(|i| {
                sh.pressed = crate::settings::DOWN;
                sh.take(scene(26, 3 + i as usize), t + ms(1000 + 200 * i), || None);
                paint(&mut sh, t + ms(1000 + 200 * i))
            })
            .collect();
        // The list scrolling, the worst that moves painted; a key cap's light, the least.
        sh.take(scene(26, 25), t + ms(3000), || None);
        let scroll: Vec<f64> = (0..6u64).map(|i| paint(&mut sh, t + ms(3000 + 60 * i))).collect();
        sh.keys(crate::settings::DOWN, t + ms(5000));
        paint(&mut sh, t + ms(5000));
        sh.keys(0, t + ms(5100));
        let cap: Vec<f64> = (1..=3u64).map(|i| paint(&mut sh, t + ms(5100 + 34 * i))).collect();
        // The present's own share, at rest and on the way out: nothing is painted there.
        present(&mut sh, &mut on, w, h, t + ms(6000));
        let rest: Vec<f64> = (0..200u64).map(|i| time(&mut || drop(present(&mut sh, &mut on, w, h, t + ms(6000 + i))))).collect();
        sh.close(t + ms(7000));
        let away: Vec<f64> = (0..60u64).map(|i| time(&mut || drop(present(&mut sh, &mut on, w, h, t + ms(7000 + i))))).collect();
        println!(
            "paint time {w}x{h}: on the painter's thread: first {first:.2} ms, whole {whole:.2} ms, a step down mean {:.2} most {:.2} ms, scrolling mean {:.2} most {:.2} ms, a cap {:.2} ms; at a present: at rest mean {:.4} most {:.4} ms, moving mean {:.4} most {:.4} ms",
            mean(&steps),
            most(&steps),
            mean(&scroll),
            most(&scroll),
            mean(&cap),
            mean(&rest),
            most(&rest),
            mean(&away),
            most(&away),
        );
    }
}

/// The motion as pictures, a step at a time (written where `MUD_MENU_SHOT` names a folder).
#[test]
fn the_motion_in_pictures() {
    if !canvas::ready() || folder().is_none() {
        return;
    }
    use crate::settings::{DOWN, LEFT, NEXT_PAGE, RIGHT};
    let (w, h) = (1920, 1080);
    fn figures() -> Option<Live> {
        Some(Live { fps: 74, shown: Some(141), tenths: 135, top: 32.0, spike: 21.0, output: (1920, 1080) })
    }
    cmac_gpu::overlay::stage::proof::feed(&(0..200).map(|i| 13.0 + (i as f32 * 0.7).sin() * 1.6 + if i % 47 == 40 { 14.0 } else { 0.0 }).collect::<Vec<_>>());
    // The opening.
    let t0 = Instant::now();
    let mut sh = Sheet::new();
    sh.live_from = figures;
    sh.output = (w, h);
    let mut pages = scene(18, 1);
    pages.view.in_pages = true;
    sh.take(pages, t0, || None);
    let mut film = Film::new(sh, w, h);
    film.shot("step-open-000", t0);
    for at in [40, 80, 120, 160, 240] {
        film.shot(&format!("step-open-{at:03}"), t0 + ms(at));
    }
    film.shot("step-open-rest", t0 + ms(900));
    // Into the rows: the outline flies over, the details pull out from behind.
    let t = t0 + ms(2000);
    film.sheet().pressed = RIGHT;
    film.sheet().keys(RIGHT, t);
    film.sheet().take(scene(18, 1), t, || None);
    for at in [0, 30, 60, 100, 160] {
        film.shot(&format!("step-into-{at:03}"), t + ms(at));
    }
    film.sheet().keys(0, t + ms(170));
    film.shot("step-into-rest", t + ms(900));
    // Down held: its cap lit, the outline gliding.
    let t = t + ms(2000);
    film.sheet().pressed = DOWN;
    film.sheet().keys(DOWN, t);
    film.sheet().take(scene(18, 6), t, || None);
    for at in [30, 60, 100] {
        film.shot(&format!("step-glide-{at:03}"), t + ms(at));
    }
    film.sheet().keys(0, t + ms(130));
    // Right on a choice: the arrow pushed, the Right cap lit, the value's accent, the toast.
    let t = t + ms(2000);
    film.sheet().take(scene(18, 1), t, || None);
    film.shot("step-arrow-before", t + ms(600));
    let t = t + ms(1000);
    film.sheet().pressed = RIGHT;
    film.sheet().keys(RIGHT, t);
    film.sheet().take(changed(scene(18, 1)), t, || Some(58.0));
    for at in [0, 40, 80, 120] {
        film.shot(&format!("step-arrow-{at:03}"), t + ms(at));
    }
    film.sheet().keys(0, t + ms(130));
    // A second on: the frame rate's change beside the toast.
    film.sheet().motion.as_mut().unwrap().toast.as_mut().unwrap().fps = Some(4);
    film.shot("step-toast-fps", t + ms(1100));
    // Left on a row with one value: nothing changes, the row is nudged.
    let t = t + ms(5000);
    film.sheet().take(scene(18, 2), t, || None);
    let t = t + ms(1000);
    film.sheet().pressed = LEFT;
    film.sheet().keys(LEFT, t);
    film.sheet().take(scene(18, 2), t, || None);
    film.shot("step-bump-040", t + ms(40));
    film.sheet().keys(0, t + ms(130));
    // A switch: the knob slides, the row says "Restart required" as it changes.
    let t = t + ms(2000);
    let mut switch = scene(18, 4);
    switch.marks[switch.view.picked] = Mark::Restart;
    film.sheet().take(switch.clone(), t, || None);
    let t = t + ms(1000);
    let mut flipped = changed(switch);
    if let SideLine::Row { pending, .. } = &mut flipped.view.lines[flipped.view.picked] {
        *pending = true;
    }
    flipped.view.foot_note = Some("Some changes apply when the game restarts.".into());
    film.sheet().pressed = crate::settings::CONFIRM;
    film.sheet().take(flipped, t, || None);
    for at in [40, 80, 400] {
        film.shot(&format!("step-switch-{at:03}"), t + ms(at));
    }
    // Taken back, and refused: each with its own sign, the refused row shaken.
    let mut t = t;
    for (sign, text, undo, name) in [
        (Sign::Applied, "Settings changed: 4", true, "applied-undo"),
        (Sign::Undone, "Undone: Upscaling quality", false, "undone"),
        (Sign::Refused, "Cannot be changed here", false, "refused"),
    ] {
        t += ms(6000);
        film.sheet().said = Some((sign, text.into()));
        film.sheet().undo = undo;
        film.sheet().take(restarting(scene(18, 5)), t, || None);
        film.shot(&format!("step-toast-{name}-060"), t + ms(60));
        film.shot(&format!("step-toast-{name}"), t + ms(500));
    }
    // Another page: its rows come in one after the other, the marker slides.
    let t = t + ms(5000);
    let mut next = scene(9, 0);
    next.view.page = 2;
    next.view.heading = "Controls".into();
    film.sheet().pressed = NEXT_PAGE;
    film.sheet().keys(NEXT_PAGE, t);
    film.sheet().take(next, t, || None);
    for at in [0, 40, 80, 140, 220] {
        film.shot(&format!("step-page-{at:03}"), t + ms(at));
    }
    film.sheet().keys(0, t + ms(150));
    // The pointer over a row.
    let row = film.sheet().hits.rows[4].0;
    film.sheet().pointer = Some((row.x0 + 200.0, row.y0 + 20.0));
    film.shot("step-hover-000", t + ms(900));
    film.shot("step-hover", t + ms(1100));
    // The closing: the details go behind first, then the drawer out of the edge.
    let t = t + ms(2000);
    film.sheet().close(t);
    for at in [0, 40, 80, 120, 180] {
        film.shot(&format!("step-close-{at:03}"), t + ms(at));
    }
    // The other two places.
    for (side, name) in [(Side::Left, "left"), (Side::Centre, "centre")] {
        let mut s = scene(18, 5);
        s.side = side;
        let (mut sh, _, t) = opened(s, w, h);
        sh.live_from = figures;
        let mut film = Film::new(sh, w, h);
        film.shot(&format!("side-{name}"), t + ms(400));
    }
}