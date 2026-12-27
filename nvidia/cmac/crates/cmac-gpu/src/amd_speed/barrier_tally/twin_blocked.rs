//! np-n1risk (2026-12-27, flight C8 follow-up): with `CMAC_AMD_TWIN_GLOBAL_NARROW` on (AMD cards
//! only, off by default) and `CMAC_AMD_TWIN_BARRIER_BATCH` on, every twin global still given COMMON
//! access (~8 a frame [measured, C8]) was skipped as "sync outside the allow list"
//! ([`super::twin_narrow::outside`]). This names WHICH sync bits did it, so the next flight shows
//! whether [`super::twin_narrow::SYNC_PAIRED`] could be widened exactly. Nothing here widens it:
//! it counts and says, and changes no barrier.
//!
//! Two tables, counted by bit pattern while the switch is on:
//! - globals: each skipped global (the one `crate::barriers` `Read::host_access` gives COMMON
//!   access), keyed by its sync pair, the bits outside the list on each side, and the access pair
//!   the title gave (before COMMON). A global carries no layout.
//! - entries: each title texture entry with a twin whose sync is outside the list, as the title
//!   gave it (sync, access and layout pairs), counted where it is taken as a global (before any
//!   merge), so the layout is known. An entry whose global D3D12 takes as it is is counted here
//!   too, so the entries' count can exceed the globals'.
//!
//! Every 5 s with `twin_narrow`'s line: `twin globals skipped, by pattern: ...` and `twin entries
//! outside the allow list, by pattern: ...` (each pattern a frame), and the black box's meta
//! `twin_narrow.blocked_globals` / `twin_narrow.blocked_entries` with the run's totals (no new
//! event code). Off: not called (the caller holds the switch's reading), nothing kept.

use std::sync::Mutex;

/// The patterns a table keeps apart; the rest are counted together.
pub(crate) const MOST_PATTERNS: usize = 16;

/// The patterns a line names (the most counted first).
pub(crate) const LINE_PATTERNS: usize = 8;

/// One pattern: the sync pair, the access pair and (for an entry) the layout pair, as the title
/// gave them. The blocking bits are the sync's outside the allow list ([`Pattern::blocking`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Pattern {
    pub(crate) sync: [u32; 2],
    pub(crate) access: [u32; 2],
    pub(crate) layout: Option<[u32; 2]>,
}

impl Pattern {
    /// The sync bits on each side that kept the global COMMON: those outside
    /// [`super::twin_narrow::SYNC_PAIRED`]. Pure.
    pub(crate) const fn blocking(&self) -> [u32; 2] {
        let paired = super::twin_narrow::SYNC_PAIRED;
        [self.sync[0] & !paired, self.sync[1] & !paired]
    }
}

/// A table of patterns with their counts, at most [`MOST_PATTERNS`] apart.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Table {
    pub(crate) rows: Vec<(Pattern, u64)>,
    /// Patterns past [`MOST_PATTERNS`], counted together.
    pub(crate) other: u64,
}

impl Table {
    pub(crate) const fn new() -> Self {
        Self { rows: Vec::new(), other: 0 }
    }

    pub(crate) fn add(&mut self, p: Pattern, n: u64) {
        if let Some(row) = self.rows.iter_mut().find(|r| r.0 == p) {
            row.1 += n;
        } else if self.rows.len() < MOST_PATTERNS {
            self.rows.push((p, n));
        } else {
            self.other += n;
        }
    }

    pub(crate) fn merge(&mut self, from: &Table) {
        for &(p, n) in &from.rows {
            self.add(p, n);
        }
        self.other += from.other;
    }

    pub(crate) fn total(&self) -> u64 {
        self.rows.iter().map(|r| r.1).sum::<u64>() + self.other
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.total() == 0
    }

    /// The rows, the most counted first (ties by sync, so the order is fixed).
    pub(crate) fn sorted(&self) -> Vec<(Pattern, u64)> {
        let mut rows = self.rows.clone();
        rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.sync.cmp(&b.0.sync)).then(a.0.access.cmp(&b.0.access)));
        rows
    }
}

/// D3D12's enhanced-barrier sync bits by name, for the line (values checked against D3D12's in the
/// tests). EXECUTE_INDIRECT and PREDICATION share 0x800.
const SYNC_NAMES: [(u32, &str); 23] = [
    (0x1, "ALL"),
    (0x2, "DRAW"),
    (0x4, "INDEX_INPUT"),
    (0x8, "VERTEX_SHADING"),
    (0x10, "PIXEL_SHADING"),
    (0x20, "DEPTH_STENCIL"),
    (0x40, "RENDER_TARGET"),
    (0x80, "COMPUTE_SHADING"),
    (0x100, "RAYTRACING"),
    (0x200, "COPY"),
    (0x400, "RESOLVE"),
    (0x800, "EXECUTE_INDIRECT"),
    (0x1000, "ALL_SHADING"),
    (0x2000, "NON_PIXEL_SHADING"),
    (0x4000, "EMIT_RT_POSTBUILD_INFO"),
    (0x8000, "CLEAR_UAV"),
    (0x10_0000, "VIDEO_DECODE"),
    (0x20_0000, "VIDEO_PROCESS"),
    (0x40_0000, "VIDEO_ENCODE"),
    (0x80_0000, "BUILD_RT_AS"),
    (0x100_0000, "COPY_RT_AS"),
    (0x1000_0000, "SYNC_0x10000000"),
    (0x8000_0000, "SPLIT"),
];

/// The names of the bits of `sync` (`NONE` for 0; an unnamed bit in hex). Pure.
pub(crate) fn sync_names(sync: u32) -> String {
    if sync == 0 {
        return "NONE".to_owned();
    }
    let mut names = Vec::new();
    for i in 0..32 {
        let bit = 1u32 << i;
        if sync & bit == 0 {
            continue;
        }
        match SYNC_NAMES.iter().find(|(b, _)| *b == bit) {
            Some((_, n)) => names.push((*n).to_owned()),
            None => names.push(format!("{bit:#x}")),
        }
    }
    names.join("|")
}

fn x10(n: u64, frames: u64) -> u64 {
    let f = frames.max(1);
    (n * 10 + f / 2) / f
}

/// One pattern's text: the blocking bits by name on each side, then the whole pairs in hex. Pure.
pub(crate) fn pattern_text(p: &Pattern) -> String {
    let [b0, b1] = p.blocking();
    let mut text = format!(
        "blocked by before {} / after {} (sync {:#x}/{:#x}, access {:#x}/{:#x}",
        sync_names(b0),
        sync_names(b1),
        p.sync[0],
        p.sync[1],
        p.access[0],
        p.access[1]
    );
    if let Some([l0, l1]) = p.layout {
        text.push_str(&format!(", layout {l0}->{l1}"));
    }
    text.push(')');
    text
}

/// A table's line (`what` heads it), its counts a frame over `frames` (`None`: run totals, as
/// counts). Pure.
pub(crate) fn table_text(what: &str, t: &Table, frames: Option<u64>) -> String {
    let shown = |n: u64| match frames {
        Some(f) => format!("{:.1} a frame", x10(n, f) as f64 / 10.0),
        None => format!("{n}"),
    };
    if t.is_empty() {
        return format!("{what}: none");
    }
    let rows = t.sorted();
    let mut text = format!("{what} ({} patterns, {} in all): ", rows.len(), shown(t.total()));
    let parts: Vec<String> =
        rows.iter().take(LINE_PATTERNS).map(|(p, n)| format!("{} {}", shown(*n), pattern_text(p))).collect();
    text.push_str(&parts.join("; "));
    let left: u64 = rows.iter().skip(LINE_PATTERNS).map(|r| r.1).sum::<u64>() + t.other;
    if left != 0 {
        text.push_str(&format!("; others {}", shown(left)));
    }
    text
}

/// The window's tables and the run's: globals, then entries.
struct Tables {
    window: [Table; 2],
    run: [Table; 2],
}

static TABLES: Mutex<Tables> = Mutex::new(Tables { window: [Table::new(), Table::new()], run: [Table::new(), Table::new()] });

const GLOBALS: usize = 0;
const ENTRIES: usize = 1;

fn add(which: usize, p: Pattern) {
    TABLES.lock().unwrap_or_else(|e| e.into_inner()).window[which].add(p, 1);
}

/// A twin global left COMMON for a sync outside the list (`sync`, and `access` before COMMON).
/// Called only while the switch is on.
pub(crate) fn global(sync: [u32; 2], access: [u32; 2]) {
    add(GLOBALS, Pattern { sync, access, layout: None });
}

/// A title texture entry with a twin whose sync is outside the list, as the title gave it.
/// Called only while the switch is on.
pub(crate) fn entry(sync: [u32; 2], access: [u32; 2], layout: [u32; 2]) {
    add(ENTRIES, Pattern { sync, access, layout: Some(layout) });
}

/// The meta keys.
pub(crate) const META_GLOBALS: &str = "twin_narrow.blocked_globals";
pub(crate) const META_ENTRIES: &str = "twin_narrow.blocked_entries";

/// The 5 s window (`twin_narrow::window`, while on): the two lines and the run's totals as meta.
pub(crate) fn window(frames: u64) {
    let (window, run) = {
        let mut t = TABLES.lock().unwrap_or_else(|e| e.into_inner());
        let window = std::mem::take(&mut t.window);
        for (run, w) in t.run.iter_mut().zip(&window) {
            run.merge(w);
        }
        (window, t.run.clone())
    };
    tracing::info!(
        "{} (np-n1risk; the allow list is not widened)",
        table_text("twin globals skipped, by pattern", &window[GLOBALS], Some(frames))
    );
    tracing::info!("{}", table_text("twin entries outside the allow list, by pattern", &window[ENTRIES], Some(frames)));
    if mudskipper_blackbox::running() {
        mudskipper_blackbox::set_meta(META_GLOBALS, &table_text("run", &run[GLOBALS], None));
        mudskipper_blackbox::set_meta(META_ENTRIES, &table_text("run", &run[ENTRIES], None));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::*;

    #[test]
    fn the_names_are_d3d12s() {
        let d3d = [
            (D3D12_BARRIER_SYNC_ALL, "ALL"),
            (D3D12_BARRIER_SYNC_DRAW, "DRAW"),
            (D3D12_BARRIER_SYNC_INDEX_INPUT, "INDEX_INPUT"),
            (D3D12_BARRIER_SYNC_VERTEX_SHADING, "VERTEX_SHADING"),
            (D3D12_BARRIER_SYNC_PIXEL_SHADING, "PIXEL_SHADING"),
            (D3D12_BARRIER_SYNC_DEPTH_STENCIL, "DEPTH_STENCIL"),
            (D3D12_BARRIER_SYNC_RENDER_TARGET, "RENDER_TARGET"),
            (D3D12_BARRIER_SYNC_COMPUTE_SHADING, "COMPUTE_SHADING"),
            (D3D12_BARRIER_SYNC_RAYTRACING, "RAYTRACING"),
            (D3D12_BARRIER_SYNC_COPY, "COPY"),
            (D3D12_BARRIER_SYNC_RESOLVE, "RESOLVE"),
            (D3D12_BARRIER_SYNC_EXECUTE_INDIRECT, "EXECUTE_INDIRECT"),
            (D3D12_BARRIER_SYNC_ALL_SHADING, "ALL_SHADING"),
            (D3D12_BARRIER_SYNC_NON_PIXEL_SHADING, "NON_PIXEL_SHADING"),
            (D3D12_BARRIER_SYNC_EMIT_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO, "EMIT_RT_POSTBUILD_INFO"),
            (D3D12_BARRIER_SYNC_CLEAR_UNORDERED_ACCESS_VIEW, "CLEAR_UAV"),
            (D3D12_BARRIER_SYNC_VIDEO_DECODE, "VIDEO_DECODE"),
            (D3D12_BARRIER_SYNC_VIDEO_PROCESS, "VIDEO_PROCESS"),
            (D3D12_BARRIER_SYNC_VIDEO_ENCODE, "VIDEO_ENCODE"),
            (D3D12_BARRIER_SYNC_BUILD_RAYTRACING_ACCELERATION_STRUCTURE, "BUILD_RT_AS"),
            (D3D12_BARRIER_SYNC_COPY_RAYTRACING_ACCELERATION_STRUCTURE, "COPY_RT_AS"),
            (D3D12_BARRIER_SYNC_SPLIT, "SPLIT"),
        ];
        for (bit, name) in d3d {
            let bit = bit.0 as u32;
            assert!(SYNC_NAMES.contains(&(bit, name)), "{name} {bit:#x}");
        }
        assert_eq!(D3D12_BARRIER_SYNC_PREDICATION.0 as u32, 0x800, "PREDICATION shares EXECUTE_INDIRECT's bit");
    }

    #[test]
    fn the_blocking_bits_are_those_outside_the_list() {
        let draw = D3D12_BARRIER_SYNC_DRAW.0 as u32;
        let depth = D3D12_BARRIER_SYNC_DEPTH_STENCIL.0 as u32;
        let compute = D3D12_BARRIER_SYNC_COMPUTE_SHADING.0 as u32;
        let p = Pattern { sync: [draw | compute, depth], access: [0x10, 0x200], layout: None };
        assert_eq!(p.blocking(), [draw, depth]);
        let inside = Pattern { sync: [compute, D3D12_BARRIER_SYNC_COPY.0 as u32], access: [0, 0], layout: None };
        assert_eq!(inside.blocking(), [0, 0]);
        // Every pattern `outside` names has a blocking bit on some side, and none that it does not.
        for s in [draw, depth, compute, draw | compute, D3D12_BARRIER_SYNC_RESOLVE.0 as u32] {
            for o in [compute, D3D12_BARRIER_SYNC_PIXEL_SHADING.0 as u32] {
                let p = Pattern { sync: [s, o], access: [0, 0], layout: None };
                let b = p.blocking();
                assert_eq!(super::super::twin_narrow::outside(p.sync), (b[0] | b[1]) != 0, "{s:#x} {o:#x}");
            }
        }
    }

    #[test]
    fn a_table_counts_by_pattern_and_keeps_at_most_sixteen_apart() {
        let mut t = Table::new();
        let p = |s: u32| Pattern { sync: [s, 0x80], access: [0x10, 0x10], layout: None };
        t.add(p(0x2), 1);
        t.add(p(0x2), 1);
        t.add(p(0x20), 1);
        assert_eq!(t.rows, vec![(p(0x2), 2), (p(0x20), 1)]);
        for i in 0..20u32 {
            t.add(p(0x1000_0000 | i << 4), 1);
        }
        assert_eq!(t.rows.len(), MOST_PATTERNS);
        assert_eq!(t.other, 20 + 2 - MOST_PATTERNS as u64);
        assert_eq!(t.total(), 23);
        // The same sync with another layout is another pattern.
        let mut e = Table::new();
        e.add(Pattern { sync: [0x2, 0x80], access: [0, 0], layout: Some([1, 2]) }, 1);
        e.add(Pattern { sync: [0x2, 0x80], access: [0, 0], layout: Some([1, 3]) }, 1);
        assert_eq!(e.rows.len(), 2);
    }

    #[test]
    fn the_run_merges_windows_and_sorts_most_first() {
        let a = Pattern { sync: [0x2, 0x80], access: [0x10, 0x10], layout: None };
        let b = Pattern { sync: [0x20, 0x80], access: [0x10, 0x10], layout: None };
        let mut w1 = Table::new();
        w1.add(a, 1);
        let mut w2 = Table::new();
        w2.add(b, 3);
        w2.add(a, 1);
        let mut run = Table::new();
        run.merge(&w1);
        run.merge(&w2);
        assert_eq!(run.sorted(), vec![(b, 3), (a, 2)]);
    }

    #[test]
    fn the_names_of_a_sync() {
        assert_eq!(sync_names(0), "NONE");
        assert_eq!(sync_names(0x2 | 0x80), "DRAW|COMPUTE_SHADING");
        assert_eq!(sync_names(0x4000_0000), "0x40000000");
    }

    #[test]
    fn an_empty_table_says_none() {
        assert_eq!(table_text("x", &Table::new(), Some(10)), "x: none");
    }
}
