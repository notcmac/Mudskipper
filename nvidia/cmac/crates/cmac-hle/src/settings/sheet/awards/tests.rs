//! How the achievements' page behaves in the menu: what each press and click does, how it comes in
//! over the menu's drawer and goes back, that a part painted again is the whole painted again,
//! that what a mouse can press is where it is painted, and pictures of all of it where
//! `MUD_MENU_SHOT` names a folder (as the menu's own tests, `super::super::tests`).

use mudskipper_menu::achievements::sample;

use cmac_gpu::overlay::stage::{Pane, Part, Piece};

use super::super::parts::{MEDAL, MENU, PAGE};
use super::super::tests::{Film, Screen, folder, ms, opened, outline, painted, present, same, scene};
use super::super::{Plan, Scene, Sheet};
use super::*;
use crate::achievements::live::News;

fn made(store: Store, now: Instant) -> Book {
    let mut b = Book::new(store, now);
    b.refresh(now);
    b
}

fn picked(b: &Book) -> u32 {
    b.picked_id().unwrap()
}

const USUAL: Look = Look { see: 6, text: 1.0, chinese: false, glyphs: Glyphs::Keys };

/// The menu's page the achievements were opened from.
fn under(look: Look, side: Side) -> Scene {
    let mut s = scene(12, 1);
    s.side = side;
    (s.view.see, s.view.text, s.view.chinese, s.glyphs) = (look.see, look.text, look.chinese, look.glyphs);
    s
}

/// Everything due painted and presented until nothing moves any more: gives the time then.
fn settle(sh: &mut Sheet, on: &mut Screen, (w, h): (u32, u32), from: Instant) -> Instant {
    // (A slow build on a busy PC paints for so long that the next painting is seconds off: the last
    // look is late enough for any of them.)
    let last = from + ms(30_000);
    for now in (0..90).map(|i| from + ms(20 * i)).chain([last]) {
        while painted(sh, now) {}
        present(sh, on, w, h, now);
    }
    last
}

/// The menu with the achievements' page over it, `acts` pressed there, all at rest.
fn over(look: Look, side: Side, store: Store, acts: &[u32], size: (u32, u32)) -> (Sheet, Screen, Instant) {
    let (mut sh, mut on, t) = opened(under(look, side), size.0, size.1);
    let mut b = Book::new(store, t);
    b.look = look;
    b.refresh(t);
    sh.book = Some(b);
    press(&mut sh, acts, t);
    let t = settle(&mut sh, &mut on, size, t);
    (sh, on, t)
}

/// Presses `acts` on the page, one after the other, each shown.
fn press(sh: &mut Sheet, acts: &[u32], now: Instant) {
    for act in acts {
        let b = sh.book.as_mut().expect("the page");
        if b.press(*act, now) == Some(None) {
            b.open = false;
        }
        b.refresh(now);
        let s = sh.scene.as_deref().expect("a scene").clone();
        sh.take(s, now, || None);
    }
}

/// The pieces of picture `of` among a present's parts.
fn pieces(parts: &[Part], of: usize) -> Vec<Piece> {
    parts.iter().filter_map(|p| if let Part::Piece(p) = p { (p.of == of).then_some(*p) } else { None }).collect()
}

/// The glass behind the card.
fn card(parts: &[Part]) -> Option<Pane> {
    parts.iter().find_map(|p| if let Part::Pane(p) = p { Some(*p) } else { None })
}

#[test]
fn it_is_moved_through_filtered_and_ordered() {
    let now = Instant::now();
    let mut b = made(sample(), now);
    assert_eq!((b.list.len(), picked(&b)), (55, 1));
    // Down and up go round at the ends.
    b.press(UP, now);
    assert_eq!(b.picked, 54);
    b.press(DOWN, now);
    b.press(DOWN, now);
    assert_eq!(b.picked, 1);
    // The filters go round too, each list holding what it says.
    for f in [Filter::Unlocked, Filter::Started, Filter::Locked, Filter::All] {
        b.press(RIGHT, now);
        assert_eq!(b.filter, f);
        b.refresh(now);
        let v = b.view.as_ref().unwrap();
        assert_eq!(v.rows.len(), v.counts[v.filter]);
        assert!(!v.rows.is_empty());
        for l in v.rows.iter() {
            let ok = match f {
                Filter::All => true,
                Filter::Unlocked => l.percent == 100,
                Filter::Started => l.percent > 0 && l.percent < 100,
                Filter::Locked => l.percent < 100,
            };
            assert!(ok, "{f:?}: {l:?}");
        }
    }
    b.press(PREV_PAGE, now);
    assert_eq!(b.filter, Filter::Locked);
    b.press(NEXT_PAGE, now);
    // The order: the newest first puts the last unlocked one on top.
    b.press(RESET, now);
    assert_eq!((b.order, b.picked), (Order::Recent, 0));
    assert!(matches!(b.list[0].seen.how, How::Unlocked(_)), "{:?}", b.list[0]);
    for o in [Order::Nearest, Order::Score, Order::Game] {
        b.press(RESET, now);
        assert_eq!(b.order, o);
    }
    // The one picked shows whole wherever it is in the list, with its neighbours.
    for _ in 0..60 {
        b.press(DOWN, now);
        b.refresh(now);
        let [_, y0, _, y1] = draw::ring_of(b.view.as_ref().unwrap());
        assert!(y0 >= 114.0 && y1 <= 932.0, "{}: {y0} to {y1}", b.picked);
    }
}

/// What the page says of the whole: the metals add up, the nearest are under way and not the
/// crown, the latest are those with a date, newest first.
#[test]
fn the_whole_is_summed_up() {
    let b = made(sample(), Instant::now());
    let v = b.view.as_ref().unwrap();
    assert_eq!(v.tiers.iter().map(|t| t.1).sum::<usize>(), TABLE.len());
    assert_eq!(v.tiers.iter().map(|t| t.0).sum::<usize>(), v.totals.complete as usize);
    assert_eq!((v.near.len(), v.latest.len()), (NAMED, NAMED));
    assert!(v.near.iter().all(|l| l.id != shared::CROWN && l.percent > 0 && l.percent < 100), "{:?}", v.near);
    assert!(v.near.windows(2).all(|w| w[0].percent >= w[1].percent), "{:?}", v.near);
    let dates: Vec<u64> = v.latest.iter().filter_map(|l| if let How::Unlocked(at) = b.store.of(l.id).how { Some(at) } else { None }).collect();
    assert!(dates.len() == NAMED && dates.windows(2).all(|w| w[0] >= w[1]), "{dates:?}");
}

#[test]
fn one_is_opened_stepped_through_and_left() {
    let now = Instant::now();
    let mut b = made(sample(), now);
    b.press(DOWN, now);
    b.press(CONFIRM, now);
    assert_eq!((b.front, picked(&b)), (Front::Detail, 2));
    b.press(RIGHT, now);
    assert_eq!((b.front, picked(&b)), (Front::Detail, 3));
    b.press(UP, now);
    b.press(LEFT, now);
    assert_eq!(picked(&b), 1);
    // A secret one not yet complete stays covered until it is revealed, and covers again.
    let secret = b.list.iter().position(Row::covered).expect("the sample has a secret one");
    b.picked = secret;
    b.refresh(now);
    let covered = b.view.as_ref().unwrap().rows[secret].clone();
    assert!(covered.covered && covered.name == t("achievements.secret"));
    b.press(RESET, now);
    b.refresh(now);
    let open = b.view.as_ref().unwrap().rows[secret].clone();
    assert!(open.covered && open.name != covered.name && open.about != covered.about);
    b.press(CONFIRM, now);
    b.refresh(now);
    assert_eq!(b.view.as_ref().unwrap().rows[secret], covered);
    // Back: the list, where it was; back again: the menu.
    assert_eq!(b.press(BACK, now), None);
    assert_eq!((b.front, b.picked), (Front::List, secret));
    assert_eq!(b.press(BACK, now), Some(None));
}

#[test]
fn the_options_say_what_to_change() {
    let now = Instant::now();
    let mut b = made(sample(), now);
    assert_eq!(b.options, [true, true, false], "a pop-up and its sound, no notes, as in LARP More Better");
    b.press(RESET_ALL, now);
    assert_eq!(b.front, Front::Options(0));
    assert_eq!(b.press(CONFIRM, now), Some(Some((0, false))));
    b.press(UP, now);
    assert_eq!(b.press(RIGHT, now), Some(Some((2, true))));
    assert_eq!(b.press(LEFT, now), Some(Some((2, false))));
    // One that went over: its knob slides there.
    b.refresh(now);
    b.options[2] = true;
    b.refresh(now + ms(10));
    let knob = |b: &Book, at: Instant| b.moves.pose(at, [0.0; CAPS]).knob;
    let on_its_way = knob(&b, now + ms(40)).expect("a knob");
    assert!(on_its_way.0 == 2 && on_its_way.1 > 0.0 && on_its_way.1 < 1.0, "{on_its_way:?}");
    b.moves.tick(now + ms(2_000));
    assert_eq!(knob(&b, now + ms(2_000)), None);
    assert_eq!((b.press(BACK, now), b.front), (None, Front::List));
}

/// With nothing recorded there is a word, and no press does harm.
#[test]
fn an_empty_list_takes_every_press() {
    let now = Instant::now();
    let mut b = made(Store::default(), now);
    b.press(RIGHT, now);
    b.refresh(now);
    assert!(b.view.as_ref().unwrap().rows.is_empty(), "nothing is unlocked");
    for act in [UP, DOWN, CONFIRM, RESET, UP, DOWN, CONFIRM] {
        b.press(act, now);
        b.refresh(now);
        assert_eq!(b.front, Front::List);
    }
    // (All of them are listed, none recorded: nothing is near and nothing is the latest.)
    b.press(LEFT, now);
    b.refresh(now);
    let v = b.view.as_ref().unwrap();
    assert!(v.rows.len() == 55 && v.near.is_empty() && v.latest.is_empty());
}

/// No achievement and no option without its words: a key that is missing would be shown as is.
#[test]
fn everything_has_its_words() {
    for e in &TABLE {
        let (name, about) = words_of(e.id, false);
        assert!(!name.contains("achievement") && !about.contains("achievement."), "{}: {name}: {about}", e.id);
        assert_ne!(name, with_values("achievements.unknown", &[&e.id]), "{}", e.id);
    }
    assert!(words_of(shared::CROWN, false).0 != with_values("achievements.unknown", &[&shared::CROWN]));
    assert_eq!(words_of(777, false).0, with_values("achievements.unknown", &[&777]));
    let mut b = made(sample(), Instant::now());
    b.press(RESET_ALL, Instant::now());
    b.refresh(Instant::now());
    let v = b.view.unwrap();
    let said = format!("{:?} {:?} {:?}", v.words, v.options, v.buttons).to_lowercase();
    assert!(!said.contains("achievements."), "{said}");
}

/// The mouse: a click opens the one under it, a filter's name shows its list, the names at an
/// opened one's foot go on, those on the card open theirs, wherever the drawers stand; and a click
/// beside everything is a click on the game.
#[test]
fn a_click_opens_what_is_under_it() {
    if !canvas::ready() {
        return;
    }
    for side in [Side::Right, Side::Left, Side::Centre] {
        for size in [(1280, 720), (1920, 1080), (3440, 1440)] {
            let (mut sh, mut on, mut now) = over(USUAL, side, sample(), &[], size);
            let mut click = |sh: &mut Sheet, wanted: &dyn Fn(Hot) -> bool| {
                let b = sh.book.as_mut().unwrap();
                let (r, hot) = *b.hots.iter().find(|h| wanted(h.1)).unwrap_or_else(|| panic!("{side:?} {size:?}: it is not there"));
                assert!(r.x0 >= 0.0 && r.y0 >= 0.0 && r.x1 <= size.0 as f32 && r.y1 <= size.1 as f32, "{side:?} {size:?}: {hot:?} is off the output");
                let p = ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
                assert_eq!(b.at(p), Some(hot), "{side:?} {size:?}");
                assert!(b.drawers.iter().any(|d| d.contains(p.0, p.1)));
                b.click(hot, now);
                b.refresh(now);
                now = settle(sh, &mut on, size, now);
                hot
            };
            click(&mut sh, &|h| h == Hot::Row(3));
            let b = |sh: &Sheet| (sh.book.as_ref().unwrap().front, sh.book.as_ref().unwrap().picked);
            assert_eq!(b(&sh), (Front::Detail, 3));
            click(&mut sh, &|h| h == Hot::Step(true));
            assert_eq!(b(&sh), (Front::Detail, 4));
            // Another row while one is opened: that one in its place.
            click(&mut sh, &|h| h == Hot::Row(2));
            assert_eq!(b(&sh), (Front::Detail, 2));
            click(&mut sh, &|h| h == Hot::Filter(1));
            assert_eq!((b(&sh).0, sh.book.as_ref().unwrap().filter), (Front::List, Filter::Unlocked));
            // One that is under way is not in this list: it is found in all of them.
            let near = sh.book.as_ref().unwrap().view.as_ref().unwrap().near[0].id;
            click(&mut sh, &|h| h == Hot::Go(near));
            let book = sh.book.as_ref().unwrap();
            assert_eq!((book.front, book.filter, picked(book)), (Front::Detail, Filter::All, near));
            let game = (size.0 as f32 / 2.0, 2.0);
            assert!(book.at(game).is_none() && !book.drawers.iter().any(|d| d.contains(game.0, game.1)));
        }
    }
}

/// It slides in over the menu's drawer from the same edge, the card stays where it is and turns
/// into its own; Back takes it out the same way, and its memory goes with it.
#[test]
fn it_slides_in_over_the_menu_and_goes_back_the_same_way() {
    if !canvas::ready() {
        return;
    }
    let size = (1920, 1080);
    let (mut sh, mut on, t) = opened(under(USUAL, Side::Right), size.0, size.1);
    let before = present(&mut sh, &mut on, size.0, size.1, t).unwrap();
    let ring = outline(&before).unwrap().frame;
    let home = pieces(&before, MENU)[1].to;
    assert_eq!(home[0], 936.0);
    let mut b = Book::new(sample(), t);
    b.look = USUAL;
    b.refresh(t);
    sh.book = Some(b);
    // Not one frame of it is shown before its picture is there, and the menu stays till then.
    let parts = present(&mut sh, &mut on, size.0, size.1, t).unwrap();
    assert!(pieces(&parts, PAGE).is_empty() && !pieces(&parts, MENU).is_empty());
    while painted(&mut sh, t) {}
    let mut last = f32::MAX;
    for at in (0..700u64).step_by(4) {
        let now = t + ms(at);
        while painted(&mut sh, now) {}
        let parts = present(&mut sh, &mut on, size.0, size.1, now).unwrap();
        let drawer = card(&parts).expect("the card stays out all the way");
        assert_eq!((drawer.frame[0], drawer.frame[2], drawer.alpha), (520.0, 920.0, 1.0), "{at} ms");
        if let Some(page) = pieces(&parts, PAGE).iter().find(|p| p.from[0] == 0.0) {
            assert!(page.to[0] <= last && page.to[0] >= home[0], "{at} ms: {} after {last}", page.to[0]);
            assert!(at > 8 || page.to[0] > 1800.0, "it comes from beyond the edge");
            last = page.to[0];
        }
    }
    assert_eq!(last, home[0], "over the menu's own to the pixel");
    let t = t + ms(1_500);
    while painted(&mut sh, t) {}
    let parts = present(&mut sh, &mut on, size.0, size.1, t).unwrap();
    assert!(pieces(&parts, MENU).is_empty(), "what it covers is not drawn");
    assert_eq!(pieces(&parts, PAGE).len(), 2, "the page and its card");
    let on_row = outline(&parts).unwrap().frame;
    assert!(on_row.iter().all(|v| v.fract() == 0.0) && on_row[3] - on_row[1] == 62.0, "{on_row:?}");
    // Back.
    press(&mut sh, &[BACK], t);
    assert!(sh.paged().is_none());
    let mut last = 0.0;
    let mut gone = None;
    for at in (0..700u64).step_by(4) {
        let now = t + ms(at);
        while painted(&mut sh, now) {}
        let parts = present(&mut sh, &mut on, size.0, size.1, now).unwrap();
        assert!(at == 0 || !pieces(&parts, MENU).is_empty(), "{at} ms: the menu is there under it");
        match pieces(&parts, PAGE).iter().find(|p| p.from[0] == 0.0) {
            Some(page) => {
                assert!(page.to[0] >= last, "{at} ms: {} after {last}", page.to[0]);
                last = page.to[0];
            }
            None if gone.is_none() => gone = Some(at),
            None => {}
        }
    }
    let gone = gone.expect("it went");
    assert!((80..450).contains(&gone), "gone after {gone} ms");
    assert!(sh.book.is_none() && on.over[0].px.is_empty() && on.over[1].px.is_empty(), "its memory went with it");
    let after = present(&mut sh, &mut on, size.0, size.1, t + ms(1_500)).unwrap();
    assert_eq!(outline(&after).unwrap().frame, ring, "the menu as it was, on the row it was on");
    assert_eq!(after.len(), before.len());
}

/// An opened one: the card pulls out to its full width, the medal grows on it, and back again.
#[test]
fn the_card_pulls_out_for_an_opened_one() {
    if !canvas::ready() {
        return;
    }
    for (side, size) in [(Side::Right, (1920, 1080)), (Side::Left, (1920, 1080)), (Side::Centre, (1920, 1080)), (Side::Right, (1280, 720)), (Side::Right, (3440, 1440))] {
        let k = size.1 as f32 / 1080.0;
        let what = format!("{side:?} {size:?}");
        let (mut sh, mut on, t) = over(USUAL, side, sample(), &[RESET], size);
        let small = card(&present(&mut sh, &mut on, size.0, size.1, t).unwrap()).unwrap().frame;
        press(&mut sh, &[CONFIRM], t);
        let mut last = small[2] - small[0];
        let mut medal = 0.0;
        for at in (0..800u64).step_by(4) {
            let now = t + ms(at);
            while painted(&mut sh, now) {}
            let parts = present(&mut sh, &mut on, size.0, size.1, now).unwrap();
            let wide = card(&parts).unwrap().frame;
            assert!(wide[2] - wide[0] >= last, "{what}: it widens, {at} ms");
            last = wide[2] - wide[0];
            if let [m] = pieces(&parts, MEDAL)[..] {
                assert!(m.by >= medal && m.by <= 1.0, "{what}: the medal grows, {at} ms");
                medal = m.by;
                let mid = m.to[0] + (m.from[2] - m.from[0]) * m.by / 2.0;
                assert!((mid - (wide[0] + wide[2]) / 2.0).abs() <= 1.0, "{what}: in the card's middle, {at} ms");
            }
            // What lies on the card is as solid at every step, all over it, as the card at rest.
            for across in [0.01, 0.06, 0.14, 0.3, 0.5, 0.8, 0.93, 0.99] {
                let x = (wide[0] + across * (wide[2] - wide[0])).floor() + 0.5;
                let through: f32 = parts
                    .iter()
                    .filter_map(|p| if let Part::Piece(p) = p { Some(p) } else { None })
                    .filter(|p| p.of == PAGE && p.from[0] > 0.0 && x > p.clip[0].max(p.to[0]) && x < p.clip[2].min(p.to[0] + p.from[2] - p.from[0]))
                    .map(|p| 1.0 - p.alpha * 0.94)
                    .product();
                assert!((through - 0.06).abs() < 0.02, "{what}: {through} shows through at {across} of it, {at} ms");
            }
        }        assert_eq!(last, (720.0 * k).round(), "{what}");
        assert_eq!(medal, 1.0, "{what}");
        let parts = present(&mut sh, &mut on, size.0, size.1, t + ms(900)).unwrap();
        assert!(pieces(&parts, PAGE).iter().all(|p| p.alpha == 1.0 && p.to.iter().all(|v| v.fract() == 0.0)), "{what}: sharp at rest");
        // It leaves the output on no side.
        let wide = card(&parts).unwrap();
        assert!(wide.frame[0] >= 0.0 && wide.frame[2] <= size.0 as f32, "{what}: {:?}", wide.frame);
        // Stepping on: the next one's medal springs up in its place, the card stays.
        press(&mut sh, &[DOWN], t + ms(900));
        while painted(&mut sh, t + ms(900)) {}
        let parts = present(&mut sh, &mut on, size.0, size.1, t + ms(904)).unwrap();
        assert!(pieces(&parts, MEDAL)[0].by < 0.95 && card(&parts).unwrap().frame == wide.frame, "{what}");
        // And back to the one beside the list.
        let t = settle(&mut sh, &mut on, size, t + ms(1_000));
        press(&mut sh, &[BACK], t);
        let t = settle(&mut sh, &mut on, size, t);
        let parts = present(&mut sh, &mut on, size.0, size.1, t + ms(20)).unwrap();
        assert_eq!(card(&parts).unwrap().frame, small, "{what}");
        assert!(pieces(&parts, MEDAL).is_empty(), "{what}");
    }
}

/// The medal of the one picked is painted once the list is at rest, not while it is gone through:
/// an opened one finds it ready, and its card sets off at once.
#[test]
fn the_medal_is_ready_before_one_is_opened() {
    if !canvas::ready() {
        return;
    }
    let size = (1280, 720);
    let (mut sh, mut on, t) = over(USUAL, Side::Right, sample(), &[], size);
    let mut struck = |sh: &mut Sheet, now: Instant| {
        let mut any = false;
        while let Plan::Paint(work) = sh.plan(now) {
            any |= matches!(work, Work::Medal(_));
            sh.done(work.paint());
        }
        present(sh, &mut on, size.0, size.1, now);
        any
    };
    let mut t = t + ms(1_000);
    struck(&mut sh, t);
    // Eleven rows down, a press each 90 ms: past locked ones and those done.
    for i in 0..11 {
        press(&mut sh, &[DOWN], t);
        for at in [0, 20, 40, 60, 80] {
            assert!(!struck(&mut sh, t + ms(at)), "step {i}: nothing is painted ahead while it goes on");
        }
        t += ms(90);
    }
    assert!(struck(&mut sh, t + ms(1_000)), "at rest: the medal");
    assert!(!struck(&mut sh, t + ms(1_100)), "once");
    // Opened: there is nothing left to wait for.
    let t = t + ms(1_200);
    press(&mut sh, &[CONFIRM], t);
    assert!(!struck(&mut sh, t), "it is there");
    let parts = present(&mut sh, &mut on, size.0, size.1, t + ms(16)).unwrap();
    assert_eq!(pieces(&parts, MEDAL).len(), 1, "the card is on its way with it");
}

/// F1 at a pop-up: the menu opens on that achievement, and nothing of the menu under it is seen
/// first. The menu closed over it: all of it goes as one.
#[test]
fn the_menu_opens_on_it_from_a_pop_up_and_closes_with_it() {
    if !canvas::ready() {
        return;
    }
    let (w, h) = (1920, 1080);
    let t = Instant::now();
    let (mut sh, mut on) = (Sheet::new(), Screen::default());
    let mut b = Book::new(sample(), t);
    b.look = USUAL;
    b.sort(Some(19));
    b.open_one(t);
    b.refresh(t);
    sh.book = Some(b);
    sh.take(under(USUAL, Side::Right), t, || None);
    let mut shown = 0;
    for at in (0..1_200u64).step_by(4) {
        let now = t + ms(at);
        let parts = present(&mut sh, &mut on, w, h, now).unwrap();
        // (One painting between two presents, as a slow painter would.)
        painted(&mut sh, now);
        if parts.is_empty() {
            continue;
        }
        shown += 1;
        assert!(pieces(&parts, MENU).is_empty(), "{at} ms: the menu's own page is not seen");
        assert!(!pieces(&parts, PAGE).is_empty(), "{at} ms");
    }
    assert!(shown > 250, "{shown}");
    let t = t + ms(1_200);
    let parts = present(&mut sh, &mut on, w, h, t).unwrap();
    assert_eq!(card(&parts).unwrap().frame[2] - card(&parts).unwrap().frame[0], 720.0);
    assert!(sh.close(t));
    let mut last = 0.0;
    let mut gone = None;
    for at in (0..600u64).step_by(4) {
        let Some(parts) = present(&mut sh, &mut on, w, h, t + ms(at)) else {
            gone = Some(at);
            break;
        };
        assert!(pieces(&parts, MENU).is_empty(), "{at} ms");
        let page = pieces(&parts, PAGE).into_iter().find(|p| p.from[0] == 0.0).unwrap();
        assert!(page.to[0] >= last, "{at} ms");
        last = page.to[0];
    }
    assert!(gone.is_some_and(|g| (100..=500).contains(&g)), "{gone:?}");
    assert!(sh.book.is_none() && !sh.shown, "and it is not open at the next opening");
    // Left at once, before the menu's own picture was ever painted: it is waited for.
    let mut b = Book::new(sample(), t);
    b.look = USUAL;
    b.refresh(t);
    sh.book = Some(b);
    sh.take(under(USUAL, Side::Right), t, || None);
    painted(&mut sh, t);
    present(&mut sh, &mut on, w, h, t);
    press(&mut sh, &[BACK], t);
    let t = settle(&mut sh, &mut on, (w, h), t);
    let parts = present(&mut sh, &mut on, w, h, t + ms(20)).unwrap();
    assert!(sh.book.is_none() && pieces(&parts, MENU).len() == 2);
}

/// Where the menu cannot move, the page stays open as the sheet lets go of the overlay.
#[test]
fn it_stays_open_where_the_menu_is_shown_without_motion() {
    let t = Instant::now();
    let mut sh = Sheet::new();
    sh.book = Some(made(sample(), t));
    sh.gone();
    assert_eq!(sh.paged(), Some(false));
    // Its list is found again as it was left.
    let b = sh.book.as_mut().unwrap();
    b.press(RIGHT, t);
    b.press(RESET, t);
    assert!(!sh.close(t), "nothing is on the stage: the caller takes it away");
    assert!(sh.book.is_none() && sh.left == (Filter::Unlocked, Order::Recent));
}

/// While something moves only a part of the picture is painted again: it must be what the whole
/// painted again is, and the overlay must have it.
#[test]
fn a_part_painted_again_is_the_whole_painted_again() {
    if !canvas::ready() {
        return;
    }
    let size = (1280, 720);
    let (mut sh, mut on, t) = over(USUAL, Side::Right, sample(), &[], size);
    let mut now = t;
    let turns = [
        DOWN, DOWN, UP, RIGHT, RIGHT, DOWN, RESET, RESET, CONFIRM, DOWN, RIGHT, CONFIRM, BACK, LEFT, RESET_ALL, DOWN, BACK, LEFT, CONFIRM, RESET, UP, BACK, UP,
    ];
    for (n, act) in turns.into_iter().enumerate() {
        now += ms(900);
        sh.keys(act, now);
        press(&mut sh, &[act], now);
        for (i, later) in [0, 17, 34, 51, 85, 119, 170, 300, 560].into_iter().enumerate() {
            let now = now + ms(later);
            if i == 2 {
                sh.keys(0, now);
            }
            while painted(&mut sh, now) {}
            let what = format!("press {n} after {later} ms");
            let b = sh.book.as_ref().unwrap();
            let (view, pose, g) = b.painted.as_ref().unwrap();
            let have = b.face.canvas.as_ref().unwrap();
            let mut again = Canvas::new(have.w, have.h);
            // (The card that is not in front goes as it was: only the one in front is compared.)
            again.px.clone_from(&have.px);
            draw::paint(&mut again, *g, &b.face.ground.as_ref().unwrap().1, view, pose);
            same(&have.px, &again.px, have.w as usize, &what);
            present(&mut sh, &mut on, size.0, size.1, now);
            same(&on.over[0].px, &sh.book.as_ref().unwrap().face.canvas.as_ref().unwrap().px, again.w as usize, &format!("{what}: what the overlay has"));
        }
    }
    // At rest nothing is painted or sent.
    let now = settle(&mut sh, &mut on, size, now + ms(1_000));
    let puts = on.puts + on.over.iter().map(|o| o.puts).sum::<usize>();
    for i in 0..40 {
        assert!(!painted(&mut sh, now + ms(i * 20)));
        present(&mut sh, &mut on, size.0, size.1, now + ms(i * 20));
    }
    assert_eq!(on.puts + on.over.iter().map(|o| o.puts).sum::<usize>(), puts);
}

/// The page at rest for an output of `size`: everything a mouse can press has something painted
/// in it and lies over nothing else; written as a picture `name`.
fn checked(name: &str, look: Look, side: Side, store: Store, acts: &[u32], size: (u32, u32)) {
    let (sh, _, t) = over(look, side, store, acts, size);
    let b = sh.book.as_ref().unwrap();
    let (view, _, g) = b.painted.as_ref().unwrap();
    let (px, ground, w) = (&b.face.canvas.as_ref().unwrap().px, &b.face.ground.as_ref().unwrap().1, b.face.canvas.as_ref().unwrap().w);
    let (main, on_card) = draw::hots(*g, view);
    let hots: Vec<(Rect, Hot)> = main.into_iter().chain(on_card).collect();
    assert!(hots.len() > 4, "{name}");
    for (r, hot) in &hots {
        assert!(r.x0 >= 0.0 && r.y0 >= 0.0 && r.x1 <= w as f32 && r.y1 <= g.size().1 as f32, "{name}: {hot:?} leaves the drawers");
        let mut there = 0;
        for y in r.y0 as i32..r.y1 as i32 {
            for x in r.x0 as i32..r.x1 as i32 {
                let i = (y * w + x) as usize;
                there += u32::from(px[i] != ground[i]);
            }
        }
        assert!(there > 20, "{name}: nothing is painted at {hot:?}");
    }
    for (i, (a, hot)) in hots.iter().enumerate() {
        for (b, other) in &hots[i + 1..] {
            let apart = a.x1 <= b.x0 || b.x1 <= a.x0 || a.y1 <= b.y0 || b.y1 <= a.y0;
            assert!(apart, "{name}: {hot:?} over {other:?}");
        }
    }
    if !name.is_empty() && folder().is_some() {
        Film::new(sh, size.0, size.1).shot(name, t);
    }
}

#[test]
fn the_pages_are_painted_where_they_are_pressed() {
    if !canvas::ready() {
        return;
    }
    let look = |glyphs, text, see| Look { see, text, chinese: false, glyphs };
    let usual = look(Glyphs::Keys, 1.0, 20);
    let pad = look(Glyphs::Xbox, 1.0, 20);
    let full = (1920, 1080);
    let take = |name: &str, look: Look, store: Store, acts: &[u32], size: (u32, u32)| checked(name, look, Side::Right, store, acts, size);
    take("book-list", usual, sample(), &[DOWN, DOWN], full);
    take("book-list-newest", usual, sample(), &[RESET], full);
    take("book-filter-unlocked", usual, sample(), &[RIGHT], full);
    take("book-filter-in-progress", pad, sample(), &[RIGHT, RIGHT, DOWN], full);
    take("book-filter-locked", usual, sample(), &[LEFT, DOWN], full);
    take("book-options", pad, sample(), &[RESET_ALL, DOWN], full);
    take("book-nothing", usual, Store::default(), &[RIGHT], full);
    take("book-nothing-all", usual, Store::default(), &[], full);
    take("book-opened-unlocked", usual, sample(), &[RESET, CONFIRM], full);
    take("book-opened-done-before", look(Glyphs::PlayStation, 1.0, 20), sample(), &[CONFIRM], full);
    take("book-opened-in-progress", usual, sample(), &[RIGHT, RIGHT, CONFIRM], full);
    take("book-opened-secret", usual, sample(), &[LEFT, CONFIRM], full);
    take("book-opened-king", usual, sample(), &[UP, CONFIRM], full);
    // Large text, solid and very clear, and small and wide outputs.
    take("book-list-large-text", look(Glyphs::Xbox, 1.4, 0), sample(), &[DOWN], full);
    take("book-opened-large-text", look(Glyphs::Xbox, 1.4, 0), sample(), &[RIGHT, RIGHT, CONFIRM], full);
    take("book-opened-king-large-text", look(Glyphs::Keys, 1.4, 0), sample(), &[UP, CONFIRM], full);
    take("book-options-large-text", look(Glyphs::Keys, 1.4, 0), sample(), &[RESET_ALL], full);
    take("book-list-clear", look(Glyphs::Keys, 1.0, 60), sample(), &[DOWN], full);
    take("book-list-720", usual, sample(), &[DOWN], (1280, 720));
    take("book-opened-720", usual, sample(), &[RESET, CONFIRM], (1280, 720));
    take("book-list-ultrawide", usual, sample(), &[DOWN], (3440, 1440));
    take("book-opened-ultrawide", usual, sample(), &[RESET, CONFIRM], (3440, 1440));
    for (side, name) in [(Side::Left, "left"), (Side::Centre, "centre")] {
        checked(&format!("book-list-{name}"), usual, side, sample(), &[DOWN], full);
        checked(&format!("book-opened-{name}"), usual, side, sample(), &[RESET, CONFIRM], full);
    }
}

/// The page's way in and out, an opened one's, a step and an option, as pictures (written where
/// `MUD_MENU_SHOT` names a folder).
#[test]
fn its_motion_in_pictures() {
    if !canvas::ready() || folder().is_none() {
        return;
    }
    let (w, h) = (1920, 1080);
    let look = Look { see: 20, ..USUAL };
    let (sh, _, t) = opened(under(look, Side::Right), w, h);
    let mut film = Film::new(sh, w, h);
    film.shot("book-0-menu", t);
    let mut b = Book::new(sample(), t);
    b.look = look;
    b.refresh(t);
    film.sheet().book = Some(b);
    for at in [0, 40, 80, 120, 170, 240, 340] {
        film.shot(&format!("book-1-in-{at:03}"), t + ms(at));
    }
    film.shot("book-1-in-rest", t + ms(1_500));
    let mut t = t + ms(2_000);
    let acts = [("2-filter", RIGHT), ("3-open", CONFIRM), ("4-next", DOWN), ("5-close", BACK), ("6-options", RESET_ALL)];
    for (name, act) in acts {
        film.sheet().keys(act, t);
        press(film.sheet(), &[act], t);
        for at in [0, 40, 80, 140, 220, 400] {
            if at == 140 {
                film.sheet().keys(0, t + ms(at));
            }
            film.shot(&format!("book-{name}-{at:03}"), t + ms(at));
        }
        film.shot(&format!("book-{name}-rest"), t + ms(1_600));
        t += ms(2_500);
    }
    // An option switched: its knob slides, the pill says that it applied.
    {
        let sh = film.sheet();
        let b = sh.book.as_mut().unwrap();
        b.options[0] = false;
        b.refresh(t);
        sh.said = Some((Sign::Applied, "Applied live".into()));
        let s = sh.scene.as_deref().unwrap().clone();
        sh.take(s, t, || None);
    }
    for at in [40, 80, 160, 600] {
        film.shot(&format!("book-7-switch-{at:03}"), t + ms(at));
    }
    let t = t + ms(6_000);
    // A pointer over a row, then back to the menu.
    press(film.sheet(), &[BACK], t);
    let row = *film.sheet().book.as_ref().unwrap().hots.iter().find(|h| h.1 == Hot::Row(4)).map(|h| &h.0).unwrap();
    film.sheet().pointer = Some((row.x0 + 200.0, row.y0 + 20.0));
    film.shot("book-8-hover-000", t + ms(1_000));
    film.shot("book-8-hover", t + ms(1_200));
    film.sheet().pointer = None;
    let t = t + ms(2_000);
    press(film.sheet(), &[BACK], t);
    for at in [0, 40, 80, 120, 180] {
        film.shot(&format!("book-9-back-{at:03}"), t + ms(at));
    }
    film.shot("book-9-back-rest", t + ms(1_000));
}

/// The page as one picture without motion: the same drawers, everything pressed where it is.
#[test]
fn without_motion_it_is_one_picture() {
    if !canvas::ready() {
        return;
    }
    let now = Instant::now();
    for (act, name) in [(DOWN, "book-plain-list"), (CONFIRM, "book-plain-opened"), (RESET_ALL, "book-plain-options")] {
        for (w, h) in [(1920, 1080), (1280, 720)] {
            let mut b = Book::new(sample(), now);
            b.look = USUAL;
            b.press(RESET, now);
            b.press(act, now);
            b.refresh(now);
            let view = b.view.as_ref().unwrap();
            let ((pw, ph), px, hots) = draw::plain(w, h, view);
            // (The row picked is outlined and the filter marked: no stage does it here.)
            let (k, ring, bar) = (view.geo(w, h).k, draw::ring_of(view), draw::marker(view.filter as f32).1);
            for (what, b) in [("the outline", ring), ("the marker", bar)] {
                let p = px[((b[1] + b[3]) / 2.0 * k) as usize * pw as usize + (b[0] * k + 1.0) as usize];
                let strong = if act == RESET_ALL && what == "the outline" { 20 } else { 80 };
                assert!(p[0] > p[1] + strong, "{name}: {what} on {w}x{h} is {p:?}");
            }
            assert!(pw <= w && ph <= h && px.len() == (pw * ph) as usize, "{name}: {pw}x{ph} on {w}x{h}");
            for (r, hot) in &hots {
                assert!(r.x0 >= 0.0 && r.x1 <= pw as f32 && r.y1 <= ph as f32, "{name}: {hot:?}");
                let i = ((r.y0 + r.y1) / 2.0) as usize * pw as usize + ((r.x0 + r.x1) / 2.0) as usize;
                assert!(px[i][3] > 200, "{name}: {hot:?} is on a drawer");
            }
            if w == 1920 {
                shot(name, w, h, (pw, ph), ((w - pw) / 2, (h - ph) / 2), &px);
            }
        }
    }
}

fn shot(name: &str, w: u32, h: u32, size: (u32, u32), at: (u32, u32), px: &[Px]) {
    let Some(dir) = folder() else { return };
    let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
    for y in 0..h {
        for x in 0..w {
            let stripe = if ((x + 2 * y) / 64) % 2 == 0 { 14 } else { 0 };
            let mut rgb = [60 + stripe + x * 50 / w, 96 + stripe + y * 40 / h, 150 + stripe - y * 60 / h];
            if x >= at.0 && x < at.0 + size.0 && y >= at.1 && y < at.1 + size.1 {
                let p = px[((y - at.1) * size.0 + (x - at.0)) as usize];
                let a = u32::from(p[3]);
                for i in 0..3 {
                    rgb[i] = (rgb[i] * (255 - a) + u32::from(p[i]) * a) / 255;
                }
            }
            out.extend_from_slice(&[rgb[0] as u8, rgb[1] as u8, rgb[2] as u8]);
        }
    }
    let _ = std::fs::write(dir.join(format!("{name}.ppm")), out);
}

/// The same pages in every language. Not run with the others: the display language is one for the
/// whole test process. Run it alone: `cargo test -p cmac-hle --lib the_browser_in_every_language
/// -- --ignored`.
#[test]
#[ignore = "changes the display language of the whole test process: run it alone"]
fn the_browser_in_every_language() {
    if !canvas::ready() {
        return;
    }
    for tag in ["en", "de", "es", "fr", "pl", "pt-BR", "tr", "zh-CN", "zh-TW"] {
        cmac_core::i18n::set_language(Some(tag));
        for (name, acts) in [("list", &[DOWN][..]), ("options", &[RESET_ALL]), ("before", &[CONFIRM]), ("unlocked", &[RESET, CONFIRM]), ("king", &[UP, CONFIRM])] {
            let look = Look { chinese: tag.starts_with("zh"), see: 20, ..USUAL };
            checked(&format!("language-{tag}-{name}"), look, Side::Right, sample(), acts, (1920, 1080));
        }
        let (w, h) = (1920, 1080);
        let t = toast::said(News::Unlocked(19), &sample(), true);
        let (tw, th, px) = draw::toast(w, h, &t, toast::at(ms(2_500), None, true).unwrap());
        shot(&format!("language-{tag}-popup"), w, h, (tw, th), (w - tw - 24, h - th - 24), &px);
    }
    cmac_core::i18n::set_language(None);
}

/// The pop-up, a step at a time, where it stands on the output.
#[test]
fn the_pop_up_in_pictures() {
    if !canvas::ready() {
        return;
    }
    let (w, h) = (1920u32, 1080u32);
    let store = sample();
    let put = |name: &str, news: News, key: bool, after: u64, leaves: Option<u64>| {
        let said = toast::said(news, &store, key);
        let at = toast::at(ms(after), leaves.map(ms), true).unwrap();
        let (tw, th, px) = draw::toast(w, h, &said, at);
        assert_eq!(px.len(), (tw * th) as usize);
        assert!(px.iter().any(|p| p[3] > 200) == (after > 100), "{name}");
        // (Its own place: `overlay::toast_achievement::at`, a corner's inset of 24.)
        shot(name, w, h, (tw, th), (w - tw - 24, h - th - 24), &px);
        if let Some(dir) = folder().filter(|_| name == "popup-6-at-2500ms") {
            // (For the picture of it beside F3's card: `cmac-gpu`'s `it_beside_f3s_card_in_pictures`.)
            let raw: Vec<u8> = tw.to_le_bytes().into_iter().chain(th.to_le_bytes()).chain(px.iter().flatten().copied()).collect();
            let _ = std::fs::write(dir.join("popup.px"), raw);
        }
    };
    for (n, after) in [60, 170, 260, 380, 700, 900, 2_500].into_iter().enumerate() {
        put(&format!("popup-{n}-at-{after}ms"), News::Unlocked(19), true, after, None);
    }
    put("popup-8-rolls-up", News::Unlocked(19), true, 4_700, Some(150));
    put("popup-gold-pad", News::Unlocked(12), false, 2_500, None);
    put("popup-king", News::Unlocked(shared::CROWN), true, 2_500, None);
    put("popup-note", News::Step { id: 41, done: 13, steps: 52 }, true, 2_500, None);
}

/// How long the painter takes: printed, for the notes (`--nocapture`).
#[test]
fn paint_times() {
    if !canvas::ready() {
        return;
    }
    for size in [(1920, 1080), (2560, 1440), (3840, 2160)] {
        let (mut sh, mut on, t) = opened(under(USUAL, Side::Right), size.0, size.1);
        let mut b = Book::new(sample(), t);
        b.look = USUAL;
        b.refresh(t);
        sh.book = Some(b);
        let mut all = |sh: &mut Sheet, now: Instant| {
            let from = Instant::now();
            while painted(sh, now) {}
            let took = from.elapsed();
            present(sh, &mut on, size.0, size.1, now);
            took
        };
        let first = all(&mut sh, t);
        let moving = all(&mut sh, t + ms(200));
        let t = settle(&mut sh, &mut Screen::default(), size, t + ms(300)) + ms(1_000);
        press(&mut sh, &[DOWN], t);
        let step = all(&mut sh, t);
        let ahead = all(&mut sh, t + ms(500));
        press(&mut sh, &[CONFIRM], t + ms(600));
        let open = all(&mut sh, t + ms(600));
        press(&mut sh, &[DOWN], t + ms(2_000));
        let next = all(&mut sh, t + ms(2_000));
        let shine = all(&mut sh, t + ms(2_500));
        let from = Instant::now();
        let said = toast::said(News::Unlocked(19), &sample(), true);
        draw::toast(size.0, size.1, &said, toast::at(ms(2_500), None, true).unwrap());
        println!(
            "achievements {}x{}: the first picture {first:.2?}, rows coming in {moving:.2?}, a step {step:.2?}, its medal ahead {ahead:.2?}, it opened {open:.2?}, the next one {next:.2?}, its light {shine:.2?}; the pop-up's first {:.2?}",
            size.0,
            size.1,
            from.elapsed()
        );
    }
}
