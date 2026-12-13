//! `MUD_INDEX_PROBE=<index>[,<index>...]` (diagnostics, off unless set;
//! 2026-12-11): which programs make views from the view heap indices named,
//! by an index they compute (from a record or a constant), which no table
//! tells: the 1x1 zero cube at slot 46 that leaves the shade black is read
//! only so (`MUD_DEFAULT_READERS` found no table that holds it).
//!
//! The translator (`mudskipper_shader::emit`'s `index_probe_slots`) has each
//! such program write the first 32 bits of its hash, where it makes a view
//! from a watched index, into a buffer of ours bound as the root UAV
//! `u<SLOT_PROBE>` ([`buffer`]), at a place that says which index
//! (`probe_place`). Once a second ([`read`]) the buffer's places are read,
//! each new pair of index and program is said with the program's name, and
//! the places are cleared.

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use mudskipper_shader::emit::{LOOP_PROBE_SLOT, PROBE_DWORDS, PROBE_SLOTS, index_probe_slots, loop_probe_on};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

/// The buffer: the resource, its mapping, its address on the card.
struct Probe {
    _buffer: ID3D12Resource,
    // (Read back in diagnostics builds only.)
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    data: usize,
    gpu: u64,
}

// SAFETY: the mapping is a pointer into a persistently mapped upload heap
// of ours, read and written with volatile accesses only.
unsafe impl Send for Probe {}
// SAFETY: as above.
unsafe impl Sync for Probe {}

fn probe() -> Option<&'static Probe> {
    static PROBE: OnceLock<Option<Probe>> = OnceLock::new();
    PROBE
        .get_or_init(|| {
            let host = crate::host::host()?;
            let (buffer, data) = host.shared_buffer(u64::from(PROBE_DWORDS) * 4)?;
            crate::host::name(&buffer, || "heap index probe (MUD_INDEX_PROBE)".into());
            // SAFETY: a fresh mapping of at least that many bytes.
            unsafe { std::ptr::write_bytes(data, 0, PROBE_DWORDS as usize * 4) };
            // SAFETY: a live buffer.
            let gpu = unsafe { buffer.GetGPUVirtualAddress() };
            tracing::warn!(indices = ?index_probe_slots(), "heap index probe: programs that make views from these heap indices are named (MUD_INDEX_PROBE)");
            Some(Probe { _buffer: buffer, data: data as usize, gpu })
        })
        .as_ref()
}

/// Whether programs write to the buffer: watched indices (`MUD_INDEX_PROBE`), or
/// loops' limits noted (`MUD_LOOP_PROBE`, 2026-12-12: the translator's place
/// [`LOOP_PROBE_SLOT`] of each program, written where a lane reached a loop's
/// limit, `mudskipper_shader::emit::LoopLimits`).
fn on() -> bool {
    !index_probe_slots().is_empty() || loop_probe_on()
}

/// The programs bound since the start, by the first 32 bits of their hash:
/// their names.
static NAMES: Mutex<BTreeMap<u32, String>> = Mutex::new(BTreeMap::new());

/// The first 32 bits of a program's hash (its first 8 hex digits), as the
/// translator writes them.
pub(crate) fn id_of(hash: &str) -> Option<u32> {
    u32::from_str_radix(hash.get(..8)?, 16).ok().map(|id| id.max(1))
}

/// The probe buffer's card address for a draw or dispatch of the program
/// with `hash` (named by `name`) whose translation writes to it; `None`
/// while the probe is off or its buffer could not be made.
pub(crate) fn buffer(hash: &str, name: impl FnOnce() -> String) -> Option<u64> {
    if !on() {
        return None;
    }
    let p = probe()?;
    if let Some(id) = id_of(hash) {
        let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
        names.entry(id).or_insert_with(|| format!("{} {hash}", name()));
    }
    Some(p.gpu)
}

/// What the buffer holds at its places (1 and up): the place, the program.
/// Cleared once read.
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
fn take(p: &Probe) -> Vec<(u32, u32)> {
    let mut found = Vec::new();
    for i in 1..PROBE_DWORDS as usize {
        // SAFETY: inside the mapping; the card may be writing: a value
        // missed now is written again by the next draw that makes it.
        let at = unsafe { (p.data as *mut u32).add(i) };
        // SAFETY: as above.
        let id = unsafe { at.read_volatile() };
        if id != 0 {
            found.push((i as u32, id));
            // SAFETY: as above.
            unsafe { at.write_volatile(0) };
        }
    }
    found
}

/// The watched index a place stands for. Pure.
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) fn index_of(place: u32, slots: &[u32]) -> Option<u32> {
    let n = place.checked_sub(1)? % PROBE_SLOTS;
    slots.get(n as usize).copied()
}

/// Once a second at a present: the programs that made views from watched
/// indices since the last look, each pair of index and program said once.
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) fn read() {
    let slots = index_probe_slots();
    if !on() {
        return;
    }
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let ms = crate::host::now_ms();
    let was = LAST.load(std::sync::atomic::Ordering::Relaxed);
    if ms.saturating_sub(was) < 1000
        || LAST.compare_exchange(was, ms, std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed).is_err()
    {
        return;
    }
    let Some(p) = probe() else { return };
    static SAID: Mutex<std::collections::BTreeSet<(u32, u32)>> = Mutex::new(std::collections::BTreeSet::new());
    let found = take(p);
    if found.is_empty() {
        return;
    }
    let names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    for (place, id) in found {
        // (`MUD_LOOP_PROBE`: a lane of the program reached a loop's limit.)
        if is_loop_place(place, loop_probe_on()) {
            if said.len() >= 1024 || !said.insert((u32::MAX, id)) {
                continue;
            }
            let program = names.get(&id).cloned().unwrap_or_else(|| format!("(unnamed {id:08x})"));
            let limits = format!("{:?}", mudskipper_shader::emit::loop_limits());
            tracing::warn!(program = %program, limits, "loop probe: a lane of a program reached a loop's limit, which cut the loop short where the console runs it on (MUD_LOOP_PROBE; MUD_LOOP_LIMITS)");
            continue;
        }
        let Some(index) = index_of(place, slots) else { continue };
        if said.len() >= 1024 || !said.insert((index, id)) {
            continue;
        }
        let program = names.get(&id).cloned().unwrap_or_else(|| format!("(unnamed {id:08x})"));
        tracing::warn!(index, program = %program, "heap index probe: a program made a view from a watched heap index (MUD_INDEX_PROBE)");
    }
}

/// Whether `place` is a program's loop place ([`LOOP_PROBE_SLOT`]) while the loop probe is
/// `on`. Pure.
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
fn is_loop_place(place: u32, on: bool) -> bool {
    on && place.checked_sub(1).is_some_and(|p| p % PROBE_SLOTS == LOOP_PROBE_SLOT)
}

#[cfg(test)]
mod tests {
    use super::*;

    // `MUD_LOOP_PROBE` (2026-12-12): the translator's loop place reads back as one, and
    // a watched index's place does not.
    #[test]
    fn loop_places_read_back_as_the_translator_writes_them() {
        use mudskipper_shader::emit::probe_place;
        let id = id_of("9f3a12bc55aa0011").unwrap();
        assert!(is_loop_place(probe_place(id, LOOP_PROBE_SLOT), true));
        assert!(!is_loop_place(probe_place(id, LOOP_PROBE_SLOT), false));
        assert!(!is_loop_place(probe_place(id, 0), true));
        assert!(!is_loop_place(0, true));
    }

    #[test]
    fn places_and_ids_read_back_as_the_translator_writes_them() {
        use mudskipper_shader::emit::probe_place;
        let slots = [46, 47, 51];
        let id = id_of("9f3a12bc55aa0011").unwrap();
        assert_eq!(id, 0x9f3a_12bc);
        for (n, &slot) in slots.iter().enumerate() {
            assert_eq!(index_of(probe_place(id, n as u32), &slots), Some(slot));
        }
        assert_eq!(index_of(0, &slots), None);
        assert_eq!(id_of("0000000012345678"), Some(1));
        assert_eq!(id_of("xyz"), None);
    }

    /// The probe's root UAV is no other's in the same space: at u252 it met
    /// host ray tracing's counters, and the replacements' root signatures
    /// were refused (the walkers then ran unreplaced and hung the card).
    #[test]
    fn the_probe_slot_is_no_other_root_uav() {
        use crate::rt::replace::{SLOT_INSTANCES, SLOT_POOL, SLOT_RT_COUNTS};
        use mudskipper_shader::emit::{SLOT_FAULTS, SLOT_PROBE};
        let taken = [SLOT_FAULTS, SLOT_RT_COUNTS, SLOT_POOL, SLOT_INSTANCES, SLOT_INSTANCES + 1, SLOT_INSTANCES + 2, SLOT_INSTANCES + 3];
        assert!(!taken.contains(&SLOT_PROBE), "u{SLOT_PROBE} is taken");
    }
}
