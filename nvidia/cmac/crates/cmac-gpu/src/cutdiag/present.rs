//! PO-M0 / PO-M8 of the cut plan (`CMAC_CUT_DIAG`): which present path runs. At each present
//! (`crate::host`'s present recording): whether the picture is copied whole into the back buffer
//! or drawn, the interface planes drawn over it, whether the layer's panel shows, whether a
//! frame-generation interface target is kept apart, and whether a warped picture took the
//! picture's place. Each window a line (`cut diag present`) with every path seen and its frames,
//! and the black box's `cut_present` (969). Nothing of the present changes.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Mutex;

/// One present's path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Path {
    pub(crate) whole: bool,
    pub(crate) planes: u8,
    pub(crate) panel: bool,
    pub(crate) apart: bool,
    pub(crate) warped: bool,
}

impl Path {
    /// Its bits: whole 1, panel 2, apart 4, warped 8, planes (at most 15) from bit 4.
    fn bits(self) -> u64 {
        u64::from(self.whole)
            | u64::from(self.panel) << 1
            | u64::from(self.apart) << 2
            | u64::from(self.warped) << 3
            | u64::from(self.planes.min(15)) << 4
    }

    fn text(self) -> String {
        format!(
            "{}, {} planes over, panel {}, apart {}, warped {}",
            if self.whole { "copied whole" } else { "drawn" },
            self.planes,
            if self.panel { "shown" } else { "hidden" },
            if self.apart { "yes" } else { "no" },
            if self.warped { "yes" } else { "no" },
        )
    }
}

static PATHS: Mutex<Option<HashMap<Path, u64>>> = Mutex::new(None);

/// A present took `path` (`crate::host`, `CMAC_CUT_DIAG` on).
pub(crate) fn presented(path: Path) {
    *PATHS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).entry(path).or_default() += 1;
}

fn ranked(m: HashMap<Path, u64>) -> Vec<(Path, u64)> {
    let mut by: Vec<(Path, u64)> = m.into_iter().collect();
    by.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    by
}

fn line(by: &[(Path, u64)], frames: u64) -> String {
    let mut s = format!("cut diag present (PO-M0, PO-M8, CMAC_CUT_DIAG) over {frames} frames, the paths taken (presents):");
    for (p, n) in by {
        let _ = write!(s, " {} ({n});", p.text());
    }
    s
}

/// The black box's `cut_present` (969): the most taken path's bits and its presents (high 32, low
/// 32); the second's the same; the paths seen and the frames (high 32, low 32); all presents.
fn event(by: &[(Path, u64)], frames: u64) -> [u64; 4] {
    use super::pack32;
    let at = |i: usize| by.get(i).map_or(0, |(p, n)| pack32(p.bits(), *n));
    [at(0), at(1), pack32(by.len() as u64, frames), by.iter().map(|(_, n)| n).sum()]
}

pub(crate) fn report(frames: u64, bb: bool) {
    let Some(m) = PATHS.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    let by = ranked(m);
    if by.is_empty() {
        return;
    }
    super::logged(line(&by, frames));
    if bb {
        crate::blackbox::note_cut_present(event(&by, frames));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_rank_by_presents_and_pack_their_bits() {
        let drawn = Path { whole: false, planes: 2, panel: false, apart: true, warped: false };
        let whole = Path { whole: true, planes: 0, panel: true, apart: false, warped: false };
        let mut m = HashMap::new();
        m.insert(whole, 3);
        m.insert(drawn, 9);
        let by = ranked(m);
        assert_eq!(by[0].0, drawn);
        assert_eq!(drawn.bits(), 0b10_0100);
        let l = line(&by, 12);
        assert!(l.contains(" drawn, 2 planes over, panel hidden, apart yes, warped no (9); copied whole"), "{l}");
        let e = event(&by, 12);
        assert_eq!(e[0], (0b10_0100 << 32) | 9);
        assert_eq!((e[2], e[3]), ((2 << 32) | 12, 12));
    }
}
