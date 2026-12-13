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
    // The switch read once (called at each heap index a translation makes);
    // the host's word stays live (`set_host_no_byte_views`).
    static ASKED: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    ASKED
        .get_or_init(|| switch(std::env::var("MUD_HEAP_FIRST_LANE").ok().as_deref()))
        .unwrap_or_else(|| HOST_WANTS.load(Relaxed))
}

#[cfg(test)]
thread_local! {
    /// A test's choice for [`heap_first_lane`], for its thread only.
    pub(super) static TEST_ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether the first-lane read is kept to pixel programs
/// (`MUD_HEAP_FIRST_LANE_PIXEL`, on unless `0`). Ported from larp-amd
/// 5d7f95f (2026-12-07): in compute programs the first thread's index went
/// to every thread, and RX 6000 cards crashed with damage effects and in
/// cutscenes (larp-amd #13; probably the green water and lights). The
/// driver fault [`heap_first_lane`] works around was only ever seen in
/// pixel programs.
pub fn pixel_only() -> bool {
    #[cfg(test)]
    if let Some(all) = TEST_ALL_STAGES.get() {
        return !all;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_HEAP_FIRST_LANE_PIXEL").is_none_or(|v| v != "0"))
}

#[cfg(test)]
thread_local! {
    /// A test's choice against [`pixel_only`], for its thread only.
    pub(super) static TEST_ALL_STAGES: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether a program of this kind (`pixel`) reads its uniform heap indices
/// as one value for the wave.
pub fn first_lane_in(pixel: bool) -> bool {
    heap_first_lane() && (pixel || !pixel_only())
}

/// For the translation cache's key: `Some` only when it is on, so a key
/// made without it stays as it was.
pub fn key() -> Option<&'static str> {
    heap_first_lane().then_some(if pixel_only() { "MUD_HEAP_FIRST_LANE=1;pixel" } else { "MUD_HEAP_FIRST_LANE=1" })
}

// ------------------------------------------------- non-uniform heap indices

/// Compute programs whose every non-constant heap index is marked non-uniform
/// (`NonUniformResourceIndex`), by the 16-hex-digit hash the logs name them by
/// (`MUD_HEAP_NONUNIFORM`). Ported from larp-amd 39da78c (2026-12-07).
///
/// In 3e28ebd6128bd351 (the first-cutscene and damage-effect crash, larp-amd
/// #13) the lanes of one wave can hold different heap indices without the
/// mark: a scalar joined behind a per-lane branch, the slot index in some
/// lanes and 0 in the others. Read from one lane, the wave samples a slot
/// that holds another kind of view and RDNA 2 faults outside every resource.
/// Marked, an RX 6650 XT ran it without the fault. On by default on RDNA 2
/// hosts ([`set_host_no_byte_views`]) with that one program: marking every
/// index of non-pixel programs made amdxc64 crash on an RX 7800 XT, so it
/// stays a short list. 3e7c51f5a390d0f0 (indirect light) is opt-in.
///
/// `MUD_HEAP_NONUNIFORM`: unset, empty or `default` the host's default;
/// `on`/`1` the default list on any host; `off`/`0`/`none` none; or hashes of
/// 16 hex digits (`0x` allowed) by commas, which replace the list (`default`
/// among them adds the default list). A value with none of these keeps the
/// default.
const RDNA2_NONUNIFORM: &[u64] = &[0x3e28_ebd6_128b_d351];

/// [`RDNA2_NONUNIFORM`] as `MUD_HEAP_NONUNIFORM` and the host make it.
pub fn heap_nonuniform_programs() -> Vec<u64> {
    nonuniform_programs().to_vec()
}

/// [`heap_nonuniform_programs`] without a copy: the switch read once, a list
/// for each word of the host's (which stays live), as [`nonuniform_here`]
/// asks at each heap index a translation makes.
fn nonuniform_programs() -> &'static [u64] {
    static LISTS: [std::sync::OnceLock<Vec<u64>>; 2] = [const { std::sync::OnceLock::new() }; 2];
    let wants = HOST_WANTS.load(Relaxed);
    LISTS[usize::from(wants)].get_or_init(|| {
        let host = if wants { RDNA2_NONUNIFORM.to_vec() } else { Vec::new() };
        parse_nonuniform(&std::env::var("MUD_HEAP_NONUNIFORM").unwrap_or_default(), host, RDNA2_NONUNIFORM)
    })
}

/// [`heap_nonuniform_programs`] of `value`, with `host` the host's default
/// list and `forced` the list `on` gives.
fn parse_nonuniform(value: &str, host: Vec<u64>, forced: &[u64]) -> Vec<u64> {
    let value = value.trim().to_ascii_lowercase();
    match value.as_str() {
        "" | "default" => host,
        "off" | "0" | "none" | "false" | "no" => Vec::new(),
        "on" | "1" | "true" | "yes" => forced.to_vec(),
        list => {
            let mut programs = Vec::new();
            let mut understood = false;
            for token in list.split(',').map(str::trim) {
                if token == "default" {
                    programs.extend(host.iter().copied());
                    understood = true;
                    continue;
                }
                let digits = token.strip_prefix("0x").unwrap_or(token);
                if digits.len() == 16
                    && let Ok(h) = u64::from_str_radix(digits, 16)
                {
                    programs.push(h);
                    understood = true;
                }
            }
            if understood { programs } else { host }
        }
    }
}

/// For the translation cache's key: the programs marked, `None` when none
/// are (a key made without it stays as it was).
pub fn heap_nonuniform_key() -> Option<String> {
    let mut list = heap_nonuniform_programs();
    list.sort_unstable();
    list.dedup();
    (!list.is_empty()).then(|| list.iter().map(|h| format!("{h:016x}")).collect::<Vec<_>>().join(","))
}

thread_local! {
    /// The hash of the program [`super::translate`] translates on this
    /// thread (the first 8 bytes of its container's BLAKE3, big-endian, as
    /// the logs name it); 0 outside.
    static CURRENT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Runs `f` with `container`'s program as the one being translated.
pub(super) fn translating<T>(container: &[u8], f: impl FnOnce() -> T) -> T {
    let bytes = blake3::hash(container);
    let hash = u64::from_be_bytes(bytes.as_bytes()[..8].try_into().expect("8 bytes"));
    let before = CURRENT.replace(hash);
    let out = f();
    CURRENT.set(before);
    out
}

/// Whether the program being translated is one of [`heap_nonuniform_programs`].
pub(super) fn nonuniform_here() -> bool {
    let hash = CURRENT.get();
    hash != 0 && nonuniform_programs().contains(&hash)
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
        assert_eq!(key(), Some("MUD_HEAP_FIRST_LANE=1;pixel"));
        TEST_ALL_STAGES.set(Some(true));
        assert_eq!(key(), Some("MUD_HEAP_FIRST_LANE=1"));
        TEST_ALL_STAGES.set(None);
        TEST_ON.set(None);
    }

    #[test]
    fn compute_programs_keep_their_own_index_unless_asked() {
        TEST_ON.set(Some(true));
        assert!(first_lane_in(true));
        assert!(!first_lane_in(false));
        TEST_ALL_STAGES.set(Some(true));
        assert!(first_lane_in(false));
        TEST_ALL_STAGES.set(None);
        TEST_ON.set(Some(false));
        assert!(!first_lane_in(true));
        TEST_ON.set(None);
    }

    const A: u64 = 0x3e28_ebd6_128b_d351;
    const B: u64 = 0x3e7c_51f5_a390_d0f0;

    #[test]
    fn nonuniform_default_and_off() {
        assert_eq!(parse_nonuniform("", vec![A], &[A]), vec![A]);
        assert_eq!(parse_nonuniform(" Default ", vec![A], &[A]), vec![A]);
        assert!(parse_nonuniform("", vec![], &[A]).is_empty());
        for off in ["off", "0", "NONE", "false", "no"] {
            assert!(parse_nonuniform(off, vec![A], &[A]).is_empty(), "{off}");
        }
        for on in ["on", "1", "TRUE", "yes"] {
            assert_eq!(parse_nonuniform(on, vec![], &[A]), vec![A], "{on}");
        }
    }

    #[test]
    fn nonuniform_lists_and_junk() {
        assert_eq!(parse_nonuniform("3e28ebd6128bd351,3e7c51f5a390d0f0", vec![A], &[A]), vec![A, B]);
        assert_eq!(parse_nonuniform("0x3E7C51F5A390D0F0", vec![A], &[A]), vec![B]);
        assert_eq!(parse_nonuniform("default, 3e7c51f5a390d0f0", vec![A], &[A]), vec![A, B]);
        // Nothing understood: the host's default stays.
        assert_eq!(parse_nonuniform("compute", vec![A], &[A]), vec![A]);
        assert_eq!(parse_nonuniform("3e28ebd6", vec![A], &[A]), vec![A]);
    }

    #[test]
    fn the_program_translated_is_known_by_its_hash() {
        assert!(!nonuniform_here());
        let hash = translating(b"container", || CURRENT.get());
        let want = u64::from_be_bytes(blake3::hash(b"container").as_bytes()[..8].try_into().unwrap());
        assert_eq!(hash, want);
        assert_eq!(CURRENT.get(), 0);
    }
}
