//! The pop-up of an unlocked achievement (2026-12-22): its badge pops up at the bottom right, a
//! plate rolls out from behind it with the name and the score, a light passes over the badge, and
//! after some seconds it rolls up again. One at a time; what comes meanwhile waits its turn, and
//! all wait while the F1 menu is open. How long it stays (4.5 s) is the figure; its shape, motion
//! and painting are Mudskipper's own.
//!
//! Painted by a thread of its own, sixty pictures a second at the most while it moves and none
//! while it stands; a present takes the picture that is ready
//! (`cmac_gpu::overlay::toast_achievement`).

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use cmac_core::i18n::{format as with_values, text as t};
use cmac_gpu::overlay::toast_achievement as place;
use mudskipper_menu::achievements::{self as shared, CROWN, How, Seen, Store};

use super::super::anim::{self, Spring};
use super::super::canvas::Px;
use super::super::draw::awards::{self as draw, Toast, ToastAt};
use crate::achievements::live::News;

/// How long it stays once it is out.
const STAYS: Duration = Duration::from_millis(4500);
/// The plate rolls out this long after the badge began to come; the light passes from here.
const OPENS: Duration = Duration::from_millis(170);
const SHINES: Duration = Duration::from_millis(560);
const SHINE: Duration = Duration::from_millis(800);
/// By now everything has come to rest.
const RESTS: Duration = Duration::from_millis(1500);
/// It rolls up in this, and fades in this after.
const ROLLS: Duration = Duration::from_millis(240);
const FADES: Duration = Duration::from_millis(170);
/// With no present for this long (the game is minimised, say) it is given up: the list has it.
const GIVES_UP: Duration = Duration::from_secs(20);
/// The most that wait.
const MOST: usize = 12;

static QUEUE: Mutex<VecDeque<News>> = Mutex::new(VecDeque::new());
static WAKE: Condvar = Condvar::new();

/// The pop-up on the screen: which one, the output it is for, and a picture ready for it.
struct Shown {
    id: u32,
    output: Option<(u32, u32)>,
    ready: Option<(u32, u32, Vec<Px>)>,
}

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

fn shown() -> std::sync::MutexGuard<'static, Option<Shown>> {
    SHOWN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Says `news` to the player, by the options. Returns at once.
pub(crate) fn announce(news: News) {
    static STARTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let started = STARTED.get_or_init(|| std::thread::Builder::new().name("cmac-achievement-popup".into()).spawn(run).is_ok());
    if !started {
        tracing::warn!("achievements: no thread for their pop-ups");
        return;
    }
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if queue.len() < MOST {
        queue.push_back(news);
        WAKE.notify_one();
    }
}

/// The achievement whose pop-up shows now, taken by F1; the pop-up goes.
pub(super) fn take_shown() -> Option<u32> {
    shown().take().map(|s| s.id)
}

/// What the pop-up of `news` says.
pub(super) fn said(news: News, store: &Store, key: bool) -> Toast {
    use crate::modules::gameinput::mouse::hotkeys::{Hotkey, named};
    let chinese = cmac_core::i18n::language().starts_with("zh");
    match news {
        News::Unlocked(id) => {
            // (Told by the store, which has it by now; complete in any case.)
            let mut row = shared::row(store, id);
            row.seen = Seen { percent: 100, how: How::Unlocked(0) };
            let l = super::line(&row, true);
            let head = t(if id == CROWN { "achievements.toast.crown" } else { "achievements.toast" }).to_uppercase();
            Toast { head, name: l.name, about: l.about, badge: l.badge, metal: l.metal, score: l.score, step: None, key: key.then(|| named(Hotkey::Menu)).flatten(), chinese }
        }
        News::Step { id, done, steps } => {
            let mut row = shared::row(store, id);
            row.seen.percent = row.seen.percent.clamp(1, 99);
            let l = super::line(&row, false);
            let far = with_values("achievements.steps", &[&done, &steps]);
            Toast { head: String::new(), name: l.name, about: String::new(), badge: l.badge, metal: l.metal, score: 0, step: Some((far, l.percent)), key: None, chinese }
        }
    }
}

/// Where its parts stand `after` it began to come, leaving `since` then if it does. None once
/// it is gone.
pub(super) fn at(after: Duration, leaves: Option<Duration>, motion: bool) -> Option<ToastAt> {
    if !motion {
        return leaves.is_none().then_some(ToastAt { badge: 1.0, open: 1.0, shine: 1.0, solid: 1.0 });
    }
    // The springs know times as instants only.
    let zero = Instant::now();
    let come = |kind, from: Duration| {
        let mut s = Spring::at(0.0, kind, 0.002, zero);
        s.aim(1.0, zero);
        if after < from { 0.0 } else { s.value(zero + (after - from)) }
    };
    let mut out = ToastAt {
        badge: come(anim::TOAST, Duration::ZERO),
        open: come(anim::OPEN, OPENS),
        shine: (after.saturating_sub(SHINES).as_secs_f32() / SHINE.as_secs_f32()).clamp(0.0, 1.0),
        solid: 1.0,
    };
    if let Some(leaving) = leaves {
        if leaving >= ROLLS + FADES {
            return None;
        }
        out.open *= anim::eased(1.0, 0.0, zero, zero + leaving, ROLLS);
        out.solid = 1.0 - (leaving.saturating_sub(ROLLS).as_secs_f32() / FADES.as_secs_f32()).clamp(0.0, 1.0);
    }
    Some(out)
}

/// The overlay's painter: hands over the picture that is ready.
fn painted(w: u32, h: u32) -> Option<(u32, u32, Vec<Px>)> {
    let mut held = shown();
    let s = held.as_mut()?;
    if s.output != Some((w, h)) {
        s.output = Some((w, h));
        s.ready = None;
    }
    place::moves(false);
    s.ready.take()
}

fn run() {
    loop {
        let news = {
            let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                match queue.pop_front() {
                    Some(news) => break news,
                    None => queue = WAKE.wait(queue).unwrap_or_else(|e| e.into_inner()),
                }
            }
        };
        let (options, motion) = {
            let held = super::super::super::state();
            held.as_ref().map_or((super::OPTIONS.map(|o| o.1), true), |s| (super::options(s), super::look::motion()))
        };
        let wanted = match news {
            News::Unlocked(_) => options[0],
            News::Step { .. } => options[2],
        };
        if !wanted {
            continue;
        }
        // Not over the menu: it waits until that is closed, and a moment more.
        while place::menu_shows() {
            std::thread::sleep(Duration::from_millis(250));
            if !place::menu_shows() {
                std::thread::sleep(Duration::from_millis(400));
            }
        }
        use crate::modules::gameinput::{LastInput, last_input};
        let pad = last_input().is_some_and(|l| l != LastInput::KeyboardMouse);
        let store = crate::achievements::live::store().unwrap_or_default();
        let toast = said(news, &store, !pad);
        let id = match news {
            News::Unlocked(id) | News::Step { id, .. } => id,
        };
        let sound = (options[1] && matches!(news, News::Unlocked(_))).then_some(toast.metal);
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| play(id, &toast, sound, motion)));
        *shown() = None;
        place::hide();
        if done.is_err() {
            tracing::warn!(id, "achievements: the painting of a pop-up failed; the list has it");
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// Shows one from its coming to its going.
fn play(id: u32, toast: &Toast, sound: Option<mudskipper_menu::badge::Metal>, motion: bool) {
    *shown() = Some(Shown { id, output: None, ready: None });
    place::show(Arc::new(painted));
    let asked = Instant::now();
    // The first present says how large the output is.
    while shown().as_ref().is_some_and(|s| s.output.is_none()) {
        if asked.elapsed() > GIVES_UP {
            tracing::debug!(id, "achievements: no picture was presented; the pop-up is left out");
            return;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    if let Some(metal) = sound {
        super::chime::play(metal);
    }
    let began = Instant::now();
    let mut painted_for = None;
    loop {
        let step = Instant::now();
        let after = step - began;
        // F1 took it, or the menu was opened some other way: it goes at once.
        let Some(output) = shown().as_ref().map(|s| s.output) else { return };
        if place::menu_shows() {
            return;
        }
        let leaves = (after >= STAYS + OPENS).then(|| after - STAYS - OPENS);
        let Some(at) = at(after, leaves, motion) else { return };
        let moves = motion && (after < RESTS || leaves.is_some());
        if let Some((w, h)) = output.filter(|o| moves || painted_for != Some((*o, false))) {
            let picture = draw::toast(w, h, toast, at);
            if let Some(s) = shown().as_mut().filter(|s| s.output == Some((w, h))) {
                s.ready = Some(picture);
                place::moves(true);
            }
            painted_for = Some(((w, h), moves));
        }
        std::thread::sleep(if moves { anim::STEP.saturating_sub(step.elapsed()) } else { Duration::from_millis(30) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn it_comes_stands_still_and_goes() {
        let first = at(ms(0), None, true).unwrap();
        assert_eq!((first.badge, first.open, first.solid), (0.0, 0.0, 1.0));
        let early = at(ms(150), None, true).unwrap();
        assert!(early.badge > 0.8 && early.open == 0.0, "the badge comes first: {early:?}");
        assert!(at(ms(400), None, true).unwrap().open > 0.6);
        // At rest from RESTS on, so that nothing is painted again.
        let rest = ToastAt { badge: 1.0, open: 1.0, shine: 1.0, solid: 1.0 };
        for t in [RESTS, ms(2500), STAYS] {
            assert_eq!(at(t, None, true), Some(rest), "{t:?}");
        }
        // It rolls up, then fades, then is gone.
        let rolled = at(STAYS + ROLLS, Some(ROLLS), true).unwrap();
        assert!(rolled.open == 0.0 && rolled.solid == 1.0);
        assert!(at(STAYS, Some(ROLLS + FADES / 2), true).unwrap().solid < 0.6);
        assert_eq!(at(STAYS, Some(ROLLS + FADES), true), None);
        // Without motion it is there, then not.
        assert_eq!((at(ms(0), None, false), at(STAYS, Some(ms(0)), false)), (Some(rest), None));
    }

    /// What it says: a name, a score, and no key left unread.
    #[test]
    fn it_says_the_name_and_the_score() {
        let store = Store::default();
        let t = said(News::Unlocked(12), &store, true);
        assert!(t.score == 100 && t.step.is_none() && t.key.as_deref() == Some("F1"));
        assert!(!t.name.contains("achievement") && !t.head.contains("achievements."), "{t:?}");
        assert_ne!(t.name, super::super::words_of(12, true).0, "a secret one is named once it is unlocked");
        assert_ne!(said(News::Unlocked(CROWN), &store, false).head, t.head);
        let s = said(News::Step { id: 41, done: 13, steps: 52 }, &store, true);
        assert!(s.step.as_ref().is_some_and(|s| s.0.contains("13") && s.0.contains("52")) && s.key.is_none(), "{s:?}");
    }
}
