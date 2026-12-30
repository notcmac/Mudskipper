//! `FrameId`, the per-frame record ring ([`MvFrame`]), the frame state machine (interfaces §1.3, L02).
//!
//! Ids: `FrameId(n)` is the title's n-th presented real frame, counted from 1 (`FrameId(0)` never names a
//! frame). The submit thread submits N+1's lists after N's present, so [`Ring::begin_submit`] names
//! `last + 1` and [`Ring::presented`] then moves `last` onto that same id. Ids only grow: [`Ring::reset`]
//! clears the records but keeps the count, so an id from before a reset never names a frame after it.
//!
//! State of a record: absent → submitting (made by `begin_submit`, `presented_at` None) → presented
//! (`presented_at` set) → overwritten when the ring wraps (id + 4). Every field but `id` is written by the
//! lane named on it. Nothing here runs unless a Mud-Vision path calls it, so with every switch off the
//! ring is never touched.

/// The title's present count when its frame N was presented (one per real frame). N+1's lists are
/// submitted after N's present on the submit thread, so the count at submission names N+1 as `last + 1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct FrameId(pub u64);

/// A fence value of a host queue whose `Signal` call has returned (the only kind any lane may `Wait` on).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Sent {
    pub queue: usize,
    pub value: u64,
}

/// What Mud-Vision holds per real frame (a ring of 4).
pub(crate) struct MvFrame {
    pub id: FrameId,
    /// CPU time of N's Present call (pacer).
    pub presented_at: Option<std::time::Instant>,
    /// N's display time when known (present.rs: fence + frame statistics).
    pub shown_at: Option<std::time::Instant>,
    /// Our fence behind N's kept/hudless copies (dlssfg `sent`).
    #[allow(dead_code)] // (Nothing fills it yet: slides wait on `mv_ready`.)
    pub picture_ready: Option<Sent>,
    /// N's phase-82 copy done (inputs.rs).
    pub mv_ready: Option<Sent>,
    /// M3, end of phase 26.
    pub shadow_ready: Option<Sent>,
    /// N's velocity-pass camera (fgcamera).
    pub camera: Option<crate::fgcamera::Camera>,
    /// When it was read on the CPU (camera.rs).
    pub camera_read_qpc: Option<i64>,
    /// simstep.rs.
    pub sim_step_us: Option<u32>,
    /// Ring slot of inputs.rs textures (inputs.rs chooses it; 0 until then).
    pub slot: u8,
}

/// Records in the ring.
const LEN: usize = 4;

const EMPTY: MvFrame = MvFrame {
    id: FrameId(0),
    presented_at: None,
    shown_at: None,
    picture_ready: None,
    mv_ready: None,
    shadow_ready: None,
    camera: None,
    camera_read_qpc: None,
    sim_step_us: None,
    slot: 0,
};

/// The ring of 4 [`MvFrame`], indexed by `id % 4`.
pub(crate) struct Ring {
    frames: [MvFrame; LEN],
    /// The last presented id (0: none yet).
    last: u64,
}

static RING: std::sync::Mutex<Ring> = std::sync::Mutex::new(Ring::new());

pub(crate) fn ring() -> std::sync::MutexGuard<'static, Ring> {
    RING.lock().unwrap_or_else(|e| e.into_inner())
}

impl Ring {
    const fn new() -> Self {
        Ring { frames: [EMPTY; LEN], last: 0 }
    }

    fn index(id: FrameId) -> usize {
        (id.0 % LEN as u64) as usize
    }

    /// The record of `id`, made fresh if its slot holds another (older) frame.
    fn claim(&mut self, id: FrameId) -> &mut MvFrame {
        let f = &mut self.frames[Self::index(id)];
        if f.id != id {
            *f = MvFrame { id, ..EMPTY };
        }
        f
    }

    /// The frame whose lists are now being submitted (N+1 = last presented + 1). Called once per
    /// submission; the record is made on the first call and kept by the later ones.
    pub fn begin_submit(&mut self) -> FrameId {
        let id = FrameId(self.last + 1);
        self.claim(id);
        id
    }

    /// N presented (dlssfg hook): the count moves on by one, and that frame's record (made by
    /// `begin_submit`, or now if no submission was seen) gets `presented_at`.
    pub fn presented(&mut self, at: std::time::Instant) -> FrameId {
        self.last += 1;
        let id = FrameId(self.last);
        self.claim(id).presented_at = Some(at);
        id
    }

    /// The last presented frame (`FrameId(0)` before the first present).
    pub fn last(&self) -> FrameId {
        FrameId(self.last)
    }

    /// The record of `id` while the ring still holds it (the last 4 ids at most).
    pub fn get(&self, id: FrameId) -> Option<&MvFrame> {
        let f = &self.frames[Self::index(id)];
        (id.0 != 0 && f.id == id).then_some(f)
    }

    /// The record of `id` while the ring still holds it.
    pub fn get_mut(&mut self, id: FrameId) -> Option<&mut MvFrame> {
        let f = &mut self.frames[Self::index(id)];
        (id.0 != 0 && f.id == id).then_some(f)
    }

    /// Resize, chain remake, generator change: every record is dropped. The count is kept, so ids
    /// keep growing and an old id finds nothing.
    pub fn reset(&mut self) {
        self.frames = [EMPTY; LEN];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn submit_names_the_next_frame_and_present_lands_on_it() {
        let mut r = Ring::new();
        assert!(r.get(FrameId(0)).is_none());
        let n1 = r.begin_submit();
        assert_eq!(n1, FrameId(1));
        assert_eq!(r.begin_submit(), n1, "a second submission of the same frame keeps its id");
        r.get_mut(n1).unwrap().sim_step_us = Some(16_000);
        assert_eq!(r.begin_submit(), n1);
        assert_eq!(r.get(n1).unwrap().sim_step_us, Some(16_000), "later submissions keep the record");
        assert!(r.get(n1).unwrap().presented_at.is_none());
        let t = Instant::now();
        assert_eq!(r.presented(t), n1);
        let f = r.get(n1).unwrap();
        assert_eq!(f.presented_at, Some(t));
        assert_eq!(f.sim_step_us, Some(16_000));
        assert_eq!(r.begin_submit(), FrameId(2));
    }

    #[test]
    fn present_without_a_seen_submission_makes_the_record() {
        let mut r = Ring::new();
        let t = Instant::now();
        assert_eq!(r.presented(t), FrameId(1));
        assert_eq!(r.presented(t), FrameId(2));
        assert_eq!(r.get(FrameId(2)).unwrap().presented_at, Some(t));
        assert!(r.get(FrameId(1)).is_some());
    }

    #[test]
    fn ring_wraps_after_four() {
        let mut r = Ring::new();
        let t = Instant::now();
        for _ in 0..4 {
            let id = r.begin_submit();
            r.get_mut(id).unwrap().slot = (id.0 % 2) as u8;
            r.presented(t);
        }
        for n in 1..=4 {
            assert_eq!(r.get(FrameId(n)).unwrap().id, FrameId(n));
        }
        let n5 = r.begin_submit();
        assert_eq!(n5, FrameId(5));
        assert!(r.get(FrameId(1)).is_none(), "id 5 takes id 1's slot");
        assert!(r.get_mut(FrameId(1)).is_none());
        let f5 = r.get(n5).unwrap();
        assert!(f5.presented_at.is_none() && f5.sim_step_us.is_none() && f5.slot == 0, "fresh record");
        for n in 2..=4 {
            assert!(r.get(FrameId(n)).is_some());
        }
        assert!(r.get(FrameId(9)).is_none(), "a future id on the same slot is not found");
    }

    #[test]
    fn ids_keep_growing_across_reset() {
        let mut r = Ring::new();
        let t = Instant::now();
        r.begin_submit();
        r.presented(t);
        let n2 = r.begin_submit();
        r.presented(t);
        r.reset();
        assert!(r.get(FrameId(1)).is_none());
        assert!(r.get(n2).is_none(), "reset drops every record");
        let next = r.begin_submit();
        assert_eq!(next, FrameId(3), "ids are never reused after a reset");
        assert!(r.get(next).unwrap().presented_at.is_none());
        assert_eq!(r.presented(t), FrameId(3));
        // id 7 shares id 3's slot: a stale id from far back is never confused with it.
        assert!(r.get(FrameId(7)).is_none());
    }
}
