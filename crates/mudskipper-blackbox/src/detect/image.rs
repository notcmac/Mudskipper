//! The image anomaly detector (2026-12-18): a small thumbnail of each
//! presented picture (RGBA8, about 480x270) in, the wrong-looking parts out.
//! Pure Rust, no D3D: the GPU side copies the thumbnails and hands them over.
//!
//! The picture is cut into a [`COLS`] x [`ROWS`] grid; each cell is
//! summarised once ([`summarise`]: mean colour, how textured it is, how many
//! of its pixels are magenta / saturated blue / saturated green). Then:
//!
//! - [`Kind::Magenta`]: magenta pixels (red and blue high, green low: what a
//!   NaN or a missing texture shows) in a cell; [`Stream`]: only when absent
//!   from that cell the picture before and after (a flash; static magenta
//!   is the title's UI, 2026-12-18).
//! - [`Kind::Blue`] / [`Kind::Green`]: saturated blue or green filling part of
//!   a cell for 1 to [`MAX_COLOUR_RUN`] frames, absent from that cell and its
//!   neighbours the frame before and the frame after (a moving blue car or a
//!   green sign is in a neighbour cell before or after; the sky is skipped).
//! - [`Kind::Black`] / [`Kind::White`]: a flat black or white cell for 1 to
//!   [`MAX_FLAT_RUN`] frames where the same cell is textured before and after.
//! - [`Kind::Blip`]: a cell unlike both the frame before and the frame after
//!   (which agree), for 1 to [`MAX_BLIP_RUN`] frames, whose look is not in a
//!   neighbour cell before or after (not something moving past); the
//!   recording's `flashes()` with a motion check.
//! - [`Kind::FrameBlip`]: over half the cells blip at once (the whole picture
//!   flashed).
//!
//! [`analyse`] looks at one picture and the one before (magenta, and colour
//! or flat blocks that just appeared, unconfirmed); [`Stream`] keeps a few
//! pictures and reports confirmed runs once the picture after them comes.
//! Hits of one kind and run in touching cells are merged into one
//! [`Anomaly`]. [`record`] stores one as an [`EventKind::ImageAnomaly`]
//! event; [`anomalies`] (a detector) turns those events into verdicts that
//! name the texture events (late finds, half-written uploads, stand-ins,
//! slots shown with another texture) within [`NEAR_FRAMES`] frames.

use super::{Severity, Step, Verdict, View};
use crate::payload::{pack_u16x4, unpack_u16x4};
use crate::schema::{Col, EventKind, EventRec, flags, unpack_fmt_w_h};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

/// Anomalies this long (µs) after a loading or UI-only frame are left out.
pub const AFTER_LOADING_US: u64 = 500_000;
/// A texture event kind or slot near (within [`NEAR_FRAMES`]) more than this
/// part of the frames is background, never named as an anomaly's cause.
const BACKGROUND_PART: f64 = 0.5;
/// … told over at least this many frames.
const BACKGROUND_FRAMES: f64 = 600.0;

/// The texture events that happen near most frames anyway (2026-12-18: the
/// 128x72 R32_FLOAT occlusion slots 113/115/117 of session-1797564062 were
/// "the likely cause" of every black block; StandInBegin and SlotShownOther
/// fired every frame), and the textures the title rewrites all the time.
struct Background {
    kinds: BTreeSet<u16>,
    slots: BTreeSet<(u64, u64)>,
}

impl Background {
    fn of(view: &View<'_>) -> Background {
        let (lo, hi) = match (view.frames.first(), view.frames.last()) {
            (Some(a), Some(b)) => (a.frame(), b.frame()),
            _ => (
                view.events.iter().map(|e| e.frame as u64).min().unwrap_or(0),
                view.events.iter().map(|e| e.frame as u64).max().unwrap_or(0),
            ),
        };
        // The game's frames (loading and UI-only ones left out) as a prefix
        // count over lo..=hi: a base rate over the drive, not the menus.
        let span = (hi - lo + 1) as usize;
        let mut game = vec![1u32; span];
        for f in view.frames.iter().filter(|f| f.get(Col::Flags) & flags::LOADING != 0) {
            if let Some(g) = f.frame().checked_sub(lo).and_then(|i| game.get_mut(i as usize)) {
                *g = 0;
            }
        }
        let mut prefix = vec![0u64; span + 1];
        for i in 0..span {
            prefix[i + 1] = prefix[i] + u64::from(game[i]);
        }
        let total = prefix[span] as f64;
        if total < BACKGROUND_FRAMES {
            // (Too short a view to tell a base rate.)
            return Background { kinds: BTreeSet::new(), slots: BTreeSet::new() };
        }
        let mut by_slot: HashMap<(u64, u64), Vec<u64>> = HashMap::new();
        for e in view.events.iter().filter(|e| suspect(e).is_some()) {
            by_slot.entry((e.p[0], e.p[1])).or_default().push(e.frame as u64);
        }
        // Game frames within NEAR_FRAMES of any of `frames`, as a part of all.
        let covered = |frames: &mut Vec<u64>| {
            frames.sort_unstable();
            frames.dedup();
            let (mut n, mut end) = (0u64, None::<u64>);
            for &f in frames.iter().filter(|&&f| (lo..=hi).contains(&f)) {
                let (a, b) = (f.saturating_sub(NEAR_FRAMES).max(lo), (f + NEAR_FRAMES).min(hi));
                let a = end.map_or(a, |e| a.max(e + 1));
                if b >= a {
                    n += prefix[(b - lo) as usize + 1] - prefix[(a - lo) as usize];
                    end = Some(b);
                }
            }
            n as f64 / total
        };
        let mut slots: BTreeSet<(u64, u64)> = by_slot
            .into_iter()
            .filter_map(|(k, mut f)| (f.len() as f64 * (2 * NEAR_FRAMES + 1) as f64 > total * BACKGROUND_PART && covered(&mut f) > BACKGROUND_PART).then_some(k))
            .collect();
        slots.extend(super::texture::half_written_rows(view).0.iter().filter(|r| super::texture::is_dynamic(r)).map(|r| (r.slot, r.address)));
        // Kinds near most frames on many slots, the busy slots left out.
        let mut by_kind: HashMap<u16, Vec<u64>> = HashMap::new();
        for e in view.events.iter().filter(|e| suspect(e).is_some() && !slots.contains(&(e.p[0], e.p[1]))) {
            by_kind.entry(e.kind).or_default().push(e.frame as u64);
        }
        let kinds = by_kind.into_iter().filter_map(|(k, mut f)| (covered(&mut f) > BACKGROUND_PART).then_some(k)).collect();
        Background { kinds, slots }
    }

    fn explains(&self, s: &Suspect) -> bool {
        self.kinds.contains(&s.kind) || self.slots.contains(&(s.slot, s.address))
    }
}

/// Grid columns.
pub const COLS: usize = 16;
/// Grid rows.
pub const ROWS: usize = 9;
/// Cells in the grid.
pub const CELLS: usize = COLS * ROWS;
/// Longest blue / green run reported (frames).
pub const MAX_COLOUR_RUN: usize = 6;
/// Longest flat black / white run reported (frames).
pub const MAX_FLAT_RUN: usize = 3;
/// Longest blip run reported (frames): a patch going through several wrong
/// looks (red-brown, black, lime) and back is one run.
pub const MAX_BLIP_RUN: usize = 6;
/// Texture events this many frames before or after an anomaly are cited.
pub const NEAR_FRAMES: u64 = 3;

/// Magenta pixels in a cell to count it (at 480x270 a cell is 30x30).
const MAGENTA_MIN_FRACTION: f32 = 0.008;
/// Blue / green pixels: part of a cell to count it present, and at most
/// this part of it before and after.
const COLOUR_PRESENT: f32 = 0.15;
const COLOUR_ABSENT: f32 = 0.05;
/// Flat: the luma's spread under this (0-255).
const FLAT_STD: f32 = 5.0;
/// Textured: the luma's spread at least this.
const TEXTURED_STD: f32 = 8.0;
const BLACK_LUMA: f32 = 16.0;
/// Blown-out white only: bright sky between girders reaches 240-247.
const WHITE_LUMA: f32 = 250.0;
/// A blip: unlike the frames before and after by more than this (the
/// largest channel difference of the cells' means, 0-255) …
const OTHERWISE: f32 = 56.0;
/// Cells on the picture's edge (things come in and go out there, and the
/// road under the camera moves fastest) need this much more.
const EDGE_MORE: f32 = 1.5;
/// … while those two differ by less than this part of it.
const AGREE: f32 = 0.5;
/// A neighbour cell this close to a blip cell's look (before or after)
/// explains it as motion.
const MOTION_MATCH: f32 = 0.5;
/// Over this part of the cells blipping at once: one [`Kind::FrameBlip`].
const FRAME_BLIP_PART: f32 = 0.5;
/// [`Stream`] reports nothing weaker (borderline flat or blue cells on
/// normal pictures scored 0.25-0.31).
pub const MIN_SCORE: f32 = 0.35;
/// Pictures further apart than this (frames) start the history again.
const MAX_GAP: u64 = 4;

/// One thumbnail: RGBA8, `w * h * 4` bytes, rows packed.
#[derive(Clone, Copy, Debug)]
pub struct Thumb<'a> {
    pub frame: u64,
    /// Session microseconds when it was presented.
    pub us: u64,
    pub w: u32,
    pub h: u32,
    pub rgba: &'a [u8],
}

/// What was seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Kind {
    Magenta = 1,
    Blue = 2,
    Green = 3,
    Black = 4,
    White = 5,
    Blip = 6,
    FrameBlip = 7,
}

impl Kind {
    pub const ALL: [Kind; 7] = [Kind::Magenta, Kind::Blue, Kind::Green, Kind::Black, Kind::White, Kind::Blip, Kind::FrameBlip];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Magenta => "magenta",
            Kind::Blue => "blue",
            Kind::Green => "green",
            Kind::Black => "black",
            Kind::White => "white",
            Kind::Blip => "blip",
            Kind::FrameBlip => "frame_blip",
        }
    }

    pub fn from_code(c: u64) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| *k as u64 == c)
    }

    /// In a verdict's title.
    fn title(self) -> &'static str {
        match self {
            Kind::Magenta => "Magenta blocks on screen (a missing texture or NaN colour)",
            Kind::Blue => "Saturated blue blocks flashed on screen",
            Kind::Green => "Saturated green blocks flashed on screen",
            Kind::Black => "Flat black blocks flashed on screen",
            Kind::White => "Flat white blocks flashed on screen",
            Kind::Blip => "Parts of the picture flashed wrong for a few frames",
            Kind::FrameBlip => "The whole picture flashed for a few frames",
        }
    }
}

/// A rectangle in thumbnail pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl Rect {
    /// Scaled from a `from_w` x `from_h` thumbnail to `to_w` x `to_h`.
    pub fn scaled(self, from: (u32, u32), to: (u32, u32)) -> (u32, u32, u32, u32) {
        let sx = |v: u16| (v as u64 * to.0 as u64 / from.0.max(1) as u64) as u32;
        let sy = |v: u16| (v as u64 * to.1 as u64 / from.1.max(1) as u64) as u32;
        (sx(self.x), sy(self.y), sx(self.w), sy(self.h))
    }
}

/// One finding on the pictures.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anomaly {
    /// The first picture it was on.
    pub frame: u64,
    pub us: u64,
    pub kind: Kind,
    /// Pictures it lasted (magenta: 1, a picture each).
    pub lasts: u8,
    /// Where, in thumbnail pixels (the merged cells' bounds).
    pub cell: Rect,
    /// Grid cells it covers.
    pub cells: u16,
    /// Its colour (the odd pixels' mean for magenta / blue / green, else the cells' mean).
    pub colour: [u8; 3],
    /// How sure / how strong, 0 to 1.
    pub score: f32,
}

impl Anomaly {
    /// [`EventKind::ImageAnomaly`]'s payload.
    pub fn payload(&self) -> [u64; 4] {
        [
            self.kind as u64 | (self.lasts as u64) << 8 | (self.cells.min(255) as u64) << 16 | (self.frame & 0xFFFF_FFFF) << 32,
            pack_u16x4(self.cell.x as u64, self.cell.y as u64, self.cell.w as u64, self.cell.h as u64),
            (self.colour[0] as u64) << 16 | (self.colour[1] as u64) << 8 | self.colour[2] as u64,
            ((self.score.clamp(0.0, 1.0) * 1000.0).round() as u64) | (self.us & 0xFFFF_FFFF_FFFF) << 16,
        ]
    }

    /// Read back from an event (`None`: another kind or an unknown code).
    pub fn from_event(e: &EventRec) -> Option<Anomaly> {
        if e.kind != EventKind::ImageAnomaly as u16 {
            return None;
        }
        let p = e.p;
        let kind = Kind::from_code(p[0] & 0xFF)?;
        let [x, y, w, h] = unpack_u16x4(p[1]);
        Some(Anomaly {
            frame: p[0] >> 32,
            us: p[3] >> 16,
            kind,
            lasts: (p[0] >> 8 & 0xFF) as u8,
            cells: (p[0] >> 16 & 0xFF) as u16,
            cell: Rect { x: x as u16, y: y as u16, w: w as u16, h: h as u16 },
            colour: [(p[2] >> 16) as u8, (p[2] >> 8) as u8, p[2] as u8],
            score: (p[3] & 0xFFFF) as f32 / 1000.0,
        })
    }

    /// One line: "blue 2f at 120,96 60x30 (3 cells) #2030c0 score 0.71".
    pub fn describe(&self) -> String {
        format!(
            "{} {}f at {},{} {}x{} ({} cell{}) #{:02x}{:02x}{:02x} score {:.2}",
            self.kind.name(),
            self.lasts,
            self.cell.x,
            self.cell.y,
            self.cell.w,
            self.cell.h,
            self.cells,
            if self.cells == 1 { "" } else { "s" },
            self.colour[0],
            self.colour[1],
            self.colour[2],
            self.score
        )
    }
}

/// Records an anomaly in the global black box (a no-op while it is off).
pub fn record(a: &Anomaly) -> crate::schema::EventId {
    crate::event(EventKind::ImageAnomaly, a.payload())
}

// ---- the per-picture summary ----

/// Pixel classes.
const MAG: usize = 0;
const BLUE: usize = 1;
const GREEN: usize = 2;

#[derive(Clone, Copy, Debug, Default)]
struct Cell {
    mean: [f32; 3],
    luma: f32,
    /// The luma's standard deviation.
    std: f32,
    /// Part of the cell's pixels of each class.
    part: [f32; 3],
    /// Those pixels' mean colour.
    colour: [[f32; 3]; 3],
}

/// One picture's cells.
#[derive(Clone, Debug)]
pub struct Summary {
    pub frame: u64,
    pub us: u64,
    pub w: u32,
    pub h: u32,
    cells: [Cell; CELLS],
}

impl Summary {
    /// Cell `k`'s pixel rectangle.
    fn rect(&self, k: usize) -> Rect {
        let (cx, cy) = (k % COLS, k / COLS);
        let x0 = cx * self.w as usize / COLS;
        let x1 = (cx + 1) * self.w as usize / COLS;
        let y0 = cy * self.h as usize / ROWS;
        let y1 = (cy + 1) * self.h as usize / ROWS;
        Rect { x: x0 as u16, y: y0 as u16, w: (x1 - x0) as u16, h: (y1 - y0) as u16 }
    }
}

fn class(r: i32, g: i32, b: i32) -> Option<usize> {
    // Magenta: a lilac livery (200,110,215) is not; a NaN / missing-texture
    // magenta (255,0,255) or the wrong posts (214,41,194) are.
    if r >= 150 && b >= 120 && g + 100 <= r.min(b) && r + 40 >= b {
        Some(MAG)
    } else if b >= 70 && b >= r + 55 && b >= g + 40 {
        // Saturated blue, not sky (125,150,185) seen past a passing sign.
        Some(BLUE)
    } else if g >= 110 && g >= r + 40 && g >= b + 60 {
        // Lime / bright green, not foliage (40,100,35).
        Some(GREEN)
    } else {
        None
    }
}

/// Summarises one thumbnail (a picture with too few bytes gives empty cells).
pub fn summarise(t: &Thumb<'_>) -> Summary {
    let (w, h) = (t.w as usize, t.h as usize);
    let mut s = Summary { frame: t.frame, us: t.us, w: t.w, h: t.h, cells: [Cell::default(); CELLS] };
    if w < COLS || h < ROWS || t.rgba.len() < w * h * 4 {
        return s;
    }
    #[derive(Clone, Copy, Default)]
    struct Acc {
        n: u32,
        sum: [u32; 3],
        luma: u64,
        luma2: u64,
        cn: [u32; 3],
        csum: [[u32; 3]; 3],
    }
    let mut acc = [Acc::default(); CELLS];
    let col_of: Vec<usize> = (0..w).map(|x| x * COLS / w).collect();
    for y in 0..h {
        let row = y * ROWS / h * COLS;
        let line = &t.rgba[y * w * 4..(y + 1) * w * 4];
        for (x, px) in line.chunks_exact(4).enumerate() {
            let a = &mut acc[row + col_of[x]];
            let (r, g, b) = (px[0] as u32, px[1] as u32, px[2] as u32);
            a.n += 1;
            a.sum[0] += r;
            a.sum[1] += g;
            a.sum[2] += b;
            // Luma ×10 (3:6:1).
            let l = (r * 3 + g * 6 + b) as u64;
            a.luma += l;
            a.luma2 += l * l;
            if let Some(c) = class(r as i32, g as i32, b as i32) {
                a.cn[c] += 1;
                a.csum[c][0] += r;
                a.csum[c][1] += g;
                a.csum[c][2] += b;
            }
        }
    }
    for (cell, a) in s.cells.iter_mut().zip(&acc) {
        let n = a.n.max(1) as f32;
        cell.mean = a.sum.map(|v| v as f32 / n);
        let m = a.luma as f64 / n as f64;
        cell.luma = (m / 10.0) as f32;
        cell.std = ((a.luma2 as f64 / n as f64 - m * m).max(0.0).sqrt() / 10.0) as f32;
        for c in 0..3 {
            cell.part[c] = a.cn[c] as f32 / n;
            let cn = a.cn[c].max(1) as f32;
            cell.colour[c] = a.csum[c].map(|v| v as f32 / cn);
        }
    }
    s
}

fn unlike(a: &Cell, b: &Cell) -> f32 {
    (0..3).map(|i| (a.mean[i] - b.mean[i]).abs()).fold(0.0, f32::max)
}

/// The cells around `k` (not `k`), `radius` cells out.
fn around(k: usize, radius: usize) -> impl Iterator<Item = usize> {
    let (cx, cy) = ((k % COLS) as isize, (k / COLS) as isize);
    let r = radius as isize;
    (-r..=r).flat_map(move |dy| (-r..=r).map(move |dx| (dx, dy))).filter_map(move |(dx, dy)| {
        let (x, y) = (cx + dx, cy + dy);
        ((dx, dy) != (0, 0) && (0..COLS as isize).contains(&x) && (0..ROWS as isize).contains(&y)).then(|| y as usize * COLS + x as usize)
    })
}

/// Sky: the top third, bright, smooth and blue-ish.
fn sky(k: usize, c: &Cell) -> bool {
    k / COLS < ROWS / 3 && c.luma > 110.0 && c.std < 20.0 && c.mean[2] >= c.mean[0]
}

fn colour_present(c: &Cell, class: usize) -> bool {
    c.part[class] >= COLOUR_PRESENT
}

fn flat(c: &Cell, kind: Kind) -> bool {
    c.std < FLAT_STD
        && match kind {
            Kind::Black => c.luma < BLACK_LUMA && !hued(c),
            _ => c.luma > WHITE_LUMA,
        }
}

/// A dark cell of one strong hue (the title's damage vignette darkens the
/// picture's edges to a flat dark red, #280505, #1c0a09, #200907:
/// session-1797564062's case 6; 2026-12-18): a tint, not a black texture
/// (those are neutral, #000000 to #1a1a1a).
fn hued(c: &Cell) -> bool {
    let hi = c.mean.iter().copied().fold(0.0, f32::max);
    let lo = c.mean.iter().copied().fold(f32::MAX, f32::min);
    hi >= 10.0 && hi >= 2.0 * (lo + 2.0)
}

/// Most of the picture moved toward one hue from `a` to `b` (a damage or
/// effect tint over the whole screen, 2026-12-18): over [`TINT_PART`] of the
/// lit cells shifted their colour balance the same way by [`TINT_SHIFT`] or more.
fn tinted(a: &Summary, b: &Summary) -> bool {
    let chroma = |c: &Cell| {
        let s = c.mean[0] + c.mean[1] + c.mean[2] + 1.0;
        c.mean.map(|v| v / s)
    };
    let lit: Vec<usize> = (0..CELLS).filter(|&k| a.cells[k].luma > 8.0 && b.cells[k].luma > 8.0).collect();
    if lit.len() < CELLS / 4 {
        return false;
    }
    let shift: Vec<[f32; 3]> = lit
        .iter()
        .map(|&k| {
            let (x, y) = (chroma(&a.cells[k]), chroma(&b.cells[k]));
            [y[0] - x[0], y[1] - x[1], y[2] - x[2]]
        })
        .collect();
    let n = shift.len() as f32;
    let mean = [0, 1, 2].map(|i| shift.iter().map(|s| s[i]).sum::<f32>() / n);
    let len = (mean[0] * mean[0] + mean[1] * mean[1] + mean[2] * mean[2]).sqrt();
    if len < TINT_SHIFT {
        return false;
    }
    let along = shift.iter().filter(|s| (s[0] * mean[0] + s[1] * mean[1] + s[2] * mean[2]) / len >= TINT_SHIFT * 0.5).count();
    along as f32 >= n * TINT_PART
}

/// [`tinted`]: the part of the cells and the colour-balance shift.
const TINT_PART: f32 = 0.6;
const TINT_SHIFT: f32 = 0.03;

/// One cell's hit before merging.
#[derive(Clone, Copy)]
struct Hit {
    kind: Kind,
    frame: u64,
    us: u64,
    lasts: u8,
    k: usize,
    colour: [f32; 3],
    score: f32,
}

fn rgb(c: [f32; 3]) -> [u8; 3] {
    c.map(|v| v.round().clamp(0.0, 255.0) as u8)
}

fn magenta(s: &Summary, hits: &mut Vec<Hit>) {
    for (k, c) in s.cells.iter().enumerate() {
        if c.part[MAG] >= MAGENTA_MIN_FRACTION {
            let score = (c.part[MAG] / (MAGENTA_MIN_FRACTION * 8.0)).min(1.0) * 0.5 + 0.5;
            hits.push(Hit { kind: Kind::Magenta, frame: s.frame, us: s.us, lasts: 1, k, colour: c.colour[MAG], score });
        }
    }
}

/// Merges touching hits of one kind, first frame and length.
fn merge(hits: &[Hit], w: u32, h: u32) -> Vec<Anomaly> {
    let geom = Summary { frame: 0, us: 0, w, h, cells: [Cell::default(); CELLS] };
    let mut out = Vec::new();
    let mut used = vec![false; hits.len()];
    for i in 0..hits.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        let mut group = vec![i];
        let mut at = 0;
        while at < group.len() {
            let a = hits[group[at]];
            for j in 0..hits.len() {
                let b = hits[j];
                if !used[j]
                    && b.kind == a.kind
                    && b.frame == a.frame
                    && b.lasts == a.lasts
                    && (a.k % COLS).abs_diff(b.k % COLS) <= 1
                    && (a.k / COLS).abs_diff(b.k / COLS) <= 1
                {
                    used[j] = true;
                    group.push(j);
                }
            }
            at += 1;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (u16::MAX, u16::MAX, 0u16, 0u16);
        let mut colour = [0f32; 3];
        let mut score = 0f32;
        for &g in &group {
            let r = geom.rect(hits[g].k);
            x0 = x0.min(r.x);
            y0 = y0.min(r.y);
            x1 = x1.max(r.x + r.w);
            y1 = y1.max(r.y + r.h);
            for c in 0..3 {
                colour[c] += hits[g].colour[c] / group.len() as f32;
            }
            score = score.max(hits[g].score);
        }
        let a = hits[i];
        out.push(Anomaly {
            frame: a.frame,
            us: a.us,
            kind: a.kind,
            lasts: a.lasts,
            cell: Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 },
            cells: group.len() as u16,
            colour: rgb(colour),
            score,
        });
    }
    out
}

/// Colour or flat blocks in `run` (pictures in a row) whose cell and
/// neighbours do not have them in `before` and `after` (`None`: not known
/// yet, onset only).
fn runs(before: &Summary, run: &[&Summary], after: Option<&Summary>, hits: &mut Vec<Hit>, taken: &mut [bool; CELLS]) {
    let first = run[0];
    let lasts = run.len();
    for k in 0..CELLS {
        for kind in [Kind::Blue, Kind::Green, Kind::Black, Kind::White] {
            let colour_class = match kind {
                Kind::Blue => Some(BLUE),
                Kind::Green => Some(GREEN),
                _ => None,
            };
            let max = if colour_class.is_some() { MAX_COLOUR_RUN } else { MAX_FLAT_RUN };
            if lasts > max {
                continue;
            }
            let here = |s: &Summary, k: usize| match colour_class {
                Some(c) => colour_present(&s.cells[k], c) && !(kind == Kind::Blue && sky(k, &s.cells[k])),
                None => flat(&s.cells[k], kind),
            };
            // Absent: in the cell (and, for colour, its neighbours: else
            // something of that colour moved in or out).
            let gone = |s: &Summary| match colour_class {
                Some(c) => s.cells[k].part[c] <= COLOUR_ABSENT && around(k, 2).all(|j| s.cells[j].part[c] < COLOUR_PRESENT * 0.5),
                None => s.cells[k].std >= TEXTURED_STD && around(k, 1).all(|j| !flat(&s.cells[j], kind)),
            };
            if !run.iter().all(|s| here(s, k)) || !gone(before) || after.is_some_and(|a| !gone(a)) {
                continue;
            }
            let c = &first.cells[k];
            let (colour, score) = match colour_class {
                Some(cl) => (c.colour[cl], (c.part[cl] * 1.5).min(1.0) * if after.is_some() { 1.0 } else { 0.5 }),
                None => (c.mean, (1.0 - c.std / FLAT_STD).clamp(0.3, 1.0) * if after.is_some() { 1.0 } else { 0.5 }),
            };
            hits.push(Hit { kind, frame: first.frame, us: first.us, lasts: lasts as u8, k, colour, score });
            taken[k] = true;
        }
    }
}

/// Cells unlike both `before` and `after` (which agree) all through `run`,
/// not explained by something moving.
fn blips(before: &Summary, run: &[&Summary], after: &Summary, hits: &mut Vec<Hit>, taken: &[bool; CELLS]) {
    let first = run[0];
    let lasts = run.len() as u8;
    let mut found: Vec<(usize, f32)> = Vec::new();
    let mut raw = 0usize;
    for k in 0..CELLS {
        let least = run
            .iter()
            .map(|s| unlike(&s.cells[k], &before.cells[k]).min(unlike(&s.cells[k], &after.cells[k])))
            .fold(f32::MAX, f32::min);
        if !(least > OTHERWISE && unlike(&before.cells[k], &after.cells[k]) < least * AGREE) {
            continue;
        }
        raw += 1;
        let (cx, cy) = (k % COLS, k / COLS);
        if (cx == 0 || cx == COLS - 1 || cy == 0 || cy == ROWS - 1) && least <= OTHERWISE * EDGE_MORE {
            continue;
        }
        // Motion: the odd look sits in a cell near by before or after.
        let moved = run.iter().any(|s| {
            let c = &s.cells[k];
            around(k, 2).any(|j| unlike(c, &before.cells[j]) < least * MOTION_MATCH || unlike(c, &after.cells[j]) < least * MOTION_MATCH)
        });
        if !moved {
            found.push((k, least));
        }
    }
    if raw as f32 > CELLS as f32 * FRAME_BLIP_PART {
        // One hit a cell, merged into one picture-wide anomaly below.
        let mean = (0..3).map(|i| first.cells.iter().map(|c| c.mean[i]).sum::<f32>() / CELLS as f32).collect::<Vec<_>>();
        let score = raw as f32 / CELLS as f32;
        hits.push(Hit { kind: Kind::FrameBlip, frame: first.frame, us: first.us, lasts, k: usize::MAX, colour: [mean[0], mean[1], mean[2]], score });
        return;
    }
    for (k, least) in found {
        if taken[k] {
            continue;
        }
        hits.push(Hit { kind: Kind::Blip, frame: first.frame, us: first.us, lasts, k, colour: first.cells[k].mean, score: (least / 160.0).min(1.0) });
    }
}

/// Splits frame-wide hits (`k` = MAX) from cell hits and merges.
fn finish(hits: Vec<Hit>, w: u32, h: u32) -> Vec<Anomaly> {
    let (whole, cells): (Vec<Hit>, Vec<Hit>) = hits.into_iter().partition(|h| h.k == usize::MAX);
    let mut out = merge(&cells, w, h);
    for h_ in whole {
        out.push(Anomaly {
            frame: h_.frame,
            us: h_.us,
            kind: h_.kind,
            lasts: h_.lasts,
            cell: Rect { x: 0, y: 0, w: w.min(u16::MAX as u32) as u16, h: h.min(u16::MAX as u32) as u16 },
            cells: CELLS as u16,
            colour: rgb(h_.colour),
            score: h_.score,
        });
    }
    out.sort_by_key(|a| (a.frame, a.kind));
    out
}

/// One picture and the one before: magenta, and blue / green / flat blocks
/// that appeared in it (unconfirmed: half the score; [`Stream`] confirms).
pub fn analyse(prev: Option<&Thumb<'_>>, cur: &Thumb<'_>) -> Vec<Anomaly> {
    let s = summarise(cur);
    let mut hits = Vec::new();
    magenta(&s, &mut hits);
    if let Some(p) = prev.filter(|p| p.w == cur.w && p.h == cur.h) {
        let b = summarise(p);
        let mut taken = [false; CELLS];
        runs(&b, &[&s], None, &mut hits, &mut taken);
    }
    finish(hits, cur.w, cur.h)
}

/// The streaming analyser: push each thumbnail in frame order; it reports
/// magenta at once and runs once the picture after them has come (so up to
/// [`MAX_COLOUR_RUN`] + 1 frames late; each [`Anomaly`] names its own frame).
#[derive(Default)]
pub struct Stream {
    history: VecDeque<Summary>,
    /// Pictures analysed.
    pub pictures: u64,
}

impl Stream {
    pub fn new() -> Stream {
        Stream::default()
    }

    pub fn push(&mut self, t: &Thumb<'_>) -> Vec<Anomaly> {
        let s = summarise(t);
        self.pictures += 1;
        if self.history.back().is_some_and(|b| b.w != s.w || b.h != s.h || s.frame <= b.frame || s.frame - b.frame > MAX_GAP) {
            self.history.clear();
        }
        let mut hits = Vec::new();
        self.history.push_back(s);
        while self.history.len() > MAX_COLOUR_RUN.max(MAX_BLIP_RUN) + 2 {
            self.history.pop_front();
        }
        let n = self.history.len();
        let after = &self.history[n - 1];
        // Magenta in the picture before the newest, absent from that cell in
        // the pictures before and after it: a flash. (Every picture it was
        // on, 495 detections in fixed top-centre cells of the map's UI,
        // #b04cb5, after the drive of session-1797564062; 2026-12-18.)
        if n >= 3 {
            let (b, m) = (&self.history[n - 3], &self.history[n - 2]);
            let mut found = Vec::new();
            magenta(m, &mut found);
            let absent = |s: &Summary, k: usize| s.cells[k].part[MAG] < MAGENTA_MIN_FRACTION * 0.25;
            hits.extend(found.into_iter().filter(|h| absent(b, h.k) && absent(after, h.k)));
        }
        // Runs ending at the picture before the newest, shortest first; a
        // cell found as colour or flat is not also a blip of that length.
        for lasts in 1..=MAX_COLOUR_RUN.max(MAX_BLIP_RUN).min(n.saturating_sub(2)) {
            let mut taken = [false; CELLS];
            let before = &self.history[n - 2 - lasts];
            let run: Vec<&Summary> = self.history.range(n - 1 - lasts..n - 1).collect();
            let from = hits.len();
            runs(before, &run, Some(after), &mut hits, &mut taken);
            if lasts <= MAX_BLIP_RUN {
                blips(before, &run, after, &mut hits, &taken);
            }
            // A tint over the whole screen coming or going (damage, an
            // effect): its flat, blip and frame-wide hits are the tint
            // (2026-12-18).
            if tinted(before, run[0]) || tinted(run[run.len() - 1], after) {
                hits.truncate(from);
            }
        }
        let mut out = finish(hits, t.w, t.h);
        out.retain(|a| a.score >= MIN_SCORE);
        out
    }
}

// ---- the detector: anomaly events against texture events ----

/// A texture event near an anomaly.
struct Suspect {
    kind: u16,
    slot: u64,
    address: u64,
    weight: f32,
    what: &'static str,
    event: u64,
    frame: u64,
    us: u64,
    fmt_w_h: u64,
}

fn suspect(e: &EventRec) -> Option<Suspect> {
    let (weight, what, fmt_w_h) = match e.kind()? {
        // (Lane tex-late, 2026-12-18: a block-compressed texture found past the
        // fill hold's window with a streaming read landing in it: uploaded with
        // the read's later pieces still zeros, black.)
        EventKind::LateFind | EventKind::MarkedFind if super::tex_late::is_midfill(e) => (
            0.85,
            "found changed while a streaming read was still landing in it, uploaded part filled (mid-fill re-upload: blocks not landed read as zeros, black)",
            e.p[3],
        ),
        EventKind::ReuploadSettled if e.p[2] == 1 => (0.85, "uploaded while still being written (re-upload settled, differs)", 0),
        EventKind::LateFind => (0.75, "found changed after its upload (late find)", e.p[3]),
        EventKind::MarkedFind => (0.7, "found changed on a marked look (marked find)", e.p[3]),
        EventKind::SlotShownOther => (0.6, "showed another texture than the one asked for", 0),
        EventKind::StandInBegin => (0.5, "began showing a stand-in", 0),
        EventKind::StandInEnd => (0.4, "stopped showing a stand-in", 0),
        _ => return None,
    };
    // (A late StandInBegin's p1 is its age, not an address.)
    let late = e.kind == EventKind::StandInBegin as u16 && e.aux & crate::payload::stand_in::LATE != 0;
    Some(Suspect { kind: e.kind, slot: e.p[0], address: if late { 0 } else { e.p[1] }, weight, what, event: e.id, frame: e.frame as u64, us: e.us, fmt_w_h })
}

fn shape(fmt_w_h: u64) -> String {
    let (fmt, w, h) = unpack_fmt_w_h(fmt_w_h);
    if fmt_w_h == 0 || w == 0 || h == 0 { String::new() } else { format!(", {w}x{h} format {fmt}") }
}

/// Anomalies of one kind this many frames apart or closer are one episode.
const EPISODE_GAP: u64 = 30;

/// The detector (`image_anomaly`): each episode of image anomalies with the
/// texture events within [`NEAR_FRAMES`] frames of its pictures.
pub fn anomalies(view: &View<'_>) -> Vec<Verdict> {
    let mut found: Vec<(Anomaly, u64)> = view.events_of(EventKind::ImageAnomaly).filter_map(|e| Some((Anomaly::from_event(e)?, e.id))).collect();
    if found.is_empty() {
        return Vec::new();
    }
    // (Not on the title's loading screens, menus and map, nor the first
    // frames after them: session-1797564062's case 1 was a flat dark
    // loading screen; 2026-12-18.)
    // (By time: a picture's frame number is the title's, a record's the
    // black box's count.)
    let loading: BTreeSet<u64> =
        view.frames.iter().filter(|f| f.get(Col::Flags) & flags::LOADING != 0).map(|f| f.time_us()).collect();
    found.retain(|(a, _)| loading.range(a.us.saturating_sub(AFTER_LOADING_US)..=a.us + 20_000).next().is_none());
    // (A "black" block of one strong hue is a tint: sessions recorded before
    // the check moved into the analysis.)
    found.retain(|(a, _)| a.kind != Kind::Black || !hued(&Cell { mean: a.colour.map(f32::from), ..Cell::default() }));
    if found.is_empty() {
        return Vec::new();
    }
    found.sort_by_key(|(a, id)| (a.kind, a.frame, *id));
    let background = Background::of(view);
    let suspects: Vec<Suspect> = view.events.iter().filter_map(suspect).filter(|s| !background.explains(s)).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < found.len() {
        let mut j = i + 1;
        while j < found.len() && found[j].0.kind == found[i].0.kind && found[j].0.frame <= found[j - 1].0.frame + found[j - 1].0.lasts as u64 + EPISODE_GAP {
            j += 1;
        }
        out.push(episode(view, &found[i..j], &suspects));
        i = j;
    }
    out
}

fn episode(view: &View<'_>, eps: &[(Anomaly, u64)], suspects: &[Suspect]) -> Verdict {
    let kind = eps[0].0.kind;
    let first = eps[0].0;
    let last = eps.iter().map(|(a, _)| a.frame + a.lasts.max(1) as u64 - 1).max().unwrap_or(first.frame);
    let last_us = eps.iter().map(|(a, _)| a.us).max().unwrap_or(first.us);
    let worst = eps.iter().map(|(a, _)| a.score).fold(0.0, f32::max);
    let pictures: u64 = eps.iter().map(|(a, _)| a.lasts.max(1) as u64).sum();
    let mut v = Verdict::new(
        if pictures >= 2 || worst >= 0.6 || kind == Kind::Magenta || kind == Kind::FrameBlip { Severity::Problem } else { Severity::Warning },
        kind.title(),
    );
    v.frames = (first.frame, last);
    v.us = (first.us, last_us);
    v.events = eps.iter().map(|(_, id)| *id).take(20).collect();
    let mut where_ = String::new();
    for (a, _) in eps.iter().take(3) {
        where_.push_str(&format!("; frame {}: {}", a.frame, a.describe()));
    }
    v.what = format!(
        "{} {} anomal{} on {} picture{} between frames {} and {}{}",
        eps.len(),
        kind.name(),
        if eps.len() == 1 { "y" } else { "ies" },
        pictures,
        if pictures == 1 { "" } else { "s" },
        first.frame,
        last,
        where_
    );
    for (a, id) in eps.iter().take(8) {
        v.steps.push(Step { us: a.us, frame: a.frame, text: format!("{} (event {id})", a.describe()) });
    }
    // Texture events near any of its pictures, by slot and address.
    let mut by_tex: BTreeMap<(u64, u64), (f32, Vec<&Suspect>)> = BTreeMap::new();
    for s in suspects {
        let near = eps.iter().map(|(a, _)| {
            let (lo, hi) = (a.frame, a.frame + a.lasts.max(1) as u64 - 1);
            if s.frame < lo { lo - s.frame } else { s.frame.saturating_sub(hi) }
        });
        let Some(d) = near.min().filter(|d| *d <= NEAR_FRAMES) else { continue };
        let w = s.weight - 0.05 * d as f32;
        let row = by_tex.entry((s.slot, s.address)).or_insert((0.0, Vec::new()));
        row.0 = row.0.max(w) + 0.02 * row.1.len().min(5) as f32;
        row.1.push(s);
    }
    let mut ranked: Vec<_> = by_tex.into_iter().collect();
    ranked.sort_by(|a, b| b.1.0.total_cmp(&a.1.0));
    if let Some(((slot, address), (w, list))) = ranked.first() {
        let best = list.iter().max_by(|a, b| a.weight.total_cmp(&b.weight)).expect("a texture row has events");
        let fmt = list.iter().map(|s| s.fmt_w_h).find(|f| *f != 0).unwrap_or(0);
        v.cause = format!(
            "the texture at slot {slot} (address {address:#x}{}) {} at frame {}, within {NEAR_FRAMES} frames of the pictures",
            shape(fmt),
            best.what,
            best.frame
        );
        v.confidence = (0.3 + w * 0.6).min(0.9);
        for (rank, ((slot, address), (_, list))) in ranked.iter().take(5).enumerate() {
            for s in list.iter().take(3) {
                v.events.push(s.event);
                v.steps.push(Step {
                    us: s.us,
                    frame: s.frame,
                    text: format!("{}slot {slot} address {address:#x} {} (event {})", if rank == 0 { "most likely: " } else { "also near: " }, s.what, s.event),
                });
            }
        }
        v.steps.sort_by_key(|s| (s.us, s.frame));
        if super::tex_late::is_midfill_text(best.what) {
            v.next.push("MUD_FILL_HOLD_STREAMING (on by default) holds such textures until their bytes settle: see the tex_midfill_black verdict and the lane_tex_midfill_* columns".into());
        }
        v.next.push(format!("look at slot {slot} / address {address:#x} in the log's late-find and re-upload lines around frame {}", first.frame));
    } else {
        v.cause = match kind {
            Kind::Magenta => "a shader output NaN or a texture missing its data; no texture event was recorded near it".into(),
            Kind::FrameBlip => "the whole picture changed for a few frames (exposure, upscaler history or a wrong target presented); no texture event near".into(),
            _ => "no texture event within 3 frames: more likely a pass's output (upscaler, frame generation, lighting) than a texture".into(),
        };
        v.confidence = 0.3;
        if view.switch("MUD_REUPLOAD_TRACE").is_none() {
            v.missing.push("re-upload events (MUD_REUPLOAD_TRACE=1)".into());
        }
        v.missing.push("texture events near the pictures".into());
        v.next.push("record again with MUD_REUPLOAD_TRACE=1 and look at the pictures around these frames".into());
    }
    v.key = format!("image:{}:{}", kind.name(), first.frame);
    v
}

#[cfg(test)]
#[path = "image_tests.rs"]
mod tests;
