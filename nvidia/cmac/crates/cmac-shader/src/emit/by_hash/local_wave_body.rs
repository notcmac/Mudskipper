// cmac-key:sibling-begin
//! 2026-12-22. "Local wave body": three shadow mask programs whose sampling body each half of a
//! console wave runs for itself on a host of 32-lane waves, where the halves exchanged every lane
//! mask and lane read through LDS between two group barriers. From vodka v0.9.0 (skuza-oss/vodka,
//! GPL-3.0-or-later), 599d6c4, `crates/larp-shader/src/emit/by_hash/local_wave_body.rs`, after
//! motixo's PR #1850 by way of recompdev/tequila 49973e7 (GPL-3.0). The lowering's part is
//! `emit/lower/local_wave_body.rs`.
//!
//! vodka's words: "Only the shadow sampling body is wave-local. Mirror the uniform spills into
//! lanes 0 and 1 of each half. The reductions and atomics after the join still need both halves of
//! the console wave."
//!
//! On, as in vodka, unless the layer says otherwise ([`set_local_wave_body`]). It is kept out of
//! the key all translations share (the marker lines), and in the three programs' own ([`feed`]).
use super::Feed;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// The program's container hash, and the bytes `from..to` of its console code that are the body.
pub(in crate::emit) const LOCAL_WAVE_BODY: [(u64, usize, usize); 3] = [
    (0x0a5e_cfee_6b79_e13b, 0x1138, 0x7040), // CS_GenerateShadowMasks_HairOnly
    (0xbc76_c37f_9fa3_672b, 0x1108, 0x7010), // CS_GenerateShadowMasks
    (0x12b0_005a_30bc_18a9, 0x12a0, 0x6fb0), // CS_GenerateShadowMasks_Raytraced
];

const LOCAL_WAVE_BODY_TAG: u64 = 0x4c57_424f_4459_0001;

static ON: AtomicBool = AtomicBool::new(true);

thread_local! {
    static FORCED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether translations from here on have it. To be said before any program is translated.
pub fn set_local_wave_body(on: bool) {
    ON.store(on, Relaxed);
}

/// Whether the three programs' bodies are lowered so on a host of 32-lane waves.
pub fn local_wave_body() -> bool {
    FORCED.get().unwrap_or_else(|| ON.load(Relaxed))
}

/// Runs `f` with this thread's translations so (`on`) or not, whatever the layer said.
pub fn with_local_wave_body<R>(on: bool, f: impl FnOnce() -> R) -> R {
    crate::scope::with_cell(&FORCED, Some(on), f)
}

/// The body of the program `hash` on this host, where it applies.
pub(in crate::emit) fn body(hash: u64) -> Option<(usize, usize)> {
    let &(_, from, to) = LOCAL_WAVE_BODY.iter().find(|e| e.0 == hash)?;
    (crate::emit::host_uses_wave32() && local_wave_body()).then_some((from, to))
}

/// The part of the three programs' key while they have it; nothing otherwise.
pub(super) fn feed(hash: u64, f: &mut Feed) -> bool {
    let Some((from, to)) = body(hash) else { return false };
    f.u64(LOCAL_WAVE_BODY_TAG);
    f.usize(from);
    f.usize(to);
    // 2026-12-23 (plan §2.1, Q3): its own code, not all the sibling code, so an AMD-only sibling
    // edit leaves these programs' keys on an NVIDIA card.
    f.bytes(crate::feature_code(crate::Feature::LocalWaveBody));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::by_hash::{Rule, rule_of};

    #[test]
    fn the_bodies_are_three_wave_wide_programs_and_only_they_have_a_key() {
        let key = |h| {
            let mut f = Feed(blake3::Hasher::new());
            feed(h, &mut f).then(|| f.0.finalize())
        };
        for (h, from, to) in LOCAL_WAVE_BODY {
            assert_eq!(rule_of(h), Some(Rule::WaveWide));
            assert!(from < to && from % 4 == 0 && to % 4 == 0);
            assert!(with_local_wave_body(false, || body(h).is_none() && key(h).is_none()));
            // (vodka's `shadow_bodies_only_apply_on_wave32`: a host of 32-lane waves alone.)
            with_local_wave_body(true, || {
                let on = crate::emit::host_uses_wave32();
                assert_eq!(body(h), on.then_some((from, to)));
                assert_eq!(key(h).is_some(), on);
                assert!(body(h ^ 1).is_none() && key(h ^ 1).is_none());
            });
        }
    }
}
// cmac-key:sibling-end
