//! G-K6 step 1 of the cut plan (`CMAC_CUT_DIAG`): the title's indirect mesh executions
//! (`crate::draw`'s `execute_indirect`, kind 10), by render phase. Per phase, each window: the
//! executions; their record count (`max`, the CPU-visible bound) in buckets, those with 0; those
//! with a count buffer; where their arguments and count are (the host copy's placement:
//! `crate::shadow::Shadow::placement`; `pcb`/`pcw` are the PC's memory); those whose records
//! follow the list's execution before (arguments = the one before's + its records × stride);
//! those of the same pipeline as the one before, the runs of one pipeline and the longest; what
//! the host list was sent at the graphics bind point since the execution before (root
//! constants, root views, tables, a root signature: `crate::draw`'s `Sent`; none: an execution
//! that could share one host call's root); the root parameters set (the root signature's size).
//!
//! "Before" is the same title list's indirect mesh execution before; a run ends at another
//! pipeline. One line per phase seen (`cut diag indirect mesh`) and the black box's
//! `cut_indirect` (962, `aux` the phase).

use std::sync::Mutex;

/// [`Call::changed`]'s bits.
pub(crate) const CONSTANTS: u8 = 1;
pub(crate) const VIEWS: u8 = 2;
pub(crate) const TABLES: u8 = 4;
pub(crate) const SIGNATURE: u8 = 8;

/// The placements a host copy names (`crate::shadow::Shadow::placement`), in order.
const PLACES: [&str; 8] = ["card", "owned", "fed", "mapped", "uploaded", "pieces", "pcw", "pcb"];
/// `max` buckets: 0, 1, 2-4, 5-16, 17-64, 65 or more.
const BUCKETS: [&str; 6] = ["0", "1", "2-4", "5-16", "17-64", "65+"];

fn place(name: &str) -> usize {
    PLACES.iter().position(|p| *p == name).unwrap_or(PLACES.len() - 1)
}

fn bucket(max: u32) -> usize {
    match max {
        0 => 0,
        1 => 1,
        2..=4 => 2,
        5..=16 => 3,
        17..=64 => 4,
        _ => 5,
    }
}

/// An indirect mesh execution as recorded.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Call {
    pub(crate) pipeline: usize,
    pub(crate) arguments: u64,
    pub(crate) stride: u32,
    pub(crate) max: u32,
    pub(crate) counted: bool,
    pub(crate) args_place: &'static str,
    pub(crate) count_place: Option<&'static str>,
    /// What the host list was sent at the graphics bind point since the execution before.
    pub(crate) changed: u8,
    pub(crate) root_params: usize,
}

/// The list's execution before ([`note`]), kept in its draw state.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Prev {
    pipeline: usize,
    /// Where records that follow its would begin.
    next: u64,
    /// The run of its pipeline so far.
    run: u32,
}

#[derive(Clone, Copy, Default)]
struct Stats {
    calls: u64,
    max: [u64; BUCKETS.len()],
    counted: u64,
    args: [u64; PLACES.len()],
    count: [u64; PLACES.len()],
    adjacent: u64,
    same_pipeline: u64,
    runs: u64,
    longest: u64,
    unchanged: u64,
    constants: u64,
    views: u64,
    tables: u64,
    signature: u64,
    root_params: u64,
}

static STATS: Mutex<Option<Box<[Stats; 256]>>> = Mutex::new(None);

/// What `call`, after `prev`, adds to `s`; the list's new `Prev`.
fn add(s: &mut Stats, prev: Prev, call: Call) -> Prev {
    s.calls += 1;
    s.max[bucket(call.max)] += 1;
    s.counted += u64::from(call.counted);
    s.args[place(call.args_place)] += 1;
    if let Some(p) = call.count_place {
        s.count[place(p)] += 1;
    }
    let follows = prev.pipeline != 0;
    s.adjacent += u64::from(follows && call.arguments == prev.next);
    let same = follows && call.pipeline == prev.pipeline;
    s.same_pipeline += u64::from(same);
    let run = if same { prev.run + 1 } else { 1 };
    if !same {
        s.runs += 1;
    }
    s.longest = s.longest.max(u64::from(run));
    s.unchanged += u64::from(call.changed == 0);
    s.constants += u64::from(call.changed & CONSTANTS != 0);
    s.views += u64::from(call.changed & VIEWS != 0);
    s.tables += u64::from(call.changed & TABLES != 0);
    s.signature += u64::from(call.changed & SIGNATURE != 0);
    s.root_params += call.root_params as u64;
    Prev {
        pipeline: call.pipeline,
        next: call.arguments.wrapping_add(u64::from(call.stride) * u64::from(call.max)),
        run,
    }
}

/// An indirect mesh execution of the title's (`CMAC_CUT_DIAG` on), after the list's `prev`: counted
/// under the render phase it was recorded in (255: none named). The list's new `Prev`.
pub(crate) fn note(prev: Prev, call: Call) -> Prev {
    let phase = super::phase().unwrap_or(255);
    let mut guard = STATS.lock().unwrap_or_else(|e| e.into_inner());
    let stats = guard.get_or_insert_with(|| Box::new([Stats::default(); 256]));
    add(&mut stats[usize::from(phase)], prev, call)
}

fn line(phase: usize, s: &Stats, frames: u64) -> String {
    let f = frames.max(1) as f64;
    let a = |n: u64| n as f64 / f;
    let calls = s.calls.max(1) as f64;
    let named = |counts: &[u64], names: &[&str]| -> String {
        let parts: Vec<String> =
            counts.iter().zip(names).filter(|(n, _)| **n > 0).map(|(n, name)| format!("{name} {:.1}", a(*n))).collect();
        if parts.is_empty() { "none".to_owned() } else { parts.join(", ") }
    };
    format!(
        "cut diag indirect mesh (G-K6, CMAC_CUT_DIAG) phase {phase} over {frames} frames, a frame: {:.1} executions; \
         records (max) {}; {:.1} with a count buffer; arguments in {}; counts in {}; {:.1} records right after the \
         execution before; {:.1} of the pipeline before, {:.1} runs, the longest {}; sent since the execution before: \
         nothing {:.1}, root constants {:.1}, root views {:.1}, tables {:.1}, a root signature {:.1}; root parameters \
         {:.1} an execution",
        a(s.calls),
        named(&s.max, &BUCKETS),
        a(s.counted),
        named(&s.args, &PLACES),
        named(&s.count, &PLACES),
        a(s.adjacent),
        a(s.same_pipeline),
        a(s.runs),
        s.longest,
        a(s.unchanged),
        a(s.constants),
        a(s.views),
        a(s.tables),
        a(s.signature),
        s.root_params as f64 / calls,
    )
}

/// The black box's `cut_indirect` (962) for one phase: executions ×10 (high 32) and adjacent
/// ones ×10 (low 32); same-pipeline ones ×10, runs ×10, the longest run, max-0 ones ×10 (16 bits
/// each); sent nothing, constants, views, tables ×10 (16 bits each); arguments in the PC's memory
/// (`pcb`/`pcw`) ×10 (high 32) and the frames (low 32).
fn event(s: &Stats, frames: u64) -> [u64; 4] {
    use super::{pack16, pack32, x10};
    let pc = s.args[place("pcw")] + s.args[place("pcb")];
    [
        pack32(x10(s.calls, frames), x10(s.adjacent, frames)),
        pack16([x10(s.same_pipeline, frames), x10(s.runs, frames), s.longest, x10(s.max[0], frames)]),
        pack16([x10(s.unchanged, frames), x10(s.constants, frames), x10(s.views, frames), x10(s.tables, frames)]),
        pack32(x10(pc, frames), frames),
    ]
}

pub(crate) fn report(frames: u64, bb: bool) {
    let stats = {
        let mut guard = STATS.lock().unwrap_or_else(|e| e.into_inner());
        match guard.as_mut() {
            Some(s) => std::mem::replace(&mut **s, [Stats::default(); 256]),
            None => return,
        }
    };
    for (phase, s) in stats.iter().enumerate().filter(|(_, s)| s.calls > 0) {
        super::logged(line(phase, s, frames));
        if bb {
            crate::blackbox::note_cut_indirect(phase as u16, event(s, frames));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(pipeline: usize, arguments: u64, max: u32, changed: u8) -> Call {
        Call {
            pipeline,
            arguments,
            stride: 12,
            max,
            counted: false,
            args_place: "pcb",
            count_place: None,
            changed,
            root_params: 4,
        }
    }

    #[test]
    fn runs_adjacency_and_changes_are_counted() {
        let mut s = Stats::default();
        let p = add(&mut s, Prev::default(), call(1, 0x100, 1, SIGNATURE | TABLES));
        // The next record of the same buffer, the same pipeline, nothing sent.
        let p = add(&mut s, p, call(1, 0x10C, 2, 0));
        // Another pipeline, constants sent, not adjacent.
        let p = add(&mut s, p, call(2, 0x200, 0, CONSTANTS));
        let p = add(&mut s, p, call(2, 0x200, 1, CONSTANTS | VIEWS));
        assert_eq!(p, Prev { pipeline: 2, next: 0x20C, run: 2 });
        assert_eq!(s.calls, 4);
        assert_eq!(s.adjacent, 2, "0x10C after 0x100, and 0x200 after a record count of 0");
        assert_eq!(s.same_pipeline, 2);
        assert_eq!(s.runs, 2);
        assert_eq!(s.longest, 2);
        assert_eq!((s.unchanged, s.constants, s.views, s.tables, s.signature), (1, 2, 1, 1, 1));
        assert_eq!(s.max, [1, 2, 1, 0, 0, 0]);
        assert_eq!(s.args[place("pcb")], 4);
        let l = line(65, &s, 2);
        assert!(l.contains("phase 65 over 2 frames, a frame: 2.0 executions"), "{l}");
        assert!(l.contains("records (max) 0 0.5, 1 1.0, 2-4 0.5"), "{l}");
        assert!(l.contains("arguments in pcb 2.0; counts in none"), "{l}");
        assert!(l.contains("the longest 2"), "{l}");
        let e = event(&s, 2);
        assert_eq!(e[0], (20 << 32) | 10);
        assert_eq!(e[3], (20 << 32) | 2);
    }

    #[test]
    fn buckets_and_places() {
        assert_eq!([0, 1, 4, 5, 64, 65].map(bucket), [0, 1, 2, 3, 4, 5]);
        assert_eq!(place("card"), 0);
        assert_eq!(place("pcb"), 7);
        assert_eq!(place("something new"), 7);
    }
}
