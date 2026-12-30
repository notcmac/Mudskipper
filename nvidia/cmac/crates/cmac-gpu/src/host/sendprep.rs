//! Split a large immediate title submission at dependency-closed list
//! boundaries so the GPU can run one group while the CPU prepares the next.
//! Each group uses the normal late flight path. The title queue and host
//! submission locks keep the groups ordered across concurrent calls.
//!
//! A cut must keep unknown title writes and setup syncs in the first group.
//! Later preparations must neither change what an earlier preparation
//! reads nor consume writes produced by an earlier group's flight. Duplicate
//! title lists use the original batch so they share their detached recording.
//!
//! `CMAC_SEND_AS_PREPARED` defaults to live. Set it to `0` or `off` to disable
//! splitting, or `report` to time proposed cuts in a single submission.
//! `CMAC_SEND_AS_PREPARED_PARTS` allows two or three groups. The default three
//! target a quarter, a quarter and a half of the batch's preparation weight.
//!
//! With `CMAC_FOLD_SENDS` (`crate::foldsends`): each group is a submission
//! of its own, so the layer's sends held while a group is prepared go as
//! that group's first lists, as for any submission (2026-12-10).

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use crate::object::This;

pub(crate) mod dry;
mod front;

const OFF: u8 = 0;
const REPORT: u8 = 1;
const LIVE: u8 = 2;

/// A call below this weight (steps and 64 KiB units of bytes) is not split.
/// Defaults to 512 on <=12T CPUs to avoid over-splitting into 6-8 submits/frame
/// while CPU-bound, and 256 on larger CPUs (`CMAC_SEND_AS_PREPARED_MIN_WEIGHT`).
fn min_weight() -> u64 {
    static MIN: OnceLock<u64> = OnceLock::new();
    *MIN.get_or_init(|| {
        std::env::var("CMAC_SEND_AS_PREPARED_MIN_WEIGHT")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or_else(|| {
                let logical = std::thread::available_parallelism().map_or(8, |n| n.get());
                if logical <= 12 { 512 } else { 256 }
            })
    })
}

/// Boundaries looked at and found not closed, at most, in one call.
const MAX_TRIES: usize = 4;

/// The switch's value, read once.
fn mode() -> u8 {
    static MODE: OnceLock<u8> = OnceLock::new();
    *MODE.get_or_init(|| {
        let m = match std::env::var("CMAC_SEND_AS_PREPARED").unwrap_or_default().trim().to_ascii_lowercase().as_str() {
            "0" | "off" => OFF,
            "report" => REPORT,
            _ => LIVE,
        };
        if m != OFF {
            FIRST_FRAME.store(crate::frame::current(), Relaxed);
            tracing::info!(
                mode = name(m),
                parts = parts(),
                min_weight = min_weight(),
                "send as prepared: {}",
                if m == REPORT {
                    "groups planned and timed, behaviour unchanged"
                } else {
                    "each group of a submission goes to the queue once prepared"
                }
            );
        }
        m
    })
}

/// The switch's mode for the black box's submission shape (`crate::blackbox::shape`, 2026-12-22):
/// 0 off, 1 report (timed, behaviour unchanged), 2 live.
pub(crate) fn mode_code() -> u8 {
    match mode() {
        OFF => 0,
        REPORT => 1,
        _ => 2,
    }
}

fn name(m: u8) -> &'static str {
    match m {
        REPORT => "report",
        LIVE => "1",
        _ => "off",
    }
}

/// `CMAC_SEND_AS_PREPARED_PARTS`: the most groups a call is split into.
/// Defaults to 2 on <=12T CPUs (cuts extra ExecuteCommandLists overhead while
/// still overlapping GPU work) and 3 on >12T CPUs.
fn parts() -> usize {
    static PARTS: OnceLock<usize> = OnceLock::new();
    *PARTS.get_or_init(|| {
        let default = if std::thread::available_parallelism().map_or(8, |n| n.get()) <= 12 {
            2usize
        } else {
            3usize
        };
        std::env::var("CMAC_SEND_AS_PREPARED_PARTS")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(default)
            .clamp(2, 3)
    })
}

// The counters, since the start.
const CALLS: usize = 0;
// Rev 7, 2026-12-15: separate the two small-call reasons without adding
// an atomic to the hot path. Only underweight calls can benefit from tuning.
const UNDER_WEIGHT: usize = 1;
const SPLIT: usize = 2;
const GROUPS: usize = 3;
const EARLY: usize = 4;
const ADVANCE_US: usize = 5;
const SUBMITS: usize = 6;
const OUTSIDE_US: usize = 7;
const PLAN_US: usize = 8;
// Cut-offs: a boundary where a cut was due and could not be made, by the
// first reason found (in this order).
const CUT_TWICE: usize = 9;
const CUT_RUN: usize = 10;
const CUT_TITLE_WRITE: usize = 11;
const CUT_READ_REFRESH: usize = 12;
const CUT_READ_FILL: usize = 13;
const CUT_READ_HOST: usize = 14;
const CUT_READ_COPY: usize = 15;
const MISSED: usize = 16;
const LATER_BLOCKED: usize = 17;
const UNMATCHED: usize = 18;
const ORDER_BAD: usize = 19;
const DEP_UNSENT: usize = 20;
// 2026-12-15: count whole submissions retained for texture readback.
const CUT_READBACK: usize = 21;
const TOO_FEW_LISTS: usize = 22;
const N: usize = 23;

// 2026-12-15: the timed drives sent 1.17 vs 6.59 groups early per frame.
// Compare the measured lead against planning and extra submission cost before
// admitting smaller calls. This is a lead estimate, not time saved per frame.
static EARLY_STEP: AtomicU64 = AtomicU64::new(0);

fn next_step(step: u64, d: &[u64; N], frames: f64, overlap_base: Option<u64>) -> u64 {
    if frames < 30.0 || d[EARLY] == 0 || d[SUBMITS] == 0
        || [UNMATCHED, ORDER_BAD, DEP_UNSENT, LATER_BLOCKED].iter().any(|&i| d[i] != 0)
    {
        return 0;
    }
    let lead = d[ADVANCE_US] as f64;
    let extra = d[PLAN_US] as f64 + d[OUTSIDE_US] as f64 * d[EARLY] as f64 / d[SUBMITS] as f64;
    // Rev 8, 2026-12-15: the two drives repeatedly switched 128 -> 256
    // just above five early groups. Hold an already productive 128 only
    // while the measured lead clears a 20% margin and estimated CPU cost
    // stays below 1 ms/frame. Keep the 512 profile and safety vetoes intact.
    let hold = overlap_base == Some(256) && step == 1
        && lead > 1.20 * extra && extra < frames * 1_000.0;
    let limit = if hold { 6.0 } else { 5.0 };
    if lead < extra || d[PLAN_US] as f64 > frames * 220.0 || d[EARLY] as f64 > frames * limit {
        step.saturating_sub(1)
    } else if lead > 1.20 * extra && lead > frames * 80.0 && (d[EARLY] as f64) < frames * 3.0 {
        (step + 1).min(2)
    } else {
        step
    }
}

/// 2026-12-16. At weight 256 only 0.84 groups/frame reached the
/// queue early in the Rev 8 drive. A zero early count was keeping that
/// threshold indefinitely. Probe 128 on the next complete healthy window
/// instead. Never force a split, add groups or change the dependency vetoes.
fn middle_step(d: &[u64; N], frames: f64) -> u64 {
    if frames < 30.0 || [UNMATCHED, ORDER_BAD, DEP_UNSENT, LATER_BLOCKED].iter().any(|&i| d[i] != 0) {
        return 0;
    }
    let overhead = d[PLAN_US] as f64
        + d[OUTSIDE_US] as f64 * d[EARLY] as f64 / d[SUBMITS].max(1) as f64;
    u64::from(overhead <= frames * 1_500.0 && d[EARLY] as f64 <= frames * 7.0)
}

#[test]
fn retry_an_empty_window_but_respect_safety_and_submission_cost() {
    let mut d = [0; N];
    assert_eq!(middle_step(&d, 22.0), 0);
    assert_eq!(middle_step(&d, 200.0), 1);
    for counter in [ORDER_BAD, UNMATCHED, DEP_UNSENT, LATER_BLOCKED] {
        d[counter] = 1;
        assert_eq!(middle_step(&d, 200.0), 0);
        d[counter] = 0;
    }
    d[SUBMITS] = 1000;
    d[EARLY] = 500;
    d[OUTSIDE_US] = 600001;
    assert_eq!(middle_step(&d, 200.0), 0);
    d[OUTSIDE_US] = 600000;
    assert_eq!(middle_step(&d, 200.0), 1);
    d[OUTSIDE_US] = 0;
    d[EARLY] = 1401;
    assert_eq!(middle_step(&d, 200.0), 0);
}

/// 2026-12-15: do not override a manual threshold or another trial.
fn trial_weight(base: u64) -> u64 {
    static FIXED: OnceLock<bool> = OnceLock::new();
    if !crate::rev7::early() || *FIXED.get_or_init(|| {
        crate::rev4::adaptive() || crate::rev5::split()
            || std::env::var_os("CMAC_SEND_AS_PREPARED_MIN_WEIGHT").is_some()
            || std::env::var_os("CMAC_SEND_AS_PREPARED_PARTS").is_some()
    }) {
        return base;
    }
    // Keep the 512 baseline on lower-thread-count CPUs within one step.
    base >> EARLY_STEP.load(Relaxed).min(if base >= 512 { 1 } else { 2 })
}

#[test]
fn earlier_work_requires_measured_lead_and_no_blocked_flights() {
    let mut d = [0; N];
    d[SUBMITS] = 400;
    d[EARLY] = 200;
    d[OUTSIDE_US] = 40_000;
    d[PLAN_US] = 8_000;
    d[ADVANCE_US] = 60_000;
    assert_eq!(next_step(0, &d, 200.0, None), 1);
    assert_eq!(next_step(2, &d, 200.0, None), 2);
    for i in [ORDER_BAD, LATER_BLOCKED, DEP_UNSENT, UNMATCHED] {
        d[i] = 1;
        assert_eq!(next_step(2, &d, 200.0, None), 0);
        d[i] = 0;
    }
    d[ADVANCE_US] = 20_000;
    assert_eq!(next_step(2, &d, 200.0, None), 1);
    assert_eq!(next_step(1, &d, 10.0, None), 0);
}

// Rev 8, 2026-12-15: reconstruct representative five-second windows
// from both timed drives, rounding the reported per-frame microseconds.
#[test]
fn overlap_holds_productive_midpoint_but_backs_off_for_cost_or_risk() {
    let mut step = 1;
    for (frames, submits, early, lead, outside, plan) in [
        (235, 2114, 1372, 1100, 103, 77),
        (220, 1911, 1195, 970, 85, 78),
        (250, 2164, 1390, 1390, 131, 90),
        (226, 1951, 1270, 880, 80, 68),
    ] {
        let mut d = [0; N];
        d[SUBMITS] = submits;
        d[EARLY] = early;
        d[ADVANCE_US] = lead * frames;
        d[OUTSIDE_US] = outside * submits;
        d[PLAN_US] = plan * frames;
        let decide = |step, d: &[u64; N], base| next_step(step, d, frames as f64, base);
        step = decide(step, &d, Some(256));
        assert_eq!(step, 1);
        assert_eq!(decide(1, &d, None), 0);
        assert_eq!(decide(1, &d, Some(512)), 0);
        assert_eq!(decide(2, &d, Some(256)), 1);
        for (i, value) in [
            (EARLY, frames * 6 + 1),
            (ADVANCE_US, frames * 500),
            (PLAN_US, frames * 221),
            (LATER_BLOCKED, 1),
            (ORDER_BAD, 1),
            (DEP_UNSENT, 1),
            (UNMATCHED, 1),
        ] {
            let mut changed = d;
            changed[i] = value;
            assert_eq!(decide(1, &changed, Some(256)), 0);
        }
        // Even a very large apparent lead must not hide expensive calls.
        d[ADVANCE_US] = frames * 3_000;
        d[OUTSIDE_US] = submits * 200;
        assert_eq!(decide(1, &d, Some(256)), 0);
    }
}

static TOTAL: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
static FIRST_FRAME: AtomicU64 = AtomicU64::new(0);

fn add(i: usize, n: u64) {
    TOTAL[i].fetch_add(n, Relaxed);
}

/// [`add`] for a call, `light` ([`front`]) or not. A light one is counted apart: [`TOTAL`] steers the
/// threshold of the heavy ones ([`next_step`], [`middle_step`]).
fn add_of(light: bool, i: usize, n: u64) {
    let counts = if light { &front::LIGHT } else { &TOTAL };
    counts[i].fetch_add(n, Relaxed);
}

/// Says a must-be-zero event, the first few times.
fn said(counter: &str, what: std::fmt::Arguments) {
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Relaxed) < 40 {
        tracing::warn!("send as prepared (CMAC_SEND_AS_PREPARED={}): {counter}: {what}", name(mode()));
    }
}

fn reason_name(r: usize) -> &'static str {
    match r {
        CUT_TWICE => "a list named twice",
        CUT_RUN => "a later list may write unknown title memory or order the submission across queues",
        CUT_TITLE_WRITE => "a later preparation writes what an earlier list reads",
        CUT_READ_REFRESH => "a later refresh of another copy over what an earlier list's shaders write",
        CUT_READ_FILL => "a later fill reads what an earlier list writes",
        CUT_READ_HOST => "a later read on the CPU of what an earlier list writes",
        CUT_READ_COPY => "a later title buffer copy touches what an earlier list writes",
        _ => "?",
    }
}

// Read kinds of a list's steps.
const K_REFRESH: u8 = 0;
const K_FILL: u8 = 1;
const K_HOST: u8 = 2;
const K_COPY: u8 = 3;

/// What a title list's host lists do at submission, as the checks need it.
#[derive(Default)]
struct Summary {
    weight: u64,
    /// A step that may write title memory anywhere.
    run: bool,
    /// What its steps read: (copy for a refresh, else 0; from; to; kind).
    reads: Vec<(usize, usize, usize, u8)>,
    /// What it writes for later preparation to see: shaders' declared
    /// writes, read-backs, card copies (owner, from, to; owner 0 matches
    /// every copy).
    writes: Vec<(usize, usize, usize)>,
    /// Title memory its buffer copies write (from, to).
    title_writes: Vec<(usize, usize)>,
}

/// The summary of `hosts` (one title list's host lists). With `line` (the
/// flights' writes in the air, joined, and by copy), what planning may take
/// to the card is counted among the writes: copies that meet the flights'
/// writes, and the bytes other copies' flights write under a refresh (a
/// refresh followed by card copies closes them as that copy's writes). Into
/// `s`, an empty one.
fn summarize<'a>(
    s: &mut Summary,
    hosts: impl Iterator<Item = &'a super::HostList>,
    line: Option<(&[(usize, usize)], &[(usize, usize, usize)])>,
    textures: &mut Option<Vec<usize>>,
) {
    use super::Step;
    for h in hosts {
        let d = h.deferred();
        // 2026-12-15: collect just the keys under the existing lock. No
        // texture references or registry guard escape the planning step.
        if let Some(keys) = textures {
            keys.extend(d.wrote.keys().copied());
        }
        s.weight += 1;
        for step in &d.copies {
            s.weight += 1;
            match step {
                &Step::Copy(dst, src, len, _) => {
                    s.weight += (len >> 16) as u64;
                    s.reads.push((0, src, src + len, K_COPY));
                    s.reads.push((0, dst, dst + len, K_COPY));
                    s.title_writes.push((dst, dst + len));
                    // A copy may move to the card when it meets a flight.
                    s.writes.push((0, dst, dst + len));
                }
                &Step::Fill(_, src, len, _) => {
                    s.weight += (len >> 16) as u64;
                    s.reads.push((0, src, src + len, K_FILL));
                }
                &Step::HostRead(src, len, _) => s.reads.push((0, src, src + len, K_HOST)),
                Step::Refresh(copy, address, len, _) | Step::Exact(copy, address, len, _) => {
                    let (from, to) = (*address, *address + *len);
                    let mine = std::sync::Arc::as_ptr(copy) as usize;
                    s.reads.push((mine, from, to, K_REFRESH));
                    if matches!(step, Step::Refresh(..))
                        && let Some((w, by)) = line
                        && super::touches_other(w, by, mine, from, to)
                    {
                        // This may update a GPU-visible copy during
                        // preparation, ahead of every list in the group.
                        s.title_writes.push((from, to));
                        for &(o, a, b) in by.iter().filter(|&&(o, a, b)| o != mine && a < to && from < b) {
                            s.writes.push((o, a.max(from), b.min(to)));
                        }
                    }
                }
                Step::GpuWrite(copy, address, len) => {
                    s.writes.push((std::sync::Arc::as_ptr(copy) as usize, *address, *address + *len));
                }
                Step::Run(_) => s.run = true,
                Step::Host(_) => {}
            }
        }
        s.writes.extend(d.writes.iter().map(|&(at, _, len)| (0, at, at.saturating_add(len))));
        for &(_, at, landing) in d.backs.iter() {
            let span = landing.span();
            if span > 0 {
                s.writes.push((0, at, at.saturating_add(span)));
            }
        }
    }
}

/// The prefix's writes and reads, joined, for the checks of what follows.
#[derive(Default)]
struct Prefix {
    written: Vec<(usize, usize)>,
    by_copy: Vec<(usize, usize, usize)>,
    read: Vec<(usize, usize)>,
}

impl Prefix {
    /// `reads`: whether something behind the prefix writes title memory, which
    /// alone asks for its reads (a list of many refreshes has thousands).
    fn take(&mut self, summaries: &[Summary], reads: bool) {
        let writes = || summaries.iter().flat_map(|s| s.writes.iter().copied());
        super::join_ranges(&mut self.written, writes().map(|(_, a, b)| (a, b)));
        super::join_copy_ranges(&mut self.by_copy, writes());
        if !reads {
            return;
        }
        super::join_ranges(
            &mut self.read,
            summaries.iter().flat_map(|s| s.reads.iter().map(|&(_, a, b, _)| (a, b))),
        );
    }
}

/// Whether `copy`'s refresh of `[from, to)` meets a write of another copy
/// (owner 0, a read-back or a card copy of unknown copy, is another to every
/// copy: a copy is never at address 0).
fn meets_other(p: &Prefix, copy: usize, from: usize, to: usize) -> bool {
    super::touches_other(&p.written, &p.by_copy, copy, from, to)
}

/// Why `rest` is not closed against the prefix `p`, if it is not.
fn rest_reason(p: &Prefix, rest: &[Summary]) -> Option<usize> {
    if rest.iter().any(|s| s.run) {
        return Some(CUT_RUN);
    }
    if rest.iter().flat_map(|s| s.title_writes.iter()).any(|&(a, b)| super::touches(&p.read, a, b)) {
        return Some(CUT_TITLE_WRITE);
    }
    if p.written.is_empty() {
        return None;
    }
    for s in rest {
        for &(copy, a, b, kind) in &s.reads {
            let hit = match kind {
                K_REFRESH => meets_other(p, copy, a, b),
                _ => super::touches(&p.written, a, b),
            };
            if hit {
                return Some(match kind {
                    K_REFRESH => CUT_READ_REFRESH,
                    K_FILL => CUT_READ_FILL,
                    K_HOST => CUT_READ_HOST,
                    _ => CUT_READ_COPY,
                });
            }
        }
    }
    None
}

/// The groups of a call: title-list boundaries `[0, .., n]`, and per title
/// list its host lists' count.
struct Plan {
    readback: bool,
    bounds: Vec<usize>,
    /// Told in the report mode alone.
    hosts: Vec<usize>,
    summaries: Kept,
}

/// What planning uses again, kept by thread: the summaries' lists, the lists' set and the
/// flights' writes were allocated for each large call. No list and no texture is held
/// from one call to the next.
#[derive(Default)]
struct PlanScratch {
    seen: super::FastSet<This>,
    written: Vec<(usize, usize)>,
    by_copy: Vec<(usize, usize, usize)>,
    summaries: Vec<Summary>,
}

thread_local! {
    static SCRATCH: RefCell<PlanScratch> = RefCell::new(PlanScratch::default());
}

/// A call's summaries, one for each title list (then empty ones, maybe): their
/// memory goes back to this thread's [`PlanScratch`].
#[derive(Default)]
struct Kept(Vec<Summary>);

impl std::ops::Deref for Kept {
    type Target = [Summary];
    fn deref(&self) -> &[Summary] {
        &self.0
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        if self.0.capacity() == 0 {
            return;
        }
        let mut summaries = std::mem::take(&mut self.0);
        empty(&mut summaries);
        let _ = SCRATCH.try_with(|s| {
            if let Ok(mut s) = s.try_borrow_mut() {
                s.summaries = summaries;
            }
        });
    }
}

/// Empties `summaries` for the next plan, their lists' memory kept up to
/// [`super::KEEP_BYTES`] together.
fn empty(summaries: &mut Vec<Summary>) {
    let mut bytes = summaries.capacity() * size_of::<Summary>();
    for s in summaries.iter_mut() {
        bytes += s.reads.capacity() * size_of::<(usize, usize, usize, u8)>()
            + s.writes.capacity() * size_of::<(usize, usize, usize)>()
            + s.title_writes.capacity() * size_of::<(usize, usize)>();
        s.weight = 0;
        s.run = false;
        s.reads.clear();
        s.writes.clear();
        s.title_writes.clear();
    }
    if bytes > super::KEEP_BYTES {
        *summaries = Vec::new();
    }
}

/// Fast zero-allocation lower-bound weight estimate for `lists` so small
/// submissions (~85%+ of calls) skip `FastSet`, `line()` locking/cloning,
/// and per-list `Summary` heap allocations completely.
fn quick_weight(lists: &[This], threshold: u64) -> u64 {
    use super::Step;
    let mut total = 0u64;
    for &l in lists {
        for h in crate::list::closed_hosts(l) {
            let d = h.deferred();
            total += 1 + d.copies.len() as u64;
            if total >= threshold {
                return total;
            }
            for step in &d.copies {
                match step {
                    &Step::Copy(_, _, len, _) | &Step::Fill(_, _, len, _) => {
                        total += (len >> 16) as u64;
                        if total >= threshold {
                            return total;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    total
}

/// Plans the cuts of `lists` (the call's lists that run at once).
#[cfg(test)]
fn plan(lists: &[This]) -> Plan {
    plan_with(lists, min_weight(), parts())
}

fn plan_with(lists: &[This], threshold: u64, groups: usize) -> Plan {
    use super::Reuse;
    let mut scratch = SCRATCH.with(|s| s.try_borrow_mut().map(|mut s| std::mem::take(&mut *s)).unwrap_or_default());
    let plan = plan_in(lists, threshold, groups, &mut scratch);
    scratch.seen.reuse();
    scratch.written.reuse();
    scratch.by_copy.reuse();
    SCRATCH.with(|s| {
        if let Ok(mut s) = s.try_borrow_mut() {
            *s = scratch;
        }
    });
    plan
}

fn plan_in(lists: &[This], threshold: u64, groups: usize, scratch: &mut PlanScratch) -> Plan {
    let PlanScratch { seen, written, by_copy, summaries } = scratch;
    let n = lists.len();
    if lists.iter().copied().filter(|list| !list.is_null()).any(|list| !seen.insert(list)) {
        add(CUT_TWICE, 1);
        return Plan { readback: false, bounds: vec![0, n], hosts: Vec::new(), summaries: Kept::default() };
    }
    // 2026-12-15: the lists are closed. Count each iterator in the same pass
    // as its summary and avoid the nested temporary vectors.
    let report = mode() == REPORT;
    let mut counts = Vec::with_capacity(if report { n } else { 0 });
    // 2026-12-15: compare ordering and splitting with identical pending-readback protection.
    let mut textures = (crate::rev4::adaptive() || crate::rev5::guard() || crate::rev5::split() || crate::rev5::order())
        .then(Vec::new);
    {
        let line = super::line();
        written.extend_from_slice(&line.written);
        by_copy.extend_from_slice(&line.by_copy);
    }
    let mut sums = Kept(std::mem::take(summaries));
    if sums.0.len() < n {
        sums.0.resize_with(n, Summary::default);
    }
    for (&list, summary) in lists.iter().zip(&mut sums.0) {
        let mut count = 0;
        let hosts = crate::list::closed_hosts(list).inspect(|_| count += 1);
        summarize(summary, hosts, Some((written, by_copy)), &mut textures);
        if report {
            counts.push(count);
        }
        // Keep setup syncs in the first group because they order the whole
        // submission behind earlier work on the other queue.
        summary.run |= crate::list::has_setup_sync(list);
    }
    let bounds = cut_bounds_with(&sums[..n], groups, threshold);
    // Ask only for a legal split and only after releasing all deferred locks.
    let readback = retain_whole(&bounds, textures.as_deref(), crate::copyback::buffers::pending_for);
    Plan { readback, bounds, hosts: counts, summaries: sums }
}

fn retain_whole(bounds: &[usize], keys: Option<&[usize]>, pending: impl FnOnce(&[usize]) -> bool) -> bool {
    bounds.len() > 2 && keys.is_some_and(pending)
}

#[cfg(test)]
fn cut_bounds(sums: &[Summary], groups: usize) -> Vec<usize> {
    cut_bounds_with(sums, groups, 256)
}

fn cut_bounds_with(sums: &[Summary], groups: usize, threshold: u64) -> Vec<usize> {
    let n = sums.len();
    let total: u64 = sums.iter().map(|s| s.weight).sum();
    if total < threshold {
        add(UNDER_WEIGHT, 1);
        return vec![0, n];
    }
    // For two or three groups, remaining cuts give the shift to the next weight target.
    // Reserve the bounds once and avoid allocating a target vector.
    let mut remaining = groups - 1;
    let mut bounds = Vec::with_capacity(groups + 1);
    bounds.push(0);
    let mut weight = 0u64;
    let mut prefix = Prefix::default();
    let mut covered = 0;
    let last_title_write = sums.iter().rposition(|s| !s.title_writes.is_empty());
    let mut tries = 0;
    for j in 1..n {
        weight += sums[j - 1].weight;
        if remaining == 0 {
            break;
        }
        if weight < total >> remaining {
            continue;
        }
        prefix.take(&sums[covered..j], last_title_write.is_some_and(|i| i >= j));
        covered = j;
        match rest_reason(&prefix, &sums[j..]) {
            None => {
                bounds.push(j);
                while remaining != 0 && weight >= total >> remaining {
                    remaining -= 1;
                }
            }
            Some(why) => {
                add(why, 1);
                // Each look scans what follows: a few, then the rest goes
                // as one group.
                tries += 1;
                if tries >= MAX_TRIES {
                    break;
                }
            }
        }
    }
    add(MISSED, remaining as u64);
    bounds.push(n);
    bounds
}

/// The call this thread is sending, for the hooks in `Host::submit`.
struct Call {
    mode: u8,
    /// Cut by [`front`]: counted apart ([`add_of`]).
    light: bool,
    bounds: Vec<usize>,
    summaries: Kept,
    /// Report: where each group's runs end in the one submission.
    run_ends: Vec<usize>,
    /// Live: the group being submitted.
    group: usize,
    /// The last group sent, and the fence value behind it.
    last_sent: Option<(usize, u64)>,
    /// Live: when each group was sent.
    sends: Vec<Instant>,
    /// The submission under way: its start, and each run's preparation's end.
    begun: Option<Instant>,
    prepared: Vec<Instant>,
}

thread_local! {
    static CALL: RefCell<Option<Call>> = const { RefCell::new(None) };
}

/// Clears this thread's call when the send is over, however it ends.
struct Clear;
impl Drop for Clear {
    fn drop(&mut self) {
        CALL.with(|c| *c.borrow_mut() = None);
    }
}

/// From `crate::queue`'s `submit_cut`, for the lists of a call that run at
/// once, sent ahead ([`super::late`]): `false` with the switch off (the
/// caller sends them as before), else they are sent here.
pub(crate) fn execute(host: &super::Host, lists: &[This], queue: usize) -> bool {
    let m = mode();
    if m == OFF {
        return false;
    }
    line_due();
    add(CALLS, 1);
    if lists.len() < 2 {
        add(TOO_FEW_LISTS, 1);
        return false;
    }
    // 2026-12-15: one snapshot for the cheap rejection and the full plan.
    // The dry report, explicit limits and every dependency test keep their meaning.
    let (mut threshold, mut groups) = if m == LIVE {
        // 2026-12-15: only adjust admission, never change legal cut points.
        crate::rev4::split(trial_weight(min_weight()), parts())
    } else {
        (min_weight(), parts())
    };
    let light = quick_weight(lists, threshold) < threshold;
    if light {
        // (`CMAC_SEND_READY_FRONT`, a trial, off unless set: in two while the card has no work.)
        if m != LIVE || !front::may_go(host) {
            add(UNDER_WEIGHT, 1);
            return false;
        }
        (threshold, groups) = front::CUT;
    }
    // This tree's (2026-12-10): the sweep `Host::submit` runs ahead of its
    // lock, run here once for the call, since the groups are submitted
    // under the lock taken below (a group handed the lock skips it); and a
    // submit guard held across the call, so no idle retirement (which runs
    // with no submission registering, `try_enter_idle_retire_gate`) can
    // start between two groups and hold up the next group's guard while
    // this thread holds the submission lock.
    host.sweep(true);
    let _registering = super::enter_submit_guard();
    let planning = Instant::now();
    let mut submitted = Some(host.submitted.lock().unwrap_or_else(|e| e.into_inner()));
    let plan = plan_with(lists, threshold, groups);
    add_of(light, PLAN_US, planning.elapsed().as_micros() as u64);
    // 2026-12-15: keep both ordering locks through a veto. Returning to the
    // caller could let another submission drain the first copy. Preserve the
    // CMAC graphics hook exactly once after releasing the submission lock.
    if plan.readback {
        add(CUT_READBACK, 1);
        let (taken, order) = crate::list::detach(lists);
        let n_lists = order.len();
        drop(host.execute_late_group(taken, order, queue, [0; 2], submitted));
        if queue == crate::queues::GRAPHICS {
            crate::dlssfg::graphics_submitted(host, n_lists);
        }
        return true;
    }
    let groups = plan.bounds.len() - 1;
    if groups == 1 {
        return false;
    }
    if light {
        front::went();
    }
    let _clear = Clear;
    if m == REPORT {
        let (taken, order) = crate::list::detach(lists);
        let mut run_ends = Vec::with_capacity(groups);
        let mut at = 0;
        for g in 0..groups {
            at += plan.hosts[plan.bounds[g]..plan.bounds[g + 1]].iter().sum::<usize>();
            run_ends.push(at);
        }
        if at == order.len() && order.iter().enumerate().all(|(i, &o)| i == o) {
            CALL.with(|c| {
                *c.borrow_mut() = Some(Call {
                    mode: m,
                    light,
                    bounds: plan.bounds,
                    summaries: Kept::default(),
                    run_ends,
                    group: 0,
                    last_sent: None,
                    sends: Vec::new(),
                    begun: None,
                    prepared: Vec::new(),
                })
            });
        } else {
            add(UNMATCHED, 1);
        }
        let n_lists = order.len();
        drop(host.execute_late_group(taken, order, queue, [0; 2], submitted));
        if queue == crate::queues::GRAPHICS {
            crate::dlssfg::graphics_submitted(host, n_lists);
        }
        return true;
    }
    CALL.with(|c| {
        *c.borrow_mut() = Some(Call {
            mode: m,
            light,
            bounds: plan.bounds.clone(),
            summaries: plan.summaries,
            run_ends: Vec::new(),
            group: 0,
            last_sent: None,
            sends: Vec::new(),
            begun: None,
            prepared: Vec::new(),
        })
    });
    let mut n_lists = 0;
    for g in 0..groups {
        CALL.with(|c| {
            if let Some(call) = c.borrow_mut().as_mut() {
                call.group = g;
            }
        });
        if g > 0 {
            dry::next_group();
        }
        let (taken, order) = crate::list::detach(&lists[plan.bounds[g]..plan.bounds[g + 1]]);
        n_lists += order.len();
        submitted = host.execute_late_group(taken, order, queue, [0; 2], submitted);
    }
    drop(submitted);
    if queue == crate::queues::GRAPHICS {
        crate::dlssfg::graphics_submitted(host, n_lists);
    }
    let sends = CALL.with(|c| c.borrow_mut().as_mut().map(|call| std::mem::take(&mut call.sends))).unwrap_or_default();
    count_sends(light, &sends);
    true
}

/// A live call's groups went at `sends`.
fn count_sends(light: bool, sends: &[Instant]) {
    add_of(light, GROUPS, sends.len() as u64);
    if sends.len() > 1 {
        add_of(light, SPLIT, 1);
        add_of(light, EARLY, (sends.len() - 1) as u64);
        let last = sends[sends.len() - 1];
        let advance: u64 = sends[..sends.len() - 1].iter().map(|&t| last.duration_since(t).as_micros() as u64).sum();
        add_of(light, ADVANCE_US, advance);
    }
}

/// `Host::submit`, on entry.
pub(super) fn begin() {
    dry::begun();
    if mode() == OFF {
        return;
    }
    CALL.with(|c| {
        if let Some(call) = c.borrow_mut().as_mut() {
            call.begun = Some(Instant::now());
            call.prepared.clear();
        }
    });
}

/// Rev 8, 2026-12-15: reporting times every potential cut, but live
/// submissions only need the endpoints used by `sent` to measure the
/// CPU work outside the steps. Avoid a clock read and TLS access in between.
pub(super) fn time_every_run(overlap: bool) -> bool {
    !overlap || mode() == REPORT
}

/// `Host::submit`: a run's steps have run.
pub(super) fn prepared() {
    if mode() == OFF {
        return;
    }
    CALL.with(|c| {
        if let Some(call) = c.borrow_mut().as_mut() {
            call.prepared.push(Instant::now());
        }
    });
}

/// `Host::submit`: the submission's preparing waits for flights or settles
/// them (a read of what they write, a step that may write title memory, a
/// stale refresh under their writes, a fill's wait, the card's compare
/// results low). Counted for the later groups of a split call: the cost the
/// checks did not foresee.
pub(super) fn blocked() {
    if mode() != LIVE {
        return;
    }
    CALL.with(|c| {
        if let Some(call) = c.borrow().as_ref()
            && call.group > 0
        {
            add_of(call.light, LATER_BLOCKED, 1);
        }
    });
}

/// `Host::submit`: the group was sent with its fence signalled behind it.
pub(super) fn sent(sent: &super::Sent, runs: usize) {
    dry::over();
    if mode() == OFF {
        return;
    }
    let super::Sent { queue, fence, back, backs, closed, .. } = sent;
    CALL.with(|c| {
        let mut c = c.borrow_mut();
        let Some(call) = c.as_mut() else { return };
        let now = Instant::now();
        if let Some(begun) = call.begun.take() {
            let outside = match (call.prepared.first(), call.prepared.last()) {
                (Some(&first), Some(&last)) => first.duration_since(begun) + now.duration_since(last),
                _ => now.duration_since(begun),
            };
            add_of(call.light, SUBMITS, 1);
            add_of(call.light, OUTSIDE_US, outside.as_micros() as u64);
        }
        if call.mode == REPORT {
            let groups = call.run_ends.len();
            add(GROUPS, groups as u64);
            if groups > 1 {
                add(SPLIT, 1);
                add(EARLY, (groups - 1) as u64);
            }
            if call.prepared.len() != runs || call.run_ends.last() != Some(&runs) {
                add(UNMATCHED, 1);
                return;
            }
            let advance: u64 = call.run_ends[..groups - 1]
                .iter()
                .filter(|&&end| end > 0)
                .map(|&end| now.duration_since(call.prepared[end - 1]).as_micros() as u64)
                .sum();
            add(ADVANCE_US, advance);
            return;
        }
        // Live: in order, above the group before.
        let g = call.group;
        if let Some((before, value)) = call.last_sent
            && (g <= before || *fence <= value)
        {
            add(ORDER_BAD, 1);
            said(
                "order_violations",
                format_args!("group {g} sent after group {before} (fence {fence} after {value}) on host queue {queue}"),
            );
        }
        call.last_sent = Some((g, *fence));
        call.sends.push(now);
        let end = call.bounds[g + 1];
        let rest = &call.summaries[end..call.bounds[call.bounds.len() - 1]];
        if rest.is_empty() {
            return;
        }
        // Check against this group's actual write ranges, including
        // the card copies that preparation added.
        let mut p = Prefix::default();
        p.take(&call.summaries[call.bounds[g]..end], rest.iter().any(|s| !s.title_writes.is_empty()));
        let more: Vec<(usize, usize, usize)> = back
            .iter()
            .flat_map(|(s, r)| {
                let o = std::sync::Arc::as_ptr(s) as usize;
                r.iter().map(move |&(a, b)| (o, a, b))
            })
            .chain(backs.iter().map(|&(a, b)| (0, a, b)))
            .chain(super::closed_in_line(closed))
            .collect();
        super::join_ranges(&mut p.written, more.iter().map(|&(_, a, b)| (a, b)));
        super::join_copy_ranges(&mut p.by_copy, more);
        if let Some(why) = rest_reason(&p, rest) {
            add(DEP_UNSENT, 1);
            said("sent_with_unsent_dependency", format_args!("group {g} of {}: {}", call.bounds.len() - 1, reason_name(why)));
        }
        add_of(call.light, PLAN_US, now.elapsed().as_micros() as u64);
    });
}

/// The interval's line every 5 s; called at each call with the switch on.
fn line_due() {
    static LINE_MS: AtomicU64 = AtomicU64::new(0);
    static SHOWN: Mutex<([u64; N], u64, u64)> = Mutex::new(([0; N], 0, 0));
    let now = super::now_ms();
    let last = LINE_MS.load(Relaxed);
    if now < last + 5_000 || LINE_MS.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let total: [u64; N] = std::array::from_fn(|i| TOTAL[i].load(Relaxed));
    let frame = crate::frame::current();
    let (d, frames, secs) = {
        let mut shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
        let d: [u64; N] = std::array::from_fn(|i| total[i].saturating_sub(shown.0[i]));
        let since = if shown.2 == 0 { FIRST_FRAME.load(Relaxed) } else { shown.1 };
        let secs = (if shown.2 == 0 { 0 } else { now.saturating_sub(shown.2) }) as f64 / 1e3;
        *shown = (total, frame, now.max(1));
        (d, frame.saturating_sub(since).max(1) as f64, secs)
    };
    // 2026-12-15: use complete windows with no CPU or GPU waits.
    if crate::rev7::early() && mode() == LIVE {
        let last = EARLY_STEP.load(Relaxed);
        // 2026-12-16. Leave the existing small CPU and manual paths
        // intact. trial_weight also checks the user's override first.
        let now = if crate::rev9::lead() && min_weight() == 256 {
            middle_step(&d, frames)
        } else {
            next_step(last, &d, frames, crate::rev8::overlap().then(min_weight))
        };
        EARLY_STEP.store(now, Relaxed);
        if last != now {
            tracing::info!(threshold = trial_weight(min_weight()), "rev7 submission threshold");
        }
    }
    say(&d, frames, &format!("last {secs:.0} s"));
    front::line(frames);
}

fn say(d: &[u64; N], frames: f64, when: &str) {
    let per = |n: u64| n as f64 / frames;
    let ms = |us: u64| us as f64 / 1e3 / frames;
    let outside = if d[SUBMITS] == 0 { 0.0 } else { d[OUTSIDE_US] as f64 / 1e3 / d[SUBMITS] as f64 };
    // Rev 7, 2026-12-15: retain the previous small_calls total for comparisons.
    tracing::info!(
        "send as prepared (CMAC_SEND_AS_PREPARED={}) {when}: frames={frames:.0} calls={} split_calls={} small_calls={} \
         groups_per_frame={:.2} sent_early_per_frame={:.2} ms_gained_per_frame={:.2} ({}) \
         outside_steps_ms_per_submission={outside:.3} submissions={} plan_check_ms_per_frame={:.3} \
         later_groups_waited_for_flights={} unmatched={}; cut-offs: named_twice={} run={} title_write={} read_refresh={} \
         read_fill={} read_host={} read_copy={} targets_missed={} readback={}; must be zero: order_violations={} \
         sent_with_unsent_dependency={}; small_calls detail: fewer_than_two_lists={} under_weight={}",
        name(mode()),
        d[CALLS],
        d[SPLIT],
        d[UNDER_WEIGHT] + d[TOO_FEW_LISTS],
        per(d[GROUPS]),
        per(d[EARLY]),
        ms(d[ADVANCE_US]),
        if mode() == REPORT {
            "upper bound: planned groups' last list prepared to the send"
        } else {
            "early groups on the queue ahead of their call's last"
        },
        d[SUBMITS],
        ms(d[PLAN_US]),
        d[LATER_BLOCKED],
        d[UNMATCHED],
        d[CUT_TWICE],
        d[CUT_RUN],
        d[CUT_TITLE_WRITE],
        d[CUT_READ_REFRESH],
        d[CUT_READ_FILL],
        d[CUT_READ_HOST],
        d[CUT_READ_COPY],
        d[MISSED],
        d[CUT_READBACK],
        d[ORDER_BAD],
        d[DEP_UNSENT],
        d[TOO_FEW_LISTS],
        d[UNDER_WEIGHT],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_legal_experimental_splits_consult_the_readback_registry() {
        assert!(!retain_whole(&[0, 3], Some(&[9]), |_| panic!()));
        assert!(!retain_whole(&[0, 1, 3], None, |_| panic!()));
        assert!(retain_whole(&[0, 1, 3], Some(&[]), |_| true));
        assert!(retain_whole(&[0, 1, 2, 3], Some(&[9]), |keys| keys.contains(&9)));
        assert!(!retain_whole(&[0, 1, 3], Some(&[8]), |keys| keys.contains(&9)));
        assert_eq!(crate::list::closed_hosts(std::ptr::null()).count(), 0);
    }

    #[test]
    fn only_heavy_batches_are_split_at_title_list_boundaries() {
        let mut lists = [63, 64, 128].map(|weight| Summary { weight, ..Summary::default() });
        assert_eq!(cut_bounds(&lists, 3), [0, 3]);
        lists[0].weight += 1;
        assert_eq!(cut_bounds(&lists, 3), [0, 1, 2, 3]);
        assert_eq!(cut_bounds(&lists, 2), [0, 2, 3]);
    }

    // Rev 7, 2026-12-15: an odd weight rounds down at each shift. A heavy
    // first list can satisfy both targets, but a later setup still vetoes it.
    #[test]
    fn crossed_targets_collapse_only_at_a_legal_boundary() {
        let mut lists = [128, 64, 64, 1].map(|weight| Summary { weight, ..Summary::default() });
        assert_eq!(cut_bounds(&lists, 3), [0, 1, 4]);
        assert_eq!(cut_bounds(&lists, 2), [0, 1, 4]);
        lists[1].run = true;
        assert_eq!(cut_bounds(&lists, 3), [0, 2, 4]);
        lists[3].run = true;
        assert_eq!(cut_bounds(&lists, 3), [0, 4]);
    }

    #[test]
    fn duplicate_title_lists_keep_their_single_submission() {
        // The duplicate guard returns before the title lists are inspected.
        let list: This = std::ptr::dangling();
        assert_eq!(plan(&[list, list]).bounds, [0, 2]);
    }

    /// Sends a call cut in two through the hooks, its second part held up by flights, and gives what it
    /// added to [`TOTAL`].
    fn counted(light: bool) -> [u64; N] {
        let before: [u64; N] = std::array::from_fn(|i| TOTAL[i].load(Relaxed));
        let _clear = Clear;
        let summaries = Kept((0..2).map(|_| Summary { weight: 1, ..Summary::default() }).collect());
        CALL.with(|c| {
            *c.borrow_mut() = Some(Call {
                mode: LIVE,
                light,
                bounds: vec![0, 1, 2],
                summaries,
                run_ends: Vec::new(),
                group: 0,
                last_sent: None,
                sends: Vec::new(),
                begun: None,
                prepared: Vec::new(),
            })
        });
        add_of(light, PLAN_US, 1_000_000);
        for group in 0..2 {
            CALL.with(|c| c.borrow_mut().as_mut().unwrap().group = group);
            begin();
            blocked();
            std::thread::sleep(std::time::Duration::from_millis(1));
            sent(
                &super::super::Sent {
                    number: 0,
                    queue: crate::queues::GRAPHICS,
                    fence: 1 + group as u64,
                    card: None,
                    back: Vec::new(),
                    closed: Vec::new(),
                    backs: Vec::new(),
                    writes: Vec::new(),
                    touch: None,
                    layers: Vec::new(),
                    sent_at: Default::default(),
                },
                1,
            );
        }
        let sends = CALL.with(|c| std::mem::take(&mut c.borrow_mut().as_mut().unwrap().sends));
        count_sends(light, &sends);
        std::array::from_fn(|i| TOTAL[i].load(Relaxed) - before[i])
    }

    #[test]
    fn light_cuts_do_not_move_the_threshold() {
        let steering =
            [LATER_BLOCKED, EARLY, PLAN_US, SUBMITS, OUTSIDE_US, ADVANCE_US, UNMATCHED, ORDER_BAD, DEP_UNSENT];
        // Five seconds of heavy submissions that go well, and with them what one call more adds.
        let mut window = [0; N];
        window[SUBMITS] = 400;
        window[EARLY] = 200;
        window[OUTSIDE_US] = 40_000;
        window[PLAN_US] = 8_000;
        window[ADVANCE_US] = 60_000;
        let steps = |more: [u64; N]| {
            let d = std::array::from_fn(|i| window[i] + more[i]);
            (middle_step(&d, 200.0), next_step(1, &d, 200.0, None))
        };
        assert_eq!(steps([0; N]), (1, 2));

        let light = counted(true);
        assert_eq!(steering.map(|i| light[i]), [0; 9]);
        assert_eq!(steps(light), (1, 2));
        let apart = |i: usize| front::LIGHT[i].load(Relaxed);
        assert_eq!([LATER_BLOCKED, EARLY, SUBMITS, SPLIT, GROUPS].map(apart), [1, 1, 2, 1, 2]);
        assert!(apart(PLAN_US) >= 1_000_000 && apart(OUTSIDE_US) >= 2_000 && apart(ADVANCE_US) >= 1_000);

        // A heavy one counts as before, and one whose second part waited takes the threshold back.
        let heavy = counted(false);
        assert_eq!([LATER_BLOCKED, EARLY, SUBMITS, SPLIT, GROUPS].map(|i| heavy[i]), [1, 1, 2, 1, 2]);
        assert!(heavy[PLAN_US] >= 1_000_000 && heavy[OUTSIDE_US] >= 2_000 && heavy[ADVANCE_US] >= 1_000);
        assert_eq!(steps(heavy), (0, 0));
    }

    #[test]
    fn a_calls_summaries_come_back_empty_with_their_memory() {
        drop(Kept(vec![Summary {
            weight: 1024,
            run: true,
            reads: vec![(0, 1, 2, K_FILL)],
            writes: vec![(0, 2, 3)],
            title_writes: vec![(3, 4)],
        }]));
        SCRATCH.with(|s| {
            let s = &s.borrow().summaries[0];
            assert!(!s.run && s.weight == 0);
            assert!(s.reads.is_empty() && s.writes.is_empty() && s.title_writes.is_empty());
            assert!(s.reads.capacity() > 0);
        });
        // (Nothing is kept of a plan's large one.)
        drop(Kept(vec![Summary { reads: Vec::with_capacity(super::super::KEEP_BYTES), ..Summary::default() }]));
        SCRATCH.with(|s| assert_eq!(s.borrow().summaries.capacity(), 0));
    }

    #[test]
    fn prefix_reads_cover_later_title_writes_and_can_stop_after_the_last_writer() {
        let mut lists = [64, 64, 64, 64].map(|weight| Summary { weight, ..Summary::default() });
        lists[0].reads.push((0, 10, 15, K_FILL));
        lists[2].title_writes.push((14, 20));
        assert_eq!(cut_bounds(&lists, 3), [0, 3, 4]);
        lists[2].writes.push((0, 14, 20));
        lists[3].reads.push((0, 19, 22, K_HOST));
        assert_eq!(cut_bounds(&lists, 3), [0, 4]);
    }

    #[test]
    fn rejects_a_cut_with_a_dependency_in_either_direction() {
        let mut prefix = Prefix::default();
        prefix.take(&[Summary {
            reads: vec![(1, 10, 20, K_REFRESH)],
            writes: vec![(1, 30, 40)],
            ..Summary::default()
        }], true);
        assert_eq!(rest_reason(&prefix, &[Summary { run: true, ..Summary::default() }]), Some(CUT_RUN));
        let write = Summary { title_writes: vec![(19, 22)], ..Summary::default() };
        assert_eq!(rest_reason(&prefix, &[write]), Some(CUT_TITLE_WRITE));
        for (kind, reason) in [(K_REFRESH, CUT_READ_REFRESH), (K_FILL, CUT_READ_FILL), (K_HOST, CUT_READ_HOST), (K_COPY, CUT_READ_COPY)] {
            let read = Summary { reads: vec![(2, 35, 45, kind)], ..Summary::default() };
            assert_eq!(rest_reason(&prefix, &[read]), Some(reason));
        }
        let read = Summary { reads: vec![(1, 35, 45, K_REFRESH), (0, 40, 50, K_HOST)], ..Summary::default() };
        assert_eq!(rest_reason(&prefix, &[read]), None);
    }
}

