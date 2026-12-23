//! The F1 menu's animated painter, for this engine only (2026-12-22, the owner: the menu
//! "better, nicer, cooler, more swag ... while preserving what already works", and later that day
//! of LARP More Better's: "make ours way better using theirs ... the way theirs pulls out, the way
//! there's all of it").
//!
//! From LARP More Better v0.8.1 (commit 82a3657, GPL-3.0-or-later), its in-game drawer
//! `crates/larp-ingame-ui/src/{shell,paint,anim}.rs`: the menu as a drawer that pulls out from the
//! output's edge on a spring, over blurred glass; a focus outline that glides on a critically
//! damped spring and keeps its speed when its target changes; a word on each row that says when a
//! change takes effect; a toast on a change; hint signs that follow the device last used; a frame
//! rate in the header. The timings and spring constants are its. No code was copied; the painter,
//! its surface, its stage and its motion are written here. Mudskipper's own are the second drawer
//! that pulls out from behind the first with what the picked row does, the outline that stretches
//! on its way and flies from the page list to the rows, rows that come in one after the other, the
//! light under the pointer, the pressed key caps, the pushed value arrows, the sliding switch knob
//! and the nudge of a row that cannot go further.
//!
//! How it works. The menu hands over a [`Scene`] (what it says) each time something changed
//! ([`show`]). Two threads take it from there, and neither is the menu's or the game's:
//!
//! - The painter ([`painter`]) paints the parts of one canvas that changed, sixty times a second
//!   at most while something painted moves, and sleeps else. While the menu is closed it sleeps.
//! - At each present the overlay asks where the canvas's parts stand ([`Owner`], [`Sheet::parts`]).
//!   The drawers, the outline, the markers, the pill and the glass are placed by the card at the
//!   rate the picture is shown at; the present paints nothing and sends only what changed.
//!
//! The achievements are a page of the menu with a picture of its own ([`awards`]): it slides in
//! over the first drawer and takes the second one for its card, under the same lock, painted by
//! the same painter, moved by the same springs.

mod anim;
// The achievements: their page of the menu and their pop-up (2026-12-22).
pub(crate) mod awards;
mod canvas;
mod draw;
mod parts;
mod place;
mod surface;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as Atomic};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use cmac_gpu::overlay::stage::{Part, Put, SHEETS, Staged};
use mudskipper_menu::achievements::{Filter, Order};
use mudskipper_menu::input::{Hits, Rect};

use anim::Spring;
use canvas::{Area, Canvas, Px};
use draw::{CAPS, Cascade, Geo, Pose, ToastPose};
use surface::Surface;

pub(crate) use draw::{FIND, Find, Glyphs, Live, Mark, OPEN_ALL, RESTART_LATER, RESTART_NOW, Scene, Side, Sign, Tool, Waiting, Words};

/// The painting failed in this session: the menu is shown another way from then on.
static BROKEN: AtomicBool = AtomicBool::new(false);
/// It failed just now, with the menu open: the menu has the keys but nothing shows ([`fell`]).
static FELL: AtomicBool = AtomicBool::new(false);

/// Whether the painting failed since the last call: the menu's poll shows the menu anew then, the
/// other way, instead of leaving it open and unseen until the next press (at the merge, 2026-12-22).
pub(super) fn fell() -> bool {
    FELL.load(Atomic::Relaxed) && FELL.swap(false, Atomic::Relaxed)
}

struct Toast {
    text: String,
    sign: Sign,
    /// The word of the way back, where there is one.
    undo: Option<String>,
    began: Instant,
    drop: Spring,
    leaving: bool,
    /// The frame rate as the change was made, and whether it was asked for again since.
    fps_before: Option<f32>,
    fps_asked: bool,
    fps: Option<i32>,
}

/// Everything that moves, and since when.
struct Motion {
    // ---- placed by the card at every present
    open: Spring,
    /// The way in has begun: at the first present that has a picture to show.
    begun: bool,
    /// The second drawer: 0 behind the first, 1 out.
    card: Spring,
    /// The second drawer sets off then.
    card_after: Option<Instant>,
    /// The focus outline's left, top, right and bottom on the first drawer, in reference pixels.
    ring: [Spring; 4],
    /// How strongly it shows.
    ring_on: Spring,
    /// The page marker, in pages.
    tab: Spring,
    /// The light under the pointer: its box on the output in pixels, and its strength.
    hover: Option<[Spring; 4]>,
    hover_on: Spring,
    toast: Option<Toast>,
    /// The achievements' page: 0 beyond the output's edge, 1 over the first drawer.
    page: Spring,
    /// The second drawer's width: 0 as the menu's, 1 as an opened achievement's.
    wide: Spring,
    // ---- painted
    scroll: Spring,
    cascade: Option<((usize, usize), f32, Instant)>,
    knob: Option<(usize, Spring)>,
    pulse: Option<(usize, Instant)>,
    arrow: Option<(usize, bool, Instant)>,
    bump: Option<(usize, (f32, f32), Instant)>,
    /// For each cap: whether its key is down, and when it was last let go.
    caps: [(bool, Option<Instant>); CAPS],
}

/// Whether the second drawer belongs out: a row has the keys, and nothing is asked.
fn card_out(s: &Scene) -> bool {
    !s.view.in_pages && s.view.ask.is_none()
}

fn ring_strength(s: &Scene) -> f32 {
    if s.view.ask.is_some() || s.view.lines.is_empty() && !s.view.in_pages {
        0.0
    } else if s.view.choosing.is_some() {
        0.5
    } else {
        1.0
    }
}

/// The focus outline `ring` to `to`: the edge in front of its way goes first, the one behind it
/// follows, so that it stretches as it sets off.
fn lead(ring: &mut [Spring; 4], to: [f32; 4], now: Instant) {
    for a in 0..2 {
        let by = to[a] + to[a + 2] - ring[a].target() - ring[a + 2].target();
        let (near, far) = if by > 0.5 {
            (anim::TRAIL, anim::LEAD)
        } else if by < -0.5 {
            (anim::LEAD, anim::TRAIL)
        } else {
            (anim::FOCUS, anim::FOCUS)
        };
        ring[a].aim_as(near, to[a], now);
        ring[a + 2].aim_as(far, to[a + 2], now);
    }
}

/// The shorter of two waits, none being for ever.
fn sooner(a: Option<Duration>, b: Option<Duration>) -> Option<Duration> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

impl Motion {
    /// Everything where `s` has it; `page` says whether the achievements lie over it, and
    /// whether one of them is opened.
    fn rest(s: &Scene, page: Option<bool>, now: Instant) -> Self {
        let on = |yes: bool| if yes { 1.0 } else { 0.0 };
        Self {
            open: Spring::at(1.0, anim::OPEN, 0.0008, now),
            begun: true,
            card: Spring::at(on(card_out(s) || page.is_some()), anim::CARD, 0.001, now),
            page: Spring::at(on(page.is_some()), anim::OPEN, 0.0008, now),
            wide: Spring::at(on(page == Some(true)), anim::CARD, 0.001, now),
            card_after: None,
            ring: draw::ring_of(&s.view).map(|v| Spring::at(v, anim::FOCUS, 0.05, now)),
            ring_on: Spring::at(ring_strength(s), anim::FOCUS, 0.004, now),
            tab: Spring::at(s.view.page as f32, anim::FOCUS, 0.001, now),
            hover: None,
            hover_on: Spring::at(0.0, anim::HOVER, 0.004, now),
            toast: None,
            scroll: Spring::at(draw::scroll_of(&s.view), anim::FOCUS, 0.25, now),
            cascade: None,
            knob: None,
            pulse: None,
            arrow: None,
            bump: None,
            caps: [(false, None); CAPS],
        }
    }

    /// Something to say, one at a time: it takes the place of what is said now.
    fn toast(&mut self, text: String, sign: Sign, undo: Option<String>, fps_before: Option<f32>, now: Instant) {
        let mut drop = self.toast.as_ref().map_or(Spring::at(0.0, anim::TOAST, 0.002, now), |t| t.drop);
        drop.aim_as(anim::TOAST, 1.0, now);
        self.toast = Some(Toast { text, sign, undo, began: now, drop, leaving: false, fps_before, fps_asked: false, fps: None });
    }

    /// Lets what has run its time go.
    fn tick(&mut self, now: Instant) {
        if self.cascade.is_some_and(|c| !anim::during(c.2, now, anim::cascade_over(c.0.1 - c.0.0))) {
            self.cascade = None;
        }
        if self.knob.as_ref().is_some_and(|k| !k.1.moving(now)) {
            self.knob = None;
        }
        if self.pulse.is_some_and(|p| !anim::during(p.1, now, anim::BADGE)) {
            self.pulse = None;
        }
        if self.arrow.is_some_and(|a| !anim::during(a.2, now, anim::ARROW)) {
            self.arrow = None;
        }
        if self.bump.is_some_and(|b| !anim::during(b.2, now, anim::BUMP)) {
            self.bump = None;
        }
        for cap in &mut self.caps {
            if cap.1.is_some_and(|t| !anim::during(t, now, anim::CAP)) {
                cap.1 = None;
            }
        }
        if let Some(t) = &mut self.toast {
            let long = if t.undo.is_some() { anim::UNDO_FOR } else { anim::TOAST_FOR };
            if !t.leaving && !anim::during(t.began, now, long) {
                t.leaving = true;
                t.drop.aim_as(anim::LEAVE, 0.0, now);
            }
            if t.leaving && !t.drop.moving(now) {
                self.toast = None;
            }
        }
    }

    /// How brightly each cap is lit.
    fn lit(&self, now: Instant) -> [f32; CAPS] {
        self.caps.map(|cap| if cap.0 { 1.0 } else { cap.1.map_or(0.0, |t| anim::fading(t, now, anim::CAP)) })
    }

    /// Where everything painted stands at `now`.
    fn pose(&self, now: Instant, live: Option<Live>, caps: [f32; CAPS]) -> Pose {
        Pose {
            scroll: self.scroll.value(now),
            cascade: self.cascade.map(|(lines, from, began)| Cascade { lines, from, ms: now.saturating_duration_since(began).as_secs_f32() * 1000.0 }),
            live,
            knob: self.knob.as_ref().map(|k| (k.0, k.1.value(now))),
            pulse: self.pulse.map(|p| (p.0, anim::fading(p.1, now, anim::PULSE), anim::fading(p.1, now, anim::BADGE))),
            arrow: self.arrow.map(|a| (a.0, a.1, anim::nudge(a.2, now, anim::ARROW).min(1.0))),
            bump: self.nudged(now),
            caps,
            toast: self.toast.as_ref().map(|t| ToastPose { text: t.text.clone(), sign: t.sign, undo: t.undo.clone(), fps: t.fps }),
        }
    }

    /// The row against its end and how far it is nudged, in reference pixels.
    fn nudged(&self, now: Instant) -> Option<(usize, f32, f32)> {
        self.bump.map(|b| {
            let by = anim::nudge(b.2, now, anim::BUMP) * anim::BUMP_BY;
            (b.0, b.1.0 * by, b.1.1 * by)
        })
    }

    /// Whether something that is painted moves at `now`.
    fn paints(&self, now: Instant) -> bool {
        self.scroll.moving(now)
            || self.cascade.is_some()
            || self.knob.is_some()
            || self.pulse.is_some()
            || self.arrow.is_some()
            || self.bump.is_some()
            || self.caps.iter().any(|c| c.1.is_some())
            || self.toast.as_ref().is_some_and(|t| t.leaving)
    }
}

struct Sheet {
    scene: Option<Arc<Scene>>,
    motion: Option<Motion>,
    /// The keys of the input being handled, until the scene it leads to is shown.
    pressed: u32,
    /// What that input led to, to be said with the scene ([`tell`]).
    said: Option<(Sign, String)>,
    /// A change can be taken back ([`can_undo`]).
    undo: bool,
    /// The output's size, once known.
    output: (u32, u32),
    /// The menu's own picture, on a ground of so much see-through, and what it shows.
    face: Surface<u8>,
    painted: Option<(Arc<Scene>, Pose, Geo)>,
    /// A picture is with the painter.
    away: bool,
    /// The achievements' page over it, while it is open or on its way out.
    book: Option<awards::Book>,
    /// The list and its order as that page was left.
    left: (Filter, Order),
    /// The header's frame rate, and when it was read.
    live: Option<Live>,
    live_at: Option<Instant>,
    live_from: fn() -> Option<Live>,
    /// Where a mouse can go, on the output in pixels, and the drawers there.
    hits: Hits,
    drawers: [Rect; 2],
    /// The pointer over the output in pixels, while the mouse was moved last.
    pointer: Option<(f32, f32)>,
    /// The menu closed at this time and its drawers go.
    closing: Option<Instant>,
    /// The sheet is what the overlay shows in the middle.
    shown: bool,
}

const NOWHERE: Rect = Rect { x0: 0.0, y0: 0.0, x1: 0.0, y1: 0.0 };

/// What the painter is to do next.
enum Plan {
    Paint(Work),
    /// Nothing until it is woken, or until this much later.
    Wait(Option<Duration>),
}

/// One painting of one of the pictures.
enum Work {
    Menu(Box<Job>),
    Page(Box<awards::Job>),
    Medal(Box<awards::Strike>),
}

impl Work {
    fn paint(self) -> Self {
        match self {
            Self::Menu(job) => Self::Menu(Box::new(job.paint())),
            Self::Page(job) => Self::Page(Box::new(job.paint())),
            Self::Medal(job) => Self::Medal(Box::new(job.paint())),
        }
    }
}

/// One painting: the canvas with all it takes, so that no lock is held while it is painted.
struct Job {
    canvas: Canvas,
    ground: Option<Arc<Vec<Px>>>,
    g: Geo,
    output: (u32, u32),
    scene: Arc<Scene>,
    pose: Pose,
    areas: Vec<Area>,
    /// The scene is another than the one painted before: where a mouse can go has to be found.
    told: bool,
    hits: Option<Hits>,
    took: Duration,
}

impl Job {
    fn paint(mut self) -> Self {
        let began = Instant::now();
        let ground = self.ground.get_or_insert_with(|| Arc::new(draw::ground(self.g, self.scene.view.see).px));
        for area in &self.areas {
            self.canvas.set_clip(*area);
            draw::paint(&mut self.canvas, self.g, ground, &self.scene, &self.pose);
        }
        self.canvas.set_clip(self.canvas.whole());
        if self.told {
            self.hits = Some(draw::hits_of(self.g, &self.scene));
        }
        self.took = began.elapsed();
        self
    }
}

/// A row's value as the eye sees it: its text and its control.
fn value_of(line: &mudskipper_menu::side::SideLine) -> Option<(&str, &str, &mudskipper_menu::view::Control)> {
    match line {
        mudskipper_menu::side::SideLine::Row { label, value, control, .. } => Some((label, value, control)),
        _ => None,
    }
}

/// The lines a group's opening brought: those under the group that was not open before (of
/// several opened at once, all from the first one on).
fn unfolded(was: &[mudskipper_menu::side::SideLine], is: &[mudskipper_menu::side::SideLine]) -> Option<(usize, usize)> {
    use mudskipper_menu::side::SideLine::Group;
    let was_open = |name: &str| was.iter().any(|l| matches!(l, Group { title, open: true, .. } if title == name));
    let opened = |l: &mudskipper_menu::side::SideLine| matches!(l, Group { title, open: true, .. } if !was_open(title));
    let at = is.iter().position(opened)?;
    let end = if is.iter().filter(|l| opened(l)).count() > 1 {
        is.len()
    } else {
        is[at + 1..].iter().position(|l| matches!(l, Group { .. })).map_or(is.len(), |n| at + 1 + n)
    };
    (end > at + 1).then_some((at + 1, end))
}

/// The keys as the sheet's caps: the menu's action bits in the caps' order.
const CAP_BITS: [u32; CAPS] = [
    super::UP,
    super::DOWN,
    super::LEFT,
    super::RIGHT,
    super::CONFIRM,
    super::BACK,
    super::RESET,
    super::RESET_ALL,
    super::PREV_PAGE,
    super::NEXT_PAGE,
];

impl Sheet {
    const fn new() -> Self {
        Self {
            scene: None,
            motion: None,
            pressed: 0,
            said: None,
            undo: false,
            output: (0, 0),
            face: Surface::new(),
            painted: None,
            away: false,
            book: None,
            left: (Filter::All, Order::Game),
            live: None,
            live_at: None,
            live_from: || None,
            hits: Hits { tabs: Vec::new(), rows: Vec::new(), arrows: Vec::new(), tracks: Vec::new(), buttons: Vec::new(), list: None },
            drawers: [NOWHERE; 2],
            pointer: None,
            closing: None,
            shown: false,
        }
    }

    /// Whether the achievements are what the menu shows; and whether one of them is opened.
    fn paged(&self) -> Option<bool> {
        self.book.as_ref().filter(|b| b.open).map(awards::Book::opened)
    }

    /// The achievements' page is put away; what its list was is kept.
    fn shut(&mut self) {
        if let Some(b) = self.book.take() {
            self.left = b.left();
        }
    }

    /// The menu is gone from the stage: its memory with it. (A page of achievements that is open
    /// stays so: the menu may be shown another way.)
    fn gone(&mut self) {
        self.closing = None;
        self.shown = false;
        self.motion = None;
        self.face.drop_all();
        self.painted = None;
        match &mut self.book {
            Some(b) if b.open => b.drop_pictures(),
            _ => self.shut(),
        }
        self.pointer = None;
        self.hits = Hits::default();
        self.drawers = [NOWHERE; 2];
        self.live = None;
        self.live_at = None;
    }

    /// Whether a closing picture outlived its limit; it is forgotten then.
    fn overdue(&mut self, now: Instant) -> bool {
        if self.closing.is_some_and(|t| !anim::during(t, now, anim::CLOSE_LIMIT)) {
            self.gone();
            return true;
        }
        false
    }

    /// The menu closes: the details go behind the first drawer, and that one out after them.
    fn close(&mut self, now: Instant) -> bool {
        self.pressed = 0;
        self.pointer = None;
        let given = self.face.given() || self.book.as_ref().is_some_and(|b| b.face.given());
        if let Some(b) = &mut self.book {
            // (It goes with the menu, as it lies on it.)
            b.open = false;
            b.moves.ring_on.aim(0.0, now);
        }
        if let Some(m) = self.motion.as_mut().filter(|_| self.shown && given && self.closing.is_none()) {
            m.begun = true;
            m.card_after = None;
            m.card.aim_as(anim::LEAVE, 0.0, now);
            m.ring_on.aim(0.0, now);
            m.hover_on.aim(0.0, now);
            if let Some(t) = &mut m.toast {
                t.leaving = true;
                t.drop.aim_as(anim::LEAVE, 0.0, now);
            }
            self.closing = Some(now);
            return true;
        }
        self.gone();
        false
    }

    /// Takes a new scene: what changed from the one before sets things moving.
    fn take(&mut self, scene: Scene, now: Instant, fps: impl FnOnce() -> Option<f32>) {
        let opening = !self.shown || self.closing.is_some() || self.scene.is_none();
        let paged = self.paged();
        // (What is pressed on the achievements' page is no press of a row under it, and what is
        // changed there is not taken back from here.)
        let pressed = std::mem::take(&mut self.pressed) * u32::from(paged.is_none());
        let said = self.said.take();
        let undo = (self.undo && paged.is_none()).then(|| scene.words.undo.clone()).filter(|w| !w.is_empty() && scene.glyphs == Glyphs::Keys);
        let rest_ring = draw::ring_of(&scene.view);
        if opening || self.motion.is_none() {
            let mut m = Motion::rest(&scene, paged, now);
            if opening {
                match self.motion.take().filter(|_| self.closing.is_some()) {
                    // Opened again on its way out: back from where it had got.
                    Some(old) => {
                        m.open = old.open;
                        m.open.aim_as(anim::OPEN, 1.0, now);
                        (m.card, m.page, m.wide) = (old.card, old.page, old.wide);
                    }
                    None => {
                        m.open = Spring::at(0.0, anim::OPEN, 0.0008, now);
                        m.card = Spring::at(0.0, anim::CARD, 0.001, now);
                        m.begun = false;
                    }
                }
                m.card_after = (card_out(&scene) || paged.is_some()).then_some(now + anim::CARD_AFTER);
            }
            self.motion = Some(m);
        } else if let (Some(m), Some(old)) = (&mut self.motion, &self.scene) {
            let (was, is) = (&old.view, &scene.view);
            let scroll = draw::scroll_of(is);
            let page = old.find.is_some() != scene.find.is_some()
                || (scene.find.is_none() && (was.page != is.page || was.heading != is.heading));
            if page || was.ask != is.ask {
                // Another page (or a question over it): the list stands where that page's does,
                // and its rows come in from the side it lies on.
                m.scroll.jump(scroll, now);
                m.knob = None;
                m.pulse = None;
                m.arrow = None;
                m.bump = None;
                if page {
                    let down = if pressed & super::NEXT_PAGE != 0 {
                        true
                    } else if pressed & super::PREV_PAGE != 0 {
                        false
                    } else {
                        is.page > was.page
                    };
                    m.cascade = Some(((0, is.lines.len()), if down { 1.0 } else { -1.0 }, now));
                }
            } else {
                m.scroll.aim(scroll, now);
                if let Some(lines) = unfolded(&was.lines, &is.lines) {
                    m.cascade = Some((lines, -0.7, now));
                } else if was.lines.len() != is.lines.len() {
                    m.cascade = None;
                }
                // A row whose value changed at a press or a click: its accent, its word, its
                // knob, and the toast. (Not what changes by itself: the Performance page's
                // figures every second, a number as it is typed, a slider as it is dragged.)
                let changed = (pressed != 0 && was.lines.len() == is.lines.len())
                    .then(|| {
                        (0..is.lines.len()).find(|&i| match (value_of(&was.lines[i]), value_of(&is.lines[i])) {
                            (Some(a), Some(b)) => a.0 == b.0 && (a.1 != b.1 || a.2 != b.2),
                            _ => false,
                        })
                    })
                    .flatten();
                if let Some(i) = changed {
                    use mudskipper_menu::view::Control::{Number, Switch};
                    m.pulse = Some((i, now));
                    // A switch's knob slides over, with a little spring to it; a slider's fill
                    // eases to its new length, without.
                    let ends = match (value_of(&was.lines[i]), value_of(&is.lines[i])) {
                        (Some((_, _, Switch(a))), Some((_, _, Switch(b)))) if a != b => Some((f32::from(u8::from(*a)), f32::from(u8::from(*b)), anim::KNOB)),
                        (Some((_, _, Number(a))), Some((_, _, Number(b)))) if a != b => Some((a.clamp(0.0, 1.0), b.clamp(0.0, 1.0), anim::FOCUS)),
                        _ => None,
                    };
                    if let Some((a, b, kind)) = ends {
                        // From where it is, if it was still on its way.
                        let mut knob = match m.knob.take().filter(|k| k.0 == i) {
                            Some((_, k)) if k.is(kind) => k,
                            _ => Spring::at(a, kind, 0.004, now),
                        };
                        knob.aim(b, now);
                        m.knob = Some((i, knob));
                    }
                    let mark = scene.marks.get(i).copied().unwrap_or(Mark::None);
                    let text = match mark {
                        Mark::Live => Some(&scene.words.applied),
                        Mark::Restart => Some(&scene.words.saved),
                        Mark::None => None,
                    };
                    if let Some(text) = text.filter(|t| !t.is_empty() && said.is_none()) {
                        let sign = if mark == Mark::Live { Sign::Applied } else { Sign::Saved };
                        let fps_before = if mark == Mark::Live { fps() } else { None };
                        m.toast(text.clone(), sign, undo.clone(), fps_before, now);
                    }
                }
                // The direction pressed: the value's arrow is pushed; a press that changed
                // nothing nudges the row against its end.
                let across = pressed & (super::LEFT | super::RIGHT);
                let along = pressed & (super::UP | super::DOWN);
                if across != 0 && !is.in_pages && is.ask.is_none() && is.choosing.is_none() {
                    m.arrow = Some((is.picked, across & super::RIGHT != 0, now));
                }
                let refused = said.as_ref().is_some_and(|x| x.0 == Sign::Refused);
                if (**old == scene || refused) && is.ask.is_none() && !is.in_pages {
                    if across != 0 {
                        m.bump = Some((is.picked, (if across & super::RIGHT != 0 { 1.0 } else { -1.0 }, 0.0), now));
                    } else if along != 0 && is.choosing.is_none() {
                        m.bump = Some((is.picked, (0.0, if along & super::DOWN != 0 { 1.0 } else { -1.0 }), now));
                    } else if refused {
                        m.bump = Some((is.picked, (1.0, 0.0), now));
                    }
                }
            }
            if let Some((sign, text)) = said {
                m.toast(text, sign, undo.filter(|_| sign != Sign::Refused), None, now);
            }
            lead(&mut m.ring, rest_ring, now);
            m.ring_on.aim(ring_strength(&scene), now);
            m.tab.aim(scene.view.page as f32, now);
            // (A way in still under way takes the details along when they are due.)
            let out = card_out(&scene) || paged.is_some();
            if !out {
                m.card_after = None;
                m.card.aim_as(anim::LEAVE, 0.0, now);
            } else if m.card_after.is_none() {
                m.card.aim_as(anim::CARD, 1.0, now);
            }
        }
        if self.scene.as_deref() != Some(&scene) {
            self.scene = Some(Arc::new(scene));
        }
        self.closing = None;
        self.shown = true;
    }

    /// The keys held now: their caps light, and fade once let go.
    fn keys(&mut self, held: u32, now: Instant) -> bool {
        let Some(m) = &mut self.motion else { return false };
        let mut changed = false;
        for (cap, bit) in m.caps.iter_mut().zip(CAP_BITS) {
            let down = held & bit != 0;
            if down != cap.0 {
                *cap = (down, (!down).then_some(now));
                changed = true;
            }
        }
        changed
    }

    // ------------------------------------------------------------ the painter's side

    /// What is to be painted at `now`. The canvas goes with it until [`Sheet::done`].
    fn plan(&mut self, now: Instant) -> Plan {
        let (w, h) = self.output;
        let Some(scene) = self.scene.clone().filter(|_| self.shown && self.closing.is_none() && !self.away && w >= 64 && h >= 36) else {
            return Plan::Wait(None);
        };
        let Some(m) = &mut self.motion else { return Plan::Wait(None) };
        m.tick(now);
        let caps = m.lit(now);
        // The achievements first while they are what the menu shows. (One on its way out goes as
        // it was.)
        let mut wait = None;
        let mut covered = false;
        if let Some(b) = self.book.as_mut().filter(|b| b.open) {
            covered = m.page.value(now) > 0.999;
            match b.plan(self.output, now, caps) {
                Ok(work) => {
                    self.away = true;
                    return Plan::Paint(work);
                }
                Err(until) => wait = until,
            }
        }
        match self.menu(scene, if covered { None } else { Some(caps) }, now) {
            Ok(work) => {
                self.away = true;
                Plan::Paint(work)
            }
            Err(until) => Plan::Wait(sooner(wait, Some(until))),
        }
    }

    /// What of the menu's own picture is to be painted, or how long there is nothing. Under the
    /// achievements (no `caps`) nothing on it moves but what is said of a change.
    fn menu(&mut self, scene: Arc<Scene>, caps: Option<[f32; CAPS]>, now: Instant) -> Result<Work, Duration> {
        // (The same scene: at most so often. Another one: at once.)
        let same = self.painted.as_ref().is_some_and(|p| Arc::ptr_eq(&p.0, &scene));
        if let Some(left) = self.face.left(now).filter(|_| same) {
            return Err(left);
        }
        if caps.is_some() && self.live_at.is_none_or(|t| !anim::during(t, now, anim::LIVE)) {
            self.live_at = Some(now);
            self.live = (self.live_from)().map(|l| Live { output: self.output, ..l });
        }
        let Some(m) = &mut self.motion else { return Err(anim::LIVE) };
        let pose = m.pose(now, self.live, caps.unwrap_or_default());
        let moves = m.paints(now);
        let g = Geo::of(self.output.0, self.output.1, &scene.view);
        let (size, see) = (g.size(), scene.view.see);
        let areas = match &self.painted {
            Some((was, at, _)) if self.face.kept(size, see) => draw::touched(g, (was, at), (&scene, &pose)),
            _ => vec![Area { x0: 0, y0: 0, x1: size.0, y1: size.1 }],
        };
        if areas.is_empty() {
            self.painted = Some((scene, pose, g));
            return Err(if moves { self.face.pace } else { anim::LIVE });
        }
        let (canvas, ground) = self.face.lend(size, see, now);
        Ok(Work::Menu(Box::new(Job { canvas, ground, g, output: self.output, scene, pose, areas, told: !same, hits: None, took: Duration::ZERO })))
    }

    /// Takes a picture back from the painter: what it painted is due at the next present. Gives
    /// where a mouse can go on the menu's own, if that was found anew.
    fn done(&mut self, work: Work) -> Option<(u32, u32, Hits)> {
        self.away = false;
        if !self.shown {
            return None;
        }
        let side = self.scene.as_ref().map_or(Side::Right, |s| s.side);
        match work {
            Work::Menu(job) => return self.done_menu(*job),
            Work::Page(job) => {
                if let Some(b) = &mut self.book {
                    b.done(*job, side);
                }
            }
            Work::Medal(job) => {
                if let Some(b) = &mut self.book {
                    b.done_medal(*job);
                }
            }
        }
        None
    }

    fn done_menu(&mut self, job: Job) -> Option<(u32, u32, Hits)> {
        if let Some(ground) = job.ground {
            self.face.back(job.canvas, (job.scene.view.see, ground), job.areas, job.took);
        }
        let hits = job.hits.map(|mut hits| {
            // Where the drawers stand once they have come.
            let (main, card) = (job.g.main(), job.g.details());
            let at = place::place(job.g, job.output, job.scene.side, 1.0, if card_out(&job.scene) { 1.0 } else { 0.0 }, card[2] - card[0]);
            shift(&mut hits, card[0], (at.main[0], at.main[1]), (at.card[0] - card[0], at.card[1] - card[1]));
            let rect = |x: f32, y: f32, w: f32, h: f32| Rect { x0: x, y0: y, x1: x + w, y1: y + h };
            self.drawers = [
                rect(at.main[0], at.main[1], main[2], main[3]),
                if card_out(&job.scene) { rect(at.card[0], at.card[1], card[2] - card[0], card[3] - card[1]) } else { NOWHERE },
            ];
            self.hits.clone_from(&hits);
            (job.output.0, job.output.1, hits)
        });
        self.painted = Some((job.scene, job.pose, job.g));
        hits
    }

    // ------------------------------------------------------------ the present's side

    /// One present: hands over what the overlay lacks of the pictures and says where their parts
    /// stand. None once the menu has gone.
    fn present(&mut self, output: (u32, u32), fresh: [bool; SHEETS], now: Instant, put: Put) -> Option<Vec<Part>> {
        if !self.shown {
            return None;
        }
        if self.output != output {
            self.output = output;
            wake();
        }
        if let (Some(began), Some(m)) = (self.closing, &mut self.motion) {
            if !anim::during(began, now, anim::CARD_FIRST) && m.open.target() != 0.0 {
                m.open.aim_as(anim::LEAVE, 0.0, now);
            }
            let over = m.open.target() == 0.0 && m.open.value(now) < 0.006;
            if over || !anim::during(began, now, anim::CLOSE_LIMIT) {
                self.gone();
                return None;
            }
        }
        self.face.give(parts::MENU, fresh[parts::MENU], &mut *put);
        if let Some(b) = &mut self.book {
            b.face.give(parts::PAGE, fresh[parts::PAGE], &mut *put);
            b.medal.give(parts::MEDAL, fresh[parts::MEDAL], &mut *put);
        }
        let ready = match (&self.book, &self.motion) {
            // Opened on the achievements at once: their picture is what is waited for.
            (Some(b), Some(m)) if m.page.value(now) > 0.999 => b.face.given() && (m.begun || m.wide.target() == 0.0 || b.struck()),
            _ => self.face.given(),
        };
        if !ready {
            // Its first picture is still being painted.
            return Some(Vec::new());
        }
        let parts = self.parts(now);
        // The achievements' page has gone from sight: its memory goes too.
        let away = |m: &Motion| m.page.target() == 0.0 && !m.page.moving(now);
        if self.closing.is_none() && self.book.as_ref().is_some_and(|b| !b.open) && self.motion.as_ref().is_some_and(away) {
            self.shut();
            put(parts::PAGE, (0, 0), &[], None);
            put(parts::MEDAL, (0, 0), &[], None);
        }
        Some(parts)
    }
}
/// Boxes of the canvas moved to where the drawer they are on stands: those left of `card` by
/// `main`, the others by `details`.
fn shift(hits: &mut Hits, card: f32, main: (f32, f32), details: (f32, f32)) {
    let by = |r: &mut Rect| {
        let (dx, dy) = if r.x0 < card { main } else { details };
        r.x0 += dx;
        r.x1 += dx;
        r.y0 += dy;
        r.y1 += dy;
    };
    for (r, _) in hits.tabs.iter_mut().chain(&mut hits.rows).chain(&mut hits.tracks).chain(&mut hits.buttons) {
        by(r);
    }
    for (r, _, _) in &mut hits.arrows {
        by(r);
    }
    if let Some(r) = &mut hits.list {
        by(r);
    }
}

// ---------------------------------------------------------------- the two threads

static SHEET: Mutex<Sheet> = Mutex::new(Sheet::new());
/// The painter is woken with it: something to paint, or the output's size known.
static WAKE: Condvar = Condvar::new();

fn sheet() -> std::sync::MutexGuard<'static, Sheet> {
    SHEET.lock().unwrap_or_else(|e| e.into_inner())
}

fn wake() {
    WAKE.notify_all();
}

/// The painter's thread, started the first time; false if it cannot be.
fn started() -> bool {
    static THREAD: OnceLock<bool> = OnceLock::new();
    *THREAD.get_or_init(|| {
        std::thread::Builder::new()
            .name("cmac-menu".into())
            .spawn(painter)
            .inspect_err(|e| tracing::warn!(error = %e, "settings menu: no thread to paint it on; shown without motion"))
            .is_ok()
    })
}

fn painter() {
    let mut sh = sheet();
    loop {
        match sh.plan(Instant::now()) {
            Plan::Wait(None) => sh = WAKE.wait(sh).unwrap_or_else(|e| e.into_inner()),
            Plan::Wait(Some(d)) => sh = WAKE.wait_timeout(sh, d).unwrap_or_else(|e| e.into_inner()).0,
            Plan::Paint(work) => {
                drop(sh);
                // A fault in the painting is said once and the menu is shown another way from
                // then on; it never takes the game down with it.
                let painted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work.paint()));
                sh = sheet();
                match painted {
                    Ok(work) => {
                        if let Some((w, h, hits)) = sh.done(work) {
                            super::look::keep_hits(w, h, hits);
                        }
                    }
                    Err(_) => {
                        tracing::warn!("settings menu: its painting failed; shown without motion from now on");
                        BROKEN.store(true, Atomic::Relaxed);
                        FELL.store(sh.shown && sh.closing.is_none(), Atomic::Relaxed);
                        sh.away = false;
                        sh.gone();
                    }
                }
            }
        }
    }
}

/// The sheet as the overlay asks it at each present.
struct Owner;

impl Staged for Owner {
    fn step(&self, output: (u32, u32), fresh: [bool; SHEETS], put: Put) -> Option<Vec<Part>> {
        let mut sh = sheet();
        if let Some(p) = pointer(output) {
            sh.pointer = p;
        }
        sh.present(output, fresh, Instant::now(), put)
    }
}

// ---------------------------------------------------------------- the pointer

/// Where the mouse's pointer was moved to last, in 65,535ths of the window's client area across
/// and down, and a bit that says so; and the area's size.
static POINTER: AtomicU64 = AtomicU64::new(0);
static CLIENT: AtomicU64 = AtomicU64::new(0);
const MOVED: u64 = 1 << 63;

/// The mouse moved to `(x, y)` of a window `w` x `h` while the menu is open (the window's own
/// thread: two stores and no lock).
pub(crate) fn pointed(x: f32, y: f32, w: f32, h: f32) {
    if w < 1.0 || h < 1.0 {
        return;
    }
    let share = |v: f32, of: f32| (v / of * 65535.0).clamp(0.0, 65535.0) as u64;
    let at = share(x, w) << 16 | share(y, h);
    // (Windows says so too where the pointer did not move, after a click or a change of windows:
    // the keys keep their say then.)
    if POINTER.load(Atomic::Relaxed) & !MOVED == at {
        return;
    }
    CLIENT.store((w as u64) << 32 | h as u64, Atomic::Relaxed);
    POINTER.store(MOVED | at, Atomic::Release);
}

/// The pointer's new place on an output of this size, in pixels, if it moved since it was asked.
#[allow(clippy::option_option)]
fn pointer(output: (u32, u32)) -> Option<Option<(f32, f32)>> {
    let p = POINTER.load(Atomic::Acquire);
    if p & MOVED == 0 {
        return None;
    }
    POINTER.store(p & !MOVED, Atomic::Relaxed);
    let client = CLIENT.load(Atomic::Relaxed);
    let [l, t, sw, sh] = cmac_gpu::planes::picture_area([(client >> 32) as u32, client as u32], output);
    let at = |v: u64| (v & 0xFFFF) as f32 / 65535.0;
    // (As a click is taken, `look::click`.)
    Some(Some(((at(p >> 16) - l) * output.0 as f32 / sw, (at(p) - t) * output.1 as f32 / sh)))
}

// ---------------------------------------------------------------- for the menu

/// Whether the menu can be painted this way here: the painting has not failed in this run, the
/// card can place its parts and text can be painted.
pub(super) fn able() -> bool {
    !BROKEN.load(Atomic::Relaxed) && cmac_gpu::overlay::stage::possible() && canvas::ready()
}

/// Shows `scene` from the next present on. False if text cannot be painted here, or the card
/// cannot place it; the caller then shows the menu another way. `fps` reads the frame rate, asked
/// for only when a change that applies at once is shown.
pub(super) fn show(scene: Scene, now: Instant, fps: impl FnOnce() -> Option<f32>) -> bool {
    if !able() || !started() {
        return false;
    }
    let mut sh = sheet();
    // (Closing on its own while this one waited: shown anew then.)
    let anew = !sh.shown || sh.closing.is_some();
    if let Some(output) = cmac_gpu::overlay::output() {
        sh.output = output;
    }
    sh.live_from = live;
    sh.take(scene, now, fps);
    // (The lock is held over the overlay's call, so that a closing that ends on the presenting
    // thread cannot take the picture away after this has shown it.)
    if anew && !cmac_gpu::overlay::show_staged(Arc::new(Owner)) {
        sh.gone();
        return false;
    }
    wake();
    true
}

/// The header's frame rate, from the figures F3 shows too.
fn live() -> Option<Live> {
    let l = cmac_gpu::overlay::perf::live()?;
    Some(Live {
        fps: l.fps.round() as i32,
        shown: l.shown.map(|v| v.round() as i32),
        tenths: (l.frame_ms * 10.0).round() as i32,
        // (In steps, so that the line does not breathe with every reading.)
        top: ((l.median_ms * 2.2 / 4.0).ceil() * 4.0).clamp(8.0, 200.0),
        spike: l.median_ms * 1.5,
        output: (0, 0),
    })
}

/// The menu closed: true if the sheet lets its drawers go and takes itself away after, false if
/// the caller has to take it away now.
pub(super) fn close(now: Instant) -> bool {
    sheet().close(now)
}

/// Something else is shown in the middle, or nothing: the sheet has no say there any more.
pub(super) fn forget() {
    let mut sh = sheet();
    sh.pressed = 0;
    if sh.shown {
        sh.gone();
    }
}

/// Whether a closing picture outlived its limit (the presents stopped, say): the caller takes
/// it away. A second guard beside the present's own.
pub(super) fn overdue(now: Instant) -> bool {
    sheet().overdue(now)
}

/// How far a list of `lines` stands scrolled so that the one picked shows, from `previous`.
pub(super) fn scroll(lines: &[mudskipper_menu::side::SideLine], picked: usize, previous: f32) -> f32 {
    draw::scroll_to(lines, picked, previous)
}

/// Whether the sheet is what shows, and `(x, y)` of the output is on neither of its drawers: a
/// click there is a click on the game.
pub(super) fn beside(x: f32, y: f32) -> bool {
    let sh = sheet();
    let drawers = sh.book.as_ref().filter(|b| b.open).map_or(sh.drawers, |b| b.drawers);
    sh.shown && sh.closing.is_none() && drawers[0].x1 > 0.0 && !drawers.iter().any(|d| d.contains(x, y))
}

/// Says `text` with the scene shown next (a change refused, taken back, or of many rows at once).
pub(super) fn tell(sign: Sign, text: String) {
    let mut sh = sheet();
    if sh.shown {
        sh.said = Some((sign, text));
    }
}

/// Whether the last change can be taken back: said at the end of what is said of it.
pub(super) fn can_undo(yes: bool) {
    sheet().undo = yes;
}

/// Whether `(x, y)` of the output is on what is said of a change that can be taken back.
pub(super) fn on_toast(x: f32, y: f32) -> bool {
    let sh = sheet();
    let (Some((scene, pose, g)), Some(m)) = (&sh.painted, &sh.motion) else { return false };
    let (Some(t), Some(shown)) = (&m.toast, &pose.toast) else { return false };
    if t.leaving || t.undo.is_none() || sh.closing.is_some() {
        return false;
    }
    let card = g.details();
    let at = place::place(*g, sh.output, scene.side, 1.0, 1.0, card[2] - card[0]);
    let (b, from) = (draw::pill_box(*g, scene.side, shown), g.pill_room());
    let (x, y) = (x - at.card[0] + from[0], y - at.main[1]);
    b[0] <= x && x < b[2] && b[1] <= y && y < b[3]
}

/// For the tests of the menu's pages: `scene` painted at rest for an output `w` x `h`, with
/// where a mouse can go, checked against the picture; written as a picture where
/// `MUD_MENU_SHOT` names a folder.
#[cfg(test)]
pub(super) fn checked(scene: &Scene, w: u32, h: u32, name: &str) {
    tests::checked(scene, w, h, name);
}

/// The menu's keys as held at this poll, and the ones that acted (`act`): the caps light, and
/// the scene shown next knows what was pressed.
pub(super) fn keys(held: u32, act: u32, now: Instant) {
    let mut sh = sheet();
    if !sh.shown || sh.closing.is_some() {
        return;
    }
    sh.pressed = act;
    if act != 0 {
        // The keys have the menu again: the pointer's light goes.
        sh.pointer = None;
    }
    if sh.keys(held, now) {
        wake();
    }
}

/// A click that acted as `act`: its cap blinks, and the scene shown next knows.
pub(super) fn tap(act: u32, now: Instant) {
    let mut sh = sheet();
    sh.pressed = act;
    if let Some(m) = &mut sh.motion {
        for (cap, bit) in m.caps.iter_mut().zip(CAP_BITS) {
            if act & bit != 0 && !cap.0 {
                cap.1 = Some(now);
            }
        }
    }
}

/// Whether the frame rate is wanted now, a second after a change that applied at once.
pub(super) fn fps_due(now: Instant) -> bool {
    let mut sh = sheet();
    let Some(t) = sh.motion.as_mut().and_then(|m| m.toast.as_mut()) else { return false };
    if t.fps_before.is_some() && !t.fps_asked && !anim::during(t.began, now, anim::FPS_AFTER) {
        t.fps_asked = true;
        return true;
    }
    false
}

/// The frame rate asked for by [`fps_due`]: its change since is shown when it is a frame or more.
pub(super) fn fps_now(after: Option<f32>) {
    let mut sh = sheet();
    let Some(t) = sh.motion.as_mut().and_then(|m| m.toast.as_mut()) else { return };
    if let (Some(before), Some(after)) = (t.fps_before, after) {
        let by = (after - before).round() as i32;
        t.fps = (by != 0).then_some(by);
        wake();
    }
}
