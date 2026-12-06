//! A program's command times split by the work its pipeline statistics
//! count (`MUD_DRAW_STATS=1`, measurement only): a least-squares fit of
//! each command's ticks to a fixed part and a part per front-end lane,
//! per primitive drawn and per pixel shaded, none of them below 0.
//!
//! Commands overlap on the card, so the parts are estimates: what the
//! program's time rises by with each kind of work, over the window's
//! commands.

/// What a command's statistics count, in the order of a [`Fit`]'s parts
/// after the fixed one: vertex, mesh and amplification shader lanes, the
/// primitives the rasterizer was given, pixel shader invocations.
pub(crate) const WORK: [&str; 3] = ["front-end lanes", "primitives drawn", "pixels shaded"];

/// The fixed part and the parts of [`WORK`].
pub(crate) const PARTS: usize = WORK.len() + 1;

/// The sums a fit is made from.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Fit {
    xtx: [[f64; PARTS]; PARTS],
    xty: [f64; PARTS],
}

impl Fit {
    /// A command that did `work` ([`WORK`]) in `ticks`.
    pub(crate) fn add(&mut self, work: [u64; WORK.len()], ticks: u64) {
        let mut x = [1.0; PARTS];
        for (to, w) in x[1..].iter_mut().zip(work) {
            *to = w as f64;
        }
        for i in 0..PARTS {
            for j in 0..PARTS {
                self.xtx[i][j] += x[i] * x[j];
            }
            self.xty[i] += x[i] * ticks as f64;
        }
    }

    /// How many commands were added.
    pub(crate) fn n(&self) -> f64 {
        self.xtx[0][0]
    }

    /// The sums of each kind of [`WORK`] over the commands added.
    pub(crate) fn work(&self) -> [f64; WORK.len()] {
        [self.xtx[0][1], self.xtx[0][2], self.xtx[0][3]]
    }

    /// The ticks of the fixed part (a command) and per unit of each kind of
    /// [`WORK`], none below 0: a part the fit gives less than 0 is left out
    /// and the rest fitted again. `None` with fewer commands than parts or
    /// sums that do not decide them.
    pub(crate) fn solve(&self) -> Option<[f64; PARTS]> {
        if self.n() < PARTS as f64 {
            return None;
        }
        let mut kept = [true; PARTS];
        loop {
            let at: Vec<usize> = (0..PARTS).filter(|&i| kept[i]).collect();
            if at.is_empty() {
                return Some([0.0; PARTS]);
            }
            // (Each part scaled by its mean, so the sums are of one size.)
            let scale: Vec<f64> = at.iter().map(|&i| (self.xtx[0][i] / self.n()).max(1.0)).collect();
            let k = at.len();
            let mut a: Vec<Vec<f64>> = (0..k)
                .map(|r| {
                    let mut row: Vec<f64> = (0..k).map(|c| self.xtx[at[r]][at[c]] / (scale[r] * scale[c])).collect();
                    row.push(self.xty[at[r]] / scale[r]);
                    row
                })
                .collect();
            let most = (0..k).map(|i| a[i][i].abs()).fold(0.0, f64::max);
            for c in 0..k {
                let pivot = (c..k).max_by(|&x, &y| a[x][c].abs().total_cmp(&a[y][c].abs()))?;
                if a[pivot][c].abs() <= most * 1e-12 {
                    return None;
                }
                a.swap(c, pivot);
                for r in 0..k {
                    if r != c {
                        let f = a[r][c] / a[c][c];
                        for x in c..=k {
                            a[r][x] -= f * a[c][x];
                        }
                    }
                }
            }
            let got: Vec<f64> = (0..k).map(|i| a[i][k] / a[i][i] / scale[i]).collect();
            match (0..k).filter(|&i| got[i] < 0.0).min_by(|&x, &y| (got[x] * scale[x]).total_cmp(&(got[y] * scale[y]))) {
                Some(worst) => kept[at[worst]] = false,
                None => {
                    let mut out = [0.0; PARTS];
                    for (i, &p) in at.iter().enumerate() {
                        out[p] = got[i];
                    }
                    return Some(out);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Times made of a fixed part and parts per unit of work give those
    /// parts back; a part that would come out below 0 is left out.
    #[test]
    fn a_fit_gives_back_the_parts_times_are_made_of() {
        let mut f = Fit::default();
        for (lanes, prims, pixels) in [(128u64, 40u64, 900u64), (256, 90, 100), (64, 10, 5000), (512, 200, 2000), (128, 128, 0), (1024, 300, 40_000)] {
            let ticks = 50 + 2 * lanes + 3 * prims + pixels / 10;
            f.add([lanes, prims, pixels], ticks);
        }
        let got = f.solve().expect("decided");
        for (g, want) in got.iter().zip([50.0, 2.0, 3.0, 0.1]) {
            assert!((g - want).abs() < 1e-6, "{got:?}");
        }
        assert_eq!(f.n(), 6.0);
        assert_eq!(f.work()[2], 48_000.0);
        // Times that fall with the pixels: that part is left out, not < 0.
        let mut f = Fit::default();
        for (lanes, prims, pixels) in [(100u64, 7u64, 10u64), (200, 3, 5), (300, 9, 1), (400, 2, 0), (500, 6, 3), (600, 4, 8)] {
            f.add([lanes, prims, pixels], 10 + lanes - pixels);
        }
        let got = f.solve().expect("decided");
        assert!(got.iter().all(|&g| g >= 0.0), "{got:?}");
        assert_eq!(got[3], 0.0);
        assert_eq!(Fit::default().solve(), None);
    }
}
