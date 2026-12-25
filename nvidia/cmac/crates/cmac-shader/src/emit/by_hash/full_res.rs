// cmac-key:sibling-begin
//! 2026-12-22. The reflections traced at the screen's resolution: the changes four of the
//! title's programs need then, which this translator never had. From vodka 0.7.7
//! (skuza-oss/vodka, GPL-3.0-or-later), `emit/by_hash/code.rs`, `lds_bytes.rs` and
//! `idle_lds_reads.rs`: "Full-resolution reflections (temporal resolves and spatial filters) by
//! zeldapkmn, LarpCity #5225. Backported by MarkPorohnja in VODKA #902", with the tests' idea.
//! `larp-shader`, vodka 0.7.7's own translator, has them always.
//!
//! Here they are off unless the layer asks ([`set_full_res_reflections`]), as it does for what
//! puts the reflections on the full grid (Beer RR, ultra global illumination): off, the four
//! programs are translated as before under the key they had. On, they have a key of their own
//! ([`feed`]). At half resolution the changed programs do what the title's do, so they may stay
//! on while the title goes back to it.
use super::{Code, Feed, S_NOP, code_key};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// CS_TemporalResolve2_Opaque_FrameStatistics, TemporalResolve1_Alpha, SpatialFilter_Std and
/// SpatialFilter, by the hash of their containers.
pub const FULL_RES: [u64; 4] =
    [0x7188_3e40_620a_567a, 0x3499_2f2b_65a7_89a5, 0x6338_1c32_50b2_87fa, 0xff6f_df23_ce0b_9048];

const FULL_RES_TAG: u64 = 0x4655_4c4c_5245_0001;

const CODE: &[Code] = include!("full_res_code.rs");

/// The LDS of the two resolves, in place of the header's 1,536 bytes (`CODE`'s comment: the
/// cache of 16 entries a column).
const LDS_BYTES: [(usize, u64, u32); 2] =
    [(8512, 0x425f_4f8e_ab8c_7578, 4608), (9728, 0x4a91_3b36_d8c4_f41d, 4608)];

/// TemporalResolve1_Alpha: a group-memory read from lanes outside EXEC (vodka 0.7.7's
/// `idle_lds_reads.rs`; the opaque resolve is in this translator's list already).
const IDLE_LDS_READS: u64 = 0x3499_2f2b_65a7_89a5;

static ON: AtomicBool = AtomicBool::new(false);

thread_local! {
    static FORCED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether translations from here on fit the four programs to reflections at the screen's
/// resolution. To be said once, before any program is translated.
pub fn set_full_res_reflections(on: bool) {
    ON.store(on, Relaxed);
}

pub fn full_res_reflections() -> bool {
    FORCED.get().unwrap_or_else(|| ON.load(Relaxed))
}

/// Runs `f` with this thread's translations so (`on`) or not, whatever the layer said.
pub fn with_full_res_reflections<R>(on: bool, f: impl FnOnce() -> R) -> R {
    crate::scope::with_cell(&FORCED, Some(on), f)
}

/// The code rules of the program whose code as stored is `code`: none unless asked.
fn rules_of(code: &[u8]) -> impl Iterator<Item = &'static Code> {
    let ours = full_res_reflections() && CODE.iter().any(|r| r.len == code.len());
    let key = if ours { code_key(code) } else { 0 };
    let len = code.len();
    CODE.iter().filter(move |r| ours && r.len == len && r.fnv == key)
}

/// `replace_code`'s work for these rules, on the code as stored; with them the stock table's own
/// for such a program, which its caller would no longer know by the changed code (2026-12-25: the
/// glass' resolve has one).
pub(super) fn replace(code: &mut [u8]) {
    let mut rules: Vec<&Code> = rules_of(code).collect();
    if !rules.is_empty() {
        rules.extend(super::code_rules(code));
    }
    for rule in rules {
        let words = rule.words.iter().copied().chain(std::iter::repeat(S_NOP));
        for (at, word) in (rule.from..rule.to).step_by(4).zip(words) {
            code[at..at + 4].copy_from_slice(&word.to_le_bytes());
        }
    }
}

/// The LDS of a program whose code as stored is `code` and whose header asks for `header` bytes.
pub(in crate::emit) fn lds_bytes(code: &[u8], header: u32) -> u32 {
    if !full_res_reflections() || !LDS_BYTES.iter().any(|e| e.0 == code.len()) {
        return header;
    }
    let key = code_key(code);
    LDS_BYTES.iter().find(|e| e.0 == code.len() && e.1 == key).map_or(header, |e| e.2)
}

pub(super) fn idle_lds_reads(hash: u64) -> bool {
    hash == IDLE_LDS_READS && full_res_reflections()
}

/// The part of the four programs' key while they are asked for; nothing otherwise.
pub(super) fn feed(hash: u64, f: &mut Feed) -> bool {
    if !full_res_reflections() || !FULL_RES.contains(&hash) {
        return false;
    }
    f.u64(FULL_RES_TAG);
    // 2026-12-23 (plan §2.1, Q3): its own code, not all the sibling code, so an AMD-only sibling
    // edit leaves these programs' keys on an NVIDIA card.
    f.bytes(crate::feature_code(crate::Feature::FullRes));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::by_hash::{NO_RULES, code_rules};

    const LENGTHS: [(usize, u64, usize); 4] = [
        (8512, 0x425f_4f8e_ab8c_7578, 10),
        (9728, 0x4a91_3b36_d8c4_f41d, 15),
        (5504, 0x5760_82ff_a6c8_171c, 10),
        (14336, 0x0af3_8db4_05c5_9ec3, 10),
    ];

    #[test]
    fn the_entries_are_vodkas_word_for_word() {
        let ours = include_str!("full_res_code.rs");
        let theirs = include_str!("../../../../larp-shader/src/emit/by_hash/code.rs");
        let from = ours.find("&[\n").unwrap() + 3;
        let to = ours.rfind("\n]\n").unwrap();
        assert!(theirs.contains(&ours[from..to]));
        assert_eq!(ours[from..to].matches("\n    Code {").count(), CODE.len());
    }

    #[test]
    fn the_rules_name_four_programs_and_overlap_nowhere() {
        assert_eq!(CODE.len(), LENGTHS.iter().map(|l| l.2).sum::<usize>());
        for (len, fnv, count) in LENGTHS {
            let mut occupied = vec![false; len];
            let mut rules = 0;
            for r in CODE.iter().filter(|r| (r.len, r.fnv) == (len, fnv)) {
                assert!(r.every_host);
                assert_eq!((r.from % 4, r.to % 4), (0, 0));
                assert!(r.words.len() * 4 <= r.to - r.from);
                assert!(!occupied[r.from..r.to].contains(&true));
                occupied[r.from..r.to].fill(true);
                rules += 1;
            }
            assert_eq!(rules, count);
            // What the stock table changes in them lies elsewhere in the program.
            for r in super::super::CODE.iter().filter(|r| (r.len, r.fnv) == (len, fnv)) {
                assert!(!occupied[r.from..r.to].contains(&true));
            }
            // Other code of the same length is left as it is.
            with_full_res_reflections(true, || {
                let mut other = vec![0u8; len];
                assert_eq!(code_rules(&other).count(), 0);
                super::super::replace_code(&mut other);
                assert_eq!(other, vec![0u8; len]);
                assert_eq!(lds_bytes(&other, 1536), 1536);
            });
        }
    }

    /// Colours of entries 0..255 from byte 260, then the positions at 3332 + 4 * entry.
    #[test]
    fn the_cache_fits_its_lds() {
        for (len, fnv, bytes) in LDS_BYTES {
            assert!(bytes.is_multiple_of(512) && (3332 + 4 * 256..=32 * 1024).contains(&bytes));
            let positions = CODE
                .iter()
                .filter(|r| (r.len, r.fnv) == (len, fnv))
                .flat_map(|r| r.words)
                .filter(|w| matches!(**w >> 16, 0xD834 | 0xD8D8))
                .inspect(|w| assert_eq!(**w & 0xffff, 3332))
                .count();
            assert_eq!(positions, 6, "one store and five reads of a position");
        }
    }

    #[test]
    fn only_the_four_have_a_key_and_only_when_asked() {
        let key = |h| {
            let mut f = Feed(blake3::Hasher::new());
            if feed(h, &mut f) { *f.0.finalize().as_bytes() } else { NO_RULES }
        };
        for h in FULL_RES {
            assert_eq!(with_full_res_reflections(false, || key(h)), NO_RULES);
            assert_ne!(with_full_res_reflections(true, || key(h)), NO_RULES);
        }
        with_full_res_reflections(true, || {
            for h in super::super::RR_RAW {
                assert_eq!(key(h), NO_RULES, "{h:016x}");
            }
            assert!(idle_lds_reads(FULL_RES[1]) && !idle_lds_reads(FULL_RES[0]));
        });
        assert!(!with_full_res_reflections(false, || idle_lds_reads(FULL_RES[1])));
    }
}
// cmac-key:sibling-end
