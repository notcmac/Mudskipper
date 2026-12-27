//! p12-g2 (2026-12-26): indirect dispatches with no group, counted a frame. Counts only, behind
//! `CMAC_AMD_W0_COUNTERS` on an AMD card ([`super::super::w0::on`]), in every build.
//!
//! The RGP captures of 2026-12-26 found many indirect dispatches that launch no wave (the
//! `2bf91065...` family of render phases 1 and 11, about 150 pipelines, and 28 of the 37
//! dispatches of the water gathers' group): 0.3-0.5 µs of command processor time each, about
//! 0.2 ms a frame at Potato [measured, RGP]. How many there are a frame in a whole flight, and
//! how many of them run no group at all, decides whether a skip is worth looking for. The group
//! counts are written by the card, so the CPU cannot see them; this counts them on the card:
//!
//! - **The count** (`crate::indirect::empty_count`, from `crate::draw`'s `execute_indirect` for
//!   kind dispatch): before the execution, one group of a small compute pipeline of ours
//!   ([`source`]) reads the records the execution will run (up to the title's count buffer's
//!   count, if it gives one, and at most [`MOST_RECORDS`]) and adds, in the list's budget words
//!   from [`WORD0`]: by [`Bucket`], the executions checked and those that run no group (every
//!   record run has a dimension of 0, or the count is 0); then the records run and those with no
//!   group. It writes nothing else: no record, no budget. The title's barrier to execute-indirect,
//!   widened to compute reads (`crate::barriers` `Read::widen`, in every build), orders its read
//!   as it orders the clamp's.
//! - **The words** come back with the budget's own (the hooks of p12-s1 in
//!   `research/speed-plan/exec/hooks/draw-indirect.md`: zeroed with the card's copy
//!   ([`super::gathers::tag_zeros`]), copied back ([`super::gathers::budget_copy_bytes`]), read and
//!   zeroed at the list's next submission ([`super::gathers::take_tag_words`] calls [`take_words_for`]).
//! - **Each window** of [`super::WINDOW_FRAMES`] frames (on the recording thread, at a count): the
//!   log line `w0 empty indirect (p12-g2, ...)`, which says "indirect dispatches: N, with 0 groups
//!   Z" a frame and the same by bucket, and the black box's `amd.w0.empty_indirect` (812), one event a
//!   bucket.
//!
//! gaps-3 (the next plan's 3c, 2026-12-27): the same count for indirect **draws** (draw, indexed
//! draw, mesh draw), by kind and by render phase ([`DrawKind`], [`phase_slot`]: the first
//! [`PHASE_SLOTS`]` - 1` phases named get a slot each, the rest and none share the last). A draw
//! record runs nothing when its vertex or index count or its instance count is 0 (a mesh record:
//! any of its three group counts). Each window: the log line `w0 empty indirect draws (gaps-3,
//! ...)` and the black box's meta `amd.w0.empty_indirect_draws` (the line; no event code of its
//! own). It ranks p08-s7's phases. The count binds a compute pipeline in the draw's list: the
//! draw's graphics pipeline is bound again after it (`crate::draw` clears its bound pipeline),
//! the graphics root signature and its arguments are not touched by a compute bind, and no
//! render pass is open in cmac's lists (risk-8's state-restore rule).
//!
//! The groups counted are those the title asked (its records as written), not what the clamp
//! made of them; a record executed in parts that the list's budget empties is counted as asked.
//!
//! Off (the default, and always on another card): `crate::draw` calls none of this (the call is
//! behind `w0::on()`), the budget hooks give the stock bytes, no zeroing and read nothing, so no
//! command, value or atomic changes. On, each indirect dispatch records one more dispatch of ours
//! (and the list's budget zeroing and copy back where the list had none): a cost the W0 flight's
//! card times carry, which is why this is a counter flight's switch and never a default.

use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::super::w0::Counter;

/// `amd.w0.empty_indirect`: each window, one event a [`Bucket`] that recorded a count.
/// `aux` = the bucket | frames << 3; `p` = `[dispatches checked, with no group, records run, records
/// with no group]`, each ×10 a frame (`crate::cutdiag::x10`).
pub const CODE_EMPTY_INDIRECT: u16 = 812;

/// The first budget word of the counts (p12-s1's gathers have words 10-17).
pub const WORD0: usize = 18;
/// Where the executions are recorded: render phase 1, render phase 11 (the `2bf9` family's two
/// phases), any other or none named (the phases are named with `CMAC_CARD_TIMES`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Bucket {
    Phase1 = 0,
    Phase11 = 1,
    Other = 2,
}

pub const BUCKETS: usize = 3;
const BUCKET_NAMES: [&str; BUCKETS] = ["phase 1", "phase 11", "other phases or none named"];

/// Words a bucket: dispatches checked, those with no group.
pub const BUCKET_WORDS: usize = 2;
/// The word of the records run (and the next, those with no group).
pub const RECORD_WORD: usize = WORD0 + BUCKETS * BUCKET_WORDS;
/// The dispatches' words (p12-g2).
pub const DISPATCH_WORDS: usize = BUCKETS * BUCKET_WORDS + 2;

/// gaps-3: the kinds of indirect draw counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum DrawKind {
    Draw = 0,
    Indexed = 1,
    Mesh = 2,
}

pub const DRAW_KINDS: usize = 3;
const DRAW_KIND_NAMES: [&str; DRAW_KINDS] = ["draw", "indexed", "mesh"];

impl DrawKind {
    /// The kind of an indirect execution's `kind` (`crate::draw`: 0 draw, 1 indexed, 10 mesh);
    /// `None` for a dispatch (2) or any other. Pure.
    pub fn of(kind: u32) -> Option<DrawKind> {
        match kind {
            0 => Some(DrawKind::Draw),
            1 => Some(DrawKind::Indexed),
            10 => Some(DrawKind::Mesh),
            _ => None,
        }
    }
}

/// gaps-3: the first word of the draws' words by kind (executions checked, those that draw nothing).
pub const DRAW_KIND_WORD: usize = WORD0 + DISPATCH_WORDS;
/// gaps-3: the word of the draw records run (and the next, those that draw nothing).
pub const DRAW_RECORD_WORD: usize = DRAW_KIND_WORD + DRAW_KINDS * BUCKET_WORDS;
/// gaps-3: phase slots (the last: the phases past the others, and none named).
pub const PHASE_SLOTS: usize = 13;
/// gaps-3: the first word of the draws' words by phase slot.
pub const DRAW_PHASE_WORD: usize = DRAW_RECORD_WORD + 2;
/// All the words.
pub const WORDS: usize = DISPATCH_WORDS + DRAW_KINDS * BUCKET_WORDS + 2 + PHASE_SLOTS * BUCKET_WORDS;
/// The end of the words, in bytes.
pub const END_BYTES: u64 = ((WORD0 + WORDS) * 4) as u64;
const _: () = assert!(END_BYTES <= 256, "inside the list's 256-byte budget");
const _: () = assert!(DRAW_PHASE_WORD + PHASE_SLOTS * BUCKET_WORDS == WORD0 + WORDS, "the draws' words end the layout");
const _: () = assert!(WORD0 >= super::gathers::TAG_WORD0 + super::gathers::TAG_WORDS, "after p12-s1's words");

/// Most records of one execution read (a bigger `max` reads its first ones).
pub const MOST_RECORDS: u32 = 65_536;

/// The bit of the count's `has_count` from which the bucket goes (bit 0: a count buffer).
pub const BUCKET_SHIFT: u32 = 8;

/// The bucket of render phase `phase`. Pure.
pub fn bucket(phase: Option<u8>) -> Bucket {
    match phase {
        Some(1) => Bucket::Phase1,
        Some(11) => Bucket::Phase11,
        _ => Bucket::Other,
    }
}

/// The count's `has_count`: bit 0 a count buffer, the bucket from [`BUCKET_SHIFT`]. Pure.
pub const fn how(counted: bool, b: Bucket) -> u32 {
    (counted as u32) | ((b as u32) << BUCKET_SHIFT)
}

/// The count's HLSL (the clamp's root signature: constants b0, SRVs t0 and t1, UAVs u0 and u1; u0
/// is not used). Written for both compilers, as the clamp's.
pub fn source() -> String {
    format!(
        r#"
cbuffer Record : register(b0) {{
    // 2 a dispatch (p12-g2); 0 a draw, 1 an indexed draw, 10 a mesh draw (gaps-3).
    uint kind;
    uint stride;
    uint records;
    uint args_offset;
    // Bit 0: a count buffer bounds the records; bits {BUCKET_SHIFT} up: the bucket.
    uint has_count;
    uint count_offset;
}};
StructuredBuffer<uint> src_args : register(t0);
StructuredBuffer<uint> count_buf : register(t1);
RWStructuredBuffer<uint> budget : register(u1);
groupshared uint run_n;
groupshared uint empty_n;
// p12-g2 (CMAC_AMD_W0_COUNTERS): one group; reads the records the execution runs and adds, from
// budget word {WORD0}, by bucket: the executions, those that run no group; then (word {RECORD_WORD})
// the records run and those with no group. Nothing else is written.
[numthreads(64, 1, 1)]
void main(uint gi : SV_GroupIndex) {{
    if (gi == 0u) {{
        run_n = 0u;
        empty_n = 0u;
    }}
    GroupMemoryBarrierWithGroupSync();
    uint n = min(records, {MOST_RECORDS}u);
    if ((has_count & 1u) != 0u) {{
        n = min(n, count_buf[count_offset / 4u]);
    }}
    uint stride_words = stride / 4u;
    uint mine = 0u;
    uint none = 0u;
    // A draw record (vertex or index count, instance count first) draws nothing when either is 0;
    // a dispatch or mesh record when any of its three group counts is.
    bool two = kind == 0u || kind == 1u;
    for (uint r = gi; r < n; r += 64u) {{
        uint at = (args_offset / 4u) + r * stride_words;
        mine += 1u;
        if (src_args[at] == 0u || src_args[at + 1u] == 0u || (!two && src_args[at + 2u] == 0u)) {{
            none += 1u;
        }}
    }}
    uint was;
    if (mine != 0u) {{
        InterlockedAdd(run_n, mine, was);
        InterlockedAdd(empty_n, none, was);
    }}
    GroupMemoryBarrierWithGroupSync();
    if (gi == 0u && kind != 2u) {{
        // gaps-3: a draw, by kind and by phase slot.
        uint k = kind == 10u ? 2u : min(kind, 1u);
        uint kw = {DRAW_KIND_WORD}u + k * {BUCKET_WORDS}u;
        uint pw = {DRAW_PHASE_WORD}u + min(has_count >> {BUCKET_SHIFT}u, {last_slot}u) * {BUCKET_WORDS}u;
        InterlockedAdd(budget[kw], 1u, was);
        InterlockedAdd(budget[pw], 1u, was);
        if (empty_n == run_n) {{
            InterlockedAdd(budget[kw + 1u], 1u, was);
            InterlockedAdd(budget[pw + 1u], 1u, was);
        }}
        if (run_n != 0u) {{
            InterlockedAdd(budget[{DRAW_RECORD_WORD}u], run_n, was);
            InterlockedAdd(budget[{DRAW_RECORD_WORD}u + 1u], empty_n, was);
        }}
    }}
    if (gi == 0u && kind == 2u) {{
        uint w = {WORD0}u + min(has_count >> {BUCKET_SHIFT}u, {last}u) * {BUCKET_WORDS}u;
        InterlockedAdd(budget[w], 1u, was);
        if (empty_n == run_n) {{
            InterlockedAdd(budget[w + 1u], 1u, was);
        }}
        if (run_n != 0u) {{
            InterlockedAdd(budget[{RECORD_WORD}u], run_n, was);
            InterlockedAdd(budget[{RECORD_WORD}u + 1u], empty_n, was);
        }}
    }}
}}
"#,
        last = BUCKETS - 1,
        last_slot = PHASE_SLOTS - 1,
    )
}

// ---------------------------------------------------------------------------------------------
// The counts

/// Since the last window, from the card (the words): by bucket [checked, with no group], then
/// records run and records with no group.
static WORDS_IN: [AtomicU64; WORDS] = [const { AtomicU64::new(0) }; WORDS];

/// Since the last window, on the CPU: by bucket, the counts recorded, and the indirect dispatches
/// whose count could not be recorded (no pipeline, no budget, a layout the count does not take).
static RECORDED: [Counter; BUCKETS] = [const { Counter::new() }; BUCKETS];
static NOT_RECORDED: Counter = Counter::new();

/// The title pipelines whose indirect dispatches were counted, by bucket (at most [`MOST_PIPELINES`]).
static PIPELINES: Mutex<[Option<HashSet<usize>>; BUCKETS]> = Mutex::new([None, None, None]);
const MOST_PIPELINES: usize = 4096;

/// The words of a list's last run, `words` (the budget's from 0), added to the window's counts and
/// zeroed, while `on`; nothing read or written off. Pure but for the counts.
pub fn take_words_for(on: bool, words: &mut [u32]) {
    if !on || words.len() < WORD0 + WORDS {
        return;
    }
    for (k, c) in WORDS_IN.iter().enumerate() {
        c.fetch_add(u64::from(std::mem::take(&mut words[WORD0 + k])), Relaxed);
    }
}

/// `crate::indirect::empty_count`: a count of `bucket` was recorded (`recorded`) or not, for title
/// pipeline `pipeline`. Then the window's report, if it is due. Nothing while off.
pub(crate) fn noted(b: Bucket, pipeline: usize, recorded: bool) {
    let on = super::super::w0::on();
    if !on {
        return;
    }
    if recorded {
        RECORDED[b as usize].add_if(on, 1);
        let mut p = PIPELINES.lock().unwrap_or_else(|e| e.into_inner());
        let set = p[b as usize].get_or_insert_with(HashSet::new);
        if set.len() < MOST_PIPELINES {
            set.insert(pipeline);
        }
    } else {
        NOT_RECORDED.add_if(on, 1);
    }
    tick();
}

// ---------------------------------------------------------------------------------------------
// gaps-3: the draws

/// The phases with a slot, in the order first named (at most [`PHASE_SLOTS`]` - 1`).
static PHASES: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// The slot of render phase `phase` in `named` (the phases with a slot so far), giving it the next
/// slot if there is one left. Pure but for `named`.
pub fn slot_in(named: &mut Vec<u8>, phase: Option<u8>) -> usize {
    let Some(ph) = phase else { return PHASE_SLOTS - 1 };
    if let Some(at) = named.iter().position(|&n| n == ph) {
        return at;
    }
    if named.len() < PHASE_SLOTS - 1 {
        named.push(ph);
        return named.len() - 1;
    }
    PHASE_SLOTS - 1
}

/// The slot of render phase `phase` ([`slot_in`] on this process's phases).
pub fn phase_slot(phase: Option<u8>) -> usize {
    slot_in(&mut PHASES.lock().unwrap_or_else(|e| e.into_inner()), phase)
}

/// The count's `has_count` for a draw: bit 0 a count buffer, the phase slot from [`BUCKET_SHIFT`].
/// Pure.
pub const fn draw_how(counted: bool, slot: usize) -> u32 {
    (counted as u32) | ((slot as u32) << BUCKET_SHIFT)
}

/// Since the last window, on the CPU: by draw kind, the counts recorded; the draws whose count
/// could not be recorded.
static DRAW_RECORDED: [Counter; DRAW_KINDS] = [const { Counter::new() }; DRAW_KINDS];
static DRAW_NOT_RECORDED: Counter = Counter::new();

/// `crate::indirect::empty_count` for a draw of `kind`: recorded or not. Then the window's
/// report, if it is due. Nothing while off.
pub(crate) fn noted_draw(kind: DrawKind, recorded: bool) {
    let on = super::super::w0::on();
    if !on {
        return;
    }
    if recorded {
        DRAW_RECORDED[kind as usize].add_if(on, 1);
    } else {
        DRAW_NOT_RECORDED.add_if(on, 1);
    }
    tick();
}

/// A window's draw counts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrawSnap {
    /// By kind: counts recorded, executions checked on the card, those that draw nothing.
    pub recorded: [u64; DRAW_KINDS],
    pub checked: [u64; DRAW_KINDS],
    pub empty: [u64; DRAW_KINDS],
    pub records: u64,
    pub empty_records: u64,
    /// By phase slot: executions checked, those that draw nothing.
    pub phase_checked: [u64; PHASE_SLOTS],
    pub phase_empty: [u64; PHASE_SLOTS],
    /// The phases with a slot, in slot order.
    pub phases: Vec<u8>,
    pub not_recorded: u64,
}

/// The draws' snap from the window's words `w` (from [`WORD0`]), with the CPU's counts. Pure.
pub fn draw_snap(w: &[u64; WORDS], recorded: [u64; DRAW_KINDS], not_recorded: u64, phases: Vec<u8>) -> DrawSnap {
    let k0 = DRAW_KIND_WORD - WORD0;
    let r0 = DRAW_RECORD_WORD - WORD0;
    let p0 = DRAW_PHASE_WORD - WORD0;
    DrawSnap {
        recorded,
        checked: std::array::from_fn(|k| w[k0 + k * BUCKET_WORDS]),
        empty: std::array::from_fn(|k| w[k0 + k * BUCKET_WORDS + 1]),
        records: w[r0],
        empty_records: w[r0 + 1],
        phase_checked: std::array::from_fn(|s| w[p0 + s * BUCKET_WORDS]),
        phase_empty: std::array::from_fn(|s| w[p0 + s * BUCKET_WORDS + 1]),
        phases,
        not_recorded,
    }
}

/// The window's draws line, `None` if no draw was recorded. Phases by draws that draw nothing,
/// most first (the ranking p08-s7 reads).
pub fn draw_line(s: &DrawSnap, frames: u64) -> Option<String> {
    let recorded: u64 = s.recorded.iter().sum();
    if recorded == 0 && s.not_recorded == 0 {
        return None;
    }
    let f = frames.max(1) as f64;
    let checked: u64 = s.checked.iter().sum();
    let empty: u64 = s.empty.iter().sum();
    let kinds: Vec<String> = (0..DRAW_KINDS)
        .map(|k| format!("{} {:.1}, empty {:.1}", DRAW_KIND_NAMES[k], s.checked[k] as f64 / f, s.empty[k] as f64 / f))
        .collect();
    let mut slots: Vec<usize> = (0..PHASE_SLOTS).filter(|&k| s.phase_checked[k] > 0).collect();
    slots.sort_by_key(|&k| (std::cmp::Reverse(s.phase_empty[k]), k));
    let phases: Vec<String> = slots
        .iter()
        .map(|&k| {
            let name = match s.phases.get(k) {
                Some(p) if k < PHASE_SLOTS - 1 => format!("phase {p}"),
                _ => "other phases or none named".to_owned(),
            };
            format!("{name} {:.1}, empty {:.1}", s.phase_checked[k] as f64 / f, s.phase_empty[k] as f64 / f)
        })
        .collect();
    Some(format!(
        "w0 empty indirect draws (gaps-3, CMAC_AMD_W0_COUNTERS) over {frames} frames, a frame: indirect draws: {:.1}, \
         drawing nothing {:.1} ({:.0}%); records run {:.1}, drawing nothing {:.1}; by kind: {}; by phase, most empty \
         first: {}; counts recorded {:.1}, not recorded {:.1}",
        checked as f64 / f,
        empty as f64 / f,
        100.0 * empty as f64 / checked.max(1) as f64,
        s.records as f64 / f,
        s.empty_records as f64 / f,
        kinds.join("; "),
        if phases.is_empty() { "none".to_owned() } else { phases.join("; ") },
        recorded as f64 / f,
        s.not_recorded as f64 / f,
    ))
}

/// A window's counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Snap {
    /// By bucket: counts recorded, checked on the card, with no group, distinct title pipelines.
    pub recorded: [u64; BUCKETS],
    pub checked: [u64; BUCKETS],
    pub empty: [u64; BUCKETS],
    pub pipelines: [u64; BUCKETS],
    pub records: u64,
    pub empty_records: u64,
    pub not_recorded: u64,
}

fn take() -> Snap {
    take_both().0
}

/// The window's dispatch and draw counts, taken (zeroed).
fn take_both() -> (Snap, DrawSnap) {
    let w: [u64; WORDS] = WORDS_IN.each_ref().map(|a| a.swap(0, Relaxed));
    let draws = draw_snap(
        &w,
        DRAW_RECORDED.each_ref().map(Counter::take),
        DRAW_NOT_RECORDED.take(),
        PHASES.lock().unwrap_or_else(|e| e.into_inner()).clone(),
    );
    let pipelines = {
        let mut p = PIPELINES.lock().unwrap_or_else(|e| e.into_inner());
        p.each_mut().map(|s| s.take().map_or(0, |s| s.len() as u64))
    };
    let snap = Snap {
        recorded: RECORDED.each_ref().map(Counter::take),
        checked: std::array::from_fn(|b| w[b * BUCKET_WORDS]),
        empty: std::array::from_fn(|b| w[b * BUCKET_WORDS + 1]),
        pipelines,
        records: w[BUCKETS * BUCKET_WORDS],
        empty_records: w[BUCKETS * BUCKET_WORDS + 1],
        not_recorded: NOT_RECORDED.take(),
    };
    (snap, draws)
}

/// The window's line, `None` if nothing was recorded.
pub fn line(s: &Snap, frames: u64) -> Option<String> {
    let recorded: u64 = s.recorded.iter().sum();
    if recorded == 0 && s.not_recorded == 0 {
        return None;
    }
    let f = frames.max(1) as f64;
    let checked: u64 = s.checked.iter().sum();
    let empty: u64 = s.empty.iter().sum();
    let by: Vec<String> = (0..BUCKETS)
        .map(|b| {
            format!(
                "{} {:.1}, with 0 groups {:.1} ({} pipelines)",
                BUCKET_NAMES[b],
                s.checked[b] as f64 / f,
                s.empty[b] as f64 / f,
                s.pipelines[b]
            )
        })
        .collect();
    Some(format!(
        "w0 empty indirect (p12-g2, CMAC_AMD_W0_COUNTERS) over {frames} frames, a frame: indirect dispatches: {:.1}, with 0 \
         groups {:.1} ({:.0}%); records run {:.1}, with 0 groups {:.1}; by phase: {}; counts recorded {:.1}, read back {:.1}, \
         not recorded {:.1}",
        checked as f64 / f,
        empty as f64 / f,
        100.0 * empty as f64 / checked.max(1) as f64,
        s.records as f64 / f,
        s.empty_records as f64 / f,
        by.join("; "),
        recorded as f64 / f,
        checked as f64 / f,
        s.not_recorded as f64 / f,
    ))
}

/// The window's events: one a bucket that recorded a count ([`CODE_EMPTY_INDIRECT`]). The records
/// go on the bucket of phase 11's event (the family's main phase) when it has one, else on the first.
pub fn events(s: &Snap, frames: u64) -> Vec<(u16, [u64; 4])> {
    use crate::cutdiag::x10;
    let with: Vec<usize> = (0..BUCKETS).filter(|&b| s.recorded[b] > 0 || s.checked[b] > 0).collect();
    let records_on = with.iter().copied().find(|&b| b == Bucket::Phase11 as usize).or(with.first().copied());
    with.iter()
        .map(|&b| {
            let aux = b as u16 | (frames.min(0xFFF) as u16) << 3;
            let (r, e) = if Some(b) == records_on { (s.records, s.empty_records) } else { (0, 0) };
            (aux, [x10(s.checked[b], frames), x10(s.empty[b], frames), x10(r, frames), x10(e, frames)])
        })
        .collect()
}

/// The window's first frame + 1 (0: no window yet).
static WINDOW_AT: AtomicU64 = AtomicU64::new(0);

fn tick() {
    let now = crate::frame::current();
    let at = WINDOW_AT.load(Relaxed);
    if at == 0 {
        let _ = WINDOW_AT.compare_exchange(0, now + 1, Relaxed, Relaxed);
        return;
    }
    let frames = now.saturating_sub(at - 1);
    if frames >= super::WINDOW_FRAMES && WINDOW_AT.compare_exchange(at, now + 1, Relaxed, Relaxed).is_ok() {
        report(frames);
    }
}

fn report(frames: u64) {
    let (s, d) = take_both();
    // gaps-3: the draws' line and meta (no event code of their own).
    if let Some(l) = draw_line(&d, frames) {
        if mudskipper_blackbox::running() {
            super::super::meta("amd.w0.empty_indirect_draws", &l);
        }
        crate::overlay::record::logged("W0", l);
    }
    let Some(line) = line(&s, frames) else { return };
    crate::overlay::record::logged("W0", line);
    if mudskipper_blackbox::running() {
        for (aux, p) in events(&s, frames) {
            super::super::event(CODE_EMPTY_INDIRECT, aux, p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_and_constants() {
        assert_eq!(bucket(Some(1)), Bucket::Phase1);
        assert_eq!(bucket(Some(11)), Bucket::Phase11);
        assert_eq!(bucket(Some(12)), Bucket::Other);
        assert_eq!(bucket(None), Bucket::Other);
        assert_eq!(how(false, Bucket::Phase1), 0);
        assert_eq!(how(true, Bucket::Phase1), 1);
        assert_eq!(how(true, Bucket::Other), 1 | 2 << 8);
        assert_eq!(RECORD_WORD, 24);
        assert_eq!(DRAW_KIND_WORD, 26);
        assert_eq!(DRAW_RECORD_WORD, 32);
        assert_eq!(DRAW_PHASE_WORD, 34);
        assert_eq!(END_BYTES, 240);
        assert!(super::super::super::plan_code(CODE_EMPTY_INDIRECT));
    }

    #[test]
    fn the_source_names_its_words() {
        let s = source();
        assert!(s.contains("uint w = 18u + min(has_count >> 8u, 2u) * 2u;"), "{s}");
        assert!(s.contains("InterlockedAdd(budget[24u], run_n, was);"));
        assert!(s.contains("InterlockedAdd(budget[24u + 1u], empty_n, was);"));
        assert!(s.contains("uint n = min(records, 65536u);"));
        assert!(!s.contains("dst_args"), "it writes no record");
        // gaps-3: the draws' words by kind and by phase slot, and a draw record's empty test.
        assert!(s.contains("uint kw = 26u + k * 2u;"), "{s}");
        assert!(s.contains("uint pw = 34u + min(has_count >> 8u, 12u) * 2u;"), "{s}");
        assert!(s.contains("InterlockedAdd(budget[32u], run_n, was);"), "{s}");
        assert!(s.contains("bool two = kind == 0u || kind == 1u;"), "{s}");
        assert!(s.contains("if (gi == 0u && kind == 2u) {"), "the dispatch words only for a dispatch");
    }

    #[test]
    fn draw_kinds_and_phase_slots() {
        assert_eq!(DrawKind::of(0), Some(DrawKind::Draw));
        assert_eq!(DrawKind::of(1), Some(DrawKind::Indexed));
        assert_eq!(DrawKind::of(10), Some(DrawKind::Mesh));
        assert_eq!(DrawKind::of(2), None, "a dispatch is p12-g2's");
        assert_eq!(DrawKind::of(7), None);
        let mut named = Vec::new();
        assert_eq!(slot_in(&mut named, None), PHASE_SLOTS - 1);
        assert_eq!(slot_in(&mut named, Some(26)), 0);
        assert_eq!(slot_in(&mut named, Some(7)), 1);
        assert_eq!(slot_in(&mut named, Some(26)), 0, "the same phase keeps its slot");
        for ph in 100..120u8 {
            slot_in(&mut named, Some(ph));
        }
        assert_eq!(named.len(), PHASE_SLOTS - 1, "the slots fill once");
        assert_eq!(slot_in(&mut named, Some(200)), PHASE_SLOTS - 1, "the rest share the last");
        assert_eq!(draw_how(true, 3), 1 | 3 << 8);
        assert_eq!(draw_how(false, PHASE_SLOTS - 1), 12 << 8);
    }

    #[test]
    fn draws_snapped_and_said_most_empty_phase_first() {
        let mut w = [0u64; WORDS];
        // kinds: draw 10 checked 4 empty, indexed 6/0, mesh 2/2; records 30, 9 empty.
        w[8..16].copy_from_slice(&[10, 4, 6, 0, 2, 2, 30, 9]);
        // phase slots: 0 (phase 26) 8 checked 1 empty; 1 (phase 7) 6 / 5; last 4 / 0.
        w[16..20].copy_from_slice(&[8, 1, 6, 5]);
        w[16 + 2 * (PHASE_SLOTS - 1)] = 4;
        let d = draw_snap(&w, [10, 6, 2], 1, vec![26, 7]);
        assert_eq!((d.checked, d.empty), ([10, 6, 2], [4, 0, 2]));
        assert_eq!((d.records, d.empty_records), (30, 9));
        assert_eq!(d.phase_checked[0..2], [8, 6]);
        assert_eq!(d.phase_empty[0..2], [1, 5]);
        let l = draw_line(&d, 2).unwrap();
        assert!(l.contains("indirect draws: 9.0, drawing nothing 3.0 (33%)"), "{l}");
        assert!(l.contains("by phase, most empty first: phase 7 3.0, empty 2.5; phase 26 4.0, empty 0.5; other phases"), "{l}");
        assert!(l.contains("mesh 1.0, empty 1.0"), "{l}");
        assert!(draw_line(&DrawSnap::default(), 300).is_none());
    }

    #[test]
    fn words_taken_and_said() {
        // The one test that touches the counts (process-wide).
        let _ = take();
        let mut words = [7u32; 64];
        take_words_for(false, &mut words);
        assert_eq!(words, [7; 64], "off: nothing read or written");
        assert_eq!(take(), Snap::default());
        // Phase 1: 4 checked, 1 with no group; phase 11: 300 checked, 280 with none; other: 2, 0;
        // records 310, 285 with no group.
        words[18..26].copy_from_slice(&[4, 1, 300, 280, 2, 0, 310, 285]);
        take_words_for(true, &mut words);
        assert!(words[18..60].iter().all(|&w| w == 0), "zeroed (the draws' words too)");
        assert_eq!(&words[10..18], &[7; 8], "p12-s1's words untouched");
        assert_eq!(words[60], 7);
        let mut s = take();
        s.recorded = [4, 300, 2];
        s.pipelines = [2, 150, 1];
        assert_eq!(s.checked, [4, 300, 2]);
        assert_eq!(s.empty, [1, 280, 0]);
        assert_eq!((s.records, s.empty_records), (310, 285));
        let l = line(&s, 2).unwrap();
        assert!(l.contains("indirect dispatches: 153.0, with 0 groups 140.5 (92%)"), "{l}");
        assert!(l.contains("phase 11 150.0, with 0 groups 140.0 (150 pipelines)"), "{l}");
        assert!(l.contains("records run 155.0, with 0 groups 142.5"), "{l}");
        let ev = events(&s, 2);
        assert_eq!(ev.len(), 3);
        assert_eq!(ev[0], (2 << 3, [20, 5, 0, 0]));
        assert_eq!(ev[1], (1 | 2 << 3, [1500, 1400, 1550, 1425]));
        assert_eq!(ev[2], (2 | 2 << 3, [10, 0, 0, 0]));
        assert!(line(&Snap::default(), 300).is_none());
    }

    #[test]
    fn off_another_card_nothing_counts() {
        // The NVIDIA (any other card) path and the unset switch: nothing noted, no word read.
        for amd in [false, true] {
            super::super::super::test_card(amd, || {
                assert!(!super::super::super::w0::on(), "CMAC_AMD_W0_COUNTERS is never set in tests");
                noted(Bucket::Phase11, 1, true);
                noted(Bucket::Other, 2, false);
                assert_eq!(RECORDED.each_ref().map(Counter::get), [0; BUCKETS]);
                assert_eq!(NOT_RECORDED.get(), 0);
                assert!(PIPELINES.lock().unwrap().iter().all(Option::is_none));
            });
        }
    }
}
