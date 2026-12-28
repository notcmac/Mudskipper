//! p02-a2 (with p03-a1's wait columns folded in, gate-a2-raw-width.md section 3): the static
//! RGA table of the hot programs next to the `CMAC_CARD_TIMES` report.
//!
//! [`TABLE`] holds, for 31 hot programs, what RGA (gfx1100, DX12 mode, the installed driver) gave
//! for the form the exe runs at f0ae9518's AMD defaults: wave size, VGPRs, SGPRs, scratch, waves a
//! SIMD by VGPRs alone, and the static wait counts (all `s_waitcnt`, vmcnt and lgkmcnt ones and
//! those of them at 0, vector and scalar memory ops, waits and vector memory ops in loops)
//! [measured offline, RGA]. They are counts in the code, not time: a wait in a loop counts once.
//!
//! With `CMAC_AMD_W0_COUNTERS` on an AMD card ([`super::super::w0::on`]), each report window joins
//! the table to the window's card rows by hash (every row whose name holds the program's hash, the
//! between-lists rows left out) and says one line, heaviest first ([`line`], tag `RGA`); the
//! black box gets one [`EVENT`] for each program with time in the window. A row whose name says a
//! tuned sibling other than the table's form (or a tuned one where the table has an untuned form)
//! is marked: the table's counts are not that code's.
//!
//! Off (the switch unset, or another card) nothing is read, joined, said or recorded, and the
//! card rows are not touched: the report is as it was. Nothing the card draws changes either way.

use super::super::CardRow;

/// The black box's `amd.w0.rga_table` (788), one a program with card time in a report window:
/// `aux` the table's row (bits 0-7) | the form differs (1 << 8) | a pixel program (1 << 9); words:
/// the hash; (card ns a frame) << 32 | instructions; pack16(VGPR, wave << 8 | waves a SIMD,
/// scratch bytes, waits); pack16(vmcnt waits, lgkmcnt waits, waits in loops, vmcnt waits in loops).
pub(crate) const EVENT: u16 = 788;

/// The form RGA was given: what the exe runs at the AMD defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    /// The stock translation.
    Stock,
    /// The forced tuned sibling of this word (its card name holds `~t` and the word).
    Tuned(&'static str),
    /// The saved replacement.
    Repl,
    /// The pixel quad-mask form every pixel draw not forced runs.
    Quad,
}

impl Form {
    fn said(self) -> String {
        match self {
            Form::Stock => "stock".into(),
            Form::Tuned(w) => format!("t {w}"),
            Form::Repl => "repl".into(),
            Form::Quad => "quad".into(),
        }
    }

    /// Whether a card row's `name` is of this form, as far as the name says: a tuned sibling's
    /// name holds `~t` and its word; the other forms' names hold no `~t`.
    pub(crate) fn fits(self, name: &str) -> bool {
        let tuned = name.find("~t").map(|at| &name[at + 2..]);
        match (self, tuned) {
            (Form::Tuned(w), Some(label)) => label.split_whitespace().any(|t| t == w),
            (Form::Tuned(_), None) => false,
            (_, tuned) => tuned.is_none(),
        }
    }
}

/// One program's RGA numbers.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rga {
    pub hash: u64,
    pub pixel: bool,
    pub form: Form,
    /// Indirect-only (runs stock; its card line may be a group line).
    pub indirect: bool,
    pub wave: u32,
    pub vgpr: u32,
    pub sgpr: u32,
    pub scratch: u32,
    /// Waves a SIMD by VGPRs alone (1,536 a SIMD, wave64 counts twice, at most 16).
    pub waves: u32,
    pub instr: u32,
    /// All `s_waitcnt`.
    pub waits: u32,
    pub vm: u32,
    pub vm0: u32,
    pub lgkm: u32,
    pub lgkm0: u32,
    pub vmem: u32,
    pub smem: u32,
    pub loop_waits: u32,
    pub loop_vm: u32,
    pub loop_vmem: u32,
}

const fn rga(hash: u64, pixel: bool, form: Form, indirect: bool, r: [u32; 5], w: [u32; 11]) -> Rga {
    Rga {
        hash,
        pixel,
        form,
        indirect,
        wave: r[0],
        vgpr: r[1],
        sgpr: r[2],
        scratch: r[3],
        waves: r[4],
        instr: w[0],
        waits: w[1],
        vm: w[2],
        vm0: w[3],
        lgkm: w[4],
        lgkm0: w[5],
        vmem: w[6],
        smem: w[7],
        loop_waits: w[8],
        loop_vm: w[9],
        loop_vmem: w[10],
    }
}

/// The table (gate-a2-raw-width.md section 3; RGA gfx1100, 2026-12-26) [measured offline].
/// Per row: hash, pixel, form, indirect-only, [wave, VGPR, SGPR, scratch bytes, waves a SIMD],
/// [instructions, waits, vmcnt, vmcnt(0), lgkmcnt, lgkmcnt(0), VMEM ops, SMEM ops, waits in loops,
/// vmcnt waits in loops, VMEM ops in loops].
pub(crate) const TABLE: [Rga; 31] = [
    rga(0x8bbcbda6008eaa37, false, Form::Stock, true, [32, 192, 92, 0, 8], [6202, 320, 63, 48, 261, 261, 58, 416, 227, 44, 38]),
    rga(0x39f0e9aeb156a61c, false, Form::Stock, false, [32, 264, 102, 3344, 5], [100071, 2966, 2328, 1354, 638, 638, 6410, 677, 475, 198, 208]),
    rga(0xa53a7977fe762268, false, Form::Stock, true, [64, 264, 103, 0, 2], [39782, 1170, 269, 182, 902, 902, 291, 1199, 297, 100, 100]),
    rga(0x59b1ba494f18c894, true, Form::Tuned("60400000"), false, [64, 72, 42, 0, 10], [4386, 55, 20, 11, 34, 33, 21, 40, 12, 0, 12]),
    rga(0x6d7fe7745ab9c6d8, false, Form::Repl, false, [32, 144, 98, 0, 10], [14999, 615, 356, 245, 261, 261, 404, 303, 393, 253, 318]),
    rga(0x7c649c422f6208e4, true, Form::Repl, false, [64, 36, 88, 0, 16], [2531, 103, 33, 25, 71, 71, 28, 112, 0, 0, 0]),
    rga(0x1cd9bc634417a981, true, Form::Tuned("00c00000"), false, [64, 192, 102, 0, 4], [8244, 234, 102, 63, 133, 133, 118, 227, 66, 34, 34]),
    rga(0x2dc364df5d3278b8, false, Form::Stock, false, [32, 72, 84, 0, 16], [4502, 140, 50, 28, 91, 91, 55, 145, 9, 6, 6]),
    rga(0x15c34c906ac8b908, true, Form::Tuned("00c00000"), false, [64, 192, 98, 0, 4], [4000, 184, 35, 20, 149, 149, 49, 211, 127, 25, 33]),
    rga(0x36f04a4ed0ad1d9b, false, Form::Stock, false, [32, 120, 56, 0, 12], [4168, 174, 86, 59, 88, 88, 85, 79, 73, 47, 66]),
    rga(0x5cf00dc39042edaf, false, Form::Tuned("68400000"), false, [32, 216, 90, 0, 7], [11358, 309, 154, 77, 157, 156, 194, 185, 257, 141, 177]),
    rga(0xfd46520032208bed, false, Form::Tuned("60400000"), false, [64, 60, 96, 0, 12], [20379, 532, 257, 193, 275, 264, 257, 282, 0, 0, 0]),
    rga(0x34fb51b8a0312e82, false, Form::Tuned("08400008"), false, [32, 72, 84, 0, 16], [2600, 116, 31, 20, 92, 92, 29, 137, 0, 0, 0]),
    rga(0x982f3cccd5c04294, false, Form::Stock, true, [64, 144, 84, 0, 5], [5558, 166, 77, 32, 91, 89, 84, 171, 21, 13, 13]),
    rga(0xd4f7cbbbf181e452, true, Form::Quad, false, [64, 120, 102, 0, 6], [12313, 462, 178, 120, 285, 285, 184, 490, 39, 3, 33]),
    rga(0x4cde906781d9b043, true, Form::Quad, false, [64, 228, 102, 0, 3], [15781, 508, 154, 103, 360, 360, 172, 563, 107, 53, 62]),
    rga(0x89069e131eabee03, true, Form::Quad, false, [64, 48, 66, 0, 16], [1178, 29, 2, 2, 26, 26, 3, 58, 0, 0, 0]),
    rga(0x43e24028d4a1faef, true, Form::Quad, false, [64, 60, 90, 0, 12], [1945, 45, 10, 6, 35, 35, 11, 87, 0, 0, 0]),
    rga(0x17af15c4015cb4b6, false, Form::Stock, false, [64, 96, 99, 0, 8], [22968, 659, 124, 111, 535, 535, 304, 699, 127, 39, 144]),
    rga(0x271a87c54ac648a5, true, Form::Quad, false, [64, 60, 86, 0, 12], [1618, 33, 5, 2, 27, 27, 7, 75, 0, 0, 0]),
    rga(0x5a51983c7d66607b, false, Form::Stock, false, [32, 168, 102, 0, 9], [32161, 1229, 239, 170, 997, 997, 253, 1403, 391, 58, 57]),
    rga(0xb8ca32a6899b87fb, true, Form::Quad, false, [64, 84, 46, 0, 9], [4617, 58, 21, 13, 36, 36, 24, 45, 12, 0, 12]),
    rga(0x6697dff15287e544, false, Form::Repl, false, [32, 168, 100, 0, 9], [12516, 345, 56, 48, 291, 291, 63, 391, 271, 49, 53]),
    rga(0x19acd330dacc8f32, true, Form::Quad, false, [64, 108, 102, 0, 7], [15266, 363, 137, 90, 225, 225, 164, 327, 8, 0, 8]),
    rga(0x8cb27ccf2d50c606, false, Form::Tuned("68400000"), false, [64, 144, 103, 0, 5], [5095, 141, 33, 29, 108, 108, 38, 151, 68, 19, 23]),
    rga(0x915ed81ea580a276, false, Form::Stock, true, [32, 240, 92, 0, 6], [6845, 349, 71, 54, 281, 281, 64, 443, 249, 51, 43]),
    rga(0x71883e40620a567a, false, Form::Stock, true, [64, 72, 92, 0, 10], [6801, 191, 26, 20, 168, 121, 23, 104, 7, 5, 4]),
    rga(0xa3d1a26ad0c8c2cd, false, Form::Stock, false, [32, 144, 88, 0, 10], [3523, 120, 31, 22, 89, 89, 37, 133, 100, 30, 32]),
    rga(0xa9a0b814cd938ec0, true, Form::Tuned("60c00000"), false, [64, 192, 92, 0, 4], [8810, 242, 106, 63, 136, 136, 118, 227, 70, 38, 34]),
    rga(0x60aa3af524b8e3d4, true, Form::Tuned("00c00000"), false, [64, 252, 102, 0, 3], [16438, 305, 119, 76, 188, 188, 133, 291, 88, 42, 40]),
    rga(0xe622b718b6d9b057, false, Form::Tuned("r905"), false, [64, 60, 48, 0, 12], [3023, 293, 2, 1, 291, 80, 3, 19, 206, 0, 0]),
];

/// One program of the table with its card time in a window.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Joined {
    /// Its row in [`TABLE`].
    pub row: usize,
    /// Its card ms a frame, summed over the rows that name it.
    pub ms: f64,
    /// A row naming it is of another form than the table's (the first such name's tuned label).
    pub other: Option<String>,
}

/// The table joined to a window's card `rows`: each program with time, heaviest first. Pure.
pub(crate) fn join(rows: &[CardRow]) -> Vec<Joined> {
    let mut out = Vec::new();
    for (i, r) in TABLE.iter().enumerate() {
        let hash = format!("{:016x}", r.hash);
        let mut j = Joined { row: i, ms: 0.0, other: None };
        let mut seen = false;
        for (ms, _, _, name) in rows {
            if name.starts_with("between lists") || !name.contains(&hash) {
                continue;
            }
            seen = true;
            j.ms += ms;
            if j.other.is_none() && !r.form.fits(name) {
                j.other = Some(match name.find("~t") {
                    Some(at) => name[at..].split_whitespace().take(2).collect::<Vec<_>>().join(" "),
                    None => "untuned".into(),
                });
            }
        }
        if seen && j.ms > 0.0 {
            out.push(j);
        }
    }
    out.sort_by(|a, b| b.ms.total_cmp(&a.ms));
    out
}

/// One program's part of the line.
fn part(j: &Joined) -> String {
    let r = &TABLE[j.row];
    let per1k = (u64::from(r.waits) * 1000 + u64::from(r.instr) / 2) / u64::from(r.instr.max(1));
    let other = match &j.other {
        Some(o) => format!(" (form differs: {o}, the counts are not that code's)"),
        None => String::new(),
    };
    format!(
        "{:04x} {} {}{} {:.3} ms{other}: wave{} vgpr {} ({}/SIMD) sgpr {} scratch {} B, instr {}, waits {} \
         ({per1k}/1k; vm {} ={}, lgkm {} ={}), vmem {} smem {}, in loops: waits {} (vm {}) vmem {}",
        r.hash >> 48,
        if r.pixel { "pixel" } else { "compute" },
        r.form.said(),
        if r.indirect { " indirect" } else { "" },
        j.ms,
        r.wave,
        r.vgpr,
        r.waves,
        r.sgpr,
        r.scratch,
        r.instr,
        r.waits,
        r.vm,
        r.vm0,
        r.lgkm,
        r.lgkm0,
        r.vmem,
        r.smem,
        r.loop_waits,
        r.loop_vm,
        r.loop_vmem,
    )
}

/// The window's line.
pub(crate) fn line(frames: f64, joined: &[Joined]) -> String {
    let parts: Vec<String> = joined.iter().map(part).collect();
    let unseen: Vec<String> = (0..TABLE.len())
        .filter(|i| !joined.iter().any(|j| j.row == *i))
        .map(|i| format!("{:04x}", TABLE[i].hash >> 48))
        .collect();
    format!(
        "rga table (p02-a2 + p03-a1, CMAC_AMD_W0_COUNTERS): static counts from RGA gfx1100 for the forms of the AMD \
         defaults (not time; a wait in a loop counts once), next to the card times over {frames:.0} frames, {} of {} \
         programs with time, heaviest first: {}; no time in this window: {}",
        joined.len(),
        TABLE.len(),
        if parts.is_empty() { "none".into() } else { parts.join("; ") },
        if unseen.is_empty() { "none".into() } else { unseen.join(" ") },
    )
}

/// One program's event: aux and words.
pub(crate) fn words(j: &Joined) -> (u16, [u64; 4]) {
    use crate::cutdiag::{pack16, pack32};
    let r = &TABLE[j.row];
    let aux = (j.row as u16 & 0xff) | (u16::from(j.other.is_some()) << 8) | (u16::from(r.pixel) << 9);
    let ns = (j.ms * 1e6).round().max(0.0) as u64;
    let u = u64::from;
    (aux, [
        r.hash,
        pack32(ns, u(r.instr)),
        pack16([u(r.vgpr), u(r.wave) << 8 | u(r.waves), u(r.scratch), u(r.waits)]),
        pack16([u(r.vm), u(r.lgkm), u(r.loop_waits), u(r.loop_vm)]),
    ])
}

/// [`super::card_rows`]: with `on` ([`super::super::w0::on`]) the line and the events. The rows
/// are only read. True when it said the line.
pub(crate) fn report(on: bool, frames: f64, rows: &[CardRow]) -> bool {
    if !on {
        return false;
    }
    let joined = join(rows);
    crate::overlay::record::logged("RGA", line(frames, &joined));
    if mudskipper_blackbox::running() {
        for j in &joined {
            let (aux, p) = words(j);
            super::super::event(EVENT, aux, p);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(ms: f64, name: &str) -> CardRow {
        (ms, 1.0, ms, name.to_owned())
    }

    #[test]
    fn the_table_is_whole_and_its_waves_follow_its_vgprs() {
        let mut hashes: Vec<u64> = TABLE.iter().map(|r| r.hash).collect();
        hashes.sort_unstable();
        hashes.dedup();
        assert_eq!(hashes.len(), TABLE.len());
        for r in &TABLE {
            assert!(r.wave == 32 || r.wave == 64, "{:x}", r.hash);
            let per = r.vgpr * (r.wave / 32);
            assert_eq!(r.waves, (1536 / per).min(16), "{:x}", r.hash);
            // (One s_waitcnt can wait on both counters.)
            assert!(r.vm <= r.waits && r.lgkm <= r.waits && r.vm0 <= r.vm && r.lgkm0 <= r.lgkm, "{:x}", r.hash);
            assert!(r.loop_vm <= r.loop_waits && r.loop_vmem <= r.vmem, "{:x}", r.hash);
        }
        // Two spot checks against the gate's table.
        let a = TABLE.iter().find(|r| r.hash == 0x39f0e9aeb156a61c).unwrap();
        assert_eq!((a.wave, a.vgpr, a.waves, a.scratch, a.instr, a.vm), (32, 264, 5, 3344, 100071, 2328));
        let b = TABLE.iter().find(|r| r.hash == 0x15c34c906ac8b908).unwrap();
        assert_eq!((b.form, b.waits, b.loop_waits), (Form::Tuned("00c00000"), 184, 127));
    }

    #[test]
    fn forms_by_the_card_name() {
        assert!(Form::Tuned("60400000").fits("59b1ba494f18c894 ~t1 60400000"));
        assert!(Form::Tuned("68400000").fits("5cf00dc39042edaf ~t1 68400000 forced"));
        assert!(!Form::Tuned("60400000").fits("59b1ba494f18c894 ~t1 60c00000"));
        assert!(!Form::Tuned("60400000").fits("draws: vertex 45f081396c2c59ba + pixel 59b1ba494f18c894"));
        assert!(Form::Stock.fits("compute 39f0e9aeb156a61c"));
        assert!(!Form::Stock.fits("39f0e9aeb156a61c ~t1 08400000"));
        assert!(Form::Quad.fits("draws: vertex 7affbd5bbaa830f3 + pixel d4f7cbbbf181e452"));
    }

    #[test]
    fn the_join_sums_by_hash_heaviest_first() {
        let rows = vec![
            row(0.914, "compute 8bbcbda6008eaa37"),
            row(0.706, "compute 39f0e9aeb156a61c"),
            row(0.411, "59b1ba494f18c894 ~t1 60400000"),
            row(0.010, "draws: vertex 45f081396c2c59ba + pixel 59b1ba494f18c894"),
            row(0.100, "draws: vertex 7affbd5bbaa830f3 + pixel d4f7cbbbf181e452"),
            row(0.050, "draws: vertex 1111111111111111 + pixel d4f7cbbbf181e452"),
            row(9.000, "between lists: after compute 39f0e9aeb156a61c"),
            row(0.300, "compute 0123456789abcdef"),
        ];
        let j = join(&rows);
        let named: Vec<(u64, f64, Option<String>)> =
            j.iter().map(|j| (TABLE[j.row].hash >> 48, (j.ms * 1e3).round(), j.other.clone())).collect();
        assert_eq!(named, vec![
            (0x8bbc, 914.0, None),
            (0x39f0, 706.0, None),
            (0x59b1, 421.0, Some("untuned".into())),
            (0xd4f7, 150.0, None),
        ]);
        let l = line(300.0, &j);
        assert!(l.starts_with("rga table (p02-a2 + p03-a1, CMAC_AMD_W0_COUNTERS): static counts"), "{l}");
        assert!(l.contains("over 300 frames, 4 of 31 programs with time, heaviest first: 8bbc compute stock indirect 0.914 ms: \
             wave32 vgpr 192 (8/SIMD) sgpr 92 scratch 0 B, instr 6202, waits 320 \
             (52/1k; vm 63 =48, lgkm 261 =261), vmem 58 smem 416, in loops: waits 227 (vm 44) vmem 38;"), "{l}");
        assert!(l.contains("59b1 pixel t 60400000 0.421 ms (form differs: untuned, the counts are not that code's)"), "{l}");
        assert!(l.contains("no time in this window: a53a "), "{l}");
        assert!(!l.contains("no time in this window: 8bbc"), "{l}");
    }

    #[test]
    fn the_events_words() {
        let j = Joined { row: 1, ms: 0.706, other: None };
        let (aux, w) = words(&j);
        assert_eq!(aux, 1);
        assert_eq!(w[0], 0x39f0e9aeb156a61c);
        assert_eq!(w[1], 706_000 << 32 | 100071);
        assert_eq!(w[2], crate::cutdiag::pack16([264, 32 << 8 | 5, 3344, 2966]));
        assert_eq!(w[3], crate::cutdiag::pack16([2328, 638, 475, 198]));
        let p = Joined { row: 3, ms: 0.4, other: Some("untuned".into()) };
        assert_eq!(words(&p).0, 3 | 1 << 8 | 1 << 9);
        assert!(crate::amd_speed::plan_code(EVENT));
    }

    #[test]
    fn off_nothing_is_said_and_the_rows_stay_as_they_were() {
        let rows = vec![row(0.914, "compute 8bbcbda6008eaa37")];
        assert!(!report(false, 300.0, &rows));
        // (CMAC_AMD_W0_COUNTERS is never set in the tests: off on either card.)
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                let mut all = rows.clone();
                super::super::card_rows(300.0, &mut all);
                assert_eq!(all, rows);
                assert!(!report(crate::amd_speed::w0::on(), 300.0, &all));
            });
        }
    }
}
