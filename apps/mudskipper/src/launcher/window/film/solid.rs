//! The opening film's two solids: the mudskipper, cut along the edge of its
//! own picture, and the name, along its letters in the launcher's heading
//! face. An outline is swept along a bevel (a lip, a chamfer, a fillet and
//! the wall behind), and the face it goes round swells a little.
//!
//! The way they are built is Tequila's `launcher/src/logo3d.ts` (recompdev,
//! GPL-3.0-or-later), written anew in Rust for outlines that come from a
//! picture and a typeface in place of drawn ones. (2026-12-26, the owner:
//! (words left out).)

use std::collections::HashMap;

/// How far the bevel reaches in from the outline, and how deep a solid is.
pub(super) const TRIM: f32 = 3.25;
pub(super) const DEPTH: f32 = 24.0;

/// The bevel's cross section, from the face outwards: the distance to the
/// outline, the height, the tilt of the surface in degrees (0 faces the
/// viewer, 90 faces out) and the band (0 lip, 1 chamfer, 2 fillet, 3 to 4
/// wall).
const PROFILE: [[f32; 4]; 10] = [
    [-TRIM, 0.0, -48.0, 0.0],
    [-2.95, 0.34, -14.0, 0.0],
    [-2.62, 0.34, 20.0, 0.0],
    [-2.3, 0.1, 36.0, 1.0],
    [-0.8, -1.3, 50.0, 1.0],
    [-0.45, -1.62, 44.0, 2.0],
    [-0.12, -2.0, 66.0, 2.0],
    [0.0, -2.3, 90.0, 3.0],
    [0.0, 1.0 - DEPTH, 90.0, 4.0],
    [-1.0, -DEPTH, 140.0, 4.0],
];

/// A point of a solid: its place, its normal and the band it lies in.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(super) struct Vertex {
    pub place: [f32; 3],
    pub normal: [f32; 3],
    pub band: f32,
}

/// One solid, ready for the card.
pub(super) struct Solid {
    pub vertices: Vec<Vertex>,
    /// The bevel's and the walls' triangles.
    pub sides: Vec<u32>,
    /// Fans over the rims: every pixel an odd number of them covers is face.
    pub faces: Vec<u32>,
    /// The face's sheet: left, bottom, width and height.
    pub sheet: [f32; 4],
    /// How the face swells: its slopes over the sheet, row by row from the
    /// top, `cells` across and down.
    pub slopes: Vec<[f32; 2]>,
    pub cells: [usize; 2],
}

type Point = [f32; 2];

/// A closed outline as points in order.
pub(super) type Outline = Vec<Point>;

/// A point on an outline: where it is, the surface's normal there, and the
/// way the bevel's rings move from it (longer than one at a corner, so both
/// sides' rings meet).
#[derive(Clone, Copy)]
struct Ring {
    at: Point,
    normal: Point,
    out: Point,
}

fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: Point, b: Point) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

fn unit(v: Point) -> Point {
    let n = v[0].hypot(v[1]);
    if n > 1e-6 { [v[0] / n, v[1] / n] } else { [0.0, 0.0] }
}

fn area(points: &[Point]) -> f32 {
    (0..points.len()).map(|i| (points[i], points[(i + 1) % points.len()])).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum::<f32>() / 2.0
}

fn holds(points: &[Point], p: Point) -> bool {
    let mut inside = false;
    for i in 0..points.len() {
        let (a, b) = (points[i], points[(i + 1) % points.len()]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
    }
    inside
}

/// Turns every outline so that the solid lies on its left: round the outside
/// one way and round a hole the other. The normal outwards is on the right
/// then, for both.
fn turned(mut outlines: Vec<Outline>) -> Vec<Outline> {
    let within: Vec<usize> = (0..outlines.len()).map(|i| (0..outlines.len()).filter(|&j| j != i && holds(&outlines[j], outlines[i][0])).count()).collect();
    for (o, depth) in outlines.iter_mut().zip(within) {
        if (area(o) > 0.0) != (depth % 2 == 0) {
            o.reverse();
        }
    }
    outlines
}

/// The points between a corner's sides count as a corner from this turn on.
const CORNER: f32 = 0.90;

/// `points` without those so near a corner of the solid that a bevel `trim`
/// wide would run over the corner's other side there. (They lie on the sides
/// the corner itself ends, so the outline stays as it was.)
fn cleared(points: &[Point], trim: f32) -> Outline {
    let n = points.len();
    let ways: Vec<Point> = (0..n).map(|i| unit(sub(points[(i + 1) % n], points[i]))).collect();
    let corner = |i: usize| dot(ways[(i + n - 1) % n], ways[i]) <= CORNER;
    let mut near = vec![false; n];
    for i in (0..n).filter(|&i| corner(i)) {
        let (before, after) = (ways[(i + n - 1) % n], ways[i]);
        // (Into a hollow corner the bevel opens out: nothing meets there.)
        if before[0] * after[1] - before[1] * after[0] <= 0.0 {
            continue;
        }
        let along = dot(before, after);
        let reach = trim * ((1.0 - along) / (1.0 + along).max(1e-3)).sqrt().min(1.75);
        for forward in [true, false] {
            let (mut at, mut far) = (i, 0.0);
            loop {
                let next = if forward { (at + 1) % n } else { (at + n - 1) % n };
                let step = sub(points[next], points[at]);
                far += step[0].hypot(step[1]);
                if far >= reach || next == i || corner(next) {
                    break;
                }
                near[next] = true;
                at = next;
            }
        }
    }
    points.iter().zip(near).filter(|(_, near)| !near).map(|(p, _)| *p).collect()
}

fn rings(points: &[Point]) -> Vec<Ring> {
    let n = points.len();
    let mut out = Vec::with_capacity(n + 16);
    let right = |d: Point| [d[1], -d[0]];
    for i in 0..n {
        let at = points[i];
        let before = right(unit(sub(at, points[(i + n - 1) % n])));
        let after = right(unit(sub(points[(i + 1) % n], at)));
        let along = dot(before, after);
        let sum = [before[0] + after[0], before[1] + after[1]];
        if along > CORNER {
            let normal = unit(sum);
            out.push(Ring { at, normal, out: normal });
        } else {
            // (No longer than two, or a sharp point would run far out.)
            let mitre = unit(sum);
            let long = (1.0 / ((1.0 + along) / 2.0).max(0.25).sqrt()).min(2.0);
            let way = [mitre[0] * long, mitre[1] * long];
            out.push(Ring { at, normal: before, out: way });
            out.push(Ring { at, normal: after, out: way });
        }
    }
    out
}

/// How much of the bevel fits at each point, 0 to 1: the largest disc that
/// touches the outline there and stays inside. Only what lies across counts
/// where `facing` is under 1 (a letter's corner is no narrow place).
fn room(rings: &[Vec<Ring>], trim: f32, facing: f32) -> Vec<Vec<f32>> {
    let cell = |v: f32| (v / 8.0).floor() as i32;
    let mut grid: HashMap<(i32, i32), Vec<Ring>> = HashMap::new();
    for r in rings.iter().flatten() {
        grid.entry((cell(r.at[0]), cell(r.at[1]))).or_default().push(*r);
    }
    rings
        .iter()
        .map(|ring| {
            ring.iter()
                .map(|r| {
                    let mut radius = 99.0f32;
                    let (cx, cy) = (cell(r.at[0]), cell(r.at[1]));
                    for near in (-1..=1).flat_map(|x| (-1..=1).map(move |y| (cx + x, cy + y))).filter_map(|key| grid.get(&key)) {
                        for o in near {
                            let d = sub(o.at, r.at);
                            let inwards = -dot(d, r.normal);
                            if inwards > 0.001 && dot(o.normal, r.normal) < facing {
                                radius = radius.min(dot(d, d) / (2.0 * inwards));
                            }
                        }
                    }
                    (radius * 0.86 / trim).min(1.0)
                })
                .collect()
        })
        .collect()
}

/// How far apart the points of the sheet of slopes are.
const CELL: f32 = 2.0;

/// A solid of `outlines` (y upwards), its bevel `scale` times the profile's.
pub(super) fn build(outlines: Vec<Outline>, scale: f32, facing: f32) -> Solid {
    let outlines = turned(outlines.into_iter().filter(|o| o.len() > 4).collect());
    let loops: Vec<Vec<Ring>> = outlines.iter().map(|o| rings(&cleared(o, TRIM * scale))).collect();
    let rooms = room(&loops, TRIM * scale, facing);
    let steps = PROFILE.len();
    let mut s = Solid { vertices: Vec::new(), sides: Vec::new(), faces: Vec::new(), sheet: [0.0; 4], slopes: Vec::new(), cells: [0; 2] };
    let mut rims: Vec<Outline> = Vec::new();
    for (ring, room) in loops.iter().zip(&rooms) {
        let (first, n) = (s.vertices.len() as u32, ring.len());
        let mut rim = Vec::with_capacity(n);
        for (i, r) in ring.iter().enumerate() {
            let (before, after) = (room[(i + n - 1) % n], room[(i + 1) % n]);
            // (A narrow place narrows its neighbours' bevel too, or it would
            // show as a step.)
            let width = (room[i].min(before).min(after) + before + room[i] + after) / 4.0;
            let narrow = width.min(room[i]) * scale;
            for [offset, height, tilt, band] in PROFILE {
                let front = band < 4.0;
                let out = if front { offset * narrow } else { offset * scale };
                let z = if front && band < 3.0 { height * narrow } else { height * scale };
                let (sin, cos) = tilt.to_radians().sin_cos();
                s.vertices.push(Vertex { place: [r.at[0] + r.out[0] * out, r.at[1] + r.out[1] * out, z], normal: [r.normal[0] * sin, r.normal[1] * sin, cos], band });
            }
            let p = s.vertices[s.vertices.len() - steps].place;
            rim.push([p[0], p[1]]);
        }
        let at = |i: usize, step: usize| first + ((i % n) * steps + step) as u32;
        for i in 0..n {
            for step in 0..steps - 1 {
                let (v, w) = (at(i, step), at(i + 1, step));
                s.sides.extend([v, w, v + 1, v + 1, w, w + 1]);
            }
            if i > 0 && i + 1 < n {
                s.faces.extend([at(0, 0), at(i, 0), at(i + 1, 0)]);
            }
        }
        rims.push(rim);
    }
    swell(&mut s, &rims);
    s
}

/// The face swells a little: the slopes of a soap film stretched over it.
fn swell(s: &mut Solid, rims: &[Outline]) {
    let (mut low, mut high) = ([f32::MAX; 2], [f32::MIN; 2]);
    for p in rims.iter().flatten() {
        for axis in 0..2 {
            low[axis] = low[axis].min(p[axis]);
            high[axis] = high[axis].max(p[axis]);
        }
    }
    if low[0] > high[0] {
        return;
    }
    let cells = [0, 1].map(|axis| ((high[axis] - low[axis]) / CELL).ceil() as usize + 6);
    let [w, h] = cells;
    let left = low[0] - 3.0 * CELL;
    let top = high[1] + 3.0 * CELL;
    s.sheet = [left, top - h as f32 * CELL, w as f32 * CELL, h as f32 * CELL];
    s.cells = cells;
    let mut inside = Vec::new();
    for y in 1..h - 1 {
        let level = top - (y as f32 + 0.5) * CELL;
        let mut cuts: Vec<f32> = Vec::new();
        for o in rims {
            for i in 0..o.len() {
                let (a, b) = (o[i], o[(i + 1) % o.len()]);
                if (a[1] > level) != (b[1] > level) {
                    cuts.push((b[0] - a[0]) * (level - a[1]) / (b[1] - a[1]) + a[0]);
                }
            }
        }
        cuts.sort_by(f32::total_cmp);
        for pair in cuts.chunks_exact(2) {
            let from = ((pair[0] - left) / CELL - 0.5).ceil().max(1.0) as usize;
            let to = (((pair[1] - left) / CELL - 0.5).floor().max(0.0) as usize).min(w - 2);
            inside.extend((from..=to).map(|x| y * w + x));
        }
    }
    let mut film = vec![0.0f32; w * h];
    for _ in 0..18 {
        for &i in &inside {
            let level = (film[i - 1] + film[i + 1] + film[i - w] + film[i + w] + CELL * CELL) / 4.0;
            film[i] += 1.55 * (level - film[i]);
        }
        inside.reverse();
    }
    let mut slopes = vec![[0.0f32; 2]; w * h];
    let mut known = vec![0u8; w * h];
    for &i in &inside {
        known[i] = 1;
        slopes[i] = [(film[i + 1] - film[i - 1]) / (18.0 * CELL), (film[i - w] - film[i + w]) / (18.0 * CELL)];
    }
    // Carried a little over the edge, where the picture is still read...
    let border = |i: usize| i < w || i >= w * (h - 1) || i % w == 0 || i % w == w - 1;
    let around = |i: usize| [i - 1, i + 1, i - w, i + w, i - w - 1, i - w + 1, i + w - 1, i + w + 1];
    let (mut wide, mut edge) = (inside.clone(), inside);
    for _ in 0..3 {
        let mut next = Vec::new();
        for &i in edge.iter().filter(|i| !border(**i)) {
            for j in &around(i)[..4] {
                if known[*j] == 0 && !border(*j) {
                    known[*j] = 2;
                    next.push(*j);
                }
            }
        }
        for &j in &next {
            let near: Vec<Point> = around(j).into_iter().filter(|k| known[*k] == 1).map(|k| slopes[k]).collect();
            let n = near.len().max(1) as f32;
            slopes[j] = [near.iter().map(|p| p[0]).sum::<f32>() / n, near.iter().map(|p| p[1]).sum::<f32>() / n];
        }
        for &j in &next {
            known[j] = 1;
        }
        wide.extend(&next);
        edge = next;
    }
    // ...and smoothed: the sheet is made of squares, the metal is not.
    for pass in 0..4 {
        let step = if pass % 2 == 1 { w } else { 1 };
        let rough = slopes.clone();
        for &i in wide.iter().filter(|i| !border(**i)) {
            if known[i - step] != 0 && known[i + step] != 0 {
                slopes[i] = [0, 1].map(|a| (rough[i - step][a] + 2.0 * rough[i][a] + rough[i + step][a]) / 4.0);
            }
        }
    }
    s.slopes = slopes;
}

/// The outlines of a picture's solid part, in pixels with y downwards, less
/// specks: where its opacity `alpha` (`w` x `h`) passes a half.
pub(super) fn trace(alpha: &[u8], w: usize, h: usize) -> Vec<Outline> {
    let value = |x: usize, y: usize| f32::from(alpha[y * w + x]) - 127.5;
    // An edge between two pixels: twice its first pixel's number, one more
    // where it goes down.
    let across = |x: usize, y: usize| 2 * (y * w + x);
    let down = |x: usize, y: usize| 2 * (y * w + x) + 1;
    let mut next: HashMap<usize, usize> = HashMap::new();
    for y in 0..h.saturating_sub(1) {
        for x in 0..w.saturating_sub(1) {
            let [a, b, c, d] = [value(x, y), value(x + 1, y), value(x + 1, y + 1), value(x, y + 1)].map(|v| v > 0.0);
            if a == b && b == c && c == d {
                continue;
            }
            let (top, right, bottom, left) = (across(x, y), down(x + 1, y), across(x, y + 1), down(x, y));
            // With the solid on the same side all the way round. (Two corners
            // across from each other are taken as apart.)
            let mut add = |from, to| {
                next.insert(from, to);
            };
            match (a, b, c, d) {
                (true, false, false, false) => add(top, left),
                (false, true, false, false) => add(right, top),
                (false, false, true, false) => add(bottom, right),
                (false, false, false, true) => add(left, bottom),
                (true, true, false, false) => add(right, left),
                (false, true, true, false) => add(bottom, top),
                (false, false, true, true) => add(left, right),
                (true, false, false, true) => add(top, bottom),
                (false, true, true, true) => add(left, top),
                (true, false, true, true) => add(top, right),
                (true, true, false, true) => add(right, bottom),
                (true, true, true, false) => add(bottom, left),
                (true, false, true, false) => {
                    add(top, left);
                    add(bottom, right);
                }
                (false, true, false, true) => {
                    add(right, top);
                    add(left, bottom);
                }
                _ => {}
            }
        }
    }
    let place = |edge: usize| -> Point {
        let (x, y) = (edge / 2 % w, edge / 2 / w);
        let from = value(x, y);
        if edge % 2 == 0 {
            [x as f32 + from / (from - value(x + 1, y)), y as f32]
        } else {
            [x as f32, y as f32 + from / (from - value(x, y + 1))]
        }
    };
    let mut starts: Vec<usize> = next.keys().copied().collect();
    starts.sort_unstable();
    let mut out = Vec::new();
    for start in starts {
        let mut points = Vec::new();
        let mut at = start;
        while let Some(to) = next.remove(&at) {
            points.push(place(at));
            at = to;
        }
        if at == start && points.len() > 8 && area(&points).abs() > 80.0 {
            out.push(points);
        }
    }
    out
}

/// `points` evenly spaced, about `gap` apart, after `rounds` of smoothing.
pub(super) fn even(points: &[Point], gap: f32, rounds: usize) -> Outline {
    let mut soft = points.to_vec();
    for _ in 0..rounds {
        let n = soft.len();
        let was = soft.clone();
        for i in 0..n {
            soft[i] = [0, 1].map(|a| (was[(i + n - 1) % n][a] + 2.0 * was[i][a] + was[(i + 1) % n][a]) / 4.0);
        }
    }
    let n = soft.len();
    let long: f32 = (0..n).map(|i| sub(soft[(i + 1) % n], soft[i])).map(|d| d[0].hypot(d[1])).sum();
    let count = ((long / gap).round() as usize).max(8);
    let step = long / count as f32;
    let (mut out, mut due) = (Vec::with_capacity(count), 0.0);
    for i in 0..n {
        let (a, d) = (soft[i], sub(soft[(i + 1) % n], soft[i]));
        let part = d[0].hypot(d[1]);
        while due < part && out.len() < count {
            out.push([a[0] + d[0] * due / part, a[1] + d[1] * due / part]);
            due += step;
        }
        due -= part;
    }
    out
}

/// `points` as straight lines no further than `off` from them, with the
/// corners they were traced from (a pixel's edge cuts each short), every line
/// in parts about `gap` long.
pub(super) fn cornered(points: &[Point], off: f32, gap: f32) -> Outline {
    let n = points.len();
    let far = |a: Point, b: Point, p: Point| {
        let (way, to) = (sub(b, a), sub(p, a));
        let long = way[0].hypot(way[1]);
        if long < 1e-6 { to[0].hypot(to[1]) } else { (way[0] * to[1] - way[1] * to[0]).abs() / long }
    };
    // The two points of it that lie furthest apart are corners or as good.
    let away = |from: Point| (0..n).max_by(|&a, &b| dot(sub(points[a], from), sub(points[a], from)).total_cmp(&dot(sub(points[b], from), sub(points[b], from)))).unwrap_or(0);
    let first = away(points[0]);
    let second = away(points[first]);
    let mut kept = vec![false; n];
    (kept[first], kept[second]) = (true, true);
    let mut spans = vec![(first, second), (second, first)];
    while let Some((a, b)) = spans.pop() {
        let between = (b + n - a) % n;
        let worst = (1..between).map(|i| (a + i) % n).map(|i| (far(points[a], points[b], points[i]), i)).max_by(|x, y| x.0.total_cmp(&y.0));
        if let Some((_, i)) = worst.filter(|w| w.0 > off) {
            kept[i] = true;
            spans.extend([(a, i), (i, b)]);
        }
    }
    let mut lines: Outline = points.iter().zip(kept).filter(|(_, k)| *k).map(|(p, _)| *p).collect();
    // A corner that was cut short: a very short line between two that turn.
    let mut i = 0;
    while lines.len() > 4 && i < lines.len() {
        let m = lines.len();
        let [p, a, b, q] = [lines[(i + m - 1) % m], lines[i], lines[(i + 1) % m], lines[(i + 2) % m]];
        let (into, on) = (unit(sub(a, p)), unit(sub(q, b)));
        let (short, turn) = (sub(b, a), into[0] * on[1] - into[1] * on[0]);
        if short[0].hypot(short[1]) < 8.0 * off && dot(into, on) < CORNER && turn.abs() > 0.2 {
            let along = (short[0] * on[1] - short[1] * on[0]) / turn;
            if along.abs() < 16.0 * off {
                lines[i] = [a[0] + into[0] * along, a[1] + into[1] * along];
                lines.remove((i + 1) % m);
                i = i.saturating_sub(1);
                continue;
            }
        }
        i += 1;
    }
    let mut out = Vec::new();
    for i in 0..lines.len() {
        cut(lines[i], &[lines[(i + 1) % lines.len()]], gap, &mut out);
    }
    out
}
/// A curve or a line of a letter, cut into parts about `gap` long. The last
/// point is the next part's first and is left out.
pub(super) fn cut(from: Point, to: &[Point], gap: f32, out: &mut Outline) {
    let at = |t: f32| -> Point {
        match to {
            [b, c, d] => {
                let u = 1.0 - t;
                [0, 1].map(|i| u * u * u * from[i] + 3.0 * u * u * t * b[i] + 3.0 * u * t * t * c[i] + t * t * t * d[i])
            }
            [.., end] => [0, 1].map(|i| from[i] + (end[i] - from[i]) * t),
            [] => from,
        }
    };
    let mut long = 0.0;
    let mut last = from;
    for p in to {
        let d = sub(*p, last);
        long += d[0].hypot(d[1]);
        last = *p;
    }
    if long < 1e-3 {
        return;
    }
    // (A curve in four at least, or it would look like corners.)
    let parts = ((long / gap).ceil() as usize).max(if to.len() == 3 { 4 } else { 1 });
    out.extend((0..parts).map(|i| at(i as f32 / parts as f32)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: f32, y: f32, side: f32) -> Outline {
        let corners = [[x, y], [x + side, y], [x + side, y + side], [x, y + side]];
        let mut out = Vec::new();
        for i in 0..4 {
            cut(corners[i], &[corners[(i + 1) % 4]], 2.0, &mut out);
        }
        out
    }

    /// A square with a hole: the bevel goes in from the outside and in from
    /// the hole, the corners' two sides meet, and the walls stand on the
    /// outline.
    #[test]
    fn a_solid_is_bevelled_into_its_own_shape() {
        let s = build(vec![square(0.0, 0.0, 60.0), square(20.0, 20.0, 20.0)], 1.0, -0.2);
        let steps = PROFILE.len();
        assert_eq!(s.vertices.len() % steps, 0);
        for ring in s.vertices.chunks_exact(steps) {
            let (rim, wall) = (ring[0].place, ring[7].place);
            let outer = !(19.0..=41.0).contains(&wall[0]) || !(19.0..=41.0).contains(&wall[1]);
            let within = |v: f32, a: f32, b: f32| v > a - 0.01 && v < b + 0.01;
            if outer {
                assert!(within(rim[0], TRIM, 60.0 - TRIM) && within(rim[1], TRIM, 60.0 - TRIM), "{rim:?}");
            } else {
                assert!(!(20.0 - TRIM + 0.01..40.0 + TRIM - 0.01).contains(&rim[0]) || !(20.0 - TRIM + 0.01..40.0 + TRIM - 0.01).contains(&rim[1]), "{rim:?}");
            }
            assert_eq!((rim[2], wall[2]), (0.0, -2.3));
        }
        assert!(s.sides.iter().chain(&s.faces).all(|i| (*i as usize) < s.vertices.len()));
        // The face leans outwards at its edges and is level in the middle of
        // a side.
        let [w, _] = s.cells;
        let slope = |x: f32, y: f32| s.slopes[((s.sheet[1] + s.sheet[3] - y) / CELL) as usize * w + ((x - s.sheet[0]) / CELL) as usize];
        assert!(slope(5.0, 30.0)[0] > 0.0 && slope(55.0, 30.0)[0] < 0.0, "{:?} {:?}", slope(5.0, 30.0), slope(55.0, 30.0));
    }

    /// A square traced from a picture has its four corners back, sharp.
    #[test]
    fn a_traced_square_has_its_corners() {
        let (w, h) = (100, 100);
        let alpha: Vec<u8> = (0..w * h).map(|i| (i % w, i / w)).map(|(x, y)| if (20..70).contains(&x) && (30..80).contains(&y) { 255 } else { 0 }).collect();
        let found = trace(&alpha, w, h);
        assert_eq!(found.len(), 1);
        let o = cornered(&found[0], 0.3, 5.0);
        for corner in [[19.5, 29.5], [69.5, 29.5], [69.5, 79.5], [19.5, 79.5]] {
            assert!(o.iter().any(|p| (p[0] - corner[0]).abs() < 0.05 && (p[1] - corner[1]).abs() < 0.05), "{corner:?} in {o:?}");
        }
        assert!((area(&o).abs() - 2500.0).abs() < 1.0 && o.len() == 40, "{} points", o.len());
    }
    /// A disc in a picture is one outline about as long as its edge, evenly
    /// cut; a speck is none.
    #[test]
    fn a_picture_is_traced_along_its_edge() {
        let (w, h) = (128, 128);
        let mut alpha = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                let d = (x as f32 - 64.0).hypot(y as f32 - 64.0);
                alpha[y * w + x] = ((40.5 - d).clamp(0.0, 1.0) * 255.0) as u8;
            }
        }
        alpha[3 * w + 3] = 255;
        let found = trace(&alpha, w, h);
        assert_eq!(found.len(), 1);
        let round = even(&found[0], 4.0, 2);
        assert!((60..=66).contains(&round.len()), "{}", round.len());
        assert!(round.iter().all(|p| ((p[0] - 64.0).hypot(p[1] - 64.0) - 40.0).abs() < 0.6));
    }

    /// A stroke thinner than two bevels has a bevel that fits it.
    #[test]
    fn a_thin_stroke_keeps_a_face() {
        let mut thin = Vec::new();
        let corners = [[0.0, 0.0], [50.0, 0.0], [50.0, 4.0], [0.0, 4.0]];
        for i in 0..4 {
            cut(corners[i], &[corners[(i + 1) % 4]], 2.0, &mut thin);
        }
        let s = build(vec![thin], 1.0, -0.2);
        let middle: Vec<&Vertex> = s.vertices.chunks_exact(PROFILE.len()).map(|r| &r[0]).filter(|v| (20.0..30.0).contains(&v.place[0])).collect();
        assert!(!middle.is_empty() && middle.iter().all(|v| v.place[1] > 0.5 && v.place[1] < 3.5 && (v.place[1] - 2.0).abs() > 0.1), "{middle:?}");
    }
}
