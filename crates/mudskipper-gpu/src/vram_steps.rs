//! What the "unknown" of the card's memory steps up with (`MUD_VRAM_STEPS`,
//! a diagnostic, off unless `1`; 2026-12-12).
//!
//! The VRAM owner line (`crate::vram`, every 10 s) calls "unknown" what the
//! system counts for us beyond what the ledger notes: the driver's own
//! memory, pipelines, command memory. In three runs of 2026-12-11/12 it rose
//! by 400 to 450 MB (walks) and 800 MB (drive C, traffic) within the ten
//! seconds in which host ray tracing first built and traced, while the host
//! pipelines made barely changed (5,060 to 5,065): memory the driver took at
//! the first runs of ray-tracing work, not pipelines' code. The candidates:
//! the scratch the driver gives a queue for the largest per-lane scratch of
//! the programs it ran (the replacements that trace spill), and what it
//! keeps for structure builds and compaction.
//!
//! With the switch, once a second: the unknown (the system's count less the
//! ledger's local makers and what was measured around others), and when it
//! moved by [`STEP`] or more since the second before, a line with the step
//! and what happened in that second: replaced programs bound for the first
//! time (by their hash, `<hash>.compute.dxil` of the replacements' folder),
//! the first structure build, rehydration and copy, and the counts of
//! builder calls, host pipelines made and host lists' allocators made. The
//! steps add up on the VRAM owner line ([`line`]), by what came with them.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::Relaxed};

/// A move of the unknown this large in a second is a step.
const STEP: i64 = 32 << 20;

/// Whether the switch is on (read once).
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("MUD_VRAM_STEPS");
        if on {
            tracing::warn!("the card's unknown memory: its steps and what came with them, said (MUD_VRAM_STEPS)");
        }
        on
    })
}

/// What happened since the last second: the one-off events, in order.
static FIRSTS: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Builder calls (builds and rehydrations, copies) since the last second.
static BUILDER_CALLS: AtomicU64 = AtomicU64::new(0);
/// Whether the first build, rehydration and copy were told.
static TOLD: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];

/// A builder call of host ray tracing (`rehydrate` for a rehydration);
/// the first of each kind is told.
pub(crate) fn builder_call(kind: Builder) {
    if !on() {
        return;
    }
    BUILDER_CALLS.fetch_add(1, Relaxed);
    let i = kind as usize;
    if !TOLD[i].swap(true, Relaxed) {
        first(format!("host ray tracing's first {}", kind.name()));
    }
}

/// The kinds of builder calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Builder {
    Build = 0,
    Rehydrate = 1,
    Copy = 2,
}

impl Builder {
    fn name(self) -> &'static str {
        match self {
            Builder::Build => "structure build",
            Builder::Rehydrate => "rehydration",
            Builder::Copy => "structure copy",
        }
    }
}

/// A replaced program `hash` was bound for a dispatch: the first time for
/// each is told.
pub(crate) fn replaced_bound(hash: &str) {
    if !on() {
        return;
    }
    static SEEN: Mutex<Option<std::collections::HashSet<String>>> = Mutex::new(None);
    let fresh = SEEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(hash.to_owned());
    if fresh {
        first(format!("replacement {hash} first bound"));
    }
}

fn first(what: String) {
    let mut firsts = FIRSTS.lock().unwrap_or_else(|e| e.into_inner());
    if firsts.len() < 256 {
        firsts.push(what);
    }
}

/// The unknown at the last look (bytes; `i64::MIN` before the first).
static LAST: AtomicI64 = AtomicI64::new(i64::MIN);
/// Counts at the last look: host pipelines made, allocators made.
static LAST_COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The steps so far, by what came with them: with a replacement's first
/// bind, with host ray tracing's first builder calls (and no first bind),
/// with neither; up and down apart.
static STEPS: [[AtomicI64; 2]; 3] = [const { [const { AtomicI64::new(0) }; 2] }; 3];

/// Which [`STEPS`] row a step with `firsts` goes to. Pure.
fn row(firsts: &[String]) -> usize {
    if firsts.iter().any(|f| f.starts_with("replacement ")) {
        0
    } else if firsts.iter().any(|f| f.starts_with("host ray tracing's first")) {
        1
    } else {
        2
    }
}

/// Once a second with the system's count (`crate::vram::tick`): the
/// unknown looked at, a step said.
pub(crate) fn tick(memory: Option<[u64; 4]>) {
    if !on() || !crate::ledger::on() {
        return;
    }
    static LAST_MS: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    let last_ms = LAST_MS.load(Relaxed);
    if now < last_ms + 1000 || LAST_MS.compare_exchange(last_ms, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let Some([_, used, _, _]) = memory else { return };
    let noted: u64 = crate::ledger::parts().iter().filter(|p| p.local).map(|p| p.bytes).sum::<u64>()
        + crate::ledger::measured_total().max(0) as u64;
    let unknown = used as i64 - noted as i64;
    let before = LAST.swap(unknown, Relaxed);
    let firsts = std::mem::take(&mut *FIRSTS.lock().unwrap_or_else(|e| e.into_inner()));
    let calls = BUILDER_CALLS.swap(0, Relaxed);
    let psos = crate::pipeline::host::PSOS[0].load(Relaxed);
    // (Given back, taken, made new: the made new.)
    let allocators = crate::host::cmdpool::counts()[3];
    let psos_new = psos.saturating_sub(LAST_COUNTS[0].swap(psos, Relaxed));
    let allocators_new = allocators.saturating_sub(LAST_COUNTS[1].swap(allocators, Relaxed));
    if before == i64::MIN {
        return;
    }
    let step = unknown - before;
    if step.abs() < STEP {
        return;
    }
    STEPS[row(&firsts)][usize::from(step < 0)].fetch_add(step, Relaxed);
    let mb = |b: i64| b as f64 / (1 << 20) as f64;
    tracing::warn!(
        "VRAM step (MUD_VRAM_STEPS): unknown {:+.0} MB in a second, now {:.0} MB (in use {:.0} MB); meanwhile: {} builder calls, \
         {psos_new} host pipelines made, {allocators_new} host list allocators made new{}{}",
        mb(step),
        mb(unknown),
        mb(used as i64),
        calls,
        if firsts.is_empty() { "" } else { "; " },
        firsts.join(", "),
    );
}

/// The steps for the VRAM owner line: empty with the switch off.
pub(crate) fn line() -> String {
    if !on() {
        return String::new();
    }
    let mb = |b: i64| b as f64 / (1 << 20) as f64;
    let s = STEPS.each_ref().map(|r| r.each_ref().map(|a| a.load(Relaxed)));
    format!(
        "; the unknown's steps (MUD_VRAM_STEPS): with replaced programs' first binds {:+.0}/{:+.0} MB, with host ray tracing's \
         first builder calls {:+.0}/{:+.0} MB, with neither {:+.0}/{:+.0} MB (up/down)",
        mb(s[0][0]),
        mb(s[0][1]),
        mb(s[1][0]),
        mb(s[1][1]),
        mb(s[2][0]),
        mb(s[2][1]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_go_by_what_came_with_them() {
        assert_eq!(row(&["replacement 02737aba304c298a first bound".into(), "host ray tracing's first rehydration".into()]), 0);
        assert_eq!(row(&["host ray tracing's first structure build".into()]), 1);
        assert_eq!(row(&[]), 2);
    }
}
