//! One painted picture between the painter's thread and the presents (2026-12-22): the canvas,
//! which is lent to the painter while it paints, what lies under everything on it, and what of it
//! the overlay does not have yet. The menu's own picture is one, the achievements' page over it
//! another, an opened one's medal a third.

use std::sync::Arc;
use std::time::{Duration, Instant};

use cmac_gpu::overlay::stage::Put;

use super::anim;
use super::canvas::{Area, Canvas, Px};

/// What the overlay lacks of a canvas.
enum Fresh {
    Whole,
    Areas(Vec<Area>),
}

/// `K` is what its ground depends on besides its size.
pub(super) struct Surface<K> {
    /// None of it while the painter has it.
    pub(super) canvas: Option<Canvas>,
    pub(super) ground: Option<(K, Arc<Vec<Px>>)>,
    fresh: Option<Fresh>,
    /// The overlay has a picture of the canvas as it is laid out now.
    given: bool,
    last_step: Option<Instant>,
    /// The least time to the next painting: longer where one takes long.
    pub(super) pace: Duration,
}

impl<K: Copy + PartialEq> Surface<K> {
    pub(super) const fn new() -> Self {
        Self { canvas: None, ground: None, fresh: None, given: false, last_step: None, pace: anim::STEP }
    }

    /// Whether it is laid out for this size and stands on this ground.
    pub(super) fn kept(&self, (w, h): (i32, i32), key: K) -> bool {
        self.canvas.as_ref().is_some_and(|c| (c.w, c.h) == (w, h)) && self.ground.as_ref().is_some_and(|g| g.0 == key)
    }

    /// How long it is until it may be painted again.
    pub(super) fn left(&self, now: Instant) -> Option<Duration> {
        let gone = now.saturating_duration_since(self.last_step?);
        self.pace.checked_sub(gone).filter(|d| !d.is_zero())
    }

    /// The canvas for the painter, and its ground if it has the one asked for.
    pub(super) fn lend(&mut self, (w, h): (i32, i32), key: K, now: Instant) -> (Canvas, Option<Arc<Vec<Px>>>) {
        self.last_step = Some(now);
        let canvas = self.canvas.take().filter(|c| (c.w, c.h) == (w, h));
        if canvas.is_none() {
            self.ground = None;
            self.given = false;
            self.fresh = None;
        }
        (canvas.unwrap_or_else(|| Canvas::new(w, h)), self.ground.take().filter(|g| g.0 == key).map(|g| g.1))
    }

    /// Takes the canvas back: `areas` of it were painted, in this time.
    pub(super) fn back(&mut self, canvas: Canvas, ground: (K, Arc<Vec<Px>>), areas: Vec<Area>, took: Duration) {
        self.pace = (took * 2).max(anim::STEP);
        let whole = canvas.whole();
        self.fresh = Some(match self.fresh.take() {
            Some(Fresh::Whole) => Fresh::Whole,
            _ if !self.given || areas.contains(&whole) => Fresh::Whole,
            Some(Fresh::Areas(mut a)) => {
                a.extend(areas);
                Fresh::Areas(a)
            }
            None => Fresh::Areas(areas),
        });
        self.ground = Some(ground);
        self.canvas = Some(canvas);
    }

    /// At a present: hands the overlay's picture `which` what it lacks of the canvas; all of it
    /// where it has none (`anew`).
    pub(super) fn give(&mut self, which: usize, anew: bool, put: Put) {
        if anew {
            self.given = false;
        }
        let Some(c) = &self.canvas else { return };
        let size = (c.w as u32, c.h as u32);
        match self.fresh.take() {
            _ if !self.given => put(which, size, &c.px, None),
            Some(Fresh::Whole) => put(which, size, &c.px, None),
            Some(Fresh::Areas(a)) => {
                let areas: Vec<[u32; 4]> = a.iter().map(|a| [a.x0 as u32, a.y0 as u32, a.x1 as u32, a.y1 as u32]).collect();
                put(which, size, &c.px, Some(&areas));
            }
            None => {}
        }
        self.given = true;
    }

    /// Whether the overlay has a picture of it to show.
    pub(super) fn given(&self) -> bool {
        self.given
    }

    /// Its memory is let go.
    pub(super) fn drop_all(&mut self) {
        *self = Self::new();
    }
}
