//! Barriers of the title's held back until the next command, so that barrier calls that follow one
//! another become one, and waits made as narrow as what they wait for. Both switches are on
//! unless `0`:
//!
//! - `CMAC_DEEP_BARRIERS`: the title's barrier calls are held and joined ([`Holder::title`]); a
//!   compute shader's writes are given to the next dispatch first and to the graphics shaders when
//!   something that is no dispatch follows ([`narrow_for_dispatch`]); a texture that leaves a
//!   target's layout waits for the target's writes alone ([`narrow_before`]); a copy of buffers
//!   waits for what can use a buffer ([`Wait::BufferCopyBefore`]).
//! - `CMAC_COPY_BATCH_BARRIERS`: the wait after a copy on the card is held, and with the wait
//!   before the next copy becomes one wait of copies on copies ([`Holder::copy_before`]).
//!
//! From LARP More Better v0.8.1 (larp-more-better/larp-more-better, 82a3657, GPL-3.0-or-later),
//! `crates/larp-gpu/src/barriers.rs` (`PendingBarriers`, `flush`, `flush_for_dispatch`,
//! `narrow_sync_after_for_dispatch`, `refine_textures`, `can_collapse_copy_wait`), where both are
//! off unless asked for (`LARP_DEEP_BARRIERS`, `LARP_COPY_BATCH_BARRIERS`); 2026-12-22.
//!
//! **What records what is held.** More Better calls its `flush` by hand ahead of every command,
//! some sixty places. Here the list itself does it: a host list's D3D12 list is reached through
//! [`crate::rec::Rec`] alone, and every way to it but two records what is held first
//! ([`Holder::before_command`]). The two are for state no barrier matters to (`Rec::quiet`) and
//! for the list's reset, close and submission (`Rec::raw`, with the close recording what is held
//! ahead of it, `Rec::closing`). So no command can come between a barrier and its place, whoever
//! records it. A pointer taken from the list earlier passes this by, so only what the title itself
//! calls may hold (its barrier calls, the end of a copy on the card): no such pointer outlives one
//! call of the title's, and what our own passes ask for is recorded at once ([`Hold::No`]).
//!
//! **What may be joined.** The barriers of one call have no order among themselves, those of two
//! calls do. More Better joins whenever no texture is named twice. Here a call is joined only if
//! each pair of a held and a new barrier orders by one of the two alone what both ordered in turn
//! ([`joins`]); else what is held is recorded first, as before.
//!
//! Not taken over: More Better drops a barrier between two reads in one layout. A later stage may
//! then never have been told to wait for the texture's writer.

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock};

use super::*;

const SYNC_NON_PIXEL_SHADING: u32 = 0x2000;
const SYNC_POSTBUILD_INFO: u32 = 0x4000;
const SYNC_BUILD_STRUCTURE: u32 = 0x80_0000;
const SYNC_COPY_STRUCTURE: u32 = 0x100_0000;
const ACCESS_VERTEX_BUFFER: u32 = 0x1;
const ACCESS_INDEX_BUFFER: u32 = 0x4;
const ACCESS_STRUCTURE_READ: u32 = 0x4000;
const ACCESS_STRUCTURE_WRITE: u32 = 0x8000;

/// Every shader stage, named one by one or together.
const SYNC_SHADING: u32 = SYNC_VERTEX_SHADING
    | SYNC_PIXEL_SHADING
    | SYNC_COMPUTE_SHADING
    | SYNC_RAYTRACING
    | SYNC_ALL_SHADING
    | SYNC_NON_PIXEL_SHADING;
/// Those of them that name the compute stage.
const SYNC_WITH_COMPUTE: u32 = SYNC_COMPUTE_SHADING | SYNC_ALL_SHADING | SYNC_NON_PIXEL_SHADING;
/// What a compute shader does with memory.
const ACCESS_COMPUTE: u32 =
    ACCESS_CONSTANT_BUFFER | ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE;

/// Whatever can use a buffer: all but the target, depth and resolve stages.
const BUFFER_SYNC: u32 = SYNC_INDEX_INPUT
    | SYNC_ALL_SHADING
    | SYNC_COPY
    | SYNC_EXECUTE_INDIRECT
    | SYNC_CLEAR_UAV
    | SYNC_POSTBUILD_INFO
    | SYNC_BUILD_STRUCTURE
    | SYNC_COPY_STRUCTURE;
const BUFFER_ACCESS: u32 = ACCESS_VERTEX_BUFFER
    | ACCESS_CONSTANT_BUFFER
    | ACCESS_INDEX_BUFFER
    | ACCESS_UNORDERED_ACCESS
    | ACCESS_SHADER_RESOURCE
    | ACCESS_INDIRECT_ARGUMENT
    | ACCESS_COPY_DEST
    | ACCESS_COPY_SOURCE
    | ACCESS_STRUCTURE_READ
    | ACCESS_STRUCTURE_WRITE;
const COPIES: u32 = ACCESS_COPY_SOURCE | ACCESS_COPY_DEST;

/// Before a copy of buffers ([`Wait::BufferCopyBefore`]) and after it ([`Wait::BufferCopyAfter`]).
pub(super) const BUFFERS_BEFORE: Global = Global {
    sync: [BUFFER_SYNC, SYNC_COPY],
    access: [BUFFER_ACCESS, COPIES],
};
pub(super) const BUFFERS_AFTER: Global = Global {
    sync: [SYNC_COPY, BUFFER_SYNC],
    access: [COPIES, BUFFER_ACCESS],
};
/// Between two copies: the wait after the first and the one before the second in one.
const COPY_ON_COPY: Global = Global {
    sync: [SYNC_COPY, SYNC_COPY],
    access: [COPIES, COPIES],
};

/// `D3D12_TEXTURE_BARRIER_FLAG_DISCARD`.
const DISCARD: u32 = 1;

/// The most barriers held: past it what is held is recorded (each new one is looked at beside each
/// held one).
const MOST_HELD: usize = 96;

/// Something is held that every command must find recorded.
const HELD: u8 = 1;
/// The graphics shaders are owed what compute shaders wrote ([`Held::owed`]): a dispatch need not
/// find it recorded.
const OWED: u8 = 2;

// Lane idle2-rtbar (2026-12-23): marks of what the list recorded last, kept on AMD cards alone
// ([`track`]); the first command, or barrier, ends them ([`Holder::marks_end`]). With none set
// (any other card) the holder does what it did before.
/// A ray-tracing build call's builds were the last commands (`crate::rt`, M-RT1 of the idle-2 plan).
const RT_TAIL: u8 = 4;
/// The global unordered access barrier that ends such a call is held, not recorded
/// (`CMAC_AMD_RT_JOIN_CALLS`, [`Holder::rt_end`]): due ahead of every command, dispatches too.
const RT_BARRIER: u8 = 8;
/// A copy on the card and the wait after it were the last ([`Holder::copy_run_end`]).
const COPY_LAST: u8 = 16;
/// One of the counted barrier calls was the last ([`Holder::barrier_call`]).
const BARRIER_LAST: u8 = 32;
/// The wait before the coming copy and the held wait after the copy before it are both left out
/// (`CMAC_AMD_COPY_RUNS`, [`Holder::copy_run_at`]).
const COPY_DROP: u8 = 64;
/// All the marks.
const MARKS: u8 = RT_TAIL | RT_BARRIER | COPY_LAST | BARRIER_LAST | COPY_DROP;
/// What a command must find recorded, or ended, outside a dispatch.
const DUE: u8 = HELD | OWED | MARKS;

/// Whether the marks are kept: on an AMD card (read once; after the host device is made where it
/// is, else the first card's maker, `crate::hwinfo::amd_card`).
pub(crate) fn track() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(crate::hwinfo::amd_card)
}

/// The switches' value: on; `0|off|false|no` turn it off and leave the path of before.
fn on(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "no"
        )
    })
}

/// `CMAC_DEEP_BARRIERS`: on unless `0`.
pub(crate) fn deep() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = on(std::env::var("CMAC_DEEP_BARRIERS").ok().as_deref());
        tracing::info!(on, "perf: the title's barrier calls held and joined, their waits narrowed (CMAC_DEEP_BARRIERS)");
        on
    })
}

/// `CMAC_COPY_BATCH_BARRIERS`: on unless `0`.
pub(super) fn copies() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = on(std::env::var("CMAC_COPY_BATCH_BARRIERS").ok().as_deref());
        tracing::info!(on, "perf: one wait between copies on the card that follow one another (CMAC_COPY_BATCH_BARRIERS)");
        on
    })
}

/// Whether a barrier call may be held: the title's own may, what a pass of ours asks for may not
/// (it may have the list's pointer in hand already; the module's notes).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hold {
    Yes,
    No,
}

/// Since the last line: the title's barrier calls held, those of them that joined others, the
/// waits narrowed to a dispatch, and the pairs of copy waits made one.
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
const CALLS: usize = 0;
const JOINED: usize = 1;
const NARROWED: usize = 2;
const COPY_PAIRS: usize = 3;

fn count(what: usize, n: usize) {
    COUNTS[what].fetch_add(n as u64, Relaxed);
}

/// Once a second: what both switches did per frame.
pub(crate) fn line(frames: f64) {
    if !deep() && !copies() {
        return;
    }
    let [calls, joined, narrowed, pairs] =
        [0, 1, 2, 3].map(|i| COUNTS[i].swap(0, Relaxed) as f64 / frames.max(1.0));
    tracing::debug!(
        "barriers held per frame: {calls:.1} calls of the title's, {joined:.1} of them joined to the call before, \
         {narrowed:.1} waits narrowed to a dispatch (CMAC_DEEP_BARRIERS), {pairs:.1} pairs of copy waits made one \
         (CMAC_COPY_BATCH_BARRIERS)"
    );
}

/// What a host list holds back ([`Holder`]).
#[derive(Default)]
struct Held {
    globals: Vec<Global>,
    /// (Their textures are held by the list, `HostList::stated`, until it is reset.)
    textures: Vec<Texture>,
    /// The wait after a copy on the card.
    copy_after: Option<Wait>,
    /// The accesses the graphics shaders are owed behind compute shaders' unordered writes that a
    /// barrier was narrowed for ([`narrow_for_dispatch`]).
    owed: Option<u32>,
    /// A wait before a copy was recorded, and the wait after that copy is to come: of a copy
    /// without it nothing says that earlier work was waited for.
    begun: bool,
    /// The wait after an earlier copy that a wait of copies on copies stands for: the next wait
    /// after a copy is no narrower.
    carried: Option<Wait>,
    /// The list is of the direct kind: a compute list knows no graphics stages.
    direct: bool,
    /// What the ray-tracing calls since the last barrier wrote ([`Holder::rt_end`]).
    rt: RtCarry,
    /// The run of copies on the card the last copy is of ([`Holder::copy_run_at`]).
    run: Run,
}

// SAFETY: the textures' pointers are borrowed from host copies the list keeps
// (`HostList::stated`), and are only handed on to D3D12.
unsafe impl Send for Held {}

/// The barriers a host list holds back until its next command (`crate::rec::Rec`). A list is
/// recorded by one thread at a time, as D3D12 asks; the lock is for the compiler.
pub(crate) struct Holder {
    /// [`HELD`] and [`OWED`].
    state: AtomicU8,
    /// Those of the two a command must find recorded: both, or in a dispatch
    /// ([`Holder::dispatching`]) the first alone (the marks always).
    due: AtomicU8,
    held: Mutex<Held>,
    /// What ended [`RT_TAIL`] first since the last ray-tracing call read it ([`By`] as a number;
    /// 0 none).
    rt_by: AtomicU8,
}

impl Default for Holder {
    fn default() -> Self {
        Self {
            state: AtomicU8::new(0),
            due: AtomicU8::new(DUE),
            held: Mutex::default(),
            rt_by: AtomicU8::new(0),
        }
    }
}

/// A dispatch is being recorded: what it records need not find recorded what is owed to the
/// graphics shaders alone. Until it is dropped.
pub(crate) struct Dispatching<'a>(&'a Holder);

impl Drop for Dispatching<'_> {
    fn drop(&mut self) {
        self.0.due.store(DUE, Relaxed);
    }
}

impl Holder {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Ahead of a command: what is held is recorded into the list, `list7`.
    #[inline(always)]
    pub(crate) fn before_command(&self, list7: &ID3D12GraphicsCommandList7) {
        if self.state.load(Relaxed) & self.due.load(Relaxed) != 0 {
            self.command_due(list7);
        }
    }

    /// [`Holder::before_command`] with something due: the marks end (a command), then what is held
    /// is recorded as before.
    #[cold]
    fn command_due(&self, list7: &ID3D12GraphicsCommandList7) {
        if self.state.load(Relaxed) & MARKS != 0 {
            self.marks_end(list7, By::Command);
            self.state.fetch_and(!BARRIER_LAST, Relaxed);
        }
        if self.state.load(Relaxed) & self.due.load(Relaxed) != 0 {
            self.flush(list7);
        }
    }

    /// Ahead of a barrier, a draw through the newer interface, or the list's close: all that is
    /// held is recorded, a dispatch or not.
    #[inline(always)]
    pub(crate) fn before_all(&self, list7: &ID3D12GraphicsCommandList7) {
        if self.state.load(Relaxed) != 0 {
            self.all_due(list7);
        }
    }

    /// [`Holder::before_all`] with something held or marked: the marks end (a barrier, a draw
    /// through the newer interface or the close; a barrier call does not end [`BARRIER_LAST`]),
    /// then all that is held is recorded as before.
    #[cold]
    fn all_due(&self, list7: &ID3D12GraphicsCommandList7) {
        if self.state.load(Relaxed) & MARKS & !BARRIER_LAST != 0 {
            self.marks_end(list7, By::Barrier);
        }
        if self.state.load(Relaxed) & (HELD | OWED) != 0 {
            self.flush(list7);
        }
    }

    /// The list was opened: nothing is held.
    pub(crate) fn opened(&self) {
        self.state.store(0, Relaxed);
        self.due.store(DUE, Relaxed);
        self.rt_by.store(0, Relaxed);
        let mut held = self.held();
        held.rt = RtCarry::default();
        held.run.end();
        held.globals.clear();
        held.textures.clear();
        held.copy_after = None;
        held.owed = None;
        held.begun = false;
        held.carried = None;
    }

    /// A title recording ends in the list and another may follow in it (`CMAC_CARRIERS`): all that
    /// is held is recorded, what the graphics shaders are owed too, and a wait after a copy that
    /// one of copies on copies stands for, should that copy's end not have come. Then the holder is
    /// as [`Holder::opened`] leaves it.
    pub(crate) fn parted(&self, list7: &ID3D12GraphicsCommandList7) {
        self.before_all(list7);
        let mut held = self.held();
        held.begun = false;
        let carried = held.carried.take();
        drop(held);
        if let Some(wait) = carried {
            self.barrier_call();
            record(list7, &[wait.global()], &[]);
        }
        self.due.store(DUE, Relaxed);
    }

    #[cold]
    fn flush(&self, list7: &ID3D12GraphicsCommandList7) {
        let mut held = self.held();
        // (The marks stay: they were ended, where they are, before this.)
        self.state.fetch_and(!(HELD | OWED), Relaxed);
        held.settle();
        if let Some(owed) = held.owed.take() {
            held.globals.push(graphics(owed));
        }
        if held.record(list7) {
            drop(held);
            self.barrier_call();
        }
    }

    /// A dispatch is about to be recorded, with all that belongs to it: what is held is recorded
    /// with its waits narrowed to it ([`narrow_for_dispatch`]), and what the graphics shaders are
    /// owed waits for the first command that is none of the dispatch's.
    pub(crate) fn dispatching(&self, list7: &ID3D12GraphicsCommandList7) -> Dispatching<'_> {
        if self.state.load(Relaxed) & MARKS != 0 {
            self.marks_end(list7, By::Dispatch);
            self.state.fetch_and(!BARRIER_LAST, Relaxed);
        }
        if self.state.load(Relaxed) & HELD != 0 {
            self.flush_for_dispatch(list7);
        }
        self.due.store(HELD | MARKS, Relaxed);
        Dispatching(self)
    }

    #[cold]
    fn flush_for_dispatch(&self, list7: &ID3D12GraphicsCommandList7) {
        let mut held = self.held();
        let owed = if held.direct && deep() {
            let held = &mut *held;
            let (n, owed) = narrow_for_dispatch(&mut held.globals, &mut held.textures);
            count(NARROWED, n);
            owed
        } else {
            None
        };
        held.settle();
        held.owed = both(held.owed, owed);
        // (The marks were ended before this.)
        self.state.fetch_and(!(HELD | OWED), Relaxed);
        if held.owed.is_some() {
            self.state.fetch_or(OWED, Relaxed);
        }
        if held.record(list7) {
            drop(held);
            self.barrier_call();
        }
    }

    /// A barrier call of the title's: held, or recorded at once where one of its barriers may not
    /// share a call with others ([`alone`]). `direct`: the list is of the direct kind.
    pub(super) fn title(
        &self,
        list7: &ID3D12GraphicsCommandList7,
        direct: bool,
        globals: &[Global],
        textures: &mut [Texture],
    ) {
        narrow_before(textures);
        if self.state.load(Relaxed) & MARKS & !BARRIER_LAST != 0 {
            self.marks_end(list7, By::TitleBarrier);
        }
        if globals.iter().any(|&g| has_split(g)) || textures.iter().any(alone) {
            self.before_all(list7);
            self.barrier_call();
            return record(list7, globals, textures);
        }
        count(CALLS, 1);
        if self.state.load(Relaxed) & (HELD | OWED) != 0 {
            if self.held().takes(globals, textures) {
                count(JOINED, usize::from(self.state.load(Relaxed) & HELD != 0));
            } else {
                self.flush(list7);
            }
        }
        let mut held = self.held();
        held.direct = direct;
        held.globals.extend_from_slice(globals);
        held.textures.extend_from_slice(textures);
        self.state.fetch_or(HELD, Relaxed);
    }

    /// The wait `wait` before a copy on the card, whose wait after it is sure to come. With the
    /// wait after another copy held and nothing else, one wait of copies on copies is recorded for
    /// both: all earlier work was waited for before that copy, and nothing came since.
    pub(super) fn copy_before(&self, list7: &ID3D12GraphicsCommandList7, wait: Wait) {
        // (`CMAC_AMD_COPY_RUNS`: this copy and those of the run before it touch none of one
        // another's bytes and nothing came between, [`Holder::copy_run_at`].)
        let dropped = self.state.load(Relaxed) & COPY_DROP != 0;
        if self.state.load(Relaxed) & MARKS & !BARRIER_LAST != 0 {
            self.marks_end(list7, By::CopyWait);
        }
        let mut held = self.held();
        held.begun = true;
        // (The wait before the run's first copy covers this one's only where it was as wide:
        // the same pairs the copies' waits may make one, [`collapses`]; review of 2026-12-23.)
        if dropped
            && self.state.load(Relaxed) & (HELD | OWED) == HELD
            && held.copy_after.is_some_and(|after| collapses(after, wait))
            && held.only_copy()
        {
            // Neither wait: all earlier work was waited for before the run's first copy, and no
            // copy of the run reads or writes bytes another one writes.
            held.carried = held.copy_after.take();
            self.state.fetch_and(!HELD, Relaxed);
            drop(held);
            super::tally::copy_pair_dropped();
            return;
        }
        if copies()
            && self.state.load(Relaxed) & (HELD | OWED) == HELD
            && held.copy_after.is_some_and(|after| collapses(after, wait))
            && held.only_copy()
        {
            held.carried = held.copy_after.take();
            self.state.fetch_and(!HELD, Relaxed);
            drop(held);
            count(COPY_PAIRS, 1);
            super::tally::paired();
            super::tally::recorded(&COPY_ON_COPY);
            self.barrier_call();
            return record(list7, &[COPY_ON_COPY], &[]);
        }
        held.carried = None;
        drop(held);
        self.before_all(list7);
        super::tally::recorded(&wait.global());
        self.barrier_call();
        record(list7, &[wait.global()], &[]);
    }

    /// The wait `wait` after a copy on the card: held if the wait before the copy was asked for
    /// ([`Holder::copy_before`]), else recorded.
    pub(super) fn copy_after(&self, list7: &ID3D12GraphicsCommandList7, wait: Wait) {
        self.before_all(list7);
        let mut held = self.held();
        let wait = if held.carried.take() == Some(Wait::CopyAfter) {
            Wait::CopyAfter
        } else {
            wait
        };
        if !std::mem::take(&mut held.begun) {
            drop(held);
            super::tally::recorded(&wait.global());
            self.barrier_call();
            return record(list7, &[wait.global()], &[]);
        }
        held.copy_after = Some(wait);
        self.state.fetch_or(HELD, Relaxed);
    }
}

/// What ended a ray-tracing call's [`RT_TAIL`] (the black box's "broken by"; M-RT1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum By {
    /// A command through the list (a draw, a dispatch of ours, a copy, a query, a legacy barrier).
    Command = 1,
    /// A barrier through the newer interface, ours or the title's recorded at once, or the close.
    Barrier = 2,
    /// A barrier call of the title's (`crate::barriers::title_groups`, the legacy entry).
    TitleBarrier = 3,
    /// A dispatch of the title's.
    Dispatch = 4,
    /// A wait of the layer's before a copy on the card.
    CopyWait = 5,
    /// The next call's own uploads of its inputs (`crate::rt`, set there).
    Refresh = 6,
}

/// The kinds of [`By`], in order (for the counts).
pub(crate) const BY_KINDS: usize = 6;

impl By {
    fn of(n: u8) -> Option<By> {
        Some(match n {
            1 => By::Command,
            2 => By::Barrier,
            3 => By::TitleBarrier,
            4 => By::Dispatch,
            5 => By::CopyWait,
            6 => By::Refresh,
            _ => return None,
        })
    }
}

/// What a ray-tracing call finds behind it on its list ([`Holder::rt_entry`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RtEntry {
    /// The first on the list since it was opened, or since the last call's builds were read.
    Fresh,
    /// The last commands were another call's builds: nothing was recorded between.
    Adjacent,
    /// Something came between the last call's builds and this call.
    Broken(By),
}

/// The byte ranges the ray-tracing calls since the last barrier wrote (and read as scratch):
/// structures (`dest`), scratch, and the positions pool's ranges (offsets in the pool); and the
/// vertex and index ranges their builds read (`read`, review of 2026-12-23).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RtCarry {
    pub(crate) dest: Vec<(u64, u64)>,
    pub(crate) scratch: Vec<(u64, u64)>,
    pub(crate) pool: Vec<(u64, u64)>,
    pub(crate) read: Vec<(u64, u64)>,
}

/// The most ranges carried: past it, a call is not joined (each new range is looked at beside each).
pub(crate) const RT_CARRY_MOST: usize = 512;

fn overlaps((a0, a1): (u64, u64), (b0, b1): (u64, u64)) -> bool {
    a0 < b1 && b0 < a1
}

impl RtCarry {
    /// Whether a call writing `next` may follow these with no barrier between: no structure or
    /// scratch range of one meets a structure or scratch range of the other, and no pool range
    /// meets one of the other's. (The pool's copies are written before the builds, so a call that
    /// writes a range again in place must find the barrier: D3D12 orders two writes of the same
    /// bytes only by one.) Nor does a structure or scratch range of one meet a range the other
    /// reads (a write after a read, or a read after a write, of the same bytes).
    pub(crate) fn disjoint(&self, next: &RtCarry) -> bool {
        let built = |c: &RtCarry| c.dest.iter().chain(&c.scratch).copied().collect::<Vec<_>>();
        let (ours, theirs) = (built(self), built(next));
        let apart = |a: &[(u64, u64)], b: &[(u64, u64)]| a.iter().all(|&x| b.iter().all(|&y| !overlaps(x, y)));
        apart(&ours, &theirs)
            && apart(&self.pool, &next.pool)
            && apart(&self.read, &theirs)
            && apart(&ours, &next.read)
    }

    pub(crate) fn len(&self) -> usize {
        self.dest.len() + self.scratch.len() + self.pool.len() + self.read.len()
    }

    pub(crate) fn extend(&mut self, next: RtCarry) {
        self.dest.extend(next.dest);
        self.scratch.extend(next.scratch);
        self.pool.extend(next.pool);
        self.read.extend(next.read);
    }
}

/// A run of copies on the card with nothing but the layer's waits between them
/// ([`Holder::copy_run_at`]): its length, and the destination and source ranges since the last wait
/// that would still be recorded with `CMAC_AMD_COPY_RUNS`.
#[derive(Default)]
struct Run {
    len: u64,
    dest: Vec<(u64, u64)>,
    source: Vec<(u64, u64)>,
}

/// The most ranges a run keeps: past it, the next copy is taken as overlapping (a wait).
const RUN_MOST: usize = 64;

impl Run {
    /// The run is over: counted where it had two copies or more.
    fn end(&mut self) {
        if self.len >= 2 {
            super::tally::copy_run(self.len);
        }
        *self = Run::default();
    }

    /// The next copy (`dest`, `source`) follows the run's last: whether no wait is needed between,
    /// as `CMAC_AMD_COPY_RUNS` decides. Where one is, the ranges start again from this copy's.
    fn follows(&mut self, dest: (u64, u64), source: (u64, u64)) -> bool {
        self.len += 1;
        let free = self.dest.len() < RUN_MOST
            && self.dest.iter().all(|&d| !overlaps(d, dest) && !overlaps(d, source))
            && self.source.iter().all(|&s| !overlaps(s, dest));
        if !free {
            self.dest.clear();
            self.source.clear();
        }
        self.dest.push(dest);
        self.source.push(source);
        free
    }

    fn start(&mut self, dest: (u64, u64), source: (u64, u64)) {
        self.end();
        self.len = 1;
        self.dest.push(dest);
        self.source.push(source);
    }
}

/// `CMAC_AMD_COPY_RUNS` (B-M2 of the idle-2 plan; AMD cards alone, off unless `1`): no wait
/// between two copies on the card of a run that touch none of one another's bytes ([`Run`]).
/// Read once.
pub(crate) fn runs() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = track() && cmac_core::switch::on("CMAC_AMD_COPY_RUNS");
        if on {
            tracing::info!("perf: no wait between copies on the card that follow one another and touch none of one another's bytes (CMAC_AMD_COPY_RUNS)");
        }
        on
    })
}

/// A global unordered access barrier, legacy (the one a ray-tracing call ends with, `crate::rt`).
fn global_uav() -> windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_BARRIER {
    use windows::Win32::Graphics::Direct3D12::*;
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }),
        },
    }
}

/// Lane idle2-rtbar (2026-12-23): the marks ([`RT_TAIL`] and the rest). None is set on another
/// card than AMD's ([`track`]).
impl Holder {
    /// Something comes into the list (`by`): the marks of what came last end ([`BARRIER_LAST`] is
    /// the caller's), and a ray-tracing call's held barrier is recorded first.
    #[cold]
    fn marks_end(&self, list7: &ID3D12GraphicsCommandList7, by: By) {
        if self.marks_take(by) {
            super::tally::rt_tail_recorded();
            self.barrier_call_legacy();
            // SAFETY: an open list (something is being recorded into it).
            unsafe { list7.ResourceBarrier(&[global_uav()]) };
        }
    }

    /// [`Holder::marks_end`] but the recording: the marks ended by `by`; whether a ray-tracing
    /// call's held barrier is owed now.
    fn marks_take(&self, by: By) -> bool {
        let was = self.state.fetch_and(!(RT_TAIL | RT_BARRIER | COPY_LAST | COPY_DROP), Relaxed);
        if was & RT_TAIL != 0 {
            let _ = self.rt_by.compare_exchange(0, by as u8, Relaxed, Relaxed);
        }
        was & RT_BARRIER != 0
    }

    /// One of the counted barrier calls is recorded (the black box's back-to-back count): after
    /// another with no command between ([`BARRIER_LAST`]) or not. AMD cards alone.
    pub(crate) fn barrier_call(&self) {
        if !track() {
            return;
        }
        let was = self.state.fetch_or(BARRIER_LAST, Relaxed);
        super::tally::barrier_call(was & BARRIER_LAST != 0);
    }

    /// [`Holder::barrier_call`] for a legacy barrier call recorded where no command can see it (a
    /// ray-tracing call's own, through its cast interface).
    pub(crate) fn barrier_call_legacy(&self) {
        self.barrier_call();
    }

    /// A ray-tracing build call begins (AMD cards alone): what it finds behind it. The reason a
    /// tail was ended is read once.
    pub(crate) fn rt_entry(&self) -> RtEntry {
        let by = self.rt_by.swap(0, Relaxed);
        if self.state.load(Relaxed) & RT_TAIL != 0 {
            return RtEntry::Adjacent;
        }
        By::of(by).map_or(RtEntry::Fresh, RtEntry::Broken)
    }

    /// A barrier call of the title's comes: should it end a ray-tracing call's tail, it is named as
    /// what did ([`By::TitleBarrier`]), whatever records it.
    pub(crate) fn title_barrier_coming(&self) {
        if self.state.load(Relaxed) & RT_TAIL != 0 {
            let _ = self.rt_by.compare_exchange(0, By::TitleBarrier as u8, Relaxed, Relaxed);
        }
    }

    /// Whether the last call's tail still stands (nothing was recorded since).
    pub(crate) fn rt_adjacent(&self) -> bool {
        self.state.load(Relaxed) & RT_TAIL != 0
    }

    /// The ranges the calls since the last barrier wrote (a copy, for the counts).
    pub(crate) fn rt_carried(&self) -> RtCarry {
        self.held().rt.clone()
    }

    /// `CMAC_AMD_RT_JOIN_CALLS`: the held barrier of the call before, taken back unrecorded, with
    /// what the calls it ends wrote; `None` (nothing taken) where none is held. The caller records
    /// it itself if the call does not join after all, before anything else.
    pub(crate) fn rt_take(&self) -> Option<RtCarry> {
        if self.state.load(Relaxed) & RT_BARRIER == 0 {
            return None;
        }
        self.state.fetch_and(!(RT_TAIL | RT_BARRIER), Relaxed);
        self.rt_by.store(0, Relaxed);
        Some(std::mem::take(&mut self.held().rt))
    }

    /// A ray-tracing call's builds are the last commands, writing `carry`: the tail is marked, and
    /// with `hold` (`CMAC_AMD_RT_JOIN_CALLS`) its global barrier is held for the next command
    /// rather than recorded, with `carried` (what the joined calls before it wrote) and `carry` kept
    /// beside it. AMD cards alone (never called on another).
    /// `hold` was decided by the caller with [`Holder::rt_room`]: the barrier after the builds is
    /// left unrecorded there, so it is held here whatever the count (review of 2026-12-23: a
    /// holder that let it go past the most ranges left the builds with no barrier after them).
    pub(crate) fn rt_end(&self, carry: RtCarry, carried: Option<RtCarry>, hold: bool) {
        let mut held = self.held();
        held.rt = carried.unwrap_or_default();
        held.rt.extend(carry);
        debug_assert!(!hold || held.rt.len() <= RT_CARRY_MOST, "the caller checks the room");
        drop(held);
        // (What ended the tail of the call before while this call was recorded, its own cast
        // included, says nothing of what ends this one: review of 2026-12-23.)
        self.rt_by.store(0, Relaxed);
        self.state.fetch_or(if hold { RT_TAIL | RT_BARRIER } else { RT_TAIL }, Relaxed);
        // (A tail with its barrier recorded ends with that barrier call; a held one ends with the
        // builds, commands.)
        if hold {
            self.state.fetch_and(!BARRIER_LAST, Relaxed);
        } else {
            self.state.fetch_or(BARRIER_LAST, Relaxed);
        }
    }

    /// Commands were recorded around the holder (a ray-tracing call's builds, through its cast
    /// interface): the next barrier call is not back to back with the one before them. AMD cards
    /// alone (no mark is set on another).
    pub(crate) fn commands_recorded(&self) {
        self.state.fetch_and(!BARRIER_LAST, Relaxed);
    }

    /// Whether [`Holder::rt_end`] may hold a barrier of `carry` beside `carried`.
    pub(crate) fn rt_room(carried: Option<&RtCarry>, carry: &RtCarry) -> bool {
        carried.map_or(0, RtCarry::len) + carry.len() <= RT_CARRY_MOST
    }

    /// A copy on the card (`dest`, `source`, title addresses) is about to ask for its wait before,
    /// its inputs brought up to date (AMD cards alone): counted as one of a run where nothing but
    /// the layer's waits came since the copy before ([`COPY_LAST`]); with `CMAC_AMD_COPY_RUNS` and
    /// no byte of one met by the other, both waits between them are left out ([`COPY_DROP`]).
    pub(crate) fn copy_run_at(&self, dest: (u64, u64), source: (u64, u64)) {
        let follows = self.state.load(Relaxed) & COPY_LAST != 0;
        let mut held = self.held();
        if follows {
            let free = held.run.follows(dest, source);
            drop(held);
            super::tally::copy_pair(free);
            if free && runs() {
                self.state.fetch_or(COPY_DROP, Relaxed);
            }
        } else {
            held.run.start(dest, source);
            drop(held);
            super::tally::copy_alone();
        }
    }

    /// The copy and its wait after are recorded (or held): the next copy may follow it
    /// ([`Holder::copy_run_at`]). AMD cards alone.
    pub(crate) fn copy_run_end(&self) {
        self.state.fetch_or(COPY_LAST, Relaxed);
        self.state.fetch_and(!COPY_DROP, Relaxed);
    }
}

impl Held {
    /// Nothing but the wait after a copy is held.
    fn only_copy(&self) -> bool {
        self.globals.is_empty() && self.textures.is_empty() && self.owed.is_none()
    }

    /// The wait after a copy goes to the global barriers.
    fn settle(&mut self) {
        if let Some(wait) = self.copy_after.take() {
            // (Counted as recorded here: it goes into the next call of what is held.)
            super::tally::recorded(&wait.global());
            self.globals.push(wait.global());
        }
    }

    /// One call of all that is held but what is owed; nothing is held then. Whether a call was
    /// recorded.
    fn record(&mut self, list7: &ID3D12GraphicsCommandList7) -> bool {
        fewest(&mut self.globals);
        let any = !(self.globals.is_empty() && self.textures.is_empty());
        if any {
            record(list7, &self.globals, &self.textures);
        }
        self.globals.clear();
        self.textures.clear();
        any
    }

    /// Whether a call of `globals` and `textures` may be joined to what is held ([`joins`]).
    fn takes(&self, globals: &[Global], textures: &[Texture]) -> bool {
        let held = self.globals.len() + self.textures.len();
        if held + globals.len() + textures.len() > MOST_HELD {
            return false;
        }
        let mut waits = self
            .globals
            .iter()
            .copied()
            .chain(self.copy_after.map(Wait::global))
            .chain(self.owed.map(graphics))
            .map(Side::of);
        waits.all(|p| {
            globals.iter().all(|&q| joins(p, Side::of(q)))
                && textures.iter().all(|q| joins(p, Side::of_texture(q)))
        }) && self.textures.iter().all(|p| {
            // (Two textures' barriers say nothing of one another's texture.)
            textures.iter().all(|q| q.resource != p.resource)
                && globals
                    .iter()
                    .all(|&q| joins(Side::of_texture(p), Side::of(q)))
        })
    }
}

/// The global barrier for what the graphics shaders are owed: compute shaders' unordered writes
/// before, the accesses `owed` in any shader after.
fn graphics(owed: u32) -> Global {
    Global {
        sync: [SYNC_COMPUTE_SHADING, SYNC_ALL_SHADING],
        access: [ACCESS_UNORDERED_ACCESS, owed],
    }
}

/// The union of two sets of owed accesses (any access takes in every other).
fn both(a: Option<u32>, b: Option<u32>) -> Option<u32> {
    match (a, b) {
        (Some(a), Some(b)) => merge_access(a, b),
        (a, b) => a.or(b),
    }
}

/// The fewest of `globals` that order the same, as in a call of the title's own
/// (`Read::coalesce_globals`).
fn fewest(globals: &mut Vec<Global>) {
    if globals.len() <= 1 {
        return;
    }
    if barrier_merge_enabled() {
        return merge_globals(globals);
    }
    if full_beside_splits(globals) {
        return;
    }
    let mut kept: Vec<Global> = Vec::with_capacity(globals.len());
    for &g in globals.iter() {
        if !kept.iter().any(|k| k.subsumes(g)) {
            kept.retain(|&k| !g.subsumes(k));
            kept.push(g);
        }
    }
    *globals = kept;
}

/// Whether a texture barrier may not share a call with those of other calls: a half of a split
/// one, or one that begins or ends a texture's turn in memory it shares with others (out of or
/// into the undefined layout, with the discard flag, or with no access on a side), whose place
/// among other textures' barriers the title may count on.
fn alone(t: &Texture) -> bool {
    t.sync
        .iter()
        .any(|&s| s & SYNC_SPLIT != 0 || s == SYNC_NONE)
        || t.access.contains(&ACCESS_NO_ACCESS)
        || t.layout.contains(&LAYOUT_UNDEFINED)
        || t.flags & DISCARD != 0
}

/// What [`joins`] looks at of a barrier.
#[derive(Clone, Copy)]
struct Side {
    sync: [u32; 2],
    access: [u32; 2],
    /// It changes a texture's layout, which is work of its own between its two sides.
    moves: bool,
}

impl Side {
    fn of(g: Global) -> Self {
        Self {
            sync: g.sync,
            access: g.access,
            moves: false,
        }
    }

    fn of_texture(t: &Texture) -> Self {
        Self {
            sync: t.sync,
            access: t.access,
            moves: t.layout[0] != t.layout[1],
        }
    }
}

/// Whether the barriers `p` and `q`, `p` recorded ahead of `q`, order in one call what they order
/// in two. In two, what `p` waits for is done before what `q` holds back wherever something `p`
/// holds back is what `q` waits for. In one call nothing chains them, so one of the two must order
/// that alone: `p`, if it holds back all that `q` does (and `q` moves no texture, which would have
/// to wait for `p`), or `q`, if it waits for all that `p` does (and `p` moves none).
fn joins(p: Side, q: Side) -> bool {
    let covers = |a: Side, b: Side, side: usize| {
        sync_covers(a.sync[side], b.sync[side]) && access_covers(a.access[side], b.access[side])
    };
    !meets(p.sync[1], q.sync[0]) || (!q.moves && covers(p, q, 1)) || (!p.moves && covers(q, p, 0))
}

/// Whether two sync scopes have a stage in common. (Wider than [`expand_sync`], which leaves the
/// ray tracing stage out of all shading: here a stage too many only keeps two calls apart.)
fn meets(a: u32, b: u32) -> bool {
    let stages = |s: u32| {
        let shading = if s & (SYNC_ALL_SHADING | SYNC_NON_PIXEL_SHADING) != 0 {
            SYNC_SHADING
        } else {
            0
        };
        let draw = if s & SYNC_DRAW != 0 {
            SYNC_NON_PIXEL_SHADING | SYNC_ALL_SHADING
        } else {
            0
        };
        expand_sync(s) | shading | draw
    };
    a != SYNC_NONE && b != SYNC_NONE && ((a | b) & SYNC_ALL != 0 || stages(a) & stages(b) != 0)
}

/// Whether the wait `after` a copy and the wait `before` the next may become one of copies on
/// copies: not where the first copy waited for what uses buffers alone and the second is of a
/// texture, whose target or resolve writes nothing waited for then.
fn collapses(after: Wait, before: Wait) -> bool {
    matches!(
        (after, before),
        (Wait::CopyAfter, Wait::CopyBefore | Wait::BufferCopyBefore)
            | (Wait::BufferCopyAfter, Wait::BufferCopyBefore)
    )
}

/// A texture that leaves the layout of a target, or of a depth texture written, with that access
/// alone was used by that stage alone: its barrier waits for no other.
fn narrow_before(textures: &mut [Texture]) {
    for t in textures {
        let stage = match (t.layout[0], t.access[0]) {
            (LAYOUT_RENDER_TARGET, ACCESS_RENDER_TARGET) => SYNC_RENDER_TARGET,
            (LAYOUT_DEPTH_STENCIL_WRITE, ACCESS_DEPTH_STENCIL_WRITE) => SYNC_DEPTH_STENCIL,
            _ => continue,
        };
        if t.sync[0] & SYNC_SPLIT == 0 && sync_covers(t.sync[0], stage) {
            t.sync[0] = stage;
        }
    }
}

/// Ahead of a dispatch: a barrier from compute shaders' unordered writes to more shaders than the
/// compute ones (and to copies, which stay) is narrowed to the compute stage, so that the card need
/// not make the writes ready for the graphics shaders between two dispatches. How many were, and
/// the accesses the graphics shaders are owed for them.
fn narrow_for_dispatch(globals: &mut [Global], textures: &mut [Texture]) -> (usize, Option<u32>) {
    let mut n = 0;
    let mut owed = None;
    let written =
        |sync: u32, access: u32| sync == SYNC_COMPUTE_SHADING && access == ACCESS_UNORDERED_ACCESS;
    for g in globals
        .iter_mut()
        .filter(|g| written(g.sync[0], g.access[0]))
    {
        if let Some((sync, access)) = to_compute(g.sync[1], g.access[1]) {
            g.sync[1] = sync;
            owed = both(owed, Some(access));
            n += 1;
        }
    }
    for t in textures
        .iter_mut()
        .filter(|t| t.layout[0] == LAYOUT_UNORDERED_ACCESS && written(t.sync[0], t.access[0]))
    {
        // (With copies after it, More Better narrows the way into GENERIC_READ alone: what `side`
        // makes of a shader's read. The other layouts a dispatch uses go with shaders alone.)
        let fits = t.layout[1] == LAYOUT_GENERIC_READ
            || t.sync[1] & SYNC_COPY == 0
                && matches!(
                    t.layout[1],
                    LAYOUT_COMMON
                        | LAYOUT_UNORDERED_ACCESS
                        | LAYOUT_SHADER_RESOURCE
                        | LAYOUT_DIRECT_GENERIC_READ
                );
        if let Some((sync, access)) = fits.then(|| to_compute(t.sync[1], t.access[1])).flatten() {
            t.sync[1] = sync;
            owed = both(owed, Some(access));
            n += 1;
        }
    }
    (n, owed)
}

/// The sync after a barrier narrowed to the compute stage (and copies, if it names them), and the
/// accesses graphics shaders are owed for it. None where it names no compute stage, no other
/// shader stage, a stage that is neither a shader's nor a copy's, or an access no compute shader
/// makes.
fn to_compute(sync: u32, access: u32) -> Option<(u32, u32)> {
    if sync & !(SYNC_SHADING | SYNC_COPY) != 0
        || sync & SYNC_WITH_COMPUTE == 0
        || sync & SYNC_SHADING == SYNC_COMPUTE_SHADING
    {
        return None;
    }
    let copy = sync & SYNC_COPY;
    let owed = if copy == 0 || access == ACCESS_COMMON {
        access
    } else {
        access & !ACCESS_COPY_SOURCE
    };
    let shaders = access == ACCESS_COMMON || (owed != 0 && owed & !ACCESS_COMPUTE == 0);
    shaders.then_some((SYNC_COMPUTE_SHADING | copy, owed))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYNC_RESOLVE: u32 = 0x400;

    fn at(n: usize) -> *mut core::ffi::c_void {
        std::ptr::without_provenance_mut(n)
    }

    fn texture(n: usize, sync: [u32; 2], access: [u32; 2], layout: [u32; 2]) -> Texture {
        Texture {
            sync,
            access,
            layout,
            resource: at(n),
            sub: WHOLE,
            flags: 0,
        }
    }

    /// A target that shaders read next, as the title's is on the host.
    fn target_to_read(n: usize) -> Texture {
        texture(
            n,
            [SYNC_RENDER_TARGET, SYNC_ALL_SHADING | SYNC_COPY],
            [
                ACCESS_RENDER_TARGET,
                ACCESS_SHADER_RESOURCE | ACCESS_COPY_SOURCE,
            ],
            [LAYOUT_RENDER_TARGET, LAYOUT_GENERIC_READ],
        )
    }

    /// Lane idle2-rtbar: what a ray-tracing call finds behind it, and the held barrier taken back
    /// or owed to the next command.
    #[test]
    fn a_call_finds_the_tail_of_the_call_before_or_what_ended_it() {
        let carry = |a: u64| RtCarry { dest: vec![(a, a + 16)], ..RtCarry::default() };
        let h = Holder::default();
        assert_eq!(h.rt_entry(), RtEntry::Fresh);
        // A call that recorded its barrier: adjacent, nothing to take back.
        h.rt_end(carry(0), None, false);
        assert_eq!(h.rt_entry(), RtEntry::Adjacent);
        assert!(h.rt_take().is_none());
        assert_eq!(h.rt_carried(), carry(0));
        // A command ends the tail; no barrier is owed for it.
        assert!(!h.marks_take(By::Command));
        assert_eq!(h.rt_entry(), RtEntry::Broken(By::Command));
        // (Read once.)
        assert_eq!(h.rt_entry(), RtEntry::Fresh);
        // A held barrier: taken back by the next call with what the run wrote.
        h.rt_end(carry(32), None, true);
        assert_eq!(h.state.load(Relaxed) & (RT_TAIL | RT_BARRIER), RT_TAIL | RT_BARRIER);
        let taken = h.rt_take().expect("held");
        assert_eq!(taken, carry(32));
        assert_eq!(h.state.load(Relaxed) & (RT_TAIL | RT_BARRIER), 0);
        // A joined call carries both calls' ranges.
        h.rt_end(carry(64), Some(taken), true);
        assert_eq!(h.rt_carried().dest, vec![(32, 48), (64, 80)]);
        // A title barrier ends it, the barrier is owed (recorded ahead of it), and the reason kept
        // is the title's whatever the path that records it says.
        h.title_barrier_coming();
        assert!(h.marks_take(By::Barrier));
        assert_eq!(h.rt_entry(), RtEntry::Broken(By::TitleBarrier));
        // A list opened again starts with nothing.
        h.rt_end(carry(0), None, true);
        h.opened();
        assert_eq!(h.rt_entry(), RtEntry::Fresh);
        assert!(h.rt_take().is_none());
        assert!(h.rt_carried().dest.is_empty());
    }

    #[test]
    fn a_held_barrier_is_due_for_every_command_a_dispatch_too() {
        let h = Holder::default();
        h.rt_end(RtCarry::default(), None, true);
        assert_ne!(h.state.load(Relaxed) & DUE, 0);
        assert_ne!(h.state.load(Relaxed) & (HELD | MARKS), 0);
        // Past the most ranges kept the caller holds nothing (it records the barrier itself):
        // review of 2026-12-23, the room is the caller's to check before it leaves the barrier out.
        let many = RtCarry { pool: (0..RT_CARRY_MOST as u64 + 1).map(|i| (i, i + 1)).collect(), ..RtCarry::default() };
        assert!(!Holder::rt_room(None, &many));
        let h = Holder::default();
        h.rt_end(many, None, false);
        assert!(h.rt_take().is_none());
        assert!(h.rt_adjacent());
    }

    /// Review of 2026-12-23: what ended the tail of the call before while a call was recorded is
    /// not what ends the call's own; a held tail ends with commands.
    #[test]
    fn a_call_starts_its_own_reason_and_a_held_tail_ends_with_commands() {
        let h = Holder::default();
        h.rt_end(RtCarry::default(), None, false);
        // The next call's own cast ends the tail of the one before (a command)...
        assert_eq!(h.rt_entry(), RtEntry::Adjacent);
        assert!(!h.marks_take(By::Command));
        // ...and its end forgets that: a title barrier is what parts it from the next.
        h.rt_end(RtCarry::default(), None, false);
        assert_ne!(h.state.load(Relaxed) & BARRIER_LAST, 0);
        h.title_barrier_coming();
        assert!(!h.marks_take(By::Barrier));
        assert_eq!(h.rt_entry(), RtEntry::Broken(By::TitleBarrier));
        // A held tail: its builds came last.
        h.state.fetch_or(BARRIER_LAST, Relaxed);
        h.rt_end(RtCarry::default(), None, true);
        assert_eq!(h.state.load(Relaxed) & BARRIER_LAST, 0);
        h.state.fetch_or(BARRIER_LAST, Relaxed);
        h.commands_recorded();
        assert_eq!(h.state.load(Relaxed) & BARRIER_LAST, 0);
    }

    #[test]
    fn a_run_of_copies_needs_no_wait_while_no_byte_meets() {
        let mut run = Run::default();
        run.start((0, 16), (100, 116));
        // Disjoint from both sides.
        assert!(run.follows((16, 32), (116, 132)));
        // Reads what the run wrote: a wait, and the ranges start again from this copy's.
        assert!(!run.follows((200, 216), (0, 8)));
        assert_eq!(run.dest, vec![(200, 216)]);
        // Writes what the run read.
        assert!(!run.follows((0, 4), (0, 4)));
        let mut run = Run::default();
        run.start((0, 16), (100, 116));
        assert!(!run.follows((108, 112), (300, 316)));
        assert_eq!(run.len, 2);
    }

    #[test]
    fn both_switches_are_on_unless_turned_off() {
        for v in [None, Some(""), Some("1"), Some("on")] {
            assert!(on(v), "{v:?}");
        }
        for v in ["0", " 0 ", "off", "No", "FALSE"] {
            assert!(!on(Some(v)), "{v}");
        }
    }

    #[test]
    fn d3d12_takes_each_global_barrier_made_here() {
        for g in [
            BUFFERS_BEFORE,
            BUFFERS_AFTER,
            COPY_ON_COPY,
            graphics(ACCESS_COMMON),
            graphics(ACCESS_COMPUTE),
            graphics(ACCESS_SHADER_RESOURCE),
        ] {
            assert!(g.global_takes(), "{g:?}");
        }
        assert_eq!(
            BUFFER_SYNC & (SYNC_RENDER_TARGET | SYNC_DEPTH_STENCIL | SYNC_RESOLVE),
            0
        );
    }

    #[test]
    fn barriers_of_different_textures_share_a_call_and_of_one_texture_do_not() {
        let held = Held {
            textures: vec![target_to_read(1)],
            ..Default::default()
        };
        assert!(held.takes(&[], &[target_to_read(2)]));
        assert!(!held.takes(&[], &[target_to_read(2), target_to_read(1)]));
    }

    #[test]
    fn a_chain_that_neither_barrier_orders_alone_stays_in_two_calls() {
        let write_to_read = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_ALL_SHADING],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE],
        };
        let read_to_copy = Global {
            sync: [SYNC_ALL_SHADING, SYNC_COPY],
            access: [ACCESS_SHADER_RESOURCE, ACCESS_COPY_SOURCE],
        };
        let copy_to_target = Global {
            sync: [SYNC_COPY, SYNC_INDEX_INPUT],
            access: [ACCESS_COPY_DEST, ACCESS_INDEX_BUFFER],
        };
        let held = Held {
            globals: vec![write_to_read],
            ..Default::default()
        };
        // Compute, then shaders, then a copy: only the chain orders the copy behind the compute.
        assert!(!held.takes(&[read_to_copy], &[]));
        // No stage in common: nothing chained them.
        assert!(held.takes(&[copy_to_target], &[]));
        // The held one alone orders all that the new one does.
        assert!(held.takes(&[write_to_read], &[]));
        // A layout change that waits for shaders would have to wait for the compute too.
        let read_to_target = texture(
            1,
            [SYNC_ALL_SHADING, SYNC_RENDER_TARGET],
            [ACCESS_SHADER_RESOURCE, ACCESS_RENDER_TARGET],
            [LAYOUT_GENERIC_READ, LAYOUT_RENDER_TARGET],
        );
        assert!(!held.takes(&[], &[read_to_target]));
        // What is owed to the graphics shaders counts as held.
        let owed = Held {
            owed: Some(ACCESS_SHADER_RESOURCE),
            ..Default::default()
        };
        assert!(!owed.takes(&[read_to_copy], &[]));
    }

    #[test]
    fn everything_after_a_copy_takes_a_global_barrier_and_no_layout_change() {
        let held = Held {
            copy_after: Some(Wait::CopyAfter),
            ..Default::default()
        };
        assert!(held.takes(&[FULL], &[]));
        assert!(!held.takes(&[], &[target_to_read(1)]));
    }

    #[test]
    fn a_turn_in_shared_memory_and_a_split_half_go_alone() {
        assert!(!alone(&target_to_read(1)));
        assert!(alone(&Texture {
            flags: DISCARD,
            ..target_to_read(1)
        }));
        assert!(alone(&Texture {
            layout: [LAYOUT_UNDEFINED, LAYOUT_RENDER_TARGET],
            ..target_to_read(1)
        }));
        assert!(alone(&Texture {
            access: [ACCESS_NO_ACCESS, ACCESS_COMMON],
            ..target_to_read(1)
        }));
        assert!(alone(&Texture {
            sync: [SYNC_SPLIT, SYNC_ALL],
            ..target_to_read(1)
        }));
    }

    #[test]
    fn a_target_waits_for_its_own_stage_alone() {
        let mut all = [
            Texture {
                sync: [SYNC_ALL, SYNC_ALL_SHADING],
                ..target_to_read(1)
            },
            texture(
                2,
                [SYNC_DRAW, SYNC_ALL_SHADING],
                [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_SHADER_RESOURCE],
                [LAYOUT_DEPTH_STENCIL_WRITE, LAYOUT_GENERIC_READ],
            ),
            // Any access: a stage of any kind may have been there.
            Texture {
                sync: [SYNC_ALL, SYNC_ALL],
                access: [ACCESS_COMMON, ACCESS_COMMON],
                ..target_to_read(3)
            },
        ];
        narrow_before(&mut all);
        assert_eq!(
            all.each_ref().map(|t| t.sync[0]),
            [SYNC_RENDER_TARGET, SYNC_DEPTH_STENCIL, SYNC_ALL]
        );
    }

    #[test]
    fn a_dispatch_gets_its_own_wait_and_the_graphics_shaders_are_owed_theirs() {
        let mut globals = [
            Global {
                sync: [SYNC_COMPUTE_SHADING, SYNC_ALL_SHADING],
                access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE],
            },
            // The clamp's and the fetch's wait stays whole.
            Global {
                sync: [
                    SYNC_COMPUTE_SHADING,
                    SYNC_COMPUTE_SHADING | SYNC_EXECUTE_INDIRECT,
                ],
                access: [
                    ACCESS_UNORDERED_ACCESS,
                    ACCESS_SHADER_RESOURCE | ACCESS_INDIRECT_ARGUMENT,
                ],
            },
            // Pixel shaders' writes are no compute shader's.
            Global {
                sync: [SYNC_PIXEL_SHADING, SYNC_ALL_SHADING],
                access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE],
            },
        ];
        let kept = [globals[1], globals[2]];
        let mut textures = [texture(
            1,
            [SYNC_COMPUTE_SHADING, SYNC_ALL_SHADING | SYNC_COPY],
            [
                ACCESS_UNORDERED_ACCESS,
                ACCESS_SHADER_RESOURCE | ACCESS_COPY_SOURCE,
            ],
            [LAYOUT_UNORDERED_ACCESS, LAYOUT_GENERIC_READ],
        )];
        assert_eq!(
            narrow_for_dispatch(&mut globals, &mut textures),
            (2, Some(ACCESS_SHADER_RESOURCE))
        );
        assert_eq!(globals[0].sync[1], SYNC_COMPUTE_SHADING);
        assert_eq!(globals[1..], kept);
        assert_eq!(textures[0].sync[1], SYNC_COMPUTE_SHADING | SYNC_COPY);
        assert_eq!(
            textures[0].access[1],
            ACCESS_SHADER_RESOURCE | ACCESS_COPY_SOURCE
        );
        // Any access is owed as any access, whatever else is.
        assert_eq!(
            both(Some(ACCESS_SHADER_RESOURCE), Some(ACCESS_COMMON)),
            Some(ACCESS_COMMON)
        );
        assert_eq!(both(None, Some(ACCESS_COMMON)), Some(ACCESS_COMMON));
        assert_eq!(to_compute(SYNC_PIXEL_SHADING, ACCESS_SHADER_RESOURCE), None);
        assert_eq!(
            to_compute(SYNC_COMPUTE_SHADING | SYNC_COPY, ACCESS_SHADER_RESOURCE),
            None
        );
        assert_eq!(to_compute(SYNC_ALL, ACCESS_COMMON), None);
    }

    #[test]
    fn a_texture_copy_does_not_lean_on_a_wait_for_buffers() {
        assert!(collapses(Wait::CopyAfter, Wait::CopyBefore));
        assert!(collapses(Wait::CopyAfter, Wait::BufferCopyBefore));
        assert!(collapses(Wait::BufferCopyAfter, Wait::BufferCopyBefore));
        assert!(!collapses(Wait::BufferCopyAfter, Wait::CopyBefore));
    }
}
