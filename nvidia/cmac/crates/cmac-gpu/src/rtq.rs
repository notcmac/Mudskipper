//! `CMAC_AMD_RT_BUILD_QUEUE=1` (off unless set; AMD cards alone, vendor 0x1002: on any other card
//! it is off whatever its value, and nothing here runs). The cut plan's G-K4 / X10, the safe
//! variant (`research/cut-plan/sections/gbuffer.md` K4, `00-cross-cutting.md` X10; 2026-12-25):
//! the host ray-tracing structure builds of the title's phase-78 build calls run on the host's
//! second queue ([`crate::queues::COMPUTE`]) beside the graphics queue's work, instead of inline in
//! the title's graphics list. Only the builds move: phase 78's own title work (the skinning before
//! the builds, the two dispatches after them) stays where it is.
//!
//! **Recording** (`crate::rt`'s `record`, [`decide`]). A build call that may move has its jobs
//! recorded on a host list of its own, a *side list*, cut out of the title's list where the call
//! stands (`crate::list::side_record`): the host list so far is closed as a part, the side list
//! is the next part, and the title records on into a fresh host list after it, with what it set
//! so far replayed there (as at a cut at a wait, `crate::list`'s `cut`). The refreshes of the
//! build's inputs (the host copies of vertex, index and instance memory) stay on the part before,
//! so that they are made where they were; the side list holds those copies until it has run. Any
//! doubt keeps a call inline on its graphics list, counted by its reason ([`Keep`]).
//!
//! With title lists written down (`CMAC_DEFER_LISTS`, on by default on AMD cards) the cut is made
//! in the list of ours the title's list is translated into, once the translation has caught up to
//! the call: what the title recorded before is in the part so far, what it records after is
//! translated into the fresh host list. The recording is then alone (no carrier,
//! `CMAC_CARRIERS`, puts another in its host list), and a list cut into parts ends a carrier; a
//! host list that already carries an earlier recording keeps the call inline ([`Keep::Carried`]).
//!
//! **Submission** (`crate::host::Host`'s `execute_late_group`, [`plan`]). A graphics submission
//! with side lists among its lists is sent in steps: the lists before a side list as one graphics
//! submission, then the side list as a compute queue submission, then the rest. The fences:
//! - the side list's compute submission goes behind the graphics queue's fence value signalled
//!   last before it (the value behind the lists before it, the build inputs' writers among them:
//!   the skinning), a queue wait on the compute queue (`after`'s graphics value, counted by the
//!   hand-offs as the title's value waits). The layer's sends, the copy queue and the relay's
//!   fetch order it as any compute submission;
//! - the graphics queue goes behind the side list's compute fence value before the first of its
//!   later lists that is not proven to stand apart from the builds ([`Run`]): one that reads or
//!   writes host structures or the positions' pool, one with work recorded in a phase other than
//!   the safe variant's partners ([`BESIDE`]) or in no named phase, or a side list kept on
//!   graphics. That wait is owed across submissions ([`OWED`]) until it is placed or the card has
//!   run the builds. The host's own cross-queue checks (`crate::host`'s `meet`: structure reads
//!   against structure writes, shared ranges and textures, the layer's sends behind every compute
//!   flight) stay as they are on top.
//!
//! No CPU wait is added: every wait is a queue wait on a value already signalled. And no wait can
//! close a loop: each names work sent to the other queue before it.
//!
//! **What proves the partners.** The diagnostics flight of 2026-12-25 (`CMAC_CUT_DIAG`,
//! `research/cut-plan/stage2-diag.md` item 1): the title work of phases 74-77 and 79-82 met the
//! builds' inputs, scratch and structures in 0 of 17,912 frames, a lower bound (buffers alone,
//! through their host copies). Inputs or scratch the counter does not see (the fed heap, the
//! pieces' memory, ranges the card alone writes) keep a call inline.
//!
//! The black box gets `rt_build_queue` (979) each window, and its detector says how many calls
//! moved and whether any work ran beside them before the wait.

use std::cell::Cell;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

/// The switch.
pub(crate) const SWITCH: &str = "CMAC_AMD_RT_BUILD_QUEUE";

/// The phase whose build calls move (`crate::cutdiag::reuse::BUILDS`).
pub(crate) const BUILDS: u8 = crate::cutdiag::reuse::BUILDS;

/// The phases whose title work may run beside the builds before the graphics queue waits for
/// them: the safe variant's partners, measured apart from the builds' memory (the module's
/// notes). The shadows (23-26) and everything else wait.
pub(crate) const BESIDE: [u8; 8] = [74, 75, 76, 77, 79, 80, 81, 82];

/// The bit of the phase mask for work recorded in no named phase, or in a phase above it.
pub(crate) const UNNAMED: u32 = 127;

/// Whether the switch is on: `CMAC_AMD_RT_BUILD_QUEUE` on an AMD card, one byte once known (1
/// off, 2 on).
#[inline(always)]
pub(crate) fn on() -> bool {
    static STATE: AtomicU8 = AtomicU8::new(0);
    match STATE.load(Relaxed) {
        0 => on_init(&STATE),
        state => state == 2,
    }
}

#[cold]
#[inline(never)]
fn on_init(state: &AtomicU8) -> bool {
    let asked = cmac_core::switch::on(SWITCH);
    let on = parse(asked, asked && crate::hwinfo::amd_card());
    state.store(1 + u8::from(on), Relaxed);
    if on {
        tracing::info!(
            "rt build queue: the phase-78 ray tracing structure builds run on the second host queue beside the \
             graphics queue (CMAC_AMD_RT_BUILD_QUEUE)"
        );
    } else if asked {
        tracing::info!("rt build queue: CMAC_AMD_RT_BUILD_QUEUE is for AMD cards alone; off on this card");
    }
    on
}

/// The switch's value (`asked`) on a card (`amd`): off on any other card's.
fn parse(asked: bool, amd: bool) -> bool {
    asked && amd
}

// ---- recording: which calls move ----

/// Why a build call stays inline on its graphics list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Keep {
    /// Recorded in another phase than [`BUILDS`], or in none named.
    Phase,
    /// A rehydrate (prebuilt structures, the layer's own scratch).
    Rehydrate,
    /// On a title list of a compute queue.
    ComputeList,
    /// Submissions waited for (`CMAC_GPU_TIMING`), one host queue (`CMAC_ONE_QUEUE`), or prebuilt
    /// compaction (`CMAC_RT_COMPACT_PREBUILT`): paths this does not cover ([`other_path`]).
    /// Title lists written down (`CMAC_DEFER_LISTS`) are covered.
    Path,
    /// A build without the title's scratch in memory the card owns.
    Scratch,
    /// An input or scratch range the reuse counter cannot see: the fed heap, the pieces' memory,
    /// or a range the card alone writes.
    Unseen,
    /// No host list to cut the title's list with.
    NoList,
    /// The title's list is translated into a host list another title recording is in, a carrier
    /// (`CMAC_CARRIERS`): a cut there would part that recording's work too ([`cut_fits`]).
    Carried,
}

impl Keep {
    pub(crate) const ALL: [Keep; 8] = [
        Keep::Phase,
        Keep::Rehydrate,
        Keep::ComputeList,
        Keep::Path,
        Keep::Scratch,
        Keep::Unseen,
        Keep::NoList,
        Keep::Carried,
    ];

    fn index(self) -> usize {
        Keep::ALL.iter().position(|&k| k == self).unwrap_or(0)
    }
}

/// What a range the call reads or uses as scratch is, as far as the counter's blind spots go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Memory {
    /// In the fed heap (or its copy is the fed heap's).
    pub(crate) fed: bool,
    /// In the pieces' memory (`crate::pieces`).
    pub(crate) pieces: bool,
    /// Meets a range the card alone writes (`crate::heapfeed::touches_cards_own`).
    pub(crate) cards_own: bool,
}

impl Memory {
    fn unseen(self) -> bool {
        self.fed || self.pieces || self.cards_own
    }
}

/// A build call as [`decide`] looks at it.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Call<'a> {
    /// The phase it is recorded in.
    pub(crate) phase: Option<u8>,
    pub(crate) rehydrate: bool,
    /// Its title list is one of a compute queue's.
    pub(crate) compute_list: bool,
    /// A path the move does not cover is on ([`Keep::Path`]).
    pub(crate) other_path: bool,
    /// Every build of the call has the title's scratch in memory the card owns.
    pub(crate) scratch: bool,
    /// Its inputs and scratch ranges.
    pub(crate) memory: &'a [Memory],
}

/// Whether build call `c` moves to the second queue, or why it stays inline. The first reason
/// that holds is the one counted.
pub(crate) fn decide(c: &Call<'_>) -> Result<(), Keep> {
    if c.rehydrate {
        return Err(Keep::Rehydrate);
    }
    if c.phase != Some(BUILDS) {
        return Err(Keep::Phase);
    }
    if c.compute_list {
        return Err(Keep::ComputeList);
    }
    if c.other_path {
        return Err(Keep::Path);
    }
    if !c.scratch {
        return Err(Keep::Scratch);
    }
    if c.memory.iter().any(|m| m.unseen()) {
        return Err(Keep::Unseen);
    }
    Ok(())
}

/// Whether a path the move does not cover is on ([`Keep::Path`]): submissions waited for
/// (`late_off`, `CMAC_GPU_TIMING`), one host queue, or prebuilt compaction. Title lists written
/// down (`CMAC_DEFER_LISTS`, on by default on AMD cards) are not among them: the cut is made in
/// their list of ours (`crate::list::side_record`).
pub(crate) fn other_path(late_off: bool, one_queue: bool, compact_prebuilt: bool) -> bool {
    late_off || one_queue || compact_prebuilt
}

/// The list of ours a call's builds would be cut out of, as [`cut_fits`] looks at it: with
/// title lists written down, the back list the translation has caught up in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Cut {
    /// It is one of our lists (by its function table).
    pub(crate) ours: bool,
    /// It has a host list to cut.
    pub(crate) host: bool,
    /// Its host list carries an earlier title recording (`CMAC_CARRIERS`).
    pub(crate) carried: bool,
}

/// Whether a list may be cut at a build call. A carrier's host list is refused: the part so far
/// would hold the earlier recording's work too, and the carrier relies on its host list staying
/// one. A recording with a call outside the written-down stream is kept alone (`list::thin`'s
/// `for_external`), so this is the case a carrier met before the call can still give.
pub(crate) fn cut_fits(c: Cut) -> Result<(), Keep> {
    if !c.ours || !c.host {
        return Err(Keep::NoList);
    }
    if c.carried {
        return Err(Keep::Carried);
    }
    Ok(())
}

/// The call was recorded on a side list, or kept inline for `keep`.
pub(crate) fn recorded(keep: Option<Keep>) {
    match keep {
        None => MOVED.fetch_add(1, Relaxed),
        Some(k) => KEPT[k.index()].fetch_add(1, Relaxed),
    };
}

// ---- the phase of what a host list records ----

thread_local! {
    /// The scope last looked up on this thread (its text's address) and its phase bit.
    static LAST: Cell<(usize, u32)> = const { Cell::new((0, UNNAMED)) };
}

/// The bit of phase `phase` in a host list's phase mask ([`UNNAMED`] for none or one above it).
pub(crate) fn bit_of(phase: Option<u8>) -> u32 {
    match phase {
        Some(p) if u32::from(p) < UNNAMED => u32::from(p),
        _ => UNNAMED,
    }
}

/// The phase bit of what the title records on this thread now.
#[inline]
pub(crate) fn phase_bit() -> u32 {
    let scope = crate::cardzones::scope();
    let key = scope.map_or(0, |s| s.as_ptr() as usize);
    LAST.with(|last| {
        let (at, bit) = last.get();
        if at == key && key != 0 {
            return bit;
        }
        let bit = bit_of(crate::cutdiag::phase_number(scope));
        last.set((key, bit));
        bit
    })
}

/// Whether a host list whose work was recorded in the phases of `mask` (bit `p` of word `p / 64`)
/// may run beside the builds: no work, or work in [`BESIDE`] alone.
pub(crate) fn beside_only(mask: [u64; 2]) -> bool {
    let mut allowed = [0u64; 2];
    for p in BESIDE {
        allowed[usize::from(p / 64)] |= 1 << (p % 64);
    }
    mask[0] & !allowed[0] == 0 && mask[1] & !allowed[1] == 0
}

// ---- submission: where the steps go ----

/// The compute queue's fence value behind the last side list sent, which the graphics queue
/// still owes a wait for, if it has not been placed (`crate::host`'s `rt_owed`).
pub(crate) static OWED: AtomicU64 = AtomicU64::new(0);

/// A host list of a graphics submission, as [`plan`] sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Run {
    /// A side list (`crate::host::HostList::side`).
    Side,
    /// May run beside the builds: no structure read or write, work in [`BESIDE`] alone.
    Beside,
    /// Must go behind them, and why.
    Behind(Behind),
}

/// Why a host list goes behind the builds on the compute queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Behind {
    /// It reads or writes host structures or the positions' pool.
    Structures,
    /// It has work recorded in a phase not in [`BESIDE`], or in none named.
    Phase,
    /// A side list kept on the graphics queue.
    Kept,
}

impl Behind {
    const ALL: [Behind; 3] = [Behind::Structures, Behind::Phase, Behind::Kept];

    fn index(self) -> usize {
        Behind::ALL.iter().position(|&b| b == self).unwrap_or(0)
    }
}

/// One step of a graphics submission sent in steps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// These lists (places in the submission's lists, in order) as one graphics submission.
    Graphics(Vec<usize>),
    /// This side list as a compute queue submission.
    Side(usize),
    /// The graphics queue waits for the builds sent (the owed value), before what follows.
    Wait(Behind),
}

/// How a graphics submission goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    /// As it is: no side list in it and no wait owed.
    Whole,
    /// As one submission, its side lists inline, after a wait for the builds sent if one is owed
    /// (`wait`): the submission names a list twice, or the second queue is not to be used.
    Inline { wait: bool, sides: usize },
    /// In steps.
    Steps(Vec<Step>),
}

/// The steps of a graphics submission whose lists run in `order` (places in its lists), each
/// classified by `run`. `owed`: the graphics queue owes a wait for builds sent before. `moves`:
/// side lists may go to the second queue now.
pub(crate) fn plan(order: &[usize], run: impl Fn(usize) -> Run, owed: bool, moves: bool) -> Plan {
    let runs: Vec<Run> = order.iter().map(|&i| run(i)).collect();
    let sides = runs.iter().filter(|r| **r == Run::Side).count();
    if sides == 0 && !owed {
        return Plan::Whole;
    }
    let mut seen = std::collections::HashSet::with_capacity(order.len());
    if !moves || !order.iter().all(|&i| seen.insert(i)) {
        return Plan::Inline { wait: owed, sides };
    }
    let mut steps = Vec::new();
    let mut graphics = Vec::new();
    let mut owed = owed;
    for (&i, r) in order.iter().zip(runs) {
        match r {
            Run::Side => {
                if !graphics.is_empty() {
                    steps.push(Step::Graphics(std::mem::take(&mut graphics)));
                }
                steps.push(Step::Side(i));
                owed = true;
            }
            Run::Beside => graphics.push(i),
            Run::Behind(why) => {
                if owed {
                    if !graphics.is_empty() {
                        steps.push(Step::Graphics(std::mem::take(&mut graphics)));
                    }
                    steps.push(Step::Wait(why));
                    owed = false;
                }
                graphics.push(i);
            }
        }
    }
    if !graphics.is_empty() {
        steps.push(Step::Graphics(graphics));
    }
    Plan::Steps(steps)
}

/// A side list was sent to the second queue.
pub(crate) fn sent_beside() {
    SENT.fetch_add(1, Relaxed);
}

/// Side lists ran inline on the graphics queue at their submission.
pub(crate) fn sent_inline(n: usize) {
    INLINE.fetch_add(n as u64, Relaxed);
}

/// The graphics queue was told to wait for the builds, for `why` (`placed`: a wait was put on
/// the queue; else the card had run them, or the queue waited for as much already).
pub(crate) fn waited(why: Behind, placed: bool) {
    if placed {
        WAITS[why.index()].fetch_add(1, Relaxed);
    }
}

/// Lists of a graphics step sent while a wait for the builds was owed: they ran beside them.
pub(crate) fn beside(n: usize) {
    BESIDE_LISTS.fetch_add(n as u64, Relaxed);
}

static MOVED: AtomicU64 = AtomicU64::new(0);
static KEPT: [AtomicU64; Keep::ALL.len()] = [const { AtomicU64::new(0) }; Keep::ALL.len()];
static SENT: AtomicU64 = AtomicU64::new(0);
static INLINE: AtomicU64 = AtomicU64::new(0);
static WAITS: [AtomicU64; Behind::ALL.len()] = [const { AtomicU64::new(0) }; Behind::ALL.len()];
static BESIDE_LISTS: AtomicU64 = AtomicU64::new(0);

/// A window's counts, each a frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Window {
    moved: f64,
    kept: [f64; Keep::ALL.len()],
    sent: f64,
    inline: f64,
    waits: [f64; Behind::ALL.len()],
    beside: f64,
}

fn take(frames: f64) -> Window {
    let per = |c: &AtomicU64| c.swap(0, Relaxed) as f64 / frames;
    Window {
        moved: per(&MOVED),
        kept: KEPT.each_ref().map(per),
        sent: per(&SENT),
        inline: per(&INLINE),
        waits: WAITS.each_ref().map(per),
        beside: per(&BESIDE_LISTS),
    }
}

fn said(w: &Window, frames: f64) -> String {
    let k = &w.kept;
    let i = |keep: Keep| k[keep.index()];
    let b = |why: Behind| w.waits[why.index()];
    format!(
        "rt build queue per frame (CMAC_AMD_RT_BUILD_QUEUE) over {frames:.0} frames: {:.2} build calls recorded on \
         a side list, {:.2} kept inline (another phase {:.2}, rehydrate {:.2}, a compute list {:.2}, a path not \
         covered {:.2}, no scratch of the title's {:.2}, memory the counter cannot see {:.2}, no host list {:.2}, \
         a carrier's host list {:.2}); \
         {:.2} side lists sent to the second queue, {:.2} run inline at their submission; {:.2} graphics waits for \
         the builds (structures read or written {:.2}, another phase {:.2}, a side list kept {:.2}); {:.2} lists \
         ran beside the builds before the wait",
        w.moved,
        k.iter().sum::<f64>(),
        i(Keep::Phase),
        i(Keep::Rehydrate),
        i(Keep::ComputeList),
        i(Keep::Path),
        i(Keep::Scratch),
        i(Keep::Unseen),
        i(Keep::NoList),
        i(Keep::Carried),
        w.sent,
        w.inline,
        w.waits.iter().sum::<f64>(),
        b(Behind::Structures),
        b(Behind::Phase),
        b(Behind::Kept),
        w.beside,
    )
}

/// The black box's `rt_build_queue` (979), each ×10 a frame, four to a word (saturating):
/// recorded on a side list, kept inline, sent to the second queue, run inline at submission;
/// kept for another phase, rehydrate, a compute list, a path not covered; kept for no scratch,
/// unseen memory, no host list or a carrier's (one field for both), and the lists run beside;
/// the waits for structures, another phase, a side list kept, and their sum.
fn payload(w: &Window) -> [u64; 4] {
    use mudskipper_blackbox::payload::pack_u16x4;
    let x = |v: f64| (v * 10.0).round().max(0.0) as u64;
    let k = |keep: Keep| x(w.kept[keep.index()]);
    let b = |why: Behind| x(w.waits[why.index()]);
    [
        pack_u16x4(x(w.moved), x(w.kept.iter().sum()), x(w.sent), x(w.inline)),
        pack_u16x4(k(Keep::Phase), k(Keep::Rehydrate), k(Keep::ComputeList), k(Keep::Path)),
        pack_u16x4(k(Keep::Scratch), k(Keep::Unseen), k(Keep::NoList) + k(Keep::Carried), x(w.beside)),
        pack_u16x4(b(Behind::Structures), b(Behind::Phase), b(Behind::Kept), x(w.waits.iter().sum())),
    ]
}

/// With the switch on, at the host lists' line over `frames` frames (`crate::rec::line`'s
/// window): the line at info and the black box's `rt_build_queue` (979). Nothing without it.
pub(crate) fn line(frames: f64) {
    if !on() || frames < 1.0 {
        return;
    }
    let w = take(frames);
    tracing::info!("{}", said(&w, frames));
    if mudskipper_blackbox::running() {
        crate::blackbox::note_rt_build_queue(payload(&w), frames as u64);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(memory: &[Memory]) -> Call<'_> {
        Call { phase: Some(BUILDS), scratch: true, memory, ..Call::default() }
    }

    #[test]
    fn the_switch_is_for_amd_cards_alone() {
        assert!(parse(true, true));
        assert!(!parse(true, false));
        assert!(!parse(false, true));
        assert!(!parse(false, false));
    }

    #[test]
    fn a_phase_78_build_call_with_seen_memory_moves() {
        let m = [Memory::default(); 3];
        assert_eq!(decide(&call(&m)), Ok(()));
        assert_eq!(decide(&call(&[])), Ok(()));
    }

    #[test]
    fn calls_outside_phase_78_or_in_no_phase_stay_inline() {
        let m = [Memory::default()];
        for phase in [None, Some(1), Some(77), Some(79)] {
            assert_eq!(decide(&Call { phase, ..call(&m) }), Err(Keep::Phase), "{phase:?}");
        }
    }

    #[test]
    fn every_doubt_keeps_the_call_inline_with_its_reason() {
        let m = [Memory::default()];
        assert_eq!(decide(&Call { rehydrate: true, ..call(&m) }), Err(Keep::Rehydrate));
        // A rehydrate is a rehydrate in any phase.
        assert_eq!(decide(&Call { rehydrate: true, phase: None, ..call(&m) }), Err(Keep::Rehydrate));
        assert_eq!(decide(&Call { compute_list: true, ..call(&m) }), Err(Keep::ComputeList));
        assert_eq!(decide(&Call { other_path: true, ..call(&m) }), Err(Keep::Path));
        assert_eq!(decide(&Call { scratch: false, ..call(&m) }), Err(Keep::Scratch));
        for unseen in [
            Memory { fed: true, ..Memory::default() },
            Memory { pieces: true, ..Memory::default() },
            Memory { cards_own: true, ..Memory::default() },
        ] {
            let m = [Memory::default(), unseen];
            assert_eq!(decide(&call(&m)), Err(Keep::Unseen), "{unseen:?}");
        }
    }

    #[test]
    fn title_lists_written_down_are_no_path_the_move_leaves() {
        // `CMAC_DEFER_LISTS` alone (the AMD default) keeps nothing inline.
        assert!(!other_path(false, false, false));
        assert!(other_path(true, false, false), "submissions waited for");
        assert!(other_path(false, true, false), "one host queue");
        assert!(other_path(false, false, true), "prebuilt compaction");
        let m = [Memory::default()];
        let path = other_path(false, false, false);
        assert_eq!(decide(&Call { other_path: path, ..call(&m) }), Ok(()));
    }

    #[test]
    fn a_back_list_of_its_own_is_cut_and_a_carrier_is_not() {
        let back = Cut { ours: true, host: true, carried: false };
        assert_eq!(cut_fits(back), Ok(()));
        // A host list another recording is in: the cut would part that one's work too.
        assert_eq!(cut_fits(Cut { carried: true, ..back }), Err(Keep::Carried));
        // Not ours (the translation gave none) or no host list: nothing to cut.
        assert_eq!(cut_fits(Cut { ours: false, ..back }), Err(Keep::NoList));
        assert_eq!(cut_fits(Cut { host: false, ..back }), Err(Keep::NoList));
        assert_eq!(cut_fits(Cut { host: false, carried: true, ..back }), Err(Keep::NoList));
        assert_eq!(cut_fits(Cut::default()), Err(Keep::NoList));
    }

    #[test]
    fn a_carrier_refusal_is_counted_in_the_line_and_with_no_list_in_the_black_box() {
        let mut w = Window::default();
        w.kept[Keep::NoList.index()] = 0.3;
        w.kept[Keep::Carried.index()] = 0.4;
        let line = said(&w, 10.0);
        assert!(line.contains("no host list 0.30, a carrier's host list 0.40);"), "{line}");
        assert!(line.contains("0.70 kept inline"), "{line}");
        use mudskipper_blackbox::payload::unpack_u16x4;
        let p = payload(&w);
        assert_eq!(unpack_u16x4(p[0])[1], 7);
        assert_eq!(unpack_u16x4(p[2])[2], 7);
    }

    #[test]
    fn phase_bits_and_the_partners() {
        assert_eq!(bit_of(Some(78)), 78);
        assert_eq!(bit_of(None), UNNAMED);
        assert_eq!(bit_of(Some(200)), UNNAMED);
        let mask = |phases: &[u32]| {
            let mut m = [0u64; 2];
            for &p in phases {
                m[(p / 64) as usize] |= 1 << (p % 64);
            }
            m
        };
        assert!(beside_only([0, 0]), "a list with no work");
        assert!(beside_only(mask(&[74, 79, 81, 82])));
        assert!(beside_only(mask(&[75, 76, 77, 80])));
        // The builds' own phase (its two dispatches after the builds), the shadows, phase 1, none.
        for p in [78, 23, 26, 40, 1, UNNAMED] {
            assert!(!beside_only(mask(&[79, p])), "{p}");
        }
    }

    fn runs(r: &'static [Run]) -> impl Fn(usize) -> Run {
        move |i| r[i]
    }

    #[test]
    fn nothing_to_do_sends_the_submission_whole() {
        let r: &[Run] = &[Run::Beside, Run::Behind(Behind::Phase), Run::Behind(Behind::Structures)];
        assert_eq!(plan(&[0, 1, 2], runs(r), false, true), Plan::Whole);
    }

    #[test]
    fn a_side_list_goes_between_graphics_steps_and_the_wait_lands_before_the_first_unproven_list() {
        // The part before the builds (phase 78, its skinning), the builds, the partners 79 and 81,
        // then phase 1's tracing.
        let r: &[Run] = &[
            Run::Behind(Behind::Phase),
            Run::Side,
            Run::Beside,
            Run::Beside,
            Run::Behind(Behind::Structures),
            Run::Beside,
        ];
        assert_eq!(
            plan(&[0, 1, 2, 3, 4, 5], runs(r), false, true),
            Plan::Steps(vec![
                Step::Graphics(vec![0]),
                Step::Side(1),
                Step::Graphics(vec![2, 3]),
                Step::Wait(Behind::Structures),
                Step::Graphics(vec![4, 5]),
            ])
        );
    }

    #[test]
    fn the_wait_is_carried_to_the_next_submission_when_no_list_needs_it() {
        let r: &[Run] = &[Run::Behind(Behind::Phase), Run::Side, Run::Beside];
        assert_eq!(
            plan(&[0, 1, 2], runs(r), false, true),
            Plan::Steps(vec![Step::Graphics(vec![0]), Step::Side(1), Step::Graphics(vec![2])])
        );
        // The next submission, the wait owed: before its first unproven list, not before partners.
        let r: &[Run] = &[Run::Beside, Run::Behind(Behind::Phase), Run::Behind(Behind::Structures)];
        assert_eq!(
            plan(&[0, 1, 2], runs(r), true, true),
            Plan::Steps(vec![Step::Graphics(vec![0]), Step::Wait(Behind::Phase), Step::Graphics(vec![1, 2])])
        );
        // Owed, and the first list is unproven: the wait goes first.
        assert_eq!(
            plan(&[1, 2], runs(r), true, true),
            Plan::Steps(vec![Step::Wait(Behind::Phase), Step::Graphics(vec![1, 2])])
        );
    }

    #[test]
    fn two_side_lists_and_one_wait_behind_both() {
        let r: &[Run] = &[Run::Side, Run::Beside, Run::Side, Run::Behind(Behind::Phase)];
        assert_eq!(
            plan(&[0, 1, 2, 3], runs(r), false, true),
            Plan::Steps(vec![
                Step::Side(0),
                Step::Graphics(vec![1]),
                Step::Side(2),
                Step::Wait(Behind::Phase),
                Step::Graphics(vec![3]),
            ])
        );
    }

    #[test]
    fn a_list_named_twice_or_no_second_queue_runs_the_side_lists_inline_behind_the_owed_wait() {
        let r: &[Run] = &[Run::Beside, Run::Side, Run::Beside];
        assert_eq!(plan(&[0, 1, 2, 0], runs(r), false, true), Plan::Inline { wait: false, sides: 1 });
        assert_eq!(plan(&[0, 1, 2], runs(r), true, false), Plan::Inline { wait: true, sides: 1 });
        // A wait owed alone, no second queue: the whole submission behind it.
        let r: &[Run] = &[Run::Beside];
        assert_eq!(plan(&[0], runs(r), true, false), Plan::Inline { wait: true, sides: 0 });
    }

    #[test]
    fn a_window_goes_to_its_reasons_in_the_line_and_the_black_box() {
        let mut w = Window { moved: 2.5, sent: 2.5, inline: 0.1, beside: 3.0, ..Window::default() };
        w.kept[Keep::Phase.index()] = 0.5;
        w.kept[Keep::Unseen.index()] = 0.2;
        w.waits[Behind::Structures.index()] = 0.4;
        w.waits[Behind::Phase.index()] = 2.0;
        let line = said(&w, 300.0);
        assert!(line.starts_with("rt build queue per frame (CMAC_AMD_RT_BUILD_QUEUE) over 300 frames: 2.50 build calls"), "{line}");
        assert!(line.contains("0.70 kept inline (another phase 0.50,"), "{line}");
        assert!(line.contains("memory the counter cannot see 0.20,"), "{line}");
        assert!(line.contains("2.40 graphics waits for the builds (structures read or written 0.40, another phase 2.00,"), "{line}");
        assert!(line.contains("3.00 lists ran beside"), "{line}");
        use mudskipper_blackbox::payload::unpack_u16x4;
        let p = payload(&w);
        assert_eq!(unpack_u16x4(p[0]), [25, 7, 25, 1]);
        assert_eq!(unpack_u16x4(p[1]), [5, 0, 0, 0]);
        assert_eq!(unpack_u16x4(p[2]), [0, 2, 0, 30]);
        assert_eq!(unpack_u16x4(p[3]), [4, 20, 0, 24]);
    }
}
