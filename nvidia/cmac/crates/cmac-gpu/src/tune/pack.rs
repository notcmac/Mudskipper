//! B7's starting packs (the learning plan's §5 B7, design-b5b6b8 §2): per card generation, the
//! variants worth trying first. A pack only orders the candidates; each PC still proves every
//! choice (the check and the duel). Program hashes and variant ids only: no game data, no code.
//!
//! The tables are empty until Gate B: the first one comes from the owner's (words left out) run,
//! made by `cmac tune pack --generation rdna3 <tuning.bin>...` ([`pack_source`]).
//! A pack is never used across makers or across knob versions.
//!
//! Cache: NONE.

use super::file::Tuning;
use super::{Verdict, VariantId};
use crate::amdgen::AmdGen;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PackEntry {
    pub program: u64,
    /// `VariantId::pack()`.
    pub variant: u64,
    /// 0: try first.
    pub rank: u8,
    /// The gain where the pack was made, ‰ of the program's time (31 = 3.1%).
    pub gain_pct_x10: u16,
    /// How many PCs' files agreed.
    pub pcs: u8,
}

/// The knob meaning the entries were made with (B1's `KNOBS_VERSION`).
pub(crate) const PACK_KNOBS_VERSION: u32 = 1;
pub(crate) const RDNA1: &[PackEntry] = &[];
pub(crate) const RDNA2: &[PackEntry] = &[];
pub(crate) const RDNA3: &[PackEntry] = &[];
pub(crate) const RDNA4: &[PackEntry] = &[];
/// Only if an NVIDIA tester makes one.
pub(crate) const NVIDIA: &[PackEntry] = &[];

const AMD: u32 = 0x1002;
const NV: u32 = 0x10de;

/// Which table a card takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Table {
    Rdna1,
    Rdna2,
    Rdna3,
    Rdna4,
    Nvidia,
}

impl Table {
    pub(crate) fn entries(self) -> &'static [PackEntry] {
        match self {
            Table::Rdna1 => RDNA1,
            Table::Rdna2 => RDNA2,
            Table::Rdna3 => RDNA3,
            Table::Rdna4 => RDNA4,
            Table::Nvidia => NVIDIA,
        }
    }
}

/// The table of a card: by its generation on AMD's, NVIDIA's own, none for a card the tables
/// do not know (integrated, newer families, other makers).
pub(crate) fn table_for(vendor: u32, generation: Option<AmdGen>) -> Option<Table> {
    match (vendor, generation) {
        (AMD, Some(AmdGen::Rdna1)) => Some(Table::Rdna1),
        (AMD, Some(AmdGen::Rdna2)) => Some(Table::Rdna2),
        (AMD, Some(AmdGen::Rdna3)) => Some(Table::Rdna3),
        (AMD, Some(AmdGen::Rdna4)) => Some(Table::Rdna4),
        (NV, _) => Some(Table::Nvidia),
        _ => None,
    }
}

/// The table for `device` of `vendor`, with the knob version check.
pub(crate) fn table_of_card(vendor: u32, device: u32, knobs_version: u32) -> Option<Table> {
    if knobs_version != PACK_KNOBS_VERSION {
        return None;
    }
    table_for(vendor, (vendor == AMD).then(|| crate::amdgen::generation(device)).flatten())
}

/// The pack's entries for `device` of `vendor` (none for another knob version).
pub(crate) fn pack_of_card(vendor: u32, device: u32, knobs_version: u32) -> &'static [PackEntry] {
    table_of_card(vendor, device, knobs_version).map(Table::entries).unwrap_or(&[])
}

/// The candidates of `program` in their order: the pack's by rank first, then `defaults` (B1's),
/// each once, none whose record is bad. After a pack entry has won by at least half the pack's
/// gain, nothing more (the early stop).
pub(crate) fn order(program: u64, pack: &[PackEntry], defaults: &[VariantId], t: &Tuning) -> Vec<VariantId> {
    let state = |v: VariantId| t.variants.iter().find(|r| r.program == program && r.variant == v && !r.dormant()).map(|r| r.state);
    let gain = |r: &super::file::VariantRec| {
        if r.orig_ns == 0 || r.var_ns >= r.orig_ns { 0 } else { u64::from(r.orig_ns - r.var_ns) * 1000 / u64::from(r.orig_ns) }
    };
    let mut entries: Vec<&PackEntry> = pack.iter().filter(|e| e.program == program).collect();
    entries.sort_by_key(|e| e.rank);
    for e in &entries {
        let won = t.variants.iter().find(|r| {
            r.program == program && r.variant.pack() == e.variant && !r.dormant() && matches!(r.state, Verdict::Won | Verdict::Adopted)
        });
        if let Some(r) = won
            && gain(r) * 2 >= u64::from(e.gain_pct_x10)
        {
            return Vec::new();
        }
    }
    let mut out: Vec<VariantId> = Vec::new();
    for v in entries.iter().map(|e| VariantId::unpack(e.variant)).chain(defaults.iter().copied()) {
        if v == VariantId::ORIGINAL || out.contains(&v) || state(v).is_some_and(Verdict::is_bad) {
            continue;
        }
        out.push(v);
    }
    out
}

/// The generation's name on the command line.
pub(crate) fn generation_named(name: &str) -> Option<AmdGen> {
    match name.to_ascii_lowercase().as_str() {
        "rdna1" => Some(AmdGen::Rdna1),
        "rdna2" => Some(AmdGen::Rdna2),
        "rdna3" => Some(AmdGen::Rdna3),
        "rdna4" => Some(AmdGen::Rdna4),
        _ => None,
    }
}

/// The entries agreed by `files` for `generation` (design-b5b6b8 §2.3): `Adopted` in at least one
/// file, `BadDifferent` or `BadCrashed` in none, every file's card of that generation and of
/// this knob version; ranked by the median gain. A file of another generation or version is
/// left out whole (counted in the second value).
pub(crate) fn agreed(files: &[Tuning], generation: AmdGen) -> (Vec<PackEntry>, usize) {
    let fit: Vec<&Tuning> = files
        .iter()
        .filter(|t| {
            t.header.card.vendor == AMD
                && crate::amdgen::generation(t.header.card.device) == Some(generation)
                && t.header.knobs_version == PACK_KNOBS_VERSION
        })
        .collect();
    let mut keys: Vec<(u64, VariantId)> = Vec::new();
    for t in &fit {
        for r in t.variants.iter().filter(|r| r.state == Verdict::Adopted && !r.dormant()) {
            if !keys.contains(&(r.program, r.variant)) {
                keys.push((r.program, r.variant));
            }
        }
    }
    let mut scored: Vec<(u16, PackEntry)> = Vec::new();
    for (program, variant) in keys {
        let recs: Vec<_> =
            fit.iter().flat_map(|t| t.variants.iter()).filter(|r| r.program == program && r.variant == variant && !r.dormant()).collect();
        if recs.iter().any(|r| matches!(r.state, Verdict::BadDifferent | Verdict::BadCrashed)) {
            continue;
        }
        let mut gains: Vec<u64> = recs
            .iter()
            .filter(|r| r.state == Verdict::Adopted && r.orig_ns > r.var_ns)
            .map(|r| u64::from(r.orig_ns - r.var_ns) * 1000 / u64::from(r.orig_ns))
            .collect();
        gains.sort_unstable();
        let median = gains.get(gains.len() / 2).copied().unwrap_or(0).min(u64::from(u16::MAX)) as u16;
        let pcs = recs.iter().filter(|r| r.state == Verdict::Adopted).count().min(255) as u8;
        scored.push((median, PackEntry { program, variant: variant.pack(), rank: 0, gain_pct_x10: median, pcs }));
    }
    // Rank per program by the median gain, the largest first.
    scored.sort_by(|a, b| a.1.program.cmp(&b.1.program).then(b.0.cmp(&a.0)).then(a.1.variant.cmp(&b.1.variant)));
    let mut out: Vec<PackEntry> = Vec::new();
    for (_, mut e) in scored {
        e.rank = out.iter().filter(|o| o.program == e.program).count().min(255) as u8;
        out.push(e);
    }
    (out, files.len() - fit.len())
}

/// The Rust source of a table, for `pack.rs`.
pub(crate) fn pack_source(name: &str, entries: &[PackEntry]) -> String {
    let mut s = format!("pub(crate) const {name}: &[PackEntry] = &[\n");
    for e in entries {
        s.push_str(&format!(
            "    PackEntry {{ program: 0x{:016x}, variant: 0x{:016x}, rank: {}, gain_pct_x10: {}, pcs: {} }},\n",
            e.program, e.variant, e.rank, e.gain_pct_x10, e.pcs
        ));
    }
    s.push_str("];\n");
    s
}

#[cfg(test)]
mod tests {
    use super::super::file::{Card, VariantRec};
    use super::*;

    fn v(k: u32) -> VariantId {
        VariantId { knobs: k, ..VariantId::default() }
    }

    fn rec(program: u64, k: u32, state: Verdict, orig: u32, var: u32) -> VariantRec {
        let mut r = VariantRec::new(program, v(k), [0; 16], [0; 16]);
        r.state = state;
        r.orig_ns = orig;
        r.var_ns = var;
        r
    }

    #[test]
    fn pack_for_maps_generations() {
        let generation = crate::amdgen::generation;
        assert_eq!(table_for(AMD, generation(0x744c)), Some(Table::Rdna3));
        assert_eq!(table_for(AMD, generation(0x73bf)), Some(Table::Rdna2));
        assert_eq!(table_for(AMD, generation(0x7550)), Some(Table::Rdna4));
        assert_eq!(table_for(AMD, generation(0x15bf)), None, "integrated: no pack");
        assert_eq!(table_for(NV, None), Some(Table::Nvidia));
        assert_eq!(table_for(0x8086, None), None);
        assert_eq!(table_for(NV, Some(AmdGen::Rdna3)), Some(Table::Nvidia), "never across makers");
        assert!(pack_of_card(0x8086, 0x744c, PACK_KNOBS_VERSION).is_empty());
    }

    #[test]
    fn pack_entries_come_first_and_bad_ones_never() {
        let pack = [
            PackEntry { program: 7, variant: v(9).pack(), rank: 1, gain_pct_x10: 30, pcs: 1 },
            PackEntry { program: 7, variant: v(8).pack(), rank: 0, gain_pct_x10: 50, pcs: 1 },
            PackEntry { program: 8, variant: v(5).pack(), rank: 0, gain_pct_x10: 50, pcs: 1 },
        ];
        let mut t = Tuning::default();
        assert_eq!(order(7, &pack, &[v(1), v(9), v(2), VariantId::ORIGINAL], &t), [v(8), v(9), v(1), v(2)]);
        t.variants.push(rec(7, 9, Verdict::BadDifferent, 0, 0));
        t.variants.push(rec(7, 2, Verdict::BadCrashed, 0, 0));
        assert_eq!(order(7, &pack, &[v(1), v(2)], &t), [v(8), v(1)]);
    }

    #[test]
    fn a_pack_of_another_knob_version_is_ignored() {
        assert_eq!(table_of_card(AMD, 0x744c, PACK_KNOBS_VERSION + 1), None);
        assert_eq!(table_of_card(AMD, 0x744c, PACK_KNOBS_VERSION), Some(Table::Rdna3));
    }

    #[test]
    fn the_early_stop_skips_the_rest_after_a_pack_win() {
        let pack = [PackEntry { program: 7, variant: v(8).pack(), rank: 0, gain_pct_x10: 100, pcs: 1 }];
        let mut t = Tuning::default();
        // Won by 4% where the pack said 10%: under half, the rest is still tried.
        t.variants.push(rec(7, 8, Verdict::Won, 1000, 960));
        assert_eq!(order(7, &pack, &[v(1)], &t), [v(8), v(1)]);
        // Won by 6%: at least half, nothing more.
        t.variants[0].var_ns = 940;
        assert!(order(7, &pack, &[v(1)], &t).is_empty());
    }

    #[test]
    fn pack_command_keeps_only_agreed_entries() {
        let file = |device: u32, recs: Vec<VariantRec>| {
            let mut t = Tuning { variants: recs, ..Tuning::default() };
            t.header.card = Card { vendor: AMD, device, ..Card::default() };
            t.header.knobs_version = PACK_KNOBS_VERSION;
            t
        };
        let a = file(0x744c, vec![rec(7, 1, Verdict::Adopted, 1000, 900), rec(7, 2, Verdict::Adopted, 1000, 950), rec(8, 3, Verdict::Adopted, 1000, 800)]);
        let b = file(0x7448, vec![rec(7, 1, Verdict::Adopted, 1000, 920), rec(8, 3, Verdict::BadDifferent, 0, 0)]);
        let other = file(0x73bf, vec![rec(9, 1, Verdict::Adopted, 1000, 500)]);
        let (entries, left_out) = agreed(&[a, b, other], AmdGen::Rdna3);
        assert_eq!(left_out, 1);
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert_eq!((entries[0].program, entries[0].variant, entries[0].rank, entries[0].pcs), (7, v(1).pack(), 0, 2));
        assert_eq!(entries[0].gain_pct_x10, 100, "the median of 100 and 80");
        assert_eq!((entries[1].variant, entries[1].rank), (v(2).pack(), 1));
        let src = pack_source("RDNA3", &entries);
        assert!(src.starts_with("pub(crate) const RDNA3: &[PackEntry] = &[\n"));
        assert_eq!(src.lines().count(), 4);
    }

    #[test]
    fn every_built_in_entry_is_well_formed() {
        for table in [RDNA1, RDNA2, RDNA3, RDNA4, NVIDIA] {
            for (i, e) in table.iter().enumerate() {
                assert!(!table[..i].iter().any(|o| (o.program, o.variant) == (e.program, e.variant)), "duplicate {e:?}");
                let before = table[..i].iter().filter(|o| o.program == e.program).count();
                assert_eq!(usize::from(e.rank), before, "ranks are dense and in order: {e:?}");
                assert_ne!(e.variant, 0, "the original is no entry");
            }
        }
    }
}
