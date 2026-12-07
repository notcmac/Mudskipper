//! Heap indices read as one value for the wave (`MUD_HEAP_FIRST_LANE`, plan
//! item H1). Ported from cnf-amd (`larp_shader::emit::lower::heap_first_lane`
//! and `Shader::heap_handle`, GPL-3.0-or-later).
//!
//! AMD's Windows driver for RDNA 2 (amdxc64, GFX10.3) makes a wrong address
//! from `createHandleFromHeap` when the index is loaded per lane inside a
//! pixel program's divergent code. The card then faults inside the view
//! heap's range although the index is clamped: a page fault outside every
//! resource, and the device is lost seconds into the world. cnf-amd found
//! and measured it on an RX 6750 XT. Read as one value for the wave
//! (`WaveReadLaneFirst`), the index is a scalar there and the fault goes.
//!
//! By D3D12's rules an index without the non-uniform mark is the same in
//! every lane, so reading the first lane's changes no result where the
//! rules hold. It is on by itself only on an AMD card whose driver reports
//! no byte-offset views (`D3D12_OPTIONS22`): every RDNA 2 card that lost the
//! device did, and no RDNA 3 or 4 card does. So it is off on an RX 7900 XTX
//! and on every NVIDIA card. `MUD_HEAP_FIRST_LANE=1` turns it on anywhere,
//! `0` off anywhere. A translation made with it has a cache key of its own
//! ([`key`]); with it off the key is as before.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static HOST_WANTS: AtomicBool = AtomicBool::new(false);

/// Tells the translator whether the host looks like AMD RDNA 2 under
/// Windows: an AMD card whose driver reports no byte-offset views.
pub fn set_host_no_byte_views(on: bool) {
    HOST_WANTS.store(on, Relaxed);
}

/// The switch's word: `Some(true)` for `1`, `Some(false)` for `0`, `None`
/// otherwise (the host decides). Pure, for testing.
fn switch(value: Option<&str>) -> Option<bool> {
    match value.map(str::trim) {
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => None,
    }
}

/// Whether an index without the non-uniform mark is read as one value for
/// the wave before its handle is made.
pub fn heap_first_lane() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_ON.get() {
        return on;
    }
    switch(std::env::var("MUD_HEAP_FIRST_LANE").ok().as_deref()).unwrap_or_else(|| HOST_WANTS.load(Relaxed))
}

#[cfg(test)]
thread_local! {
    /// A test's choice for [`heap_first_lane`], for its thread only.
    pub(super) static TEST_ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// For the translation cache's key: `Some` only when it is on, so a key
/// made without it stays as it was.
pub fn key() -> Option<&'static str> {
    heap_first_lane().then_some("MUD_HEAP_FIRST_LANE=1")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_overrides_the_host() {
        assert_eq!(switch(Some("1")), Some(true));
        assert_eq!(switch(Some(" 0 ")), Some(false));
        assert_eq!(switch(Some("yes")), None);
        assert_eq!(switch(None), None);
    }

    #[test]
    fn the_key_is_unchanged_while_off() {
        TEST_ON.set(Some(false));
        assert_eq!(key(), None);
        TEST_ON.set(Some(true));
        assert_eq!(key(), Some("MUD_HEAP_FIRST_LANE=1"));
        TEST_ON.set(None);
    }
}
