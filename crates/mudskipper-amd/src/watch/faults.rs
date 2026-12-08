//! A counter for every fidelity and stability rule of the new engine. A gate
//! needs each at zero; the line goes into the log each second and into the
//! frame log's summary.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The rules, one counter each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Fault {
    /// A slot was made to show a texture whose upload had not run on the card.
    ShownBeforeUpload,
    /// A slot was emptied while a list in flight could still read it.
    EmptiedWhileRead,
    /// A draw or dispatch was not run (no pipeline, or any other reason).
    DrawDropped,
    /// Something read title memory that was not there (unmapped, uncommitted).
    ReadUnmapped,
    /// Video memory went over its line, or spilled into the PC's memory.
    MemoryOver,
    /// The card failed or refused something it should not have.
    DeviceError,
    /// A queue's wait nothing met was run anyway at a present (a deadlock on
    /// the console too, so this should stay at zero).
    WaitForced,
    /// A shader the translator refused (its pipelines cannot be made).
    ShaderRefused,
    /// A pipeline the host refused or that could not be made.
    PipelineRefused,
}

/// Every rule, in the order of [`NAMES`].
pub(crate) const ALL: [Fault; 9] = [
    Fault::ShownBeforeUpload,
    Fault::EmptiedWhileRead,
    Fault::DrawDropped,
    Fault::ReadUnmapped,
    Fault::MemoryOver,
    Fault::DeviceError,
    Fault::WaitForced,
    Fault::ShaderRefused,
    Fault::PipelineRefused,
];

/// The names in the log.
pub(crate) const NAMES: [&str; 9] = [
    "shown before upload",
    "emptied while read",
    "draws dropped",
    "unmapped reads",
    "memory over the line",
    "device errors",
    "waits forced",
    "shaders refused",
    "pipelines refused",
];

static COUNTS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

/// One of `fault`.
pub(crate) fn note(fault: Fault) {
    add(fault, 1);
}

/// `n` of `fault`.
pub(crate) fn add(fault: Fault, n: u64) {
    COUNTS[fault as usize].fetch_add(n, Relaxed);
}

/// How many of `fault` since the start.
pub(crate) fn count(fault: Fault) -> u64 {
    COUNTS[fault as usize].load(Relaxed)
}

/// The line: every rule's count since the start, and whether all are zero.
pub(crate) fn line() -> String {
    let parts: Vec<String> = ALL.iter().map(|&f| format!("{} {}", NAMES[f as usize], count(f))).collect();
    let clean = ALL.iter().all(|&f| count(f) == 0);
    format!("FAULTS {} ({})", parts.join(" · "), if clean { "all zero" } else { "NOT ZERO" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_rule_has_a_name_and_a_place() {
        for (i, f) in ALL.iter().enumerate() {
            assert_eq!(*f as usize, i);
        }
        assert_eq!(ALL.len(), NAMES.len());
        let before = count(Fault::ReadUnmapped);
        add(Fault::ReadUnmapped, 2);
        assert_eq!(count(Fault::ReadUnmapped), before + 2);
        assert!(line().contains("NOT ZERO"));
    }
}
