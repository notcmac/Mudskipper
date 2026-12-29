//! `FrameId`, the per-frame record ring ([`MvFrame`]), the frame state machine (interfaces §1.3, L02).
//! Skeleton: the ring holds nothing.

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
    /// Ring slot of inputs.rs textures.
    pub slot: u8,
}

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

/// The ring of 4 [`MvFrame`].
pub(crate) struct Ring {
    frames: [MvFrame; 4],
}

static RING: std::sync::Mutex<Ring> = std::sync::Mutex::new(Ring { frames: [EMPTY; 4] });

pub(crate) fn ring() -> std::sync::MutexGuard<'static, Ring> {
    RING.lock().unwrap_or_else(|e| e.into_inner())
}

impl Ring {
    /// The frame whose lists are now being submitted (N+1). Skeleton: `FrameId(0)`.
    pub fn begin_submit(&mut self) -> FrameId {
        FrameId(0)
    }
    /// N presented (dlssfg hook). Skeleton: `FrameId(0)`.
    pub fn presented(&mut self, at: std::time::Instant) -> FrameId {
        FrameId(0)
    }
    pub fn get(&self, id: FrameId) -> Option<&MvFrame> {
        None
    }
    pub fn get_mut(&mut self, id: FrameId) -> Option<&mut MvFrame> {
        None
    }
    /// Resize, chain remake, generator change.
    pub fn reset(&mut self) {}
}
