//! M3 reflections (interfaces §1.17, L24), behind `CMAC_AMD_MUDVISION_REFLECT` (off by default, and only under
//! the master on an AMD card).
//!
//! # Research note (2026-12-29, read in code and in the on-disk research; no capture taken)
//!
//! The question (PLAN.md M3, unknown 11): is there a separate reflection layer, and when is it final?
//!
//! - **Phase 18 "reflection map" is not a screen layer.** Its programs are the sky radiance cache
//!   (`CS_SkyRadianceCache` 9938c251a313fe28 and its chain, 8x8 groups, one 128² draw) [measured, research
//!   `next-plan/n1/onewave-3.md`]. It runs at about 0.4-2.0 ms of a 19 ms card frame, before the G-buffer
//!   (`lookahead/motion-timing.md` §2). It is a view-independent environment input to lighting, so warping it
//!   gives a slide nothing.
//! - **Phase 43 "mirror reflection"** (the phase table in `cmac-game` hooks) is the title's planar mirror pass.
//!   It is rare (interiors with mirrors) and was never seen in the 12-24 captures [unknown when it runs].
//! - **The screen reflections are phase 11's ray-traced chain** (`cut-plan/raw/phase11-A11-raytracing.md` §2.1):
//!   the V-buffer trace (6d7fe7745ab9c6d8) feeds two per-material resolve groups (`CS_RaytracingResolve`, 162-220
//!   indirect dispatches each), and `CS_ApplyCombinedDeferred` ([`COMBINE_PROGRAM`]) folds the result into the
//!   lit scene. So a separate layer exists between the second resolve group and the combine [read in research;
//!   the exact SRV slot of the combine that holds it is unknown: needs one capture with resource ids].
//! - **It is final late:** phase 11 runs at about 13.1-16.0 ms of 19 (68-84 %), the combine near its end
//!   [measured order, scaled]. Slides 2-3 record at about 7-14 ms of N+1's card frame, so for nearly every slide
//!   N+1's layer is not ready. At most slide 3 can use it, the same way slide 3 may use the shadow mask
//!   (a bonus, gated by time). [estimate]
//! - **No hit distance is known**, so the plan's "virtual-depth reflection motion" cannot be computed; the
//!   shader uses a screen-space correction instead (`reflect.hlsl`) [design, estimate method].
//!
//! **Verdict:** the layer exists but is final too late for the main slides. The default stays "N's reflections
//! slide with their surface" (today's look). This module carries the plumbing so one flight can show whether
//! slide 3 ever gets the layer in time: a layer is only used when the hook that sees the combine's dispatch
//! reports it ([`at_combine`]), [`usable`] finds it final before the slide's record point, and the switch is on.
//! The slide pass asks for it itself (`slide.rs` `reflect_layer`, through [`for_slide`]) for mode-0 slides
//! of the newest N, and binds it at t13 with flag 4 only when it comes back.
//! Event 1013 `mudvision_reflect` (layer_found, used, frames) says how often; the detector warns on
//! layer_found 0 while the switch is on.
//!
//! Off (the default, and always on another card): [`wanted`] is false, nothing is stored, counted or emitted,
//! and [`usable`] returns `None`, so the slide's REFLECT flag is never set.
//!
//! **No effect yet:** nothing calls [`at_combine`], so with the switch on no layer is ever found and the picture
//! stays as it is; only the picture ring is off (`present.rs`), as with the other per-frame parts.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use super::events;
use super::frame::FrameId;

/// `CS_ApplyCombinedDeferred`: the phase-11 program that combines the ray-traced reflection resolves into the
/// lit scene; the reflection layer is one of its inputs [measured hash, cut-plan phase 11 research].
pub(crate) const COMBINE_PROGRAM: u64 = 0x5772_4872_8544_d74b;

/// The layer must be final this long before a slide's record point (the card's queue start delay plus the
/// copy of the slide's own inputs) [estimate].
pub(crate) const MARGIN_US: u32 = 300;

/// How often 1013 is emitted.
const WINDOW: Duration = Duration::from_secs(5);

/// Whether reflections are asked for: the master is on and `CMAC_AMD_MUDVISION_REFLECT=1`.
pub(crate) fn wanted() -> bool {
    super::on() && super::config().reflect
}

/// Whether `program` is the combine that reads the reflection layer. Pure.
pub(crate) fn is_combine(program: u64) -> bool {
    program == COMBINE_PROGRAM
}

/// Whether a layer final at `final_us` (µs from the frame's Start stamp) is usable by a slide recorded at
/// `record_us` (µs from the same Start). Pure.
pub(crate) fn in_time(final_us: u32, record_us: u32) -> bool {
    final_us.checked_add(MARGIN_US).is_some_and(|ready| ready <= record_us)
}

/// Whether a held layer of frame `id`, final at `final_us` (None: not stamped), serves frame `n`'s slide recorded at
/// `record_us`: the same frame, stamped, and in time. Pure.
fn serves(id: FrameId, final_us: Option<u32>, n: FrameId, record_us: u32) -> bool {
    id == n && final_us.is_some_and(|f| in_time(f, record_us))
}

/// One remembered layer.
struct Held {
    id: FrameId,
    layer: ID3D12Resource,
    /// µs from the frame's Start stamp when the layer is final (the combine's dispatch), if stamped.
    final_us: Option<u32>,
    used: bool,
}

/// The 1013 window: frames seen, frames with a layer, frames whose layer a slide used. Pure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Window {
    pub frames: u64,
    pub found: u64,
    pub used: u64,
    pub start: Option<Instant>,
}

impl Window {
    /// One real frame ended. Returns 1013's `p` (layer_found, used, frames, 0) once [`WINDOW`] has passed since
    /// the window began, and starts a new window.
    pub(crate) fn frame(&mut self, found: bool, used: bool, now: Instant) -> Option<[u64; 4]> {
        let start = *self.start.get_or_insert(now);
        self.frames += 1;
        self.found += u64::from(found);
        self.used += u64::from(used && found);
        if now.duration_since(start) < WINDOW {
            return None;
        }
        let p = [self.found, self.used, self.frames, 0];
        *self = Window { start: Some(now), ..Window::default() };
        Some(p)
    }
}

struct State {
    /// The last two frames' layers (N and N+1).
    held: [Option<Held>; 2],
    window: Window,
}

static STATE: Mutex<State> = Mutex::new(State { held: [None, None], window: Window {
    frames: 0,
    found: 0,
    used: 0,
    start: None,
} });

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where frame `id`'s layer is kept (a ring of 2).
fn slot(id: FrameId) -> usize {
    (id.0 % 2) as usize
}

/// The dispatch hook (nothing calls it yet, so the switch has no effect on the picture): the combine
/// program of frame `id` was recorded with `layer` as its reflection input, final at `final_us` from the
/// frame's Start when stamped. Nothing unless [`wanted`] and `program` is [`COMBINE_PROGRAM`].
#[allow(dead_code)] // (No call site yet: which input of the combine holds the layer is not known.)
pub(crate) fn at_combine(program: u64, id: FrameId, layer: &ID3D12Resource, final_us: Option<u32>) {
    if !wanted() || !is_combine(program) {
        return;
    }
    state().held[slot(id)] = Some(Held { id, layer: layer.clone(), final_us, used: false });
}

/// Frame `n`'s reflection layer, if one was reported for that frame. `None` while off.
#[cfg(test)] // (The slide pass picks N+1's layer itself: `for_slide`.)
pub(crate) fn layer_for(n: FrameId) -> Option<ID3D12Resource> {
    if !wanted() {
        return None;
    }
    let s = state();
    s.held[slot(n)].as_ref().filter(|h| h.id == n).map(|h| h.layer.clone())
}

/// Frame `n`'s layer for a slide recorded at `record_us` (µs from `n`'s Start stamp): only when the layer is
/// stamped final in time ([`in_time`]). Marks the frame as used (for 1013). `None` while off.
pub(crate) fn usable(n: FrameId, record_us: u32) -> Option<ID3D12Resource> {
    if !wanted() {
        return None;
    }
    let mut s = state();
    let h = s.held[slot(n)].as_mut().filter(|h| serves(h.id, h.final_us, n, record_us))?;
    h.used = true;
    Some(h.layer.clone())
}

/// Where a slide recorded at `now` sits in N+1's card frame, µs from N+1's Start stamp, taking N's shown time
/// as that Start (as `present.rs` plans N+1's motion: shown_n + GbufEnd). The slide runs on the card after it is
/// recorded, so this is early, never late: the layer test errs toward "not in time". [estimate] Pure.
pub(crate) fn record_us(shown_n: Instant, now: Instant) -> u32 {
    u32::try_from(now.saturating_duration_since(shown_n).as_micros()).unwrap_or(u32::MAX)
}

/// The slide pass's call (`slide.rs` `reflect_layer`): N+1's layer (`n1`) for a slide of N recorded `now`, N
/// shown at `shown_n`; only when stamped final in time ([`usable`]). `None` while off.
pub(crate) fn for_slide(n1: FrameId, shown_n: Instant, now: Instant) -> Option<ID3D12Resource> {
    if !wanted() {
        return None;
    }
    usable(n1, record_us(shown_n, now))
}

/// Once per real frame `n` (after its slides): counts the frame and emits 1013 every 5 s. Nothing while off.
pub(crate) fn frame_done(n: FrameId) {
    if !wanted() {
        return;
    }
    let p = {
        let mut s = state();
        let (found, used) = s.held[slot(n)].as_ref().filter(|h| h.id == n).map_or((false, false), |h| (true, h.used));
        s.window.frame(found, used, Instant::now())
    };
    if let Some(p) = p {
        events::emit(events::REFLECT, 0, p);
    }
}

/// Resize, chain remake, generator change: forget the layers (the window keeps counting).
pub(crate) fn reset() {
    state().held = [None, None];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default() {
        // Skeleton switches (and any non-AMD card): nothing is asked, so nothing is returned or stored.
        assert!(!wanted());
        assert!(layer_for(FrameId(3)).is_none());
        assert!(usable(FrameId(3), u32::MAX).is_none());
        frame_done(FrameId(3)); // no emit while off (emit would assert in debug before L21 merges)
        assert_eq!(state().window, Window::default());
    }

    #[test]
    fn combine_hash() {
        assert!(is_combine(0x577248728544d74b));
        assert!(!is_combine(0x9938c251a313fe28), "phase 18's sky radiance cache is not the layer");
        assert!(!is_combine(0));
    }

    #[test]
    fn in_time_needs_the_margin() {
        assert!(in_time(15_000, 15_300));
        assert!(!in_time(15_000, 15_299));
        assert!(!in_time(15_000, 9_000), "slide 2 at ~9 ms never gets phase 11's layer");
        assert!(!in_time(u32::MAX, u32::MAX), "no overflow");
        assert!(in_time(0, MARGIN_US));
    }

    #[test]
    fn window_emits_every_five_seconds() {
        let t0 = Instant::now();
        let mut w = Window::default();
        assert_eq!(w.frame(true, true, t0), None);
        assert_eq!(w.frame(false, true, t0 + Duration::from_secs(1)), None, "used without a layer is not used");
        assert_eq!(w.frame(true, false, t0 + Duration::from_secs(2)), None);
        assert_eq!(w.frame(true, true, t0 + Duration::from_secs(5)), Some([3, 2, 4, 0]));
        // A new window began at 5 s.
        assert_eq!(w, Window { start: Some(t0 + Duration::from_secs(5)), ..Window::default() });
        assert_eq!(w.frame(false, false, t0 + Duration::from_secs(9)), None);
        assert_eq!(w.frame(false, false, t0 + Duration::from_secs(10)), Some([0, 0, 2, 0]));
    }

    #[test]
    fn record_point_from_ns_shown_time() {
        let t0 = Instant::now();
        assert_eq!(record_us(t0, t0 + Duration::from_micros(15_300)), 15_300);
        assert_eq!(record_us(t0 + Duration::from_millis(1), t0), 0, "before N was shown: 0, never wraps");
        assert_eq!(record_us(t0, t0 + Duration::from_secs(100_000)), u32::MAX, "saturates");
        // A slide 9 ms after N was shown never gets a layer final at 15 ms; one at 15.3 ms does.
        assert!(!in_time(15_000, record_us(t0, t0 + Duration::from_millis(9))));
        assert!(in_time(15_000, record_us(t0, t0 + Duration::from_micros(15_300))));
    }

    #[test]
    fn a_layer_serves_only_its_own_frame_stamped_in_time() {
        assert!(serves(FrameId(9), Some(14_000), FrameId(9), 14_300));
        assert!(!serves(FrameId(5), Some(14_000), FrameId(9), 14_300), "another frame's layer (ring slot reused)");
        assert!(!serves(FrameId(9), None, FrameId(9), u32::MAX), "unstamped: never trusted");
        assert!(!serves(FrameId(9), Some(14_000), FrameId(9), 14_299), "inside the margin");
    }

    #[test]
    fn for_slide_is_none_while_off() {
        let t0 = Instant::now();
        assert!(for_slide(FrameId(8), t0, t0 + Duration::from_secs(1)).is_none());
        assert_eq!(state().window, Window::default(), "nothing counted while off");
    }

    #[test]
    fn ring_slots() {
        assert_eq!(slot(FrameId(4)), 0);
        assert_eq!(slot(FrameId(5)), 1);
        assert_ne!(slot(FrameId(7)), slot(FrameId(8)), "N and N+1 never share a slot");
    }
}
