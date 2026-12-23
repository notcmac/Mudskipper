// cmac-key:sibling-begin
//! 2026-12-22. Lighting tiles past column 255: a picture wider than 4,096 pixels. From vodka
//! v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), d43fc84, `crates/larp-shader/src/emit/by_hash.rs`,
//! `emit/by_hash/wide_tiles.rs` and `src/wide_tiles.rs`; vodka: "Ported from @challi1337's #3916,
//! adapted from fablinoo/kelvaroq (GPL-3.0-or-later)".
//!
//! The title packs a lighting tile's column in 8 bits. At 5120x2160 the tiles from pixel 4096 on
//! wrap to column 0 and lose the sun. Here the column has 9 bits, the row moves up by one, and the
//! flags give up their lowest bit, which is set in every tile that reaches a list, so the readers
//! put it back:
//!
//! ```text
//! the title:  x bits 0..8 | y bits 8..16 | flags bits 16..32
//! here:       x bits 0..9 | y bits 9..17 | flags bits 1..16 in bits 17..32
//! ```
//!
//! Writers and readers share one buffer: 34 programs by the rules of `wide_tiles.rs`, and 16 whose
//! hand-written replacements (`shaders/replace`) are built a second time for it. All of them or
//! none, so it is off here unless the layer, which knows whether it has those builds, asks
//! ([`set_wide_tiles`]). vodka has it always. LARP More Better has another layout (the ninth bit
//! in bit 30), which must never meet this one.
use super::{Code, Feed, S_NOP, code_key};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TileRole {
    Writer,
    Reader,
}

pub(crate) struct WideTile {
    /// Used by the table audit. Translation applies both roles together.
    #[cfg_attr(not(test), allow(dead_code))]
    pub role: TileRole,
    pub code: Code,
}

const WIDE_TILES: &[WideTile] = include!("wide_tiles.rs");

const WIDE_TILES_TAG: u64 = 0x5749_4445_5449_0001;

static ON: AtomicBool = AtomicBool::new(false);

thread_local! {
    static FORCED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether translations from here on have the widened tile word. To be said once, before any
/// program is translated, and only with the replacements' builds for it.
pub fn set_wide_tiles(on: bool) {
    ON.store(on, Relaxed);
}

pub fn wide_tiles() -> bool {
    FORCED.get().unwrap_or_else(|| ON.load(Relaxed))
}

/// Runs `f` with this thread's translations so (`on`) or not, whatever the layer said.
pub fn with_wide_tiles<R>(on: bool, f: impl FnOnce() -> R) -> R {
    crate::scope::with_cell(&FORCED, Some(on), f)
}

fn wide_tile_rules(len: usize, fnv: u64) -> impl Iterator<Item = &'static Code> {
    WIDE_TILES
        .iter()
        .map(|t| &t.code)
        .filter(move |r| r.len == len && r.fnv == fnv)
}

/// The rules of the program whose code as stored is `code`; none unless asked.
pub(super) fn rules_of(code: &[u8]) -> Vec<&'static Code> {
    asked_rules(code.len(), || code_key(code))
}

fn asked_rules(len: usize, fnv: impl FnOnce() -> u64) -> Vec<&'static Code> {
    if !wide_tiles() || !WIDE_TILES.iter().any(|t| t.code.len == len) {
        return Vec::new();
    }
    wide_tile_rules(len, fnv()).collect()
}

/// `replace_code`'s work for `rules` ([`rules_of`] the code as stored, asked before any other
/// rule changed it: the key is the stored code's).
pub(super) fn apply(rules: &[&Code], code: &mut [u8]) {
    for rule in rules {
        let words = rule.words.iter().copied().chain(std::iter::repeat(S_NOP));
        for (at, word) in (rule.from..rule.to).step_by(4).zip(words) {
            code[at..at + 4].copy_from_slice(&word.to_le_bytes());
        }
    }
}

/// The part of the 34 programs' key while they are asked for; nothing otherwise. By the length and
/// the [`code_key`] of the code as stored.
pub(super) fn feed(len: usize, fnv: impl FnOnce() -> u64, f: &mut Feed) -> bool {
    if asked_rules(len, fnv).is_empty() {
        return false;
    }
    f.u64(WIDE_TILES_TAG);
    // 2026-12-23 (plan §2.1, Q3): its own code, not all the sibling code, so an AMD-only sibling
    // edit leaves these programs' keys on an NVIDIA card.
    f.bytes(crate::feature_code(crate::Feature::WideTiles));
    true
}

#[cfg(test)]
mod tests {
    //! 2026-12-22. vodka's tests of the table (`wide_tiles_audit`, v0.9.0, GPL-3.0-or-later) and of
    //! the layout (`src/wide_tiles.rs`), and what they do not show: that the entries' instructions
    //! compute that layout, and that nothing changes while it is not asked for.
    use super::*;
    use crate::emit::by_hash::{CODE, NO_RULES, replace_code};
    use crate::gfx10::{Fields, Operand};

    fn old_word(x: u32, y: u32, flags: u32) -> u32 {
        (y << 8) | x | (flags << 16)
    }

    fn old_fields(word: u32) -> (u32, u32, u32) {
        (word & 0xFF, (word >> 8) & 0xFF, word >> 16)
    }

    fn word(x: u32, y: u32, flags: u32) -> u32 {
        x | (y << 9) | ((flags << 16) & 0xFFFE_0000)
    }

    fn fields(word: u32) -> (u32, u32, u32) {
        (word & 0x1FF, (word >> 9) & 0xFF, (word >> 16) | 1)
    }

    /// Representative flag combinations from kelvaroq, including each high bit individually and the
    /// required low bit.
    const FLAGS: [u32; 24] = [
        0x0001, 0x0003, 0x0005, 0x0009, 0x0011, 0x0021, 0x0041, 0x0081, 0x0101, 0x0201, 0x0401, 0x0801, 0x1001,
        0x2001, 0x4001, 0x8001, 0xFFFF, 0x2005, 0x7FFF, 0xAAAB, 0x5555, 0x0A41, 0x8E2D, 0x4C07,
    ];

    #[test]
    fn the_widened_word_decodes_as_the_titles_below_256_and_whole_up_to_511() {
        for y in 0..256 {
            for x in 0..512 {
                for &f in &FLAGS {
                    assert_eq!(fields(word(x, y, f)), (x, y, f), "({x}, {y}, {f:#x})");
                    if x < 256 {
                        assert_eq!(fields(word(x, y, f)), old_fields(old_word(x, y, f)));
                    }
                }
            }
        }
        // The title's own overflow, for the record: column 263 reads back as
        // column 7 on row 5, so the band's edge is a wrapped column.
        assert_eq!(old_fields(old_word(256 + 7, 4, 1)), (7, 5, 1));
    }

    /// Two readers extract coordinates and flags in separate stretches. Compare byte ranges by
    /// stored code key, including siblings in this table.
    #[test]
    fn the_wide_tiles_table_is_well_formed_and_clear_of_the_other_tables() {
        let writers = WIDE_TILES.iter().filter(|t| t.role == TileRole::Writer).count();
        assert_eq!((writers, WIDE_TILES.len() - writers), (2, 34));
        let mut programs = std::collections::HashSet::new();
        for (i, tile) in WIDE_TILES.iter().enumerate() {
            let c = &tile.code;
            programs.insert((c.len, c.fnv));
            assert!(c.every_host);
            assert!(c.from < c.to && c.to <= c.len);
            assert_eq!(c.from % 4, 0);
            assert_eq!(c.to - c.from, std::mem::size_of_val(c.words));
            for other in CODE.iter().chain(WIDE_TILES[..i].iter().map(|t| &t.code)) {
                if (c.len, c.fnv) == (other.len, other.fnv) {
                    assert!(
                        c.to <= other.from || other.to <= c.from,
                        "program {:#x}:{:#x}: {:#x}..{:#x} overlaps {:#x}..{:#x}",
                        c.len,
                        c.fnv,
                        c.from,
                        c.to,
                        other.from,
                        other.to
                    );
                }
            }
        }
        assert_eq!(programs.len(), 34);
    }

    /// Registers by number, scalars and vectors apart.
    #[derive(Clone)]
    struct Regs {
        s: [u32; 128],
        v: [u32; 256],
    }

    impl Regs {
        fn get(&self, op: Operand) -> u32 {
            match op {
                Operand::Scalar { code, .. } => self.s[usize::from(code)],
                Operand::Vector { reg, .. } => self.v[usize::from(reg)],
                Operand::Const(code @ 128..=192) => u32::from(code) - 128,
                Operand::Const(code @ 193..=208) => 192u32.wrapping_sub(u32::from(code)),
                Operand::Literal(v) => v,
                other => panic!("operand {other:?}"),
            }
        }

        /// Runs `words`, the replacement code of one entry: whole-dword integer instructions without
        /// a branch.
        fn run(&mut self, words: &[u32]) {
            let mut bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
            bytes.extend(0xbf81_0000u32.to_le_bytes());
            let code = crate::gfx10::decode(&bytes).unwrap();
            for inst in &code[..code.len() - 1] {
                let name = inst.name().unwrap();
                let (dst, src): (Operand, Vec<u32>) = match inst.fields(false) {
                    Fields::Sop { dst, src, .. } => (dst.unwrap(), src.iter().map(|&o| self.get(o)).collect()),
                    Fields::Valu(v) => {
                        assert_eq!((v.neg, v.abs, v.opsel, v.clamp, v.omod), (0, 0, 0, false, 0), "{name}");
                        assert!(v.sdwa.is_none() && v.dpp.is_none(), "{name}");
                        (v.dst.unwrap(), v.src.iter().map(|&o| self.get(o)).collect())
                    }
                    other => panic!("{name}: {other:?}"),
                };
                let bfe = |x: u32, at: u32, n: u32| (x >> (at & 31)) & ((1u32 << (n & 31)) - 1);
                let value = match name {
                    "s_mov_b32" => src[0],
                    "s_bfe_u32" => bfe(src[0], src[1], src[1] >> 16),
                    "s_lshl_b32" => src[0] << (src[1] & 31),
                    "s_lshr_b32" => src[0] >> (src[1] & 31),
                    "s_or_b32" | "v_or_b32" => src[0] | src[1],
                    "v_bfe_u32" => bfe(src[0], src[1], src[2]),
                    "v_lshrrev_b32" => src[1] >> (src[0] & 31),
                    "v_add_nc_u32" => src[0].wrapping_add(src[1]),
                    "v_lshl_or_b32" => (src[0] << (src[1] & 31)) | src[2],
                    "v_lshl_add_u32" => (src[0] << (src[1] & 31)).wrapping_add(src[2]),
                    other => panic!("instruction {other}"),
                };
                match dst {
                    Operand::Scalar { code, .. } => self.s[usize::from(code)] = value,
                    Operand::Vector { reg, .. } => self.v[usize::from(reg)] = value,
                    other => panic!("destination {other:?}"),
                }
            }
        }

        /// Every register, to find a value among the changed ones.
        fn all(&self) -> impl Iterator<Item = u32> {
            self.s.into_iter().chain(self.v)
        }
    }

    /// The readers' instructions, run on widened words: among the registers they write are the
    /// column, the row and the flags (or the column and row in pixels, 16 a tile), for every column up to
    /// 511. The register the word is in is the one the entry reads and never wrote.
    #[test]
    fn the_readers_instructions_read_the_widened_word() {
        let mut readers = 0;
        let mut by_program: std::collections::BTreeMap<(usize, u64), Vec<&Code>> = Default::default();
        for tile in WIDE_TILES.iter().filter(|t| t.role == TileRole::Reader) {
            by_program.entry((tile.code.len, tile.code.fnv)).or_default().push(&tile.code);
        }
        assert_eq!(by_program.len(), 32);
        for ((len, fnv), stretches) in by_program {
            readers += stretches.len();
            for &(x, y) in &[(0, 0), (1, 2), (255, 134), (256, 135), (257, 1), (319, 134), (511, 255)] {
                for &f in &FLAGS {
                    // The word in every register: an entry reads it from one that the others cannot
                    // stand in for, since what it writes it then reads back as a field.
                    let mut regs = Regs { s: [word(x, y, f); 128], v: [word(x, y, f); 256] };
                    for r in &stretches {
                        regs.run(r.words);
                    }
                    let changed: Vec<u32> = regs.all().filter(|&r| r != word(x, y, f)).collect();
                    let has = |v: u32| changed.contains(&v) || v == word(x, y, f);
                    assert!(has(f), "{len:#x} {fnv:#x}: flags of ({x}, {y}, {f:#x}): {changed:x?}");
                    assert!(has(x) || has(x * 16), "{len:#x} {fnv:#x}: column of ({x}, {y}, {f:#x}): {changed:x?}");
                    assert!(has(y) || has(y * 16), "{len:#x} {fnv:#x}: row of ({x}, {y}, {f:#x}): {changed:x?}");
                }
            }
        }
        assert_eq!(readers, 34);
    }

    /// The writers' instructions: `v3` is the flags, `v2` the column and `v9` the row on entry, `v37`
    /// the word on leaving, as the entries' registers say.
    #[test]
    fn the_writers_instructions_make_the_widened_word() {
        let v = |code: Operand| match code {
            Operand::Vector { reg, .. } => usize::from(reg),
            other => panic!("{other:?}"),
        };
        for tile in WIDE_TILES.iter().filter(|t| t.role == TileRole::Writer) {
            let bytes: Vec<u8> = tile.code.words.iter().flat_map(|w| w.to_le_bytes()).chain(0xbf81_0000u32.to_le_bytes()).collect();
            let code = crate::gfx10::decode(&bytes).unwrap();
            let find = |name: &str| {
                let inst = code.iter().find(|i| i.name() == Some(name)).unwrap_or_else(|| panic!("no {name}"));
                let Fields::Valu(f) = inst.fields(false) else { panic!("{name}") };
                f
            };
            let (add, pack, join) = (find("v_add_nc_u32"), find("v_lshl_or_b32"), find("v_lshl_add_u32"));
            let ops = |f: &crate::gfx10::Valu| f.src.iter().copied().collect::<Vec<_>>();
            let (flags, row, column) = (v(ops(&add)[1]), v(ops(&pack)[0]), v(ops(&pack)[2]));
            let out = v(join.dst.unwrap());
            for y in [0, 1, 134, 135, 255] {
                for x in 0..512 {
                    for &f in &FLAGS {
                        let mut regs = Regs { s: [0; 128], v: [0; 256] };
                        (regs.v[flags], regs.v[row], regs.v[column]) = (f, y, x);
                        regs.run(tile.code.words);
                        assert_eq!(regs.v[out], word(x, y, f), "({x}, {y}, {f:#x})");
                    }
                }
            }
        }
    }

    #[test]
    fn nothing_changes_unless_asked_and_only_the_34_programs_then() {
        assert!(!wide_tiles(), "off until the layer asks");
        let key = |code: &[u8]| {
            let mut f = Feed(blake3::Hasher::new());
            if feed(code.len(), || code_key(code), &mut f) { *f.0.finalize().as_bytes() } else { NO_RULES }
        };
        for on in [false, true] {
            with_wide_tiles(on, || {
                for tile in WIDE_TILES {
                    // Other code of the same length.
                    let mut other = vec![0u8; tile.code.len];
                    assert!(rules_of(&other).is_empty());
                    assert_eq!(key(&other), NO_RULES);
                    replace_code(&mut other);
                    assert_eq!(other, vec![0u8; tile.code.len]);
                    assert!(wide_tile_rules(tile.code.len, tile.code.fnv ^ 1).next().is_none());
                    assert!(wide_tile_rules(tile.code.len + 4, tile.code.fnv).next().is_none());
                }
            });
        }
    }

    /// With the game's programs at hand (`CMAC_CORPUS_DXBC_DIR`): each of the table's programs there
    /// is keyed and changed at its stretches alone when asked, and is as it was when not; and what the
    /// title's own instructions read from its word is what the replaced ones read from the widened.
    #[test]
    fn the_titles_programs_are_changed_at_the_entries_alone() {
        let Some(dir) = std::env::var_os("CMAC_CORPUS_DXBC_DIR") else {
            eprintln!("skipped: CMAC_CORPUS_DXBC_DIR is not set");
            return;
        };
        let mut seen = std::collections::HashSet::new();
        for file in std::fs::read_dir(dir).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "dxbc")) {
            let bytes = std::fs::read(file.path()).unwrap();
            let c = crate::Container::parse(&bytes).unwrap();
            let Ok(p) = crate::emit::translated_program(&c) else { continue };
            let stock = with_wide_tiles(false, || (p.patched_code(), crate::emit::rules_for(&bytes)));
            let wide = with_wide_tiles(true, || (p.patched_code(), crate::emit::rules_for(&bytes)));
            let rules: Vec<&Code> = wide_tile_rules(p.code.len(), code_key(&p.code)).collect();
            if rules.is_empty() {
                assert_eq!(stock, wide, "{:?}", file.file_name());
                continue;
            }
            seen.insert((p.code.len(), code_key(&p.code)));
            assert_ne!(stock.1, wide.1, "{:?} keeps its key", file.file_name());
            assert_eq!(stock.0.len(), wide.0.len());
            for (at, (a, b)) in stock.0.iter().zip(&wide.0).enumerate() {
                assert!(a == b || rules.iter().any(|r| (r.from..r.to).contains(&at)), "{:?} at {at:#x}", file.file_name());
            }
            for r in &rules {
                let words: Vec<u32> =
                    wide.0[r.from..r.to].chunks_exact(4).map(|w| u32::from_le_bytes(w.try_into().unwrap())).collect();
                assert_eq!(words, r.words);
            }
            println!("{:?}: {} stretches", file.file_name(), rules.len());
        }
        println!("{} of the 34 programs are at hand", seen.len());
        if std::env::var("CMAC_BY_PROGRAM_REQUIRE").as_deref() == Ok("1") {
            assert_eq!(seen.len(), 34);
        }
    }
}
// cmac-key:sibling-end
