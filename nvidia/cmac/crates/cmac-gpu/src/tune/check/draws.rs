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
//! Gate: armed only with the tuning's machinery on, the pixel tuning on ([`set_on`], from
//! `new_work`'s `Part::TuneDraws`: `CMAC_TUNE_DRAWS`, in `NOT_YET_ON_AMD` and
//! `NOT_YET_ON_NVIDIA`, so off on every card), and the mode "Tune my PC" (design-px §4.6: a draw
//! check makes its frame 0.6-1.8 ms slower, so never in quiet play). With nothing armed,
//! [`wants`] is one relaxed load of a 0.
//!
//! Cache: NONE. Not in the translator; it moves no key on either card maker.

use super::{Rotation, Standing, Unchecked};
use crate::draw::CheckAsk;
use crate::pipeline::host::HostPipeline;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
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

/// The pixel tuning's part is on in this run (`new_work`'s `Part::TuneDraws`; lane W5-px-make
/// calls [`set_on`] where the parts resolve). False until then, on every card.
static DRAWS_ON: AtomicBool = AtomicBool::new(false);
/// The armed pipeline's `pso` address (the pipeline a draw of the program binds today), or 0.
static ARMED: AtomicUsize = AtomicUsize::new(0);
static ARMED_WITH: Mutex<Option<Armed>> = Mutex::new(None);
static ROTATION: Mutex<Rotation> = Mutex::new(Rotation::new(super::EVERY));
static REFUSED: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
static CHECKS: AtomicU64 = AtomicU64::new(0);

/// The pixel tuning's part, as resolved (lane W5-px-make: `new_work::on(Part::TuneDraws)`).
#[allow(dead_code)] // (Its caller is `new_work`'s resolution, lane W5-px-make.)
pub(crate) fn set_on(on: bool) {
    DRAWS_ON.store(on, Relaxed);
}

/// What is armed: the program, the pipeline a draw binds today and the sibling under test.
#[derive(Clone, Copy)]
pub(crate) struct Armed {
    pub(crate) program: u64,
    pub(crate) stock: &'static HostPipeline,
    /// The sibling ([`crate::tune::VariantId::pack`] `variant`); `None`: only the twin check.
    pub(crate) sibling: Option<(&'static HostPipeline, u64)>,
}

/// One check [`wants`] gave: the variant to run first (the original itself for the twin
/// check) and what is said of it.
#[derive(Clone, Copy)]
pub(crate) struct Ask {
    pub(crate) original: &'static HostPipeline,
    pub(crate) variant: &'static HostPipeline,
    pub(crate) ask: CheckAsk,
}

/// Whether a pixel program may be armed (pure): the tuning's machinery and the pixel tuning
/// on, "Tune my PC" (design-px §6.2), a pipeline.
pub(crate) const fn may_arm(tuning_on: bool, draws_on: bool, mode: crate::tune::Mode, pso: usize) -> bool {
    tuning_on && draws_on && matches!(mode, crate::tune::Mode::Session) && pso != 0
}

/// B6 (the siblings' driver, for a pixel program): check the draws that bind `armed.stock`,
/// one every `every` frames. Refused, and nothing changes, unless [`may_arm`].
#[allow(dead_code)] // (Its caller is the siblings' graphics arm, lane W5-px-make.)
pub(crate) fn arm(armed: Armed, every: u64) -> bool {
    let pso = windows::core::Interface::as_raw(&armed.stock.pso) as usize;
    if !may_arm(crate::tune::on(), DRAWS_ON.load(Relaxed), crate::tune::mode(), pso) {
        return false;
    }
    *ROTATION.lock().unwrap_or_else(|e| e.into_inner()) = Rotation::new(every.max(1));
    *ARMED_WITH.lock().unwrap_or_else(|e| e.into_inner()) = Some(armed);
    ARMED.store(pso, Relaxed);
    true
}

/// No draw is checked any more.
pub(crate) fn disarm() {
    ARMED.store(0, Relaxed);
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
        return Some(Ask { original: a.stock, variant: a.stock, ask });
    }
    let (sibling, variant) = a.sibling?;
    Some(Ask { original: a.stock, variant: sibling, ask: CheckAsk { program: a.program, variant, twin: false, lds_atomics: false } })
}

/// The check [`wants`] gave was refused before anything was recorded.
pub(crate) fn refused(why: Refusal) {
    REFUSED[why as usize].fetch_add(1, Relaxed);
    ended();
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
}
