//! The run a second at a time (2026-12-18): the few figures the slow
//! detectors (VRAM collapse, memory targets) need over the whole run, kept
//! online too (a record a second, about 160 bytes: 0.6 MB an hour).

use crate::schema::{Col, FrameRec};

/// The card's memory by owner (schema 3's `vram_own_*` columns), in words.
pub const OWNERS: [(Col, &str); 15] = [
    (Col::VramOwnBlocks, "texture blocks"),
    (Col::VramOwnTiles, "tiles"),
    (Col::VramOwnTitleTextures, "title textures"),
    (Col::VramOwnTargets, "render targets"),
    (Col::VramOwnAlias, "alias pool"),
    (Col::VramOwnShaderWritten, "shader-written textures"),
    (Col::VramOwnCopies, "card-side copies"),
    (Col::VramOwnHashes, "hash buffers"),
    (Col::VramOwnWindows, "bus windows"),
    (Col::VramOwnTwin, "32-bit heap twin"),
    (Col::VramOwnCpuWritten, "CPU-written buffers"),
    (Col::VramOwnDescriptors, "descriptor heaps"),
    (Col::VramOwnRt, "RT structures"),
    (Col::VramOwnOther, "other of ours"),
    (Col::VramOwnSwap, "swap chain and upscaler"),
];

/// Whether `vram_ours` is split from the rest in these frames: some
/// `vram_unknown` or `vram_own_*` is non-zero (schema 3, or an old session
/// the importer filled).
pub fn owners_recorded(frames: &[FrameRec]) -> bool {
    frames.iter().any(|f| f.get(Col::VramUnknown) > 0 || OWNERS.iter().any(|(c, _)| f.get(*c) > 0))
}

/// The top `n` owners of `owners` (bytes in [`OWNERS`]' order) plus
/// `unknown` ("not noted by us"), largest first, zeros left out.
pub fn top_owners(owners: &[u64], unknown: u64, n: usize) -> Vec<(&'static str, u64)> {
    let mut v: Vec<(&'static str, u64)> = OWNERS.iter().zip(owners).map(|((_, name), b)| (*name, *b)).collect();
    v.push(("unknown (driver, pipelines, command memory)", unknown));
    v.retain(|x| x.1 > 0);
    v.sort_by_key(|a| std::cmp::Reverse(a.1));
    v.truncate(n);
    v
}

/// One second of the run (frames whose time falls in it).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Second {
    /// Session second (time_us / 1 s).
    pub sec: u64,
    pub first_us: u64,
    pub last_us: u64,
    pub first_frame: u64,
    pub last_frame: u64,
    pub frames: u32,
    pub frame_us_sum: u64,
    pub frame_us_max: u64,
    /// Frames with a card time, and its sum.
    pub card_frames: u32,
    pub card_us_sum: u64,
    /// Lowest and highest non-zero budget (0 = not recorded).
    pub budget_min: u64,
    pub budget_max: u64,
    pub in_use_max: u64,
    pub ours_max: u64,
    pub holes_max: u64,
    pub on_bus_max: u64,
    pub ram_max: u64,
    /// RAM as the goal counts it (`ram_commit_less_card`, schema 3; 0: not recorded).
    pub ram_cl_max: u64,
    /// Other programs' card memory (`vram_others`; 0: not sampled).
    pub others_max: u64,
    /// At the frame of this second's highest `vram_in_use`: `vram_unknown`
    /// and [`OWNERS`]' bytes (schema 3; zeros before).
    pub unknown_at_peak: u64,
    pub owners_at_peak: [u64; OWNERS.len()],
    pub stall_us: u64,
    pub pager_commits: u64,
    pub storage_faults: u64,
    pub upload_bytes: u64,
}

impl Second {
    pub fn mean_frame_us(&self) -> f64 {
        if self.frames == 0 { 0.0 } else { self.frame_us_sum as f64 / self.frames as f64 }
    }

    /// The card's mean time, or the frame time where the card's was not recorded.
    pub fn mean_card_us(&self) -> f64 {
        if self.card_frames == 0 {
            self.mean_frame_us()
        } else {
            self.card_us_sum as f64 / self.card_frames as f64
        }
    }

    fn add(&mut self, f: &FrameRec) {
        let t = f.time_us();
        if self.frames == 0 {
            self.first_us = t;
            self.first_frame = f.frame();
        }
        self.last_us = t;
        self.last_frame = f.frame();
        self.frames += 1;
        let fu = f.get(Col::FrameUs);
        self.frame_us_sum += fu;
        self.frame_us_max = self.frame_us_max.max(fu);
        let cu = f.get(Col::CardUs);
        if cu > 0 {
            self.card_frames += 1;
            self.card_us_sum += cu;
        }
        let b = f.get(Col::VramBudget);
        if b > 0 {
            self.budget_min = if self.budget_min == 0 { b } else { self.budget_min.min(b) };
            self.budget_max = self.budget_max.max(b);
        }
        let in_use = f.get(Col::VramInUse);
        if in_use >= self.in_use_max {
            self.unknown_at_peak = f.get(Col::VramUnknown);
            for (o, (c, _)) in self.owners_at_peak.iter_mut().zip(OWNERS) {
                *o = f.get(c);
            }
        }
        self.in_use_max = self.in_use_max.max(in_use);
        self.ours_max = self.ours_max.max(f.get(Col::VramOurs));
        self.ram_cl_max = self.ram_cl_max.max(f.get(Col::RamCommitLessCard));
        self.others_max = self.others_max.max(f.get(Col::VramOthers));
        self.holes_max = self.holes_max.max(f.get(Col::VramHoles));
        self.on_bus_max = self.on_bus_max.max(f.get(Col::VramOnBus));
        self.ram_max = self.ram_max.max(f.get(Col::RamPrivate));
        self.stall_us += f.get(Col::StallUs);
        self.pager_commits += f.get(Col::PagerCommits);
        self.storage_faults += f.get(Col::StorageFaults);
        self.upload_bytes += f.get(Col::UploadBytes);
    }
}

/// Seconds built a frame at a time (frames in time order).
#[derive(Default)]
pub struct History {
    seconds: Vec<Second>,
}

impl History {
    pub fn push(&mut self, f: &FrameRec) {
        let sec = f.time_us() / 1_000_000;
        match self.seconds.last_mut() {
            Some(s) if s.sec >= sec => s.add(f),
            _ => {
                let mut s = Second { sec, ..Second::default() };
                s.add(f);
                self.seconds.push(s);
            }
        }
    }

    pub fn seconds(&self) -> &[Second] {
        &self.seconds
    }
}

/// A whole run's seconds.
pub fn build(frames: &[FrameRec]) -> Vec<Second> {
    let mut h = History::default();
    for f in frames {
        h.push(f);
    }
    h.seconds
}

/// Mean of a per-second figure over `s`, weighted by frames.
pub fn mean_by_frames(s: &[Second], f: impl Fn(&Second) -> f64) -> f64 {
    let n: u64 = s.iter().map(|x| x.frames as u64).sum();
    if n == 0 {
        return 0.0;
    }
    s.iter().map(|x| f(x) * x.frames as f64).sum::<f64>() / n as f64
}

/// Mean of a per-second figure over the seconds with frames, each second
/// counting once: one fast second (a menu, a loading screen at 120 fps) does
/// not pull it the way it pulls a mean by frames.
pub fn mean_by_seconds(s: &[Second], f: impl Fn(&Second) -> f64) -> f64 {
    let (n, sum) = s.iter().filter(|x| x.frames > 0).fold((0u64, 0.0), |(n, sum), x| (n + 1, sum + f(x)));
    if n == 0 { 0.0 } else { sum / n as f64 }
}

/// The run's best stretch of `len` seconds (the lowest card time; frame time
/// where none; [`mean_by_seconds`]), as (start index, end index exclusive,
/// mean card us). Needs `min_len` seconds at least; shorter runs give `None`.
pub fn best_stretch(s: &[Second], len: usize, min_len: usize) -> Option<(usize, usize, f64)> {
    if s.len() < min_len || s.is_empty() {
        return None;
    }
    let len = len.min(s.len()).max(1);
    // Sliding sums: O(n) for online use on long runs.
    let mut n = 0u64;
    let mut sum = 0.0f64;
    let mut best: Option<(usize, usize, f64)> = None;
    let card = |x: &Second| if x.frames > 0 { (1, x.mean_card_us()) } else { (0, 0.0) };
    for (i, x) in s.iter().enumerate() {
        let (a, v) = card(x);
        n += a;
        sum += v;
        if i >= len {
            let (a, v) = card(&s[i - len]);
            n -= a;
            sum -= v;
        }
        if i + 1 >= len && n > 0 {
            let m = sum / n as f64;
            if best.is_none_or(|b| m < b.2) {
                best = Some((i + 1 - len, i + 1, m));
            }
        }
    }
    best
}

/// Bytes as MB (rounded).
pub fn mb(b: u64) -> u64 {
    (b + (1 << 19)) >> 20
}
