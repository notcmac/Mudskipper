// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
//! Per-program AMD knobs (the learning plan's B1, under `CMAC_TUNE`'s part; 2026-12-23).
//!
//! A knob vector ([`AmdKnobs`]) changes one program's translation and that program's key, and
//! nothing else. It is applied only inside a tuned scope ([`translate_amd_tuned`],
//! [`rules_for_amd_tuned`]) bound to the program's own hash, like Beer RR's `with_rr_raw`:
//!
//! - the stock translation of every program, tuned or not, is never changed: it stays the
//!   original for the exactness check (B3) and the fallback;
//! - a tuned translation is a sibling entry under its own key: [`feed`] puts this part's code
//!   ([`crate::new_work_code`] of [`crate::NewWorkPart::Tune`]) and the program's knob word into
//!   that program's `rules_for` only, so a knob on program X cannot move program Y's key, and
//!   neither turning the part on or off nor editing this file moves any other key, on either
//!   maker (the global keys hold C2's part only, `emit::amd_code_key_for`);
//! - the scope does nothing unless the part is on ([`crate::emit::NEW_WORK_TUNE`], said by
//!   `cmac-gpu`'s `new_work` resolver) **and** the host is AMD's: on an NVIDIA card B is
//!   "replacement folders only" (plan §0b), which `cmac-gpu` makes without the translator.
//!
//! The knobs the plan (v2) keeps, and why none is exact by construction ([`Knob`]):
//!
//! | Knob | Values | Where | Exact? |
//! |---|---|---|---|
//! | `declared_wave` | none / 32 / 64 | `lower.rs`, set after every lowering decision | B3 required |
//! | `split_joins` | inherit / per-lane / widened | `lower.rs` `split_join` | B3 required |
//! | `lds_floor_dwords` | none / 1..=8192 | `lower.rs`, after the compute block's wave decision | B3 required |
//!
//! Dropped: `waves_per_unit` (DXIL carries no occupancy hint; `lds_floor` is its only form)
//! and `lds_meet_all` (it can only add barriers: a correctness field, never a speed knob). Put
//! off: `loop_unroll` (the emitter writes no loop metadata) and `wave32_forms` (only if Phase 0
//! finds a candidate). `replacement` is not the translator's: `cmac-gpu`'s `tune::VariantId`
//! carries it beside this word. Their bits are reserved ([`AmdKnobs::from_word`] refuses them).
//!
//! Safety: the widened split-joins form is refused on RDNA 4 and on AMD cards of no known family
//! (AMD's compiler crashes making it there, `lower.rs` `amd_split_joins_for`); a tuned
//! translation is refused before the shader cache's key has read the parts (`build()` first,
//! review B §2.5); a knob that was refused or changed nothing gives an error, never a "sibling"
//! that is the stock program under another name.
//!
//! Black box: each tuned translation made is counted ([`counts`]) and told to the host's note
//! ([`set_note`]): `cmac-gpu` records it as event 875 `tune_translate`
//! (`payload::learning::TuneTranslate`; [`TuneNote`] gives its fields).
//!
//! Switch: none of its own. `CMAC_TUNE` (held in `NOT_YET_ON_AMD` and `NOT_YET_ON_NVIDIA` until
//! Gate B) turns the part on; it becomes the AMD default after Gate B (plan §2.2).

use super::{HostShader, ShaderError, by_hash, lower};
use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The tag of [`feed`]'s part of a program's rules digest ("AMDTUN" 1).
const TUNE_TAG: u64 = 0x414d_4454_554e_0001;

/// The most group memory a compute program may declare, in dwords (32 KiB; `lower.rs`
/// `MAX_CS_LDS_DWORDS`).
pub const MAX_LDS_FLOOR_DWORDS: u16 = 8192;

/// The bits of [`AmdKnobs::word`] that carry no knob of B1 (yet): 2 `wave32_forms` (put off),
/// 5 `lds_meet_all` (dropped), 20-31 for later knobs (the pixel ones of §5b).
pub const RESERVED_BITS: u32 = 1 << 2 | 1 << 5 | 0xfff0_0000;

/// The wave size a compute program that declares none is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeclaredWave {
    W32,
    W64,
}

impl DeclaredWave {
    pub const fn lanes(self) -> u32 {
        match self {
            DeclaredWave::W32 => 32,
            DeclaredWave::W64 => 64,
        }
    }
}

/// A program's own split-joins choice, in place of the host's (`amd_split_joins_enabled`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SplitJoins {
    /// The joined descriptor stays each lane's own (`NonUniformResourceIndex`).
    PerLane,
    /// The skip is taken wave-wide where the program's shape allows. Refused on RDNA 4 and on
    /// AMD cards of no known family.
    Widened,
}

/// One program's knob vector. Every field `None` = the stock translation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct AmdKnobs {
    pub declared_wave: Option<DeclaredWave>,
    pub split_joins: Option<SplitJoins>,
    /// The group memory a compute program declares at least, in dwords (1..=8192).
    pub lds_floor_dwords: Option<u16>,
}

impl AmdKnobs {
    /// Whether no knob is set (the stock translation).
    pub fn is_empty(&self) -> bool {
        *self == AmdKnobs::default()
    }

    /// The 32-bit knob word (`cmac-gpu`'s `VariantId::knobs`, the black box's 875 `knobs`):
    /// bits 0-1 the declared wave (0 none, 1 = 32, 2 = 64), 3-4 split joins (0 inherit, 1
    /// per-lane, 2 widened), 6-19 the group-memory floor in dwords (0 none); [`RESERVED_BITS`]
    /// zero.
    pub fn word(&self) -> u32 {
        let wave = match self.declared_wave {
            None => 0,
            Some(DeclaredWave::W32) => 1,
            Some(DeclaredWave::W64) => 2,
        };
        let split = match self.split_joins {
            None => 0,
            Some(SplitJoins::PerLane) => 1,
            Some(SplitJoins::Widened) => 2,
        };
        let floor = u32::from(self.lds_floor_dwords.unwrap_or(0).min(MAX_LDS_FLOOR_DWORDS));
        wave | split << 3 | floor << 6
    }

    /// The vector of a knob word; [`Refusal::Reserved`] for a reserved bit, a value no knob has,
    /// or a floor over [`MAX_LDS_FLOOR_DWORDS`] (a word of a later build, or damaged).
    pub fn from_word(word: u32) -> Result<AmdKnobs, Refusal> {
        if word & RESERVED_BITS != 0 {
            return Err(Refusal::Reserved);
        }
        let declared_wave = match word & 3 {
            0 => None,
            1 => Some(DeclaredWave::W32),
            2 => Some(DeclaredWave::W64),
            _ => return Err(Refusal::Reserved),
        };
        let split_joins = match word >> 3 & 3 {
            0 => None,
            1 => Some(SplitJoins::PerLane),
            2 => Some(SplitJoins::Widened),
            _ => return Err(Refusal::Reserved),
        };
        let floor = word >> 6 & 0x3fff;
        if floor > u32::from(MAX_LDS_FLOOR_DWORDS) {
            return Err(Refusal::Reserved);
        }
        let lds_floor_dwords = (floor != 0).then_some(floor as u16);
        Ok(AmdKnobs { declared_wave, split_joins, lds_floor_dwords })
    }

    /// The knobs it sets.
    pub fn knobs(&self) -> impl Iterator<Item = Knob> + '_ {
        Knob::ALL.into_iter().filter(|k| match k {
            Knob::DeclaredWave => self.declared_wave.is_some(),
            Knob::SplitJoins => self.split_joins.is_some(),
            Knob::LdsFloor => self.lds_floor_dwords.is_some(),
        })
    }
}

/// B1's knobs, with what is known of their exactness (plan §5 B1, review B §2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Knob {
    DeclaredWave,
    SplitJoins,
    LdsFloor,
}

impl Knob {
    pub const ALL: [Knob; 3] = [Knob::DeclaredWave, Knob::SplitJoins, Knob::LdsFloor];

    pub const fn name(self) -> &'static str {
        match self {
            Knob::DeclaredWave => "declared wave",
            Knob::SplitJoins => "split joins",
            Knob::LdsFloor => "group memory floor",
        }
    }

    /// Whether the knob's translation gives the same bits by construction. None of B1's does:
    /// each needs the exactness check on the card (B3) before it may run live ([`Knob::why`]).
    pub const fn exact_by_construction(self) -> bool {
        false
    }

    /// Whether B3's check must pass before a translation with it runs live: every knob.
    pub const fn needs_check(self) -> bool {
        !self.exact_by_construction()
    }

    /// Why it is not exact by construction.
    pub const fn why(self) -> &'static str {
        match self {
            Knob::DeclaredWave => {
                "an undeclared program may already run at either width, so its translation should be width-agnostic; \
                 that holds only if both widths were exercised (UNVERIFIED), and the translator's first-lane reads are \
                 not in the cross-lane test"
            }
            Knob::SplitJoins => {
                "both forms ship in production and change no float math, but the widened form runs a region wave-wide \
                 that the console ran per lane, resting on `all_lane_blocks`"
            }
            Knob::LdsFloor => {
                "exact only if every group-memory access is in bounds: an access past the declaration is undefined in \
                 DXIL, and padding changes what it reads"
            }
        }
    }

    /// Its kind in the black box's 862/863 (`payload::learning::knob`).
    pub const fn kind(self) -> u8 {
        match self {
            Knob::SplitJoins => 1,
            Knob::DeclaredWave => 2,
            // (WAVES_PER_UNIT: "group memory floor / waves a unit")
            Knob::LdsFloor => 5,
        }
    }
}

/// What became of one knob (the black box's `payload::learning::APPLIED` order).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Applied {
    #[default]
    NotAsked,
    Done,
    Refused,
}

impl Applied {
    pub const fn code(self) -> u8 {
        self as u8
    }
}

/// Why a tuned translation was not made, or a knob not applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The tuning's part is off for this translation (`CMAC_TUNE`).
    PartOff,
    /// Not an AMD host: B's translator knobs are Radeon-shaped.
    NotAmd,
    /// No knob set.
    Empty,
    /// A reserved bit or value in a knob word.
    Reserved,
    /// Asked before the shader cache's key read the parts (`build()` first).
    KeyNotRead,
    /// Not a compute program (the knob is compute-only).
    NotCompute,
    /// The declared wave: the program declares one already.
    AlreadyDeclared,
    /// The declared wave: the group would become one flat row (`Shader::flat_group`).
    FlatRow,
    /// The declared wave: the program's views are coherent (B3 cannot vouch for them).
    CoherentViews,
    /// The widened split joins on RDNA 4 or an AMD card of no known family (compiler crash).
    WidenedOnRdna4,
    /// The group-memory floor: the program has no group memory.
    NoGroupMemory,
    /// The group-memory floor: its declaration is the program's own arrays (`own_barriers`).
    OwnBarriers,
    /// The group-memory floor: full-resolution reflections changed the declaration.
    FullResShrank,
    /// The group-memory floor is not above the declaration.
    NotAbove,
    /// A knob that changed nothing in the program.
    NothingApplied,
    /// The translation failed.
    TranslationFailed,
}

impl Refusal {
    pub const ALL: [Refusal; 16] = [
        Refusal::PartOff,
        Refusal::NotAmd,
        Refusal::Empty,
        Refusal::Reserved,
        Refusal::KeyNotRead,
        Refusal::NotCompute,
        Refusal::AlreadyDeclared,
        Refusal::FlatRow,
        Refusal::CoherentViews,
        Refusal::WidenedOnRdna4,
        Refusal::NoGroupMemory,
        Refusal::OwnBarriers,
        Refusal::FullResShrank,
        Refusal::NotAbove,
        Refusal::NothingApplied,
        Refusal::TranslationFailed,
    ];

    /// Its code in event 875's `refusal` lane: 1.. by [`Refusal::ALL`]'s order (0 none).
    pub fn code(self) -> u16 {
        Refusal::ALL.iter().position(|r| *r == self).expect("every refusal is listed") as u16 + 1
    }

    pub const fn words(self) -> &'static str {
        match self {
            Refusal::PartOff => "the tuning is off",
            Refusal::NotAmd => "not an AMD card",
            Refusal::Empty => "no knob",
            Refusal::Reserved => "a reserved knob bit",
            Refusal::KeyNotRead => "before the shader cache's key",
            Refusal::NotCompute => "not a compute program",
            Refusal::AlreadyDeclared => "a wave size declared already",
            Refusal::FlatRow => "the group would become a flat row",
            Refusal::CoherentViews => "coherent views",
            Refusal::WidenedOnRdna4 => "widened split joins on RDNA 4 or an unknown AMD card",
            Refusal::NoGroupMemory => "no group memory",
            Refusal::OwnBarriers => "the program's own group-memory arrays",
            Refusal::FullResShrank => "a full-resolution declaration",
            Refusal::NotAbove => "the floor is not above the declaration",
            Refusal::NothingApplied => "it changed nothing",
            Refusal::TranslationFailed => "the translation failed",
        }
    }
}

/// What the translator did with a vector.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TuneOutcome {
    pub declared_wave: Applied,
    pub split_joins: Applied,
    pub lds_floor: Applied,
    /// The compute declaration in dwords before and after the floor (0, 0 when not asked).
    pub lds_before: u32,
    pub lds_after: u32,
    /// The first refusal.
    pub refusal: Option<Refusal>,
}

impl TuneOutcome {
    fn of(&mut self, knob: Knob) -> &mut Applied {
        match knob {
            Knob::DeclaredWave => &mut self.declared_wave,
            Knob::SplitJoins => &mut self.split_joins,
            Knob::LdsFloor => &mut self.lds_floor,
        }
    }

    /// What became of `knob`.
    pub fn applied(&self, knob: Knob) -> Applied {
        match knob {
            Knob::DeclaredWave => self.declared_wave,
            Knob::SplitJoins => self.split_joins,
            Knob::LdsFloor => self.lds_floor,
        }
    }

    fn refuse(&mut self, why: Refusal) {
        self.refusal.get_or_insert(why);
    }
}

/// A tuned translation made.
#[derive(Clone, Debug)]
pub struct Tuned {
    pub shader: HostShader,
    pub outcome: TuneOutcome,
}

/// A tuned translation not made: why, what the knobs did, and the translator's error if it
/// failed.
#[derive(Debug)]
pub struct TuneRefused {
    pub refusal: Refusal,
    pub outcome: TuneOutcome,
    pub error: Option<ShaderError>,
}

/// One tuned translation, for the host's note (event 875 `tune_translate`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TuneNote {
    /// The program's hash (`by_hash`'s).
    pub program: u64,
    /// [`AmdKnobs::word`].
    pub knobs: u32,
    pub amd: bool,
    /// Not made (the refusal is in `outcome`).
    pub failed: bool,
    pub outcome: TuneOutcome,
}

impl TuneNote {
    /// Event 875's third word's lanes: the declared wave's [`Applied`], the 32-lane form taken
    /// (0: the knob is put off), split joins' [`Applied`], the [`Refusal::code`] (0 none).
    pub fn lanes(&self) -> [u16; 4] {
        let o = &self.outcome;
        let refusal = o.refusal.map_or(0, Refusal::code);
        [u16::from(o.declared_wave.code()), 0, u16::from(o.split_joins.code()), refusal]
    }
}

/// The counts since the process started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TuneCounts {
    /// Tuned translations made.
    pub made: u64,
    /// Not made, by [`Refusal::ALL`]'s order.
    pub refused: [u64; 16],
}

static MADE: AtomicU64 = AtomicU64::new(0);
static REFUSED: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];
static NOTE: OnceLock<fn(&TuneNote)> = OnceLock::new();

/// The host's note for each tuned translation asked for (once; later calls are ignored).
pub fn set_note(note: fn(&TuneNote)) {
    let _ = NOTE.set(note);
}

/// The counts so far.
pub fn counts() -> TuneCounts {
    TuneCounts { made: MADE.load(Relaxed), refused: std::array::from_fn(|i| REFUSED[i].load(Relaxed)) }
}

fn tell(note: TuneNote) {
    match note.outcome.refusal {
        Some(r) if note.failed => {
            REFUSED[r.code() as usize - 1].fetch_add(1, Relaxed);
        }
        _ => {
            MADE.fetch_add(1, Relaxed);
        }
    }
    #[cfg(test)]
    TEST_NOTES.with(|n| {
        if let Some(all) = n.borrow_mut().as_mut() {
            all.push(note);
        }
    });
    if let Some(f) = NOTE.get() {
        f(&note);
    }
}

thread_local! {
    /// The program the scope is for and its vector.
    static SCOPE: Cell<Option<(u64, AmdKnobs)>> = const { Cell::new(None) };
    /// What the knobs did in this scope's translation.
    static OUTCOME: Cell<TuneOutcome> = const {
        Cell::new(TuneOutcome {
            declared_wave: Applied::NotAsked,
            split_joins: Applied::NotAsked,
            lds_floor: Applied::NotAsked,
            lds_before: 0,
            lds_after: 0,
            refusal: None,
        })
    };
}

#[cfg(test)]
thread_local! {
    /// A test's host maker (else the translator's `set_host_amd`).
    static TEST_AMD: Cell<Option<bool>> = const { Cell::new(None) };
    /// The notes this thread made while a test collects them.
    static TEST_NOTES: std::cell::RefCell<Option<Vec<TuneNote>>> = const { std::cell::RefCell::new(None) };
}

/// For tests: runs `f` as a host of `amd` with the tuning `on`, on this thread.
#[cfg(test)]
pub(in crate::emit) fn test_host<R>(amd: bool, on: bool, f: impl FnOnce() -> R) -> R {
    let was = TEST_AMD.replace(Some(amd));
    let r = super::with_new_work(if on { super::NEW_WORK_TUNE } else { 0 }, f);
    TEST_AMD.set(was);
    r
}

fn host_amd() -> bool {
    #[cfg(test)]
    if let Some(amd) = TEST_AMD.get() {
        return amd;
    }
    lower::host_is_amd()
}

/// Whether a scope's knobs take effect here: the part on and an AMD host.
fn live() -> bool {
    super::new_work_on(super::NEW_WORK_TUNE) && host_amd()
}

/// The vector in force for `hash` on this thread: inside a scope for that program, with the
/// part on, on an AMD host; else `None`.
fn scoped(hash: u64) -> Option<AmdKnobs> {
    SCOPE.get().filter(|(h, k)| *h == hash && !k.is_empty()).map(|s| s.1).filter(|_| live())
}

/// The vector in force for the program being emitted on this thread (`by_hash::current_hash`).
pub(in crate::emit) fn current() -> Option<AmdKnobs> {
    scoped(by_hash::current_hash())
}

fn note(f: impl FnOnce(&mut TuneOutcome)) {
    OUTCOME.with(|o| {
        let mut v = o.get();
        f(&mut v);
        o.set(v);
    });
}

fn done(knob: Knob) {
    note(|o| {
        let a = o.of(knob);
        if *a != Applied::Refused {
            *a = Applied::Done;
        }
    });
}

fn refused(knob: Knob, why: Refusal) {
    note(|o| {
        *o.of(knob) = Applied::Refused;
        o.refuse(why);
    });
}

/// `program`'s part of its rules digest inside a tuned scope (`by_hash::rules_for`'s sibling
/// feeds): the tag, the knob word and this part's code. Nothing outside one, so every stock
/// key, on every host, is the one it was.
pub(in crate::emit) fn feed(hash: u64, f: &mut by_hash::Feed) -> bool {
    let Some(knobs) = scoped(hash) else {
        return false;
    };
    f.u64(TUNE_TAG);
    f.u32(knobs.word());
    f.bytes(crate::new_work_code(crate::NewWorkPart::Tune));
    true
}

/// Runs `f` with `knobs` as the vector of the program whose hash is `program`.
pub(in crate::emit) fn with_scope<R>(program: u64, knobs: AmdKnobs, f: impl FnOnce() -> R) -> R {
    crate::scope::with_cell(&SCOPE, Some((program, knobs)), f)
}

/// The hash the translator knows a container by, if it parses.
fn program_of(container: &[u8]) -> Result<u64, ShaderError> {
    crate::dxbc::Container::parse(container).map(|c| by_hash::hash(&c))
}

// ---- the knob points (`lower.rs`) ----

/// The declared wave (`lower.rs`, after every lowering decision and after the lowering took the
/// stock `wave_size` it returns, so the forms are tried as for the stock program and only the
/// DXIL's `WaveSize` differs): the wave size the shader is finished with.
pub(in crate::emit) fn declared_wave(
    w: DeclaredWave,
    compute: bool,
    threads: Option<[u32; 3]>,
    declared: Option<u32>,
    coherent_views: bool,
) -> Option<u32> {
    let n = w.lanes();
    let why = match threads {
        _ if !compute => Some(Refusal::NotCompute),
        None => Some(Refusal::NotCompute),
        _ if declared.is_some() => Some(Refusal::AlreadyDeclared),
        _ if coherent_views => Some(Refusal::CoherentViews),
        // (the negation of `Shader::flat_group`: the group stays the console's)
        Some(t) if t[0] % n != 0 && t.iter().product::<u32>() % n == 0 => Some(Refusal::FlatRow),
        Some(_) => None,
    };
    match why {
        Some(why) => {
            refused(Knob::DeclaredWave, why);
            declared
        }
        None => {
            done(Knob::DeclaredWave);
            Some(n)
        }
    }
}

/// The program's split-joins choice in `Lower::split_join`: whether the skip is taken
/// wave-wide. `shape` is the stock test without the host's term (`amd_split_joins_enabled`),
/// `stock` the stock test.
pub(in crate::emit) fn split_joins(choice: SplitJoins, shape: bool, stock: bool) -> bool {
    let widen = match choice {
        SplitJoins::PerLane => false,
        SplitJoins::Widened => shape,
    };
    if widen != stock {
        done(Knob::SplitJoins);
    }
    widen
}

/// The group-memory floor (`lower.rs`, the compute block, after the wave decision so a
/// program without group memory keeps its declaration): the dwords declared. `uses` says the
/// console code has a group-memory instruction; `own` that the declaration is the program's own
/// arrays (`own_barriers`); `shrunk` that full-resolution reflections changed it.
pub(in crate::emit) fn lds_floor(dwords: u32, floor: u16, uses: bool, own: bool, shrunk: bool) -> u32 {
    let after = u32::from(floor.min(MAX_LDS_FLOOR_DWORDS));
    let why = if dwords == 0 || !uses {
        Some(Refusal::NoGroupMemory)
    } else if own {
        Some(Refusal::OwnBarriers)
    } else if shrunk {
        Some(Refusal::FullResShrank)
    } else if after <= dwords {
        Some(Refusal::NotAbove)
    } else {
        None
    };
    note(|o| (o.lds_before, o.lds_after) = (dwords, if why.is_some() { dwords } else { after }));
    match why {
        Some(why) => {
            refused(Knob::LdsFloor, why);
            dwords
        }
        None => {
            done(Knob::LdsFloor);
            after
        }
    }
}

// ---- the API (`emit::translate_amd_tuned`, `emit::rules_for_amd_tuned`) ----

/// Why a vector cannot be translated at all here, before any translation: `amd` the host,
/// `key_read` whether the shader cache's key has read the parts, `pre_rdna4` whether the host
/// is an AMD card of a known family before RDNA 4.
fn refused_before(knobs: &AmdKnobs, on: bool, amd: bool, key_read: bool, pre_rdna4: bool) -> Option<Refusal> {
    if knobs.is_empty() {
        Some(Refusal::Empty)
    } else if !on {
        Some(Refusal::PartOff)
    } else if !amd {
        Some(Refusal::NotAmd)
    } else if !key_read {
        Some(Refusal::KeyNotRead)
    } else if knobs.split_joins == Some(SplitJoins::Widened) && !pre_rdna4 {
        Some(Refusal::WidenedOnRdna4)
    } else {
        None
    }
}

/// [`super::translate`] of `container` with `knobs` as its vector: the tuned sibling of the
/// program, or why there is none. An error, never the stock program under another name, where
/// the part is off, the host is not AMD's, the shader cache's key has not read the parts yet,
/// a knob was refused (in any form the translator tried) or one changed nothing. Its key is
/// [`rules_for_amd_tuned`]'s. Told to the note ([`set_note`]) and counted.
pub fn translate_amd_tuned(container: &[u8], knobs: AmdKnobs) -> Result<Tuned, TuneRefused> {
    tuned_with(container, knobs, super::new_work_read())
}

fn tuned_with(container: &[u8], knobs: AmdKnobs, key_read: bool) -> Result<Tuned, TuneRefused> {
    let amd = host_amd();
    let program = program_of(container).unwrap_or(0);
    let pre_rdna4 = lower::host_amd_pre_rdna4();
    let refuse = |refusal: Refusal, outcome: TuneOutcome, error: Option<ShaderError>| -> Result<Tuned, TuneRefused> {
        let outcome = TuneOutcome { refusal: Some(refusal), ..outcome };
        tell(TuneNote { program, knobs: knobs.word(), amd, failed: true, outcome });
        Err(TuneRefused { refusal, outcome, error })
    };
    if let Some(why) = refused_before(&knobs, super::new_work_on(super::NEW_WORK_TUNE), amd, key_read, pre_rdna4) {
        return refuse(why, TuneOutcome::default(), None);
    }
    if let Err(e) = program_of(container) {
        return refuse(Refusal::TranslationFailed, TuneOutcome::default(), Some(e));
    }
    let was = OUTCOME.replace(TuneOutcome::default());
    let made = with_scope(program, knobs, || super::translate(container));
    let outcome = OUTCOME.replace(was);
    let shader = match made {
        Ok(shader) => shader,
        Err(e) => return refuse(Refusal::TranslationFailed, outcome, Some(e)),
    };
    if let Some(why) = outcome.refusal {
        return refuse(why, outcome, None);
    }
    // A knob asked for that no form of the program reached, or reached without a change.
    if knobs.knobs().any(|k| outcome.applied(k) != Applied::Done) {
        return refuse(Refusal::NothingApplied, outcome, None);
    }
    tell(TuneNote { program, knobs: knobs.word(), amd, failed: false, outcome });
    Ok(Tuned { shader, outcome })
}

/// [`super::rules_for`] of the translation [`translate_amd_tuned`] makes: the program's stock
/// digest with its knob word and this part's code fed in. Where the vector cannot take effect
/// (the part off, not an AMD host, no knob) it is the stock digest: key a tuned entry only by a
/// translation [`translate_amd_tuned`] made.
pub fn rules_for_amd_tuned(container: &[u8], knobs: AmdKnobs) -> [u8; 32] {
    match program_of(container) {
        Ok(program) => with_scope(program, knobs, || super::rules_for(container)),
        Err(_) => super::rules_for(container),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::{NEW_WORK_LDS_TRIM, with_new_work};
    use crate::native::{ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};
    use crate::{io, ir, resource, structure};

    const W32: AmdKnobs = AmdKnobs { declared_wave: Some(DeclaredWave::W32), split_joins: None, lds_floor_dwords: None };
    const W64: AmdKnobs = AmdKnobs { declared_wave: Some(DeclaredWave::W64), split_joins: None, lds_floor_dwords: None };
    /// The program hash the tests' scopes are bound to.
    const HASH: u64 = 0x7e57_0000_0000_b001;

    use super::test_host as host;

    #[test]
    fn the_word_round_trips_and_refuses_what_it_does_not_know() {
        let all = [None, Some(DeclaredWave::W32), Some(DeclaredWave::W64)];
        let splits = [None, Some(SplitJoins::PerLane), Some(SplitJoins::Widened)];
        for declared_wave in all {
            for split_joins in splits {
                for lds_floor_dwords in [None, Some(1), Some(640), Some(MAX_LDS_FLOOR_DWORDS)] {
                    let k = AmdKnobs { declared_wave, split_joins, lds_floor_dwords };
                    assert_eq!(k.word() & RESERVED_BITS, 0);
                    assert_eq!(AmdKnobs::from_word(k.word()), Ok(k), "{k:?}");
                }
            }
        }
        assert_eq!(AmdKnobs::default().word(), 0);
        assert!(AmdKnobs::from_word(0).unwrap().is_empty());
        for bad in [1 << 2, 1 << 5, 1 << 20, 1 << 31, 3, 3 << 3, (u32::from(MAX_LDS_FLOOR_DWORDS) + 1) << 6] {
            assert_eq!(AmdKnobs::from_word(bad), Err(Refusal::Reserved), "{bad:#x}");
        }
        // The word stays B1's 32 bits: `cmac-gpu`'s `VariantId` puts the replacement beside it.
        assert_eq!(W32.word(), 1);
        assert_eq!(W64.word(), 2);
    }

    /// Every knob is exact by construction or needs B3: here none is, so every one needs it.
    #[test]
    fn every_knob_needs_the_check_on_the_card() {
        for k in Knob::ALL {
            assert!(k.exact_by_construction() || k.needs_check(), "{k:?}");
            assert!(k.needs_check(), "{k:?}: B1 has no knob exact by construction");
            assert!(!k.why().is_empty());
        }
        assert_eq!(Knob::ALL.map(Knob::kind), [2, 1, 5]);
        let codes: Vec<u16> = Refusal::ALL.iter().map(|r| r.code()).collect();
        assert_eq!(codes, (1..=16).collect::<Vec<u16>>());
    }

    /// The scope is the program's alone, and only with the part on and an AMD host.
    #[test]
    fn the_scope_is_one_programs_and_only_with_the_part_on_an_amd_card() {
        for (amd, on) in [(true, true), (true, false), (false, true), (false, false)] {
            host(amd, on, || {
                let _h = by_hash::enter_hash(HASH);
                assert_eq!(current(), None, "no scope");
                with_scope(HASH, W32, || {
                    assert_eq!(current(), (amd && on).then_some(W32), "amd {amd} on {on}");
                    let _other = by_hash::enter_hash(HASH + 1);
                    assert_eq!(current(), None, "another program");
                });
                with_scope(HASH, AmdKnobs::default(), || assert_eq!(current(), None, "an empty vector"));
            });
        }
        // Another part does not turn it on.
        let was = TEST_AMD.replace(Some(true));
        with_new_work(NEW_WORK_LDS_TRIM, || with_scope(HASH, W32, || assert_eq!(scoped(HASH), None)));
        TEST_AMD.set(was);
    }

    #[test]
    fn a_vector_that_cannot_take_effect_is_refused_before_any_translation() {
        let widened = AmdKnobs { split_joins: Some(SplitJoins::Widened), ..AmdKnobs::default() };
        let per_lane = AmdKnobs { split_joins: Some(SplitJoins::PerLane), ..AmdKnobs::default() };
        assert_eq!(refused_before(&AmdKnobs::default(), true, true, true, true), Some(Refusal::Empty));
        assert_eq!(refused_before(&W32, false, true, true, true), Some(Refusal::PartOff));
        assert_eq!(refused_before(&W32, true, false, true, true), Some(Refusal::NotAmd));
        assert_eq!(refused_before(&W32, true, true, false, true), Some(Refusal::KeyNotRead));
        assert_eq!(refused_before(&W32, true, true, true, false), None);
        // The compiler crash: never widened on RDNA 4 or an AMD card of no known family.
        assert_eq!(refused_before(&widened, true, true, true, false), Some(Refusal::WidenedOnRdna4));
        assert_eq!(refused_before(&widened, true, true, true, true), None);
        assert_eq!(refused_before(&per_lane, true, true, true, false), None);
        // Through the API: told and counted, and nothing translated.
        TEST_NOTES.with(|n| *n.borrow_mut() = Some(Vec::new()));
        let before = counts();
        let r = host(false, true, || tuned_with(&[], W32, true)).unwrap_err();
        assert_eq!((r.refusal, r.error.is_none()), (Refusal::NotAmd, true));
        let r = host(true, true, || tuned_with(&[], W32, false)).unwrap_err();
        assert_eq!(r.refusal, Refusal::KeyNotRead);
        let r = host(true, true, || tuned_with(&[], W32, true)).unwrap_err();
        assert_eq!((r.refusal, r.error.is_some()), (Refusal::TranslationFailed, true));
        let notes = TEST_NOTES.with(|n| n.borrow_mut().take()).unwrap();
        assert_eq!(notes.len(), 3);
        assert!(notes.iter().all(|n| n.failed && n.knobs == 1));
        assert_eq!(notes[0].lanes(), [0, 0, 0, Refusal::NotAmd.code()]);
        let after = counts();
        assert!(after.refused[Refusal::NotAmd.code() as usize - 1] > before.refused[Refusal::NotAmd.code() as usize - 1]);
    }

    #[test]
    fn the_declared_wave_keeps_the_group_the_consoles() {
        let at = |w, compute, threads, declared, coherent| {
            OUTCOME.set(TuneOutcome::default());
            let wave = declared_wave(w, compute, threads, declared, coherent);
            (wave, OUTCOME.get())
        };
        let (wave, o) = at(DeclaredWave::W32, true, Some([64, 1, 1]), None, false);
        assert_eq!((wave, o.declared_wave, o.refusal), (Some(32), Applied::Done, None));
        let (wave, o) = at(DeclaredWave::W64, true, Some([8, 8, 1]), None, false);
        assert_eq!((wave, o.declared_wave, o.refusal), (None, Applied::Refused, Some(Refusal::FlatRow)));
        // 8x4: 32 threads, a flat row in waves of 32; 8x2 in waves of 32 is not whole waves.
        assert_eq!(at(DeclaredWave::W32, true, Some([8, 4, 1]), None, false).1.refusal, Some(Refusal::FlatRow));
        assert_eq!(at(DeclaredWave::W32, true, Some([8, 2, 1]), None, false).0, Some(32));
        assert_eq!(at(DeclaredWave::W32, true, Some([64, 1, 1]), Some(64), false), (Some(64), TuneOutcome {
            declared_wave: Applied::Refused,
            refusal: Some(Refusal::AlreadyDeclared),
            ..TuneOutcome::default()
        }));
        assert_eq!(at(DeclaredWave::W32, true, Some([64, 1, 1]), None, true).1.refusal, Some(Refusal::CoherentViews));
        assert_eq!(at(DeclaredWave::W32, false, None, None, false).1.refusal, Some(Refusal::NotCompute));
        assert_eq!(at(DeclaredWave::W32, false, Some([64, 1, 1]), None, false).1.refusal, Some(Refusal::NotCompute));
    }

    #[test]
    fn split_joins_are_done_only_where_they_change_the_choice() {
        for (choice, shape, stock, widen, changed) in [
            (SplitJoins::PerLane, true, true, false, true),
            (SplitJoins::PerLane, true, false, false, false),
            (SplitJoins::Widened, true, false, true, true),
            (SplitJoins::Widened, false, false, false, false),
            (SplitJoins::Widened, true, true, true, false),
        ] {
            OUTCOME.set(TuneOutcome::default());
            assert_eq!(split_joins(choice, shape, stock), widen, "{choice:?} {shape} {stock}");
            let want = if changed { Applied::Done } else { Applied::NotAsked };
            assert_eq!(OUTCOME.get().split_joins, want, "{choice:?} {shape} {stock}");
        }
    }

    /// `lds_floor` is refused where `own_barriers` is set, and wherever it is not plainly a pad.
    #[test]
    fn the_floor_only_pads_a_plain_declaration() {
        let at = |dwords, floor, uses, own, shrunk| {
            OUTCOME.set(TuneOutcome::default());
            let after = lds_floor(dwords, floor, uses, own, shrunk);
            let o = OUTCOME.get();
            (after, o.lds_floor, o.refusal, (o.lds_before, o.lds_after))
        };
        assert_eq!(at(128, 1024, true, false, false), (1024, Applied::Done, None, (128, 1024)));
        assert_eq!(at(128, 1024, true, true, false), (128, Applied::Refused, Some(Refusal::OwnBarriers), (128, 128)));
        assert_eq!(at(128, 1024, true, false, true).2, Some(Refusal::FullResShrank));
        assert_eq!(at(0, 1024, true, false, false).2, Some(Refusal::NoGroupMemory));
        assert_eq!(at(128, 1024, false, false, false).2, Some(Refusal::NoGroupMemory));
        assert_eq!(at(1024, 1024, true, false, false).2, Some(Refusal::NotAbove));
        assert_eq!(at(128, u16::MAX, true, false, false).0, u32::from(MAX_LDS_FLOOR_DWORDS));
        // A refusal sticks over a later form's success.
        OUTCOME.set(TuneOutcome::default());
        lds_floor(128, 1024, true, true, false);
        lds_floor(128, 1024, true, false, false);
        assert_eq!((OUTCOME.get().lds_floor, OUTCOME.get().refusal), (Applied::Refused, Some(Refusal::OwnBarriers)));
    }

    // ---- through the lowering: a synthetic program (the builder of `wave32_retry`'s tests) ----

    struct Sample {
        native: NativeProgram,
        p: ir::Program,
        st: structure::Structured,
        res: resource::Resources,
        io: io::Io,
    }

    /// A console wave64 compute program of 64 threads that reads no other lane: it stores its
    /// first vector register (with `lds`, after a group-memory round trip: `ds_write_b32` then
    /// `ds_read_b32` at its own address, one 512-byte granule declared) to a UAV.
    fn sample(lds: bool) -> Sample {
        const S_ENDPGM: u32 = 0xBF81_0000;
        let mut words = vec![
            // s_mov_b32 s5, 0
            0xBE80_0000 | 5 << 16 | 0x03 << 8 | 0x80,
            // s_load_dwordx4 s[8:11], s[4:5], 0
            0x3D << 26 | 0x02 << 18 | 8 << 6 | (4 >> 1),
            125 << 25,
        ];
        let mut stored = 0u32;
        if lds {
            // ds_write_b32 v0, v0; ds_read_b32 v1, v0
            words.extend([0x36 << 26 | 0x0d << 18, 0]);
            words.extend([0x36 << 26 | 0x36 << 18, 1 << 24]);
            stored = 1;
        }
        // buffer_store_dword v<stored>, off, s[8:11], 0
        words.extend([0x38 << 26 | 0x1C << 18, 0x80 << 24 | (8 >> 2) << 16 | stored << 8]);
        words.push(S_ENDPGM);
        let rsrc2 = 5 << 1 | u32::from(lds) << 15;
        let native = NativeProgram {
            stage: HwStage::Cs,
            wave64: true,
            vgprs: 8,
            layout: vec![
                RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            used: vec![UsedResource {
                kind: ResourceType::Uav,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 4,
                slot: 1,
            }],
            io: StageIo::Cs(ComputeIo { rsrc2, threads: [64, 1, 1] }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
        let io = io::raise(&p, &native).expect("io::raise");
        Sample { native, p, st, res, io }
    }

    fn empty_container() -> crate::dxbc::Container<'static> {
        crate::dxbc::Container { digest: [0; 16], version: (0, 0), size: 0, parts: Vec::new(), raw: &[] }
    }

    /// The sample lowered as program [`HASH`] on a 64-lane AMD host with the part on, with
    /// `knobs` in scope (or none): the translation, the wave size the lowering returned, what
    /// the knobs did.
    fn lowered(s: &Sample, knobs: Option<AmdKnobs>) -> (HostShader, Option<u32>, TuneOutcome) {
        host(true, true, || {
            crate::scope::with_cell(&lower::TEST_HOST_WAVE32, Some(false), || {
                let _h = by_hash::enter_hash(HASH);
                let was = OUTCOME.replace(TuneOutcome::default());
                let emit = || super::super::emit_program(&empty_container(), &s.native, &s.p, &s.st, &s.io, &s.res);
                let (shader, wave) = match knobs {
                    Some(k) => with_scope(HASH, k, emit),
                    None => emit(),
                }
                .expect("translates");
                (shader, wave, OUTCOME.replace(was))
            })
        })
    }

    fn validate(bytes: &[u8]) {
        let default = crate::emit::validator::Validator::default_path();
        match crate::emit::validator::Validator::load(default.as_deref()) {
            Ok(mut v) => v.validate(&mut bytes.to_vec()).expect("DXIL validation failed"),
            Err(err) => assert!(!(cfg!(windows) && default.is_some()), "dxil.dll at {default:?} did not load: {err}"),
        }
    }

    /// A program that declares no wave gets the one asked for in its DXIL alone: the lowering
    /// returns the stock wave size (so the forms are tried as for the stock program), and each
    /// translation passes the validator.
    #[test]
    fn the_declared_wave_changes_the_dxil_alone() {
        let s = sample(false);
        let (stock, stock_wave, o) = lowered(&s, None);
        assert_eq!((stock_wave, o), (None, TuneOutcome::default()), "an undeclared program");
        for knobs in [W32, W64] {
            let (tuned, wave, o) = lowered(&s, Some(knobs));
            assert_eq!(wave, stock_wave, "{knobs:?}: the forms see the stock wave");
            assert_eq!((o.declared_wave, o.refusal), (Applied::Done, None), "{knobs:?}");
            assert_ne!(tuned.dxil, stock.dxil, "{knobs:?}");
            assert_eq!((&tuned.user_data, &tuned.root_uavs), (&stock.user_data, &stock.root_uavs), "{knobs:?}: the same bindings");
            validate(&tuned.dxil);
        }
        validate(&stock.dxil);
        // Off (another program's scope), the translation is the stock one.
        let off = host(true, true, || {
            crate::scope::with_cell(&lower::TEST_HOST_WAVE32, Some(false), || {
                let _h = by_hash::enter_hash(HASH);
                with_scope(HASH + 1, W32, || super::super::emit_program(&empty_container(), &s.native, &s.p, &s.st, &s.io, &s.res))
            })
        });
        assert_eq!(off.unwrap().0.dxil, stock.dxil);
    }

    /// The floor pads the declaration of a program with group memory and moves nothing else; a
    /// program that declares its wave itself refuses the declared-wave knob.
    #[test]
    fn the_floor_pads_the_group_memory() {
        let s = sample(true);
        let (stock, stock_wave, _) = lowered(&s, None);
        assert_eq!(stock_wave, Some(64), "one console wave with group memory declares its wave");
        let floor = AmdKnobs { lds_floor_dwords: Some(1024), ..AmdKnobs::default() };
        let (tuned, wave, o) = lowered(&s, Some(floor));
        assert_eq!(wave, stock_wave);
        assert_eq!((o.lds_floor, o.refusal, o.lds_before, o.lds_after), (Applied::Done, None, 128, 1024));
        assert_ne!(tuned.dxil, stock.dxil);
        validate(&tuned.dxil);
        let (_, _, o) = lowered(&s, Some(W32));
        assert_eq!((o.declared_wave, o.refusal), (Applied::Refused, Some(Refusal::AlreadyDeclared)));
    }

    /// This file keys B alone: it is a new-work source, in B's digest, and in no other part's.
    #[test]
    fn this_file_keys_the_tuning_alone() {
        let me = include_str!("tune.rs");
        assert!(crate::new_work_sources().contains(&me));
        assert!(!crate::sources().contains(&me) && !crate::sibling_sources().contains(&me));
        let parts = crate::NewWorkPart::ALL.map(|p| *crate::new_work_code(p));
        assert!(parts[2] != parts[0] && parts[2] != parts[1]);
    }
}
// cmac-key:new-work-end
// cmac-key:sibling-end
