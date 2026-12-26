// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
//! The rewrite rules of the search on players' PCs (the learning plan's §6c, under `CMAC_TUNE`'s
//! part; 2026-12-23).
//!
//! A rule is a small pass over a finished module ([`Module`]) that gives the same bits for every
//! input by construction: integer and select identities, never a float operation reordered,
//! merged, split or changed in precision. A [`Chain`] of rules (at most [`Chain::MAX`], in
//! order) is applied to one program's module after the clean-up (`Module::optimise`), only
//! inside a rewrite scope ([`with_chain`]) bound to that program's hash, with the tuning's part
//! on, on an AMD host. Everywhere else nothing here runs, so every stock key, on every maker,
//! is the one it was.
//!
//! The rules (ids are kept for good: a chain is saved as its ids, `tuning.bin`):
//!
//! | Id | Rule | What | Exact because |
//! |---|---|---|---|
//! | 1 | `shift-pair` | `(x << a) << b` as `x << (a+b)`, the same for `>>`; `>>s` saturates at `w-1` | two in-range shifts are one |
//! | 2 | `shift-mask` | `(x << k) >> k` as `x & (~0 >> k)`, `(x >> k) << k` as `x & (~0 << k)` | the bits shifted out are the mask's zeros |
//! | 3 | `mask-merge` | `(x & a) & b` as `x & (a & b)`, the same for `|` and `^` | associativity of bit operations |
//! | 4 | `mask-elide` | `y & m` as `y` where every bit `y` can have is in `m` | `known_u32_max` is a sound bound |
//! | 5 | `add-chain` | `(x ± a) ± b` as `x + (±a ± b)` | integer sums wrap alike (no `nsw`/`nuw` here) |
//! | 6 | `mul-chain` | `(x * a) * b`, `(x << a) * b`, `(x * a) << b` as one product | products wrap alike |
//! | 7 | `cmp-offset` | `x + a == b` as `x == b - a` (and `!=`, `-`, `^`) | adding a constant is one-to-one |
//! | 8 | `addr-wrap-as-umin` | `UMin(select(off+s <u s, off, off+s), C)` as `UMin(UMin(off, C) + s, C)` | proven where `max C + max s <= 2^32 - 1` |
//! | 9 | `lds-index-split` | `(a + c) >> s` as `(a >> s) + (c >> s)` (`x + (c >> s)` for `a = x << s`) | `c`'s low `s` bits are zero and `a + c` cannot wrap (a counted loop's counter bounded too) |
//! | 10 | `sel-same-cond` | `select(c, select(c, a, b), d)` as `select(c, a, d)` and its mirror | the inner select sees the outer's condition |
//! | 11 | `sel-trees` | the clean-up's `SELECTS` tree join (`simplify_select_trees`) | that pass's own argument and tests |
//! | 12 | `flatten-arms` | the clean-up's `DIAMONDS` (`fold_simple_diamonds`) | that pass's own argument; AMD compile risk: guarded compile (B2) |
//!
//! Not in this first set (options list "Wave 6"): `outputs-keep-reads`, `loop-limit-elide`,
//! `speculate-guarded-loads`, `norm-decode-trim`, `addr-short-one-dword`, `addr-cbuf-row`,
//! `page-split-elide` and `int-carry-pair-i64` rest on facts of the lowering (`lower.rs`) or of
//! memory, faults or float rounding that a pass over the finished module cannot prove by
//! construction; `lds-index-split` is here without its `inbounds`/`nuw` flags sub-mode.
//!
//! The rule set is versioned ([`RULESET`]); the version, the chain word and this part's code
//! ([`crate::new_work_code`] of [`crate::NewWorkPart::Tune`]) go into the program's own rules
//! digest only ([`feed`]), so a chain on program X cannot move program Y's key.
//!
//! Hooks (in since the merge, 2026-12-23; where one does not run, [`translate_amd_rewritten`]
//! refuses with [`Refusal::NotHooked`]: the module's runs only where the module passes do):
//! - `emit/shader.rs`, `Shader::finish`: [`run_scoped`] right after `self.m.optimise(passes)`,
//!   before `self.m.usage()`, in a sibling region with a `new-work-begin tune` region;
//! - `emit/by_hash.rs`, `rules_for`: `any |= rules::feed(h, &mut f);` beside `tune::feed`, in
//!   the same tune region.
//!
//! Black box: each rewritten translation asked for is counted ([`counts`]) and told to the
//! host's note ([`set_note`], [`RewriteNote`]): the rule-chain id for event 860's tuning word,
//! the sites per rule and the cost before and after ([`search_cost`]).
//!
//! Switch: none of its own. It is part of `CMAC_TUNE`; `CMAC_TUNE=nosearch` (the search lane's,
//! `cmac-gpu`) turns the search off. That word is removed two releases after the search is on by
//! default with no `BAD` report (plan §6c).

use super::super::{Inst, Module, Op, Term, Ty, TypeDef, V, for_each_operand};
use super::{mask, signed};
use crate::emit::{HostShader, ShaderError, by_hash};
use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

mod addr;
mod int;
pub mod lab;
#[path = "../search_cost.rs"]
pub mod search_cost;
mod sel;

/// The rule set's version: it goes into every rewritten program's key, and a saved chain of
/// another version is dropped and searched again (plan §6c, step 7). 2 since 2026-12-25 (the cut
/// plan's PO-K7): `lds-index-split` bounds a counted loop's counter and takes `x << s` as its base.
pub const RULESET: u8 = 2;

/// The tag of [`feed`]'s part of a program's rules digest ("REWRIT" 1).
const REWRITE_TAG: u64 = 0x5245_5752_4954_0001;

/// One rewrite rule. Its number ([`Rule::id`]) is kept for good.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Rule {
    ShiftPair = 1,
    ShiftMask = 2,
    MaskMerge = 3,
    MaskElide = 4,
    AddChain = 5,
    MulChain = 6,
    CmpOffset = 7,
    AddrWrapAsUmin = 8,
    LdsIndexSplit = 9,
    SelSameCond = 10,
    SelTrees = 11,
    FlattenArms = 12,
}

impl Rule {
    pub const ALL: [Rule; 12] = [
        Rule::ShiftPair,
        Rule::ShiftMask,
        Rule::MaskMerge,
        Rule::MaskElide,
        Rule::AddChain,
        Rule::MulChain,
        Rule::CmpOffset,
        Rule::AddrWrapAsUmin,
        Rule::LdsIndexSplit,
        Rule::SelSameCond,
        Rule::SelTrees,
        Rule::FlattenArms,
    ];

    pub const fn id(self) -> u8 {
        self as u8
    }

    pub fn from_id(id: u8) -> Option<Rule> {
        Rule::ALL.into_iter().find(|r| r.id() == id)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Rule::ShiftPair => "shift-pair",
            Rule::ShiftMask => "shift-mask",
            Rule::MaskMerge => "mask-merge",
            Rule::MaskElide => "mask-elide",
            Rule::AddChain => "add-chain",
            Rule::MulChain => "mul-chain",
            Rule::CmpOffset => "cmp-offset",
            Rule::AddrWrapAsUmin => "addr-wrap-as-umin",
            Rule::LdsIndexSplit => "lds-index-split",
            Rule::SelSameCond => "sel-same-cond",
            Rule::SelTrees => "sel-trees",
            Rule::FlattenArms => "flatten-arms",
        }
    }

    /// The options list's id it comes from (`research/one-engine/inventor/options-list.md`).
    pub const fn option(self) -> &'static str {
        match self {
            Rule::ShiftPair | Rule::ShiftMask | Rule::MaskMerge | Rule::MaskElide | Rule::AddChain | Rule::MulChain | Rule::CmpOffset => {
                "#30 peepholes-int"
            }
            Rule::AddrWrapAsUmin => "#26 addr-wrap-as-umin",
            Rule::LdsIndexSplit => "#32 lds-index-split",
            Rule::SelSameCond | Rule::SelTrees => "#39 sel-trees",
            Rule::FlattenArms => "#37 flatten-arms",
        }
    }

    /// Whether a candidate with it must be made under B2's guarded compile: AMD's compiler has
    /// crashed on the diamonds' selects (options list #37).
    pub const fn needs_guarded_compile(self) -> bool {
        matches!(self, Rule::FlattenArms)
    }

    /// Applies the rule once over `m`: the sites it rewrote.
    pub(in crate::emit) fn apply(self, m: &mut Module) -> u32 {
        match self {
            Rule::ShiftPair => sweep(m, int::shift_pair),
            Rule::ShiftMask => sweep(m, int::shift_mask),
            Rule::MaskMerge => sweep(m, int::mask_merge),
            Rule::MaskElide => sweep(m, int::mask_elide),
            Rule::AddChain => sweep(m, int::add_chain),
            Rule::MulChain => sweep(m, int::mul_chain),
            Rule::CmpOffset => sweep(m, int::cmp_offset),
            Rule::AddrWrapAsUmin => sweep(m, addr::wrap_as_umin),
            Rule::LdsIndexSplit => sweep(m, int::lds_index_split),
            Rule::SelSameCond => sweep(m, sel::same_cond),
            Rule::SelTrees => u32::from(m.simplify_select_trees()),
            Rule::FlattenArms => sel::flatten_arms(m),
        }
    }
}

/// A chain of rules, applied in order: at most [`Chain::MAX`], each once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Chain {
    word: u64,
}

/// Why a chain word was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChainError {
    /// A rule id no rule of this set has (a word of a later set, or damaged).
    UnknownRule(u8),
    /// A rule after an empty slot.
    Gap,
    /// More than [`Chain::MAX`] rules.
    TooLong,
}

impl Chain {
    /// The most rules a chain holds (8 bits each in a `u64`).
    pub const MAX: usize = 8;

    /// The empty chain (the stock translation).
    pub const EMPTY: Chain = Chain { word: 0 };

    pub fn new(rules: &[Rule]) -> Result<Chain, ChainError> {
        if rules.len() > Chain::MAX {
            return Err(ChainError::TooLong);
        }
        let word = rules.iter().enumerate().fold(0u64, |w, (i, r)| w | u64::from(r.id()) << (8 * i));
        Ok(Chain { word })
    }

    /// The chain of a saved word: rule ids from the low byte up, 0 ends it.
    pub fn from_word(word: u64) -> Result<Chain, ChainError> {
        let mut ended = false;
        for i in 0..Chain::MAX {
            let id = (word >> (8 * i)) as u8;
            if id == 0 {
                ended = true;
            } else if ended {
                return Err(ChainError::Gap);
            } else if Rule::from_id(id).is_none() {
                return Err(ChainError::UnknownRule(id));
            }
        }
        Ok(Chain { word })
    }

    /// Its saved form (the black box's rule-chain id).
    pub const fn word(&self) -> u64 {
        self.word
    }

    pub fn is_empty(&self) -> bool {
        self.word == 0
    }

    pub fn rules(&self) -> impl Iterator<Item = Rule> + '_ {
        (0..Chain::MAX).map(|i| (self.word >> (8 * i)) as u8).take_while(|id| *id != 0).filter_map(Rule::from_id)
    }

    pub fn len(&self) -> usize {
        self.rules().count()
    }

    /// The chain with `rule` added at its end; `None` when full.
    pub fn then(&self, rule: Rule) -> Option<Chain> {
        let n = self.len();
        (n < Chain::MAX).then(|| Chain { word: self.word | u64::from(rule.id()) << (8 * n) })
    }

    /// Whether a candidate with it must be made under B2's guarded compile.
    pub fn needs_guarded_compile(&self) -> bool {
        self.rules().any(Rule::needs_guarded_compile)
    }
}

/// What a chain did to one module.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChainOutcome {
    /// Sites rewritten, by [`Rule::ALL`]'s order.
    pub sites: [u32; 12],
    /// The module's cost before and after ([`search_cost::Cost::score`]).
    pub score_before: u64,
    pub score_after: u64,
}

impl ChainOutcome {
    pub fn total(&self) -> u32 {
        self.sites.iter().sum()
    }

    pub fn sites_of(&self, rule: Rule) -> u32 {
        self.sites[rule.id() as usize - 1]
    }

    fn add(&mut self, other: &ChainOutcome) {
        let fresh = self.total() == 0 && self.score_before == 0;
        for (a, b) in self.sites.iter_mut().zip(other.sites) {
            *a += b;
        }
        if fresh {
            self.score_before = other.score_before;
        } else {
            self.score_before += other.score_before;
        }
        self.score_after += other.score_after;
    }
}

/// Applies `chain` to `m` in order, then drops what the rules left dead. Every rule keeps the
/// module's values for every input; the dead code it leaves has no effect.
pub(in crate::emit) fn apply_chain(m: &mut Module, chain: Chain) -> ChainOutcome {
    let mut out = ChainOutcome { score_before: m.cost().score(), ..ChainOutcome::default() };
    if m.blocks.is_empty() {
        out.score_after = out.score_before;
        return out;
    }
    for rule in chain.rules() {
        out.sites[rule.id() as usize - 1] += rule.apply(m);
    }
    if out.total() != 0 {
        let effects = m.effects();
        m.drop_dead_insts(&effects);
    }
    out.score_after = m.cost().score();
    out
}

// ---- the sweep every rule but the pass links runs ----

/// What a rule makes of one instruction.
pub(super) enum Rewrite {
    /// The instruction computes the same value with this operation (its operands are defined
    /// before it); `pre` are new instructions placed right before it.
    Op { op: Op, pre: Vec<u32> },
    /// The instruction's value is this value (defined before it): its readers read that.
    Same(V),
}

/// What a sweep knows besides the module: how many readers each instruction has (from the
/// sweep's start: rewrites since can only lower the true count of an old instruction, so a
/// rule that wants one reader is never wrong to see more), and new instructions made so far.
pub(super) struct Sweep {
    uses: Vec<u32>,
    /// The block being swept.
    pub block: usize,
    /// `lshr(a, s)` values made or seen in this block ([`Rule::LdsIndexSplit`]'s shared base).
    pub shifts: Vec<(V, u64, V)>,
}

impl Sweep {
    /// Whether `v` is an instruction read once (by the instruction being rewritten).
    pub fn once(&self, v: V) -> bool {
        matches!(v, V::Inst(i) if self.uses.get(i as usize).copied() == Some(1))
    }
}

/// Runs `rule` over every instruction of the reached blocks in order.
fn sweep(m: &mut Module, rule: fn(&mut Module, &mut Sweep, u32) -> Option<Rewrite>) -> u32 {
    let reached = m.reached();
    let mut uses = vec![0u32; m.insts.len()];
    for (b, blk) in m.blocks.iter().enumerate() {
        if !reached[b] {
            continue;
        }
        for &i in blk.phis.iter().chain(&blk.body) {
            for_each_operand(&m.insts[i as usize].op, |v| {
                if let V::Inst(u) = v {
                    uses[u as usize] += 1;
                }
            });
        }
        if let Some(Term::CondBr(V::Inst(u), _, _)) = blk.term {
            uses[u as usize] += 1;
        }
    }
    let mut s = Sweep { uses, block: 0, shifts: Vec::new() };
    let mut repl: Vec<Option<V>> = Vec::new();
    let mut sites = 0;
    for b in 0..m.blocks.len() {
        if !reached[b] {
            continue;
        }
        s.block = b;
        s.shifts.clear();
        let old = std::mem::take(&mut m.blocks[b].body);
        let mut body = Vec::with_capacity(old.len());
        for i in old {
            match rule(m, &mut s, i) {
                Some(Rewrite::Op { op, pre }) => {
                    body.extend(pre);
                    m.insts[i as usize].op = op;
                    sites += 1;
                }
                Some(Rewrite::Same(v)) => {
                    if repl.len() < m.insts.len() {
                        repl.resize(m.insts.len(), None);
                    }
                    repl[i as usize] = Some(v);
                    sites += 1;
                }
                None => {}
            }
            body.push(i);
        }
        m.blocks[b].body = body;
    }
    if !repl.is_empty() {
        repl.resize(m.insts.len(), None);
        m.rewrite_values(&repl);
    }
    sites
}

// ---- small readers the rules share ----

impl Module {
    /// A new instruction not yet in a block (a rule places it).
    pub(super) fn rule_inst(&mut self, ty: Ty, op: Op) -> u32 {
        let i = self.insts.len() as u32;
        self.insts.push(Inst { ty, op });
        i
    }

    /// The operation that defines `v`, if an instruction.
    pub(super) fn rule_def(&self, v: V) -> Option<&Op> {
        match v {
            V::Inst(i) => Some(&self.insts[i as usize].op),
            _ => None,
        }
    }

    /// The integer width of instruction `i`'s result (`None`: not an integer).
    pub(super) fn rule_int_bits(&self, i: u32) -> Option<u32> {
        match self.types[self.insts[i as usize].ty.0 as usize] {
            TypeDef::Int(bits) => Some(bits),
            _ => None,
        }
    }

    /// The integer width of value `v`'s type.
    pub(super) fn rule_bits_of(&self, v: V) -> Option<u32> {
        match self.types[self.type_of(v).0 as usize] {
            TypeDef::Int(bits) => Some(bits),
            _ => None,
        }
    }

    /// The constant `x` (wrapped to `bits`) of the integer type `ty`.
    pub(super) fn rule_k(&mut self, ty: Ty, bits: u32, x: u64) -> V {
        self.int_const(ty, signed(bits, x & mask(bits)))
    }
}

/// `x`'s bits as a value of `bits` bits.
pub(super) fn wrap(bits: u32, x: u64) -> u64 {
    x & mask(bits)
}


// ---- the scope ----

thread_local! {
    /// The program a rewrite scope is for and its chain.
    static SCOPE: Cell<Option<(u64, Chain)>> = const { Cell::new(None) };
    /// What the chain did in this scope's translation (summed over the forms tried).
    static OUTCOME: Cell<Option<ChainOutcome>> = const { Cell::new(None) };
    /// Whether [`feed`] fed this scope's program (the hook in `by_hash::rules_for` is in).
    static FED: Cell<bool> = const { Cell::new(false) };
    /// What the chain did to the last module finished in this scope (the form the translation
    /// gave), for the search's cost estimate ([`rewrite_score`]).
    static LAST: Cell<Option<ChainOutcome>> = const { Cell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// A test's host maker (else the translator's `host_is_amd`).
    static TEST_AMD: Cell<Option<bool>> = const { Cell::new(None) };
}

/// For tests: runs `f` as a host of `amd` with the tuning `on`, on this thread.
#[cfg(test)]
pub(in crate::emit) fn test_host<R>(amd: bool, on: bool, f: impl FnOnce() -> R) -> R {
    let was = TEST_AMD.replace(Some(amd));
    let r = crate::emit::with_new_work(if on { crate::emit::NEW_WORK_TUNE } else { 0 }, f);
    TEST_AMD.set(was);
    r
}

fn host_amd() -> bool {
    #[cfg(test)]
    if let Some(amd) = TEST_AMD.get() {
        return amd;
    }
    crate::emit::lower::host_is_amd()
}

/// Whether a scope's chain takes effect here: the tuning's part on and an AMD host.
fn live() -> bool {
    crate::emit::new_work_on(crate::emit::NEW_WORK_TUNE) && host_amd()
}

/// The chain in force for `hash` on this thread: inside a scope for that program, with the part
/// on, on an AMD host; else `None`.
fn scoped(hash: u64) -> Option<Chain> {
    SCOPE.get().filter(|(h, c)| *h == hash && !c.is_empty()).map(|s| s.1).filter(|_| live())
}

/// The chain in force for the program being emitted on this thread.
pub(in crate::emit) fn current() -> Option<Chain> {
    scoped(by_hash::current_hash())
}

/// Runs `f` with `chain` as the rewrite chain of the program whose hash is `program`. The B1
/// scope nests it inside its own (`tune::with_scope`) to make a knob vector and a chain at once.
pub fn with_chain<R>(program: u64, chain: Chain, f: impl FnOnce() -> R) -> R {
    crate::scope::with_cell(&SCOPE, Some((program, chain)), f)
}

/// THE ENTRY POINT for `Shader::finish` (`emit/shader.rs`): right after `self.m.optimise(passes)`
/// and before `self.m.usage()`. Applies the scope's chain to the finished module of the program
/// being emitted; nothing outside a scope, with the part off, or off an AMD host.
pub(in crate::emit) fn run_scoped(m: &mut Module) -> Option<ChainOutcome> {
    let chain = current()?;
    let out = apply_chain(m, chain);
    LAST.set(Some(out));
    OUTCOME.with(|o| {
        let mut sum = o.get().unwrap_or_default();
        sum.add(&out);
        o.set(Some(sum));
    });
    Some(out)
}

/// THE HOOK for `by_hash::rules_for` (beside `tune::feed`): `program`'s part of its rules digest
/// inside a rewrite scope: the tag, [`RULESET`], the chain word and this part's code. Nothing
/// outside one, so every stock key, on every host, is the one it was.
pub(in crate::emit) fn feed(hash: u64, f: &mut by_hash::Feed) -> bool {
    let Some(chain) = scoped(hash) else {
        return false;
    };
    FED.set(true);
    f.u64(REWRITE_TAG);
    f.u8(RULESET);
    f.u64(chain.word());
    f.bytes(crate::new_work_code(crate::NewWorkPart::Tune));
    true
}

// ---- a rewritten translation, its refusals and its note ----

/// Why a rewritten translation was not made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The tuning's part is off for this translation (`CMAC_TUNE`).
    PartOff,
    /// Not an AMD host.
    NotAmd,
    /// The empty chain.
    Empty,
    /// Asked before the shader cache's key read the parts.
    KeyNotRead,
    /// A hook did not run: the chain would not reach the key (`by_hash::rules_for`) or
    /// the module (`Shader::finish`, which runs it only with the module passes on).
    NotHooked,
    /// No rule of the chain found a site.
    NothingApplied,
    /// The translation failed.
    TranslationFailed,
}

impl Refusal {
    pub const ALL: [Refusal; 7] = [
        Refusal::PartOff,
        Refusal::NotAmd,
        Refusal::Empty,
        Refusal::KeyNotRead,
        Refusal::NotHooked,
        Refusal::NothingApplied,
        Refusal::TranslationFailed,
    ];

    /// Its code in the black box: 1.. by [`Refusal::ALL`]'s order (0 none).
    pub fn code(self) -> u16 {
        Refusal::ALL.iter().position(|r| *r == self).expect("every refusal is listed") as u16 + 1
    }

    pub const fn words(self) -> &'static str {
        match self {
            Refusal::PartOff => "the tuning is off",
            Refusal::NotAmd => "not an AMD card",
            Refusal::Empty => "no rule",
            Refusal::KeyNotRead => "before the shader cache's key",
            Refusal::NotHooked => "the rewrite hooks are not in",
            Refusal::NothingApplied => "no rule found a site",
            Refusal::TranslationFailed => "the translation failed",
        }
    }
}

/// A rewritten translation made.
#[derive(Clone, Debug)]
pub struct Rewritten {
    pub shader: HostShader,
    pub outcome: ChainOutcome,
}

/// A rewritten translation not made.
#[derive(Debug)]
pub struct RewriteRefused {
    pub refusal: Refusal,
    pub outcome: ChainOutcome,
    pub error: Option<ShaderError>,
}

/// One rewritten translation asked for, for the host's note (the search lane's black-box row).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RewriteNote {
    /// The program's hash (`by_hash`'s).
    pub program: u64,
    /// [`Chain::word`]: the rule-chain id.
    pub chain: u64,
    /// [`RULESET`].
    pub ruleset: u8,
    pub amd: bool,
    pub refusal: Option<Refusal>,
    pub outcome: ChainOutcome,
}

/// The counts since the process started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RewriteCounts {
    /// Rewritten translations made.
    pub made: u64,
    /// Not made, by [`Refusal::ALL`]'s order.
    pub refused: [u64; 7],
    /// Sites rewritten in the translations made, by [`Rule::ALL`]'s order.
    pub sites: [u64; 12],
}

static MADE: AtomicU64 = AtomicU64::new(0);
static REFUSED: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];
static SITES: [AtomicU64; 12] = [const { AtomicU64::new(0) }; 12];
static NOTE: OnceLock<fn(&RewriteNote)> = OnceLock::new();

/// The host's note for each rewritten translation asked for (once; later calls are ignored).
pub fn set_note(note: fn(&RewriteNote)) {
    let _ = NOTE.set(note);
}

/// The counts so far.
pub fn counts() -> RewriteCounts {
    RewriteCounts {
        made: MADE.load(Relaxed),
        refused: std::array::from_fn(|i| REFUSED[i].load(Relaxed)),
        sites: std::array::from_fn(|i| SITES[i].load(Relaxed)),
    }
}

fn tell(note: RewriteNote) {
    match note.refusal {
        Some(r) => {
            REFUSED[r.code() as usize - 1].fetch_add(1, Relaxed);
        }
        None => {
            MADE.fetch_add(1, Relaxed);
            for (s, n) in SITES.iter().zip(note.outcome.sites) {
                s.fetch_add(u64::from(n), Relaxed);
            }
        }
    }
    if let Some(f) = NOTE.get() {
        f(&note);
    }
}

/// The hash the translator knows a container by, if it parses.
fn program_of(container: &[u8]) -> Result<u64, ShaderError> {
    crate::dxbc::Container::parse(container).map(|c| by_hash::hash(&c))
}

/// Why a chain cannot be made here before anything is translated.
fn refused_before(chain: Chain, on: bool, amd: bool, key_read: bool) -> Option<Refusal> {
    if chain.is_empty() {
        Some(Refusal::Empty)
    } else if !on {
        Some(Refusal::PartOff)
    } else if !amd {
        Some(Refusal::NotAmd)
    } else if !key_read {
        Some(Refusal::KeyNotRead)
    } else {
        None
    }
}

/// [`crate::emit::translate`] of `container` with `chain` applied to its finished module: the
/// rewritten sibling of the program, or why there is none. An error, never the stock program
/// under another name, where the part is off, the host is not AMD's, the shader cache's key has
/// not read the parts, the hooks are not in, or no rule found a site. Its key is
/// [`rules_for_amd_rewritten`]'s. Told to the note ([`set_note`]) and counted.
pub fn translate_amd_rewritten(container: &[u8], chain: Chain) -> Result<Rewritten, RewriteRefused> {
    rewritten_over(container, None, chain)
}

/// B2's making of a rewrite search candidate (cmac-gpu `tune::siblings`, plan §6c step 3):
/// [`translate_amd_rewritten`] over the base variant's knobs, `container` translated with `knobs`
/// (B1's vector; empty: the stock form, exactly [`translate_amd_rewritten`]) and `chain` applied
/// to its finished module. Refused as [`translate_amd_rewritten`] refuses. The knobs are not
/// judged again here: the base is a variant B made and proved with them
/// ([`crate::emit::translate_amd_tuned`]). B2 keeps no tuned translation in the shader cache.
pub fn translate_amd_searched(container: &[u8], knobs: crate::emit::AmdKnobs, chain: Chain) -> Result<Rewritten, RewriteRefused> {
    rewritten_over(container, Some(knobs).filter(|k| !k.is_empty()), chain)
}

/// Runs `f` inside B1's scope of `knobs` for `program` when there are knobs, else as it is.
fn in_knobs<R>(program: u64, knobs: Option<crate::emit::AmdKnobs>, f: impl FnOnce() -> R) -> R {
    match knobs {
        Some(k) => crate::emit::tune::with_scope(program, k, f),
        None => f(),
    }
}

/// The search's cost estimate of one candidate on the PC, without the card (cmac-gpu
/// `tune::search`, plan §6c step 2): `container` translated with `knobs` (`None` or empty: the
/// stock form) and `chain` applied to its finished module; the module's score before the chain
/// and after it ([`ChainOutcome`], of the last module finished). Never told to the note nor
/// counted: no candidate is made. `None` where the chain cannot take effect here (the empty
/// chain, the tuning's part off, not an AMD host), the module's hook did not run, or the
/// translation failed.
pub fn rewrite_score(container: &[u8], knobs: Option<crate::emit::AmdKnobs>, chain: Chain) -> Option<ChainOutcome> {
    if chain.is_empty() || !live() {
        return None;
    }
    let program = program_of(container).ok()?;
    let knobs = knobs.filter(|k| !k.is_empty());
    let was = LAST.replace(None);
    let made = with_chain(program, chain, || in_knobs(program, knobs, || crate::emit::translate(container)));
    let last = LAST.replace(was);
    made.ok()?;
    last
}

/// [`translate_amd_rewritten`], over `knobs` when given ([`translate_amd_searched`]).
fn rewritten_over(container: &[u8], knobs: Option<crate::emit::AmdKnobs>, chain: Chain) -> Result<Rewritten, RewriteRefused> {
    let amd = host_amd();
    let program = program_of(container).unwrap_or(0);
    let refuse = |refusal: Refusal, outcome: ChainOutcome, error: Option<ShaderError>| {
        tell(RewriteNote { program, chain: chain.word(), ruleset: RULESET, amd, refusal: Some(refusal), outcome });
        Err(RewriteRefused { refusal, outcome, error })
    };
    let on = crate::emit::new_work_on(crate::emit::NEW_WORK_TUNE);
    if let Some(why) = refused_before(chain, on, amd, crate::emit::new_work_read()) {
        return refuse(why, ChainOutcome::default(), None);
    }
    if let Err(e) = program_of(container) {
        return refuse(Refusal::TranslationFailed, ChainOutcome::default(), Some(e));
    }
    // The key's hook: the chain must reach the program's own digest.
    let fed_was = FED.replace(false);
    let _ = with_chain(program, chain, || in_knobs(program, knobs, || crate::emit::rules_for(container)));
    let fed = FED.replace(fed_was);
    if !fed {
        return refuse(Refusal::NotHooked, ChainOutcome::default(), None);
    }
    let was = OUTCOME.replace(None);
    let made = with_chain(program, chain, || in_knobs(program, knobs, || crate::emit::translate(container)));
    let outcome = OUTCOME.replace(was);
    let Some(outcome) = outcome else {
        // The module's hook never ran.
        return refuse(Refusal::NotHooked, ChainOutcome::default(), made.err());
    };
    let shader = match made {
        Ok(shader) => shader,
        Err(e) => return refuse(Refusal::TranslationFailed, outcome, Some(e)),
    };
    if outcome.total() == 0 {
        return refuse(Refusal::NothingApplied, outcome, None);
    }
    tell(RewriteNote { program, chain: chain.word(), ruleset: RULESET, amd, refusal: None, outcome });
    Ok(Rewritten { shader, outcome })
}

/// [`crate::emit::rules_for`] of the translation [`translate_amd_rewritten`] makes: the
/// program's stock digest with [`RULESET`], the chain word and this part's code fed in (once the
/// hook in `by_hash::rules_for` is in). Where the chain cannot take effect (the part off, not an
/// AMD host, the empty chain) it is the stock digest.
pub fn rules_for_amd_rewritten(container: &[u8], chain: Chain) -> [u8; 32] {
    match program_of(container) {
        Ok(program) => with_chain(program, chain, || crate::emit::rules_for(container)),
        Err(_) => crate::emit::rules_for(container),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: u64 = 0x7e57_0000_0000_c0de;

    #[test]
    fn a_chain_word_round_trips_and_refuses_what_it_does_not_know() {
        let chain = Chain::new(&[Rule::AddChain, Rule::MaskElide, Rule::FlattenArms]).unwrap();
        assert_eq!(chain.word(), 0x0c_04_05);
        assert_eq!(Chain::from_word(chain.word()), Ok(chain));
        assert_eq!(chain.rules().collect::<Vec<_>>(), [Rule::AddChain, Rule::MaskElide, Rule::FlattenArms]);
        assert!(chain.needs_guarded_compile());
        assert_eq!(Chain::from_word(0x0d), Err(ChainError::UnknownRule(13)));
        assert_eq!(Chain::from_word(0x05_00_01), Err(ChainError::Gap));
        assert_eq!(Chain::new(&[Rule::ShiftPair; 9]), Err(ChainError::TooLong));
        let full = Chain::new(&[Rule::ShiftPair; 8]).unwrap();
        assert_eq!(full.then(Rule::AddChain), None);
        assert_eq!(Chain::EMPTY.then(Rule::AddChain), Chain::new(&[Rule::AddChain]).ok());
        for r in Rule::ALL {
            assert_eq!(Rule::from_id(r.id()), Some(r));
        }
        assert_eq!(Rule::ALL.map(Rule::id), std::array::from_fn(|i| i as u8 + 1));
    }

    #[test]
    fn the_scope_takes_effect_only_for_its_program_with_the_part_on_an_amd_host() {
        let chain = Chain::new(&[Rule::AddChain]).unwrap();
        for (amd, on, want) in [(true, true, true), (true, false, false), (false, true, false), (false, false, false)] {
            test_host(amd, on, || {
                assert_eq!(with_chain(HASH, chain, || scoped(HASH)).is_some(), want, "amd {amd} on {on}");
                assert_eq!(with_chain(HASH, chain, || scoped(HASH ^ 1)), None);
                assert_eq!(scoped(HASH), None);
                assert_eq!(with_chain(HASH, Chain::EMPTY, || scoped(HASH)), None);
            });
        }
    }

    #[test]
    fn refusals_come_before_any_translation() {
        let chain = Chain::new(&[Rule::AddChain]).unwrap();
        assert_eq!(refused_before(Chain::EMPTY, true, true, true), Some(Refusal::Empty));
        assert_eq!(refused_before(chain, false, true, true), Some(Refusal::PartOff));
        assert_eq!(refused_before(chain, true, false, true), Some(Refusal::NotAmd));
        assert_eq!(refused_before(chain, true, true, false), Some(Refusal::KeyNotRead));
        assert_eq!(refused_before(chain, true, true, true), None);
        let codes: Vec<u16> = Refusal::ALL.iter().map(|r| r.code()).collect();
        assert_eq!(codes, (1..=7).collect::<Vec<_>>());
    }
}
// cmac-key:new-work-end
// cmac-key:sibling-end
