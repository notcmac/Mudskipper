// cmac-key:sibling-begin
// From LARP More Better (larp-more-better, GPL-3.0-or-later) v0.8.1, commit 82a3657,
// `crates/larp-shader/src/emit/by_hash/rr_raw.rs`. Beer RR by Beer, as credited by
// larp-more-better. Ported 2026-12-22.
//
// Which programs have a sibling translation, the scope that asks for it, the tag that keys it,
// and where in each program's console code the changed instructions stand.
use super::Feed;

pub(in crate::emit) const OPAQUE: u64 = 0xfd83_93c7_f4e0_e3da;
pub(in crate::emit) const WATER: u64 = 0x0494_59e0_c78e_0d50;
pub(in crate::emit) const WATER_SSR: u64 = 0x1127_6d0c_8bbe_180a;
pub(in crate::emit) const CULL: u64 = 0x03e3_e267_83a5_799b;
pub(in crate::emit) const MATERIAL: u64 = 0xf0c9_1b4d_2578_f5bf;
pub const RR_RAW: [u64; 5] = [OPAQUE, WATER, WATER_SSR, CULL, MATERIAL];
pub(super) const RR_RAW_TAG: u64 = 0x5252_5f52_4157_0001;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct RrRaw {
    pub keep: u16,
}

impl Default for RrRaw {
    fn default() -> Self {
        Self { keep: 0x444 }
    }
}

pub fn rr_raw(hash: u64) -> bool {
    RR_RAW.contains(&hash)
}

thread_local! {
    static RR_RAW_SCOPE: std::cell::Cell<Option<RrRaw>> = const { std::cell::Cell::new(None) };
}

pub(in crate::emit) fn with_rr_raw<R>(raw: RrRaw, f: impl FnOnce() -> R) -> R {
    crate::with_translation_setting(&RR_RAW_SCOPE, Some(raw), f)
}

pub(in crate::emit) fn scoped_rr_raw(hash: u64) -> Option<RrRaw> {
    RR_RAW_SCOPE
        .get()
        .filter(|_| rr_raw(hash))
        .map(|raw| RrRaw {
            keep: if hash == CULL { raw.keep & 0xfff } else { 0 },
        })
}

pub(super) fn feed_rr_raw(hash: u64, f: &mut Feed) -> bool {
    let Some(raw) = scoped_rr_raw(hash) else {
        return false;
    };
    f.u64(RR_RAW_TAG);
    if hash == CULL {
        f.u32(u32::from(raw.keep));
    }
    // CMAC: the siblings' code is left out of the translator's own digest (the stock entries stay
    // as they are), so it is keyed here.
    f.list(crate::sibling_code(), |f, &b| f.u8(b));
    true
}

pub(in crate::emit) const DITHER: [usize; 8] = [
    0x334c, 0x3408, 0x34b8, 0x3730, 0x37dc, 0x3a68, 0x3b14, 0x3bc4,
];

#[derive(Clone, Copy)]
pub(in crate::emit) struct Prepass {
    pub frame: (usize, u8),
    pub constants: usize,
    pub table: usize,
    pub cvt: [usize; 2],
}

pub(in crate::emit) fn prepass(hash: u64) -> Option<Prepass> {
    Some(match hash {
        OPAQUE => Prepass {
            frame: (0x19dc, 56),
            constants: 0x1960,
            table: 0x1aac,
            cvt: [0x1abc, 0x1ab8],
        },
        WATER => Prepass {
            frame: (0x654, 4),
            constants: 0x5c8,
            table: 0x6dc,
            cvt: [0x6e8, 0x6ec],
        },
        WATER_SSR => Prepass {
            frame: (0x7b0, 26),
            constants: 0x74c,
            table: 0x80c,
            cvt: [0x818, 0x81c],
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::by_hash::{NO_RULES, stripped_gone_of};

    #[test]
    fn rr_raw_is_scoped_and_only_cull_keys_the_mask() {
        let raw_digest = |h| {
            let mut f = Feed(blake3::Hasher::new());
            if feed_rr_raw(h, &mut f) { *f.0.finalize().as_bytes() } else { NO_RULES }
        };
        assert_eq!(RrRaw::default().keep, 0x444);
        assert_eq!(
            RR_RAW,
            [0xfd8393c7f4e0e3da, 0x049459e0c78e0d50, 0x11276d0c8bbe180a, 0x03e3e26783a5799b, 0xf0c91b4d2578f5bf]
        );
        for h in RR_RAW {
            assert!(rr_raw(h));
            assert_eq!(raw_digest(h), NO_RULES, "raw tag on stock {h:016x}");
            let keyed = |keep| with_rr_raw(RrRaw { keep }, || raw_digest(h));
            let keys = [0x444, 0x244, 0x144, 0x744, 0x440].map(keyed);
            assert!(!keys.contains(&NO_RULES));
            assert_eq!(keyed(0xf444), keys[0]);
            assert_eq!(
                keys.into_iter().collect::<std::collections::BTreeSet<_>>().len(),
                if h == CULL { 5 } else { 1 }
            );
            assert_eq!(raw_digest(h), NO_RULES);
        }
        with_rr_raw(RrRaw::default(), || {
            assert!(stripped_gone_of(CULL));
            // (CMAC: the resolve and a filter, for LMB's list of the opaque reflection programs.)
            for h in [0x4031c6c05fa7ec48, 0x63381c3250b287fa] {
                assert!(!rr_raw(h));
                assert_eq!(raw_digest(h), NO_RULES);
            }
        });
    }

    #[test]
    fn rr_raw_scope_restores_after_a_nested_failure() {
        with_rr_raw(RrRaw::default(), || {
            assert!(std::panic::catch_unwind(|| with_rr_raw(RrRaw { keep: 0x744 }, || {
                assert_eq!(scoped_rr_raw(CULL).unwrap().keep, 0x744);
                panic!("translation failed");
            }))
            .is_err());
            assert_eq!(scoped_rr_raw(CULL), Some(RrRaw::default()));
        });
        assert_eq!(scoped_rr_raw(CULL), None);
    }
}
// cmac-key:sibling-end
