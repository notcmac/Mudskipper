//! B3g: the exactness check for draws (the learning plan's §5b, design-px §4; 2026-12-23). The
//! pixel tuning's riskiest part: a pixel variant is used only once the card showed, on real game
//! frames, that it writes the same bits into every picture the draw writes, blending included.
//!
//! What a draw writes: every bound render target (only the subresources its view names), the
//! pixel stage's (and vertex stage's) unordered views and root views, as B3 lists them
//! (`State::check_outputs` with the graphics roots), and the depth and stencil planes when the
//! view writes them, which v1 refuses. The sequence is B3's V-then-O at the draw call
//! (`State::tuned_draw`, `draw/check.rs`): save, `SetPipelineState(V)` and the identical call
//! ([`DrawCall::issue`]), capture B, restore, `SetPipelineState(P)` and the game's own call,
//! capture A, compare, then `after_foreign`. Roots, vertex and index buffers, viewports,
//! scissors, targets, blend factor and stencil reference are list state and survive the
//! pipeline change; the engine uses no render passes, so copies between draws are legal.
//!
//! Here: the gate ([`arm`], [`wants`]), its own occurrence rotation (draws, not dispatches, so
//! a compute check of another program never waits on it), the refusals of v1 ([`refusal`],
//! counted for event 878's draw lanes), and the draw call itself ([`DrawCall`]). Results go
//! through the module's session, tallies and 867 (with the draw bit and the indirect bit).
//!
//! Gate: armed only with the tuning's machinery on, the pixel tuning on (`new_work::tune_draws`,
//! `Part::TuneDraws`: `CMAC_TUNE_DRAWS`, in `NOT_YET_ON_AMD` and `NOT_YET_ON_NVIDIA`, so off in
//! play on every card; on an AMD card "Tune my PC" turns it on, 2026-12-24), and the mode "Tune
//! my PC" (design-px §4.6: a draw check makes its frame 0.6-1.8 ms slower, so never in quiet
//! play). With nothing armed, [`wants`] is one relaxed load of a 0.
//!
//! Bounds (2026-12-24): one draw check in flight, at most one every [`EVERY_SESSION`] frames;
//! a program whose due draws are refused [`GIVE_UP_AFTER`] times in a row is given up (settled
//! unchecked, the stock pipeline kept), so one uncheckable program cannot hold the session.
//!
//! Cache: NONE. Not in the translator; it moves no key on either card maker.

use super::{Rotation, Standing, Unchecked};
use crate::draw::CheckAsk;
use crate::pipeline::host::HostPipeline;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandSignature, ID3D12GraphicsCommandList, ID3D12Resource};

/// Why a draw is not checked (v1, design-px §4.5): event 878's draw lanes, in this order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Refusal {
    /// A multisampled target or pipeline (footprint copies refuse them).
    Msaa = 0,
    /// A depth or stencil view that writes (needs per-plane copies; later if a hot program needs it).
    DepthWrite = 1,
    /// An occlusion or statistics query open on the list: the extra draw would be counted.
    OpenQuery = 2,
    /// The depth twin's pass left state of its own on the list.
    TwinState = 3,
    /// Rectangles expanded on the processor: the expansion rewrites vertex buffers between runs.
    ExpandedRects = 4,
    /// An output of the draw is an indirect draw's argument or count buffer.
    ArgsWritten = 5,
    /// Anything else: a mesh or Beer RR pipeline, an indirect tile or parts path, no variant,
    /// B3's own refusals (layout, too big, root, arena, a replacement).
    Other = 6,
}

#[cfg_attr(not(test), allow(dead_code))] // (The words are for the meta lines; lane W5-px-make's report.)
impl Refusal {
    pub(crate) const ALL: [Refusal; 7] =
        [Refusal::Msaa, Refusal::DepthWrite, Refusal::OpenQuery, Refusal::TwinState, Refusal::ExpandedRects, Refusal::ArgsWritten, Refusal::Other];

    pub(crate) const fn words(self) -> &'static str {
        match self {
            Refusal::Msaa => "multisampled",
            Refusal::DepthWrite => "a writable depth or stencil",
            Refusal::OpenQuery => "an open query",
            Refusal::TwinState => "the depth twin's pass state",
            Refusal::ExpandedRects => "rectangles expanded on the processor",
            Refusal::ArgsWritten => "a pixel output among the arguments",
            Refusal::Other => "refused in v1",
        }
    }
}

/// What the draw call site knows of one draw, for [`refusal`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DrawFacts {
    /// The pipeline's sample count.
    pub(crate) samples: u32,
    /// A depth view is bound and does not cover every plane read-only.
    pub(crate) depth_written: bool,
    pub(crate) query_open: bool,
    pub(crate) twin_state: bool,
    pub(crate) expanded_rects: bool,
    /// A mesh pipeline, a Beer RR pipeline, or an indirect path v1 does not take.
    pub(crate) other_form: bool,
}

/// The v1 refusal of a draw, if any (pure). Quad mask variants and Rev 8 tiles never reach
/// here: they bind another pipeline than the one armed, so [`wants`] misses them.
pub(crate) const fn refusal(f: &DrawFacts) -> Option<Refusal> {
    Some(if f.samples > 1 {
        Refusal::Msaa
    } else if f.depth_written {
        Refusal::DepthWrite
    } else if f.query_open {
        Refusal::OpenQuery
    } else if f.twin_state {
        Refusal::TwinState
    } else if f.expanded_rects {
        Refusal::ExpandedRects
    } else if f.other_form {
        Refusal::Other
    } else {
        return None;
    })
}

/// A draw's host call, issued the same way for the variant and the original.
#[derive(Clone, Copy)]
pub(crate) enum DrawCall<'a> {
    Direct { count: u32, instances: u32, from: u32, first_instance: u32 },
    Indexed { indices: u32, instances: u32, first: u32, base: i32, first_instance: u32 },
    /// The already-clamped arguments (`bounded`, `draw.rs`): the same buffer both times.
    Indirect { signature: &'a ID3D12CommandSignature, max: u32, args: &'a ID3D12Resource, at: u64, count: Option<&'a ID3D12Resource>, count_at: u64 },
}

impl DrawCall<'_> {
    /// Records the call on `list`.
    ///
    /// # Safety
    /// An open list with everything the draw reads set.
    pub(crate) unsafe fn issue(&self, list: &ID3D12GraphicsCommandList) {
        // SAFETY: as the caller promised.
        unsafe {
            match *self {
                DrawCall::Direct { count, instances, from, first_instance } => list.DrawInstanced(count, instances, from, first_instance),
                DrawCall::Indexed { indices, instances, first, base, first_instance } => {
                    list.DrawIndexedInstanced(indices, instances, first, base, first_instance)
                }
                DrawCall::Indirect { signature, max, args, at, count, count_at } => list.ExecuteIndirect(signature, max, args, at, count, count_at),
            }
        }
    }

    pub(crate) const fn indirect(&self) -> bool {
        matches!(self, DrawCall::Indirect { .. })
    }

    /// The buffers the call reads its arguments from (none for a direct call).
    pub(crate) fn argument_buffers(&self) -> [Option<&ID3D12Resource>; 2] {
        match self {
            DrawCall::Indirect { args, count, .. } => [Some(*args), *count],
            _ => [None, None],
        }
    }
}

// ---- The gate ----

/// The armed pipeline's `pso` address (the pipeline a draw of the program binds today), or 0.
static ARMED: AtomicUsize = AtomicUsize::new(0);
static ARMED_WITH: Mutex<Option<Armed>> = Mutex::new(None);
static ROTATION: Mutex<Rotation> = Mutex::new(Rotation::new(super::EVERY));
static REFUSED: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
static CHECKS: AtomicU64 = AtomicU64::new(0);
/// Pixel programs armed so far (event 878), and given up ([`GIVE_UP_AFTER`]).
static ARMS: AtomicU64 = AtomicU64::new(0);
static GAVE_UP_COUNT: AtomicU64 = AtomicU64::new(0);
/// Refusals in a row since the last check begun (or the arm).
static STREAK: AtomicU32 = AtomicU32::new(0);
/// The program given up and not yet taken by the siblings' driver ([`take_gave_up`]), 0: none.
static GAVE_UP: AtomicU64 = AtomicU64::new(0);

/// The draws' check rate in "Tune my PC", at least (frames between two checked draws; 2026-12-24).
/// A draw check makes its frame 0.6-1.8 ms slower (design-px §4.6: the saved outputs' copies, the
/// variant's draw, the compare). The compute checks' session rate (`sched::CHECK_EVERY_SESSION`,
/// 4) would be 15 checks a second at 60 fps, up to 27 ms of extra card work a second (0.45 ms a
/// frame on average, every fourth frame 1.8 ms late). One in 6 is 10 a second, at most 18 ms a
/// second (0.3 ms a frame on average), and a variant's proof (200 compares over 3 scenes, after
/// the twin's 20) still comes in about 22 s of steady world: the 12 variants a session can make
/// (4 programs under test, 3 siblings each) take about 4.5 min of checking, inside the two
/// flights of "Tune my PC" with the duels after them. The tripwire's slower rate (120) is kept.
pub(crate) const EVERY_SESSION: u64 = 6;

/// Refusals in a row, with no check begun between them, after which the armed pixel program is
/// given up for checking (2026-12-24). A program whose every draw is refused (a depth that
/// writes, multisampled targets, a layout the copies refuse) would otherwise stay armed for the
/// whole session, since its draws keep it from being parked: at [`EVERY_SESSION`] a due draw comes
/// about every 6 frames, so 64 of them are about 6 s of world. Given up, nothing of it is used:
/// its variants settle as not checkable (`tune::siblings::frame`), the stock pipeline stays.
pub(crate) const GIVE_UP_AFTER: u32 = 64;

/// What is armed: the program, the `pso` address of the stock pipeline its draws bind today
/// (the draw call gives the pipeline itself: a stock pipeline is the title's and is not kept
/// for the run) and the sibling under test.
#[derive(Clone, Copy)]
pub(crate) struct Armed {
    pub(crate) program: u64,
    pub(crate) stock: usize,
    /// The sibling ([`crate::tune::VariantId::pack`] `variant`); `None`: only the twin check.
    pub(crate) sibling: Option<(&'static HostPipeline, u64)>,
}

/// One check [`wants`] gave: the sibling to run first (`None`: the original itself, the twin
/// check) and what is said of it. The original is the stock pipeline bound at the draw.
#[derive(Clone, Copy)]
pub(crate) struct Ask {
    pub(crate) sibling: Option<&'static HostPipeline>,
    pub(crate) ask: CheckAsk,
}

/// Whether a pixel program may be armed (pure): the tuning's machinery and the pixel tuning
/// on, "Tune my PC" (design-px §6.2), a pipeline.
pub(crate) const fn may_arm(tuning_on: bool, draws_on: bool, mode: crate::tune::Mode, pso: usize) -> bool {
    tuning_on && draws_on && matches!(mode, crate::tune::Mode::Session) && pso != 0
}

/// B6 (the siblings' driver, for a pixel program): check the draws that bind `armed.stock`,
/// one every `every` frames, never more often than [`EVERY_SESSION`]. Refused, and nothing
/// changes, unless [`may_arm`] (the pixel tuning's part as resolved now, `new_work::tune_draws`:
/// a run that turned it off arms nothing).
pub(crate) fn arm(armed: Armed, every: u64) -> bool {
    if !may_arm(crate::tune::on(), crate::new_work::tune_draws(), crate::tune::mode(), armed.stock) {
        return false;
    }
    arm_now(armed, every);
    true
}

/// [`arm`] past its gate: the rotation, the program, the counts (a test arms a fake pipeline here).
fn arm_now(armed: Armed, every: u64) {
    *ROTATION.lock().unwrap_or_else(|e| e.into_inner()) = Rotation::new(every.max(EVERY_SESSION));
    *ARMED_WITH.lock().unwrap_or_else(|e| e.into_inner()) = Some(armed);
    STREAK.store(0, Relaxed);
    ARMS.fetch_add(1, Relaxed);
    ARMED.store(armed.stock, Relaxed);
    tracing::info!(
        program = %format!("{:016x}", armed.program),
        variant = %format!("{:016x}", armed.sibling.map_or(0, |s| s.1)),
        every = every.max(EVERY_SESSION),
        "self-tuning: a pixel program armed for its draw checks"
    );
}

/// No draw is checked any more.
pub(crate) fn disarm() {
    ARMED.store(0, Relaxed);
}

/// The armed stock pipeline's `pso` address, 0: nothing armed (`tune::siblings::pick_draw`: the
/// draws of a program under check bind the stock pipeline, so a saved winner bound in its place
/// does not keep the check from ever running).
#[inline]
pub(crate) fn armed_stock() -> usize {
    ARMED.load(Relaxed)
}

/// The pixel program given up for checking since the last call ([`GIVE_UP_AFTER`]), if any.
pub(crate) fn take_gave_up() -> Option<u64> {
    match GAVE_UP.swap(0, Relaxed) {
        0 => None,
        p => Some(p),
    }
}

/// Pixel programs armed and given up so far (event 878).
pub(crate) fn arms() -> u64 {
    ARMS.load(Relaxed)
}

pub(crate) fn gave_up() -> u64 {
    GAVE_UP_COUNT.load(Relaxed)
}

/// The pixel programs' run so far, one line (event 878's note, the meta
/// `shader.tune.draws.run`): `listed` (the listing's, `tune::siblings::draws_listed`), armed,
/// checks begun, refused draws, given up. `None` with the pixel tuning off and nothing counted.
pub(crate) fn run_line(listed: u64) -> Option<String> {
    let refused: u64 = refusals().iter().sum();
    line_of(crate::new_work::tune_draws(), listed, arms(), checks(), refused, gave_up())
}

fn line_of(on: bool, listed: u64, armed: u64, checked: u64, refused: u64, gave_up: u64) -> Option<String> {
    (on || listed + armed + checked + refused + gave_up > 0)
        .then(|| format!("pixel programs: {listed} listed, {armed} armed, {checked} draw checks, {refused} draws refused, {gave_up} given up"))
}

/// At a draw call, with the pipeline bound now (`State::host_pipeline`): the check to run on
/// this draw, if one is due. One relaxed load and a compare with nothing armed. A `Some` must be
/// followed by a check begun (`State::tuned_draw`) or [`refused`].
#[inline]
pub(crate) fn wants(bound: usize) -> Option<Ask> {
    let armed = ARMED.load(Relaxed);
    if armed == 0 || armed != bound {
        return None;
    }
    due()
}

#[cold]
#[inline(never)]
fn due() -> Option<Ask> {
    if !ROTATION.lock().unwrap_or_else(|e| e.into_inner()).arrive(crate::queue::presented()) {
        return None;
    }
    let armed = *ARMED_WITH.lock().unwrap_or_else(|e| e.into_inner());
    let Some(a) = armed else {
        refused(Refusal::Other);
        return None;
    };
    let twin_done = matches!(super::tally(a.program, 0).map(|t| t.standing()), Some(Standing::TwinPassed));
    match pick(a, twin_done) {
        Some(ask) => {
            if !ask.ask.twin {
                // (A frame with a shadow check is no duel frame.)
                crate::cardzones::duel::spoil_now();
            }
            Some(ask)
        }
        None => {
            refused(Refusal::Other);
            None
        }
    }
}

/// The check for `a` (pure): the twin check until it passed, then the sibling.
fn pick(a: Armed, twin_done: bool) -> Option<Ask> {
    if !twin_done {
        let ask = CheckAsk { program: a.program, variant: 0, twin: true, lds_atomics: false };
        return Some(Ask { sibling: None, ask });
    }
    let (sibling, variant) = a.sibling?;
    Some(Ask { sibling: Some(sibling), ask: CheckAsk { program: a.program, variant, twin: false, lds_atomics: false } })
}

/// The check [`wants`] gave was refused before anything was recorded.
/// After [`GIVE_UP_AFTER`] in a row the armed program is given up: disarmed, and named once for
/// the siblings' driver ([`take_gave_up`]), which settles its variants unchecked.
pub(crate) fn refused(why: Refusal) {
    REFUSED[why as usize].fetch_add(1, Relaxed);
    ended();
    if STREAK.fetch_add(1, Relaxed) + 1 == GIVE_UP_AFTER {
        give_up();
    }
}

#[cold]
fn give_up() {
    let Some(a) = *ARMED_WITH.lock().unwrap_or_else(|e| e.into_inner()) else { return };
    if ARMED.swap(0, Relaxed) == 0 {
        // (Disarmed meanwhile: the driver moved on, nothing to give up.)
        return;
    }
    GAVE_UP_COUNT.fetch_add(1, Relaxed);
    GAVE_UP.store(a.program, Relaxed);
    let d = refusals();
    tracing::info!(
        program = %format!("{:016x}", a.program),
        "self-tuning: a pixel program given up for checking after {GIVE_UP_AFTER} refused draws in a row (refused so far: {})",
        Refusal::ALL.iter().filter(|r| d[**r as usize] > 0).map(|r| format!("{} {}", r.words(), d[*r as usize])).collect::<Vec<_>>().join(", ")
    );
}

/// B3's own refusal of a draw's check (layout, too big, root, arena): one of 878's B3 lanes and
/// the draws' `Other`.
pub(crate) fn refused_unchecked(why: Unchecked) {
    super::REFUSED[usize::from(why.code()) & 15].fetch_add(1, Relaxed);
    refused(Refusal::Other);
}

/// A draw's check was recorded.
pub(crate) fn begun() {
    CHECKS.fetch_add(1, Relaxed);
    STREAK.store(0, Relaxed);
}

/// A draw's check ended (came back, lost or refused): the next may start.
pub(crate) fn ended() {
    ROTATION.lock().unwrap_or_else(|e| e.into_inner()).ended();
}

/// The draws' refusals so far, by [`Refusal`] (event 878).
pub(crate) fn refusals() -> [u64; 8] {
    std::array::from_fn(|i| REFUSED[i].load(Relaxed))
}

/// Draw checks recorded so far (event 878).
pub(crate) fn checks() -> u64 {
    CHECKS.load(Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tune::Mode;

    /// Design-px §12, the gate half: nothing armed is no check for any pipeline; the part off,
    /// quiet play or no pipeline never arms (so on every card without the switches, NVIDIA's
    /// included, a draw costs one load).
    #[test]
    fn draws_arm_only_in_a_session_with_the_part_on() {
        let _one = one();
        if ARMED.load(Relaxed) == 0 {
            for pso in [0usize, 1, 0xdead_beef, usize::MAX] {
                assert!(wants(pso).is_none());
            }
        }
        assert!(may_arm(true, true, Mode::Session, 0x10));
        assert!(!may_arm(true, true, Mode::Play, 0x10), "quiet play: never a draw check");
        assert!(!may_arm(true, true, Mode::Saved, 0x10));
        assert!(!may_arm(true, false, Mode::Session, 0x10), "CMAC_TUNE_DRAWS off");
        assert!(!may_arm(false, true, Mode::Session, 0x10), "the tuning off (NVIDIA by default)");
        assert!(!may_arm(true, true, Mode::Session, 0));
    }

    /// Design-px §4.5: each refusal row, in its order of precedence.
    #[test]
    fn the_v1_refusals() {
        let ok = DrawFacts { samples: 1, ..DrawFacts::default() };
        assert_eq!(refusal(&ok), None);
        assert_eq!(refusal(&DrawFacts { samples: 0, ..ok }), None, "an unknown count is one sample");
        assert_eq!(refusal(&DrawFacts { samples: 4, depth_written: true, ..ok }), Some(Refusal::Msaa));
        assert_eq!(refusal(&DrawFacts { depth_written: true, query_open: true, ..ok }), Some(Refusal::DepthWrite));
        assert_eq!(refusal(&DrawFacts { query_open: true, ..ok }), Some(Refusal::OpenQuery));
        assert_eq!(refusal(&DrawFacts { twin_state: true, ..ok }), Some(Refusal::TwinState));
        assert_eq!(refusal(&DrawFacts { expanded_rects: true, ..ok }), Some(Refusal::ExpandedRects));
        assert_eq!(refusal(&DrawFacts { other_form: true, ..ok }), Some(Refusal::Other));
        for (i, r) in Refusal::ALL.iter().enumerate() {
            assert_eq!(*r as usize, i, "878's lanes follow the codes");
            assert!(!r.words().is_empty());
        }
    }

    #[test]
    fn a_refusal_is_counted_and_frees_the_rotation() {
        let _one = one();
        let before = refusals()[Refusal::OpenQuery as usize];
        {
            let mut r = ROTATION.lock().unwrap();
            *r = Rotation::new(1);
            assert!(r.arrive(1));
        }
        refused(Refusal::OpenQuery);
        assert_eq!(refusals()[Refusal::OpenQuery as usize], before + 1);
        assert!(ROTATION.lock().unwrap().arrive(2), "ended: the next may start");
        ROTATION.lock().unwrap().ended();
    }

    /// The tests that touch this file's statics, one at a time.
    static ONE: Mutex<()> = Mutex::new(());

    fn one() -> std::sync::MutexGuard<'static, ()> {
        ONE.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Outside a session (every test run: the tuning is off) [`arm`] refuses and nothing is armed.
    #[test]
    fn arm_refuses_without_the_session() {
        let _one = one();
        disarm();
        assert!(!arm(Armed { program: 0x77, stock: 0x5000, sibling: None }, 4));
        assert_eq!(armed_stock(), 0);
        assert!(wants(0x5000).is_none());
    }

    /// 2026-12-24: the draw side driven with a fake pipeline address. Armed, a draw that binds
    /// another pipeline is not asked; the armed one is asked the twin check first (the original
    /// against itself, no sibling bound), once, until the check ends; the rate is never under
    /// [`EVERY_SESSION`]; the counts move.
    #[test]
    fn an_armed_program_asks_its_twin_check_once_at_a_time() {
        let _one = one();
        let arms_before = arms();
        arm_now(Armed { program: 0x0d4a_0001, stock: 0x6000, sibling: None }, 1);
        assert_eq!((armed_stock(), arms_before + 1), (0x6000, arms()));
        assert_eq!(ROTATION.lock().unwrap().every, EVERY_SESSION, "never faster than one in six");
        assert!(wants(0x6001).is_none(), "another pipeline (a saved winner, an inline pair)");
        let ask = wants(0x6000).expect("due: the first occurrence");
        assert!(ask.sibling.is_none() && ask.ask.twin && ask.ask.program == 0x0d4a_0001 && ask.ask.variant == 0);
        assert!(wants(0x6000).is_none(), "one check at a time");
        let checks_before = checks();
        begun();
        assert_eq!(checks(), checks_before + 1);
        ended();
        disarm();
        assert!(wants(0x6000).is_none(), "disarmed: nothing");
    }

    #[test]
    fn the_run_line_says_the_counts() {
        assert_eq!(line_of(false, 0, 0, 0, 0, 0), None, "off and nothing: no line (NVIDIA, quiet play)");
        assert_eq!(
            line_of(true, 3, 2, 40, 7, 1).as_deref(),
            Some("pixel programs: 3 listed, 2 armed, 40 draw checks, 7 draws refused, 1 given up")
        );
        assert!(line_of(true, 0, 0, 0, 0, 0).is_some(), "on in a session, nothing yet: said as zeros");
    }

    /// The pure pick: the twin until it passed, then the sibling; past the twin with no
    /// sibling nothing (the caller counts a refusal, never a draw unchecked).
    #[test]
    fn the_pick_is_the_twin_then_the_sibling() {
        let a = Armed { program: 9, stock: 1, sibling: None };
        assert!(pick(a, false).is_some_and(|k| k.ask.twin && k.sibling.is_none()));
        assert!(pick(a, true).is_none());
    }

    /// 2026-12-24: [`GIVE_UP_AFTER`] refusals in a row disarm the program and name it once; a
    /// check begun between them starts the count again; a program disarmed meanwhile is not
    /// given up.
    #[test]
    fn refused_draws_in_a_row_give_the_program_up() {
        let _one = one();
        let _ = take_gave_up();
        let gave = gave_up();
        arm_now(Armed { program: 0xabc, stock: 0x7000, sibling: None }, 6);
        for _ in 0..GIVE_UP_AFTER - 1 {
            refused(Refusal::DepthWrite);
        }
        begun();
        for _ in 0..GIVE_UP_AFTER - 1 {
            refused(Refusal::DepthWrite);
        }
        assert_eq!((armed_stock(), take_gave_up()), (0x7000, None), "a check came between");
        refused(Refusal::DepthWrite);
        assert_eq!(armed_stock(), 0, "given up: disarmed");
        assert_eq!((take_gave_up(), take_gave_up(), gave_up()), (Some(0xabc), None, gave + 1));
        // Disarmed by the driver before the count ran out: nothing given up.
        arm_now(Armed { program: 0xdef, stock: 0x7100, sibling: None }, 6);
        disarm();
        for _ in 0..GIVE_UP_AFTER {
            refused(Refusal::Other);
        }
        assert_eq!(take_gave_up(), None);
        ROTATION.lock().unwrap().ended();
    }
}
