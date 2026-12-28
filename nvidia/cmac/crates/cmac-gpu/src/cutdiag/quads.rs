//! G-P7-I2 of the cut plan (`CMAC_CUT_DIAG`): which code the draws with a quad sample mask really
//! run, by pipeline. For every draw whose quad sample mask leaves out pixels of the quad
//! (`crate::draw`'s `quad_pipeline`), by the program of its pipeline's last stage (the pixel
//! program, whose quad mask variant runs): the draws drawn with the variant, drawn whole (the
//! variant being made, or none), and hidden while it is made; and by the pixels of the quad the
//! mask enables (1 to 4). With `CMAC_SHADER_SAVE` the variants' code is saved beside the plain
//! translations (`.quad.dxil`, and `.lean.dxil` / `.lean-quad.dxil` for unpromoted forms), so an
//! offline compiler reads what the card runs.
//!
//! Each window (`cut diag quads`): the programs, most draws first (at most [`MOST_LISTED`]); the
//! black box's `cut_quads` (968, one per program listed).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Mutex;

/// Programs listed a window.
const MOST_LISTED: usize = 24;

/// How a draw with a quad sample mask was drawn.
#[derive(Clone, Copy)]
pub(crate) enum Drawn {
    Variant,
    Whole,
    Hidden,
}

#[derive(Default, Clone, Copy, Debug, PartialEq)]
struct Counts {
    /// Drawn with the variant, whole, hidden.
    drawn: [u64; 3],
    /// By the pixels the mask enables: 0 to 4.
    pixels: [u64; 5],
}

impl Counts {
    fn all(&self) -> u64 {
        self.drawn.iter().sum()
    }
}

static BY: Mutex<Option<HashMap<u64, Counts>>> = Mutex::new(None);

/// A draw with pixel program `program` whose quad sample mask enables `pixels` pixels of the quad
/// (`crate::draw`, `CMAC_CUT_DIAG` on), drawn as `how`.
pub(crate) fn drawn(program: u64, pixels: u32, how: Drawn) {
    let mut guard = BY.lock().unwrap_or_else(|e| e.into_inner());
    let c = guard.get_or_insert_with(HashMap::new).entry(program).or_default();
    c.drawn[how as usize] += 1;
    c.pixels[(pixels as usize).min(4)] += 1;
}

fn line(by: &[(u64, Counts)], frames: u64) -> String {
    let f = frames.max(1) as f64;
    let mut s = format!(
        "cut diag quads (G-P7-I2, CMAC_CUT_DIAG) over {frames} frames, draws with a quad sample mask that leaves out \
         pixels, by pixel program, a frame (with the variant / whole / hidden while it is made; by pixels enabled 1/2/3/4):"
    );
    for (p, c) in by {
        let _ = write!(
            s,
            " {p:016x} {:.1} / {:.1} / {:.1} ({:.1}/{:.1}/{:.1}/{:.1});",
            c.drawn[0] as f64 / f,
            c.drawn[1] as f64 / f,
            c.drawn[2] as f64 / f,
            c.pixels[1] as f64 / f,
            c.pixels[2] as f64 / f,
            c.pixels[3] as f64 / f,
            c.pixels[4] as f64 / f,
        );
    }
    s
}

/// The black box's `cut_quads` (968) for one program: the program; draws with the variant, whole,
/// hidden ×10 a frame and the frames (16 bits each); draws by pixels enabled 1 to 4 ×10 a frame
/// (16 bits each); draws by none ×10 a frame.
fn event(program: u64, c: &Counts, frames: u64) -> [u64; 4] {
    use super::{pack16, x10};
    [
        program,
        pack16([x10(c.drawn[0], frames), x10(c.drawn[1], frames), x10(c.drawn[2], frames), frames]),
        pack16([x10(c.pixels[1], frames), x10(c.pixels[2], frames), x10(c.pixels[3], frames), x10(c.pixels[4], frames)]),
        x10(c.pixels[0], frames),
    ]
}

fn ranked(m: HashMap<u64, Counts>) -> Vec<(u64, Counts)> {
    let mut by: Vec<(u64, Counts)> = m.into_iter().collect();
    by.sort_by(|a, b| b.1.all().cmp(&a.1.all()).then(a.0.cmp(&b.0)));
    by.truncate(MOST_LISTED);
    by
}

pub(crate) fn report(frames: u64, bb: bool) {
    let Some(m) = BY.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    let by = ranked(m);
    if by.is_empty() {
        return;
    }
    super::logged(line(&by, frames));
    if bb {
        for (p, c) in &by {
            crate::blackbox::note_cut_quads(event(*p, c, frames));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_rank_by_draws_and_lines_say_each_kind() {
        let mut m = HashMap::new();
        m.insert(1u64, Counts { drawn: [1, 0, 0], pixels: [0, 1, 0, 0, 0] });
        m.insert(2u64, Counts { drawn: [20, 10, 0], pixels: [0, 0, 30, 0, 0] });
        let by = ranked(m);
        assert_eq!(by[0].0, 2);
        let l = line(&by, 10);
        assert!(l.contains(" 0000000000000002 2.0 / 1.0 / 0.0 (0.0/3.0/0.0/0.0);"), "{l}");
        let e = event(2, &by[0].1, 10);
        assert_eq!(e[1], (20 << 48) | (10 << 32) | 10);
    }

    #[test]
    fn pixels_past_four_count_as_four() {
        drawn(0xfeed, 9, Drawn::Hidden);
        let m = BY.lock().unwrap().take().unwrap();
        assert_eq!(m[&0xfeed], Counts { drawn: [0, 0, 1], pixels: [0, 0, 0, 0, 1] });
    }
}
