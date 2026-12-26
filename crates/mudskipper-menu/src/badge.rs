//! The badge of an achievement, the same in the NVIDIA engine's F1 menu, its pop-up and the
//! launcher (2026-12-22). Mudskipper's own drawing: a coin with a scalloped edge in its tier's
//! metal and a mudskipper over two waves on it; a ring that fills for one under way; a lock for
//! one not begun; a question mark for a secret one. No picture is loaded or copied from
//! anywhere: every pixel is worked out here from shapes, at the size asked for.
//!
//! Pixels are red, green, blue and straight alpha.

use crate::achievements::{Row, Tier};

/// What a badge shows.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Done(Metal),
    /// Under way, by its percentage.
    Going(Metal, u8),
    Locked,
    Secret,
}

/// A tier's metal ([`Tier`] with what a map's key needs).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Metal {
    Bronze,
    Silver,
    Gold,
    Crown,
}

impl std::convert::From<Tier> for Metal {
    fn from(t: Tier) -> Self {
        match t {
            Tier::Bronze => Metal::Bronze,
            Tier::Silver => Metal::Silver,
            Tier::Gold => Metal::Gold,
            Tier::Crown => Metal::Crown,
        }
    }
}

impl Metal {
    /// Its light and its deep colour.
    pub fn colours(self) -> ([u8; 3], [u8; 3]) {
        match self {
            Metal::Bronze => ([255, 200, 160], [186, 104, 78]),
            Metal::Silver => ([240, 244, 252], [138, 150, 182]),
            Metal::Gold => ([255, 232, 160], [226, 150, 48]),
            Metal::Crown => ([176, 246, 226], [246, 138, 178]),
        }
    }
}

impl Kind {
    /// The badge of a list's row; a secret one that may be read (`open`) shows as any other.
    pub fn of(row: &Row, open: bool) -> Kind {
        let metal = row.tier().into();
        match row.seen.percent {
            100 => Kind::Done(metal),
            _ if row.covered() && !open => Kind::Secret,
            0 => Kind::Locked,
            p => Kind::Going(metal, p),
        }
    }
}

type V = [f32; 3];

fn v(c: [u8; 3]) -> V {
    c.map(f32::from)
}

fn mix(a: V, b: V, t: f32) -> V {
    let t = t.clamp(0.0, 1.0);
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// The mudskipper and its waves, in a square from -1 to 1 with y downwards.
fn fish(x: f32, y: f32) -> bool {
    let (x, y) = (x / 0.92, (y + 0.03) / 0.92);
    // Two waves under it.
    let wave = |half: f32, at: f32| x.abs() < half && (y - at - 0.035 * (x * 13.0).sin()).abs() < 0.03;
    if wave(0.46, 0.34) || wave(0.27, 0.46) {
        return true;
    }
    // The eye stands up out of the head, its pupil cut out.
    let ball = |cx: f32, cy: f32, r: f32| (x - cx).powi(2) + (y - cy).powi(2) < r * r;
    if ball(0.275, -0.155, 0.045) {
        return false;
    }
    if ball(0.255, -0.145, 0.1) || ball(0.12, -0.12, 0.065) {
        return true;
    }
    // The mouth and the gill, cut out.
    if (x > 0.27 && (y - 0.09 - (x - 0.27) * 0.12).abs() < 0.013) || ((x - 0.02).hypot(y - 0.05) - 0.12).abs() < 0.014 && x > 0.07 && y.abs() < 0.13 {
        return false;
    }
    let mid = 0.06;
    let half = if x > 0.08 {
        let u = (x - 0.08) / 0.34;
        if u >= 1.0 { 0.0 } else { 0.17 * (1.0 - u * u * u).sqrt() }
    } else if x > -0.36 {
        0.04 + 0.13 * ((x + 0.36) / 0.44).powf(0.75)
    } else if x > -0.56 {
        // The tail's fan.
        let u = (-0.36 - x) / 0.2;
        0.04 + 0.15 * u * (1.2 - 0.35 * u)
    } else {
        0.0
    };
    if (y - mid).abs() < half {
        return true;
    }
    // The back fin, a sail with a notch.
    let along = (x + 0.27) / 0.33;
    if (0.0..1.0).contains(&along) {
        let top = mid - half - 0.17 * (along * std::f32::consts::PI).sin().powf(0.6) * (1.0 - 0.35 * along);
        let slit = ((along * 4.0).fract() - 0.5).abs() < 0.07 && y < mid - half - 0.03;
        return y > top && y < mid && !slit;
    }
    // The fin it walks on.
    let (fx, fy) = (x - 0.05, y - 0.2);
    fy > 0.0 && fy < 0.09 && (fx + fy * 0.8).abs() < 0.075
}

/// A padlock.
fn lock(x: f32, y: f32) -> bool {
    let shackle = {
        let d = x.hypot(y + 0.14);
        (d < 0.23 && d > 0.145 && y < -0.13) || ((-0.13..0.02).contains(&y) && x.abs() > 0.145 && x.abs() < 0.23)
    };
    let (qx, qy) = ((x.abs() - 0.24).max(0.0), ((y - 0.18).abs() - 0.14).max(0.0));
    let body = qx.hypot(qy) < 0.07;
    let hole = x.hypot(y - 0.15) < 0.06 || (x.abs() < 0.025 && y > 0.15 && y < 0.28);
    shackle || (body && !hole)
}

/// A question mark.
fn question(x: f32, y: f32) -> bool {
    let (cx, cy, r, t) = (0.0f32, -0.15f32, 0.19f32, 0.062f32);
    let (dx, dy) = (x - cx, y - cy);
    let ring = (dx.hypot(dy) - r).abs() < t && !(dx < 0.0 && dy > 0.0);
    let start = (x + r).hypot(y - cy) < t;
    let stem = x.abs() < t && y > cy + r - t && y < 0.19;
    ring || start || stem || x.hypot(y - 0.36) < 0.078
}

/// The badge of `kind`, `size` pixels square.
pub fn paint(kind: Kind, size: u32) -> Vec<[u8; 4]> {
    // Nine looks a pixel where edges are, which smooths them.
    const N: u32 = 3;
    let plum: V = [52.0, 32.0, 68.0];
    let deep: V = [27.0, 17.0, 38.0];
    let track: V = [112.0, 96.0, 130.0];
    let half = size as f32 / 2.0;
    let mut out = Vec::with_capacity((size * size) as usize);
    let look = |x: f32, y: f32| -> Option<V> {
        let r = x.hypot(y);
        if r > 1.0 {
            return None;
        }
        let inner = |light: V| mix(mix(plum, light, 0.10), deep, (y + 0.8) / 1.6);
        match kind {
            Kind::Done(metal) => {
                let (light, dark) = metal.colours();
                let (light, dark) = (v(light), v(dark));
                let edge = 0.955 + 0.042 * (y.atan2(x) * 14.0).cos();
                if r > edge {
                    return None;
                }
                let shine = mix(light, dark, (y * 0.75 + x * 0.3 + 0.75) / 1.5);
                if r > 0.80 {
                    return Some(shine);
                }
                if r > 0.765 {
                    return Some(mix(dark, deep, 0.45));
                }
                if fish(x / 0.86, y / 0.86) {
                    return Some(mix(light, dark, (y + 0.35) / 1.5));
                }
                Some(mix(inner(light), dark, 0.10 * (1.0 - r)))
            }
            Kind::Going(metal, percent) => {
                if r > 0.97 {
                    return None;
                }
                if r > 0.82 {
                    // From the top, with the clock.
                    let turn = (x.atan2(-y) / std::f32::consts::TAU).rem_euclid(1.0);
                    let (light, dark) = ([255.0, 188.0, 157.0], [246.0, 138.0, 178.0]);
                    return Some(if turn < f32::from(percent.min(100)) / 100.0 { mix(dark, light, turn * 1.6) } else { mix(track, deep, 0.55) });
                }
                if r > 0.775 {
                    return Some(deep);
                }
                let (light, _) = metal.colours();
                if fish(x / 0.86, y / 0.86) {
                    return Some(mix(v(light), plum, 0.45));
                }
                Some(inner(v(light)))
            }
            Kind::Locked | Kind::Secret => {
                if r > 0.95 {
                    return None;
                }
                if r > 0.875 {
                    return Some(mix(track, deep, 0.35));
                }
                let mark = if kind == Kind::Secret { question(x, y) } else { lock(x, y * 0.98 + 0.03) };
                Some(if mark { mix(track, [222.0, 198.0, 228.0], 0.45) } else { mix(inner(track), deep, 0.25) })
            }
        }
    };
    for py in 0..size {
        for px in 0..size {
            let (mut sum, mut hit) = ([0.0f32; 3], 0u32);
            for sy in 0..N {
                for sx in 0..N {
                    let at = |p: u32, s: u32| (p as f32 + (s as f32 + 0.5) / N as f32 - half) / half;
                    if let Some(c) = look(at(px, sx), at(py, sy)) {
                        hit += 1;
                        for i in 0..3 {
                            sum[i] += c[i];
                        }
                    }
                }
            }
            out.push(if hit == 0 {
                [0; 4]
            } else {
                let c = sum.map(|s| (s / hit as f32).round().clamp(0.0, 255.0) as u8);
                [c[0], c[1], c[2], (hit * 255 / (N * N)) as u8]
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::achievements::{self, How, Seen, Store};

    const KINDS: [Kind; 9] = [
        Kind::Done(Metal::Bronze),
        Kind::Done(Metal::Silver),
        Kind::Done(Metal::Gold),
        Kind::Done(Metal::Crown),
        Kind::Going(Metal::Bronze, 11),
        Kind::Going(Metal::Silver, 50),
        Kind::Going(Metal::Gold, 96),
        Kind::Locked,
        Kind::Secret,
    ];

    #[test]
    fn every_badge_is_round_and_its_own() {
        for size in [1u32, 2, 24, 40, 68, 220] {
            let all: Vec<_> = KINDS.iter().map(|k| paint(*k, size)).collect();
            for (kind, px) in KINDS.iter().zip(&all) {
                assert_eq!(px.len(), (size * size) as usize);
                if size >= 24 {
                    assert_eq!(px[0][3], 0, "{kind:?}: its corners are clear");
                    assert_eq!(px[(size * size / 2 + size / 2) as usize][3], 255, "{kind:?}: its middle is solid");
                }
            }
            if size >= 24 {
                for (i, a) in all.iter().enumerate() {
                    assert!(all[i + 1..].iter().all(|b| a != b), "{:?} at {size}", KINDS[i]);
                }
            }
        }
        assert!(paint(Kind::Locked, 0).is_empty());
    }

    #[test]
    fn a_rows_badge_is_by_its_state() {
        let seen = |percent, how| Seen { percent, how };
        let s = Store {
            first_look: None,
            seen: [(1, seen(100, How::Before)), (41, seen(3, How::Open)), (12, seen(0, How::Open))].into(),
        };
        let of = |id, open| Kind::of(&achievements::row(&s, id), open);
        assert_eq!(of(1, false), Kind::Done(Metal::Bronze));
        assert_eq!(of(41, false), Kind::Going(Metal::Silver, 3));
        assert_eq!((of(12, false), of(12, true)), (Kind::Secret, Kind::Locked));
        assert_eq!(of(19, false), Kind::Locked);
        assert_eq!(of(achievements::CROWN, false), Kind::Going(Metal::Crown, 1));
    }

    /// A sheet of all of them, large and small, where `MUD_MENU_SHOT` names a folder.
    #[test]
    fn badges_as_a_picture() {
        let Some(dir) = std::env::var_os("MUD_MENU_SHOT") else { return };
        let (w, h) = (KINDS.len() * 190, 280usize);
        let mut px = vec![[35u8, 22, 48]; w * h];
        for (i, kind) in KINDS.iter().enumerate() {
            for (size, x0, y0) in [(170usize, i * 190 + 10, 10usize), (68, i * 190 + 10, 195), (44, i * 190 + 100, 207)] {
                for (j, p) in paint(*kind, size as u32).iter().enumerate() {
                    let to = &mut px[(y0 + j / size) * w + x0 + j % size];
                    let a = u32::from(p[3]);
                    *to = std::array::from_fn(|n| ((u32::from(p[n]) * a + u32::from(to[n]) * (255 - a)) / 255) as u8);
                }
            }
        }
        let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
        ppm.extend(px.iter().flatten());
        std::fs::write(std::path::Path::new(&dir).join("badges.ppm"), ppm).unwrap();
    }
}
