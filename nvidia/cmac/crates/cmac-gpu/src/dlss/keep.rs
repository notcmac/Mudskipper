//! Super Resolution beside Ray Reconstruction (`crate::rr`): what a dispatch
//! that Ray Reconstruction does not draw gets, and how long the Super
//! Resolution feature that stands behind it is kept.
//!
//! Ported from vodka (skuza-oss/vodka), v0.9.0, commit e71f45a,
//! `crates/larp-gpu/src/dlss.rs` (`RrPicture`, `rr_hold_frames`, `SrIdle`,
//! `SrBackoff`, `SrMemory`, `keep_sr_room`, `prewarm_room`,
//! `should_prewarm_sr`, `standby_request`, `LIVE_RR`), GPL-3.0-or-later;
//! 2026-12-22. vodka keeps these in its feature slots; here they are a
//! context's own ([`PerContext`]), beside the slots this file's caller keeps as
//! they were.
//!
//! Nothing here acts while a Super Resolution feature is held: a dispatch Ray
//! Reconstruction misses is then drawn by it, as before 2026-12-22. On a card
//! with room (a budget of 10 GiB or more and 1 GiB of it free) the feature is
//! never let go, so nothing is made again in play ([`SrBackoff::next_hold`];
//! the test `the_owners_card_keeps_both_features_through_every_figure_of_its_log`).

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

use super::{Context, Ngx, Why, lock, make_feature};
use crate::object::This;

fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// What a context keeps for this file.
#[derive(Default)]
pub(super) struct PerContext {
    /// The last dispatch Ray Reconstruction drew: its number, the presents
    /// then and the output, published as one.
    last_rr: Mutex<Option<RrPicture>>,
    /// The run of dispatches Ray Reconstruction drew, for letting the Super
    /// Resolution feature go.
    idle: Mutex<SrIdle>,
    /// Why the Super Resolution feature was let go, for the line of the one
    /// made after it.
    let_go: Mutex<Option<&'static str>>,
}

// ---------------------------------------------------------------------------
// A dispatch Ray Reconstruction misses (vodka v0.9.0 `dispatch`, the rows A3
// and A4 of the audit).
// ---------------------------------------------------------------------------

/// How many dispatches in a row may keep the last Ray Reconstruction picture
/// while no Super Resolution feature is held (`CMAC_RR_HOLD_FRAMES`, 8 unless
/// set, at most 60; 0: none, as before 2026-12-22). Two presents without one
/// end the hold whatever this says ([`RrPicture::can_hold`]).
pub(super) fn hold_frames() -> u32 {
    static FRAMES: OnceLock<u32> = OnceLock::new();
    *FRAMES.get_or_init(|| hold_frames_of(std::env::var("CMAC_RR_HOLD_FRAMES").ok().as_deref()))
}

fn hold_frames_of(value: Option<&str>) -> u32 {
    value.and_then(|v| v.trim().parse().ok()).unwrap_or(8).min(60)
}

/// Since the start: dispatches that kept the last picture.
static RR_HELD: AtomicU64 = AtomicU64::new(0);
/// Since the start: dispatches the plain pass drew.
static PLAIN: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RrPicture {
    dispatch: u64,
    last_rr_present: u64,
    output: usize,
}

impl RrPicture {
    fn can_hold(self, hold: u64, dispatch: u64, present: u64, output: usize, rr_ready: bool, sr_resident: bool) -> bool {
        // A loading screen can present hundreds of frames without a single
        // upscale dispatch. Never extend either window on a held picture.
        rr_ready
            && !sr_resident
            && output == self.output
            && dispatch.checked_sub(self.dispatch).is_some_and(|gap| (1..=hold).contains(&gap))
            && present.checked_sub(self.last_rr_present).is_some_and(|gap| gap <= 2)
    }
}

/// What a dispatch gets that Ray Reconstruction did not draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Miss {
    /// Super Resolution draws it, as before 2026-12-22.
    Upscale,
    /// Nothing is drawn: the output keeps the last Ray Reconstruction
    /// picture, and the frame goes the way of an upscale that failed.
    Held,
    /// The plain pass drew it (`crate::sharpen::plain_upscale`): a menu over
    /// a world that is not drawn.
    Plain,
}

/// The decision of [`PerContext::missed`], without the plain pass's own
/// answer: `menu`, whether this dispatch is one the plain pass may draw
/// (`crate::rr::menu_frame`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Decision {
    Upscale,
    Hold,
    TryPlain,
}

#[allow(clippy::too_many_arguments)]
fn decide(
    last: Option<RrPicture>,
    hold: u64,
    dispatch: u64,
    present: u64,
    output: usize,
    rr_ready: bool,
    sr_resident: bool,
    menu: impl FnOnce() -> bool,
) -> Decision {
    // Without a picture of Ray Reconstruction's there is nothing to keep, and
    // with a Super Resolution feature held it draws the frame.
    let Some(last) = last.filter(|_| !sr_resident) else {
        return Decision::Upscale;
    };
    if last.can_hold(hold, dispatch, present, output, rr_ready, sr_resident) {
        return Decision::Hold;
    }
    // A brief hold has first refusal. For longer menu gaps a fresh picture
    // goes into the same target, Ray Reconstruction's history untouched.
    if menu() { Decision::TryPlain } else { Decision::Upscale }
}

impl PerContext {
    /// Ray Reconstruction drew dispatch `dispatch` into `output`.
    pub(super) fn reconstructed(&self, dispatch: u64, output: usize) {
        *locked(&self.last_rr) = Some(RrPicture { dispatch, last_rr_present: crate::queue::presented(), output });
    }

    /// Dispatch `dispatch` into `output` was not drawn by Ray Reconstruction:
    /// what it gets. `sr_resident`: the context holds a Super Resolution
    /// feature; `plain` records the plain pass and says whether it did.
    pub(super) fn missed(&self, dispatch: u64, output: usize, sr_resident: bool, plain: impl FnOnce() -> bool) -> Miss {
        let last = *locked(&self.last_rr);
        let present = crate::queue::presented();
        let hold = u64::from(hold_frames());
        match decide(last, hold, dispatch, present, output, crate::rr::ready(), sr_resident, crate::rr::menu_frame) {
            Decision::Upscale => Miss::Upscale,
            Decision::Hold => {
                let held = RR_HELD.fetch_add(1, Relaxed) + 1;
                if held <= 5 || held.is_multiple_of(100) {
                    tracing::info!(
                        held,
                        presents_since_rr = last.map_or(0, |last| present.saturating_sub(last.last_rr_present)),
                        "DLSS: held the last Ray Reconstruction picture for a brief miss (CMAC_RR_HOLD_FRAMES=0: Super \
                         Resolution draws such a frame)"
                    );
                }
                Miss::Held
            }
            Decision::TryPlain if plain() => {
                let drawn = PLAIN.fetch_add(1, Relaxed) + 1;
                if drawn == 1 || drawn.is_multiple_of(1000) {
                    tracing::info!(
                        drawn,
                        "DLSS: a menu frame without the world's G-buffer drawn by the plain upscale, no Super Resolution \
                         feature made for it (CMAC_RR_MENU_PLAIN=0: Super Resolution draws such a frame)"
                    );
                }
                Miss::Plain
            }
            Decision::TryPlain => Miss::Upscale,
        }
    }
}

// ---------------------------------------------------------------------------
// The Super Resolution feature beside a running Ray Reconstruction (vodka
// v0.9.0, the row A5 of the audit).
// ---------------------------------------------------------------------------

/// `CMAC_DLSS_KEEP_SR`: `1`/`true`/`on`/`yes` keeps the Super Resolution
/// feature for the whole run (as before 2026-12-22), `0`/`false`/`off`/`no`
/// lets it go at Ray Reconstruction's first frame. Unset or anything else:
/// by the card's memory ([`SrBackoff::next_hold`]).
pub(super) fn keep_sr_with_rr() -> Option<bool> {
    static KEEP: OnceLock<Option<bool>> = OnceLock::new();
    *KEEP.get_or_init(|| std::env::var("CMAC_DLSS_KEEP_SR").ok().and_then(|s| sr_override(&s)))
}

fn sr_override(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "on" | "yes" => Some(true),
        "0" | "false" | "off" | "no" => Some(false),
        _ => None,
    }
}

/// Whether a Super Resolution feature is made beside Ray Reconstruction's at
/// its making, where none is held (`CMAC_RR_PREWARM_SR`, on unless `0`).
pub(super) fn prewarm_asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_RR_PREWARM_SR", "Super Resolution made beside Ray Reconstruction's feature")
}

// A context can be replaced during a settings change. Keep backoff for
// the whole session, independently of each context's consecutive RR frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SrBackoff {
    Armed,
    /// Released at `at`; a return within 15 s holds SR for `hold`.
    Released { at: Instant, hold: Duration },
    /// A quick fallback recreated SR at `since`. Keep it for a bounded
    /// interval before releasing it again when room is short.
    Held { since: Instant, hold: Duration },
}

/// The first hold after a quick return; each further quick return doubles
/// it, up to [`SR_HOLD_MOST`]. A slow return starts again from here.
const SR_HOLD_LEAST: Duration = Duration::from_secs(60);
const SR_HOLD_MOST: Duration = Duration::from_secs(600);

static SR_BACKOFF: Mutex<SrBackoff> = Mutex::new(SrBackoff::Armed);

/// The card's memory and the streaming pressure at one moment.
#[derive(Clone, Copy, Debug)]
struct SrMemory {
    figures: Option<crate::cardmem::Figures>,
    pressure: u32,
}

impl SrMemory {
    fn fresh() -> Self {
        Self { figures: crate::cardmem::fresh_figures(), pressure: crate::cardmem::pressure_level() }
    }

    /// The figures, where the system names a budget (vodka's
    /// `cardmem::pressure_figures`).
    fn valid(self) -> Option<crate::cardmem::Figures> {
        self.figures.filter(|f| f.budget != 0)
    }
}

impl SrBackoff {
    const RECREATE_WINDOW: Duration = Duration::from_secs(15);

    fn created(&mut self, started: Instant) {
        if let Self::Released { at, hold } = *self
            && let Some(elapsed) = started.checked_duration_since(at)
        {
            if elapsed < Self::RECREATE_WINDOW {
                *self = Self::Held { since: started, hold };
                tracing::info!(
                    hold_s = hold.as_secs(),
                    "DLSS: SR needed again soon after release, holding it for up to {} s",
                    hold.as_secs()
                );
            } else {
                *self = Self::Armed;
            }
        }
    }

    /// Return the next hold only if this sample warrants releasing SR.
    fn next_hold(&self, now: Instant, memory: SrMemory) -> Option<Duration> {
        let figures = memory.valid();
        let over_target = figures.is_some_and(|m| m.used > m.target());
        // A title-pool refusal alone can raise pressure to level 4 even
        // when the card has ample room for the resident fallback.
        if !over_target && figures.is_some_and(|m| keep_sr_room(m.budget, m.used)) {
            return None;
        }
        if over_target || memory.pressure >= crate::cardmem::MOST_PRESSURE {
            // Protect quick recreations through brief fades. A pressure-driven
            // eviction must not lengthen the next hold.
            if let Self::Held { since, .. } = *self
                && now.saturating_duration_since(since) < Self::RECREATE_WINDOW
            {
                return None;
            }
            return Some(SR_HOLD_LEAST);
        }
        // Without a usable budget, wait for the next sample.
        figures?;
        match *self {
            Self::Held { since, hold } => {
                (now.saturating_duration_since(since) >= hold).then_some((hold * 2).min(SR_HOLD_MOST))
            }
            Self::Released { hold, .. } => Some(hold),
            Self::Armed => Some(SR_HOLD_LEAST),
        }
    }
}

#[derive(Default)]
struct SrIdle {
    last_rr: u64,
    clean: u32,
    since: Option<Instant>,
}

impl SrIdle {
    // Brief fades can alternate RR and SR (Xmarc / @recompdev). Require
    // both elapsed time and consecutive successes before querying DXGI.
    fn after_rr(
        &mut self,
        dispatch: u64,
        keep: Option<bool>,
        now: Instant,
        backoff: &Mutex<SrBackoff>,
        sample: impl FnOnce() -> SrMemory,
    ) -> bool {
        if let Some(keep) = keep {
            return !keep;
        }
        if self.last_rr.checked_add(1) != Some(dispatch) {
            *self = Self::default();
        }
        self.last_rr = dispatch;
        self.clean = self.clean.saturating_add(1);
        let since = *self.since.get_or_insert(now);
        if self.clean < 4 || now.duration_since(since) < Duration::from_secs(3) {
            return false;
        }
        // Recheck a retained feature at most once per grace interval.
        *self = Self::default();
        let memory = sample();
        let mut backoff = locked(backoff);
        let Some(hold) = backoff.next_hold(now, memory) else {
            return false;
        };
        *backoff = SrBackoff::Released { at: now, hold };
        true
    }
}

// A resident feature needs less spare memory than a speculative creation.
fn keep_sr_room(budget: u64, used: u64) -> bool {
    budget >= 10 << 30 && budget.saturating_sub(used) >= 1 << 30
}

fn prewarm_room(budget: u64, used: u64) -> bool {
    budget >= 10 << 30 && budget.saturating_sub(used) >= 2 << 30
}

// A fresh RR context can briefly have room for a standby just after we
// released SR. Speculative creation must not trigger a hold without a
// real fallback. Real SR requests bypass this gate.
fn should_prewarm_sr(memory: SrMemory, now: Instant, backoff: &Mutex<SrBackoff>) -> bool {
    let Some(m) = memory.valid() else { return false };
    if memory.pressure != 0 || m.used > m.target() || !prewarm_room(m.budget, m.used) {
        return false;
    }
    let state = locked(backoff);
    !matches!(*state, SrBackoff::Released { at, .. }
        if now.saturating_duration_since(at) < SrBackoff::RECREATE_WINDOW)
}

/// A Super Resolution request as this file's caller keeps a refused one: the
/// feature's render size, the output and whether it finds the exposure
/// itself.
pub(super) type Request = ([u32; 2], [u32; 2], bool);

// Tequila 94e3ef8: RR can first succeed well after dispatch one. Prepare
// SR on that creation if there's room and the fallback slot is vacant.
// Check vacancy under the same lock as creation so a concurrent SR
// evaluation can never lose its feature or its refusal history.
fn standby_request(rr: Request, resident: bool, refused: Option<Request>) -> Option<Request> {
    (!resident && refused != Some(rr)).then_some(rr)
}

/// Why a Super Resolution feature that stood behind Ray Reconstruction was
/// let go, for the line of the one made after it.
const LET_GO: &str = "it was let go while Ray Reconstruction drew every frame and the card's memory was short";
const LET_GO_ASKED: &str = "it was let go while Ray Reconstruction drew every frame (CMAC_DLSS_KEEP_SR=0)";

impl PerContext {
    /// After a dispatch Ray Reconstruction drew: whether the Super
    /// Resolution feature that stands behind it is let go now. `resident`:
    /// one is held. The caller takes it out of its slot under the slot's
    /// lock, which it holds over this call, and drops it outside.
    pub(super) fn lets_sr_go(&self, dispatch: u64, resident: bool) -> bool {
        let keep = keep_sr_with_rr();
        if keep == Some(true) || !resident {
            return false;
        }
        let go = locked(&self.idle).after_rr(dispatch, keep, Instant::now(), &SR_BACKOFF, SrMemory::fresh);
        if go {
            *locked(&self.let_go) = Some(if keep.is_some() { LET_GO_ASKED } else { LET_GO });
        }
        go
    }

    /// Whether a Super Resolution feature is made now, beside the Ray
    /// Reconstruction feature this dispatch made, for `asked`: none is held
    /// (`resident`), the same was not `refused`, and the card has the room.
    pub(super) fn makes_standby(&self, asked: Request, resident: bool, refused: Option<Request>) -> bool {
        keep_sr_with_rr() != Some(false)
            && prewarm_asked()
            && standby_request(asked, resident, refused).is_some()
            && should_prewarm_sr(SrMemory::fresh(), Instant::now(), &SR_BACKOFF)
    }

    /// A dispatch asks for the Super Resolution feature: the run of
    /// dispatches without it ends (vodka's `ensure_feature`), and why the
    /// last one was let go, for the line of one made now.
    pub(super) fn sr_asked(&self) -> Option<&'static str> {
        *locked(&self.idle) = SrIdle::default();
        *locked(&self.let_go)
    }
}

/// The dispatch's own calls (`dlss.rs` `dispatch_recorded`), one line each there.
pub(super) struct Dispatch<'a> {
    pub ngx: &'a Ngx,
    pub ctx: &'a Context,
    pub list: &'a crate::host::HostList,
    pub number: u64,
    /// The host texture of the title's output, which keeps a held picture.
    pub out: *mut c_void,
    /// What an upscale of this dispatch writes: `out` itself (or the sharpening's own texture, should
    /// the dispatch hand that over: `crate::sharpen::prepare_dlss_target`).
    pub target: *mut c_void,
    /// What the Super Resolution feature is asked for ([`Request`]).
    pub asked: Request,
}

impl Dispatch<'_> {
    fn sr_resident(&self) -> bool {
        locked(&self.ctx.feature).is_some()
    }

    /// Ray Reconstruction drew this dispatch, with a feature this dispatch made (`made_here`) or
    /// one it had: notes the picture, and lets the idle Super Resolution feature go or makes the
    /// standby beside a new Ray Reconstruction feature.
    pub(super) fn reconstructed(&self, state: &mut crate::draw::State, made_here: bool) {
        self.ctx.keep.reconstructed(self.number, self.out as usize);
        let idle = {
            let mut slot = locked(&self.ctx.feature);
            if self.ctx.keep.lets_sr_go(self.number, slot.is_some()) { slot.take() } else { None }
        };
        if idle.is_some() {
            // Outside the slot's lock: NGX releases it here, or with the last list that used it.
            drop(idle);
            tracing::info!(
                dispatch = self.number,
                "DLSS: released idle SR while RR is active (CMAC_DLSS_KEEP_SR=1 keeps it)"
            );
            return;
        }
        if made_here {
            self.standby(state);
        }
    }

    fn standby(&self, state: &mut crate::draw::State) {
        let mut slot = locked(&self.ctx.feature);
        let refused = *locked(&self.ctx.refused);
        if !self.ctx.keep.makes_standby(self.asked, slot.is_some(), refused) {
            return;
        }
        let (render, output, auto_exposure) = self.asked;
        let made = {
            let _held = lock();
            let raw = self.list.list.as_raw();
            make_feature(self.ngx, self.ctx, raw, render, output, auto_exposure, None, Why::Standby).map(Arc::new)
        };
        // A speculative failure must not poison a real SR request: `refused` stays as it was.
        slot.clone_from(&made);
        drop(slot);
        // NGX's creation records into the list, failed or not.
        state.after_foreign(self.list);
        if let Some(feature) = made {
            self.list.hold(Box::new(feature));
        }
    }

    /// Ray Reconstruction did not draw this dispatch: what it gets ([`Miss`]). `color` is the host
    /// copy of the title's `title_color`; `title_list` is told of a frame with no new picture.
    pub(super) fn missed(
        &self,
        state: &mut crate::draw::State,
        title_list: This,
        title_color: This,
        color: Option<&ID3D12Resource>,
        render: [u32; 2],
        upscale: [u32; 2],
    ) -> Miss {
        let miss = self.ctx.keep.missed(self.number, self.out as usize, self.sr_resident(), || {
            let Some(color) = color else { return false };
            // SAFETY: the list holds the colour input throughout the dispatch.
            let own = unsafe { color.GetDesc() }.Format;
            let format = if crate::rr::typeless(own.0 as u32) {
                crate::resource::view_format(title_color).map_or(own, |f| DXGI_FORMAT(f as i32))
            } else {
                own
            };
            crate::sharpen::plain_upscale(self.list, color, format, self.target, render, upscale)
        });
        match miss {
            Miss::Upscale => {}
            // No new picture and no new motion: no frame is generated from it.
            Miss::Held => crate::dlssfg::missed_upscale(Some(title_list)),
            Miss::Plain => state.after_foreign(self.list),
        }
        miss
    }
}

/// Whether Ray Reconstruction's own textures (guides, its copies) are let go because the upscaler
/// taken is not DLSS: only a DLSS dispatch would do it, and none comes (vodka f00685b;
/// `CMAC_RR_FREE_GUIDES`, on unless `0`).
pub(super) fn frees_guides(dlss: bool) -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    !dlss && crate::perf_flags::env_bool(&ON, "CMAC_RR_FREE_GUIDES", "Ray Reconstruction's textures let go with another upscaler")
}

// Count actual RR handles, including in-flight holds during a rebuild.
// Capability discovery alone cannot guarantee that NGX created a feature.
static LIVE_RR: AtomicU64 = AtomicU64::new(0);

/// A feature was made, its making begun at `started`; `rr`: Ray
/// Reconstruction's.
pub(super) fn made(rr: bool, started: Instant) {
    if rr {
        LIVE_RR.fetch_add(1, Relaxed);
    } else {
        // Count successful SR creation (including standby) from the start
        // of the request, so a slow NGX call cannot hide a quick fallback.
        locked(&SR_BACKOFF).created(started);
    }
}

/// A feature was released.
pub(super) fn released(rr: bool) {
    if rr {
        LIVE_RR.fetch_sub(1, Relaxed);
    }
}

/// Whether a Ray Reconstruction feature is held and the setting asks for it
/// (vodka v0.9.0 `rr_resident`, for the card memory's reserve).
pub(super) fn rr_resident() -> bool {
    LIVE_RR.load(Relaxed) != 0 && crate::rr::ready()
}

#[cfg(test)]
mod tests {
    use super::*;

    // ----- P6 -----

    #[test]
    fn rr_miss_hold_only_takes_short_misses_while_sr_is_released() {
        let last = RrPicture { dispatch: 100, last_rr_present: 200, output: 1 };
        assert!(last.can_hold(8, 101, 201, 1, true, false));
        assert!(last.can_hold(8, 102, 202, 1, true, false));
        assert!(!last.can_hold(8, 103, 203, 1, true, false));
        // The next dispatch after 210 black/2D presents is still only one dispatch later.
        assert!(!last.can_hold(60, 101, 410, 1, true, false));
        assert!(!last.can_hold(8, 109, 201, 1, true, false));
        assert!(!last.can_hold(8, 101, 201, 2, true, false));
        assert!(!last.can_hold(8, 101, 201, 1, true, true));
        assert!(!last.can_hold(0, 101, 201, 1, true, false));
        assert!(!last.can_hold(8, 101, 201, 1, false, false));
        assert!(!last.can_hold(8, 101, 199, 1, true, false));
    }

    #[test]
    fn the_hold_is_eight_dispatches_unless_set_and_never_more_than_sixty() {
        assert_eq!(hold_frames_of(None), 8);
        assert_eq!(hold_frames_of(Some(" 3 ")), 3);
        assert_eq!(hold_frames_of(Some("0")), 0, "0 turns the hold off");
        assert_eq!(hold_frames_of(Some("500")), 60);
        assert_eq!(hold_frames_of(Some("many")), 8, "not a number: as if unset");
        assert_eq!(hold_frames_of(Some("-1")), 8);
    }

    /// CMAC's own. With a Super Resolution feature held, which a card with
    /// room always has (`the_owners_card_...` below), a missed dispatch is
    /// Super Resolution's, whatever else is so: the picture before 2026-12-22.
    #[test]
    fn a_missed_dispatch_is_super_resolutions_while_its_feature_is_held() {
        let last = Some(RrPicture { dispatch: 100, last_rr_present: 200, output: 1 });
        for (dispatch, present) in [(101, 201), (102, 202), (150, 260), (101, 4000)] {
            for menu in [false, true] {
                let asked = std::cell::Cell::new(false);
                let decision = decide(last, 8, dispatch, present, 1, true, true, || {
                    asked.set(true);
                    menu
                });
                assert_eq!(decision, Decision::Upscale, "{dispatch} {present} {menu}");
                assert!(!asked.get(), "the menu test is not even asked");
            }
        }
        // And before Ray Reconstruction drew anything.
        assert_eq!(decide(None, 8, 1, 1, 1, true, false, || true), Decision::Upscale);
    }

    #[test]
    fn without_the_feature_a_brief_miss_is_held_and_a_menu_goes_to_the_plain_pass() {
        let last = Some(RrPicture { dispatch: 100, last_rr_present: 200, output: 1 });
        // Brief: held, and the menu test is not asked.
        assert_eq!(decide(last, 8, 101, 201, 1, true, false, || panic!("not asked")), Decision::Hold);
        assert_eq!(decide(last, 8, 102, 202, 1, true, false, || panic!("not asked")), Decision::Hold);
        // The third present without Ray Reconstruction: a menu frame goes to
        // the plain pass, any other to Super Resolution.
        assert_eq!(decide(last, 8, 103, 203, 1, true, false, || true), Decision::TryPlain);
        assert_eq!(decide(last, 8, 103, 203, 1, true, false, || false), Decision::Upscale);
        // The hold turned off (`CMAC_RR_HOLD_FRAMES=0`): never held.
        assert_eq!(decide(last, 0, 101, 201, 1, true, false, || false), Decision::Upscale);
        // Another output: not this picture's.
        assert_eq!(decide(last, 8, 101, 201, 2, true, false, || false), Decision::Upscale);
    }

    // ----- P7 -----

    fn sr_memory(budget: u64, used: u64, pressure: u32) -> SrMemory {
        SrMemory {
            figures: Some(crate::cardmem::Figures { budget, system: budget.max(16 << 30), used }),
            pressure,
        }
    }

    /// vodka's slot, as far as its tests go: the feature and the run.
    struct Slot<T> {
        feature: Option<Arc<T>>,
        idle: SrIdle,
    }

    fn release_idle<T>(slot: &Mutex<Slot<T>>, release: impl FnOnce(&mut SrIdle) -> bool) -> bool {
        let mut slot = locked(slot);
        if slot.feature.is_none() || !release(&mut slot.idle) {
            return false;
        }
        let feature = slot.feature.take();
        drop(slot);
        drop(feature);
        true
    }

    #[test]
    fn late_rr_creation_only_prepares_a_vacant_non_refused_sr_request() {
        let sr: Request = ([1280, 720], [1920, 1080], true);
        assert_eq!(standby_request(sr, false, None), Some(sr));
        assert_eq!(standby_request(sr, true, None), None);
        assert_eq!(standby_request(sr, false, Some(sr)), None);
        let other: Request = ([960, 540], [1920, 1080], true);
        assert_eq!(standby_request(sr, false, Some(other)), Some(sr));
        assert_eq!(standby_request(other, false, Some(other)), None);
    }

    #[test]
    fn sr_on_8gb_requires_three_seconds_of_consecutive_rr_before_release() {
        let in_flight = Arc::new(());
        let slot = Mutex::new(Slot { feature: Some(in_flight.clone()), idle: SrIdle::default() });
        let backoff = Mutex::new(SrBackoff::Armed);
        let start = Instant::now();
        let rr = |dispatch, ms| {
            release_idle(&slot, |idle| {
                idle.after_rr(dispatch, None, start + Duration::from_millis(ms), &backoff, || sr_memory(7 << 30, 5 << 30, 0))
            })
        };
        assert!(!rr(1, 0));
        assert!(!rr(2, 3000)); // A pause alone is not enough.
        // Missing dispatches represent SR fallbacks or skipped evaluations.
        assert!(!rr(4, 4000));
        assert!(!rr(5, 4022));
        assert!(!rr(6, 4044));
        assert!(!rr(7, 4066));
        assert!(!rr(8, 6999));
        assert_eq!(Arc::strong_count(&in_flight), 2);
        assert!(rr(9, 7000));
        assert_eq!(Arc::strong_count(&in_flight), 1);
        assert!(!rr(10, 7016));
    }

    #[test]
    fn sr_on_12gb_stays_until_headroom_changes() {
        let gb = 1u64 << 30;
        let (budget, used) = (101 * gb / 10, 88 * gb / 10);
        assert!(keep_sr_room(budget, used));
        assert!(!prewarm_room(budget, used));
        assert!(keep_sr_room(10 * gb, 9 * gb));
        assert!(!keep_sr_room(10 * gb - 1, 0));
        assert!(!keep_sr_room(budget, budget + 1));
        let mut idle = SrIdle::default();
        let backoff = Mutex::new(SrBackoff::Armed);
        let start = Instant::now();
        let mut queries = 0;
        for dispatch in 0..=60 {
            let now = start + Duration::from_millis(dispatch * 100);
            assert!(!idle.after_rr(dispatch + 1, None, now, &backoff, || {
                queries += 1;
                sr_memory(budget, used, 0)
            }));
        }
        assert_eq!(queries, 1);
        assert!(idle.after_rr(62, None, start + Duration::from_millis(6100), &backoff, || {
            sr_memory(budget, budget - gb + 1, 0)
        }));
    }

    /// Four clean RR dispatches, with the release decision at `now` + 3 s.
    fn sr_run(now: Instant, backoff: &Mutex<SrBackoff>, memory: SrMemory) -> bool {
        let mut idle = SrIdle::default();
        (1..=4).any(|n| idle.after_rr(n, None, now + Duration::from_secs(n - 1), backoff, || memory))
    }

    #[test]
    fn quick_sr_recreation_holds_sr_for_a_while_not_the_session() {
        let start = Instant::now();
        let tight = sr_memory(11 << 30, (10 << 30) + 1, 0);
        for (delay_ms, held) in [(14_999, true), (15_000, false)] {
            let mut backoff = Mutex::new(SrBackoff::Armed);
            assert!(sr_run(start, &backoff, tight));
            let made = start + Duration::from_secs(3) + Duration::from_millis(delay_ms);
            backoff.get_mut().unwrap().created(made);
            assert_eq!(sr_run(made + Duration::from_secs(10), &backoff, tight), !held);
        }
        // Each quick return doubles the hold up to ten minutes, and SR is
        // released once a hold has passed with the card short of room.
        let mut backoff = Mutex::new(SrBackoff::Armed);
        let mut now = start;
        assert!(sr_run(now, &backoff, tight));
        for hold in [60, 120, 240, 480, 600, 600] {
            let made = now + Duration::from_secs(4);
            backoff.get_mut().unwrap().created(made);
            assert!(!sr_run(made + Duration::from_secs(hold - 4), &backoff, tight), "hold {hold} s ended early");
            now = made + Duration::from_secs(hold);
            assert!(sr_run(now, &backoff, tight), "hold {hold} s never ended");
        }
        // With room, a passed hold still keeps SR.
        let made = now + Duration::from_secs(4);
        backoff.get_mut().unwrap().created(made);
        assert!(!sr_run(made + Duration::from_secs(700), &backoff, sr_memory(11 << 30, 9 << 30, 0)));
        assert!(sr_run(made + Duration::from_secs(710), &backoff, tight));
    }

    #[test]
    fn sr_pressure_breaks_a_hold_only_after_the_recreation_window() {
        let released = Instant::now();
        // #4575: real fallback 10.64 s after releasing SR during RR.
        let made = released + Duration::from_millis(10_640);
        let budget = 15 << 30;
        let target = sr_memory(budget, 0, 0).valid().unwrap().target();
        for memory in [
            sr_memory(budget, target + 1, 2),
            sr_memory(budget, target + 1, 0),
            sr_memory(budget, target + 1, 4),
            sr_memory(40 << 30, 39 << 30, 4), // Over target with a full GiB free.
            sr_memory(budget, (14 << 30) + 1, 4), // Below target, but less than 1 GiB free.
            SrMemory { figures: None, pressure: 4 },
            sr_memory(0, 0, 4),
        ] {
            let mut backoff = Mutex::new(SrBackoff::Released { at: released, hold: SR_HOLD_MOST });
            backoff.get_mut().unwrap().created(made);
            let earliest = made + SrBackoff::RECREATE_WINDOW;
            let held = backoff.get_mut().unwrap();
            assert!(matches!(held, SrBackoff::Held { hold: SR_HOLD_MOST, .. }));
            assert_eq!(held.next_hold(earliest - Duration::from_millis(1), memory), None);
            assert_eq!(held.next_hold(earliest, sr_memory(budget, target, 2)), None);
            assert!(sr_run(made + Duration::from_secs(12), &backoff, memory));
            let state = backoff.get_mut().unwrap();
            assert!(matches!(state, SrBackoff::Released { hold: SR_HOLD_LEAST, .. }));
            state.created(earliest + Duration::from_secs(1));
            assert!(matches!(state, SrBackoff::Held { hold: SR_HOLD_LEAST, .. }));
        }
    }

    #[test]
    fn sr_pool_pressure_respects_card_headroom_and_the_normal_hold() {
        let since = Instant::now();
        let held = SrBackoff::Held { since, hold: SR_HOLD_MOST };
        let roomy = sr_memory(15 << 30, 10 << 30, 4);
        assert_eq!(SrBackoff::Armed.next_hold(since, roomy), None);
        assert_eq!(held.next_hold(since + SR_HOLD_MOST, roomy), None);

        // Level 3 below target cannot shorten a hold even with little room.
        let tight = sr_memory(15 << 30, (14 << 30) + 1, 3);
        assert_eq!(held.next_hold(since + SrBackoff::RECREATE_WINDOW, tight), None);
        assert_eq!(held.next_hold(since + SR_HOLD_MOST, tight), Some(SR_HOLD_MOST));
    }

    #[test]
    fn sr_pressure_resets_the_next_hold_outside_a_quick_recreation() {
        let now = Instant::now();
        let tight = sr_memory(15 << 30, (14 << 30) + 1, 4);
        let released = SrBackoff::Released { at: now, hold: SR_HOLD_MOST };
        for state in [SrBackoff::Armed, released] {
            assert_eq!(state.next_hold(now, tight), Some(SR_HOLD_LEAST));
        }
    }

    #[test]
    fn sr_samples_during_a_hold_and_defers_eviction_without_a_budget() {
        let start = Instant::now();
        let backoff = Mutex::new(SrBackoff::Held { since: start, hold: SR_HOLD_MOST });
        let mut idle = SrIdle::default();
        let mut queries = 0;
        for n in 0..=7 {
            assert!(!idle.after_rr(n + 1, None, start + Duration::from_secs(n), &backoff, || {
                queries += 1;
                sr_memory(15 << 30, 10 << 30, 0)
            }));
        }
        assert_eq!(queries, 2);
        let expired = start + SR_HOLD_MOST;
        assert!(!sr_run(expired, &backoff, SrMemory { figures: None, pressure: 0 }));
        assert!(!sr_run(expired + Duration::from_secs(4), &backoff, sr_memory(0, 1, 2)));
        assert!(sr_run(expired + Duration::from_secs(8), &backoff, sr_memory(11 << 30, (10 << 30) + 1, 0)));
    }

    #[test]
    fn sr_prewarm_requires_calm_streaming_and_usage_within_target() {
        let now = Instant::now();
        let backoff = Mutex::new(SrBackoff::Armed);
        assert!(!should_prewarm_sr(SrMemory { figures: None, pressure: 0 }, now, &backoff));
        assert!(!should_prewarm_sr(sr_memory(0, 0, 0), now, &backoff));
        for level in 1..=4 {
            assert!(!should_prewarm_sr(sr_memory(15 << 30, 10 << 30, level), now, &backoff));
        }
        // On a large budget the target margin can exceed the 2 GiB prewarm threshold.
        let budget = 96 << 30;
        assert!(should_prewarm_sr(sr_memory(budget, 93 << 30, 0), now, &backoff));
        assert!(!should_prewarm_sr(sr_memory(budget, 94 << 30, 0), now, &backoff));
    }

    #[test]
    fn sr_standby_after_rr_reset_does_not_disarm_idle_release() {
        let start = Instant::now();
        let gb = 1u64 << 30;
        let mut backoff = Mutex::new(SrBackoff::Armed);
        let mut idle = SrIdle::default();
        // 12 GiB card, 11 GiB budget. RR stays active and room runs low.
        for n in 1..=4 {
            let now = start + Duration::from_secs(n - 1);
            let released = idle.after_rr(n, None, now, &backoff, || sr_memory(11 * gb, 10 * gb + 1, 0));
            assert_eq!(released, n == 4);
        }
        let released = start + Duration::from_secs(3);
        // Replacing the RR context briefly restores 2 GiB of headroom.
        // No frame has actually needed SR since the release.
        let reset = released + Duration::from_secs(1);
        if should_prewarm_sr(sr_memory(11 * gb, 9 * gb, 0), reset, &backoff) {
            backoff.get_mut().unwrap().created(reset);
        }
        assert!(matches!(backoff.get_mut().unwrap(), SrBackoff::Released { .. }));
    }

    #[test]
    fn sr_standby_resumes_at_the_recreation_boundary_and_keeps_budget_checks() {
        let start = Instant::now();
        let gb = 1u64 << 30;
        let allowed = |state, ms, used| {
            should_prewarm_sr(sr_memory(11 * gb, used, 0), start + Duration::from_millis(ms), &Mutex::new(state))
        };
        assert!(allowed(SrBackoff::Armed, 0, 9 * gb));
        assert!(allowed(SrBackoff::Held { since: start, hold: SR_HOLD_LEAST }, 0, 9 * gb));
        assert!(!allowed(SrBackoff::Released { at: start, hold: SR_HOLD_LEAST }, 14_999, 9 * gb));
        assert!(allowed(SrBackoff::Released { at: start, hold: SR_HOLD_LEAST }, 15_000, 9 * gb));
        assert!(!allowed(SrBackoff::Released { at: start, hold: SR_HOLD_LEAST }, 15_000, 9 * gb + 1));
    }

    #[test]
    fn real_sr_fallback_still_holds_sr_and_respects_explicit_keep() {
        let released = Instant::now();
        let mut backoff = Mutex::new(SrBackoff::Released { at: released, hold: SR_HOLD_LEAST });
        let now = released + Duration::from_millis(14_999);
        assert!(!should_prewarm_sr(sr_memory(11 << 30, 9 << 30, 0), now, &backoff));
        // A successful real SR request still reports creation directly: a
        // quick return holds SR (for a while, not the session).
        backoff.get_mut().unwrap().created(now);
        assert!(matches!(backoff.get_mut().unwrap(), SrBackoff::Held { hold: SR_HOLD_LEAST, .. }));
        for keep in [true, false] {
            assert_eq!(SrIdle::default().after_rr(1, Some(keep), now, &backoff, || unreachable!()), !keep);
        }
    }

    #[test]
    fn sr_explicit_overrides_bypass_the_budget_and_grace_period() {
        let backoff = Mutex::new(SrBackoff::Held { since: Instant::now(), hold: SR_HOLD_MOST });
        for (value, keep) in [
            ("1", true), (" true ", true), ("ON", true), ("Yes", true),
            ("0", false), ("False", false), ("off", false), (" no ", false),
        ] {
            let mut idle = SrIdle::default();
            let setting = sr_override(value);
            assert_eq!(setting, Some(keep));
            for dispatch in 1..=5 {
                assert_eq!(idle.after_rr(dispatch, setting, Instant::now(), &backoff, || panic!("unexpected query")), !keep);
            }
        }
        assert_eq!(sr_override(""), None);
        assert_eq!(sr_override("auto"), None);
    }

    #[test]
    fn sr_prewarm_respects_budget_and_available_room() {
        assert!(!prewarm_room(8 << 30, 1 << 30));
        assert!(!prewarm_room(11 << 30, 10 << 30));
        assert!(!prewarm_room(11 << 30, 12 << 30));
        assert!(prewarm_room(11 << 30, 9 << 30));
    }

    /// CMAC's own: the owner's card (RTX 5070 Ti, 16 GB) by the figures of
    /// its play logs of 2026-12-22 (`card memory` lines, 32 sessions; MB).
    /// Both features are made at the first dispatches and neither is let go
    /// or made again: the Super Resolution feature stays through every
    /// sample, at every streaming pressure, in every state of the backoff,
    /// and the standby is made at the first Ray Reconstruction frame.
    #[test]
    fn the_owners_card_keeps_both_features_through_every_figure_of_its_log() {
        const MB: u64 = 1 << 20;
        let now = Instant::now();
        // (budget, used): the usual budget with the most use seen, the
        // budget's dips with the use beside them, and the worst of both
        // together, which no sample had.
        let play = [(15227, 11873), (15227, 11095), (15227, 8572), (14472, 11037), (13462, 10903), (13299, 11095), (13299, 11873)];
        for (budget, used) in play {
            for pressure in 0..=crate::cardmem::MOST_PRESSURE {
                let memory = sr_memory(budget * MB, used * MB, pressure);
                for state in [
                    SrBackoff::Armed,
                    SrBackoff::Released { at: now, hold: SR_HOLD_LEAST },
                    SrBackoff::Held { since: now, hold: SR_HOLD_LEAST },
                    SrBackoff::Held { since: now - SR_HOLD_MOST, hold: SR_HOLD_LEAST },
                ] {
                    assert_eq!(state.next_hold(now, memory), None, "{budget} {used} {pressure} {state:?}");
                }
                // And through the run that asks: an hour of Ray Reconstruction
                // frames, 60 a second, never lets it go.
                let backoff = Mutex::new(SrBackoff::Armed);
                let mut idle = SrIdle::default();
                let let_go = (1..=216_000u64).any(|n| idle.after_rr(n, None, now + Duration::from_millis(n * 1000 / 60), &backoff, || memory));
                assert!(!let_go, "{budget} {used} {pressure}");
                assert_eq!(*locked(&backoff), SrBackoff::Armed);
            }
        }
        // The first dispatches: the use right before and right after the
        // features' making, the least and the most of the 32 sessions.
        for used in [1771, 3423, 4394, 7418] {
            assert!(should_prewarm_sr(sr_memory(15227 * MB, used * MB, 0), now, &Mutex::new(SrBackoff::Armed)), "{used}");
            assert!(should_prewarm_sr(sr_memory(13299 * MB, used * MB, 0), now, &Mutex::new(SrBackoff::Armed)), "{used}");
        }
        // What would let it go on this card: less than 1 GiB free, or the
        // use past the target (the budget less a thirty-second).
        let short = sr_memory(15227 * MB, (15227 - 1023) * MB, 0);
        assert_eq!(SrBackoff::Armed.next_hold(now, short), Some(SR_HOLD_LEAST));
    }
}
