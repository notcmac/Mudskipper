//! `LARP_SMALL_CPU=1` (off unless set): fewer workers on a processor of
//! fewer than eight physical cores.
//!
//! The master plan's S3.4 ("fewer pipeline and subrender workers on CPUs
//! under 8 cores"), added 2026-12-06 with Mudskipper's twin `MUD_SMALL_CPU`
//! (`mudskipper-gpu` `pipeline\make.rs` `small_cpu`). Larp counts its
//! pipeline workers from the logical processors (three quarters, 2 to 24) and
//! gives the title every recording thread it has a table for: on six cores
//! and twelve threads, nine compiles at once beside the title's fourteen
//! threads, and three recording threads more. With the switch, on such a
//! processor:
//! - at most one pipeline worker a core, at least two, never more than
//!   without it ([`fewer`]);
//! - the title keeps its own recording threads (`apps\larp` `subrender.rs`),
//!   as Mudskipper's `MUD_RECORD_THREADS=auto` does under twenty logical
//!   processors.
//!
//! Nothing changes on eight cores or more, or where the cores are not known.

use std::sync::OnceLock;

/// The physical cores of group 0 (`None`: not known).
fn physical_cores() -> Option<usize> {
    use windows_sys::Win32::System::SystemInformation::{GetLogicalProcessorInformationEx, RelationProcessorCore};
    /// `RelationProcessorCore`, as an entry's first word holds it.
    const CORE: u32 = 0;
    let mut bytes = 0u32;
    // SAFETY: a size query, then the call into a buffer of that size.
    unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, std::ptr::null_mut(), &mut bytes) };
    let mut buffer = vec![0u64; (bytes as usize).div_ceil(8).max(1)];
    // SAFETY: as above; the buffer holds `bytes` bytes, aligned for the entries.
    let ok = unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, buffer.as_mut_ptr().cast(), &mut bytes) };
    if ok == 0 {
        return None;
    }
    let raw: Vec<u8> = buffer.iter().flat_map(|w| w.to_le_bytes()).take(bytes as usize).collect();
    let word = |at: usize| u32::from_le_bytes([raw[at], raw[at + 1], raw[at + 2], raw[at + 3]]);
    // Each entry: its relationship, then its own size.
    let (mut at, mut cores) = (0usize, 0usize);
    while at + 8 <= raw.len() {
        let size = word(at + 4) as usize;
        if size < 8 {
            break;
        }
        cores += usize::from(word(at) == CORE);
        at += size;
    }
    (cores > 0).then_some(cores)
}

/// The physical cores, with `LARP_SMALL_CPU=1` and fewer than eight of them
/// (`None`: nothing changes). Read once, said once.
pub fn cores_if_small() -> Option<usize> {
    static SMALL: OnceLock<Option<usize>> = OnceLock::new();
    *SMALL.get_or_init(|| {
        if !std::env::var_os("LARP_SMALL_CPU").is_some_and(|v| v == "1") {
            return None;
        }
        let cores = physical_cores().filter(|&cores| cores < 8);
        tracing::info!(
            cores,
            "LARP_SMALL_CPU=1: {}",
            if cores.is_some() {
                "at most one pipeline worker a core, and the title's own recording threads"
            } else {
                "eight cores or more (or not known); nothing changes"
            }
        );
        cores
    })
}

/// `usual` pipeline workers with [`cores_if_small`].
pub(crate) fn fewer(usual: usize) -> usize {
    fewer_of(usual, cores_if_small())
}

/// `usual` workers on a processor of `small` cores (`None`: not small, or
/// the switch off): one a core, at least two, never more than `usual`.
fn fewer_of(usual: usize, small: Option<usize>) -> usize {
    small.map_or(usual, |cores| usual.min(cores.max(2)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_processor_gets_one_worker_a_core_and_never_more() {
        // Six cores, twelve threads: nine (three quarters) become six.
        assert_eq!(fewer_of(9, Some(6)), 6);
        // Four cores, eight threads: six become four; four threads: three stay.
        assert_eq!(fewer_of(6, Some(4)), 4);
        assert_eq!(fewer_of(3, Some(4)), 3);
        // At least two; the small-card four stay four on six cores.
        assert_eq!(fewer_of(9, Some(1)), 2);
        assert_eq!(fewer_of(4, Some(6)), 4);
        // Not small, or the switch off: as before.
        assert_eq!(fewer_of(24, None), 24);
        // This processor answers.
        assert!(physical_cores().is_some_and(|c| c >= 1 && c <= std::thread::available_parallelism().map_or(usize::MAX, |n| n.get())));
    }
}
