//! The next plan's lows-8 (2026-12-27, PLAN.md 4a): one cache-key move per release. What moves
//! the AMD keys a player's card takes by default, pinned by `tests/overhaul_stock/release.in`.
//!
//! Kept out of `overhaul.rs` on purpose: that file is the overhaul's code ([`super::overhaul::FILES`],
//! [`crate::overhaul_code`]) and keys every armed program, so a helper that changes no translation
//! would move those keys. This file is in [`crate::amd_speed_sources`] (no key).

use super::overhaul::{key_of, transforms_for, DEFAULT_ARMED};
use super::overhaul::{parse_xr2_scalar, runnable, transforms_with, xr2_row, Xr2Scalar, HAND, LIST_COPY, XR2_SCALAR};

/// What moves the AMD keys a player's card takes by default: the default list ([`DEFAULT_ARMED`]),
/// each listed program's transforms and the overhaul's code; `None` while nothing is armed by
/// default (no default key moves). Every rung that ships in a release lands before the pin, so the
/// release moves the keys once. (2026-12-29, waste hunt defaults on for amd: on an AMD RDNA 3 card
/// also the programs `CMAC_AMD_XR2_SCALAR`'s default arms past the list, with the rows it gives
/// them, and the hand transforms on by default, `CMAC_AMD_XR2_LIST_FOLD`'s [`LIST_COPY`], each
/// program's key as the translator makes it unset: [`default_move_rdna3_with`].)
pub fn default_move() -> Option<[u8; 32]> {
    let xr2 = parse_xr2_scalar(super::default_value_for(XR2_SCALAR, true, true));
    let hand: Vec<&'static str> =
        HAND.iter().filter(|(_, switch)| super::default_asked(switch, true)).map(|(t, _)| *t).collect();
    default_move_rdna3_with(DEFAULT_ARMED, &xr2, &hand, crate::overhaul_code())
}

/// [`default_move`] with `armed` as the default list and `code` as the overhaul's code, with no
/// widening and no hand transform (pure).
pub fn default_move_with(armed: &[u64], code: &[u8; 32]) -> Option<[u8; 32]> {
    default_move_rdna3_with(armed, &Xr2Scalar::Off, &[], code)
}

/// [`default_move`] (pure): `armed` the default list, `xr2` the widening's default (its programs
/// past the list, a program with a table row keeping its row), `hand` the hand transforms on by
/// default (after each row, as `overhaul::transforms_now` puts them, then [`runnable`]), `code` the
/// overhaul's code. With `xr2` off and `hand` empty, the move as it was before 2026-12-29.
pub fn default_move_rdna3_with(armed: &[u64], xr2: &Xr2Scalar, hand: &[&'static str], code: &[u8; 32]) -> Option<[u8; 32]> {
    let mut all = armed.to_vec();
    if let Xr2Scalar::Programs(list) = xr2 {
        all.extend(list.iter().map(|p| p.0));
    }
    if all.is_empty() {
        return None;
    }
    all.sort_unstable();
    all.dedup();
    let mut h = blake3::Hasher::new();
    h.update(b"cmac overhaul default move 1");
    for p in all {
        // (each program's own key: its row (the table's, else the widening's), the hand
        // transforms on by default, and the code)
        let row = transforms_for(p);
        let row = if row.is_empty() { xr2_row(xr2.form(p)) } else { row };
        let transforms = runnable(transforms_with(row, hand), false);
        h.update(&key_of(p, code, &transforms).expect("armed").to_vec());
    }
    Some(*h.finalize().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::super::overhaul::{overhaul_key_for, test_setting, Setting};
    use super::*;

    const A: u64 = 0x1cd9_bc63_4417_a981;
    const B: u64 = 0x15c3_4c90_6ac8_b908;
    const C: u64 = 0x39f0_e9ae_b156_a61c;
    const NOT_ARMED: u64 = 0x59b1_ba49_4f18_c894;

    /// lows-8, through the process path: arming more programs with `A` (rung 1 alone, rungs 1-2,
    /// rungs 1-3 together) leaves `A`'s key as it was, and a program not armed has no key.
    #[test]
    fn rungs_shipped_together_move_each_key_once() {
        super::super::test_host(true, || {
            super::super::test_rdna3(true, || {
                let alone = test_setting(Setting::Programs(vec![A]), || overhaul_key_for(A));
                assert!(alone.is_some(), "armed: a key");
                for (armed, others) in [(vec![A, B], &[C][..]), (vec![A, B, C], &[][..]), (vec![A], &[B, C][..])] {
                    test_setting(Setting::Programs(armed.clone()), || {
                        assert_eq!(overhaul_key_for(A), alone, "{armed:x?}: A's key is its own");
                        for &o in others.iter().chain([&NOT_ARMED]) {
                            assert_eq!(overhaul_key_for(o), None, "{armed:x?}: {o:016x} not armed");
                        }
                        for &p in &armed {
                            assert!(overhaul_key_for(p).is_some(), "{armed:x?}: {p:016x} armed");
                        }
                    });
                }
                let (b_with_a, b_with_ac) = (
                    test_setting(Setting::Programs(vec![A, B]), || overhaul_key_for(B)),
                    test_setting(Setting::Programs(vec![B, C, A]), || overhaul_key_for(B)),
                );
                assert_eq!(b_with_a, b_with_ac, "B's key is its own too");
            })
        });
    }

    /// The default move is none with nothing armed, and moves with the list and the code, not
    /// with the list's order or repeats.
    #[test]
    fn the_default_move_follows_the_list_and_the_code() {
        let code = [7u8; 32];
        assert_eq!(default_move_with(&[], &code), None, "nothing armed: no default key moves");
        // C11 (2026-12-27): the default list holds programs, so the default keys move.
        assert!(default_move().is_some());
        // (2026-12-29, waste hunt defaults on for amd: the widening's default programs and the copy
        // fold's hand transform move the default keys too, so the pin sees them.)
        assert_ne!(default_move(), default_move_with(DEFAULT_ARMED, crate::overhaul_code()));
        let xr2 = parse_xr2_scalar(Some("1"));
        assert_eq!(default_move(), default_move_rdna3_with(DEFAULT_ARMED, &xr2, &[LIST_COPY], crate::overhaul_code()));
        assert_ne!(
            default_move_rdna3_with(DEFAULT_ARMED, &xr2, &[], &code),
            default_move_rdna3_with(DEFAULT_ARMED, &xr2, &[LIST_COPY], &code),
            "the copy fold names itself in the keys of the programs with the list fold"
        );
        assert_eq!(default_move_rdna3_with(&[A, B], &Xr2Scalar::Off, &[], &code), default_move_with(&[A, B], &code));
        let one = default_move_with(&[A, B], &code).unwrap();
        assert_eq!(default_move_with(&[B, A, A], &code), Some(one), "order and repeats do not matter");
        assert_ne!(default_move_with(&[A, B, C], &code), Some(one), "a further rung is another move");
        assert_ne!(default_move_with(&[A, B], &[8u8; 32]), Some(one), "an edit to the code is another move");
    }
}
