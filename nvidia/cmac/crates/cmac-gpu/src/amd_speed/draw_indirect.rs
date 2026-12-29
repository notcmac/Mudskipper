//! The AMD speed plan's `draw-indirect` lane (`research/speed-plan/exec/lanes.md` section 4, row 5):
//! its black-box codes 809-816 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! # p08-s2 (merged with p08-a2): the per-draw counters (2026-12-26)
//!
//! Counts only, behind `CMAC_AMD_W0_COUNTERS` on an AMD card ([`super::w0::on`]). Off (the default,
//! and always on another card) `crate::draw` calls none of this: every call site is inside
//! `if w0::on()`, so no command, no value and no atomic changes. What is counted, per frame over a
//! window of [`WINDOW_FRAMES`] frames:
//!
//! - **Which root word changed** ([`root_words`]): at each send of a stage's user-data constants
//!   (`crate::draw`'s `Sent::constants`), by bind point: the sends, those with every word as sent
//!   before, those sent whole (no words known: a new root signature or the first of the list), and
//!   by where each changed word comes from ([`Src`]): the words changed, the sends that changed one
//!   of that source, and the sends whose changes are of that source alone (what p08's O2, stable list
//!   placement, could take out: `Src::Lists` alone).
//! - **Identical target re-sets** ([`Track::targets`]): `OMSetRenderTargets` of the title's whose
//!   handles, depth handle and full view descriptions (every byte of each `RtvRecord`) are those of
//!   its last set in the recording, with no target set of ours since ([`own_targets_set`]). The gate
//!   of p08-s4 (≥300 a frame). Also those that are identical but follow a set of ours (not
//!   skippable) and those with the same handles but another view description (why the compare is on
//!   the full description).
//! - **cmac variant alternation by cause** ([`Track::pipeline_set`]): each host pipeline set, as a
//!   new pipeline, another title pipeline of the same programs, the same title pipeline with another
//!   cmac variant (by what differs: the quad-mask variant, the inline or self-tuning sibling, the
//!   tile pipeline, other), or the same host pipeline set again after state of ours took it off.
//! - **Records written by the CPU vs the GPU, record stride** ([`indirect`]): each indirect execution
//!   by kind (draw, indexed, dispatch, mesh): its records (`max`) in title memory brought up to date
//!   from the CPU's side, or in the layer's own card memory (`Shadow::only_held`, which shaders
//!   write); its count buffer the same; its stride tight (the kind's argument size) or padded, and
//!   the strides seen.
//!
//! Each window: four log lines (`w0 per-draw ...`) and the black box's `amd.w0.per_draw` (809), one
//! event a part, `aux` = part | frames << 3 ([`Part`]; the words in [`events`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use cmac_shader::RootType;
use cmac_shader::emit::UserData;

use super::w0::Counter;

// p12-s1: more area phases and the water gathers' group counts (its own doc).
pub mod gathers;
// p12-g2: indirect dispatches with no group, counted on the card (its own doc).
pub mod empty;
// sc-everything-08: the pixel siblings' pick refuses a pipeline with no row before the search (its own doc).
pub mod tune_pick;
// p16-s1: the argument clamp's pipeline made on a worker at the render phases' fence (its own doc).
pub mod clamp_early;
// Waste hunt 4: the later clamps of a barrier-free group recorded at its first (its own doc).
pub mod clamp_ahead;
// p08-s4: a title target set the host list has already is left out (its own doc).
pub mod same_targets;
// p02-s1: indirect dispatches take their program's forced sibling (its own doc).
pub mod indirect_siblings;
// Waste hunt #10: why a picture-sized program stays in parts (its own doc).
pub mod whole_why;
pub use gathers::{
    budget_copy_bytes, check_how, check_slot, check_source, gather_report, more_area_phase, tag_zeros, take_tag_words,
};

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none (p08-s2's are
/// counts, not card times).
pub fn card_rows(_frames: f64, _rows: &mut Vec<super::CardRow>) {}

/// p08-s2's black-box code: `amd.w0.per_draw`.
pub const CODE_PER_DRAW: u16 = 809;

/// Frames a window of counts covers (about 5 s at 60 frames a second).
pub const WINDOW_FRAMES: u64 = 300;

// ---------------------------------------------------------------------------------------------
// Root words

/// Where a word of a stage's user data comes from (`crate::draw`'s `bind_variant`, in its order).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Src {
    /// A table's list just made for the bind: its offset in the scratch chunk.
    Lists = 0,
    /// The title's root constants.
    Constants = 1,
    /// The title's root view addresses.
    Views = 2,
    /// The title's table handles (no list made), heaps and other title words.
    Tables = 3,
    /// A host word of ours (`host_word`: memory base, view address, group base, quad mask, ...).
    Host = 4,
    /// A view's bias (`USER_VIEW_BIAS`).
    Bias = 5,
    /// Words of ours for a stage form: promoted shifts and rows, the table word, inline views.
    Forms = 6,
    /// A word no user-data entry names (a replacement's own, the promoted shifts' spare word).
    Unnamed = 7,
}

pub const SRCS: usize = 8;
const SRC_NAMES: [&str; SRCS] = ["lists", "title constants", "title views", "title tables", "host words", "view bias", "form words", "unnamed"];

/// The source of user-data entry `u`, whose table had a list made where `made` names its slot.
pub fn source(u: &UserData, made: &[(u8, u32)]) -> Src {
    use cmac_shader::emit::{USER_PROMOTED_ROWS, USER_PROMOTED_SHIFTS, USER_TABLE_WORD, USER_VIEW_BIAS};
    match u.root {
        RootType::Other(k) if k == USER_PROMOTED_SHIFTS || k == USER_PROMOTED_ROWS || k == USER_TABLE_WORD => Src::Forms,
        RootType::Other(k) if k == USER_VIEW_BIAS => Src::Bias,
        r if crate::pipeline::inline_v2::tagged(r) => Src::Forms,
        RootType::Other(_) => Src::Host,
        RootType::Table if made.iter().any(|m| m.0 == u.slot) => Src::Lists,
        RootType::Constants => Src::Constants,
        RootType::Descriptor => Src::Views,
        _ => Src::Tables,
    }
}

/// What one send of constants changed: `None` if sent whole (no words known or another length),
/// else the bit mask of the words that differ (a word past 64 sets bit 63's place in `beyond`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Diff {
    pub mask: u64,
    pub beyond: u32,
}

pub fn diff(old: Option<&[u32]>, new: &[u32]) -> Option<Diff> {
    let old = old.filter(|o| o.len() == new.len())?;
    let mut d = Diff { mask: 0, beyond: 0 };
    for (i, (a, b)) in old.iter().zip(new).enumerate() {
        if a != b {
            if i < 64 {
                d.mask |= 1 << i;
            } else {
                d.beyond += 1;
            }
        }
    }
    Some(d)
}

/// The words a send changed, by source: (words by source, sources touched as a bit mask).
pub fn by_source(d: Diff, user: &[UserData], made: &[(u8, u32)]) -> ([u32; SRCS], u8) {
    let mut words = [0u32; SRCS];
    let mut left = d.mask;
    for u in user {
        let bit = 1u64.checked_shl(u.index).unwrap_or(0);
        if left & bit != 0 {
            left &= !bit;
            words[source(u, made) as usize] += 1;
        }
    }
    words[Src::Unnamed as usize] += left.count_ones() + d.beyond;
    let touched = words.iter().enumerate().fold(0u8, |m, (i, &n)| if n > 0 { m | 1 << i } else { m });
    (words, touched)
}

struct Roots {
    sends: Counter,
    same: Counter,
    whole: Counter,
    words: [Counter; SRCS],
    touched: [Counter; SRCS],
    only: [Counter; SRCS],
}

impl Roots {
    const fn new() -> Self {
        Self {
            sends: Counter::new(),
            same: Counter::new(),
            whole: Counter::new(),
            words: [const { Counter::new() }; SRCS],
            touched: [const { Counter::new() }; SRCS],
            only: [const { Counter::new() }; SRCS],
        }
    }

    fn add(&self, on: bool, old: Option<&[u32]>, new: &[u32], user: &[UserData], made: &[(u8, u32)]) {
        self.sends.add_if(on, 1);
        let Some(d) = diff(old, new) else {
            self.whole.add_if(on, 1);
            return;
        };
        if d.mask == 0 && d.beyond == 0 {
            self.same.add_if(on, 1);
            return;
        }
        let (words, touched) = by_source(d, user, made);
        for i in 0..SRCS {
            self.words[i].add_if(on, u64::from(words[i]));
            if touched & 1 << i != 0 {
                self.touched[i].add_if(on, 1);
                if touched == 1 << i {
                    self.only[i].add_if(on, 1);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Targets and pipelines: what a draw state keeps

/// A host pipeline set's cause bits: the quad-mask variant, the inline or self-tuning sibling, the
/// tile pipeline.
pub const CAUSE_QUAD: u8 = 1;
pub const CAUSE_SIBLING: u8 = 2;
pub const CAUSE_TILE: u8 = 4;

/// The pipeline a draw state last set on its host list, as [`Track::pipeline_set`] tells them apart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Last {
    /// The title's pipeline (0: none yet).
    pub title: usize,
    /// The host pipeline set.
    pub host: usize,
    /// Its programs (a fold of the stages' hashes).
    pub programs: u64,
    /// Its cause bits.
    pub cause: u8,
}

/// What a host pipeline set was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PipelineSet {
    /// Other programs (or the first of the recording).
    New,
    /// Another title pipeline of the same programs.
    SamePrograms,
    /// The same title pipeline, another cmac variant: the cause bits that differ (0: none of them).
    Variant(u8),
    /// The same host pipeline set again (state of ours took it off: a clamp, a pass of ours).
    Again,
}

pub fn pipeline_kind(last: Last, now: Last) -> PipelineSet {
    if last.title == 0 {
        PipelineSet::New
    } else if now.title == last.title {
        if now.host == last.host { PipelineSet::Again } else { PipelineSet::Variant(now.cause ^ last.cause) }
    } else if now.programs == last.programs {
        PipelineSet::SamePrograms
    } else {
        PipelineSet::New
    }
}

/// What a title target set was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetSet {
    /// Other targets, or the first of the recording.
    New,
    /// Every handle and every byte of every view description as the set before, no set of ours
    /// since: the host list has them (p08-s4 could skip it).
    Identical,
    /// Identical, but a set of ours came between (not skippable).
    AfterOwn,
    /// The same handles with another view description (a slot written again).
    Redescribed,
}

/// What `crate::draw`'s `State` keeps for the counters (cleared with the state). Only this module
/// reads it, and only while [`super::w0::on`].
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Track {
    /// The last title target set: its handles' fold, its full description's fold, the own-set epoch
    /// then (`None`: none in this recording).
    targets: Option<(u64, u64, u64)>,
    last: Last,
    /// The cause bits of the variant being prepared (`prepare_variant`), taken at the bind.
    pub(crate) cause: u8,
    /// gaps-3 (2026-12-27): the next pipeline set is ours (an empty-draw count bound its compute
    /// pipeline, so the draw's pipeline is set again), and p08-s2 does not count it.
    own_rebind: bool,
}

fn fold(h: u64, w: u64) -> u64 {
    (h ^ w).wrapping_mul(0x100_0000_01b3).rotate_left(29)
}

const _: () = assert!(size_of::<crate::descriptor::RtvRecord>() == 40, "plain words, no padding");

/// Every byte of a view record (its tag, description and resource: `RtvRecord` is `repr(C)` plain
/// words without padding, checked above).
fn record_fold(h: u64, r: &crate::descriptor::RtvRecord) -> u64 {
    // SAFETY: a live, initialized `repr(C)` value of 40 bytes with no padding, read as words.
    let words: &[u64; 5] = unsafe { &*std::ptr::from_ref(r).cast::<[u64; 5]>() };
    words.iter().fold(h, |h, &w| fold(h, w))
}

impl Track {
    /// The title's target set: what it was against the last, in this recording.
    pub(crate) fn target_kind(&mut self, handles: u64, description: u64, epoch: u64) -> TargetSet {
        let was = self.targets.replace((handles, description, epoch));
        match was {
            Some((h, d, e)) if h == handles && d == description => {
                if e == epoch { TargetSet::Identical } else { TargetSet::AfterOwn }
            }
            Some((h, _, _)) if h == handles => TargetSet::Redescribed,
            _ => TargetSet::New,
        }
    }

    /// `crate::draw`'s `set_targets`, behind [`super::w0::on`], with its views just read.
    pub(crate) fn targets(
        &mut self,
        handles: &[u64],
        depth: u64,
        views: &[crate::descriptor::RtvRecord],
        depth_view: Option<&crate::descriptor::RtvRecord>,
    ) {
        let h = handles.iter().fold(fold(0, depth), |h, &x| fold(h, x));
        let h = fold(h, handles.len() as u64);
        let d = views.iter().fold(fold(h, views.len() as u64), record_fold);
        let d = depth_view.map_or(fold(d, 0), |r| record_fold(fold(d, 1), r));
        let kind = self.target_kind(h, d, OWN_TARGETS.load(Relaxed));
        TALLY.targets(true, kind);
        tick();
    }

    /// gaps-3: a count of ours took the draw's pipeline off the list; the next set is ours.
    pub(crate) fn own_rebind(&mut self) {
        self.own_rebind = true;
    }

    /// Whether the pipeline set being made is the title's, for p08-s2 (false once after
    /// [`Self::own_rebind`]: the set that puts back what our count took off).
    pub(crate) fn title_set(&mut self) -> bool {
        !std::mem::take(&mut self.own_rebind)
    }

    pub(crate) fn pipeline_kind(&mut self, now: Last) -> PipelineSet {
        let kind = pipeline_kind(self.last, now);
        self.last = now;
        kind
    }

    /// `crate::draw`'s `bind_variant` as it sets host pipeline `host` for title pipeline `title`
    /// (`p` the pipeline that runs), behind [`super::w0::on`]; `cause` the bits it was prepared with.
    pub(crate) fn pipeline_set(&mut self, compute: bool, title: usize, host: usize, p: &crate::pipeline::host::HostPipeline, cause: u8) {
        let programs = p.stages.iter().fold(0, |h, s| s.shader.hash.bytes().fold(fold(h, 0x5f), |h, b| fold(h, u64::from(b))));
        let kind = self.pipeline_kind(Last { title, host, programs, cause });
        TALLY.pipelines(true, compute, kind);
        tick();
    }
}

/// Target sets of ours on title lists since the start (behind [`super::w0::on`] or p08-s4's switch).
static OWN_TARGETS: AtomicU64 = AtomicU64::new(0);

/// A target set of ours on a title's list (the twin pass, a recording's settle): the title's next
/// set is not identical to what the list has. Nothing while [`super::w0::on`] and p08-s4's
/// [`same_targets::SWITCH`] are off (with the latter on, the epoch is part of what it compares).
#[inline]
pub fn own_targets_set() {
    if super::w0::on() || same_targets::SWITCH.on() {
        OWN_TARGETS.fetch_add(1, Relaxed);
    }
}

// ---------------------------------------------------------------------------------------------
// Indirect records

/// The indirect kinds by `crate::draw`'s numbers: draw 0, indexed 1, dispatch 2, mesh 10.
pub const KINDS: usize = 4;
const KIND_NAMES: [&str; KINDS] = ["draw", "indexed", "dispatch", "mesh"];
/// Each kind's argument size in bytes (`D3D12_DRAW_ARGUMENTS` 16, indexed 20, dispatch and mesh 12).
const KIND_BYTES: [u32; KINDS] = [16, 20, 12, 12];

pub fn kind_index(kind: u32) -> Option<usize> {
    match kind {
        0 => Some(0),
        1 => Some(1),
        2 => Some(2),
        10 => Some(3),
        _ => None,
    }
}

/// Strides seen: (kind index, stride, executions); the first [`STRIDES`] pairs, the rest summed in
/// the last row's count with stride 0.
const STRIDES: usize = 8;
static STRIDE_SEEN: Mutex<Vec<(usize, u32, u64)>> = Mutex::new(Vec::new());

fn stride_seen(seen: &mut Vec<(usize, u32, u64)>, kind: usize, stride: u32) {
    if let Some(s) = seen.iter_mut().find(|s| s.0 == kind && s.1 == stride) {
        s.2 += 1;
    } else if seen.len() < STRIDES {
        seen.push((kind, stride, 1));
    } else if let Some(s) = seen.iter_mut().find(|s| s.1 == 0 && s.0 == usize::MAX) {
        s.2 += 1;
    } else {
        // (the last row becomes the rest)
        let last = seen.last_mut().expect("full");
        *last = (usize::MAX, 0, last.2 + 1);
    }
}

struct Records {
    /// By kind: [CPU-written, GPU-written].
    calls: [[Counter; 2]; KINDS],
    records: [[Counter; 2]; KINDS],
    /// Count buffers: [CPU-written, GPU-written].
    counted: [Counter; 2],
    tight: [Counter; KINDS],
    padded: [Counter; KINDS],
}

impl Records {
    const fn new() -> Self {
        Self {
            calls: [const { [const { Counter::new() }; 2] }; KINDS],
            records: [const { [const { Counter::new() }; 2] }; KINDS],
            counted: [const { Counter::new() }; 2],
            tight: [const { Counter::new() }; KINDS],
            padded: [const { Counter::new() }; KINDS],
        }
    }

    fn add(&self, on: bool, k: usize, stride: u32, max: u32, gpu: bool, count_gpu: Option<bool>) {
        let g = usize::from(gpu);
        self.calls[k][g].add_if(on, 1);
        self.records[k][g].add_if(on, u64::from(max));
        if let Some(c) = count_gpu {
            self.counted[usize::from(c)].add_if(on, 1);
        }
        if stride == KIND_BYTES[k] { &self.tight[k] } else { &self.padded[k] }.add_if(on, 1);
    }
}

/// `crate::draw`'s `execute_indirect` once its call is recorded, behind [`super::w0::on`]: its kind,
/// stride and records, and whether its arguments (and its count) are in the layer's own card memory,
/// which shaders write (`Shadow::only_held`), rather than title memory the CPU wrote.
pub(crate) fn indirect(kind: u32, stride: u32, max: u32, args_gpu: bool, count_gpu: Option<bool>) {
    let Some(k) = kind_index(kind) else { return };
    TALLY.records.add(true, k, stride, max, args_gpu, count_gpu);
    stride_seen(&mut STRIDE_SEEN.lock().unwrap_or_else(|e| e.into_inner()), k, stride);
    tick();
}

// ---------------------------------------------------------------------------------------------
// The tally and its window

struct Targets {
    sets: Counter,
    identical: Counter,
    after_own: Counter,
    redescribed: Counter,
}

struct Pipelines {
    sets: [Counter; 2],
    new: Counter,
    same_programs: Counter,
    /// The same title pipeline, another variant: by cause bit (quad, sibling, tile), then none.
    variant: [Counter; 4],
    again: Counter,
}

struct Tally {
    roots: [Roots; 2],
    targets: Targets,
    pipelines: Pipelines,
    records: Records,
}

impl Tally {
    const fn new() -> Self {
        Self {
            roots: [Roots::new(), Roots::new()],
            targets: Targets { sets: Counter::new(), identical: Counter::new(), after_own: Counter::new(), redescribed: Counter::new() },
            pipelines: Pipelines {
                sets: [const { Counter::new() }; 2],
                new: Counter::new(),
                same_programs: Counter::new(),
                variant: [const { Counter::new() }; 4],
                again: Counter::new(),
            },
            records: Records::new(),
        }
    }

    fn targets(&self, on: bool, kind: TargetSet) {
        let t = &self.targets;
        t.sets.add_if(on, 1);
        match kind {
            TargetSet::New => {}
            TargetSet::Identical => t.identical.add_if(on, 1),
            TargetSet::AfterOwn => t.after_own.add_if(on, 1),
            TargetSet::Redescribed => t.redescribed.add_if(on, 1),
        }
    }

    fn pipelines(&self, on: bool, compute: bool, kind: PipelineSet) {
        let p = &self.pipelines;
        p.sets[usize::from(compute)].add_if(on, 1);
        match kind {
            PipelineSet::New => p.new.add_if(on, 1),
            PipelineSet::SamePrograms => p.same_programs.add_if(on, 1),
            PipelineSet::Again => p.again.add_if(on, 1),
            PipelineSet::Variant(bits) => {
                for (i, bit) in [CAUSE_QUAD, CAUSE_SIBLING, CAUSE_TILE].into_iter().enumerate() {
                    if bits & bit != 0 {
                        p.variant[i].add_if(on, 1);
                    }
                }
                if bits == 0 {
                    p.variant[3].add_if(on, 1);
                }
            }
        }
    }

    /// Every count of the window, taken (reset to 0), in [`Snapshot`]'s order.
    fn take(&self) -> Snapshot {
        let t = |c: &Counter| c.take();
        let roots = |r: &Roots| RootsSnap {
            sends: t(&r.sends),
            same: t(&r.same),
            whole: t(&r.whole),
            words: r.words.each_ref().map(t),
            touched: r.touched.each_ref().map(t),
            only: r.only.each_ref().map(t),
        };
        let rec = &self.records;
        Snapshot {
            roots: [roots(&self.roots[0]), roots(&self.roots[1])],
            targets: [t(&self.targets.sets), t(&self.targets.identical), t(&self.targets.after_own), t(&self.targets.redescribed)],
            pipeline_sets: self.pipelines.sets.each_ref().map(t),
            pipeline_kinds: [t(&self.pipelines.new), t(&self.pipelines.same_programs), t(&self.pipelines.again)],
            variants: self.pipelines.variant.each_ref().map(t),
            calls: rec.calls.each_ref().map(|c| c.each_ref().map(t)),
            records: rec.records.each_ref().map(|c| c.each_ref().map(t)),
            counted: rec.counted.each_ref().map(t),
            tight: rec.tight.each_ref().map(t),
            padded: rec.padded.each_ref().map(t),
        }
    }
}

static TALLY: Tally = Tally::new();

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RootsSnap {
    sends: u64,
    same: u64,
    whole: u64,
    words: [u64; SRCS],
    touched: [u64; SRCS],
    only: [u64; SRCS],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Snapshot {
    roots: [RootsSnap; 2],
    /// sets, identical, after a set of ours, same handles another description
    targets: [u64; 4],
    /// graphics, compute
    pipeline_sets: [u64; 2],
    /// new, same programs, again
    pipeline_kinds: [u64; 3],
    /// quad, sibling, tile, none of them
    variants: [u64; 4],
    calls: [[u64; 2]; KINDS],
    records: [[u64; 2]; KINDS],
    counted: [u64; 2],
    tight: [u64; KINDS],
    padded: [u64; KINDS],
}

/// The window's first frame + 1 (0: no window yet).
static WINDOW_AT: AtomicU64 = AtomicU64::new(0);

/// After a count: the window's lines and events once [`WINDOW_FRAMES`] frames have begun since it
/// opened (`crate::frame::current`).
fn tick() {
    let now = crate::frame::current();
    let at = WINDOW_AT.load(Relaxed);
    if at == 0 {
        let _ = WINDOW_AT.compare_exchange(0, now + 1, Relaxed, Relaxed);
        return;
    }
    let frames = now.saturating_sub(at - 1);
    if frames >= WINDOW_FRAMES && WINDOW_AT.compare_exchange(at, now + 1, Relaxed, Relaxed).is_ok() {
        report(frames);
    }
}

fn report(frames: u64) {
    let s = TALLY.take();
    let strides = std::mem::take(&mut *STRIDE_SEEN.lock().unwrap_or_else(|e| e.into_inner()));
    for line in lines(&s, &strides, frames) {
        crate::overlay::record::logged("W0", line);
    }
    if mudskipper_blackbox::running() {
        for (part, p) in events(&s, frames) {
            super::event(CODE_PER_DRAW, aux(part, frames), p);
        }
    }
}

/// [`CODE_PER_DRAW`]'s parts (`aux` bits 0-2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Part {
    RootsGraphics = 0,
    RootsCompute = 1,
    Targets = 2,
    Pipelines = 3,
    Records = 4,
}

/// `aux`: the part in bits 0-2, the window's frames (at most 4095) above.
pub fn aux(part: Part, frames: u64) -> u16 {
    part as u16 | (frames.min(0xFFF) as u16) << 3
}

/// The window's events, every count ×10 a frame (`crate::cutdiag::x10`):
/// - roots (graphics, compute): `[sends | same (32 each), whole | words changed, sends touching
///   lists, title constants, title views, title tables (16 each), sends whose changes are lists
///   alone, title constants alone, host words alone, unnamed alone (16 each)]`;
/// - targets: `[sets, identical, identical after a set of ours, same handles another description]`;
/// - pipelines: `[graphics sets | compute sets, new | same programs, again | -, variants by quad,
///   sibling, tile, none (16 each)]`;
/// - records: `[CPU-written calls | GPU-written calls, CPU records | GPU records, count buffers
///   CPU | GPU, padded strides of draw, indexed, dispatch, mesh (16 each)]`.
fn events(s: &Snapshot, frames: u64) -> [(Part, [u64; 4]); 5] {
    use crate::cutdiag::{pack16, pack32, x10};
    let x = |n: u64| x10(n, frames);
    let roots = |r: &RootsSnap| {
        let words: u64 = r.words.iter().sum();
        [
            pack32(x(r.sends), x(r.same)),
            pack32(x(r.whole), x(words)),
            pack16([x(r.touched[0]), x(r.touched[1]), x(r.touched[2]), x(r.touched[3])]),
            pack16([x(r.only[0]), x(r.only[1]), x(r.only[4]), x(r.only[7])]),
        ]
    };
    let sum = |a: &[[u64; 2]; KINDS], i: usize| a.iter().map(|c| c[i]).sum::<u64>();
    [
        (Part::RootsGraphics, roots(&s.roots[0])),
        (Part::RootsCompute, roots(&s.roots[1])),
        (Part::Targets, s.targets.map(x)),
        (
            Part::Pipelines,
            [
                pack32(x(s.pipeline_sets[0]), x(s.pipeline_sets[1])),
                pack32(x(s.pipeline_kinds[0]), x(s.pipeline_kinds[1])),
                pack32(x(s.pipeline_kinds[2]), 0),
                pack16(s.variants.map(x)),
            ],
        ),
        (
            Part::Records,
            [
                pack32(x(sum(&s.calls, 0)), x(sum(&s.calls, 1))),
                pack32(x(sum(&s.records, 0)), x(sum(&s.records, 1))),
                pack32(x(s.counted[0]), x(s.counted[1])),
                pack16(s.padded.map(x)),
            ],
        ),
    ]
}

/// The window's log lines.
fn lines(s: &Snapshot, strides: &[(usize, u32, u64)], frames: u64) -> Vec<String> {
    let f = frames.max(1) as f64;
    let a = |n: u64| n as f64 / f;
    let named = |counts: &[u64], names: &[&str]| -> String {
        let parts: Vec<String> =
            counts.iter().zip(names).filter(|(n, _)| **n > 0).map(|(n, name)| format!("{name} {:.1}", a(*n))).collect();
        if parts.is_empty() { "none".to_owned() } else { parts.join(", ") }
    };
    let head = format!("w0 per-draw (p08-s2, CMAC_AMD_W0_COUNTERS) over {frames} frames, a frame:");
    let mut out = Vec::new();
    for (bp, name) in [(0, "graphics"), (1, "compute")] {
        let r = &s.roots[bp];
        if r.sends == 0 {
            continue;
        }
        out.push(format!(
            "{head} root constants ({name}): {:.1} sends, {:.1} as sent before, {:.1} sent whole (new root signature or \
             first); words changed by source: {}; sends that changed a word of: {}; sends whose changes are of one source \
             alone: {}",
            a(r.sends),
            a(r.same),
            a(r.whole),
            named(&r.words, &SRC_NAMES),
            named(&r.touched, &SRC_NAMES),
            named(&r.only, &SRC_NAMES),
        ));
    }
    let t = &s.targets;
    out.push(format!(
        "{head} target re-sets: {:.1} identical of {:.1} (same handles and full view descriptions, no set of ours \
         between); {:.1} identical after a set of ours; {:.1} same handles with another view description",
        a(t[1]),
        a(t[0]),
        a(t[2]),
        a(t[3]),
    ));
    out.push(format!(
        "{head} pipeline sets: {:.1} graphics, {:.1} compute; new programs {:.1}, another title pipeline of the same \
         programs {:.1}, the same host pipeline again {:.1}; the same title pipeline with another cmac variant by cause: {}",
        a(s.pipeline_sets[0]),
        a(s.pipeline_sets[1]),
        a(s.pipeline_kinds[0]),
        a(s.pipeline_kinds[1]),
        a(s.pipeline_kinds[2]),
        named(&s.variants, &["quad mask", "sibling", "tile", "none of these"]),
    ));
    let mut by_kind = Vec::new();
    for k in 0..KINDS {
        let calls = s.calls[k][0] + s.calls[k][1];
        if calls == 0 {
            continue;
        }
        by_kind.push(format!(
            "{} {:.1} (records CPU-written {:.1} in {:.1} calls, GPU-written {:.1} in {:.1}; stride tight {:.1}, padded {:.1})",
            KIND_NAMES[k],
            a(calls),
            a(s.records[k][0]),
            a(s.calls[k][0]),
            a(s.records[k][1]),
            a(s.calls[k][1]),
            a(s.tight[k]),
            a(s.padded[k]),
        ));
    }
    let strides: Vec<String> = strides
        .iter()
        .map(|&(k, stride, n)| match KIND_NAMES.get(k) {
            Some(name) => format!("{name} {stride} B {:.1}", a(n)),
            None => format!("others {:.1}", a(n)),
        })
        .collect();
    out.push(format!(
        "{head} indirect executions: {}; count buffers CPU-written {:.1}, GPU-written {:.1}; strides: {}",
        if by_kind.is_empty() { "none".to_owned() } else { by_kind.join("; ") },
        a(s.counted[0]),
        a(s.counted[1]),
        if strides.is_empty() { "none".to_owned() } else { strides.join(", ") },
    ));
    out
}

/// `crate::draw`'s `bind_variant` before `Sent::constants`, behind [`super::w0::on`]: the stage's
/// user data `new` against what the list has at the parameter (`old`: `None` when not known).
pub(crate) fn root_words(compute: bool, old: Option<&[u32]>, new: &[u32], user: &[UserData], made: &[(u8, u32)]) {
    TALLY.roots[usize::from(compute)].add(true, old, new, user, made);
    tick();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(index: u32, slot: u8, root: RootType) -> UserData {
        UserData { index, slot, root, dword: 0 }
    }

    #[test]
    fn sources_follow_the_bind_order() {
        use cmac_shader::emit::{USER_PROMOTED_SHIFTS, USER_VIEW_BIAS};
        let made = [(3u8, 64u32)];
        assert_eq!(source(&u(0, 3, RootType::Table), &made), Src::Lists);
        assert_eq!(source(&u(0, 4, RootType::Table), &made), Src::Tables);
        assert_eq!(source(&u(0, 1, RootType::Constants), &made), Src::Constants);
        assert_eq!(source(&u(0, 1, RootType::Descriptor), &made), Src::Views);
        assert_eq!(source(&u(0, 0, RootType::Other(USER_VIEW_BIAS)), &made), Src::Bias);
        assert_eq!(source(&u(0, 0, RootType::Other(USER_PROMOTED_SHIFTS)), &made), Src::Forms);
        assert_eq!(source(&u(0, 0, RootType::Other(cmac_shader::emit::USER_MEMORY_BASE)), &made), Src::Host);
    }

    #[test]
    fn a_send_is_whole_same_or_changed_by_source() {
        assert_eq!(diff(None, &[1, 2]), None);
        assert_eq!(diff(Some(&[1]), &[1, 2]), None, "another length: sent whole");
        assert_eq!(diff(Some(&[1, 2]), &[1, 2]), Some(Diff { mask: 0, beyond: 0 }));
        let d = diff(Some(&[1, 2, 3, 4]), &[1, 9, 3, 8]).unwrap();
        assert_eq!(d.mask, 0b1010);
        let user = [u(1, 3, RootType::Table), u(2, 1, RootType::Constants)];
        let (words, touched) = by_source(d, &user, &[(3, 0)]);
        assert_eq!(words[Src::Lists as usize], 1);
        assert_eq!(words[Src::Unnamed as usize], 1, "word 3 is named by no entry");
        assert_eq!(touched, 1 << Src::Lists as u8 | 1 << Src::Unnamed as u8);
    }

    #[test]
    fn roots_count_only_while_on() {
        let r = Roots::new();
        let user = [u(0, 3, RootType::Table)];
        r.add(false, Some(&[1]), &[2], &user, &[(3, 0)]);
        assert_eq!(r.sends.get() + r.words[0].get() + r.only[0].get(), 0, "off: nothing counts");
        r.add(true, Some(&[1]), &[2], &user, &[(3, 0)]);
        r.add(true, Some(&[2]), &[2], &user, &[(3, 0)]);
        r.add(true, None, &[2], &user, &[(3, 0)]);
        assert_eq!((r.sends.get(), r.same.get(), r.whole.get()), (3, 1, 1));
        assert_eq!((r.words[0].get(), r.touched[0].get(), r.only[0].get()), (1, 1, 1));
    }

    #[test]
    fn target_sets_are_told_apart() {
        let mut t = Track::default();
        assert_eq!(t.target_kind(1, 10, 0), TargetSet::New);
        assert_eq!(t.target_kind(1, 10, 0), TargetSet::Identical);
        assert_eq!(t.target_kind(1, 10, 1), TargetSet::AfterOwn, "a set of ours came between");
        assert_eq!(t.target_kind(1, 11, 1), TargetSet::Redescribed);
        assert_eq!(t.target_kind(2, 11, 1), TargetSet::New);
        assert_eq!(Track::default().target_kind(1, 10, 0), TargetSet::New, "a cleared state knows none");
    }

    #[test]
    fn the_full_description_decides() {
        // SAFETY: plain words (the record's tag, description and resource address, never followed).
        let record = |w: u64| unsafe { std::mem::transmute::<[u64; 5], crate::descriptor::RtvRecord>([1, 2, 3, w, 5]) };
        let (r, other) = (record(0x40), record(0x41));
        assert_eq!(record_fold(7, &r), record_fold(7, &r));
        assert_ne!(record_fold(7, &r), record_fold(7, &other));
    }

    #[test]
    fn pipeline_sets_by_cause() {
        let a = Last { title: 1, host: 10, programs: 5, cause: 0 };
        assert_eq!(pipeline_kind(Last::default(), a), PipelineSet::New);
        assert_eq!(pipeline_kind(a, a), PipelineSet::Again);
        assert_eq!(pipeline_kind(a, Last { host: 11, cause: CAUSE_QUAD, ..a }), PipelineSet::Variant(CAUSE_QUAD));
        assert_eq!(
            pipeline_kind(Last { cause: CAUSE_QUAD, ..a }, Last { host: 11, cause: CAUSE_SIBLING, ..a }),
            PipelineSet::Variant(CAUSE_QUAD | CAUSE_SIBLING)
        );
        assert_eq!(pipeline_kind(a, Last { title: 2, host: 12, ..a }), PipelineSet::SamePrograms);
        assert_eq!(pipeline_kind(a, Last { title: 2, host: 12, programs: 6, cause: 0 }), PipelineSet::New);
    }

    #[test]
    fn own_rebind_is_not_a_title_set() {
        let mut t = Track::default();
        assert!(t.title_set(), "no count of ours: the title's set");
        t.own_rebind();
        assert!(!t.title_set(), "the set after our count is ours");
        assert!(t.title_set(), "only that one set");
    }

    #[test]
    fn records_by_writer_and_stride() {
        let r = Records::new();
        r.add(false, 3, 12, 1, true, None);
        assert_eq!(r.calls[3][1].get(), 0, "off: nothing counts");
        r.add(true, 3, 12, 1, true, None);
        r.add(true, 3, 16, 4, false, Some(true));
        assert_eq!((r.calls[3][1].get(), r.calls[3][0].get(), r.records[3][0].get()), (1, 1, 4));
        assert_eq!((r.tight[3].get(), r.padded[3].get(), r.counted[1].get()), (1, 1, 1));
        assert_eq!(kind_index(10), Some(3));
        assert_eq!(kind_index(7), None);
        let mut seen = Vec::new();
        for s in 0..10 {
            stride_seen(&mut seen, 0, 16 + s * 4);
        }
        stride_seen(&mut seen, 0, 16);
        assert_eq!(seen.len(), STRIDES);
        assert_eq!(seen[0], (0, 16, 2));
        assert_eq!(seen[STRIDES - 1], (usize::MAX, 0, 3), "the rest summed");
    }

    #[test]
    fn the_window_lines_and_events() {
        let mut s = Snapshot { targets: [600, 300, 0, 0], ..Snapshot::default() };
        s.roots[0].sends = 300;
        s.roots[0].only[0] = 150;
        s.calls[3][0] = 300;
        s.records[3][0] = 300;
        s.tight[3] = 300;
        let lines = lines(&s, &[(3, 12, 300)], 300);
        assert_eq!(lines.len(), 4, "graphics roots, targets, pipelines, records (no compute sends)");
        assert!(lines[1].contains("target re-sets: 1.0 identical of 2.0"), "{}", lines[1]);
        assert!(lines[3].contains("mesh 1.0"), "{}", lines[3]);
        let ev = events(&s, 300);
        assert_eq!(ev[2], (Part::Targets, [20, 10, 0, 0]));
        assert_eq!(aux(Part::Records, 300), 4 | 300 << 3);
        assert!(super::super::plan_code(CODE_PER_DRAW));
    }

    #[test]
    fn off_another_card_nothing_counts_or_moves() {
        // The NVIDIA (any other card) path and the unset switch: `crate::draw` calls nothing of this
        // module unless `w0::on()`, which is off here, and `own_targets_set` writes nothing.
        for amd in [false, true] {
            super::super::test_card(amd, || {
                assert!(!super::super::w0::on(), "CMAC_AMD_W0_COUNTERS is never set in tests");
                let before = OWN_TARGETS.load(Relaxed);
                own_targets_set();
                assert_eq!(OWN_TARGETS.load(Relaxed), before);
            });
        }
        let mut rows = Vec::new();
        card_rows(300.0, &mut rows);
        assert!(rows.is_empty());
    }
}
