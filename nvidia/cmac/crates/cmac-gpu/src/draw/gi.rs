//! 2026-12-15: the probe and temporal GI shaders repeatedly load the same
//! six words before their first texture and constant reads. Send those words
//! once using five otherwise unused b0 constants. This keeps the ordinary
//! tables live and never caches a descriptor across dispatches.
//!
//! The entries correspond to skuza-oss/vodka v0.7.5 (GPL-3.0-or-later,
//! Whiskey direct bindings), 2dc364df5d3278b8, 34fb51b8a0312e82 and 940c2635dc1312f4
//! .cbvs/.tsrvs. The encoding here is CMAC's own, shared with gi_slots.hlsli.

use super::{Placed, Source, State};
use crate::shader_replace::Gi;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

const VALID: u32 = 1 << 31;

/// 2026-12-15: take the exact words used by the final t252 list. A shader
/// replacement may see a padded or shift-stripped copy, and a standing table
/// may have moved chunks. Never decode a fresh title record or read back GPU
/// memory. A stale placement must leave the original HLSL path active.
fn words<'a>(state: &'a State, p: &Placed, base: u32) -> Option<&'a [u32]> {
    placed_words(state, p, base, true)
}

/// 2026-12-16. The same final-list proof applies to graphics and compute
/// constants. Never look up a graphics table in compute state or vice versa.
fn placed_words<'a>(state: &'a State, p: &Placed, base: u32, compute: bool) -> Option<&'a [u32]> {
    if !p.offset.is_multiple_of(4) || p.offset.checked_mul(8)? != u64::from(base) {
        return None;
    }
    let slice = match p.source {
        Source::Own(first) => state.scratch.words.get(first..)?,
        Source::Kept(n) => state.own_tables.words(n),
        Source::Table(at) => {
            let built = state.built_ref_opt(compute, at)?;
            if !built.made || (built.chunk, built.offset, built.words.len()) != (p.chunk, p.offset, p.len) {
                return None;
            }
            &built.words
        }
    };
    slice.get(..p.len)
}

/// 2026-12-16. A fixed CBV in a translated shader can read its location
/// without an extra GPU load. A sentinel takes the old load path. Re-read
/// after table edits and reject ambiguous or no-longer-resident placements.
pub(super) fn forwarded(
    state: &State, compute: bool, made: &[(u8, u32)], slot: u8, entry: u32,
) -> Option<u32> {
    let (_, base) = *made.iter().find(|m| m.0 == slot)?;
    let mut same = state.scratch.starts.iter().filter(|p| p.slot == slot);
    let p = same.next()?;
    if p.chunk == 0 || same.next().is_some() {
        return None;
    }
    let val = *placed_words(state, p, base, compute)?.get(entry as usize)?;
    if val == u32::MAX {
        return None;
    }
    // A real draw binding, independent of successful shader preparation.
    static FIRST: [std::sync::Once; 2] = [const { std::sync::Once::new() }; 2];
    FIRST[usize::from(compute)].call_once(|| {
        tracing::info!(compute, slot, entry, "rev9 first forwarded constant location");
    });
    Some(val)
}

/// 2026-12-15: the host defines each view record in 32-byte units. The
/// constants keep all bits (including CONSTANTS_IN_HEAP). The depth, material,
/// mask and alternate depth or motion slots are ordinary indices only.
fn packed(state: &State, pass: Gi, data: &[u32; 8], limit: u32) -> Option<[u32; 5]> {
    let [a, b] = state.scratch.starts.as_slice() else { return None };
    let (a, b) = match (a.slot, b.slot) {
        (0, 1) => (a, b),
        (1, 0) => (b, a),
        _ => return None,
    };
    if a.chunk == 0 || a.chunk != b.chunk || !matches!(limit, 999_999 | 2_097_151) {
        return None;
    }
    let table = words(state, a, data[4])?;
    let local = words(state, b, data[5])?;
    let (main_entry, aux_entry) = match pass {
        Gi::Probe => (18, 94),
        Gi::Temporal => (28, 65),
        // 2026-12-15: the translucent tile pass has the same main CBV
        // as the ordinary probe pass. Its bent normal is at byte 3200.
        Gi::Translucent => (18, 100),
    };
    let main = *local.get(main_entry)?;
    let tile = *table.get(123)?;
    let depth = *table.get(86)?;
    let mask = *table.get(56)?;
    let material = *table.get(58)?;
    let aux = *table.get(aux_entry)?;
    // 2026-12-15: byte-offset constants use 28 payload bits. A different
    // high-bit encoding stays on the ordinary list path.
    let cbv = |word| word <= limit || word & !super::PACKED_SLOT_MASK == cmac_shader::emit::CONSTANTS_IN_HEAP;
    if !cbv(main) || !cbv(tile) || depth.max(mask).max(material).max(aux) > limit {
        return None;
    }
    // Both heaps fit in 21 bits. Split the mask across the otherwise
    // unused high bits of depth and material. Validity is separate.
    Some([main, tile, depth | ((mask & 0x7ff) << 21), material | ((mask >> 11) << 21), VALID | aux])
}

/// 2026-12-15: only a complete bind advertises the fast path. Keep both
/// table bases and the split group base in data[4..7] exactly as supplied.
fn fill(state: &State, pass: Gi, data: &mut [u32], limit: u32) -> bool {
    let Ok(data) = <&mut [u32; 8]>::try_from(data) else { return false };
    data[7] = 0;
    let Some([main, tile, depth, material, aux]) = packed(state, pass, data, limit) else { return false };
    data[..4].copy_from_slice(&[main, tile, depth, material]);
    data[7] = aux;
    true
}

// 2026-12-15: the trace separates successful binds from the safety path.
// In ordinary tests no global counter is touched and nothing is logged.
// 2026-12-15: count translucent binds separately to prove this exact pass
// is active on the tested route, including any failed layout checks.
static BINDS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

// 2026-12-17. Report the result to the recorder without changing how it binds.
pub(super) fn bind(state: &State, pass: Gi, data: &mut [u32]) -> bool {
    let hit = fill(state, pass, data, cmac_shader::emit::view_heap_limit());
    // 2026-12-15: log one real success per shader, even on an ordinary
    // trial drive. A PSO load by itself cannot prove a valid table bind.
    if hit {
        static FIRST: [std::sync::Once; 3] = [const { std::sync::Once::new() }; 3];
        FIRST[pass as usize].call_once(|| {
            if crate::rev8::compute() {
                tracing::info!(?pass, "rev8 first GI slot bind");
            } else {
                tracing::info!(temporal = pass == Gi::Temporal, "rev7 first GI slot bind");
            }
        });
    }
    if crate::rev5::trace() {
        let index = 2 * pass as usize + usize::from(!hit);
        BINDS[index].fetch_add(1, Relaxed);
    }
    hit
}

/// 2026-12-17. Distinguish a recorded dispatch from a successful shader
/// bind, a cached pipeline or a fallback. Report the first and one per
/// 300 calls per path, independently of the expensive tracing mode.
pub(super) fn recorded(pass: Gi, hit: bool, indirect: bool) {
    static DISPATCHES: [AtomicU64; 12] = [const { AtomicU64::new(0) }; 12];
    let index = 4 * pass as usize + 2 * usize::from(indirect) + usize::from(!hit);
    let count = DISPATCHES[index].fetch_add(1, Relaxed) + 1;
    if count == 1 || count.is_multiple_of(300) {
        tracing::info!(?pass, fast = hit, indirect, count, "NVIDIA GI dispatch recorded");
    }
}

pub(super) fn report() {
    if crate::rev7::gi() && crate::rev5::trace() {
        let [probe, probe_fallback, temporal, temporal_fallback, translucent, translucent_fallback] =
            BINDS.each_ref().map(|n| n.swap(0, Relaxed));
        tracing::info!(
            probe, probe_fallback, temporal, temporal_fallback, translucent, translucent_fallback,
            "NVIDIA GI slot binds in last 300 presents"
        );
    }
}

// 2026-12-15: use both kinds of final placement. The table in the
// persistent map stands across binds while the stage-local copy changes.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::At;

    // 2026-12-17. Rev 9's synthetic layout check passed while the actual
    // translator occupied b0[0..2]. Exercise both heap layouts with the
    // production pass mask, replacements and final binding code. Use an
    // isolated test process because the adapter selection is process-wide.
    #[test]
    #[ignore = "requires a local shader catalog, compiled GI variants and the NVIDIA trial environment"]
    fn recorded_gi_translation_replacement_and_binding() {
        use crate::pipeline::host::RecordedShaders;
        use crate::shader_replace;
        use cmac_shader::emit;

        assert!(crate::rev7::gi() && crate::rev8::compute());
        assert_eq!(emit::shader_opt(), 0xffff_fcff);
        emit::set_host_nvidia(true);
        emit::set_host_max_wave(32);
        shader_replace::open().unwrap();
        let dir = std::path::PathBuf::from(std::env::var_os("CMAC_CACHE_DIR").unwrap());
        let raw = std::fs::read(dir.join("pipelines/created-shaders.bin")).unwrap();
        let (mut catalog, _) = RecordedShaders::new(&raw);
        for limit in [999_999, 2_097_151] {
            crate::descriptor::translate_as_host(limit);
            for (hash, pass, expected, aux) in [
                ("2dc364df5d3278b8", Gi::Probe, 0x8000_0081, 111),
                ("940c2635dc1312f4", Gi::Translucent, 0x8000_0081, 333),
                ("34fb51b8a0312e82", Gi::Temporal, 0x8001_0023, 222),
            ] {
                let id = u64::from_str_radix(hash, 16).unwrap();
                let input = catalog.resolve("compute", id).expect("recorded GI shader");
                let mut host = input.with_container(emit::translate).unwrap().unwrap();
                assert_eq!(host.user_data_dwords(), 8);
                shader_replace::apply(hash, "compute", &mut host).expect("ordinary GI replacement");
                let (selected, dxil) = shader_replace::gi_variant(hash, &host, &host.dxil)
                    .unwrap_or_else(|| panic!("GI variant refused {hash}, heap {limit}, {:?}", host.user_data));
                assert_eq!(selected, pass);
                assert_ne!(dxil, host.dxil.as_slice());
                let (mut state, mut data) = fixture();
                let before = data;
                assert!(fill(&state, selected, &mut data, limit));
                assert_eq!(data[0], expected);
                assert_eq!(data[1], 0x8000_0004);
                assert_eq!(&data[4..7], &before[4..7]);
                assert_eq!(data[7], VALID | aux);
                // A later table edit must invalidate even a successful bind.
                state.scratch.words[3 + 86] = limit + 1;
                assert!(!fill(&state, selected, &mut data, limit));
                assert_eq!(data[7], 0);
            }
        }
    }

    fn fixture() -> (State, [u32; 8]) {
        let mut state = State::default();
        let at = At::Persistent(8);
        let built = state.built_mut(true, at);
        built.made = true;
        built.chunk = 77;
        built.offset = 640;
        built.words.resize(29, 0);
        built.words[18] = 0x8000_0081;
        built.words[28] = 0x8001_0023;
        state.scratch.words.resize(130, 0);
        let table = &mut state.scratch.words[3..];
        table[123] = 0x8000_0004;
        table[58] = 12;
        table[94] = 111;
        table[65] = 222;
        table[100] = 333;
        state.scratch.starts = vec![
            Placed { slot: 1, source: Source::Table(at), len: 29, chunk: 77, offset: 640 },
            Placed { slot: 0, source: Source::Own(3), len: 124, chunk: 77, offset: 32 },
        ];
        (state, [0, 0, 0, 0, 32 * 8, 640 * 8, 65_535, 0])
    }

    #[test]
    fn gi_slots_round_trip_both_heap_sizes_without_changing_split_dispatch() {
        let (mut state, mut data) = fixture();
        for limit in [999_999, 2_097_151] {
            for mask in [0, 1, 2047, 2048, limit - 1, limit] {
                state.scratch.words[3 + 86] = limit;
                state.scratch.words[3 + 56] = mask;
                for (pass, main, aux) in [
                    (Gi::Probe, 0x8000_0081, 111),
                    (Gi::Temporal, 0x8001_0023, 222),
                    (Gi::Translucent, 0x8000_0081, 333),
                ] {
                    let before = data;
                    assert!(fill(&state, pass, &mut data, limit));
                    // Decode as the HLSL programs do. Check high CBV bits,
                    // both halves of the tile mask and the largest legal slot.
                    assert_eq!(&data[4..7], &before[4..7]);
                    assert_eq!(&data[..2], &[main, 0x8000_0004]);
                    assert_eq!(data[2] & 0x1f_ffff, limit);
                    assert_eq!(data[3] & 0x1f_ffff, 12);
                    assert_eq!((data[2] >> 21) | ((data[3] >> 21) << 11), mask);
                    assert_eq!(data[7], VALID | aux);
                    state.scratch.starts.reverse();
                }
            }
        }
    }

    // 2026-12-16. A moved or edited list must never leave the old
    // slot in a root word. Cover both the transient and persistent forms.
    #[test]
    fn rev9_forwarding_checks_the_exact_slot_list_and_offset() {
        let (mut state, data) = fixture();
        let made = [(0, data[4]), (1, data[5])];
        assert_eq!(forwarded(&state, true, &made, 1, 18), Some(0x8000_0081));
        // 2026-12-16. Persistent tables are shared across stages. Slot
        // tables, in contrast, must be looked up on their own stage.
        assert_eq!(forwarded(&state, false, &made, 1, 18), Some(0x8000_0081));
        state.scratch.starts[0].source = Source::Table(At::Slot(1));
        assert_eq!(forwarded(&state, false, &made, 1, 18), None);
        state.scratch.starts[0].source = Source::Table(At::Persistent(8));
        assert_eq!(forwarded(&state, false, &made, 0, 123), Some(0x8000_0004));
        state.scratch.words[3 + 123] = 77;
        assert_eq!(forwarded(&state, true, &made, 0, 123), Some(77));
        assert_eq!(forwarded(&state, true, &made, 1, 29), None);
        assert_eq!(forwarded(&state, true, &[(1, 1632)], 1, 18), None);
        assert_eq!(forwarded(&state, true, &[], 1, 18), None);
        state.built_mut(true, At::Persistent(8)).made = false;
        assert_eq!(forwarded(&state, true, &made, 1, 18), None);
        state.scratch.starts[0].slot = 0;
        assert_eq!(forwarded(&state, true, &made, 0, 123), None);
    }

    #[test]
    fn gi_slots_never_reuse_an_old_bind_or_an_adjacent_tables_words() {
        let (mut state, mut data) = fixture();
        let bind = |s: &State, data: &mut [u32]| fill(s, Gi::Temporal, data, 999_999);
        assert!(bind(&state, &mut data));
        state.scratch.words[3 + 65] = 333;
        assert!(bind(&state, &mut data));
        assert_eq!(data[7], VALID | 333);
        for invalid in [1_000_000, 1 << 28, 1 << 31, u32::MAX] {
            state.scratch.words[3 + 65] = invalid;
            assert!(!bind(&state, &mut data));
            assert_eq!(data[7], 0);
        }
        state.scratch.words[3 + 65] = 1;
        state.scratch.words[3 + 123] = 0x9000_0000;
        assert!(!bind(&state, &mut data));
        state.scratch.words[3 + 123] = 9;
        assert!(!fill(&state, Gi::Temporal, &mut data, 0));
        state.scratch.starts[1].len = 123;
        assert!(!bind(&state, &mut data));
        state.scratch.starts[1].len = 124;
        state.scratch.starts[0].chunk += 1;
        assert!(!bind(&state, &mut data));
        state.scratch.starts[0].chunk -= 1;
        state.built_mut(true, At::Persistent(8)).offset += 4;
        assert!(!bind(&state, &mut data));
        state.built_mut(true, At::Persistent(8)).offset -= 4;
        assert!(!bind(&state, &mut data[..7]));
        data[4] += 32;
        assert!(!bind(&state, &mut data));
        data[4] -= 32;
        assert!(bind(&state, &mut data));
        state.scratch.starts[0].slot = 0;
        assert!(!bind(&state, &mut data));
        assert_eq!(data[7], 0);
    }
}
