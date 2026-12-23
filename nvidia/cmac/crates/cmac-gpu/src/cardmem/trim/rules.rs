//! The rules of [`super`]: how pressed the card is, how much a pass lets go,
//! which idle objects first, and when to hold back because what was let go is
//! asked for again.
//!
//! From LARP More Better v0.8.1 (commit 82a3657, GPL-3.0-or-later),
//! `crates/larp-gpu/src/cardmem/trim/rules.rs`, which has them from Kelvaroq's
//! `card_budget/trim/rules.rs` (GPL-3.0-or-later). Ours beside it
//! (2026-12-22): the line under which a card with room is left alone
//! ([`Load::has_room`]), and the kept mip textures offered over the budget
//! only ([`Rule`]).

/// What `CMAC_VRAM_TRIM` asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rule {
    /// `0`: no trimmer.
    Off,
    /// Unset, `1` or `auto`: the source's steps on a budget under
    /// [`ROOMY`]; from there on only once the use has come within the reserve
    /// of the target. The kept mip textures are let go here over the budget
    /// only: before that they follow `crate::mips`' own rule.
    ByCard,
    /// `lmb`: the source's steps on every card, for everything.
    Everywhere,
}

/// The budget from which a card is left alone until it nears its target
/// ([`Load::has_room`]).
pub(crate) const ROOMY: u64 = 12 << 30;

/// How much of the budget is in use, in five steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub(crate) enum Tier {
    /// Under 70%: nothing is let go.
    Calm = 0,
    /// From 70%: what nothing used for 60 s.
    Steady,
    /// From 80%: for 20 s.
    Warm,
    /// From 88%: for 5 s.
    Critical,
    /// From 100%, until the use is at the target again: for 2 s.
    Over,
}

impl Tier {
    pub(crate) const ALL: [Tier; 5] = [Tier::Calm, Tier::Steady, Tier::Warm, Tier::Critical, Tier::Over];

    pub(crate) fn of(level: u8) -> Tier {
        Tier::ALL[usize::from(level).min(Tier::ALL.len() - 1)]
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Tier::Calm => "calm",
            Tier::Steady => "steady",
            Tier::Warm => "warm",
            Tier::Critical => "critical",
            Tier::Over => "over the budget",
        }
    }

    /// The use the step begins at, in hundredths of the budget.
    pub(crate) const fn entry(self) -> u64 {
        match self {
            Tier::Calm => 0,
            Tier::Steady => 70,
            Tier::Warm => 80,
            Tier::Critical => 88,
            Tier::Over => 100,
        }
    }

    /// How old, how much and how often ([`Pass`]).
    pub(crate) const fn pass(self) -> Pass {
        const MB: u64 = 1 << 20;
        match self {
            Tier::Calm => Pass { idle_ms: 300_000, idle_frames: 9_000, most: 4, most_bytes: 64 * MB, every: 4 },
            Tier::Steady => Pass { idle_ms: 60_000, idle_frames: 1_800, most: 8, most_bytes: 64 * MB, every: 4 },
            Tier::Warm => Pass { idle_ms: 20_000, idle_frames: 600, most: 16, most_bytes: 128 * MB, every: 2 },
            Tier::Critical => Pass { idle_ms: 5_000, idle_frames: 150, most: 32, most_bytes: 256 * MB, every: 1 },
            Tier::Over => Pass { idle_ms: 2_000, idle_frames: 60, most: 64, most_bytes: 512 * MB, every: 1 },
        }
    }
}

/// A step is left downwards this many hundredths under its entry, so that a
/// use that moves around the edge does not step up and down.
pub(crate) const GAP: u64 = 4;

/// The trimmer looks this often.
pub(crate) const TICK_MS: u64 = 250;

/// One pass of a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pass {
    /// Nothing used it for this long, and for this many frames.
    pub(crate) idle_ms: u64,
    pub(crate) idle_frames: u64,
    /// The most objects and bytes a pass lets go.
    pub(crate) most: usize,
    pub(crate) most_bytes: u64,
    /// Every so many looks ([`TICK_MS`]).
    pub(crate) every: u32,
}

/// The card's memory as the trimmer goes by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Load {
    pub(crate) used: u64,
    pub(crate) budget: u64,
}

impl Load {
    /// The use in hundredths of the budget.
    pub(crate) fn used_pct(&self) -> u64 {
        if self.budget == 0 {
            return 0;
        }
        (u128::from(self.used).saturating_mul(100) / u128::from(self.budget)) as u64
    }

    /// The layer's target (`cardmem::Figures::base_target`).
    pub(crate) fn target(&self) -> u64 {
        super::super::target_for(self.budget, 0)
    }

    /// How far the use is past the line a roomy card is held to: the target
    /// less the reserve (the free space `crate::mips` keeps too).
    fn past_line(&self) -> u64 {
        let reserve = super::super::Figures { budget: self.budget, system: self.budget, used: self.used }.reserve();
        self.used.saturating_add(reserve).saturating_sub(self.target())
    }

    /// A budget of [`ROOMY`] or more with the use under its line: with
    /// [`Rule::ByCard`] nothing is looked for and nothing let go.
    pub(crate) fn has_room(&self) -> bool {
        self.budget >= ROOMY && self.past_line() == 0
    }
}

fn hundredths(budget: u64, pct: u64) -> u64 {
    (u128::from(budget).saturating_mul(u128::from(pct)) / 100) as u64
}

/// The step for `load`, after step `was`.
pub(crate) fn tier(rule: Rule, load: &Load, was: Tier) -> Tier {
    if load.budget == 0 || rule == Rule::Off || (rule == Rule::ByCard && load.has_room()) {
        return Tier::Calm;
    }
    if load.used >= load.budget || (was == Tier::Over && load.used > load.target()) {
        return Tier::Over;
    }
    let pct = load.used_pct();
    let reached =
        [Tier::Critical, Tier::Warm, Tier::Steady].into_iter().find(|t| pct >= t.entry()).unwrap_or(Tier::Calm);
    let held = was.min(Tier::Critical);
    if reached < held && pct.saturating_add(GAP) >= held.entry() { held } else { reached }
}

/// The bytes a pass at `tier` lets go at most; 0: nothing is looked for. On a
/// roomy card with [`Rule::ByCard`] no more than brings it back under its
/// line.
pub(crate) fn goal(rule: Rule, load: &Load, tier: Tier) -> u64 {
    if load.budget == 0 || rule == Rule::Off || (rule == Rule::ByCard && load.has_room()) {
        return 0;
    }
    let line = |pct: u64| load.used.saturating_sub(hundredths(load.budget, pct));
    let target = load.target();
    let goal = match tier {
        Tier::Calm => load.used.saturating_sub(target),
        Tier::Steady | Tier::Warm | Tier::Critical => line(tier.entry().saturating_sub(GAP)),
        Tier::Over => load.used.saturating_sub(target).max(line(Tier::Critical.entry().saturating_sub(GAP))),
    };
    if rule == Rule::ByCard && load.budget >= ROOMY { goal.min(load.past_line()) } else { goal }
}

/// What the trimmer lets go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(crate) enum Kind {
    /// The card's copy of a title buffer (`crate::shadow`, `shadow/trim.rs`).
    Buffer = 0,
    /// A kept mip texture (`crate::mips`, `mips/trimmed.rs`).
    Mips = 1,
}

pub(crate) const KINDS: usize = 2;

impl Kind {
    pub(crate) const ALL: [Kind; KINDS] = [Kind::Buffer, Kind::Mips];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Kind::Buffer => "buffer copies",
            Kind::Mips => "kept mip textures",
        }
    }
}

/// An idle object, offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub(crate) kind: Kind,
    /// What its table finds it by.
    pub(crate) key: [u64; 2],
    /// Its last use (`crate::host::moment`): one used since is not let go.
    pub(crate) used: u64,
    pub(crate) bytes: u64,
    /// Something beside its table still holds it or names it.
    pub(crate) held: bool,
    /// It was let go before and made again.
    pub(crate) back: bool,
}

/// How much longer one that came back stays.
pub(crate) const PROTECT_MS: u64 = 60_000;
pub(crate) const PROTECT_FRAMES: u64 = 1_800;
/// The same over the budget.
pub(crate) const OVER_PROTECT_MS: u64 = 15_000;
pub(crate) const OVER_PROTECT_FRAMES: u64 = 450;

/// A kept mip texture stays at least this long; and over the budget.
pub(crate) const KEPT_FLOOR_MS: u64 = 10_000;
pub(crate) const OVER_KEPT_FLOOR_MS: u64 = 5_000;

/// Whether `used` is at least `ms` milliseconds and `frames` frames before
/// `now` (both `crate::host::moment`s).
pub(crate) fn idle(now: u64, used: u64, ms: u64, frames: u64) -> bool {
    let tenths = (now & 0xffff_ffff).saturating_sub(used & 0xffff_ffff);
    (now >> 32).saturating_sub(used >> 32) >= frames && tenths.saturating_mul(100) >= ms
}

/// Of the offered, those to let go: held by nothing, idle long enough, the
/// longest idle first (of the same age the largest), until `goal` or the
/// pass's most is reached.
pub(crate) fn choose(rule: Rule, offered: &[Candidate], now: u64, tier: Tier, stretch: u64, goal: u64) -> Vec<Candidate> {
    if goal == 0 {
        return Vec::new();
    }
    let pass = tier.pass();
    let over = tier == Tier::Over;
    let stretch = stretch.clamp(1, STRETCH_MOST);
    let (ms, frames) = (pass.idle_ms.saturating_mul(stretch), pass.idle_frames.saturating_mul(stretch));
    let (protect_ms, protect_frames) =
        if over { (OVER_PROTECT_MS, OVER_PROTECT_FRAMES) } else { (PROTECT_MS, PROTECT_FRAMES) };
    let kept_floor_ms = if over { OVER_KEPT_FLOOR_MS } else { KEPT_FLOOR_MS };
    let mut eligible: Vec<Candidate> = offered
        .iter()
        .copied()
        .filter(|c| {
            !c.held
                && idle(now, c.used, ms, frames)
                && (!c.back || idle(now, c.used, protect_ms, protect_frames))
                && (c.kind != Kind::Mips || ((over || rule == Rule::Everywhere) && idle(now, c.used, kept_floor_ms, 0)))
        })
        .collect();
    eligible.sort_by(|a, b| a.used.cmp(&b.used).then(b.bytes.cmp(&a.bytes)));
    let (mut chosen, mut bytes) = (Vec::new(), 0u64);
    for c in eligible {
        if bytes >= goal || bytes >= pass.most_bytes || chosen.len() >= pass.most {
            break;
        }
        bytes = bytes.saturating_add(c.bytes);
        chosen.push(c);
    }
    chosen
}

/// The most the ages are stretched ([`stretch`]).
pub(crate) const STRETCH_MOST: u64 = 4;
/// Made again within this long of its let-go: "soon".
pub(crate) const SOON_MS: u64 = 30_000;
/// The seconds over which let-goes and returns are weighed.
pub(crate) const WINDOW_S: usize = 10;
/// Seconds with no early return before the ages come down again.
pub(crate) const EASE_S: u64 = 30;

/// How much longer an object must have been idle: doubled while a quarter or
/// more of what was let go comes back soon, halved after a quiet time. With
/// whether it was halved.
pub(crate) fn stretch(was: u64, let_go: u64, back: u64, quiet_s: u64) -> (u64, bool) {
    let was = was.clamp(1, STRETCH_MOST);
    if back >= 4 && back.saturating_mul(4) >= let_go {
        ((was * 2).min(STRETCH_MOST), false)
    } else if quiet_s >= EASE_S && was > 1 {
        ((was / 2).max(1), true)
    } else {
        (was, false)
    }
}
