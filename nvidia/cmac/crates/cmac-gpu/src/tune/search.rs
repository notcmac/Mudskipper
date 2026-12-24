//! The rewrite search on the player's PC (the learning plan's §6c, the card half): for each
//! heavy program whose fixed menu (B1's knobs, C1, C2) has settled, chains of proven-exact
//! rewrite rules are tried as new sibling versions. Each chain goes through the same exactness
//! check (B3) and timing duel (B4) as every other variant. It invents combinations, never new
//! rules: the rules come from the translator (lane w6-rules, `cmac-shader`
//! `emit/new_work/rules/`) through the [`Rules`] trait.
//!
//! One round, per program ([`plan`]):
//! 1. start from the best chain so far (none: the base variant, the best B found);
//! 2. add each rule not yet in the chain, score each neighbour with the translator's cost
//!    estimate (offline, no card), keep those the estimate calls cheaper than the start;
//! 3. the [`PER_ROUND`] cheapest become sibling variants (`VariantId { spare: slot, ..base }`),
//!    made at the next preparation (B2), never mid-drive;
//! 4. B3 and B4 judge them; once all are settled ([`settle`]) a winner that beats the current
//!    best by [`GAIN_PERMILLE`] becomes the new start, else the search is done.
//!
//! The limits: [`PROGRAMS`] programs, [`PER_ROUND`] candidates a round, [`ROUNDS`] rounds,
//! [`LIFETIME`] sibling pipelines per program over its search's life.
//!
//! Saved in `tuning.bin` as rule ids ([`super::file::ChainRec`], [`super::file::SearchRec`]),
//! never code. Over a change ([`carry`]): a new rule set drops every chain (bans too); a new
//! driver, game build or translator drops the chains that are not banned and starts the
//! search again; a banned chain stays banned until the rule set changes.
//!
//! When: only in `1` and `session` (B6's quiet tuning and "Tune my PC"), with the tuning on and
//! not `CMAC_TUNE=nosearch` ([`may_search`]), and with a rule set registered ([`use_rules`]).
//! A winner is used in play only once a "Tune my PC" run confirmed it (Q4): that is B's
//! machinery on its variant record, unchanged.
//!
//! Black box: the run's line ([`RunCounts`], `crate::blackbox::tune::search_line`) and a
//! line for each ban (`search_ban`), and at the open a line when the carry changed the records
//! (`search_carried`); the suspect rules (in two or more banned chains) are in
//! both, for the `tuning_state` detector.
//!
//! Cache: NONE. Nothing here touches the translator or a key; the rule set's version goes into
//! the translator's key feed on the rules lane's side.

// Wired (2026-12-23, lane w6-search-wire): [`ShaderRules`] over cmac-shader's rules (registered
// by `tune::open` on an AMD card), `Run::candidates` ([`pending`], [`may_offer`]), the carry at
// `tune::open_in` ([`carry`]), the scheduler's `search_step` in `Run::tick` ([`settle`],
// [`next_round`], [`plan`]), B2's making (`siblings::make_one` with [`shader_chain`]) and the
// run's line at `tune::end_clean`.

use super::file::{CHAIN_BANNED, CHAIN_SETTLED, CHAIN_WON, ChainRec, SEARCH_DONE, SearchRec, Tuning};
use super::{Mode, Verdict, VariantId, carry::Carried};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};

/// Programs searched at most (per rule set, driver, game build and translator).
pub(crate) const PROGRAMS: usize = 24;
/// Candidates a round.
pub(crate) const PER_ROUND: usize = 3;
/// Rounds a program.
pub(crate) const ROUNDS: u8 = 4;
/// Sibling pipelines a program's search may ask for over its life.
pub(crate) const LIFETIME: u8 = 12;
/// A winner must be this much faster than the current best (‰ of its time).
pub(crate) const GAIN_PERMILLE: u64 = 30;
/// Rules in one chain at most (one a round).
pub(crate) const CHAIN_MAX: usize = ROUNDS as usize;

/// A rule's id: 1..=255, stable across releases (the rules lane's table); 0 is no rule.
pub(crate) type RuleId = u8;

/// Up to [`CHAIN_MAX`] rule ids applied in order, the first in the low byte; no id twice.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, PartialOrd, Ord)]
pub(crate) struct Chain(u32);

impl Chain {
    pub(crate) const EMPTY: Chain = Chain(0);

    pub(crate) const fn pack(self) -> u32 {
        self.0
    }

    /// A packed chain read back: `None` for a gap, a repeat or an id after a 0.
    pub(crate) fn unpack(v: u32) -> Option<Chain> {
        let ids = v.to_le_bytes();
        let n = ids.iter().position(|&b| b == 0).unwrap_or(CHAIN_MAX);
        if ids[n..].iter().any(|&b| b != 0) {
            return None;
        }
        let used = &ids[..n];
        if used.iter().enumerate().any(|(i, a)| used[i + 1..].contains(a)) {
            return None;
        }
        Some(Chain(v))
    }

    pub(crate) fn rules(self) -> impl Iterator<Item = RuleId> {
        self.0.to_le_bytes().into_iter().take_while(|&b| b != 0)
    }

    pub(crate) fn len(self) -> usize {
        self.rules().count()
    }

    pub(crate) fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub(crate) fn contains(self, id: RuleId) -> bool {
        id != 0 && self.rules().any(|r| r == id)
    }

    /// The chain with `id` added last; `None` when full, a repeat, or id 0.
    pub(crate) fn push(self, id: RuleId) -> Option<Chain> {
        let n = self.len();
        (id != 0 && n < CHAIN_MAX && !self.contains(id)).then(|| Chain(self.0 | u32::from(id) << (8 * n)))
    }

    /// `1.4.2` (rule ids in order), `-` when empty: the log and the black box.
    pub(crate) fn words(self) -> String {
        if self.is_empty() {
            return "-".to_owned();
        }
        self.rules().map(|r| r.to_string()).collect::<Vec<_>>().join(".")
    }
}

/// The translator's cost estimate of one version of a program (the rules lane's
/// `search_cost`): lower is cheaper.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Cost {
    pub instructions: u32,
    /// Live registers at the peak.
    pub registers: u32,
    /// Memory loads (buffer, texture and group memory).
    pub loads: u32,
}

impl Cost {
    /// The one number the search ranks by. A load is weighed as 4 instructions and a register
    /// as 2 (the starting weights; the rules lane may refine its estimate, not this rank).
    pub(crate) fn weight(&self) -> u64 {
        u64::from(self.instructions) + 2 * u64::from(self.registers) + 4 * u64::from(self.loads)
    }
}

/// The rule set, as the rules lane gives it to the search. Implemented once in `cmac-gpu` over
/// `cmac-shader`'s rules (it has the program's DXIL) and registered with [`use_rules`].
pub(crate) trait Rules: Send + Sync {
    /// The rule set's version: a new one drops every saved chain.
    fn version(&self) -> u32;
    /// The rules of this build, in a fixed order (ties in the ranking keep it).
    fn ids(&self) -> &[RuleId];
    /// The cost estimate of `program` translated as `base` with `chain` applied. `None`: the
    /// program cannot be translated with it here (not loaded, a rule refused); the chain is
    /// then not tried. A rule whose pattern is absent gives the start's cost (not cheaper, so
    /// not tried).
    fn cost(&self, program: u64, base: VariantId, chain: Chain) -> Option<Cost>;
    /// Whether [`Rules::cost`] has its answers for every chain of `chains` over `base` (a rule set
    /// whose estimates take time works them out off the caller's thread and says `false` until
    /// then; [`plan`] waits for it, or a missing estimate would end the search early).
    fn ready(&self, _program: u64, _base: VariantId, _chains: &[Chain]) -> bool {
        true
    }
}

static RULES: OnceLock<&'static dyn Rules> = OnceLock::new();

/// The rules lane's registration, once, before `tune::open` (the host device). Without it the
/// search does nothing.
pub(crate) fn use_rules(rules: &'static dyn Rules) {
    let _ = RULES.set(rules);
}

pub(crate) fn rules() -> Option<&'static dyn Rules> {
    RULES.get().copied()
}

/// Whether the search works in this run: the mode tunes, not `CMAC_TUNE=nosearch`, rules
/// registered.
pub(crate) fn may_search(mode: Mode, search_off: bool, has_rules: bool) -> bool {
    matches!(mode, Mode::Play | Mode::Session) && !search_off && has_rules
}

/// This run's: [`may_search`] with the switch and the registration.
pub(crate) fn on(mode: Mode) -> bool {
    may_search(mode, crate::new_work::tune_search_off(), rules().is_some())
}

/// The variant a chain record's sibling runs as.
pub(crate) const fn variant_of(c: &ChainRec) -> VariantId {
    VariantId { spare: c.slot, ..c.base }
}

/// For B2 and the translator: the chain to apply when making `variant` of `program`, `None`
/// for a variant that is not the search's (spare 0) or a banned or unknown chain.
pub(crate) fn chain_of(t: &Tuning, program: u64, variant: VariantId) -> Option<Chain> {
    if variant.spare == 0 {
        return None;
    }
    let base = VariantId { spare: 0, ..variant };
    t.chains
        .iter()
        .find(|c| c.program == program && c.slot == variant.spare && c.base == base && c.flags & CHAIN_BANNED == 0)
        .and_then(|c| Chain::unpack(c.chain))
}

/// For `Run::candidates`: whether a variant of the file may be offered to B2. The search's
/// (spare not 0) only while its chain is known and not banned (a new driver sends a banned
/// chain's verdict back to checking; its chain stays banned here).
pub(crate) fn may_offer(t: &Tuning, program: u64, variant: VariantId) -> bool {
    variant.spare == 0 || chain_of(t, program, variant).is_some()
}

/// For B2's preparation list (`Run::candidates`): the search's variants of `program` still to
/// judge, in slot order.
pub(crate) fn pending(t: &Tuning, program: u64) -> Vec<VariantId> {
    let mut out: Vec<&ChainRec> = t.chains.iter().filter(|c| c.program == program && c.flags & (CHAIN_BANNED | CHAIN_SETTLED) == 0).collect();
    out.sort_by_key(|c| c.slot);
    out.into_iter().map(variant_of).collect()
}

/// The best kept chain of `program` (the start of its next round, and what play uses once its
/// variant is adopted): its variant, `None` while the base is best.
pub(crate) fn best(t: &Tuning, program: u64) -> Option<VariantId> {
    let s = t.searches.iter().find(|s| s.program == program)?;
    (s.best != 0).then_some(VariantId { spare: s.best, ..s.base })
}

/// What one run of the search did, for the black-box line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RunCounts {
    /// Programs with a round planned or settled this run.
    pub programs: u32,
    /// Candidates planned (their siblings are made at the next preparation).
    pub planned: u32,
    /// Candidates made by B2 this run (`note_made`).
    pub made: u32,
    /// Candidates whose verdict came in (passed and lost, or won).
    pub checked: u32,
    pub won: u32,
    pub banned: u32,
    /// Searches finished this run.
    pub done: u32,
}

/// What [`plan`] did for one program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Planned {
    /// New candidates, to be made at the next preparation.
    Round(Vec<VariantId>),
    /// A round is still open (a candidate not judged yet).
    Waiting,
    /// The search is over for this program (now or before).
    Done,
    /// [`PROGRAMS`] programs are searched already.
    Full,
    /// The estimate could not score the start.
    NoCost,
}

/// One round for `program`, starting from `base` (B's best variant of it, `spare` 0) when its
/// search is new. Adds the chain and search records; `run` is this run's number.
pub(crate) fn plan(t: &mut Tuning, rules: &dyn Rules, program: u64, base: VariantId, run: u32, counts: &mut RunCounts) -> Planned {
    let version = rules.version();
    let i = match t.searches.iter().position(|s| s.program == program) {
        Some(i) => i,
        None if t.searches.len() >= PROGRAMS => return Planned::Full,
        None => {
            let base = VariantId { spare: 0, ..base };
            t.searches.push(SearchRec { program, rules_version: version, base, last_run: run, ..SearchRec::default() });
            t.searches.len() - 1
        }
    };
    let s = t.searches[i];
    if s.flags & SEARCH_DONE != 0 {
        return Planned::Done;
    }
    if t.chains.iter().any(|c| c.program == program && c.flags & (CHAIN_BANNED | CHAIN_SETTLED) == 0) {
        return Planned::Waiting;
    }
    if s.rounds >= ROUNDS || s.made >= LIFETIME {
        finish(t, i, counts);
        return Planned::Done;
    }
    let start = start_of(t, &s);
    let Some(start_cost) = rules.cost(program, s.base, start) else {
        return Planned::NoCost;
    };
    let start_w = start_cost.weight();
    let tried = |c: Chain| t.chains.iter().any(|r| r.program == program && r.chain == c.pack());
    // A rule in a banned chain on this program is not tried again on it in any order.
    let banned_rule = |id: RuleId| {
        t.chains.iter().any(|r| r.program == program && r.flags & CHAIN_BANNED != 0 && Chain::unpack(r.chain).is_some_and(|c| c.contains(id) && c.len() == 1))
    };
    let mut next: Vec<(u64, Chain)> = rules
        .ids()
        .iter()
        .filter_map(|&id| start.push(id))
        .filter(|&c| !tried(c) && !c.rules().last().is_some_and(banned_rule))
        .filter_map(|c| rules.cost(program, s.base, c).map(|k| (k.weight(), c)))
        .filter(|&(w, _)| w < start_w)
        .collect();
    // The cheapest first; a tie keeps the rule set's order (a stable sort).
    next.sort_by_key(|&(w, _)| w);
    let room = usize::from(LIFETIME - s.made).min(PER_ROUND);
    next.truncate(room);
    if next.is_empty() {
        finish(t, i, counts);
        return Planned::Done;
    }
    let mut used: Vec<u8> = t.chains.iter().filter(|c| c.program == program).map(|c| c.slot).collect();
    let mut out = Vec::with_capacity(next.len());
    let round = s.rounds + 1;
    for (w, c) in next {
        let Some(slot) = (1..=u8::MAX).find(|n| !used.contains(n)) else {
            break;
        };
        used.push(slot);
        let rec = ChainRec {
            program,
            slot,
            chain: c.pack(),
            rules_version: version,
            base: s.base,
            round,
            flags: 0,
            weight: u32::try_from(w).unwrap_or(u32::MAX),
            made_run: run,
        };
        out.push(variant_of(&rec));
        t.chains.push(rec);
    }
    if out.is_empty() {
        finish(t, i, counts);
        return Planned::Done;
    }
    let s = &mut t.searches[i];
    s.rounds = round;
    s.made = s.made.saturating_add(out.len() as u8);
    s.last_run = run;
    counts.planned += out.len() as u32;
    Planned::Round(out)
}

/// The chain a search's next round starts from: its best so far, else none (the base).
fn start_of(t: &Tuning, s: &SearchRec) -> Chain {
    if s.best == 0 {
        return Chain::EMPTY;
    }
    t.chains.iter().find(|c| c.program == s.program && c.slot == s.best).and_then(|c| Chain::unpack(c.chain)).unwrap_or(Chain::EMPTY)
}

/// What [`plan`] would ask [`Rules::cost`] for `program`'s next round (`base` as [`plan`]'s,
/// for a new search): the variant the chains go over, the start chain and its neighbours.
/// `None` when [`plan`] would not score anything: the search done, a round still open, or
/// [`PROGRAMS`] searched already. For [`Rules::ready`] before [`plan`].
pub(crate) fn next_round(t: &Tuning, rules: &dyn Rules, program: u64, base: VariantId) -> Option<(VariantId, Vec<Chain>)> {
    let (base, start) = match t.searches.iter().find(|s| s.program == program) {
        Some(s) if s.flags & SEARCH_DONE != 0 => return None,
        // (The limits: nothing to score, `plan` marks it done.)
        Some(s) if s.rounds >= ROUNDS || s.made >= LIFETIME => return Some((s.base, Vec::new())),
        Some(s) => (s.base, start_of(t, s)),
        None if t.searches.len() >= PROGRAMS => return None,
        None => (VariantId { spare: 0, ..base }, Chain::EMPTY),
    };
    if t.chains.iter().any(|c| c.program == program && c.flags & (CHAIN_BANNED | CHAIN_SETTLED) == 0) {
        return None;
    }
    let mut chains = vec![start];
    chains.extend(rules.ids().iter().filter_map(|&id| start.push(id)));
    Some((base, chains))
}

fn finish(t: &mut Tuning, i: usize, counts: &mut RunCounts) {
    if t.searches[i].flags & SEARCH_DONE == 0 {
        t.searches[i].flags |= SEARCH_DONE;
        counts.done += 1;
    }
}

/// What [`settle`] found for one program.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Settled {
    /// Chains banned now, with the verdict that banned them (for the black box's ban line).
    pub banned: Vec<(Chain, Verdict)>,
    /// The round closed with this winner (its slot), the new start.
    pub winner: Option<u8>,
    /// The round closed (all its candidates judged).
    pub closed: bool,
}

/// A variant's time against the original's in its duel (‰ of the original's), `None` when it
/// has no duel numbers.
fn ratio_permille(t: &Tuning, program: u64, variant: VariantId) -> Option<u64> {
    let v = t.variants.iter().find(|v| v.program == program && v.variant == variant && !v.dormant())?;
    (v.orig_ns > 0 && v.var_ns > 0).then(|| u64::from(v.var_ns) * 1000 / u64::from(v.orig_ns))
}

/// Reads the verdicts of `program`'s open chains from their variant records (B3/B4's), marks
/// them settled, won or banned, and when the round is closed picks its winner.
pub(crate) fn settle(t: &mut Tuning, program: u64, counts: &mut RunCounts) -> Settled {
    let mut out = Settled::default();
    let Some(si) = t.searches.iter().position(|s| s.program == program) else {
        return out;
    };
    let round = t.searches[si].rounds;
    for ci in 0..t.chains.len() {
        let c = t.chains[ci];
        if c.program != program || c.flags & (CHAIN_BANNED | CHAIN_SETTLED) != 0 {
            continue;
        }
        let state = t.variants.iter().find(|v| v.program == program && v.variant == variant_of(&c) && !v.dormant()).map(|v| v.state);
        let flags = match state {
            Some(bad @ (Verdict::BadDifferent | Verdict::BadCrashed | Verdict::BadRefused)) => {
                counts.banned += 1;
                if let Some(ch) = Chain::unpack(c.chain) {
                    out.banned.push((ch, bad));
                }
                CHAIN_BANNED | CHAIN_SETTLED
            }
            Some(Verdict::Won | Verdict::Adopted) => {
                counts.checked += 1;
                counts.won += 1;
                CHAIN_SETTLED | CHAIN_WON
            }
            Some(Verdict::Lost | Verdict::DroppedWholeFrame) => {
                counts.checked += 1;
                CHAIN_SETTLED
            }
            _ => 0,
        };
        t.chains[ci].flags |= flags;
    }
    let this_round = |c: &&ChainRec| c.program == program && c.round == round;
    if t.chains.iter().filter(this_round).any(|c| c.flags & CHAIN_SETTLED == 0) {
        return out;
    }
    out.closed = true;
    let s = t.searches[si];
    // The current best's time against the original: the best chain's, else the base's, else
    // the original's own (1000 ‰).
    let best_v = if s.best != 0 { VariantId { spare: s.best, ..s.base } } else { s.base };
    let best = if best_v == VariantId::ORIGINAL { Some(1000) } else { ratio_permille(t, program, best_v) }.unwrap_or(1000);
    let mut winner: Option<(u64, u8)> = None;
    for c in t.chains.iter().filter(this_round).filter(|c| c.flags & CHAIN_WON != 0) {
        let Some(r) = ratio_permille(t, program, variant_of(c)) else {
            continue;
        };
        // Beats the best by GAIN_PERMILLE: r <= best × (1 - 3 %).
        if r * 1000 <= best * (1000 - GAIN_PERMILLE) && winner.is_none_or(|(w, slot)| (r, c.slot) < (w, slot)) {
            winner = Some((r, c.slot));
        }
    }
    match winner {
        Some((_, slot)) => {
            t.searches[si].best = slot;
            out.winner = Some(slot);
            if s.rounds >= ROUNDS || s.made >= LIFETIME {
                finish(t, si, counts);
            }
        }
        None => finish(t, si, counts),
    }
    out
}

/// What [`carry`] did with the search's records.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SearchCarried {
    /// A new rule set: every chain and search dropped.
    pub new_rules: bool,
    pub chains_dropped: u32,
    pub banned_kept: u32,
    /// Searches started again (a driver, game or translator change).
    pub restarted: u32,
    /// The search's variant records left without their chain, dropped.
    pub variants_dropped: u32,
}

impl SearchCarried {
    /// Whether the carry changed the records (the file is written again and the black box told).
    /// `banned_kept` alone is not a change: banned chains stay banned across runs, so counting
    /// it would rewrite `tuning.bin` and log the carry at every open of a file with a ban.
    pub(crate) fn changed(&self) -> bool {
        self.new_rules || self.chains_dropped > 0 || self.restarted > 0 || self.variants_dropped > 0
    }
}

/// The search's rules over a change, after `carry::carry` (`c`) and with this build's rule set
/// version (`None`: no rule set registered, the records are kept as they are).
pub(crate) fn carry(t: &mut Tuning, c: &Carried, version: Option<u32>) -> SearchCarried {
    let mut out = SearchCarried::default();
    let Some(version) = version else {
        return out;
    };
    let before = t.chains.len();
    if t.chains.iter().any(|r| r.rules_version != version) || t.searches.iter().any(|s| s.rules_version != version) {
        out.new_rules = true;
    }
    // Another rule set: its chains mean other code, bans too.
    t.chains.retain(|r| r.rules_version == version);
    t.searches.retain(|s| s.rules_version == version);
    if c.new_driver || c.new_game || c.new_engine {
        t.chains.retain(|r| r.flags & CHAIN_BANNED != 0);
        out.restarted = t.searches.len() as u32;
        t.searches.clear();
    }
    out.chains_dropped = (before - t.chains.len()) as u32;
    out.banned_kept = t.chains.iter().filter(|r| r.flags & CHAIN_BANNED != 0).count() as u32;
    // A search variant whose chain is gone names a slot that may be reused: drop it.
    let n = t.variants.len();
    let chains = &t.chains;
    t.variants.retain(|v| {
        v.variant.spare == 0 || chains.iter().any(|r| r.program == v.program && r.slot == v.variant.spare && r.base == VariantId { spare: 0, ..v.variant })
    });
    out.variants_dropped = (n - t.variants.len()) as u32;
    out
}

/// Rules found in two or more banned chains: likely broken (a bug for us), for the black box.
pub(crate) fn suspect_rules(t: &Tuning) -> Vec<RuleId> {
    let mut seen: Vec<(RuleId, u32)> = Vec::new();
    for c in t.chains.iter().filter(|c| c.flags & CHAIN_BANNED != 0).filter_map(|c| Chain::unpack(c.chain)) {
        for r in c.rules() {
            match seen.iter_mut().find(|s| s.0 == r) {
                Some(s) => s.1 += 1,
                None => seen.push((r, 1)),
            }
        }
    }
    let mut out: Vec<RuleId> = seen.into_iter().filter(|s| s.1 >= 2).map(|s| s.0).collect();
    out.sort_unstable();
    out
}

/// B2 made a sibling: counted when it is the search's.
pub(crate) fn note_made(counts: &mut RunCounts, variant: VariantId) {
    if variant.spare != 0 {
        counts.made += 1;
    }
}

// ---- the rule set over the translator (cmac-shader's rewrite rules) ----

/// cmac-shader's rule ids, in its order ([`cmac_shader::emit::RewriteRule::ALL`]).
const SHADER_IDS: [RuleId; cmac_shader::emit::RewriteRule::ALL.len()] = {
    let mut out = [0; cmac_shader::emit::RewriteRule::ALL.len()];
    let mut i = 0;
    while i < out.len() {
        out[i] = cmac_shader::emit::RewriteRule::ALL[i].id();
        i += 1;
    }
    out
};

/// The rule set of this build: cmac-shader's rewrite rules (`emit/new_work/rules/`), its
/// version [`cmac_shader::emit::REWRITE_RULESET`], its estimate the translator's own score of
/// the finished module ([`cmac_shader::emit::rewrite_score`]; the weights are the rules lane's,
/// UNVERIFIED: only B4's duel decides). Registered by `tune::open` on an AMD card only: the
/// rules take effect on an AMD host only, so elsewhere the search has no rule set and is off.
///
/// The estimates take translations (one a chain, about a dozen a round): [`Rules::ready`] works
/// them out on a thread of their own, one program at a time, and keeps them for the run
/// ([`COSTS`]); the scheduler looks at the program again [`super::sched::SEARCH_AGAIN_S`] later.
pub(crate) struct ShaderRules;

pub(crate) static SHADER_RULES: ShaderRules = ShaderRules;

/// (program, base variant packed, chain packed).
type CostKey = (u64, u64, u32);

/// The run's estimates (`None`: not to be had, the chain is not tried).
static COSTS: Mutex<Option<HashMap<CostKey, Option<Cost>>>> = Mutex::new(None);
/// A thread is working estimates out.
static COSTING: AtomicBool = AtomicBool::new(false);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A search chain as the translator's (the same packing: rule ids from the low byte up).
/// `None` for the empty chain or ids this build's rule set does not have.
pub(crate) fn shader_chain(c: Chain) -> Option<cmac_shader::emit::RewriteChain> {
    cmac_shader::emit::RewriteChain::from_word(u64::from(c.pack())).ok().filter(|c| !c.is_empty())
}

/// The translator's score as the search's [`Cost`] (its weight is the score).
fn cost_of_score(score: u64) -> Cost {
    Cost { instructions: u32::try_from(score).unwrap_or(u32::MAX), registers: 0, loads: 0 }
}

impl Rules for ShaderRules {
    fn version(&self) -> u32 {
        u32::from(cmac_shader::emit::REWRITE_RULESET)
    }

    fn ids(&self) -> &[RuleId] {
        &SHADER_IDS
    }

    fn cost(&self, program: u64, base: VariantId, chain: Chain) -> Option<Cost> {
        lock(&COSTS).as_ref()?.get(&(program, base.pack(), chain.pack())).copied().flatten()
    }

    fn ready(&self, program: u64, base: VariantId, chains: &[Chain]) -> bool {
        let missing = {
            let g = lock(&COSTS);
            chains.iter().any(|c| !g.as_ref().is_some_and(|m| m.contains_key(&(program, base.pack(), c.pack()))))
        };
        if !missing {
            return true;
        }
        if COSTING.swap(true, Relaxed) {
            return false;
        }
        let chains = chains.to_vec();
        // The translator's stack (it recurses past the 2 MiB default on some programs: an
        // overflow ends the process), as the pipeline workers'.
        let mut builder = std::thread::Builder::new().name("cmac-tune-search".into());
        if let Some(stack) = crate::pipeline::worker_stack_size() {
            builder = builder.stack_size(stack);
        }
        let spawned = builder.spawn(move || {
            let since = std::time::Instant::now();
            // A translation that panics gives no estimate (the chains are then not tried) and
            // never leaves `COSTING` set, which would stop the search for the run.
            let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| estimate(program, base, &chains))).unwrap_or_else(|_| {
                crate::blackbox::tune::search_estimate_panicked(program);
                chains.iter().map(|&c| (c, None)).collect()
            });
            let scored = found.iter().filter(|e| e.1.is_some()).count();
            {
                let mut g = lock(&COSTS);
                let m = g.get_or_insert_with(HashMap::new);
                for (c, k) in found {
                    m.insert((program, base.pack(), c.pack()), k);
                }
            }
            COSTING.store(false, Relaxed);
            tracing::debug!(
                program = %format!("{program:016x}"),
                "rewrite search: {scored} of {} estimates in {} ms",
                chains.len(),
                since.elapsed().as_millis()
            );
        });
        if spawned.is_err() {
            COSTING.store(false, Relaxed);
        }
        false
    }
}

/// The estimates of `chains` over `base` of `program`: a chain's score after it; the empty
/// chain's is the module's before any rule (any neighbour's score before). All `None` without
/// the program's container or off an AMD host.
fn estimate(program: u64, base: VariantId, chains: &[Chain]) -> Vec<(Chain, Option<Cost>)> {
    let container = crate::pipeline::container_of(program);
    let knobs = cmac_shader::emit::AmdKnobs::from_word(base.knobs).ok();
    let mut before = None;
    let mut out: Vec<(Chain, Option<Cost>)> = chains
        .iter()
        .map(|&c| {
            let o = container
                .as_deref()
                .zip(shader_chain(c))
                .and_then(|(bytes, sc)| cmac_shader::emit::rewrite_score(bytes, knobs, sc));
            if let Some(o) = o {
                before.get_or_insert(o.score_before);
            }
            (c, o.map(|o| cost_of_score(o.score_after)))
        })
        .collect();
    for e in out.iter_mut().filter(|e| e.0.is_empty()) {
        e.1 = before.map(cost_of_score);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tune::file::{self, VariantRec};
    use std::collections::HashMap;

    /// A rule set by hand: each rule takes a fixed amount off the instructions, and pairs can be
    /// made cheaper or dearer.
    struct Fake {
        version: u32,
        ids: Vec<RuleId>,
        gain: HashMap<RuleId, u32>,
        no_cost: Vec<RuleId>,
    }

    impl Fake {
        fn new(gains: &[(RuleId, u32)]) -> Fake {
            Fake { version: 1, ids: gains.iter().map(|g| g.0).collect(), gain: gains.iter().copied().collect(), no_cost: Vec::new() }
        }
    }

    impl Rules for Fake {
        fn version(&self) -> u32 {
            self.version
        }
        fn ids(&self) -> &[RuleId] {
            &self.ids
        }
        fn cost(&self, _: u64, _: VariantId, chain: Chain) -> Option<Cost> {
            if chain.rules().any(|r| self.no_cost.contains(&r)) {
                return None;
            }
            let off: u32 = chain.rules().map(|r| self.gain.get(&r).copied().unwrap_or(0)).sum();
            Some(Cost { instructions: 1000 - off, registers: 40, loads: 20 })
        }
    }

    const P: u64 = 0xabc;

    fn base() -> VariantId {
        VariantId { knobs: 0x5, ..VariantId::default() }
    }

    /// Sets the variant record of `v` (made by B2) to `state`, with duel numbers.
    fn judge(t: &mut Tuning, v: VariantId, state: Verdict, var_ns: u32) {
        let i = match t.variants.iter().position(|r| r.program == P && r.variant == v) {
            Some(i) => i,
            None => {
                t.variants.push(VariantRec::new(P, v, [1; 16], [2; 16]));
                t.variants.len() - 1
            }
        };
        let r = &mut t.variants[i];
        r.state = state;
        r.orig_ns = 1000;
        r.var_ns = var_ns;
    }

    fn round(p: Planned) -> Vec<VariantId> {
        match p {
            Planned::Round(v) => v,
            other => panic!("not a round: {other:?}"),
        }
    }

    fn chains(t: &Tuning, vs: &[VariantId]) -> Vec<String> {
        vs.iter().map(|&v| chain_of(t, P, v).unwrap().words()).collect()
    }

    #[test]
    fn a_chain_packs_in_order_without_repeats() {
        let c = Chain::EMPTY.push(4).unwrap().push(1).unwrap().push(9).unwrap();
        assert_eq!(c.words(), "4.1.9");
        assert_eq!(c.len(), 3);
        assert!(c.push(4).is_none(), "no rule twice");
        assert!(c.push(0).is_none());
        let full = c.push(2).unwrap();
        assert!(full.push(3).is_none(), "four rules at most");
        assert_eq!(Chain::unpack(full.pack()), Some(full));
        assert_eq!(Chain::unpack(0x0001_0002), None, "a gap");
        assert_eq!(Chain::unpack(0x0101), None, "a repeat");
        assert_eq!(Chain::EMPTY.words(), "-");
        // Order is kept: 1 then 2 is another chain than 2 then 1.
        assert_ne!(Chain::EMPTY.push(1).unwrap().push(2), Chain::EMPTY.push(2).unwrap().push(1));
    }

    #[test]
    fn a_round_keeps_the_three_cheapest_that_beat_the_start() {
        // Rule 7 changes nothing (no pattern): not tried. Rule 8 cannot be scored: not tried.
        let mut f = Fake::new(&[(1, 10), (2, 50), (3, 30), (4, 40), (7, 0), (8, 90)]);
        f.no_cost = vec![8];
        let mut t = Tuning::default();
        let mut n = RunCounts::default();
        let vs = round(plan(&mut t, &f, P, base(), 3, &mut n));
        assert_eq!(chains(&t, &vs), ["2", "4", "3"]);
        assert!(vs.iter().all(|v| v.knobs == base().knobs && v.spare != 0), "over the base's knobs");
        assert_eq!(vs.iter().map(|v| v.spare).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(pending(&t, P), vs);
        assert_eq!(n.planned, 3);
        let s = t.searches[0];
        assert_eq!((s.rounds, s.made, s.best), (1, 3, 0));
        // The round is open: nothing more until its verdicts are in.
        assert_eq!(plan(&mut t, &f, P, base(), 3, &mut n), Planned::Waiting);
        // Ties keep the rule set's order.
        let mut t = Tuning::default();
        let vs = round(plan(&mut t, &Fake::new(&[(5, 20), (6, 20), (9, 20), (2, 20)]), P, base(), 1, &mut n));
        assert_eq!(chains(&t, &vs), ["5", "6", "9"]);
    }

    #[test]
    fn a_winner_by_three_percent_starts_the_next_round_and_a_small_one_ends_it() {
        let f = Fake::new(&[(1, 10), (2, 50), (3, 30)]);
        let mut t = Tuning::default();
        let mut n = RunCounts::default();
        let vs = round(plan(&mut t, &f, P, base(), 1, &mut n));
        // The base's own duel: 900 ‰ of the original.
        judge(&mut t, base(), Verdict::Adopted, 900);
        judge(&mut t, vs[0], Verdict::Won, 850); // rule 2: 850 <= 900 × 0.97 = 873
        judge(&mut t, vs[1], Verdict::Lost, 990);
        // One still open: the round stays open.
        let s = settle(&mut t, P, &mut n);
        assert!(!s.closed && s.winner.is_none());
        judge(&mut t, vs[2], Verdict::Won, 860);
        let s = settle(&mut t, P, &mut n);
        assert!(s.closed);
        assert_eq!(s.winner, Some(vs[0].spare), "the fastest winner");
        assert_eq!(best(&t, P), Some(vs[0]));
        assert_eq!((n.checked, n.won), (3, 2));
        // Round 2 starts from chain 2.
        let vs2 = round(plan(&mut t, &f, P, base(), 2, &mut n));
        assert_eq!(chains(&t, &vs2), ["2.3", "2.1"]);
        assert_eq!(t.searches[0].rounds, 2);
        // Both win, but neither by 3 % over 850 (limit 824): the search is done.
        judge(&mut t, vs2[0], Verdict::Won, 830);
        judge(&mut t, vs2[1], Verdict::Won, 840);
        let s = settle(&mut t, P, &mut n);
        assert!(s.closed && s.winner.is_none());
        assert_eq!(best(&t, P), Some(vs[0]), "the best stays");
        assert_eq!(plan(&mut t, &f, P, base(), 3, &mut n), Planned::Done);
        assert_eq!(n.done, 1);
    }

    #[test]
    fn the_limits_hold_rounds_lifetime_and_programs() {
        // Plenty of rules, each a winner by far: the rounds stop at four.
        let f = Fake::new(&[(1, 10), (2, 20), (3, 30), (4, 40), (5, 50), (6, 60)]);
        let mut t = Tuning::default();
        let mut n = RunCounts::default();
        let mut ratio = 1000;
        let mut rounds = 0;
        while let Planned::Round(vs) = plan(&mut t, &f, P, VariantId::ORIGINAL, rounds, &mut n) {
            rounds += 1;
            assert!(vs.len() <= PER_ROUND);
            ratio = ratio * 9 / 10;
            judge(&mut t, vs[0], Verdict::Won, ratio);
            for &v in &vs[1..] {
                judge(&mut t, v, Verdict::Lost, 1000);
            }
            settle(&mut t, P, &mut n);
        }
        assert_eq!(rounds, u32::from(ROUNDS));
        let s = t.searches[0];
        assert_eq!(s.rounds, ROUNDS);
        assert!(s.made <= LIFETIME && s.flags & SEARCH_DONE != 0);
        assert_eq!(t.chains.len(), usize::from(s.made));
        assert!(t.chains.iter().all(|c| Chain::unpack(c.chain).is_some_and(|c| c.len() <= CHAIN_MAX)));
        // The lifetime: a program that already asked for 11 gets one more, then none.
        let mut t = Tuning::default();
        t.searches.push(SearchRec { program: P, rules_version: 1, made: LIFETIME - 1, ..SearchRec::default() });
        assert_eq!(round(plan(&mut t, &f, P, VariantId::ORIGINAL, 1, &mut n)).len(), 1);
        judge(&mut t, VariantId { spare: 1, ..VariantId::ORIGINAL }, Verdict::Won, 500);
        settle(&mut t, P, &mut n);
        assert_eq!(plan(&mut t, &f, P, VariantId::ORIGINAL, 2, &mut n), Planned::Done);
        // Programs: the 25th is refused, those already in go on.
        let mut t = Tuning::default();
        for p in 0..PROGRAMS as u64 {
            assert!(matches!(plan(&mut t, &f, p, VariantId::ORIGINAL, 1, &mut n), Planned::Round(_)));
        }
        assert_eq!(plan(&mut t, &f, 999, VariantId::ORIGINAL, 1, &mut n), Planned::Full);
        assert_eq!(plan(&mut t, &f, 0, VariantId::ORIGINAL, 1, &mut n), Planned::Waiting);
    }

    #[test]
    fn a_banned_chain_is_never_tried_again() {
        let f = Fake::new(&[(1, 10), (2, 50), (3, 30), (4, 5)]);
        let mut t = Tuning::default();
        let mut n = RunCounts::default();
        let vs = round(plan(&mut t, &f, P, VariantId::ORIGINAL, 1, &mut n));
        assert_eq!(chains(&t, &vs), ["2", "3", "1"]);
        judge(&mut t, vs[0], Verdict::BadDifferent, 0);
        judge(&mut t, vs[1], Verdict::Won, 800);
        judge(&mut t, vs[2], Verdict::BadCrashed, 0);
        let s = settle(&mut t, P, &mut n);
        assert_eq!(s.banned.iter().map(|(c, _)| c.words()).collect::<Vec<_>>(), ["2", "1"]);
        assert_eq!(n.banned, 2);
        assert_eq!(chain_of(&t, P, vs[0]), None, "a banned chain is never made");
        assert!(!pending(&t, P).contains(&vs[0]));
        assert!(!may_offer(&t, P, vs[0]) && may_offer(&t, P, vs[1]) && may_offer(&t, P, VariantId::ORIGINAL));
        // Round 2 from chain 3: rules 2 and 1 alone were banned on this program, so only 4.
        let vs2 = round(plan(&mut t, &f, P, VariantId::ORIGINAL, 2, &mut n));
        assert_eq!(chains(&t, &vs2), ["3.4"]);
        assert!(t.chains.iter().all(|c| c.slot != 0));
        assert_eq!(suspect_rules(&t), Vec::<RuleId>::new());
        let mut t2 = t.clone();
        t2.chains.push(ChainRec { program: 2, slot: 1, chain: 0x0102, rules_version: 1, flags: CHAIN_BANNED, ..ChainRec::default() });
        assert_eq!(suspect_rules(&t2), [1, 2]);
    }

    /// The search's chains reach the translator as the same rules in the same order: every id of
    /// this build's rule set is a valid search id, and a full chain packs to the translator's word.
    #[test]
    fn a_search_chain_is_the_translators_chain() {
        assert!(SHADER_IDS.iter().all(|&id| id != 0), "0 is no rule");
        assert!(SHADER_IDS.iter().enumerate().all(|(i, a)| !SHADER_IDS[i + 1..].contains(a)));
        for &id in &SHADER_IDS {
            let c = Chain::EMPTY.push(id).unwrap();
            let sc = shader_chain(c).unwrap();
            assert_eq!(sc.rules().map(|r| r.id()).collect::<Vec<_>>(), [id]);
        }
        let mut c = Chain::EMPTY;
        for &id in SHADER_IDS.iter().rev().take(CHAIN_MAX) {
            c = c.push(id).unwrap();
        }
        let sc = shader_chain(c).unwrap();
        assert_eq!(sc.word(), u64::from(c.pack()));
        assert_eq!(sc.rules().map(|r| r.id()).collect::<Vec<_>>(), c.rules().collect::<Vec<_>>());
        assert_eq!(shader_chain(Chain::EMPTY), None, "the empty chain is the base, not a candidate");
        assert_eq!(shader_chain(Chain::unpack(0xff).unwrap()), None, "an id this build does not have");
    }

    #[test]
    fn chains_carry_over_changes_by_the_table() {
        let f = Fake::new(&[(1, 10), (2, 50), (3, 30)]);
        let mut t = Tuning::default();
        let mut n = RunCounts::default();
        let vs = round(plan(&mut t, &f, P, base(), 1, &mut n));
        judge(&mut t, vs[0], Verdict::Won, 800);
        judge(&mut t, vs[1], Verdict::BadDifferent, 0);
        judge(&mut t, vs[2], Verdict::Lost, 990);
        settle(&mut t, P, &mut n);
        let saved = t.clone();
        // Nothing changed: all kept, and the saved chain is replayed the same.
        let c = carry(&mut t, &Carried::default(), Some(1));
        assert_eq!(c, SearchCarried { banned_kept: 1, ..SearchCarried::default() });
        assert!(!c.changed(), "a ban kept is no change: no rewrite, no carry line at every open");
        assert_eq!(t, saved);
        assert_eq!(chain_of(&t, P, vs[0]).unwrap().words(), "2");
        // Round trip through the file: the same chains, the same replay.
        let back = file::decode(&file::encode(&t)).unwrap().tuning;
        assert_eq!((back.chains.clone(), back.searches.clone()), (t.chains.clone(), t.searches.clone()));
        assert_eq!(chain_of(&back, P, vs[0]), chain_of(&t, P, vs[0]));
        // No rule set registered: kept as they are.
        let mut u = saved.clone();
        assert_eq!(carry(&mut u, &Carried { new_driver: true, ..Carried::default() }, None), SearchCarried::default());
        assert_eq!(u, saved);
        // A new driver (a game build, a translator alike): searched again, the ban stays.
        for change in [Carried { new_driver: true, ..Carried::default() }, Carried { new_game: true, ..Carried::default() }, Carried { new_engine: true, ..Carried::default() }] {
            let mut u = saved.clone();
            let c = carry(&mut u, &change, Some(1));
            assert!(!c.new_rules);
            assert_eq!((c.chains_dropped, c.banned_kept, c.restarted, c.variants_dropped), (2, 1, 1, 2));
            assert!(c.changed());
            assert!(u.searches.is_empty());
            assert_eq!(u.chains.len(), 1);
            assert_eq!(chain_of(&u, P, vs[0]), None, "the winner is searched again");
            assert!(u.variants.iter().any(|v| v.variant == vs[1]), "the banned chain's proof stays");
            // The search starts over, and the banned chain is not tried again.
            let again = round(plan(&mut u, &f, P, base(), 9, &mut n));
            assert_eq!(chains(&u, &again), ["2", "1"], "chain 3 stays banned");
            assert!(!again.contains(&vs[1]) && again.iter().all(|v| v.spare != vs[1].spare));
        }
        // A new rule set: everything goes, bans too.
        let mut u = saved.clone();
        let c = carry(&mut u, &Carried::default(), Some(2));
        assert!(c.new_rules);
        assert_eq!((c.chains_dropped, c.banned_kept, c.variants_dropped), (3, 0, 3));
        assert!(c.changed());
        assert!(u.chains.is_empty() && u.searches.is_empty());
        assert!(u.variants.iter().all(|v| v.variant.spare == 0));
    }

    #[test]
    fn the_search_runs_only_when_tuning_and_not_switched_off() {
        assert!(may_search(Mode::Play, false, true));
        assert!(may_search(Mode::Session, false, true));
        assert!(!may_search(Mode::Saved, false, true));
        assert!(!may_search(Mode::Off, false, true));
        assert!(!may_search(Mode::Play, true, true), "CMAC_TUNE=nosearch");
        assert!(!may_search(Mode::Session, false, false), "no rule set");
        let mut n = RunCounts::default();
        note_made(&mut n, VariantId { spare: 2, ..VariantId::default() });
        note_made(&mut n, VariantId { knobs: 3, ..VariantId::default() });
        assert_eq!(n.made, 1);
    }
}
