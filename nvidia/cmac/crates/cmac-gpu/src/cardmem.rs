//! The card's memory as one budget for the whole layer: what the system
//! allows, what the layer aims to stay under, and what each pool may be
//! asked to give up for it.
//!
//! The system accounts a budget of the card's own memory to the process and
//! does not refuse what goes past it: it moves the excess to the PC's
//! memory, the card then reads it from there, and frames take seconds until
//! the device is removed (two release runs on a card with a budget of
//! 7.1 GB, as a Series S: 11.8 and 13.6 GB in use at the removal). Nothing
//! of the title's sizes itself by the host's card (its budgets are constants
//! by console), so the bound is the layer's to keep. `crate::hostmem` is
//! the account of what each pool holds; this module is what is done with it.
//!
//! **The figures.** The system's budget and use ([`figures`]) are asked once
//! a frame and held: every reader in a frame goes by the same figures, and
//! a copy made on a title thread costs no call into the system. The launch
//! may name a lower budget (`cmac run --card-budget`, [`ask`]): for a
//! card other programs share, and for a run on a large card that is to
//! behave as a small one.
//!
//! **The target** is the budget less a margin ([`Figures::target`]): the
//! system's budget moves by hundreds of MB while a title runs, and what no
//! pool names (the runtime's and the driver's own) grows with it. The layer
//! aims to keep the use at or under the target.
//!
//! **The classes.** A pool is of one class ([`Class`]), which says what is
//! done with it when the use nears the target, in this order:
//! - a cache is dropped (the kept mip textures, `crate::mips` `Store::trim`;
//!   free space of the layer's heaps);
//! - what can be placed in the PC's memory instead is placed there
//!   ([`may_place`], asked when a copy is made);
//! - the title's own demand is left to the title, which bounds it by its
//!   stream budget: that budget stepped down while the world ran had the
//!   title retry refused loads tens of thousands of times a frame and shed
//!   slowly, so nothing here moves it; the player can ask for coarser
//!   streamed textures (the texture detail, [`ask_texture_drop`]), and the
//!   streaming pressure ([`Pressure`]) thins far textures first while the
//!   pool refuses or the card is past its target, which the title then
//!   streams by its own level choice;
//! - the rest is required and is never refused.
//!
//! What was given up is counted in every build and said with the account's
//! line ([`line`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::hostmem::Pool;

// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 64253c8, GIMZZY's placeline: copies that fell
// back to the PC's memory move to the card once it has room (`CMAC_PLACE_MOVE`, 2026-12-10).
pub(crate) mod placeline;

// The room for frame generation and the DLSS features, and a budget of zero (vodka v0.9.0, LARP More
// Better v0.8.1; 2026-12-22).
mod room;
pub(crate) use room::{kept_follow, pressure_figures, sample_id};
use room::{cached_tight_budget, zero_unknown};
// Idle memory let go by age (LARP More Better v0.8.1, 2026-12-22), and one more try for a refused allocation.
pub(crate) mod commit;
pub(crate) mod trim;
#[cfg(test)]
mod budget_tests;

/// What may be done with a pool's memory when the use nears the target
/// (module comment), in the order it is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Class {
    /// Held to save work, made again from what the title or the layer still
    /// has: dropped first.
    Cache = 0,
    /// On the card for speed, with a variant in the PC's memory.
    Placeable,
    /// What the title streams, bounded by its own stream budget.
    TitleDemand,
    /// What the title's frame cannot do without.
    Required,
}

/// Every class, in [`Class`]'s order, with its name in the line.
pub(crate) const CLASSES: [(Class, &str); 4] = [
    (Class::Cache, "cache"),
    (Class::Placeable, "placeable"),
    (Class::TitleDemand, "the title's streaming"),
    (Class::Required, "required"),
];

/// The class of `pool`'s memory on the card. The streamed textures are two
/// classes in one pool: the kept ones are a cache, counted apart by the
/// caller (`crate::mips::kept_bytes`).
pub(crate) fn class(pool: Pool) -> Class {
    match pool {
        Pool::Streamed | Pool::Geometry => Class::TitleDemand,
        Pool::Copies | Pool::Bind => Class::Placeable,
        Pool::Textures
        | Pool::FedHeap
        | Pool::RayTracing
        | Pool::FrameGen
        | Pool::Sharpen
        | Pool::Upload
        | Pool::ReadBack
        | Pool::Diagnostics
        | Pool::AliasPool => Class::Required,
    }
}

/// The budget the launch asked for, in bytes; 0: the system's.
static ASKED: AtomicU64 = AtomicU64::new(0);

/// The launch names a budget of the card's memory (`cmac run
/// --card-budget`), in bytes: it takes the place of the system's where it
/// is lower. Call before the title runs.
pub fn ask(budget: Option<u64>) {
    ASKED.store(budget.unwrap_or(0), Relaxed);
    if let Some(b) = budget {
        tracing::info!("card memory: budget {} MB (--card-budget); the lower of it and the system's holds", b >> 20);
    }
}

/// The card's memory as the layer goes by it, in bytes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Figures {
    /// The budget: the system's, or the launch's where that is lower.
    pub(crate) budget: u64,
    /// The system's own budget.
    pub(crate) system: u64,
    /// The card's own memory in use, by the system's count.
    pub(crate) used: u64,
}

impl Figures {
    /// What the layer aims to stay under: the budget less a thirty-second
    /// of it, at least [`MARGIN_LEAST`]; less frame generation's burst room
    /// ([`room::headroom_now`], `CMAC_FG_HEADROOM=0` without; 2026-12-22).
    pub(crate) fn target(&self) -> u64 {
        target_for(self.budget, room::headroom_now())
    }

    /// [`Figures::target`] before frame generation's burst room (vodka
    /// v0.9.0 efeaa2a, #4993).
    pub(crate) fn base_target(&self) -> u64 {
        target_for(self.budget, 0)
    }

    /// The free space the streamed textures' heaps are held at while the
    /// use is near the target (`crate::mips` `Store::trim`): what the
    /// textures of the next frames take with no heap made. A sixteenth of
    /// the budget, between [`RESERVE_LEAST`] and [`RESERVE_MOST`].
    pub(crate) fn reserve(&self) -> u64 {
        (self.budget / 16).clamp(RESERVE_LEAST, RESERVE_MOST)
    }

    /// Over the budget (a lower launch budget counts; a zero budget is no
    /// limit). From vodka 0.7.7 for DLSS 5 (`crate::dlss::nr`), 2026-12-19.
    pub(crate) fn over_budget(&self) -> bool {
        self.budget != 0 && self.used > self.budget
    }
}

/// The budget less its margin, less `headroom` ([`Figures::target`]).
fn target_for(budget: u64, headroom: u64) -> u64 {
    budget.saturating_sub((budget / 32).max(MARGIN_LEAST)).saturating_sub(headroom)
}

/// The card's memory sampled now, after a large allocation, without
/// touching this frame's accounting (vodka 0.7.7, for `crate::dlss::nr`).
pub(crate) fn fresh_figures() -> Option<Figures> {
    let asked = ASKED.load(Relaxed);
    crate::host::host().and_then(|h| h.video_memory()).map(|[system, used, ..]| Figures {
        budget: crate::hwinfo::budget(if asked == 0 { system } else { system.min(asked) }),
        system,
        used,
    })
}

/// The least margin between the budget and the target. (A sixteenth of the
/// budget, at least 256 MB, held a 6 GB card at 4.7-4.8 GB of a budget of
/// 5226 MB that never moved, with streamed textures thinned for want of
/// room.)
const MARGIN_LEAST: u64 = 160 << 20;
/// The bounds of [`Figures::reserve`].
const RESERVE_LEAST: u64 = 256 << 20;
const RESERVE_MOST: u64 = 1 << 30;

/// How long figures are held when no frame begins (a load).
const HELD: Duration = Duration::from_millis(50);

/// The last look at the system: the frame and the time of it, what it
/// gave, and the bytes of the streamed textures' heaps then.
struct Look {
    frame: u64,
    at: Option<Instant>,
    figures: Option<Figures>,
    heaps: u64,
}

static LOOK: Mutex<Look> = Mutex::new(Look { frame: 0, at: None, figures: None, heaps: 0 });

/// The figures of this frame and the streamed textures' heaps' bytes at the
/// look that gave them; the system is asked at the first call of a frame
/// (and after [`HELD`] where none begins). `None`: the system reports none,
/// or no host is made yet (the frame line's telemetry asks too, and must
/// not make one).
fn look() -> (Option<Figures>, u64) {
    // Before the look is kept: a later caller with a host gets its own.
    let Some(host) = crate::host::host_if_initialized() else {
        return (None, 0);
    };
    let frame = crate::frame::current();
    let mut l = LOOK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if l.at.is_some_and(|at| l.frame == frame && at.elapsed() < HELD) {
        return (l.figures, l.heaps);
    }
    let asked = ASKED.load(Relaxed);
    l.figures = host.video_memory().map(|[system, used, ..]| Figures {
        // The system's budget, or the launch's where lower, on every card
        // since 2026-12-08: an 8 GB card with `CMAC_SMALL_CARD=1` was held
        // to 5 GB here, so the guard and the caches went by 4.25 to 4.7 GB
        // and the textures were starved ("game looks like ps1", an RTX
        // 3060 Ti; `crate::smallcard`'s comment).
        budget: crate::hwinfo::budget(if asked == 0 { system } else { system.min(asked) }),
        system,
        used,
    });
    l.heaps = crate::texheap::bytes().map_or(0, |[heaps, _]| heaps);
    PLACED_SINCE.store(0, Relaxed);
    (l.frame, l.at) = (frame, Some(Instant::now()));
    room::sampled();
    add(LOOKS, 1);
    // (A budget of zero is over nothing: `pressure_figures`, 2026-12-22.)
    if pressure_figures(l.figures).is_some_and(|f| f.used > f.target()) {
        add(LOOKS_OVER, 1);
    }
    (l.figures, l.heaps)
}

/// The card's memory as the layer goes by it this frame; `None`: the
/// system reports no figures.
pub(crate) fn figures() -> Option<Figures> {
    look().0
}

/// Last available sample for logging. Calling look here could refresh the
/// budget and reset the allocation counters just to produce a report.
pub(crate) fn last_figures() -> Option<Figures> {
    LOOK.try_lock().ok()?.figures
}

/// The texture detail the player asked for (`cmac_game` `settings.rs`
/// `Target::TextureDetail`): how many levels below the title's choice every
/// streamed texture is asked for, 0 to 2. The title's own band choice is
/// replaced whole by one that takes this many bands off its answer
/// (`apps/cmac` `hooks.rs` `stream_band`); the title then drops the
/// levels through its own jobs and sets its own views. Textures loaded
/// whole with their resource have no bands and keep every level.
static TEXTURE_DROP: AtomicU64 = AtomicU64::new(0);

/// Whether the title's band choice is the layer's (`stream_band` placed).
static TEXTURE_DROP_PLACED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The player's texture detail: `levels` below the title's choice.
pub fn ask_texture_drop(levels: u32) {
    let levels = levels.min(MOST_TEXTURE_DROP);
    if TEXTURE_DROP.swap(u64::from(levels), Relaxed) != u64::from(levels) {
        tracing::info!("card memory: streamed textures {levels} levels below the title's choice");
    }
}

/// The most levels [`ask_texture_drop`] takes: the bands are four, and the
/// coarsest stays.
const MOST_TEXTURE_DROP: u32 = 2;

/// The levels below the title's choice; read at every band the title
/// chooses. The player's choice alone since 2026-12-08: the card memory
/// guard that took levels off by itself (`guard`, `AUTO_DROP`,
/// `CMAC_MEMORY_GUARD`, added 2026-12-06 after an RTX 4060 of 8 GB ran past
/// its budget with ray tracing on) was taken out at the user's word, (words left out)
/// 
///: on a friend's RTX 3060 Ti of 8 GB it held every
/// streamed texture two levels coarser for good (flat, (words left out)).
/// The texture detail row (`cmac_game` settings, F10) still lowers them
/// when a player chooses to.
pub fn texture_drop() -> u32 {
    TEXTURE_DROP.load(Relaxed) as u32
}

/// The levels below the title's choice for a texture the title put in
/// `band` (0 the coarsest, 3 the finest and nearest): the player's texture
/// detail, or the streaming pressure's where that asks for more
/// ([`Pressure`]). Called at every band the title chooses; the pressure is
/// stepped by the frame ([`pressure_tick`]), not here: the title chooses
/// bands only when it looks at a texture again, which may be seldom.
pub fn band_drop(band: u32) -> u32 {
    BAND_CALLS.fetch_add(1, Relaxed);
    texture_drop().max(adaptive_drop(PRESSURE_LEVEL.load(Relaxed) as u32, band))
}

/// Bands chosen since the start, for the pressure's periodic line.
static BAND_CALLS: AtomicU64 = AtomicU64::new(0);

/// The levels the streaming pressure `level` takes off a texture in `band`:
/// the farthest bands first, the nearest last, so what is in front of the
/// camera keeps its detail longest.
///
/// | level | bands 0-1 (far) | band 2 | band 3 (near) |
/// |-------|-----------------|--------|---------------|
/// | 0     | 0               | 0      | 0             |
/// | 1     | 1               | 0      | 0             |
/// | 2     | 1               | 1      | 0             |
/// | 3     | 2               | 1      | 1             |
/// | 4     | 2               | 2      | 2             |
pub(crate) fn adaptive_drop(level: u32, band: u32) -> u32 {
    let far = band <= 1;
    match level {
        0 => 0,
        1 => u32::from(far),
        2 => u32::from(band <= 2),
        3 => 1 + u32::from(far),
        _ => MOST_TEXTURE_DROP,
    }
}

/// The streaming pressure: how far the streamed textures are thinned below
/// the title's choice, by distance ([`adaptive_drop`]), so the title's
/// streamed pool and the card hold what is near and needed now.
///
/// The title's streaming is sized for a console's memory. On a small card
/// its pool fills, and the title then retries the loads refused at the
/// pool's budget without end: tens of millions of refusals a minute, each
/// under its pager's lock, the CPU spent on them and the refused models
/// (roads, faces) and their lighting left out (#3080). Thinning far textures
/// gives that room back to what is near, which the title then streams by its
/// own jobs; its own priorities and prefetch by motion stay its own.
///
/// Stepped once a frame: up one level after [`RAISE_FRAMES`] frames in a row
/// with refusals at the pool's budget or the card's use past its target;
/// down one after a calm of [`Sample::lower_after`] frames ([`lower_frames`]:
/// [`LOWER_FRAMES`] or [`LOWER_FRAMES_SHORT`]; no refusals, the pool
/// under nine tenths of its budget, the card under its target), the calm
/// asked for doubling each time a lowering is undone soon after
/// ([`BOUNCE_FRAMES`]), up to [`MOST_BOUNCES`] doublings. A card with room
/// stays at level 0: nothing changes there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pressure {
    pub(crate) level: u32,
    /// Frames in a row under pressure, and calm.
    hot: u32,
    calm: u32,
    /// Lowerings undone soon after, which lengthen the calm asked for.
    bounces: u32,
    /// Frames since the last lowering (saturating).
    since_lower: u32,
}

/// One frame's figures for [`Pressure::step`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sample {
    /// Hand-outs refused at the pool's budget or for room since the last step.
    pub(crate) refused: u64,
    /// The pool's use in thousandths of its budget.
    pub(crate) pool_milli: u64,
    /// The card's use is past the layer's target.
    pub(crate) card_over: bool,
    /// The calm frames a lowering asks for, before the bounces' doublings
    /// ([`lower_frames`]).
    pub(crate) lower_after: u32,
}

pub(crate) const MOST_PRESSURE: u32 = 4;
/// The most the card past its target raises the pressure to (far and middle
/// bands thinned, the nearest whole).
const CARD_OVER_MOST: u32 = 2;
const RAISE_FRAMES: u32 = 8;
/// The calm a lowering asks for as LarpCity's #5690 has it: here on a budget
/// under [`SHORT_CALM_BUDGET`], and everywhere with
/// `CMAC_STREAM_PRESSURE_CALM=450`.
const LOWER_FRAMES: u32 = 450;
/// The shorter calm ([`lower_frames`]).
const LOWER_FRAMES_SHORT: u32 = 150;
/// The budget of the card's memory from which the shorter calm is asked.
const SHORT_CALM_BUDGET: u64 = 12 << 30;
const BOUNCE_FRAMES: u32 = 300;
const MOST_BOUNCES: u32 = 3;

/// What `CMAC_STREAM_PRESSURE_CALM` asks for ([`lower_frames`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Calm {
    /// `450`: [`LOWER_FRAMES`] on every card, as before 2026-12-22.
    Long,
    /// `150`: [`LOWER_FRAMES_SHORT`] on every card, as vodka from v0.8.0.
    Short,
    /// Unset or `auto`: by the card's budget.
    ByBudget,
}

/// [`Calm`] of the switch's word.
fn calm_of(word: Option<&str>) -> Calm {
    match word {
        Some("450") => Calm::Long,
        Some("150") => Calm::Short,
        _ => Calm::ByBudget,
    }
}

/// The calm frames a lowering of the streaming pressure asks for (before the
/// bounces' doublings), for what the switch `asked` and a card memory budget
/// of `budget` bytes (none: the system reports no figures).
///
/// vodka (skuza-oss/vodka, GPL-3.0-or-later) shortened the calm from 450 to
/// 150 frames in 82200c5 (v0.8.0 and v0.8.1, "8 GB streaming/recovery
/// tuning"), and larp-more-better v0.8.1 (82a3657, GPL-3.0-or-later) has 150
/// too: thinned textures get their detail back three times sooner once the
/// pressure is gone. Neither has it alone. vodka's commit also thins more at
/// each level and lets a pool nine tenths full recover only on a card sample
/// at or under its target, beside a pool budget that grows and shrinks with
/// the card (its `elastic_tick`); two days later (v0.9.0's release
/// candidates) it let the doubling decay (ccc1da2) and damped returns to its
/// top levels (ac19e71). larp-more-better holds the level
/// while the card is within its reserve of the target on a system budget
/// under 12 GiB, and lowers after the 150 frames with nothing else from 12
/// GiB on. cmac has none of those parts (and a hold would keep textures
/// thinned for longer than now, which this must not do), so the shorter calm
/// is asked only where larp-more-better asks it bare, on a budget (the lower
/// of the system's and the launch's) of at least [`SHORT_CALM_BUDGET`]; under
/// it, and with no figures, the calm stays [`LOWER_FRAMES`]. The doubling
/// after a lowering that is undone soon ([`BOUNCE_FRAMES`]) is cmac's and
/// larp-more-better's alike, and a pool nine tenths full holds the level
/// here as before.
/// `CMAC_STREAM_PRESSURE_CALM=450` asks the long calm everywhere (as before),
/// `=150` the short one everywhere (as vodka). Only with
/// `CMAC_STREAM_PRESSURE=1`: without it nothing is thinned, and there is no
/// calm to wait for. 2026-12-22.
fn lower_frames(asked: Calm, budget: Option<u64>) -> u32 {
    match asked {
        Calm::Long => LOWER_FRAMES,
        Calm::Short => LOWER_FRAMES_SHORT,
        Calm::ByBudget if budget.is_some_and(|b| b >= SHORT_CALM_BUDGET) => LOWER_FRAMES_SHORT,
        Calm::ByBudget => LOWER_FRAMES,
    }
}

impl Default for Pressure {
    fn default() -> Self {
        Self::NEW
    }
}

impl Pressure {
    /// At level 0, with no lowering behind it.
    const NEW: Pressure = Pressure { level: 0, hot: 0, calm: 0, bounces: 0, since_lower: u32::MAX };

    /// Steps by one frame's figures; the new level if it changed.
    pub(crate) fn step(&mut self, s: Sample) -> Option<u32> {
        self.since_lower = self.since_lower.saturating_add(1);
        // The card past its target raises only to CARD_OVER_MOST and holds
        // there: much of its use is no streamed texture's (the runtime's,
        // the title's targets and geometry), and thinning the near ones for
        // it would leave them blurred for good. Refusals raise to the top.
        let card_pressed = s.card_over && self.level < CARD_OVER_MOST;
        let pressed = s.refused > 0 || card_pressed;
        if pressed {
            self.calm = 0;
            self.hot += 1;
            if self.hot >= RAISE_FRAMES && self.level < MOST_PRESSURE {
                self.hot = 0;
                if self.since_lower <= BOUNCE_FRAMES {
                    self.bounces = (self.bounces + 1).min(MOST_BOUNCES);
                }
                self.level += 1;
                return Some(self.level);
            }
            return None;
        }
        self.hot = 0;
        if s.pool_milli >= 900 || (s.card_over && self.level <= CARD_OVER_MOST) {
            // Full but taking what it asks: hold.
            self.calm = 0;
            return None;
        }
        self.calm += 1;
        if self.level > 0 && self.calm >= s.lower_after << self.bounces {
            self.calm = 0;
            self.level -= 1;
            self.since_lower = 0;
            if self.level == 0 {
                self.bounces = self.bounces.saturating_sub(1);
            }
            return Some(self.level);
        }
        None
    }
}

/// [`Pressure::level`], read at every band.
static PRESSURE_LEVEL: AtomicU64 = AtomicU64::new(0);
/// The frame the pressure was last stepped in.
static PRESSURE_FRAME: AtomicU64 = AtomicU64::new(u64::MAX);
/// The pressure and the refusal count at its last step.
static PRESSURE: Mutex<(Pressure, u64)> = Mutex::new((Pressure::NEW, 0));

/// Steps the pressure once for the title's frame `frame`; called as the
/// frame begins (`crate::frame`). A second call for the same frame does
/// nothing.
///
/// With `CMAC_STREAM_PRESSURE=1` as upstream LarpCity has it (#5690, f5fb9e26):
/// for refused loads and from the target on. Taken 2026-12-10 behind this
/// switch: the user's rule since 2026-12-08 is that nothing lowers the textures
/// by itself for the card's size (the memory guard that dropped texture levels
/// was removed then).
///
/// Unset, it is the last resort (2026-12-25: past the budget Windows moves the
/// game's memory to the PC's and a 12 GB card fell to 7 frames a second): only
/// while the card is over the budget itself and the title's pool was held to its
/// least already (`crate::pager::hold`), far bands only, and back as soon as the
/// use is under the target. `0`: never.
pub(crate) fn pressure_tick(frame: u64) {
    trim::start();
    crate::finer::frame(frame);
    crate::patience::frame();
    crate::pager::raise::tick(frame);
    crate::pager::hold::tick(frame);
    static ALWAYS: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| cmac_core::switch::on("CMAC_STREAM_PRESSURE"));
    static NEVER: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::var_os("CMAC_STREAM_PRESSURE").is_some_and(|v| !v.is_empty()) && !*ALWAYS);
    if *NEVER {
        return;
    }
    let last = PRESSURE_FRAME.load(Relaxed);
    if last == frame || PRESSURE_FRAME.compare_exchange(last, frame, Relaxed, Relaxed).is_err() {
        return;
    }
    let Some((refused_total, used, budget)) = crate::pager::pressure_sample() else { return };
    let Ok(mut g) = PRESSURE.try_lock() else { return };
    let (p, seen) = &mut *g;
    let mut refused = refused_total.saturating_sub(*seen);
    *seen = refused_total;
    // (A budget of zero presses nothing: `pressure_figures`, 2026-12-22.)
    let card = pressure_figures(figures());
    let mut card_over = card.is_some_and(|f| f.used > f.target());
    let past_target = card_over;
    if !*ALWAYS {
        (refused, card_over) = (0, card.is_some_and(|f| f.over_budget()) && crate::pager::hold::spent());
    }
    // The calm a lowering asks for: `CMAC_STREAM_PRESSURE_CALM`, or by the
    // card's budget ([`lower_frames`]; vodka 82200c5 and larp-more-better
    // v0.8.1, GPL-3.0-or-later, 2026-12-22).
    static CALM: std::sync::LazyLock<Calm> = std::sync::LazyLock::new(|| {
        let asked = calm_of(cmac_core::switch::word("CMAC_STREAM_PRESSURE_CALM", &["450", "150", "auto"]));
        tracing::info!(
            ?asked,
            "streaming pressure: a lowering asks for a calm of {LOWER_FRAMES_SHORT} frames on a card budget of {} GiB \
             or more and of {LOWER_FRAMES} under it (CMAC_STREAM_PRESSURE_CALM: 450 or 150 for every card, auto)",
            SHORT_CALM_BUDGET >> 30
        );
        asked
    });
    let lower_after = lower_frames(*CALM, card.map(|f| f.budget));
    let pool_milli = match *ALWAYS {
        true if budget != 0 => (u128::from(used) * 1000 / u128::from(budget)) as u64,
        // (The last resort holds its level until the use is under the target.)
        false if past_target => 1000,
        _ => 0,
    };
    // (`is_multiple_of` for this toolchain's clippy, 2026-12-10; upstream #5690.)
    if frame.is_multiple_of(600) {
        tracing::debug!(
            level = p.level,
            pool_mb = used >> 20,
            budget_mb = budget >> 20,
            refused,
            card_over,
            lower_after,
            bands = BAND_CALLS.load(Relaxed),
            "streaming pressure"
        );
    }
    if let Some(level) = p.step(Sample { refused, pool_milli, card_over, lower_after }) {
        PRESSURE_LEVEL.store(u64::from(level), Relaxed);
        tracing::info!(
            level,
            pool_mb = used >> 20,
            budget_mb = budget >> 20,
            refused,
            card_over,
            "streaming pressure: far streamed textures thinned to level {level} of {MOST_PRESSURE} (0: as the title \
             chooses); the nearest keep their detail longest"
        );
    }
}

/// The streaming pressure's level now, for the menu and the panel.
pub fn pressure_level() -> u32 {
    PRESSURE_LEVEL.load(Relaxed) as u32
}

/// The title's band choice is the layer's: [`ask_texture_drop`] reaches it.
pub fn texture_drop_placed() {
    TEXTURE_DROP_PLACED.store(true, Relaxed);
}

/// The texture detail's line for the menu: empty when it takes effect.
pub fn texture_drop_status() -> String {
    if TEXTURE_DROP_PLACED.load(Relaxed) {
        String::new()
    } else {
        cmac_core::i18n::text("status.texture_drop_inactive").to_owned()
    }
}

/// Whether the streamed textures' heaps may grow by `bytes`: the use, with
/// what those heaps grew by since the frame's look, stays at or under the
/// target. With no figures, they may.
pub(crate) fn may_grow(bytes: u64) -> bool {
    let (Some(f), at_look) = look() else { return true };
    let grown = crate::texheap::bytes().map_or(0, |[heaps, _]| heaps.saturating_sub(at_look));
    f.used + grown + bytes <= f.target()
}

/// Whether the learning library's loading ahead (cmac-hle `dstorage::prefetch`, A4, 2026-12-23)
/// may read now as far as this crate can tell: the title is not building pipelines in bulk,
/// fewer pipelines are being made than there are spare processors (all but 8, at least 1), and
/// the streamed textures' heaps still have room under the card's target (a texture's worth,
/// 16 MiB). Relaxed loads and the frame's figures; no lock.
pub fn prefetch_quiet() -> bool {
    static SPARE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let spare = *SPARE.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(8).max(1) as u64));
    quiet(crate::pipeline::bulk_building(), crate::pipeline::host_counts()[2], spare, may_grow(16 << 20))
}

/// [`prefetch_quiet`]'s rule. Pure.
fn quiet(bulk: bool, making: u64, spare: u64, room: bool) -> bool {
    !bulk && making < spare && room
}

/// Whether a copy of title memory of `bytes` may be made in the card's
/// memory instead of the PC's (`crate::shadow`): with it the use stays
/// under four fifths of the budget. Copies are made as the world loads,
/// before its textures and targets are on the card: the fifth is theirs.
/// With no figures, it may. What was allowed since the frame's look is
/// counted with the use: a load makes many copies between two looks.
pub(crate) fn may_place(bytes: u64) -> bool {
    let Some(f) = figures() else { return true };
    // (Less Ray Reconstruction's or frame generation's room with `CMAC_UPSCALER_ROOM=1`: vodka 9ce1d88,
    // PR #150; 2026-12-10, Ray Reconstruction counted since 2026-12-22.)
    // (Less the tight-card reserve: vodka 0.8.1 f5377c8, 2026-12-20.)
    let cap = copy_cap(f.budget);
    // From larp-amd (iceboerg00/larp-amd, GPL-3.0-or-later) b53f699, by TibixDev (its pull
    // request 727), 2026-12-10: the check and the count are one step, so two threads that
    // place at once cannot both take the last bytes under the limit (a load makes many copies
    // on several threads between two looks). `CMAC_PLACE_RESERVE=0`: the two steps as before.
    // (The limit is vodka's cap above since the merge of the two ports, the same day.)
    if place_reserve() {
        return reserve_placement(&PLACED_SINCE, f.used, cap, bytes);
    }
    let may = f.used + PLACED_SINCE.load(Relaxed) + bytes <= cap;
    if may {
        PLACED_SINCE.fetch_add(bytes, Relaxed);
    }
    may
}

/// Whether [`may_place`] reserves its bytes in one atomic step: on unless
/// `CMAC_PLACE_RESERVE=0`, read once. (larp-amd b53f699 has no switch; the switch is ours,
/// 2026-12-10.)
fn place_reserve() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("CMAC_PLACE_RESERVE").map_or(true, |v| v.trim() != "0"))
}

/// Adds `bytes` to `placed` if the card's `used` and what was placed stay at or under `limit`
/// with them: whether it did. No sum wraps. From larp-amd b53f699, by TibixDev (2026-12-10).
fn reserve_placement(placed: &AtomicU64, used: u64, limit: u64, bytes: u64) -> bool {
    placed
        .fetch_update(Relaxed, Relaxed, |current| {
            let next = current.checked_add(bytes)?;
            (next <= limit.checked_sub(used)?).then_some(next)
        })
        .is_ok()
}

/// The bytes [`may_place`] would still allow now: what is left under its cap ([`placement_cap`]:
/// four fifths of the budget, less the opt-in room for frame generation) after the use and what
/// was placed since the frame's look; 0 with no figures (the mover then moves nothing). From
/// vodka 64253c8 (`placeline`), 2026-12-10; the cap shared with `may_place` in the merge of the
/// same day, so the mover never places past what a new copy may.
fn placement_room() -> u64 {
    figures().map_or(0, |f| copy_cap(f.budget).saturating_sub(f.used.saturating_add(PLACED_SINCE.load(Relaxed))))
}

/// `CMAC_COPY_ADMIT_RESERVE_MB`: the room copies leave under four fifths of
/// the budget on a card under [`SHARE_UNDER`]; unset, 512 MiB (768 MiB with
/// frames generated), `0` the cap as before. Read once.
fn copy_admit_reserve() -> Option<u64> {
    static RESERVE: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *RESERVE.get_or_init(|| {
        std::env::var("CMAC_COPY_ADMIT_RESERVE_MB").ok()?.trim().parse::<u64>().ok().map(|mib| mib.saturating_mul(1 << 20))
    })
}

/// The use copies placed on the card may bring it to now ([`copy_placement_cap`]).
fn copy_cap(budget: u64) -> u64 {
    let reserve = copy_admit_reserve();
    let generating = || crate::dlssfg::generated_each() > 0 || crate::slfg::generated_each() > 0;
    let upscaler = upscaler_room() || (reserve != Some(0) && generating());
    let plain = copy_placement_cap(budget, upscaler, reserve);
    // (Less what the running DLSS features hold, with `CMAC_FEATURE_RESERVE`; a room named in MB by
    // `CMAC_COPY_ADMIT_RESERVE_MB` stands as named, as in vodka v0.9.0. 2026-12-22.)
    match room::reserve_asked() {
        room::Reserve::Off => plain,
        _ if reserve.is_some() => plain,
        asked => room::feature_cap(asked, budget, room::features_now(), room::headroom_now(), plain),
    }
}

/// The copy admission limit: on a card under [`SHARE_UNDER`], four fifths of
/// the budget less a reserve (512 MiB, 768 MiB with frame generation, or
/// `reserve`), never under half the budget, so a tight card keeps room for
/// the textures and targets that come after the copies; on a larger card
/// four fifths as before. An explicit zero is [`placement_cap`] unchanged.
/// From vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later), f5377c8 (tight-card
/// copy admission).
fn copy_placement_cap(budget: u64, upscaler: bool, reserve: Option<u64>) -> u64 {
    let room = match reserve {
        Some(0) => return placement_cap(budget, upscaler),
        Some(bytes) => bytes,
        None if budget >= SHARE_UNDER => 0,
        None if upscaler => 768 << 20,
        None => 512 << 20,
    };
    (budget / 10 * 8).saturating_sub(room).max(budget / 2)
}

/// What the copies leave on a card under [`SHARE_UNDER`] for Ray
/// Reconstruction or frame generation, past the fifth, with
/// `CMAC_UPSCALER_ROOM=1`: their own targets and input copies, and what NGX
/// and Streamline make for themselves, which no pool names. Vodka's
/// estimate, not a measurement: at a 1440p render the guides are about
/// 100 MB and frame generation's input copies 30 to 45 MB a frame held, and
/// the runtimes' own share is not reported.
const UPSCALER_ROOM: u64 = 512 << 20;

/// The use the copies placed on the card may bring the card's to: four
/// fifths of the budget, as before; less [`UPSCALER_ROOM`] on a card under
/// [`SHARE_UNDER`] where `room` is asked for. A copy past it is placed in
/// the PC's memory, which costs reads over the bus; past the budget the
/// system pages and the device can be removed. From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) 9ce1d88, its PR #150 by NAJEMWEHBE (issues #114, #99),
/// ported 2026-12-10 as an opt-in.
fn placement_cap(budget: u64, room: bool) -> u64 {
    let cap = budget / 10 * 8;
    if room && budget < SHARE_UNDER { cap.saturating_sub(UPSCALER_ROOM) } else { cap }
}

/// Whether a `CMAC_UPSCALER_ROOM` value asks for the room: `1` or `on`.
fn upscaler_room_switch(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1" || v.trim().eq_ignore_ascii_case("on"))
}

/// Whether [`placement_cap`] leaves Ray Reconstruction or frame generation
/// its room now: `CMAC_UPSCALER_ROOM=1` and one of them is in use
/// ([`upscaler_on`]). Off by default, against vodka's always on: it is a
/// budget that follows the card's size, which this project's rule leaves to
/// the user (nothing is lowered by card size unless asked). Ray
/// Reconstruction is counted as vodka counts it since its hooks were ported
/// (2026-12-22); the switch is read first, so with it unset nothing of Ray
/// Reconstruction is asked here.
fn upscaler_room() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let on = *ON.get_or_init(|| {
        let on = upscaler_room_switch(std::env::var("CMAC_UPSCALER_ROOM").ok().as_deref());
        if on {
            tracing::info!(
                "card memory: with Ray Reconstruction or frame generation on, {} MB fewer copies are placed on a card \
                 under 10 GB (CMAC_UPSCALER_ROOM=1)",
                UPSCALER_ROOM >> 20
            );
        }
        on
    });
    on && upscaler_on(crate::rr::ready, || crate::dlssfg::generated_each() > 0 || crate::slfg::generated_each() > 0)
}

/// Whether a feature that needs the room is in use: Ray Reconstruction ready
/// (asked, its runtime there and not given up; its guides are about 100 MB at
/// a 1440p render), or frames being generated. From vodka 0.8.1
/// (skuza-oss/vodka, GPL-3.0-or-later) `cardmem.rs` `upscaler_on`
/// (`rr::ready() || dlssfg::generated_each() > 0`), with Streamline's frame
/// generation, which is this tree's.
fn upscaler_on(rr_ready: impl FnOnce() -> bool, generating: impl FnOnce() -> bool) -> bool {
    rr_ready() || generating()
}

#[cfg(test)]
mod placement_tests {
    //! From vodka (skuza-oss/vodka, GPL-3.0-or-later) 9ce1d88, PR #150; 2026-12-10.
    use super::*;

    const GIB: u64 = 1 << 30;
    /// What the system gives a card of 8 GB, about.
    const EIGHT_GB_BUDGET: u64 = 71 * GIB / 10;

    #[test]
    fn a_tight_card_reserves_room_for_copies_and_zero_keeps_the_old_cap() {
        const MIB: u64 = 1 << 20;
        let plain = EIGHT_GB_BUDGET / 10 * 8;
        assert_eq!(copy_placement_cap(EIGHT_GB_BUDGET, false, None), plain - 512 * MIB);
        assert_eq!(copy_placement_cap(EIGHT_GB_BUDGET, true, None), plain - 768 * MIB);
        assert_eq!(copy_placement_cap(EIGHT_GB_BUDGET, false, Some(256 * MIB)), plain - 256 * MIB);
        assert_eq!(copy_placement_cap(EIGHT_GB_BUDGET, false, Some(0)), placement_cap(EIGHT_GB_BUDGET, false));
        assert_eq!(copy_placement_cap(EIGHT_GB_BUDGET, true, Some(0)), placement_cap(EIGHT_GB_BUDGET, true));
        assert_eq!(copy_placement_cap(EIGHT_GB_BUDGET, false, Some(u64::MAX)), EIGHT_GB_BUDGET / 2);
        assert_eq!(copy_placement_cap(16 * GIB, true, None), 16 * GIB / 10 * 8);
    }

    #[test]
    fn a_small_card_keeps_room_for_frame_generation_only_when_asked() {
        let plain = placement_cap(EIGHT_GB_BUDGET, false);
        assert_eq!(plain, EIGHT_GB_BUDGET / 10 * 8, "not asked: as before");
        assert_eq!(plain - placement_cap(EIGHT_GB_BUDGET, true), UPSCALER_ROOM);
    }

    #[test]
    fn cards_with_room_place_as_before() {
        for budget in [SHARE_UNDER, 15 * GIB, 16 * GIB, 22 * GIB, 24 * GIB] {
            assert_eq!(placement_cap(budget, true), budget / 10 * 8, "budget {} MB", budget >> 20);
            assert_eq!(placement_cap(budget, false), budget / 10 * 8);
        }
        // A budget under the room itself never underflows.
        assert_eq!(placement_cap(UPSCALER_ROOM / 2, true), 0);
    }

    #[test]
    fn the_room_is_off_unless_asked_for() {
        assert!(!upscaler_room_switch(None));
        for off in ["", "0", "off", "2"] {
            assert!(!upscaler_room_switch(Some(off)), "{off:?}");
        }
        for on in ["1", " 1 ", "on", "ON"] {
            assert!(upscaler_room_switch(Some(on)), "{on:?}");
        }
    }

    // vodka's `upscaler_on`: Ray Reconstruction counts as frame generation does.
    #[test]
    fn ray_reconstruction_takes_the_room_as_frame_generation_does() {
        assert!(!upscaler_on(|| false, || false));
        assert!(upscaler_on(|| true, || false), "Ray Reconstruction alone");
        assert!(upscaler_on(|| false, || true), "frame generation alone");
        assert!(upscaler_on(|| true, || panic!("not asked once Ray Reconstruction is ready")));
        // The room it then takes on a card of 8 GB, and none on one with room.
        assert_eq!(placement_cap(EIGHT_GB_BUDGET, false) - placement_cap(EIGHT_GB_BUDGET, true), 512 << 20);
        assert_eq!(placement_cap(16 * GIB, true), placement_cap(16 * GIB, false));
    }
}

/// Whether the host copies of the title's alias pool share memory as the
/// title's resources share pages (`crate::poolheap`): under a budget of
/// 10 GB, as in cmac (as a Series S, with a host copy each, the layer held
/// 9.4 to 9.7 GB on the card). `CMAC_ALIAS_SHARE=1` shares on every card,
/// `=0` on none, `=10` (or unset) by the budget. Upstream LarpCity #5653
/// (e0697ebf, taken 2026-12-10): `true`/`on`/`yes` and
/// `false`/`off`/`no` say the same as `1` and `0`.
///
/// By the budget again since 2026-12-09 (it was on every card from
/// 2026-12-07, "a saving goes to every card it fits"): shared, the pool
/// gives the coloured outlines along the waterline (green, red and magenta
/// on edges and corners of objects in front of water, worse up close and at
/// native than at DLSS Balanced) that cmac's players report on the cards it
/// shares on, and that went away for them with sharing off (cmac issue
/// 1816). The user saw them on a 16 GB card here and asked for the fix. A
/// card with 10 GB or more has the room: about 0.7 to 1.3 GB more on it,
/// as in LarpCity.
///
/// Beer RR (`crate::rrraw`, 2026-12-22) is not armed with the pool shared
/// (`cmac_hle::rrtitle` asks here first, hence `pub`): what it reads and
/// writes must lie in memory of its own. Armed before there were figures, the
/// answer stays no for the run.
pub fn share_pool() -> bool {
    // By the first figures there are, and then for the run: the budget
    // moves while the title runs, and a pool laid out is not taken apart.
    static BY_BUDGET: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    share_asked().unwrap_or_else(|| match BY_BUDGET.get() {
        Some(&share) => share,
        None if crate::rrraw::armed() => *BY_BUDGET.get_or_init(|| false),
        // (Kept from the first budget that is one: a budget of zero said "shared" for the run
        // on a card with room. vodka 7b6aca2, larp-more-better v0.8.1; 2026-12-22.)
        None => cached_tight_budget(&BY_BUDGET, figures, zero_unknown()),
    })
}

/// What `CMAC_ALIAS_SHARE` says for the run, if anything.
fn share_asked() -> Option<bool> {
    static ASKED: std::sync::LazyLock<Option<bool>> =
        std::sync::LazyLock::new(|| parse_alias_share_override(std::env::var_os("CMAC_ALIAS_SHARE").as_deref()));
    *ASKED
}

/// Whether the alias pool's host copies share memory with those this layer reads late kept apart (`crate::poolheap`,
/// `apart`), where [`share_pool`] does not share them (2026-12-26): on an NVIDIA card of its own memory with a budget under
/// [`SHARE_APART_UNDER`], on Windows' own driver; in tiles only, which share a heap tile only for the very same page, so the
/// outlines of issue 1816 have nothing to come from. LARP More Better v0.8.1 shares there too, by need (`shares_by_need`).
/// `CMAC_ALIAS_SHARE_APART=1` or `0` says it for the run whatever the card; without it `CMAC_ALIAS_SHARE=0` shares nothing.
/// (Both together, `CMAC_ALIAS_SHARE=0;CMAC_ALIAS_SHARE_APART=1`, try it with raw reflections on a budget under
/// [`SHARE_UNDER`], where [`share_pool`] would share everything and those stay off.)
pub(crate) fn share_apart() -> bool {
    static ASKED: std::sync::LazyLock<Option<bool>> =
        std::sync::LazyLock::new(|| pack_copies_asked(std::env::var("CMAC_ALIAS_SHARE_APART").ok().as_deref()));
    // By the first budget that is one, and then for the run, as [`share_pool`].
    static BY_CARD: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    ASKED.unwrap_or_else(|| match BY_CARD.get() {
        _ if share_asked() == Some(false) => false,
        Some(&share) => share,
        None => pressure_figures(figures()).is_some_and(|f| {
            *BY_CARD.get_or_init(|| {
                let nvidia = crate::host::host().is_some_and(|h| h.is_discrete_nvidia());
                let share = shares_apart(nvidia, crate::host::on_wine(), f.budget);
                tracing::info!(share, nvidia, budget_mb = f.budget >> 20, "alias pool: shared on a card under 14 GB, what is read late kept apart (CMAC_ALIAS_SHARE_APART)");
                share
            })
        }),
    })
}

/// [`share_apart`]'s rule by the card.
fn shares_apart(nvidia: bool, wine: bool, budget: u64) -> bool {
    nvidia && !wine && budget < SHARE_APART_UNDER
}

/// Parses `CMAC_ALIAS_SHARE` using the shared switch words (case-insensitive,
/// surrounding whitespace ignored). Blank or unrecognised values return `None`
/// so the automatic `< 10 GiB` budget rule applies; so does this tree's `10`
/// (by the budget, documented since 2026-12-09), without a warning.
fn parse_alias_share_override(value: Option<&std::ffi::OsStr>) -> Option<bool> {
    match cmac_core::switch::word_in("CMAC_ALIAS_SHARE", value, &["1", "true", "on", "yes", "0", "false", "off", "no", "10"]) {
        Some("1" | "true" | "on" | "yes") => Some(true),
        Some("0" | "false" | "off" | "no") => Some(false),
        _ => None,
    }
}

// Upstream #3169 (release/v1.3.1 rc.4, taken 2026-12-10): AMD cards only.
/// Whether the small host copies are packed into heaps they share
/// (`crate::copyheaps`): on an AMD card whose budget is under
/// [`SHARE_UNDER`], on Windows ([`packs_on`]), where a committed buffer of
/// 64 KiB takes 256 KiB. Packing saves memory and nothing else, so other
/// cards make each copy committed. `CMAC_PACK_COPIES=1` or `0` says it for
/// the run, whatever the card.
pub(crate) fn pack_copies() -> bool {
    static ASKED: std::sync::LazyLock<Option<bool>> =
        std::sync::LazyLock::new(|| pack_copies_asked(std::env::var("CMAC_PACK_COPIES").ok().as_deref()));
    // By the first figures there are, and then for the run, as
    // [`share_pool`].
    static BY_CARD: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    ASKED.unwrap_or_else(|| match BY_CARD.get() {
        Some(&pack) => pack,
        // (From the first budget that is one, as [`share_pool`]; 2026-12-22.)
        None => pressure_figures(figures()).is_some_and(|f| {
            *BY_CARD.get_or_init(|| {
                packs_on(crate::host::host().is_some_and(|h| h.is_amd()), crate::host::on_wine(), f.budget)
            })
        }),
    })
}

// LarpCity #5850 (RedactedMule, b44b6c9ed): the value is read with the spaces around it gone
// (cmd keeps one after `set X=1 && ...`) (2026-12-12).
/// What `CMAC_PACK_COPIES`'s value `value` asks for: `1` packs, `0` does
/// not, and anything else (unset or not text included) leaves it to the
/// card. The spaces around the word are gone first: cmd keeps the one after
/// `set CMAC_PACK_COPIES=1 && ...`, which would otherwise read as the card's
/// rule. No other word is taken, as before (`on` included).
fn pack_copies_asked(value: Option<&str>) -> Option<bool> {
    match value.map(str::trim) {
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => None,
    }
}

/// [`pack_copies`]' rule by the card: an AMD card's, with a budget under
/// [`SHARE_UNDER`], on Windows' own driver. Under Wine the calls go to
/// vkd3d-proton, whose small committed buffers were not measured, so there
/// each copy stays committed (`CMAC_PACK_COPIES=1` still packs them).
fn packs_on(amd: bool, wine: bool, budget: u64) -> bool {
    amd && !wine && budget < SHARE_UNDER
}

/// The budget under which the alias pool's host copies share memory
/// ([`share_pool`]; the default again since 2026-12-09).
const SHARE_UNDER: u64 = 10 << 30;

/// The budget under which [`share_apart`] shares: cards of 12 GB and less. (One of 16 GB has the room.)
const SHARE_APART_UNDER: u64 = 14 << 30;

/// Whether the card's budget is under 10 GiB ([`SHARE_UNDER`]) by this
/// frame's figures (false with none): the placed textures' heaps are made
/// smaller there (`crate::texheap`, `CMAC_TEX_POOLS`). A heap's size only;
/// no budget is lowered by it. From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) ed07de8, ported 2026-12-10.
pub(crate) fn tight_budget() -> bool {
    // (A budget of zero is not a small card: `pressure_figures`, 2026-12-22.)
    pressure_figures(figures()).is_some_and(|f| f.budget < SHARE_UNDER)
}

/// Whether the card's budget is under `bytes`, as [`tight_budget`] asks it of
/// 10 GiB: for what is sized for 12 GB cards too, whose budget (10.3 GB on one
/// a player sent the log of) lies just over that line. 2026-12-25.
pub(crate) fn budget_under(bytes: u64) -> bool {
    pressure_figures(figures()).is_some_and(|f| f.budget < bytes)
}

/// Whether `more` bytes on the card would bring its use to the target
/// ([`Figures::base_target`]); false with no figures. By the last look at the
/// system where there is one: the worker that makes heaps ahead asks too, and
/// never looks itself. 2026-12-25, for the streamed geometry's heaps
/// (`crate::heaps`).
pub(crate) fn near_target(more: u64) -> bool {
    pressure_figures(last_figures().or_else(figures)).is_some_and(|f| f.used.saturating_add(more) >= f.base_target())
}

/// The bytes [`may_place`] allowed since the last look at the system.
static PLACED_SINCE: AtomicU64 = AtomicU64::new(0);

// What was given up and what went past the target, since the last line.
const LOOKS: usize = 0;
const LOOKS_OVER: usize = 1;
/// Kept textures dropped for the target, and their bytes.
pub(crate) const KEPT_DROPPED: usize = 2;
pub(crate) const KEPT_DROPPED_BYTES: usize = 3;
/// Textures placed in a heap made past the target (no room in the heaps
/// there were), and textures larger than a heap, given one of their own.
pub(crate) const PAST_TARGET: usize = 4;
pub(crate) const OWN_HEAP: usize = 5;
/// Streamed textures placed; those of them placed on 4 KiB, and the bytes
/// that took less than the default alignment would have
/// (`crate::texheap`).
pub(crate) const PLACED: usize = 6;
pub(crate) const PLACED_SMALL: usize = 7;
pub(crate) const PLACED_SMALL_SAVED: usize = 8;
const COUNTS: usize = 9;

static COUNT: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

/// Counts `n` of `what` (one of the constants above).
pub(crate) fn add(what: usize, n: u64) {
    COUNT[what].fetch_add(n, Relaxed);
}

/// The budget's part of the account's line (`crate::hostmem` `line`), with
/// `kept` bytes of kept textures and the account `a`; the counts are since
/// the last call.
pub(crate) fn line(a: &crate::hostmem::Account, kept: u64) -> String {
    let c: [u64; COUNTS] = std::array::from_fn(|i| COUNT[i].swap(0, Relaxed));
    let mb = |b: u64| b >> 20;
    let Some(f) = figures() else {
        return "; the card's budget: the system reports no figures, so nothing is bounded".to_owned();
    };
    let mut by = [0u64; CLASSES.len()];
    for (pool, bytes) in a.largest(crate::hostmem::Place::Card) {
        by[class(pool) as usize] += bytes;
    }
    // The kept textures are the streamed pool's cache; the heaps' free
    // space is nobody's.
    let kept = kept.min(by[Class::TitleDemand as usize]);
    by[Class::TitleDemand as usize] -= kept;
    by[Class::Cache as usize] += kept + a.free[crate::hostmem::Place::Card as usize];
    let named: u64 = by.iter().sum();
    by[Class::Required as usize] += f.used.saturating_sub(named);
    let classes = CLASSES.iter().map(|&(class, name)| format!("{name} {}", mb(by[class as usize]))).collect::<Vec<_>>().join(", ");
    // (Their sizes differ with the size-segregated pools: the pooled bytes and
    // the largest heap size, `CMAC_TEX_POOLS`; vodka ed07de8, 2026-12-10.)
    let heaps = crate::texheap::blocks().map_or(String::new(), |[blocks, pooled, all]| {
        format!(
            "; the streamed textures' heaps: {blocks} of {} MB in all ({} MB at most each), {} MB in heaps of one \
             texture",
            mb(pooled),
            mb(crate::texheap::block()),
            mb(all.saturating_sub(pooled))
        )
    });
    format!(
        "; the card's budget: target {} of a budget of {}{}, the use {} it by {}; by class: {classes} (what no pool names \
         is with the required){heaps}; since the last line: {} of {} looks over the target, {} kept textures dropped for \
         it ({} MB), {} textures placed in a heap made past it, {} given a heap of their own; of {} streamed textures \
         placed {} on 4 KiB, {} MB less than at 64 KiB{}{}",
        mb(f.target()),
        mb(f.budget),
        if f.budget < f.system { " (--card-budget or CMAC_CARD_LIKE_MB)" } else { "" },
        if f.used > f.target() { "over" } else { "under" },
        mb(f.used.abs_diff(f.target())),
        c[LOOKS_OVER],
        c[LOOKS],
        c[KEPT_DROPPED],
        mb(c[KEPT_DROPPED_BYTES]),
        c[PAST_TARGET],
        c[OWN_HEAP],
        c[PLACED],
        c[PLACED_SMALL],
        mb(c[PLACED_SMALL_SAVED]),
        trim::summary(),
        commit::summary(),
    )
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::*;

    /// The loading ahead (A4) waits for bulk pipeline building, a busy compiler and a full card.
    #[test]
    fn prefetch_is_quiet_only_without_bulk_building_busy_compiles_or_a_full_card() {
        assert!(quiet(false, 0, 24, true));
        assert!(quiet(false, 23, 24, true));
        assert!(!quiet(false, 24, 24, true), "as many being made as spare processors");
        assert!(!quiet(true, 0, 24, true), "bulk building");
        assert!(!quiet(false, 0, 24, false), "no room on the card");
    }

    // Upstream #5653's test (e0697ebf), with this tree's `10` (by the
    // budget) among the automatic values (2026-12-10).
    #[test]
    fn pack_copies_asked_is_trimmed_one_or_zero_only() {
        // `1` and `0`, the spaces around them gone (cmd keeps the trailing
        // one after `set CMAC_PACK_COPIES=1 && ...`).
        for (value, asked) in [("1", true), ("1 ", true), (" 1 ", true), ("0", false), ("0 ", false), (" 0", false)] {
            assert_eq!(pack_copies_asked(Some(value)), Some(asked), "{value:?}");
        }
        // Nothing else is taken: the card's rule decides, as before.
        for value in [None, Some(""), Some("   "), Some("on"), Some("true"), Some("2"), Some("11")] {
            assert_eq!(pack_copies_asked(value), None, "{value:?}");
        }
    }

    #[test]
    fn alias_share_override_accepts_switch_words_and_whitespace() {
        for on in ["1", "true", "TRUE", "on", " yes ", " 1 "] {
            assert_eq!(parse_alias_share_override(Some(OsStr::new(on))), Some(true), "{on:?}");
        }
        for off in ["0", "false", "FALSE", "off", " no ", " 0 "] {
            assert_eq!(parse_alias_share_override(Some(OsStr::new(off))), Some(false), "{off:?}");
        }
        for auto in [None, Some(""), Some("   "), Some("auto"), Some("maybe"), Some("10"), Some(" 10 ")] {
            assert_eq!(parse_alias_share_override(auto.map(OsStr::new)), None, "{auto:?}");
        }
    }

    #[test]
    fn a_12_gb_nvidia_card_shares_with_what_is_read_late_apart() {
        let mb = |n: u64| n << 20;
        assert!(shares_apart(true, false, mb(11_315)) && shares_apart(true, false, mb(7_100)));
        assert!(!shares_apart(true, false, mb(15_227)), "a 16 GB card has the room");
        assert!(!shares_apart(false, false, mb(11_315)), "not measured on other makers' cards");
        assert!(!shares_apart(true, true, mb(11_315)), "nor under Wine");
    }

    // larp-amd b53f699's test (TibixDev, its pull request 727), 2026-12-10.
    #[test]
    fn only_one_racing_request_can_take_the_last_bytes() {
        let placed = AtomicU64::new(0);
        let barrier = std::sync::Barrier::new(8);
        let winners = std::thread::scope(|s| {
            let workers: Vec<_> = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        barrier.wait();
                        reserve_placement(&placed, 16, 24, 8)
                    })
                })
                .collect();
            workers.into_iter().map(|w| usize::from(w.join().unwrap())).sum::<usize>()
        });
        assert_eq!(winners, 1);
        assert_eq!(placed.load(Relaxed), 8);
        assert!(!reserve_placement(&placed, 25, 24, 0));
        assert!(!reserve_placement(&placed, 0, u64::MAX, u64::MAX));
        assert_eq!(placed.load(Relaxed), 8);
    }

    // The one step allows what the two steps allowed, a thread at a time (ours, 2026-12-10).
    #[test]
    fn a_reservation_allows_what_the_sum_allowed() {
        for (used, since, limit, bytes) in [(10u64, 0u64, 80u64, 70u64), (10, 0, 80, 71), (10, 60, 80, 10), (10, 60, 80, 11), (0, 0, 0, 0)] {
            let placed = AtomicU64::new(since);
            let before = used + since + bytes <= limit;
            assert_eq!(reserve_placement(&placed, used, limit, bytes), before, "{used} {since} {limit} {bytes}");
            assert_eq!(placed.load(Relaxed), if before { since + bytes } else { since });
        }
    }

    const PRESSED: Sample = Sample { refused: 1000, pool_milli: 1000, card_over: false, lower_after: LOWER_FRAMES };
    const CALM: Sample = Sample { refused: 0, pool_milli: 700, card_over: false, lower_after: LOWER_FRAMES };

    fn run(p: &mut Pressure, s: Sample, frames: u32) -> Vec<u32> {
        (0..frames).filter_map(|_| p.step(s)).collect()
    }

    #[test]
    fn far_bands_are_thinned_first_and_the_nearest_last() {
        for level in 0..=MOST_PRESSURE {
            for band in 0..3 {
                assert!(adaptive_drop(level, band) >= adaptive_drop(level, band + 1), "level {level} band {band}");
            }
            if level < MOST_PRESSURE {
                for band in 0..=3 {
                    assert!(adaptive_drop(level, band) <= adaptive_drop(level + 1, band));
                }
            }
        }
        assert_eq!((0..=3).map(|b| adaptive_drop(0, b)).collect::<Vec<_>>(), [0, 0, 0, 0]);
        assert_eq!((0..=3).map(|b| adaptive_drop(1, b)).collect::<Vec<_>>(), [1, 1, 0, 0]);
        assert_eq!((0..=3).map(|b| adaptive_drop(MOST_PRESSURE, b)).collect::<Vec<_>>(), [2, 2, 2, 2]);
    }

    #[test]
    fn a_card_with_room_is_never_thinned() {
        let mut p = Pressure::default();
        assert!(run(&mut p, CALM, 10_000).is_empty());
        assert!(run(&mut p, Sample { pool_milli: 950, ..CALM }, 10_000).is_empty());
        assert_eq!(p.level, 0);
    }

    #[test]
    fn refusals_raise_fast_and_calm_lowers_slowly() {
        let mut p = Pressure::default();
        assert_eq!(run(&mut p, PRESSED, RAISE_FRAMES * MOST_PRESSURE), [1, 2, 3, 4]);
        // Held at the most.
        assert!(run(&mut p, PRESSED, 1000).is_empty());
        // A full pool that takes what it asks for holds the level.
        assert!(run(&mut p, Sample { pool_milli: 990, ..CALM }, 10_000).is_empty());
        assert_eq!(run(&mut p, CALM, LOWER_FRAMES - 1), Vec::<u32>::new());
        assert_eq!(run(&mut p, CALM, 1), [3]);
        // The card past its target presses as refusals do.
        let mut q = Pressure::default();
        assert_eq!(run(&mut q, Sample { pool_milli: 500, card_over: true, ..CALM }, RAISE_FRAMES), [1]);
    }

    const GIB: u64 = 1 << 30;

    // After vodka 82200c5's `a_busy_pool_recovers_every_150_calm_frames_at_or_below_target` (GPL-3.0-or-later;
    // 2026-12-22): with the shorter calm every level comes back after 150 calm frames, the nearest textures first.
    // Not vodka's rule for the pool: one nine tenths full holds the level here, as before.
    #[test]
    fn the_shorter_calm_gives_a_level_back_every_150_calm_frames() {
        assert_eq!(LOWER_FRAMES_SHORT, 150);
        let short = Sample { lower_after: lower_frames(Calm::ByBudget, Some(16 * GIB)), ..CALM };
        let mut p = Pressure::default();
        assert_eq!(run(&mut p, PRESSED, RAISE_FRAMES * MOST_PRESSURE), [1, 2, 3, 4]);
        for level in (0..MOST_PRESSURE).rev() {
            assert!(run(&mut p, short, LOWER_FRAMES_SHORT - 1).is_empty(), "to {level}");
            assert_eq!(run(&mut p, short, 1), [level]);
        }
        assert!(run(&mut p, short, 10_000).is_empty());
        // The long calm takes three times as long for each.
        let mut q = Pressure::default();
        run(&mut q, PRESSED, RAISE_FRAMES * MOST_PRESSURE);
        assert!(run(&mut q, CALM, LOWER_FRAMES_SHORT * 3 - 1).is_empty());
        assert_eq!(run(&mut q, CALM, 1), [3]);
        // A pool nine tenths full holds the level with either calm.
        let mut full = Pressure::default();
        run(&mut full, PRESSED, RAISE_FRAMES * MOST_PRESSURE);
        assert!(run(&mut full, Sample { pool_milli: 920, ..short }, 10_000).is_empty());
        assert_eq!(full.level, MOST_PRESSURE);
    }

    // After larp-more-better v0.8.1's `a_budget_of_at_least_12_gib_recovers_within_the_reserve`
    // (GPL-3.0-or-later; 2026-12-22): the shorter calm is asked from a budget of 12 GiB on, and no
    // card is asked for a longer calm than before.
    #[test]
    fn a_budget_of_at_least_12_gib_asks_for_the_shorter_calm() {
        for budget in [6 * GIB, 12 * GIB - 1, 12 * GIB, 16 * GIB] {
            let lower_after = lower_frames(Calm::ByBudget, Some(budget));
            assert_eq!(lower_after, if budget >= 12 * GIB { LOWER_FRAMES_SHORT } else { LOWER_FRAMES }, "{budget}");
            assert!(lower_after <= LOWER_FRAMES);
            let mut p = Pressure::default();
            assert_eq!(run(&mut p, PRESSED, RAISE_FRAMES), [1]);
            let calm = Sample { lower_after, ..CALM };
            let after_short: Vec<u32> = run(&mut p, calm, LOWER_FRAMES_SHORT);
            assert_eq!(after_short.first().copied(), (budget >= 12 * GIB).then_some(0), "{budget}");
            let rest = run(&mut p, calm, LOWER_FRAMES - LOWER_FRAMES_SHORT);
            assert_eq!(p.level, 0, "{budget}");
            assert_eq!(rest.len(), usize::from(budget < 12 * GIB), "{budget}");
        }
        // No figures from the system: as before.
        assert_eq!(lower_frames(Calm::ByBudget, None), LOWER_FRAMES);
    }

    // `CMAC_STREAM_PRESSURE_CALM`: 450 and 150 hold on every card, auto and anything else go by the budget.
    #[test]
    fn the_calm_switch_asks_one_calm_for_every_card() {
        assert_eq!(calm_of(Some("450")), Calm::Long);
        assert_eq!(calm_of(Some("150")), Calm::Short);
        assert_eq!(calm_of(Some("auto")), Calm::ByBudget);
        assert_eq!(calm_of(None), Calm::ByBudget);
        for budget in [None, Some(6 * GIB), Some(16 * GIB)] {
            assert_eq!(lower_frames(Calm::Long, budget), 450);
            assert_eq!(lower_frames(Calm::Short, budget), 150);
        }
    }

    #[test]
    fn a_small_cards_target_leaves_a_thirty_second_of_its_budget() {
        let f = |budget: u64| Figures { budget, system: budget, used: 0 };
        // A 6 GB laptop's budget: 5226 MB, the target 163 MB under it.
        assert_eq!(f(5226 << 20).target() >> 20, 5226 - 5226 / 32 - 1);
        // A small budget keeps the least margin.
        assert_eq!(f(4096 << 20).target(), (4096 - 160) << 20);
        // A large one a thirty-second.
        assert_eq!(f(16 << 30).target(), (16 << 30) - (512 << 20));
    }

    #[test]
    fn the_card_past_its_target_thins_far_bands_only_and_holds() {
        const OVER: Sample = Sample { refused: 0, pool_milli: 500, card_over: true, lower_after: LOWER_FRAMES };
        let mut p = Pressure::default();
        // Raised to the card's most and held there, however long.
        assert_eq!(run(&mut p, OVER, 100_000), (1..=CARD_OVER_MOST).collect::<Vec<_>>());
        // Refusals raise past it; the card past its target alone then
        // lowers back to its most, not below.
        let hot = Sample { refused: 5, pool_milli: 1000, card_over: true, lower_after: LOWER_FRAMES };
        assert_eq!(run(&mut p, hot, RAISE_FRAMES * 2), [3, 4]);
        let levels = run(&mut p, OVER, 1_000_000);
        assert_eq!(levels.last(), Some(&CARD_OVER_MOST));
        assert!(levels.iter().all(|&l| l >= CARD_OVER_MOST));
    }

    #[test]
    fn a_lowering_undone_soon_after_asks_for_a_longer_calm() {
        // (With either calm, 2026-12-22: the shorter one is damped as the long one is.)
        for lower in [LOWER_FRAMES, LOWER_FRAMES_SHORT] {
            let calm = Sample { lower_after: lower, ..CALM };
            let mut p = Pressure::default();
            run(&mut p, PRESSED, RAISE_FRAMES * 2);
            assert_eq!(p.level, 2);
            assert_eq!(run(&mut p, calm, lower), [1]);
            // Pressed again at once: a bounce.
            assert_eq!(run(&mut p, PRESSED, RAISE_FRAMES), [2]);
            assert_eq!(p.bounces, 1);
            assert!(run(&mut p, calm, lower * 2 - 1).is_empty());
            assert_eq!(run(&mut p, calm, 1), [1]);
            // Bounces are bounded.
            for _ in 0..10 {
                run(&mut p, PRESSED, RAISE_FRAMES);
                run(&mut p, calm, lower << MOST_BOUNCES);
            }
            assert!(p.bounces <= MOST_BOUNCES);
        }
    }

    // Upstream #3169's tests (release/v1.3.1 rc.4, taken 2026-12-10).
    #[test]
    fn copies_are_packed_only_on_an_amd_card_short_of_memory() {
        let gb = |n: u64| n << 30;
        // An 8 GB AMD card (a budget of about 6.5 to 7.4 GB): packed.
        assert!(packs_on(true, false, gb(6) + (512 << 20)));
        assert!(packs_on(true, false, gb(10) - 1));
        // A larger AMD card, and any other vendor's: as before.
        assert!(!packs_on(true, false, gb(10)));
        assert!(!packs_on(true, false, gb(15)));
        assert!(!packs_on(false, false, gb(6)));
        assert!(!packs_on(false, false, gb(23)));
    }

    #[test]
    fn copies_are_not_packed_by_default_under_wine() {
        let gb = |n: u64| n << 30;
        // The same 8 GB AMD card under vkd3d-proton: not measured there, so
        // as before.
        assert!(!packs_on(true, true, gb(6) + (512 << 20)));
        assert!(!packs_on(true, true, gb(10) - 1));
        assert!(!packs_on(false, true, gb(6)));
    }
}
