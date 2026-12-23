//! The achievements in the F1 menu: a page of it to move through, filter, order and open one of
//! them in (2026-12-22, the owner: "make the achievements like I can browse through them and
//! click into them"), and what a pop-up says ([`toast`]).
//!
//! The page is a drawer that slides in from the output's edge over the menu's own, as that one
//! came in, and goes back the same way at Esc or B; the menu's second drawer beside it shows the
//! one picked, and pulls further out for one that is opened. It is a part of the sheet
//! ([`super::Sheet`]), under its lock and painted by its painter: a [`Book`] is what it says,
//! what has the keys in it and what moves; where its parts stand is `super::parts`'s. The menu's
//! keys, pad and mouse reach it first while it is open ([`act_on`], [`mouse`], called by
//! `super::super::menu`).

mod chime;
mod toast;

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cmac_core::i18n::{format as with_values, text as t};
use mudskipper_menu::achievements::{self as shared, Filter, How, Order, Row, Store, TABLE, Tier};
use mudskipper_menu::badge::Kind;
use mudskipper_menu::input::Rect;

use super::super::{BACK, CONFIRM, DOWN, LEFT, NEXT_PAGE, PREV_PAGE, RESET, RESET_ALL, RIGHT, State, UP};
use super::super::{look, menu};
use super::anim::{self, Spring};
use super::canvas::{self, Area, Canvas, Px};
use super::draw::awards::{self as draw, Front, Hot, Line, Medal, Pose, Status, View, Words};
use super::draw::{CAPS, Cascade, Geo, Glyphs, Side};
use super::surface::Surface;
use super::{NOWHERE, Sign, Work, lead, place, sheet, sooner};

pub(crate) use toast::announce;

/// The options' keys in the menu's own file, whether each is on when nothing is set (as
/// LARP More Better v0.8.1 has them), and their words' key.
const OPTIONS: [(&str, bool, &str); 3] =
    [("achievement_popup", true, "popup"), ("achievement_sound", true, "sound"), ("achievement_notes", false, "notes")];

/// The bars and rings fill for this long, and the light passes over an opened medal in this.
const FILL: Duration = Duration::from_millis(620);
const SHINE_AFTER: Duration = Duration::from_millis(220);
const SHINE: Duration = Duration::from_millis(850);
/// The words of another one stepped to come in over this.
const COME: Duration = Duration::from_millis(170);
/// How large a medal is as it is stepped to, of its own size: it springs up to it.
const POP_FROM: f32 = 0.84;
/// With nothing pressed and nothing moving for this long, the medal of the one picked is painted: the
/// card of an opened one waits for its medal, and so finds it ready.
const AHEAD: Duration = Duration::from_millis(140);
/// How many of the nearest to done and of the last unlocked are named on the card.
const NAMED: usize = 3;

fn options(s: &State) -> [bool; 3] {
    OPTIONS.map(|(key, usual, _)| menu::value(s, key).map_or(usual, |v| v != "0"))
}

/// How the page is to look, by the menu's rows.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Look {
    see: u8,
    text: f32,
    chinese: bool,
    glyphs: Glyphs,
}

/// Everything of the page that moves, and since when. (The page itself and the card's width are
/// the sheet's.)
pub(super) struct Moves {
    // ---- placed by the card at every present
    /// The focus outline's left, top, right and bottom on the first drawer, in reference pixels.
    pub(super) ring: [Spring; 4],
    pub(super) ring_on: Spring,
    /// The filter's marker, in filters.
    pub(super) tab: Spring,
    /// The medal's size, of its own.
    pub(super) pop: Spring,
    // ---- painted
    scroll: Spring,
    cascade: Option<((usize, usize), f32, Instant)>,
    knob: Option<(usize, Spring)>,
    /// Since when the rings and bars fill, and an opened one's; since when its words come and its
    /// light passes.
    fill: Instant,
    grow: Instant,
    come: Option<Instant>,
    shine: Option<Instant>,
    /// Since when the page says what it says.
    said: Instant,
}

impl Moves {
    fn new(now: Instant) -> Self {
        Self {
            ring: [0.0; 4].map(|v| Spring::at(v, anim::FOCUS, 0.05, now)),
            ring_on: Spring::at(1.0, anim::FOCUS, 0.004, now),
            tab: Spring::at(0.0, anim::FOCUS, 0.001, now),
            pop: Spring::at(1.0, anim::TOAST, 0.002, now),
            scroll: Spring::at(0.0, anim::FOCUS, 0.25, now),
            cascade: None,
            knob: None,
            fill: now,
            grow: now,
            come: None,
            shine: None,
            said: now,
        }
    }

    /// Lets what has run its time go.
    fn tick(&mut self, now: Instant) {
        if self.cascade.is_some_and(|c| !anim::during(c.2, now, anim::cascade_over(c.0.1 - c.0.0))) {
            self.cascade = None;
        }
        if self.knob.as_ref().is_some_and(|k| !k.1.moving(now)) {
            self.knob = None;
        }
        if self.come.is_some_and(|t| !anim::during(t, now, COME)) {
            self.come = None;
        }
        if self.shine.is_some_and(|t| !anim::during(t, now, SHINE_AFTER + SHINE)) {
            self.shine = None;
        }
    }

    fn pose(&self, now: Instant, caps: [f32; CAPS]) -> Pose {
        Pose {
            scroll: self.scroll.value(now),
            cascade: self.cascade.map(|(lines, from, began)| Cascade { lines, from, ms: now.saturating_duration_since(began).as_secs_f32() * 1000.0 }),
            fill: anim::eased(0.0, 1.0, self.fill, now, FILL),
            grow: anim::eased(0.0, 1.0, self.grow, now, FILL),
            come: self.come.map_or(1.0, |t| anim::eased(0.0, 1.0, t, now, COME)),
            knob: self.knob.as_ref().map(|k| (k.0, k.1.value(now))),
            caps,
        }
    }

    /// The light over the medal: 0 before it, 1 past it.
    fn shine(&self, now: Instant) -> f32 {
        self.shine.map_or(1.0, |t| (now.saturating_duration_since(t + SHINE_AFTER).as_secs_f32() / SHINE.as_secs_f32()).clamp(0.0, 1.0))
    }

    /// Whether something that is painted moves at `now`.
    fn paints(&self, now: Instant) -> bool {
        self.scroll.moving(now)
            || self.cascade.is_some()
            || self.knob.is_some()
            || self.come.is_some()
            || anim::during(self.fill, now, FILL)
            || anim::during(self.grow, now, FILL)
    }
}

/// The page: what it says, what has the keys in it, and its pictures.
pub(super) struct Book {
    /// It is what the menu shows; else it is on its way out.
    pub(super) open: bool,
    store: Store,
    filter: Filter,
    order: Order,
    list: Vec<Row>,
    picked: usize,
    /// Where the list is to stand scrolled.
    scroll: f32,
    front: Front,
    revealed: BTreeSet<u32>,
    options: [bool; 3],
    look: Look,
    view: Option<Arc<View>>,
    pub(super) moves: Moves,
    // ---- its pictures: the page with its cards, and an opened one's medal
    pub(super) face: Surface<u8>,
    pub(super) painted: Option<(Arc<View>, Pose, Geo)>,
    pub(super) medal: Surface<Medal>,
    /// The medal as it is painted: which, how far the light over it is, and its size in pixels.
    struck: Option<(Medal, f32, i32)>,
    /// What a mouse can press, on the output in pixels, and the drawers there.
    hots: Vec<(Rect, Hot)>,
    pub(super) drawers: [Rect; 2],
}

/// How one achievement is said, a secret one covered unless `open`.
fn line(row: &Row, open: bool) -> Line {
    let covered = row.covered();
    let hidden = covered && !open;
    let (name, about) = words_of(row.id, hidden);
    let percent = row.seen.percent;
    let progress = match row.steps() {
        Some((done, steps)) => with_values("achievements.steps", &[&done, &steps]),
        None => format!("{percent}%"),
    };
    let status = match row.seen.how {
        How::Open => Status::Open,
        How::Before => Status::Before,
        How::Unlocked(at) => match shared::local(at) {
            Some(l) => Status::Unlocked(l.date(), l.time()),
            None => Status::Before,
        },
    };
    Line { id: row.id, name, about, badge: Kind::of(row, open), metal: row.tier().into(), score: row.score(), percent, progress, status, covered }
}

/// An achievement's name and description from the catalog, or what stands for them.
fn words_of(id: u32, hidden: bool) -> (String, String) {
    if hidden {
        return (t("achievements.secret").to_owned(), t("achievements.secret.about").to_owned());
    }
    let found = |part: &str| cmac_core::i18n::lookup(&format!("achievement.{id}.{part}")).map(str::to_owned);
    match (found("name"), found("about")) {
        (Some(name), Some(about)) => (name, about),
        _ => (with_values("achievements.unknown", &[&id]), t("achievements.unknown.about").to_owned()),
    }
}

fn words() -> Words {
    let own = |key: &str| t(key).to_owned();
    Words {
        brand: own("look.title"),
        heading: own("achievements.title"),
        place: own("launcher.home.achievements.where"),
        filters: ["all", "unlocked", "started", "locked"].map(|f| t(&format!("achievements.filter.{f}")).to_owned()),
        filter_hint: own("achievements.filter.hint"),
        before: own("achievements.state.before"),
        before_short: own("achievements.state.before.short"),
        before_about: own("achievements.state.before.about"),
        unlocked: own("achievements.state.unlocked"),
        unlocked_about: own("achievements.state.unlocked.about"),
        going: own("achievements.state.started"),
        going_about: own("achievements.state.started.about"),
        locked: own("achievements.state.locked"),
        locked_about: own("achievements.state.locked.about"),
        tiers: ["bronze", "silver", "gold", "crown"].map(|k| t(&format!("achievements.tier.{k}")).to_owned()),
        progress: own("achievements.progress"),
        nothing: own("achievements.none"),
        options: own("achievements.options"),
        names: own("achievements.names"),
        near: t("achievements.near").to_uppercase(),
        latest: t("achievements.latest").to_uppercase(),
        on: own("menu.choice.on"),
        off: own("menu.choice.off"),
    }
}

impl Book {
    fn new(store: Store, now: Instant) -> Self {
        let mut b = Self {
            open: true,
            list: Vec::new(),
            store,
            filter: Filter::All,
            order: Order::Game,
            picked: 0,
            scroll: 0.0,
            front: Front::List,
            revealed: BTreeSet::new(),
            options: OPTIONS.map(|o| o.1),
            look: Look { see: 6, text: 1.0, chinese: false, glyphs: Glyphs::Keys },
            view: None,
            moves: Moves::new(now),
            face: Surface::new(),
            painted: None,
            medal: Surface::new(),
            struck: None,
            hots: Vec::new(),
            drawers: [NOWHERE; 2],
        };
        b.sort(None);
        b
    }

    /// The list by the filter and the order, the picked one `keep` if it is still in it.
    fn sort(&mut self, keep: Option<u32>) {
        self.list = shared::list(&self.store, self.filter, self.order);
        self.picked = keep.and_then(|id| self.list.iter().position(|r| r.id == id)).unwrap_or(0);
        self.scroll = draw::scroll_for(self.list.len(), self.picked, if keep.is_some() { self.scroll } else { 0.0 });
    }

    fn picked_id(&self) -> Option<u32> {
        self.list.get(self.picked).map(|r| r.id)
    }

    /// What is said now, made anew, and everything that moves sent to its new place: at once the
    /// first time.
    fn refresh(&mut self, now: Instant) {
        let said = |r: &Row| line(r, self.revealed.contains(&r.id));
        let rows: Vec<Line> = self.list.iter().map(said).collect();
        let word = |key: &str| t(key).to_uppercase();
        let covered = rows.get(self.picked).is_some_and(|l| l.covered);
        let mut buttons = Vec::new();
        match self.front {
            Front::List => {
                buttons.push((word("achievements.options"), 'Y'));
                buttons.push((word("achievements.order.button"), 'X'));
                if !rows.is_empty() {
                    buttons.push((word("achievements.open"), 'A'));
                }
            }
            Front::Detail if covered => {
                let open = self.picked_id().is_some_and(|id| self.revealed.contains(&id));
                buttons.push((word(if open { "achievements.cover" } else { "achievements.reveal" }), 'X'));
            }
            Front::Detail => {}
            Front::Options(_) => buttons.push((word("achievements.change"), 'A')),
        }
        buttons.push((word("look.foot.back"), 'B'));
        let totals = shared::totals(&self.store);
        let order = t(match self.order {
            Order::Game => "achievements.order.game",
            Order::Recent => "achievements.order.recent",
            Order::Nearest => "achievements.order.nearest",
            Order::Score => "achievements.order.score",
        });
        let of = |tier: Tier| {
            let all = TABLE.iter().filter(|e| e.tier == tier);
            (all.clone().filter(|e| self.store.of(e.id).percent == 100).count(), all.count())
        };
        // (The crown is under way from the first one on: it is not what is nearly done.)
        let near = shared::list(&self.store, Filter::Started, Order::Nearest);
        let latest = shared::list(&self.store, Filter::Unlocked, Order::Recent);
        let view = View {
            see: self.look.see,
            text: self.look.text,
            chinese: self.look.chinese,
            glyphs: self.look.glyphs,
            words: Arc::new(words()),
            totals,
            started: (totals.started > 0).then(|| with_values("achievements.started", &[&totals.started])),
            counts: Filter::EACH.map(|f| shared::list(&self.store, f, Order::Game).len()),
            tiers: [Tier::Bronze, Tier::Silver, Tier::Gold].map(of),
            filter: Filter::EACH.iter().position(|f| *f == self.filter).unwrap_or(0),
            order: with_values("achievements.order", &[&order]),
            rows: Arc::new(rows),
            picked: self.picked,
            scroll: self.scroll,
            front: self.front,
            done: Arc::new(TABLE.iter().map(|e| self.store.of(e.id).percent == 100).collect()),
            near: Arc::new(near.iter().filter(|r| r.id != shared::CROWN).take(NAMED).map(said).collect()),
            latest: Arc::new(latest.iter().filter(|r| matches!(r.seen.how, How::Unlocked(_))).take(NAMED).map(said).collect()),
            options: OPTIONS
                .iter()
                .zip(self.options)
                .map(|((_, _, key), on)| (t(&format!("achievements.options.{key}")).to_owned(), t(&format!("achievements.options.{key}.about")).to_owned(), on))
                .collect(),
            buttons,
        };
        let m = &mut self.moves;
        let (ring, on) = (draw::ring_of(&view), if view.rows.is_empty() { 0.0 } else if matches!(view.front, Front::Options(_)) { 0.4 } else { 1.0 });
        match &self.view {
            None => {
                m.ring = ring.map(|v| Spring::at(v, anim::FOCUS, 0.05, now));
                m.ring_on.jump(on, now);
                m.tab.jump(view.filter as f32, now);
                m.scroll.jump(view.scroll, now);
                m.cascade = Some(((0, view.rows.len()), 1.0, now));
            }
            Some(was) => {
                lead(&mut m.ring, ring, now);
                m.ring_on.aim(on, now);
                m.tab.aim(view.filter as f32, now);
                if was.filter != view.filter || was.order != view.order {
                    // Another list: it stands where it belongs, its rows come in from the side it
                    // lies on.
                    m.scroll.jump(view.scroll, now);
                    let down = was.filter == view.filter || (view.filter + 4 - was.filter) % 4 != 3;
                    m.cascade = Some(((0, view.rows.len()), if down { 1.0 } else { -1.0 }, now));
                } else {
                    m.scroll.aim(view.scroll, now);
                }
                // A switch that went over: its knob slides.
                let turned = was.options.iter().zip(&view.options).position(|(a, b)| a.2 != b.2);
                if let Some(i) = turned {
                    let on = f32::from(u8::from(view.options[i].2));
                    let mut knob = m.knob.take().filter(|k| k.0 == i).map_or_else(|| Spring::at(1.0 - on, anim::KNOB, 0.004, now), |k| k.1);
                    knob.aim(on, now);
                    m.knob = Some((i, knob));
                }
            }
        }
        if self.view.as_deref() != Some(&view) {
            self.moves.said = now;
            self.view = Some(Arc::new(view));
        }
    }

    fn open_one(&mut self, now: Instant) {
        if self.list.is_empty() {
            return;
        }
        if self.front == Front::Detail {
            // Another one in its place: its medal springs up and its words come in.
            self.moves.pop.jump(POP_FROM, now);
            self.moves.pop.aim(1.0, now);
            self.moves.come = Some(now);
        }
        self.front = Front::Detail;
        self.moves.grow = now;
        self.moves.shine = Some(now);
    }

    fn step(&mut self, by: i32, round: bool, now: Instant) {
        let n = self.list.len() as i32;
        if n == 0 {
            return;
        }
        let to = self.picked as i32 + by;
        let to = if round { to.rem_euclid(n) } else { to.clamp(0, n - 1) } as usize;
        if to == self.picked {
            return;
        }
        self.picked = to;
        self.scroll = draw::scroll_for(self.list.len(), self.picked, self.scroll);
        if self.front == Front::Detail {
            self.open_one(now);
        }
    }

    fn set_filter(&mut self, to: Filter) {
        if to != self.filter {
            self.filter = to;
            let keep = self.picked_id();
            self.sort(keep);
        }
    }

    fn reveal(&mut self) {
        if let Some(id) = self.list.get(self.picked).filter(|r| r.covered()).map(|r| r.id)
            && !self.revealed.remove(&id)
        {
            self.revealed.insert(id);
        }
    }

    /// Takes a press. What it leads to outside: an option to flip (`Some(Some)`) or leaving
    /// (`Some(None)`).
    fn press(&mut self, act: u32, now: Instant) -> Option<Option<(usize, bool)>> {
        match self.front {
            Front::List => {
                if act & UP != 0 {
                    self.step(-1, true, now);
                } else if act & DOWN != 0 {
                    self.step(1, true, now);
                } else if act & (LEFT | PREV_PAGE) != 0 {
                    self.set_filter(self.filter.next(false));
                } else if act & (RIGHT | NEXT_PAGE) != 0 {
                    self.set_filter(self.filter.next(true));
                } else if act & CONFIRM != 0 {
                    self.open_one(now);
                } else if act & RESET != 0 {
                    self.order = self.order.next();
                    self.sort(None);
                } else if act & RESET_ALL != 0 {
                    self.front = Front::Options(0);
                } else if act & BACK != 0 {
                    return Some(None);
                }
            }
            Front::Detail => {
                if act & (LEFT | UP | PREV_PAGE) != 0 {
                    self.step(-1, true, now);
                } else if act & (RIGHT | DOWN | NEXT_PAGE) != 0 {
                    self.step(1, true, now);
                } else if act & (CONFIRM | RESET) != 0 {
                    self.reveal();
                } else if act & BACK != 0 {
                    self.front = Front::List;
                }
            }
            Front::Options(i) => {
                let n = OPTIONS.len();
                if act & UP != 0 {
                    self.front = Front::Options((i + n - 1) % n);
                } else if act & DOWN != 0 {
                    self.front = Front::Options((i + 1) % n);
                } else if act & CONFIRM != 0 {
                    return Some(Some((i, !self.options[i])));
                } else if act & (LEFT | RIGHT) != 0 {
                    return Some(Some((i, act & RIGHT != 0)));
                } else if act & (BACK | RESET_ALL) != 0 {
                    self.front = Front::List;
                }
            }
        }
        None
    }

    fn click(&mut self, hot: Hot, now: Instant) {
        match hot {
            Hot::Row(i) => {
                if matches!(self.front, Front::Options(_)) {
                    self.front = Front::List;
                }
                // (One click is enough: the keys and the wheel go through them with the card beside.)
                let was = self.picked;
                self.step(i as i32 - self.picked as i32, false, now);
                if self.front != Front::Detail || self.picked == was {
                    self.open_one(now);
                }
            }
            Hot::Filter(i) => {
                self.front = Front::List;
                self.set_filter(Filter::EACH[i]);
            }
            Hot::Open => self.open_one(now),
            // One named on the card: found in the list as it is, else in all of them.
            Hot::Go(id) => {
                if !self.list.iter().any(|r| r.id == id) {
                    self.filter = Filter::All;
                }
                self.sort(Some(id));
                self.open_one(now);
            }
            Hot::Step(forward) => self.step(if forward { 1 } else { -1 }, true, now),
            Hot::Option(_) | Hot::Key(_) => {}
        }
    }

    /// What of it is at `p` of the output: the boxes a mouse can press.
    pub(super) fn boxes(&self) -> impl Iterator<Item = &Rect> {
        self.hots.iter().map(|h| &h.0)
    }

    fn at(&self, p: (f32, f32)) -> Option<Hot> {
        self.hots.iter().rev().find(|h| h.0.contains(p.0, p.1)).map(|h| h.1)
    }

    /// The card's picture as it was painted last.
    pub(super) fn front(&self) -> Option<Front> {
        self.painted.as_ref().map(|p| p.0.front)
    }

    /// Whether one of them is opened.
    pub(super) fn opened(&self) -> bool {
        self.front == Front::Detail
    }

    /// Whether the medal the overlay has is the one of the page as painted.
    pub(super) fn struck(&self) -> bool {
        let wanted = self.painted.as_ref().and_then(|p| p.0.medal());
        self.medal.given() && wanted.is_some() && self.struck.map(|s| s.0) == wanted
    }

    // ------------------------------------------------------------ the painter's side

    /// What of it is to be painted at `now` for this output, or how long there is nothing.
    pub(super) fn plan(&mut self, output: (u32, u32), now: Instant, caps: [f32; CAPS]) -> Result<Work, Option<Duration>> {
        let Some(view) = self.view.clone() else { return Err(None) };
        let g = view.geo(output.0, output.1);
        self.moves.tick(now);
        // (The same page: at most so often. Another one: at once.)
        let same = self.painted.as_ref().is_some_and(|p| Arc::ptr_eq(&p.0, &view));
        let mut wait = self.face.left(now).filter(|_| same);
        if wait.is_none() {
            let pose = self.moves.pose(now, caps);
            let size = draw::size(g);
            let areas = match &self.painted {
                Some((was, at, _)) if self.face.kept(size, view.see) => draw::touched(g, (was, at), (&view, &pose)),
                _ => vec![Area { x0: 0, y0: 0, x1: size.0, y1: size.1 }],
            };
            if !areas.is_empty() {
                let (canvas, ground) = self.face.lend(size, view.see, now);
                return Ok(Work::Page(Box::new(Job { canvas, ground, g, output, view, pose, areas, told: !same, took: Duration::ZERO })));
            }
            self.painted = Some((Arc::clone(&view), pose, g));
            wait = self.moves.paints(now).then_some(self.face.pace);
        }
        let Some(medal) = view.picked_medal() else { return Err(wait) };
        if view.front != Front::Detail {
            if view.front != Front::List || self.moves.paints(now) || self.struck.is_some_and(|s| s.0 == medal && s.2 == draw::medal_size(g)) {
                return Err(wait);
            }
            if let Some(left) = AHEAD.checked_sub(now.saturating_duration_since(self.moves.said)).filter(|d| !d.is_zero()) {
                return Err(sooner(wait, Some(left)));
            }
        }
        // (Before the light and past it the medal is the same picture.)
        let shine = Some(self.moves.shine(now)).filter(|s| medal.lit() && *s > 0.0).unwrap_or(1.0);
        let n = draw::medal_size(g);
        if self.struck != Some((medal, shine, n)) {
            let same = self.struck.is_some_and(|s| s.0 == medal && s.2 == n);
            match self.medal.left(now).filter(|_| same) {
                Some(left) => wait = sooner(wait, Some(left)),
                None => {
                    let (canvas, bare) = self.medal.lend((n, n), medal, now);
                    return Ok(Work::Medal(Box::new(Strike { canvas, bare, g, medal, shine, took: Duration::ZERO })));
                }
            }
        }
        if medal.lit() && self.moves.shine.is_some() {
            wait = sooner(wait, Some(self.medal.pace));
        }
        Err(wait)
    }

    /// Takes the page back from the painter; where a mouse can press it is found anew if it says
    /// something else.
    pub(super) fn done(&mut self, job: Job, side: Side) {
        if job.told {
            let (main, card) = draw::hots(job.g, &job.view);
            let from = if job.view.front == Front::Detail { draw::open(job.g) } else { job.g.details() };
            // (Where the drawers stand once they have come.)
            let at = place::place(job.g, job.output, side, 1.0, 1.0, from[2] - from[0]);
            let by = |r: &Rect, dx: f32, dy: f32| Rect { x0: r.x0 + dx, y0: r.y0 + dy, x1: r.x1 + dx, y1: r.y1 + dy };
            self.hots = main.iter().map(|(r, hot)| (by(r, at.main[0], at.main[1]), *hot)).collect();
            self.hots.extend(card.iter().map(|(r, hot)| (by(r, at.card[0] - from[0], at.card[1] - from[1]), *hot)));
            let whole = job.g.main();
            self.drawers = [
                Rect { x0: at.main[0], y0: at.main[1], x1: at.main[0] + whole[2], y1: at.main[1] + whole[3] },
                Rect { x0: at.card[0], y0: at.card[1], x1: at.card[0] + from[2] - from[0], y1: at.card[1] + from[3] - from[1] },
            ];
        }
        if let Some(ground) = job.ground {
            self.face.back(job.canvas, (job.view.see, ground), job.areas, job.took);
        }
        self.painted = Some((job.view, job.pose, job.g));
    }

    pub(super) fn done_medal(&mut self, job: Strike) {
        self.struck = Some((job.medal, job.shine, job.canvas.w));
        let whole = job.canvas.whole();
        if let Some(bare) = job.bare {
            self.medal.back(job.canvas, (job.medal, bare), vec![whole], job.took);
        }
    }

    /// Its pictures' memory is let go; what it says stays.
    pub(super) fn drop_pictures(&mut self) {
        self.face.drop_all();
        self.medal.drop_all();
        self.painted = None;
        self.struck = None;
        self.hots.clear();
        self.drawers = [NOWHERE; 2];
    }

    /// The list as it was left, for the next opening.
    pub(super) fn left(&self) -> (Filter, Order) {
        (self.filter, self.order)
    }
}

/// One painting of the page, with all it takes.
pub(super) struct Job {
    canvas: Canvas,
    ground: Option<Arc<Vec<Px>>>,
    g: Geo,
    output: (u32, u32),
    view: Arc<View>,
    pose: Pose,
    areas: Vec<Area>,
    told: bool,
    pub(super) took: Duration,
}

impl Job {
    pub(super) fn paint(mut self) -> Self {
        let began = Instant::now();
        let ground = self.ground.get_or_insert_with(|| Arc::new(draw::ground(self.g, self.view.see).px));
        for area in &self.areas {
            self.canvas.set_clip(*area);
            draw::paint(&mut self.canvas, self.g, ground, &self.view, &self.pose);
        }
        self.canvas.set_clip(self.canvas.whole());
        self.took = began.elapsed();
        self
    }
}

/// One painting of the medal.
pub(super) struct Strike {
    canvas: Canvas,
    /// The medal with no light passing over it.
    bare: Option<Arc<Vec<Px>>>,
    g: Geo,
    medal: Medal,
    shine: f32,
    pub(super) took: Duration,
}

impl Strike {
    pub(super) fn paint(mut self) -> Self {
        let began = Instant::now();
        let bare = self.bare.get_or_insert_with(|| Arc::new(draw::medal(self.g, self.medal).px));
        self.canvas.restore(bare);
        draw::medal_shine(&mut self.canvas, self.g, self.shine);
        self.took = began.elapsed();
        self
    }
}

// ---------------------------------------------------------------- for the menu

/// Opens the page over the menu's own, on achievement `id` if one is named. The next `menu::show`
/// shows it. Nothing happens where text cannot be painted.
pub(in crate::settings) fn open(id: Option<u32>) {
    if !canvas::ready() {
        return;
    }
    let now = Instant::now();
    let mut b = Book::new(crate::achievements::live::store().unwrap_or_default(), now);
    let mut sh = sheet();
    if id.is_none() {
        // The list as it was left.
        (b.filter, b.order) = sh.book.as_ref().map_or(sh.left, Book::left);
    }
    b.sort(id);
    if id.is_some_and(|id| b.picked_id() == Some(id)) {
        b.open_one(now);
    }
    // (One still on its way out: the new one goes on from its picture.)
    if let Some(old) = sh.book.take() {
        (b.face, b.painted, b.medal, b.struck) = (old.face, old.painted, old.medal, old.struck);
        (b.hots, b.drawers) = (old.hots, old.drawers);
    }
    sh.book = Some(b);
}

/// F1 pressed while a pop-up shows: the menu opens on that achievement.
pub(in crate::settings) fn from_toast() {
    if let Some(id) = toast::take_shown() {
        open(Some(id));
    }
}

/// The row that opens it: how it stands ("12 of 54 · 140 G").
pub(in crate::settings) fn summary() -> String {
    let sums = shared::totals(&crate::achievements::live::store().unwrap_or_default());
    with_values("achievements.summary", &[&sums.complete, &sums.total, &sums.score])
}

/// Whether the page is what the menu shows: the keys and the mouse are its.
pub(in crate::settings) fn is_open() -> bool {
    sheet().book.as_ref().is_some_and(|b| b.open)
}

/// The page as the menu's rows stand now, before the menu is shown; it is left where the classic
/// panel is chosen.
pub(in crate::settings) fn refresh(s: &State) {
    let mut sh = sheet();
    let Some(b) = sh.book.as_mut().filter(|b| b.open) else { return };
    if menu::classic(s) {
        b.open = false;
        return;
    }
    b.look = Look {
        see: menu::see(s),
        text: look::text_size(s).2,
        chinese: cmac_core::i18n::language().starts_with("zh"),
        glyphs: look::glyphs(s),
    };
    b.options = options(s);
    b.refresh(Instant::now());
}

/// What a mouse can press in the page shown with nothing moving, and the output's size. (Not the
/// sheet's: the overlay's own lock is held as this is found.)
type Pressed = ((u32, u32), Vec<(Rect, Hot)>);
static PLAIN: Mutex<Option<Pressed>> = Mutex::new(None);

fn plain_hots() -> std::sync::MutexGuard<'static, Option<Pressed>> {
    PLAIN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Shows the page as one picture in the middle, where the menu does not move ("Menu animations"
/// off) or the card cannot place its parts; false if it is not open.
pub(in crate::settings) fn plain() -> bool {
    let Some(view) = sheet().book.as_ref().filter(|b| b.open).and_then(|b| b.view.clone()) else { return false };
    cmac_gpu::overlay::show_painted(Arc::new(move |w, h| {
        let painted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| draw::plain(w, h, &view)));
        let Ok(((pw, ph), px, mut hots)) = painted else {
            tracing::warn!(w, h, "achievements: the painting of their page failed; not shown this time");
            return None;
        };
        let (x, y) = ((w.saturating_sub(pw) / 2) as f32, (h.saturating_sub(ph) / 2) as f32);
        for (r, _) in &mut hots {
            *r = Rect { x0: r.x0 + x, y0: r.y0 + y, x1: r.x1 + x, y1: r.y1 + y };
        }
        *plain_hots() = Some(((w, h), hots));
        Some((pw, ph, px))
    }));
    true
}

/// Whether the page took the press.
pub(in crate::settings) fn act_on(s: &mut State, act: u32) -> bool {
    let led = {
        let mut sh = sheet();
        let Some(b) = sh.book.as_mut().filter(|b| b.open) else { return false };
        let led = b.press(act, Instant::now());
        if led == Some(None) {
            b.open = false;
        }
        led
    };
    if let Some(Some((i, on))) = led {
        set_option(s, i, on);
    }
    true
}

fn set_option(s: &mut State, i: usize, on: bool) {
    let was = options(s)[i];
    // (Written also where it is the usual value: the launcher's row of it follows what is here.)
    menu::set_value(s, OPTIONS[i].0, Some(if on { "1" } else { "0" }));
    if was != on {
        super::tell(Sign::Applied, t("look.sheet.applied").to_owned());
    }
}

/// Takes the clicks and the wheel's notches while the page is open; gives them back if not.
pub(in crate::settings) fn mouse(s: &mut State, given: (Vec<(f32, f32, f32, f32)>, i32)) -> (Vec<(f32, f32, f32, f32)>, i32) {
    let (clicks, notches) = given;
    if !is_open() || clicks.is_empty() && notches == 0 {
        return (clicks, notches);
    }
    let now = Instant::now();
    for (x, y, w, h) in clicks {
        if !is_open() || w <= 0.0 || h <= 0.0 {
            break;
        }
        let (staged, output) = {
            let sh = sheet();
            (sh.shown, sh.output)
        };
        let output = if staged { output } else { plain_hots().as_ref().map_or((0, 0), |p| p.0) };
        if output.0 == 0 || output.1 == 0 {
            break;
        }
        // (As the menu's own clicks are taken, `look::click`.)
        let [l, top, sw, sh] = cmac_gpu::planes::picture_area([w as u32, h as u32], output);
        let at = ((x / w - l) * output.0 as f32 / sw, (y / h - top) * output.1 as f32 / sh);
        let hot = if staged {
            sheet().book.as_ref().and_then(|b| b.at(at))
        } else {
            plain_hots().as_ref().and_then(|p| p.1.iter().rev().find(|(r, _)| r.contains(at.0, at.1)).map(|h| h.1))
        };
        match hot {
            Some(Hot::Key(key)) => {
                let act = match key {
                    'Y' => RESET_ALL,
                    'X' => RESET,
                    'A' => CONFIRM,
                    _ => BACK,
                };
                super::tap(act, now);
                act_on(s, act);
            }
            Some(Hot::Option(i)) => {
                let on = {
                    let mut sh = sheet();
                    let Some(b) = sh.book.as_mut() else { break };
                    b.front = Front::Options(i);
                    !b.options[i]
                };
                set_option(s, i, on);
            }
            Some(hot) => {
                if let Some(b) = sheet().book.as_mut() {
                    b.click(hot, now);
                }
            }
            // A click on the game beside the drawers closes the menu, as on its own pages; where a
            // change waits for a restart it asks, on its own page.
            None if super::beside(at.0, at.1) => {
                look::leave(s);
                leave();
            }
            None => {}
        }
    }
    if notches != 0
        && let Some(b) = sheet().book.as_mut().filter(|b| b.open)
    {
        match b.front {
            Front::Options(i) => b.front = Front::Options((i as i32 - notches).clamp(0, OPTIONS.len() as i32 - 1) as usize),
            _ => b.step(-notches, false, now),
        }
    }
    if s.menu.open {
        menu::show(s);
    }
    (Vec::new(), 0)
}

/// The page gives the menu back (it asks something first, or it closed).
pub(in crate::settings) fn leave() {
    if let Some(b) = sheet().book.as_mut() {
        b.open = false;
    }
}

#[cfg(test)]
mod tests;