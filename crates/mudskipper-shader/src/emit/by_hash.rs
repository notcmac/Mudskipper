//! Replaced code for single programs, keyed by their code: a stretch of one
//! program's GFX10 code swapped for other GFX10 code before the program is
//! decoded ([`replace_code`], from [`crate::native::NativeProgram::patched_code`],
//! which every translation path builds its IR from). What follows (IR,
//! structurisation, lowering) treats the program like any other. Ported from
//! larp (`larp_shader::emit::by_hash`, `CODE`, GPL-3.0-or-later): only the
//! entries Mudskipper takes, each behind a switch of its own.
//!
//! The key is the length and FNV-1a (64-bit) of the program's code as stored,
//! the only bytes that path holds; containers that differ only around the code
//! share it. The title is never updated, so a program's code never changes and
//! an entry here is for good.

/// A stretch of one program's code replaced by other code.
pub(crate) struct Code {
    /// The key: the length in bytes and the FNV-1a (64-bit) of the program's
    /// GFX10 code as stored ([`code_key`]).
    pub len: usize,
    pub fnv: u64,
    /// The bytes replaced, `from..to`: `words`, then `s_nop` up to `to`.
    pub from: usize,
    pub to: usize,
    pub words: &'static [u32],
}

const S_NOP: u32 = 0xBF80_0000;

/// CalcChunkOffsets (the terrain tessellation's compute pass): the mesh
/// dispatch record it writes (larp's entry, engine exchange stage 2b).
///
/// A mesh dispatch of the console has one dimension: its indirect signature is
/// a single mesh argument of 12 bytes, its direct call is always `(x, 1, 1)`,
/// and the console's mesh programs read the group's x alone, so a record means
/// x groups whatever its second and third dwords hold. On the host the same 12
/// bytes are the three counts of `DispatchMesh`, which runs x * y * z groups.
/// Every writer of mesh records stores `(x, 1, 1)` but this program: at 0x24c
/// it stores v[4:7] = (the groups of the three chunk sizes summed at 0x224, 0,
/// 0, 0), the record the tessellated terrain draws execute, which on the host
/// is a dispatch of x * 0 * 0 groups: every tessellated draw empty (the black
/// beaches of 2026-11-28, which our clamp hides with `MUD_MESH_ONE_DIM`).
///
/// The replacement stores `(x, 1, 1, 0)`: the two moves of 0 into v5 and v6 at
/// 0x1c4 and 0x1c8 become moves of 1. Nothing reads v5 or v6 between them and
/// the store at 0x24c (the stores at 0x230-0x240 take v[14:17], v[0:3] and
/// v[10:13]), and v7, the record's fourth dword, stays 0. On the console the
/// code is as valid and draws the same. With it the record can run where the
/// title wrote it, unclamped (`mudskipper-gpu` `indirect::in_place`).
///
/// The program 792af18f4ca4c474 (the first 16 hex digits of its container's
/// BLAKE3).
const MESH_RECORD: Code = Code {
    len: 768,
    fnv: 0x89a2_528d_b866_59d0,
    from: 0x1c4,
    to: 0x1cc,
    words: &[
        0x7E0A_0281, // 1c4 v_mov_b32 v5, 1 (v_mov_b32 v5, 0 in the title's code)
        0x7E0C_0281, // 1c8 v_mov_b32 v6, 1 (v_mov_b32 v6, 0)
    ],
};

/// Whether CalcChunkOffsets stores its mesh records as `(x, 1, 1)`
/// ([`MESH_RECORD`]; `MUD_MESH_RECORD_FIX=1`; mesh records skip the
/// clamp only once [`mesh_record_patched`]), and
/// `mudskipper-gpu` runs mesh records in place where `MUD_INDIRECT_CLAMP`
/// lets records run so. Engine exchange stage 2b. Part of the translation:
/// the shader cache keys on it. Mudskipper(1) had it on unless `0`; off
/// unless set since the 2026-12-06 evening merge: a translator change waits
/// for the user's yes and the translator parity check (plan rule 1, S0.2).
pub fn mesh_record_fix() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
    *ON.get_or_init(|| std::env::var_os("MUD_MESH_RECORD_FIX").is_none_or(|v| v != "0"))
}

/// Whether a program keyed to [`MESH_RECORD`] has been seen this run
/// ([`note_program`]) while [`mesh_record_fix`] is on: only then is its
/// translation the patched one, and only then may `mudskipper-gpu` run mesh
/// records in place. A title whose CalcChunkOffsets differs from larp's key
/// never sets it, and its mesh records stay clamped.
static MESH_RECORD_SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Notes a console program's code as parsed ([`crate::native_programs`]):
/// sets [`mesh_record_patched`] if it is the program [`MESH_RECORD`] patches
/// and the switch is on. Every translation, made or served from the cache,
/// parses its programs first.
pub(crate) fn note_program(code: &[u8]) {
    if mesh_record_fix() && is_mesh_record_writer(code) {
        MESH_RECORD_SEEN.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Whether `code` is the program [`MESH_RECORD`] patches (its length and key).
fn is_mesh_record_writer(code: &[u8]) -> bool {
    code.len() == MESH_RECORD.len && code_key(code) == MESH_RECORD.fnv
}

/// Whether the mesh-record patch has applied this run: the switch is on and
/// the program it patches has been seen ([`note_program`]).
pub fn mesh_record_patched() -> bool {
    MESH_RECORD_SEEN.load(std::sync::atomic::Ordering::Relaxed)
}

/// The entries on with the switches given (in order: [`mesh_record_fix`]).
fn table(mesh_record: bool) -> impl Iterator<Item = &'static Code> {
    [(mesh_record, &MESH_RECORD)].into_iter().filter(|e| e.0).map(|e| e.1)
}

/// `code` (a program's GFX10 code as stored) with what the entries on
/// replace in that program.
pub(crate) fn replace_code(code: &mut [u8]) {
    replace_with(code, table(mesh_record_fix()));
}

/// `code` with what those of `entries` keyed to it replace.
fn replace_with<'a>(code: &mut [u8], entries: impl Iterator<Item = &'a Code>) {
    let len = code.len();
    // (the hash only for code of an entry's length)
    let sized: Vec<&Code> = entries.filter(|r| r.len == len).collect();
    if sized.is_empty() {
        return;
    }
    let fnv = code_key(code);
    let rules: Vec<&Code> = sized.into_iter().filter(|r| r.fnv == fnv).collect();
    for rule in rules {
        let words = rule.words.iter().copied().chain(std::iter::repeat(S_NOP));
        for (at, word) in (rule.from..rule.to).step_by(4).zip(words) {
            code[at..at + 4].copy_from_slice(&word.to_le_bytes());
        }
    }
}

/// The FNV-1a (64-bit) of a program's code as stored: with the code's
/// length, the key of a [`Code`] entry.
pub fn code_key(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Code of `len` bytes, every word `v_mov_b32 v<n>, 0` with n its place
    /// (mod 256): a program with the entry's shape but not its words.
    fn code(len: usize) -> Vec<u8> {
        (0..len / 4).flat_map(|i| (0x7E00_0280u32 | ((i as u32 & 0xff) << 17)).to_le_bytes()).collect()
    }

    #[test]
    fn only_the_keyed_program_counts_as_the_writer() {
        // Stand-in code of the right length but another key, and code of
        // another length: neither is the writer, so neither marks the patch
        // applied and mesh records stay clamped.
        assert_ne!(code_key(&code(MESH_RECORD.len)), MESH_RECORD.fnv);
        assert!(!is_mesh_record_writer(&code(MESH_RECORD.len)));
        assert!(!is_mesh_record_writer(&code(MESH_RECORD.len + 4)));
        note_program(&code(MESH_RECORD.len));
        assert!(!mesh_record_patched());
    }

    #[test]
    fn the_key_is_fnv1a_64() {
        assert_eq!(code_key(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(code_key(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn the_switch_is_part_of_the_cache_key() {
        assert!(env!("MUD_SHADER_SWITCHES").split(',').any(|n| n == "MUD_MESH_RECORD_FIX"));
    }

    #[test]
    fn the_mesh_record_entry_is_larps_for_calc_chunk_offsets() {
        let e = &MESH_RECORD;
        assert_eq!((e.len, e.fnv, e.from, e.to), (768, 0x89a2_528d_b866_59d0, 0x1c4, 0x1cc));
        assert_eq!(e.words, &[0x7E0A_0281, 0x7E0C_0281]);
        assert_eq!(table(false).count(), 0, "off: no entry");
        assert_eq!(table(true).count(), 1);
    }

    #[test]
    fn the_patch_applies_to_its_program_and_only_that_one() {
        // A program with the entry's length but other code: left as it is,
        // with the switch on or off.
        let other = code(768);
        assert_ne!(code_key(&other), MESH_RECORD.fnv);
        for on in [false, true] {
            let mut c = other.clone();
            replace_with(&mut c, table(on));
            assert_eq!(c, other);
        }
        // Another length: left as it is.
        let short = code(764);
        let mut c = short.clone();
        replace_with(&mut c, table(true));
        assert_eq!(c, short);
        // The program the entry is keyed to (here a stand-in, keyed as the
        // real one is: by its length and FNV): the two words replaced and
        // nothing else; with the entry off, nothing.
        let target = code(768);
        let entry = Code { len: 768, fnv: code_key(&target), ..MESH_RECORD };
        let mut c = target.clone();
        replace_with(&mut c, std::iter::once(&entry));
        let word = |c: &[u8], at: usize| u32::from_le_bytes(c[at..at + 4].try_into().unwrap());
        assert_eq!(word(&c, 0x1c4), 0x7E0A_0281);
        assert_eq!(word(&c, 0x1c8), 0x7E0C_0281);
        assert_eq!(c[..0x1c4], target[..0x1c4]);
        assert_eq!(c[0x1cc..], target[0x1cc..]);
        // The replacement words are moves of 1 into v5 and v6.
        let mut stretch = c[0x1c4..0x1cc].to_vec();
        stretch.extend_from_slice(&0xBF81_0000u32.to_le_bytes()); // s_endpgm
        let decoded = crate::gfx10::decode(&stretch).unwrap();
        let text: Vec<String> = decoded.iter().take(2).map(|i| i.text(false)).collect();
        assert!(text[0].contains("v_mov_b32") && text[0].contains("v5") && text[0].ends_with('1'), "{text:?}");
        assert!(text[1].contains("v_mov_b32") && text[1].contains("v6") && text[1].ends_with('1'), "{text:?}");
        let mut c = target.clone();
        replace_with(&mut c, std::iter::empty());
        assert_eq!(c, target);
    }
}
