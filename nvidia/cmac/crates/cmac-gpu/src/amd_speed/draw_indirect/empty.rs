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
/// All the words.
pub const WORDS: usize = BUCKETS * BUCKET_WORDS + 2;
/// The end of the words, in bytes.
pub const END_BYTES: u64 = ((WORD0 + WORDS) * 4) as u64;
const _: () = assert!(END_BYTES <= 256, "inside the list's 256-byte budget");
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
    for (uint r = gi; r < n; r += 64u) {{
        uint at = (args_offset / 4u) + r * stride_words;
        mine += 1u;
        if (src_args[at] == 0u || src_args[at + 1u] == 0u || src_args[at + 2u] == 0u) {{
            none += 1u;
        }}
    }}
    uint was;
    if (mine != 0u) {{
        InterlockedAdd(run_n, mine, was);
        InterlockedAdd(empty_n, none, was);
    }}
    GroupMemoryBarrierWithGroupSync();
    if (gi == 0u) {{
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
    let w: [u64; WORDS] = WORDS_IN.each_ref().map(|a| a.swap(0, Relaxed));
    let pipelines = {
        let mut p = PIPELINES.lock().unwrap_or_else(|e| e.into_inner());
        p.each_mut().map(|s| s.take().map_or(0, |s| s.len() as u64))
    };
    Snap {
        recorded: RECORDED.each_ref().map(Counter::take),
        checked: std::array::from_fn(|b| w[b * BUCKET_WORDS]),
        empty: std::array::from_fn(|b| w[b * BUCKET_WORDS + 1]),
        pipelines,
        records: w[BUCKETS * BUCKET_WORDS],
        empty_records: w[BUCKETS * BUCKET_WORDS + 1],
        not_recorded: NOT_RECORDED.take(),
    }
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
    let s = take();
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
        assert_eq!(END_BYTES, 104);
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
        assert!(words[18..26].iter().all(|&w| w == 0), "zeroed");
        assert_eq!(&words[10..18], &[7; 8], "p12-s1's words untouched");
        assert_eq!(words[26], 7);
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
