//! A stage remembers what it was last bound to in a list, and a bind works out only what changed
//! (`CMAC_NATIVE_KEEP`; 2026-12-28): the fifth part of the native path (`crate::nativefill`).
//!
//! A city frame binds some eighteen thousand stages, and most of them were bound a moment before in
//! the same list with nearly the same views: another object of the same kind, with constants of its
//! own. Each bind went the whole way again. The tables' words were worked out entry by entry, those
//! too that the stage never reads, put into the list's memory, and every view of a root argument
//! looked up by its bytes.
//!
//! Here each stage has a short plan, made with its pipeline ([`Layout`]): the entries of its tables
//! it reads, and what each is for (a word of its lists, a root argument). The list keeps beside it
//! what each entry said at the stage's last bind and what came of it (`crate::draw`'s `Memo`). A
//! bind goes through the plan, compares sixteen bytes an entry (`crate::tabletold::Line`), and works
//! out the entries that say something else. Its lists are written again only if a word of them
//! changed.
//!
//! What stands and for how long is what stood before, by the same counts:
//!
//! - A slot, a word, a texture made ready: while the list, its part, the views' heap and the counts
//!   of what was emptied are the same (`Counts`), the rule a standing list of a table is kept by.
//! - An address: while no answer has left the list's (`promoted::Kept::stands`), and only where the
//!   entry's two words say the view whole, the rule of `CMAC_PROMOTED_CONTENT_REPLAY`.
//! - An entry whose memory must be asked for at every use is worked out at every bind.
//!
//! A table that is kept from frame to frame has no lines told of it. It is known by its address and
//! the count of the title's writes into it, and its entries are read once a list. (Nine in ten
//! stages that read no list have such a table beside the others: without it `crate::nativedirect`
//! reached hardly any bind.)
//!
//! Where a stage meets a kept table and a filled one by turns at one place, what is remembered is of
//! the last one alone, and its entries are worked out at every change between the two (2026-12-29).
//! `crossed_kept` and `crossed_filled` in the log ([`Tally::crossed`]) say how many entries that
//! was that until then were taken for unchanged. (Read them without `check`, which writes other
//! lines of its own.)
//!
//! The switch: `1` does this; `check` finds everything so, binds the other way, and compares; `0`
//! leaves it. Unset, it is on with `CMAC_NATIVE` and off without.

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use cmac_shader::emit::{SLOT_TABLES, USER_TABLE_WORD};
use cmac_shader::{ResourceType, RootType};

use crate::nativefill::{Mode, mode_of, native};
use crate::pipeline::host::{Stage, TablePlan};

fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = mode_of(std::env::var("CMAC_NATIVE_KEEP").ok().as_deref(), native);
        tracing::info!(?mode, "native: a stage remembers what it was last bound to (CMAC_NATIVE_KEEP)");
        mode
    })
}

/// Whether stages are bound so now. (`CMAC_TURNS=boundanew` takes that away by turns.)
#[inline]
pub(crate) fn on() -> bool {
    mode() != Mode::Off && !crate::turns::on(crate::turns::Way::BoundAnew)
}

/// With `check`: what is found is compared, not bound.
#[inline]
pub(crate) fn checking() -> bool {
    mode() == Mode::Check
}

/// What an entry of a table is to a stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Of {
    /// The word at `at` of the stage's own lists; `alone`: its code takes the word as a slot alone.
    Word { at: u16, alone: bool },
    /// A table of one view at root parameter `param`; `place`: of its shift among the stage's
    /// shifts (0xFF: none).
    View { param: u32, place: u8 },
    /// The view at `place` of the stage's row of views, and the place of its shift.
    Bundled { place: u8, shift: u8 },
    /// `Stage::promoted_srvs[of]`, a root view at `param`.
    Raw { param: u32, of: u8 },
    /// `Stage::promoted_cbvs[of]`, a root view at `param`; `row`: its number among the stage's rows
    /// (0xFF: none).
    Constants { param: u32, of: u8, row: u8 },
}

impl Of {
    /// It is bound by its address: it stands while the list's answers for addresses do.
    #[inline]
    pub(crate) fn by_address(self) -> bool {
        matches!(self, Of::Raw { .. } | Of::Constants { .. })
    }
}

/// One entry of a table a stage reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Use {
    pub(crate) entry: u16,
    pub(crate) of: Of,
}

/// One view table of a stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Table {
    /// Its root parameter.
    pub(crate) slot: u8,
    /// Its place in the stage's `Plan::tables` (none: every view it has is bound by its address).
    pub(crate) plan: Option<u8>,
    /// Its entries in [`Layout::uses`].
    pub(crate) from: u16,
    pub(crate) to: u16,
    /// One of them is bound by its address; one is not.
    pub(crate) addresses: bool,
    pub(crate) views: bool,
    /// Its list in the stage's own words: where it begins and its length (0: none).
    pub(crate) word: u16,
    pub(crate) words: u16,
}

/// What a bind of a stage goes through.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    /// The stage's own number, from 1 on: where a list keeps what it was bound to.
    pub(crate) number: u32,
    pub(crate) tables: Box<[Table]>,
    pub(crate) uses: Box<[Use]>,
    /// The words of its lists together (0: its code reads none).
    pub(crate) words: u16,
    /// One of its entries is bound by its address.
    pub(crate) addresses: bool,
    /// Its other tables, of samplers, in `Plan::tables`.
    pub(crate) samplers: Box<[u8]>,
}

/// Why a bind of a stage with a plan went the other way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    /// No view heap, not the one with the staged views, or a table of another heap.
    Heap,
    /// A table the title bound none for.
    NotBound,
    /// A table nothing describes.
    NotTold,
    /// No free slots, no memory, no buffer of zeros.
    NoRoom,
}

const WHYS: usize = 4;

/// Stages with a plan, and those with none.
static LAID: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Makes the plans of a pipeline's stages.
pub(crate) fn lay(stages: &mut [Stage]) {
    if mode() == Mode::Off {
        return;
    }
    for stage in stages.iter_mut().filter(|s| s.plan.lists) {
        stage.kept = laid(stage).ok();
        LAID[usize::from(stage.kept.is_none())].fetch_add(1, Relaxed);
    }
}

/// `check`: a bind of `stage`, which has no plan, is counted by what in its program is in the way.
/// (Worked out again each time: for finding out, not for playing.)
pub(crate) fn why_never(stage: &Stage) {
    static BY: std::sync::Mutex<std::collections::BTreeMap<&'static str, u64>> = std::sync::Mutex::new(std::collections::BTreeMap::new());
    static ALL: AtomicU64 = AtomicU64::new(0);
    let Err(why) = laid(stage) else { return };
    let mut by = BY.lock().unwrap_or_else(|e| e.into_inner());
    *by.entry(why).or_default() += 1;
    let n = ALL.fetch_add(1, Relaxed) + 1;
    if n >= 1 << 12 && n.is_power_of_two() {
        tracing::info!(binds = n, ?by, "native keep: what in a program is in the way, by binds");
    }
}

fn laid(stage: &Stage) -> Result<Layout, &'static str> {
    let plan = &stage.plan;
    let t = stage.translated();
    let user = &t.host.user_data;
    let in_the_way = [
        (plan.memory, "memory by address"),
        (plan.structures || stage.heap_structures, "ray tracing"),
        (stage.gi.is_some() || user.iter().any(|u| u.root == RootType::Other(USER_TABLE_WORD)), "words of a list"),
        (stage.native.is_some(), "a native form"),
        (stage.inline.plan.is_some(), "an inline form"),
        (stage.promoted_uav_bundle.is_some(), "written views together"),
        (!t.host.half_views.is_empty(), "halves"),
    ];
    if let Some((_, why)) = in_the_way.into_iter().find(|(is, _)| *is) {
        return Err(why);
    }
    let reads_lists = stage.root_srvs.iter().any(|&(slot, _)| slot == SLOT_TABLES) || !stage.flat_tables.is_empty();
    let small = |n: usize| u8::try_from(n).ok().filter(|&n| n < u8::MAX).ok_or("too many views");
    // Every root argument of a view, by its table and entry.
    let mut bound: Vec<(u8, u32, Of)> = Vec::new();
    for &(slot, entry, param, place) in &stage.promoted_tables {
        bound.push((slot, entry, Of::View { param, place }));
    }
    for &(slot, entry, place, shift) in stage.promoted_bundle.iter().flat_map(|b| &b.views) {
        bound.push((slot, entry, Of::Bundled { place, shift }));
    }
    for (n, v) in stage.promoted_srvs.iter().enumerate() {
        bound.push((v.0, v.1, Of::Raw { param: v.2, of: small(n)? }));
    }
    for (n, v) in stage.promoted_cbvs.iter().enumerate() {
        bound.push((v.0, v.1, Of::Constants { param: v.2, of: small(n)?, row: v.3 }));
    }
    let mut samplers = Vec::new();
    let mut slots: Vec<(u8, Option<u8>)> = Vec::new();
    for (n, table) in plan.tables.iter().enumerate() {
        if of_samplers(table)? {
            samplers.push(small(n)?);
        } else {
            slots.push((table.slot, Some(small(n)?)));
        }
    }
    // (A table all of whose views are bound by their addresses is not among the plan's.)
    for &(slot, ..) in &bound {
        if !slots.iter().any(|s| s.0 == slot) {
            slots.push((slot, None));
        }
    }
    if slots.is_empty() {
        return Err("no view table");
    }
    let align = crate::draw::list_words_align();
    let (mut tables, mut uses, mut words) = (Vec::new(), Vec::new(), 0usize);
    for (slot, at) in slots {
        let table = at.map(|n| &plan.tables[usize::from(n)]);
        let own = || bound.iter().filter(|b| b.0 == slot);
        if table.is_none() && own().any(|b| !b.2.by_address()) {
            return Err("a slot of no list");
        }
        let from = uses.len();
        let mut list = (0, 0);
        if let Some(table) = table {
            if !reads_lists {
                each_has_its_own(&table.named, |entry| own().any(|b| b.1 == entry))?;
            } else {
                let start = words.next_multiple_of(align);
                let len = table.named.len().max(table.least as usize).max(1);
                list = (start, len);
                words = start + len;
                for (entry, _) in table.named.iter().enumerate().filter(|(_, kind)| kind.is_some()) {
                    let alone = table.every_slot || table.slot_bits.get(entry / 64).is_some_and(|w| w & 1 << (entry % 64) != 0);
                    uses.push((entry as u32, Of::Word { at: u16::try_from(start + entry).map_err(|_| "a long list")?, alone }));
                }
            }
        }
        uses.extend(own().map(|b| (b.1, b.2)));
        // (In the order the lines have, one entry's uses together.)
        uses[from..].sort_by_key(|u| u.0);
        let short = |n: usize| u16::try_from(n).map_err(|_| "a long list");
        tables.push(Table {
            slot,
            plan: at,
            from: short(from)?,
            to: short(uses.len())?,
            addresses: uses[from..].iter().any(|u| u.1.by_address()),
            views: uses[from..].iter().any(|u| !u.1.by_address()),
            word: short(list.0)?,
            words: short(list.1)?,
        });
    }
    let uses = uses
        .into_iter()
        .map(|(entry, of)| Ok(Use { entry: u16::try_from(entry).map_err(|_| "a far entry")?, of }))
        .collect::<Result<Box<[Use]>, &'static str>>()?;
    static NUMBER: AtomicU32 = AtomicU32::new(1);
    Ok(Layout {
        number: NUMBER.fetch_add(1, Relaxed).max(1),
        addresses: uses.iter().any(|u| u.of.by_address()),
        tables: tables.into(),
        uses,
        words: u16::try_from(words).map_err(|_| "a long list")?,
        samplers: samplers.into(),
    })
}

/// Whether a table is one of samplers alone; what is in the way of any other plan for it.
fn of_samplers(table: &TablePlan) -> Result<bool, &'static str> {
    let samplers = table.used.iter().filter(|u| u.kind == ResourceType::Sampler).count();
    if samplers != 0 {
        return if samplers == table.used.len() { Ok(true) } else { Err("samplers among views") };
    }
    if !table.indexed.is_empty() {
        return Err("an entry picked by a number");
    }
    if !(table.halves.is_empty() && table.half_dwords.is_empty()) {
        return Err("halves");
    }
    Ok(false)
}

/// Whether each of the entries `named` of a table has a root argument of its own (`own`) and is only
/// read: what a stage whose code reads no list needs.
fn each_has_its_own(named: &[Option<ResourceType>], own: impl Fn(u32) -> bool) -> Result<(), &'static str> {
    for (entry, kind) in named.iter().enumerate().filter_map(|(k, kind)| Some((k as u32, (*kind)?))) {
        match kind {
            ResourceType::Srv | ResourceType::Cbv if own(entry) => {}
            ResourceType::Uav => return Err("a view that is written"),
            _ => return Err("an entry with no argument"),
        }
    }
    Ok(())
}

/// Why what came of an entry holds for one bind alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unsure {
    /// No line tells of it, and it is bound by its address.
    NoLine,
    /// Its record may be another view's behind the same line.
    Record,
    /// Its memory is made ready at every use.
    Owed,
    /// Constants copied when they were asked for.
    Copied,
    /// A view of bytes made for the one use.
    Bytes,
    /// A buffer's address, or constants', that was not found for good.
    RawAddress,
    ConstantAddress,
    /// Its view ends with its resource.
    Ends,
}

const UNSURE: usize = 8;

/// What one bind did, by its entries.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Tally {
    /// As at the stage's last bind.
    pub(crate) same: u32,
    /// Another line, or none of a bind before.
    pub(crate) other: u32,
    /// Worked out because its answer holds for one bind alone.
    pub(crate) unsure: [u32; UNSURE],
    /// The stage was not among those the list remembered.
    pub(crate) new: bool,
    /// It was, but what was made ready was emptied since; or only its addresses are void.
    pub(crate) emptied: bool,
    pub(crate) moved: bool,
    /// Its lists were written.
    pub(crate) wrote: bool,
    /// Entries that would pass for unchanged, worked out because the answer remembered was found the
    /// other way, for a table bound in between: of a kept table that came back after a filled one
    /// told by its lines; and of one told by its lines, with the line of an earlier fill (or the
    /// entry named by neither), after a table read by its records, a kept one or a filled one no
    /// lines were told of. (Each is in `other` or in `unsure` as well, by what came of it.)
    pub(crate) crossed: [u32; 2],
}

impl Tally {
    /// An entry was worked out; whether it holds.
    #[inline]
    pub(crate) fn worked(&mut self, unsure: Option<Unsure>) -> bool {
        match unsure {
            None => self.other += 1,
            Some(why) => self.unsure[why as usize] += 1,
        }
        unsure.is_none()
    }
}

/// The counts of binds by their plan, ahead of those by [`Why`] and by [`Unsure`].
const PLANNED: usize = 9;
const COUNTED: usize = PLANNED + WHYS + UNSURE;
/// Binds a thread counts before it adds them to the run's.
const TOLD_EVERY: u32 = 1 << 12;

thread_local! {
    static COUNTS: [Cell<u32>; COUNTED] = const { [const { Cell::new(0) }; COUNTED] };
    static ASKED: Cell<u32> = const { Cell::new(0) };
}
static BINDS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// A stage with a plan was bound by it (`tally`), or not and why.
#[inline]
pub(crate) fn counted(not: Option<Why>, tally: Tally) {
    COUNTS.with(|c| {
        let add = |at: usize, n: u32| c[at].set(c[at].get().wrapping_add(n));
        match not {
            Some(why) => add(PLANNED + why as usize, 1),
            None => {
                add(0, 1);
                add(1, u32::from(tally.new));
                add(2, u32::from(tally.emptied));
                add(3, u32::from(tally.moved));
                add(4, u32::from(tally.wrote));
                add(5, tally.same);
                add(6, tally.other);
                add(7, tally.crossed[0]);
                add(8, tally.crossed[1]);
                for (k, n) in tally.unsure.into_iter().enumerate().filter(|(_, n)| *n != 0) {
                    add(PLANNED + WHYS + k, n);
                }
            }
        }
    });
    let asked = ASKED.get() + 1;
    ASKED.set(asked % TOLD_EVERY);
    if asked == TOLD_EVERY {
        add_up();
    }
}

#[cold]
fn add_up() {
    let mut now = [0; COUNTED];
    COUNTS.with(|c| {
        for ((c, sum), now) in c.iter().zip(&BINDS).zip(&mut now) {
            let n = u64::from(c.replace(0));
            *now = sum.fetch_add(n, Relaxed) + n;
        }
    });
    let [kept, new, emptied, moved, wrote, same, other, crossed_kept, crossed_filled, heap, not_bound, not_told, no_room, unsure @ ..] = now;
    let [no_line, record, owed, copied, bytes, raw_address, constant_address, ends]: [u64; UNSURE] = unsure;
    // (Told as the count of binds doubles.)
    let all = kept + heap + not_bound + not_told + no_room;
    let before = all.saturating_sub(u64::from(TOLD_EVERY));
    if before != 0 && all.leading_zeros() == before.leading_zeros() {
        return;
    }
    let [stages, others] = [0, 1].map(|k| LAID[k].load(Relaxed));
    tracing::info!(
        kept, new, emptied, moved, wrote, same, other, crossed_kept, crossed_filled, heap, not_bound, not_told, no_room, stages, others,
        "native keep: binds by what a stage remembered so far, their entries, and why others went the other way"
    );
    tracing::info!(
        no_line, record, owed, copied, bytes, raw_address, constant_address, ends,
        "native keep: entries worked out that hold for one bind alone, by why"
    );
    if checking() {
        let [written, unordered, no_copy, alias, cast, placed, moved, other]: [u64; AGAINS] = std::array::from_fn(|k| AGAIN[k].load(Relaxed));
        tracing::info!(written, unordered, no_copy, alias, cast, placed, moved, other, "native keep: views made ready again at every use, by why");
        let [words, views, bundled, raws, constants]: [[u64; 3]; 5] = std::array::from_fn(|k| std::array::from_fn(|n| KINDS[k][n].load(Relaxed)));
        tracing::info!(?words, ?views, ?bundled, ?raws, ?constants, "native keep: entries by kind, each as before, worked out, worked out for one bind");
        let [null, bytes, slot, moved, unnamed, unready, bytes_asked, record]: [u64; ROADS] = std::array::from_fn(|k| ROAD[k].load(Relaxed));
        tracing::info!(null, bytes, slot, moved, unnamed, unready, bytes_asked, record, "native keep: entries by the way their word was found");
        let [new, seen]: [u64; 2] = std::array::from_fn(|k| MET[k].load(Relaxed));
        tracing::info!(new, seen, "native keep: tables kept from frame to frame that a stage was not bound to a moment before, by whether it was earlier in the same list");
    }
}

static MET: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// `check`: the stage `of` is bound to the kept table at `table`, of `writes` writes, in `list`, and
/// was to another before.
#[cold]
pub(crate) fn met(list: u64, of: u32, table: u64, writes: u64) {
    type Seen = (u64, std::collections::HashSet<(u32, u64, u64)>);
    thread_local! {
        static SEEN: std::cell::RefCell<Seen> = std::cell::RefCell::default();
    }
    let new = SEEN.with_borrow_mut(|(last, seen)| {
        if std::mem::replace(last, list) != list {
            seen.clear();
        }
        seen.insert((of, table, writes))
    });
    MET[usize::from(!new)].fetch_add(1, Relaxed);
}

/// `check`: how the word of a line was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Road {
    /// It names nothing.
    Null,
    /// Its bytes' place, which the line says.
    Bytes,
    /// Its staged slot, which the line says.
    Slot,
    /// Asked, for a slot moved since the fill;
    Moved,
    /// for the list names that slot for the first time;
    Unnamed,
    /// for its memory is to be made ready;
    Unready,
    /// of a line of bytes, for a use that takes a slot alone;
    BytesAsked,
    /// and of a line that says only its record.
    Record,
}

const ROADS: usize = 8;
static ROAD: [AtomicU64; ROADS] = [const { AtomicU64::new(0) }; ROADS];

#[cold]
pub(crate) fn by_road(road: Road) {
    ROAD[road as usize].fetch_add(1, Relaxed);
}

/// `check`: entries by what they are to their stage (words, views, bundled ones, raw addresses,
/// constants), and whether they were as before, worked out for good, or for the one bind.
static KINDS: [[AtomicU64; 3]; 5] = [const { [const { AtomicU64::new(0) }; 3] }; 5];

#[cold]
pub(crate) fn of_kind(of: Of, came: usize) {
    let kind = match of {
        Of::Word { .. } => 0,
        Of::View { .. } => 1,
        Of::Bundled { .. } => 2,
        Of::Raw { .. } => 3,
        Of::Constants { .. } => 4,
    };
    KINDS[kind][came].fetch_add(1, Relaxed);
}

/// `check`: why a view's memory is made ready again at its next use (`crate::draw`'s `readable`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Again {
    /// A buffer a shader may write.
    Written,
    /// A texture seen through a view that writes.
    Unordered,
    /// A texture with no host copy.
    NoCopy,
    /// One whose texels are another's, copied before the read.
    Alias,
    /// Another format's texture under it.
    Cast,
    /// A placed one of no staged view that kept what it is.
    Placed,
    /// One the list moves for its reads.
    Moved,
    Other,
}

const AGAINS: usize = 8;
static AGAIN: [AtomicU64; AGAINS] = [const { AtomicU64::new(0) }; AGAINS];

/// `what`: the view, said for the last reason as its count doubles.
#[cold]
pub(crate) fn asked_again(why: Again, what: impl FnOnce() -> String) {
    let n = AGAIN[why as usize].fetch_add(1, Relaxed) + 1;
    if why == Again::Other && n >= 1 << 10 && n.is_power_of_two() {
        tracing::info!(n, view = what(), "native keep: a view made ready again at every use, for no reason that has a name");
    }
}

/// Of `check`: what was compared, and what of it was another than the other way's.
static COMPARED: AtomicU64 = AtomicU64::new(0);
static OTHER: AtomicU64 = AtomicU64::new(0);
static ELSEWHERE: AtomicU64 = AtomicU64::new(0);

/// `check`: of a bind of the program `hash`, `all` arguments and words were compared, of which
/// `other` are not what the other way has; `what`: the first of them, said three times a program (one
/// program has them by the thousand, and hides the others). `elsewhere`: the same view, at a slot the
/// other way did not find it at.
pub(crate) fn compared(hash: &str, all: usize, (other, elsewhere): (usize, usize), what: impl FnOnce() -> String) {
    let before = COMPARED.fetch_add(all as u64, Relaxed);
    if elsewhere != 0 {
        ELSEWHERE.fetch_add(elsewhere as u64, Relaxed);
    }
    if other != 0 {
        OTHER.fetch_add(other as u64, Relaxed);
        static SAID: std::sync::Mutex<std::collections::BTreeMap<String, u32>> = std::sync::Mutex::new(std::collections::BTreeMap::new());
        let (programs, times) = {
            let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
            let times = said.entry(hash.to_owned()).or_default();
            *times += 1;
            let times = *times;
            (said.len(), times)
        };
        if times <= 3 && programs <= 40 {
            tracing::warn!(hash, all, other, programs, first = what(), "native keep: a stage remembers something else than it is bound to (three of each program are said)");
        }
    }
    let now = before + all as u64;
    if before == 0 || now.leading_zeros() != before.leading_zeros() {
        let [other, elsewhere] = [&OTHER, &ELSEWHERE].map(|n| n.load(Relaxed));
        tracing::info!(compared = now, other, elsewhere, "native keep: arguments and words compared so far");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stage that reads no list needs a root argument for every entry it names, each only read.
    #[test]
    fn every_entry_named_needs_an_argument() {
        use ResourceType::{Cbv, Srv, Uav};
        let named = [Some(Srv), None, Some(Cbv)];
        let own = |named: &[_], bound: &[u32]| each_has_its_own(named, |k| bound.contains(&k));
        assert_eq!(own(&named, &[0, 2]), Ok(()));
        assert_eq!(own(&named, &[0]), Err("an entry with no argument"));
        assert_eq!(own(&[Some(Uav)], &[0]), Err("a view that is written"));
        assert_eq!(own(&[], &[]), Ok(()));
    }

    /// Each reason has a place of its own among the counts.
    #[test]
    fn each_reason_has_its_count() {
        let whys = [Why::Heap, Why::NotBound, Why::NotTold, Why::NoRoom];
        assert_eq!(whys.map(|w| w as usize), std::array::from_fn::<_, WHYS, _>(|k| k));
        use Unsure::*;
        let unsure = [NoLine, Record, Owed, Copied, Bytes, RawAddress, ConstantAddress, Ends];
        assert_eq!(unsure.map(|w| w as usize), std::array::from_fn::<_, UNSURE, _>(|k| k));
        let again = [Again::Written, Again::Unordered, Again::NoCopy, Again::Alias, Again::Cast, Again::Placed, Again::Moved, Again::Other];
        assert_eq!(again.map(|w| w as usize), std::array::from_fn::<_, AGAINS, _>(|k| k));
    }

    /// An entry that holds is not worked out again; one that does not is counted by why.
    #[test]
    fn a_tally_says_what_holds() {
        let mut tally = Tally::default();
        assert!(tally.worked(None));
        assert!(!tally.worked(Some(Unsure::Copied)) && !tally.worked(Some(Unsure::Copied)));
        assert_eq!((tally.other, tally.unsure[Unsure::Copied as usize]), (1, 2));
        assert_eq!(tally.unsure.iter().sum::<u32>(), 2);
    }

    /// The entries worked out for a table of the other kind have counts apart from the reasons'.
    #[test]
    fn what_crossed_is_counted_apart() {
        let now = || COUNTS.with(|c| c.each_ref().map(Cell::get));
        let before = now();
        counted(None, Tally { crossed: [2, 3], ..Tally::default() });
        counted(Some(Why::Heap), Tally { crossed: [9, 9], ..Tally::default() });
        let after = now();
        let more: Vec<(usize, u32)> = (0..COUNTED).map(|k| (k, after[k] - before[k])).filter(|m| m.1 != 0).collect();
        assert_eq!(more, [(0, 1), (7, 2), (8, 3), (PLANNED, 1)], "a bind that went the other way counts none");
    }

    /// Only a view bound by its address stands while the answers for addresses do.
    #[test]
    fn what_is_bound_by_its_address() {
        assert!(Of::Raw { param: 1, of: 0 }.by_address() && Of::Constants { param: 1, of: 0, row: 0xFF }.by_address());
        let slots = [Of::Word { at: 0, alone: false }, Of::View { param: 1, place: 0xFF }, Of::Bundled { place: 0, shift: 0xFF }];
        assert!(slots.iter().all(|of| !of.by_address()));
    }
}
