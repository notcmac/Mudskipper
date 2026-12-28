//! A host list's D3D12 list, which knows whether anything but state was
//! recorded into it since it was opened; and lists in which nothing but
//! state was recorded, left out of their submission
//! (`CMAC_SKIP_EMPTY_LISTS`: on unless `0`, the default again since
//! 2026-12-07 at the user's word, as Mudskipper(1) had it; off only from the
//! 2026-12-06 evening merge until then).
//!
//! Ported from Mudskipper (`mudskipper-gpu` `host/rec.rs` and `host/lean.rs`,
//! `MUD_SKIP_EMPTY_LISTS`, GPL-3.0-or-later), engine exchange §4.5. There a
//! frame had ~225 host lists of the title's, ~138 of them without a draw,
//! dispatch, copy or barrier, and the card took ~6.7 µs to change into each
//! (on an AMD card; on NVIDIA not measured, so the A/B decides).
//!
//! **What counts as work.** Every use of the list through [`Rec`]'s
//! `Deref` (draws, dispatches, copies, clears, queries, timestamps, the
//! interfaces cast from it, what a library is given its pointer for) and
//! through [`Rec::list7`] (barriers): when in doubt, work. Only the state
//! the title sets that the layer puts on the host list at once, through
//! [`Rec::quiet`] (primitive topology, render targets, viewports, scissors,
//! blend factor, stencil reference, depth bounds), is not. The rest of the
//! state (view heaps, root signature, pipeline, root arguments, vertex and
//! index buffers) the layer records only for a draw or a dispatch
//! (`crate::draw::State::bind`), which is work. D3D12 carries no state from
//! one list to the next, so a list of state alone does nothing on the card.
//!
//! **What still happens for a list left out.** Everything its submission
//! does for it but put it in the `ExecuteCommandLists` call: its prelude and
//! steps, its title barriers' layouts (none were recorded: a barrier is
//! work), its copy-backs. A submission all of whose lists were left out
//! sends only its fence signal, as before.
//!
//! With the profiler every list takes timestamps, which are work: none is
//! left out then. Not so with the sums, `CMAC_CARD_TIMES` (since 2026-12-23,
//! idle-gap plan M2) or `CMAC_CARD_PASS_TIMES` (since 2026-12-22): their
//! timestamps go through [`Rec::stamps`] or [`Rec::quiet`], which are no
//! work, and a list with no other work drops them at its close
//! (`crate::cardzones::close`). A measured run then leaves out the lists an
//! unmeasured one leaves out, and its time between lists is normal play's.
//!
//! **What is counted** (every run, 2026-12-23, idle-gap plan M2): the
//! title's host lists submissions had, those left out, and of those sent the
//! ones in which nothing but barriers was recorded ([`Rec::closing`]), with
//! the runs of two or more of them next to each other in the order a
//! submission sends its lists, with no list of the layer's own, call end or
//! fence group end between them ([`Thin`]). Said at info every [`LINE_SECONDS`] seconds
//! ([`line`]) and given to the black box (`host_lists`, event 905).
//!
//! **What the sent lists hold** (every run, 2026-12-23, idle-2 lane LISTS): of
//! the title's host lists sent, those with a draw or a dispatch (one bound
//! through `crate::draw`'s `State::bind`, [`Rec::drawn`]), those with commands
//! but no title draw or dispatch (copies, clears, resolves, queries, and the
//! layer's own work recorded straight into the list: its ray tracing builds and
//! their dispatches, detiling, which a join of lists may not fold; [`Rec::closing`]),
//! those with barriers alone, and the rest (timestamps of the card's times
//! alone). The ~91 lists a frame with no draw seen in the timed run of 16:00 so
//! split into what a join of lists could fold. Said in the same line and given
//! to the black box (`list_shapes`, event 947).
//!
//! **Extra lists** (`CMAC_DEBUG_EXTRA_LISTS=N`, [`extra_lists`], a
//! measurement only, off unless set, any card): N empty lists go behind the
//! title lists of the first title submission of every frame on the graphics
//! queue. The fps lost over N is what one more list boundary costs the card,
//! which decides whether joining lists further can pay. Plan: removed once
//! that number is measured on both card makers; it never becomes a default.
//! With `CMAC_DEBUG_EXTRA_LISTS_COPY=1` (idle-2 lane LISTS, 2026-12-23) each
//! extra list holds one real command, a 4-byte copy between two buffers of
//! the layer's own ([`extra_command`]): a driver may chain a list with nothing
//! in it for free, so this models a real thin list with no draw.
//!
//! **Barriers held back** (2026-12-22, `CMAC_DEEP_BARRIERS`,
//! `CMAC_COPY_BATCH_BARRIERS`; `crate::barriers::held`). The list keeps the
//! title's last barriers here until its next command, and records them ahead
//! of it: at every use through `Deref` and [`Rec::list7`], and at its close
//! ([`Rec::closing`]). [`Rec::quiet`] and [`Rec::raw`] record nothing of them,
//! so a command must never go through those two.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{ID3D12GraphicsCommandList, ID3D12GraphicsCommandList7, ID3D12Resource};
use windows::core::Interface;

use crate::barriers::held::Holder;

/// Whether lists that recorded nothing but state are left out of their
/// submission (`CMAC_SKIP_EMPTY_LISTS`; on unless `0`, since 2026-12-07).
pub(crate) fn skip_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = switch_on(std::env::var("CMAC_SKIP_EMPTY_LISTS").ok().as_deref());
        if on {
            tracing::info!("host lists with nothing but state recorded are left out of their submission (CMAC_SKIP_EMPTY_LISTS)");
        }
        on
    })
}

/// The switch's value: on unless `0` (Mudskipper(1)'s, again since
/// 2026-12-07; for `1` alone only from the 2026-12-06 evening merge to then).
fn switch_on(value: Option<&str>) -> bool {
    // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
    value.is_none_or(|v| v.trim() != "0")
}

/// Since the last line ([`line`]), counted in every run: the title's host
/// lists submissions had ([`SUBMITTED`]), those left out ([`LEFT`]), of those
/// sent the ones with barriers alone ([`BARRIERS_ONLY`]), the runs of two or
/// more of those next to each other ([`RUNS`]), the longest run
/// ([`LONGEST`]), the extra lists sent ([`EXTRA`]), the frames; of those
/// sent the ones with a draw or a dispatch ([`DRAWN`]) and those with
/// commands but no draw or dispatch ([`COMMANDS_NO_DRAW`]; idle-2 lane LISTS).
static COUNTS: [AtomicU64; N_COUNTS] = [const { AtomicU64::new(0) }; N_COUNTS];
const SUBMITTED: usize = 0;
const LEFT: usize = 1;
const BARRIERS_ONLY: usize = 2;
const RUNS: usize = 3;
const LONGEST: usize = 4;
const EXTRA: usize = 5;
const FRAMES: usize = 6;
const DRAWN: usize = 7;
const COMMANDS_NO_DRAW: usize = 8;
const N_COUNTS: usize = 9;

/// The seconds between two lines of [`line`] (and black box events).
pub(crate) const LINE_SECONDS: u64 = 5;

/// A host list's D3D12 list ([`crate::host::HostList::list`]).
pub(crate) struct Rec {
    list: ID3D12GraphicsCommandList,
    /// The same list as `ID3D12GraphicsCommandList7`, for its `Barrier`
    /// (`crate::barriers`): cast once when the list is made.
    list7: ID3D12GraphicsCommandList7,
    /// Something but state was recorded since the list was opened.
    work: AtomicBool,
    /// A command but a barrier or a timestamp of the card's times was
    /// recorded since the list was opened (through `Deref` or [`Rec::mark`]).
    command: AtomicBool,
    /// A barrier was recorded since the list was opened (through
    /// [`Rec::list7`] or [`Rec::holding`]).
    barrier: AtomicBool,
    /// Closed with nothing but state recorded while the switch is on: left
    /// out of its submission.
    left: AtomicBool,
    /// Closed with barriers and nothing else recorded ([`Rec::closing`]).
    barriers_only: AtomicBool,
    /// A draw or a dispatch was bound since the list was opened
    /// ([`Rec::drawn`]).
    draw: AtomicBool,
    /// Closed with a command but no draw or dispatch ([`Rec::closing`]).
    commands_no_draw: AtomicBool,
    /// Barriers to record ahead of the next command (the module's notes).
    holder: Holder,
    /// With `CMAC_AMD_RT_BUILD_QUEUE` (`crate::rtq`): the render phases work was recorded in
    /// since the list was opened, bit `p` of word `p / 64` (`rtq::UNNAMED` for none named).
    phases: [AtomicU64; 2],
    /// Cut plan X9c, `CMAC_AMD_WINDOW_MASK_ONCE` (`crate::barriercut`): the commands recorded
    /// since the list was made (every deref, [`Rec::mark`], [`Rec::dispatching`],
    /// [`Rec::note_compute`]; barriers, state through [`Rec::quiet`] and timestamps not), counted
    /// with the switch on alone; and that count after the last distant window draw's call
    /// (`barriercut::NO_MARK` for none since the list was opened).
    commands: AtomicU64,
    window_mark: AtomicU64,
    /// X9c: the dispatches recorded since the list was made ([`Rec::dispatching`],
    /// [`Rec::note_compute`]), with the switch on alone: a window draw's call in which one was
    /// recorded after its wait marks nothing ([`Rec::window_drawn`]).
    dispatches: AtomicU64,
}

impl Rec {
    /// `list`, open or closed, with nothing recorded.
    pub(crate) fn new(list: ID3D12GraphicsCommandList) -> windows::core::Result<Self> {
        let list7 = list.cast::<ID3D12GraphicsCommandList7>()?;
        Ok(Self::from_parts(list, list7))
    }

    /// A list from both its interfaces (also for upstream's test list with no
    /// device, `crate::host` tests, the R5-3 merge, 2026-12-07).
    pub(crate) fn from_parts(list: ID3D12GraphicsCommandList, list7: ID3D12GraphicsCommandList7) -> Self {
        Self {
            list,
            list7,
            work: AtomicBool::new(false),
            command: AtomicBool::new(false),
            barrier: AtomicBool::new(false),
            left: AtomicBool::new(false),
            barriers_only: AtomicBool::new(false),
            draw: AtomicBool::new(false),
            commands_no_draw: AtomicBool::new(false),
            holder: Holder::default(),
            phases: [const { AtomicU64::new(0) }; 2],
            commands: AtomicU64::new(0),
            window_mark: AtomicU64::new(crate::barriercut::NO_MARK),
            dispatches: AtomicU64::new(0),
        }
    }

    /// A command is recorded (X9c's count, with its switch on alone). One thread records a list
    /// at a time: a load and a store, no locked add.
    #[inline(always)]
    fn command_counted(&self) {
        // (Also for cut plan X13's query segments, `crate::queryreport`, with its switches on.)
        if crate::barriercut::window_on() || crate::queryreport::commands_counted() {
            self.commands.store(self.commands.load(Relaxed).wrapping_add(1) % crate::barriercut::NO_MARK, Relaxed);
        }
    }

    /// Work was recorded through a pointer taken from [`Rec::quiet`] (the self-tuning's checks):
    /// counted as a command for X9c, which must see every dispatch.
    pub(crate) fn note_compute(&self) {
        self.command_counted();
        self.dispatch_counted();
    }

    /// A dispatch is recorded (X9c, with its switch on alone).
    #[inline(always)]
    fn dispatch_counted(&self) {
        if crate::barriercut::window_on() {
            self.dispatches.store(self.dispatches.load(Relaxed).wrapping_add(1), Relaxed);
        }
    }

    /// The commands recorded since the list was made (counted with X9c's switch or cut plan X13's
    /// on alone, `crate::queryreport`; 0 otherwise).
    pub(crate) fn commands(&self) -> u64 {
        self.commands.load(Relaxed)
    }

    /// X9c: the dispatches recorded so far, taken at a window draw's wait.
    pub(crate) fn dispatches(&self) -> u64 {
        self.dispatches.load(Relaxed)
    }

    /// X9c: a distant window draw's call is done, its wait (or the one it left out, which stood
    /// with nothing since) recorded when `dispatches` dispatches were. With none recorded since,
    /// every compute write so far is ordered by that wait for what follows: the mark is the count
    /// of commands now. With one since (a check's compare), the list keeps no mark.
    pub(crate) fn window_drawn(&self, dispatches: u64) {
        let mark = if self.dispatches.load(Relaxed) == dispatches {
            self.commands.load(Relaxed)
        } else {
            crate::barriercut::NO_MARK
        };
        self.window_mark.store(mark, Relaxed);
    }

    /// X9c: whether nothing was recorded since the last distant window draw's call of this list
    /// (`crate::barriercut::window_redundant`), and whether there was one.
    pub(crate) fn window_since(&self) -> (bool, bool) {
        let mark = self.window_mark.load(Relaxed);
        (crate::barriercut::window_redundant(self.commands.load(Relaxed), mark), mark != crate::barriercut::NO_MARK)
    }

    /// Notes the phase the title records in now (`crate::rtq`; one byte load with the switch off).
    #[inline(always)]
    fn phase(&self) {
        if crate::rtq::on() {
            let bit = crate::rtq::phase_bit();
            let word = &self.phases[(bit / 64) as usize];
            let mask = 1u64 << (bit % 64);
            if word.load(Relaxed) & mask == 0 {
                word.fetch_or(mask, Relaxed);
            }
        }
    }

    /// The render phases work was recorded in since the list was opened ([`Rec::phase`]).
    pub(crate) fn phases(&self) -> [u64; 2] {
        [self.phases[0].load(Relaxed), self.phases[1].load(Relaxed)]
    }

    /// The list for state no work goes with ([`Rec`]'s module): not counted
    /// as work.
    pub(crate) fn quiet(&self) -> &ID3D12GraphicsCommandList {
        &self.list
    }

    /// The list for a timestamp of the card's times (`crate::cardzones`):
    /// what is held back is recorded first, so the timestamp is behind it,
    /// and the list counts as worked (as before), but not as having a
    /// command: a list of barriers and timestamps alone is still one of
    /// barriers alone ([`Rec::closing`]). 2026-12-23.
    pub(crate) fn stamps(&self) -> &ID3D12GraphicsCommandList {
        self.work.store(true, Relaxed);
        self.holder.before_command(&self.list7);
        &self.list
    }

    /// The list as `ID3D12GraphicsCommandList7`, for barriers: work. What is
    /// held back is recorded first, what the graphics shaders are owed too.
    pub(crate) fn list7(&self) -> &ID3D12GraphicsCommandList7 {
        self.phase();
        self.work.store(true, Relaxed);
        self.barrier.store(true, Relaxed);
        self.holder.before_all(&self.list7);
        &self.list7
    }

    /// What holds barriers back, and the list to record them into, with
    /// nothing recorded: for `crate::barriers` alone. Work, as the barriers
    /// will be.
    pub(crate) fn holding(&self) -> (&Holder, &ID3D12GraphicsCommandList7) {
        self.phase();
        self.work.store(true, Relaxed);
        self.barrier.store(true, Relaxed);
        (&self.holder, &self.list7)
    }

    /// A dispatch is about to be recorded, until what this gives is dropped
    /// ([`Holder::dispatching`]).
    pub(crate) fn dispatching(&self) -> crate::barriers::held::Dispatching<'_> {
        self.command_counted();
        self.dispatch_counted();
        self.holder.dispatching(&self.list7)
    }

    /// The list for what records nothing into it: its reset, its close,
    /// its submission.
    pub(crate) fn raw(&self) -> &ID3D12GraphicsCommandList {
        &self.list
    }

    /// Says that work stands in the list, whatever was recorded through it
    /// ([`crate::host::HostList::mark_work`]; Beer RR, 2026-12-22).
    pub(crate) fn mark(&self) {
        self.phase();
        self.command_counted();
        self.work.store(true, Relaxed);
        self.command.store(true, Relaxed);
    }

    /// A draw or a dispatch is bound into the list (`crate::draw`'s
    /// `State::bind`): for the count of what the sent lists hold alone.
    pub(crate) fn drawn(&self) {
        self.draw.store(true, Relaxed);
    }

    /// The list was opened (reset): nothing recorded in it.
    pub(crate) fn opened(&self) {
        self.work.store(false, Relaxed);
        self.command.store(false, Relaxed);
        self.barrier.store(false, Relaxed);
        self.left.store(false, Relaxed);
        self.barriers_only.store(false, Relaxed);
        self.draw.store(false, Relaxed);
        self.commands_no_draw.store(false, Relaxed);
        self.holder.opened();
        self.phases[0].store(0, Relaxed);
        self.phases[1].store(0, Relaxed);
        self.window_mark.store(crate::barriercut::NO_MARK, Relaxed);
    }

    /// The list is about to close, everything recorded but what is held back,
    /// which is now: whether it is left out of its submission is decided, and
    /// whether it holds barriers alone.
    pub(crate) fn closing(&self) {
        self.holder.before_all(&self.list7);
        let work = self.work.load(Relaxed);
        self.left.store(skip_on() && !work, Relaxed);
        let command = self.command.load(Relaxed);
        self.barriers_only.store(barriers_alone(work, self.barrier.load(Relaxed), command), Relaxed);
        self.commands_no_draw.store(commands_without_draw(command, self.draw.load(Relaxed)), Relaxed);
    }

    /// A title recording in the list is at its end, and another may follow in
    /// the same open list (`CMAC_CARRIERS`, `crate::host`'s `carrying`): what is
    /// held back is recorded now, in the recording it is of, and nothing is held
    /// where the next begins.
    pub(crate) fn parted(&self) {
        self.holder.parted(&self.list7);
    }

    /// Whether the list, closed, is left out of its submission.
    pub(crate) fn left(&self) -> bool {
        self.left.load(Relaxed)
    }

    /// Whether the list, closed, holds barriers and nothing else (timestamps
    /// of the card's times aside).
    pub(crate) fn barriers_only(&self) -> bool {
        self.barriers_only.load(Relaxed)
    }

    /// Whether anything but state was recorded since the list was opened
    /// (for `crate::cardzones`: its timestamps are taken through
    /// [`Rec::quiet`] or [`Rec::stamps`] and are dropped for a list with no
    /// other work; by pass since 2026-12-22, with `CMAC_CARD_TIMES` too
    /// since 2026-12-23).
    pub(crate) fn worked(&self) -> bool {
        self.work.load(Relaxed)
    }
}

/// Whether a closed list with `work`, a `barrier` and a `command` recorded
/// holds barriers alone.
fn barriers_alone(work: bool, barrier: bool, command: bool) -> bool {
    work && barrier && !command
}

/// Whether a closed list with a `command` and a `draw` (or dispatch) bound
/// holds commands but no draw or dispatch (copies, clears, resolves).
fn commands_without_draw(command: bool, draw: bool) -> bool {
    command && !draw
}

impl std::ops::Deref for Rec {
    type Target = ID3D12GraphicsCommandList;

    /// Any use of the list but [`Rec::quiet`]'s, [`Rec::stamps`]' and
    /// [`Rec::raw`]'s is a command, and finds what was held back recorded.
    fn deref(&self) -> &ID3D12GraphicsCommandList {
        self.phase();
        self.command_counted();
        self.work.store(true, Relaxed);
        self.command.store(true, Relaxed);
        self.holder.before_command(&self.list7);
        &self.list
    }
}

/// Runs of the title's host lists with barriers alone, next to each other
/// in the very order one submission sends its lists: a prelude, a sync list
/// or any list of the layer's own between two of them ends the run, as do a
/// call's end ([`Thin::end`] where an execution scope is cut) and a fence
/// group's end, because no join may move a list's barriers across any of
/// those (review of 2026-12-23: the first count looked at the title's lists
/// alone and so counted runs no join could fold). One a submission,
/// [`Thin::end`] at its end.
#[derive(Default)]
pub(crate) struct Thin {
    run: u64,
    /// Where in the submission's lists the next list must stand to extend
    /// the run.
    next: usize,
    /// The submission's runs of two or more so far, and the longest.
    runs: u64,
    longest: u64,
}

impl Thin {
    /// A title list of the submission that went to its call, in order, at
    /// place `at` among the submission's lists.
    fn sent(&mut self, barriers_only: bool, at: usize) {
        if at != self.next {
            self.end();
        }
        self.next = at + 1;
        if barriers_only {
            self.run += 1;
        } else {
            self.end();
        }
    }

    /// A run ends here: one that holds more came, or a call or fence group
    /// ends.
    pub(crate) fn end(&mut self) {
        if self.run >= 2 {
            self.runs += 1;
            self.longest = self.longest.max(self.run);
        }
        self.run = 0;
    }

    /// The submission's title lists are over: its runs, counted.
    pub(crate) fn finish(mut self) {
        self.end();
        if self.runs > 0 {
            COUNTS[RUNS].fetch_add(self.runs, Relaxed);
            COUNTS[LONGEST].fetch_max(self.longest, Relaxed);
        }
    }
}

/// A title's host list goes to its submission's call unless it is left
/// out ([`Rec::left`]): whether it goes, counted (and, sent, whether it
/// holds barriers alone, into `thin`, at place `at` among the submission's
/// lists).
pub(crate) fn goes(rec: &Rec, thin: &mut Thin, at: usize) -> bool {
    COUNTS[SUBMITTED].fetch_add(1, Relaxed);
    let left = skip_on() && rec.left();
    if left {
        COUNTS[LEFT].fetch_add(1, Relaxed);
        return false;
    }
    let barriers_only = rec.barriers_only();
    if barriers_only {
        COUNTS[BARRIERS_ONLY].fetch_add(1, Relaxed);
        // (p11-s4's window, `CMAC_AMD_FOLD_BARRIER_LISTS` on AMD only: else one load.)
        crate::amd_speed::submission::fold_lists::barrier_only_sent();
    }
    if rec.draw.load(Relaxed) {
        COUNTS[DRAWN].fetch_add(1, Relaxed);
    } else if rec.commands_no_draw.load(Relaxed) {
        COUNTS[COMMANDS_NO_DRAW].fetch_add(1, Relaxed);
    }
    thin.sent(barriers_only, at);
    true
}

/// `CMAC_DEBUG_EXTRA_LISTS`'s N, at most [`EXTRA_MOST`] (0: off).
fn extra_asked() -> u32 {
    static N: OnceLock<u32> = OnceLock::new();
    *N.get_or_init(|| {
        let n = extra_value(std::env::var("CMAC_DEBUG_EXTRA_LISTS").ok().as_deref());
        if n > 0 {
            tracing::warn!(
                n,
                "host lists: {n} empty lists added to every frame's first title submission on the graphics queue, \
                 a measurement of one list boundary's cost (CMAC_DEBUG_EXTRA_LISTS; leave unset to play)"
            );
        }
        n
    })
}

/// The most extra lists a frame.
const EXTRA_MOST: u32 = 512;

/// `CMAC_DEBUG_EXTRA_LISTS`'s value: a count, at most [`EXTRA_MOST`]; 0 for
/// none, nothing or what is no count.
fn extra_value(value: Option<&str>) -> u32 {
    value.and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(0).min(EXTRA_MOST)
}

/// The frame ([`crate::rev5::frame`]) the extra lists last went with.
static EXTRA_FRAME: AtomicU64 = AtomicU64::new(0);

/// For a title submission on the graphics queue: how many empty lists go
/// behind its title lists (`CMAC_DEBUG_EXTRA_LISTS`), N for the first of a
/// frame, 0 otherwise and with the switch unset.
pub(crate) fn extra_lists() -> u32 {
    let n = extra_asked();
    if n == 0 {
        return 0;
    }
    let frame = crate::rev5::frame();
    if EXTRA_FRAME.swap(frame, Relaxed) == frame {
        return 0;
    }
    n
}

/// `n` extra lists went to the card ([`extra_lists`]).
pub(crate) fn extra_sent(n: u32) {
    COUNTS[EXTRA].fetch_add(u64::from(n), Relaxed);
}

/// What the extra lists hold ([`extra_kind`]): nothing, or one 4-byte copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExtraKind {
    /// No extra lists (`CMAC_DEBUG_EXTRA_LISTS` unset or 0).
    Off = 0,
    /// Empty lists (the first form, idle-timing lane).
    Empty = 1,
    /// One 4-byte copy a list (`CMAC_DEBUG_EXTRA_LISTS_COPY=1`).
    Copy = 2,
}

/// What the extra lists hold in this run: off with no count, else empty
/// unless `CMAC_DEBUG_EXTRA_LISTS_COPY` is on (idle-2 lane LISTS,
/// 2026-12-23; a measurement only, any card, never a default).
pub(crate) fn extra_kind() -> ExtraKind {
    static COPY: OnceLock<bool> = OnceLock::new();
    if extra_asked() == 0 {
        return ExtraKind::Off;
    }
    let copy = *COPY.get_or_init(|| {
        let on = cmac_core::switch::on("CMAC_DEBUG_EXTRA_LISTS_COPY");
        if on {
            tracing::warn!(
                "host lists: each extra list holds one 4-byte copy between two buffers of the layer's own, a thin \
                 list with no draw (CMAC_DEBUG_EXTRA_LISTS_COPY; leave unset to play)"
            );
        }
        on
    });
    if copy { ExtraKind::Copy } else { ExtraKind::Empty }
}

/// The bytes the extra lists' copy moves ([`extra_command`]).
const EXTRA_COPY_BYTES: u64 = 4;

/// Into an extra list of ours, open (`crate::host`'s `empty_list`): with
/// `CMAC_DEBUG_EXTRA_LISTS_COPY` one real command, [`EXTRA_COPY_BYTES`]
/// bytes from one buffer of the layer's own to another, made once for the
/// run (256 bytes each, nothing reads them; buffers in COMMON are promoted
/// to copy source and destination by themselves, so no barrier goes with
/// it). Nothing without the switch, or where the buffers could not be made.
pub(crate) fn extra_command(host: &crate::host::Host, list: &ID3D12GraphicsCommandList) {
    static PAIR: OnceLock<Option<(ID3D12Resource, ID3D12Resource)>> = OnceLock::new();
    if extra_kind() != ExtraKind::Copy {
        return;
    }
    let pair = PAIR.get_or_init(|| {
        let source = host.uav_buffer(crate::hostmem::Pool::Bind, 256)?;
        let target = host.uav_buffer(crate::hostmem::Pool::Bind, 256)?;
        crate::host::name(&source, || "extra lists' copy source (CMAC_DEBUG_EXTRA_LISTS_COPY)".to_owned());
        crate::host::name(&target, || "extra lists' copy target (CMAC_DEBUG_EXTRA_LISTS_COPY)".to_owned());
        Some((source, target))
    });
    if let Some((source, target)) = pair {
        // SAFETY: an open list of ours; two live buffers of 256 bytes, the
        // ranges inside both.
        unsafe { list.CopyBufferRegion(target, 0, source, 0, EXTRA_COPY_BYTES) };
    }
}

/// What a window of [`line`] says, a frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Window {
    frames: f64,
    submitted: f64,
    left: f64,
    barriers_only: f64,
    runs: f64,
    longest: u64,
    extra: f64,
    /// Sent with a draw or a dispatch.
    drawn: f64,
    /// Sent with commands but no draw or dispatch.
    commands_no_draw: f64,
}

impl Window {
    /// The counts over `frames`.
    fn of(counts: [u64; N_COUNTS]) -> Self {
        let frames = counts[FRAMES].max(1) as f64;
        let per = |i: usize| counts[i] as f64 / frames;
        Self {
            frames,
            submitted: per(SUBMITTED),
            left: per(LEFT),
            barriers_only: per(BARRIERS_ONLY),
            runs: per(RUNS),
            longest: counts[LONGEST],
            extra: per(EXTRA),
            drawn: per(DRAWN),
            commands_no_draw: per(COMMANDS_NO_DRAW),
        }
    }

    /// The sent lists with no draw or dispatch, no command and no barrier
    /// (timestamps of the card's times alone, or nothing counted), a frame.
    fn rest(&self) -> f64 {
        (self.submitted - self.left - self.drawn - self.commands_no_draw - self.barriers_only).max(0.0)
    }

    /// The black box event's fields (`list_shapes`, 947): sent ×10, with a
    /// draw or dispatch ×10, with commands but no draw ×10, barriers alone
    /// ×10 | what the extra lists hold ([`ExtraKind`]) << 32.
    fn shapes(&self, extra: ExtraKind) -> [u64; 4] {
        let x10 = |v: f64| (v.max(0.0) * 10.0).round() as u64 & 0xFFFF_FFFF;
        [
            x10(self.submitted - self.left),
            x10(self.drawn),
            x10(self.commands_no_draw),
            x10(self.barriers_only) | (extra as u64) << 32,
        ]
    }

    /// The black box event's fields (`host_lists`, 905): submitted ×10,
    /// left out ×10 | extra lists ×10 << 32, barriers alone ×10, runs ×10 |
    /// the longest run << 32.
    fn fields(&self) -> [u64; 4] {
        let x10 = |v: f64| (v * 10.0).round() as u64 & 0xFFFF_FFFF;
        [
            x10(self.submitted),
            x10(self.left) | x10(self.extra) << 32,
            x10(self.barriers_only),
            x10(self.runs) | self.longest.min(0xFFFF_FFFF) << 32,
        ]
    }
}

/// Once a second, with the frames since: every [`LINE_SECONDS`] lines, the
/// host lists a frame at info and to the black box.
pub(crate) fn line(frames: f64) {
    static CALLS: AtomicU64 = AtomicU64::new(0);
    COUNTS[FRAMES].fetch_add(frames.max(0.0) as u64, Relaxed);
    if !(CALLS.fetch_add(1, Relaxed) + 1).is_multiple_of(LINE_SECONDS) {
        return;
    }
    let counts: [u64; N_COUNTS] = std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed));
    if counts[FRAMES] == 0 {
        return;
    }
    let w = Window::of(counts);
    let extra = extra_kind();
    tracing::info!(
        "host lists per frame: {:.1} of the title's submitted, {:.1} of them left out with nothing but state recorded \
         (CMAC_SKIP_EMPTY_LISTS{}), {:.1} sent; {:.1} sent with barriers alone, {:.2} runs of 2 or more of those next to \
         each other (the longest {}); of those sent {:.1} with a title draw or dispatch, {:.1} with commands but no \
         title draw (copies, clears, the layer's own builds and dispatches), {:.1} with timestamps alone; {:.1} extra lists{} (CMAC_DEBUG_EXTRA_LISTS); over {:.0} frames",
        w.submitted,
        w.left,
        if skip_on() { "" } else { " off" },
        w.submitted - w.left,
        w.barriers_only,
        w.runs,
        w.longest,
        w.drawn,
        w.commands_no_draw,
        w.rest(),
        w.extra,
        if extra == ExtraKind::Copy { " with one copy each" } else { "" },
        w.frames,
    );
    crate::blackbox::note_host_lists(w.fields(), w.frames as u64, extra_asked() > 0);
    crate::blackbox::note_list_shapes(w.shapes(extra), w.frames as u64, extra_asked() > 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    // On unless `0` again since 2026-12-07 (Mudskipper(1)'s).
    #[test]
    fn the_switch_is_on_unless_0() {
        assert!(switch_on(None));
        assert!(switch_on(Some("")));
        assert!(!switch_on(Some("0")));
        assert!(!switch_on(Some(" 0 ")));
        assert!(switch_on(Some("yes")));
        assert!(switch_on(Some("1")));
        assert!(switch_on(Some(" 1 ")));
    }

    #[test]
    fn barriers_alone_needs_a_barrier_and_no_command() {
        assert!(barriers_alone(true, true, false));
        assert!(!barriers_alone(true, true, true));
        assert!(!barriers_alone(true, false, false));
        assert!(!barriers_alone(false, false, false));
    }

    // Review of 2026-12-23: a run is of lists next to each other in the submission's own order, and
    // ends at a list of the layer's own between them (a prelude), a call's or a fence group's end.
    #[test]
    fn a_run_needs_its_lists_side_by_side() {
        let mut thin = Thin::default();
        // Three barrier-only lists at 0, 1, 2: one run of 3.
        thin.sent(true, 0);
        thin.sent(true, 1);
        thin.sent(true, 2);
        // A prelude at 3, then two at 4 and 5: the prelude ends the run, a new one of 2.
        thin.sent(true, 4);
        thin.sent(true, 5);
        // A list with work at 6 ends it; 7 alone is no run.
        thin.sent(false, 6);
        thin.sent(true, 7);
        thin.end();
        // A call's end between 8 and 9: no run.
        thin.sent(true, 8);
        thin.end();
        thin.sent(true, 9);
        thin.end();
        assert_eq!((thin.runs, thin.longest), (2, 3));
    }

    #[test]
    fn the_extra_lists_switch_reads_a_bounded_count() {
        assert_eq!(extra_value(None), 0);
        assert_eq!(extra_value(Some("")), 0);
        assert_eq!(extra_value(Some("off")), 0);
        assert_eq!(extra_value(Some(" 16 ")), 16);
        assert_eq!(extra_value(Some("100000")), EXTRA_MOST);
    }

    #[test]
    fn a_window_packs_its_fields() {
        let w = Window::of([2000, 300, 150, 40, 0, 1600, 100, 900, 400]);
        assert_eq!(w.submitted, 20.0);
        assert_eq!(w.extra, 16.0);
        let w = Window { longest: 5, ..w };
        assert_eq!(w.fields(), [200, 30 | 160 << 32, 15, 4 | 5 << 32]);
    }

    // Idle-2 lane LISTS: the sent lists split into drawn, commands with no draw, barriers alone and the rest.
    #[test]
    fn the_sent_lists_split_by_what_they_hold() {
        // 20 submitted, 3 left out, 17 sent: 9 drawn, 4 with commands, 1.5 barriers alone, 2.5 the rest.
        let w = Window::of([2000, 300, 150, 0, 0, 0, 100, 900, 400]);
        assert_eq!((w.drawn, w.commands_no_draw), (9.0, 4.0));
        assert!((w.rest() - 2.5).abs() < 1e-9, "{}", w.rest());
        assert_eq!(w.shapes(ExtraKind::Copy), [170, 90, 40, 15 | 2 << 32]);
        assert_eq!(w.shapes(ExtraKind::Off)[3], 15);
        // Never below 0 where the counts of one window cross a line.
        let odd = Window { drawn: 50.0, ..w };
        assert_eq!(odd.rest(), 0.0);
    }

    #[test]
    fn a_list_with_a_copy_and_no_draw_is_one_of_commands() {
        assert!(commands_without_draw(true, false));
        assert!(!commands_without_draw(true, true));
        assert!(!commands_without_draw(false, false));
    }
}
