//! Input-to-present latency, measured (`MUD_LATENCY=1`; off by default, in
//! every build; 2026-12-11, the speed list's frame-generation latency item).
//!
//! Each of the title's frames gets a number at its in-game tick and keeps it
//! on its way to the screen, by the same places Reflex's numbers take
//! (`crate::reflex`; the app places the title's hooks for either): the
//! update thread's tick ([`tick_begin`]) and heap flip ([`frame_built`]),
//! the render thread's posting of the frame's token ([`frame_posted`]), the
//! submit thread's origin event ([`submit_begin`], `crate::frame`) and the
//! title's present ([`title_present`], `crate::queue`), where it is tied to
//! the present's own number ([`title_frame`]). Our line ([`line_shows`]),
//! our `Present` ([`presenting`], [`presented`], `crate::host`) and our
//! pacer of in-between frames ([`paced`], `crate::host::multi`, whose thread
//! presents the in-between frame and then the real one) find the frame by
//! that number, which every present of ours carries. Times are taken at
//! each place:
//!
//! - the title's first input read in the tick ([`input_read`],
//!   `mudskipper-hle`'s `GetCurrentReading`), after the holds before it
//!   (Anti-Lag 2, `crate::lowlag`), whose length is taken too;
//! - the tick's heap flip and end, the render thread's token, the origin
//!   event, the title's present call and its return (it waits there for our
//!   line, `MUD_SUBMIT_FRAMES`);
//! - our line reaching the present, our pacer taking it, our `Present`s
//!   (the in-between frame's call, the real frame's call and return);
//! - the card done with the real present's copy (the host fence, waited for
//!   by a thread of this module);
//! - the frames handed to the system: the swap chain's own `Present` calls,
//!   seen by a hook on DXGI's swap chain class (its `Present` and `Present1`,
//!   placed with the switch only). With frame generation the first frame
//!   made with the input is an in-between one (FFX's, or our pacer's), shown
//!   before the real one.
//!
//! Every 5 s a line gives, over the frames of those 5 s, the median and the
//! 90th percentile of the time from the input read to the first frame made
//! with it and to the real frame handed over, and of each stretch of the
//! way. Nothing changes but the times taken (a few atomics a frame with the
//! switch off).

use std::cell::Cell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{ID3D12CommandQueue, ID3D12Fence};
use windows::Win32::Graphics::Dxgi::IDXGIFactory2;

/// Whether the latency is measured (`MUD_LATENCY=1`).
pub fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("MUD_LATENCY");
        if on {
            tracing::info!(
                "latency (MUD_LATENCY): each frame's input read to the frames made with it handed to the system is measured; a line every 5 s"
            );
        }
        on
    })
}

/// Whether the frames' numbers are kept from the tick on (the app places the
/// title's hooks for it): for the measurement.
pub fn chain_on() -> bool {
    wanted()
}

/// The time now where the latency is measured, for [`input_read`].
pub fn now_if_wanted() -> Option<Instant> {
    wanted().then(Instant::now)
}

/// One frame's times on its way.
#[derive(Clone, Copy, Debug, Default)]
struct Record {
    id: u64,
    /// The title's present's number (`crate::queue`; 0 before it).
    frame: u64,
    tick: Option<Instant>,
    /// The first input read in the tick, and one just before it (outside
    /// any tick), taken where the tick has none.
    input: Option<Instant>,
    input_before: Option<Instant>,
    held: Option<Duration>,
    /// The update thread's heap flip and the tick's end.
    built: Option<Instant>,
    tick_end: Option<Instant>,
    /// The render thread's token posted (it begins the frame).
    posted: Option<Instant>,
    origin: Option<Instant>,
    called: Option<Instant>,
    returned: Option<Instant>,
    /// Our line reaching the present, and our pacer taking the frame.
    reached: Option<Instant>,
    taken: Option<Instant>,
    /// The in-between frame's present of ours (our pacer's) called.
    first_line: Option<Instant>,
    /// The real frame's present of ours called and returned.
    line: Option<Instant>,
    line_back: Option<Instant>,
    /// An in-between frame (FFX's or our pacer's) was shown before it.
    generated: bool,
    /// Whether the card's end of the present's copy is waited for, and when
    /// it came.
    awaits_card: bool,
    card: Option<Instant>,
    /// The first frame made with the input handed to the system (an
    /// in-between one, or the real one), and the real frame.
    first_shown: Option<Instant>,
    shown: Option<Instant>,
    /// How long the real frame's system `Present` took.
    shown_in: Option<Duration>,
}

/// Frames on their way, oldest first.
static RECORDS: Mutex<VecDeque<Record>> = Mutex::new(VecDeque::new());
/// Records kept at most (older ones are let go unfinished).
const KEPT: usize = 64;

fn records() -> std::sync::MutexGuard<'static, VecDeque<Record>> {
    RECORDS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Opens frame `id`'s record.
fn open(id: u64, f: impl FnOnce(&mut Record)) {
    let mut record = Record { id, ..Record::default() };
    f(&mut record);
    let mut all = records();
    all.push_back(record);
    while all.len() > KEPT {
        all.pop_front();
        COUNTS[LOST].fetch_add(1, Relaxed);
    }
}

/// Changes frame `id`'s record, if it is kept.
fn with(id: u64, f: impl FnOnce(&mut Record)) {
    if id == 0 {
        return;
    }
    if let Some(r) = records().iter_mut().rev().find(|r| r.id == id) {
        f(r);
    }
}

/// The counter the frames' numbers come from (the first is 1).
static NEXT: AtomicU64 = AtomicU64::new(0);

fn number() -> u64 {
    NEXT.fetch_add(1, Relaxed) + 1
}

/// The tick being run (0: none), the last one whose heaps flipped, the one
/// built and not begun by the render thread, and the one whose input read
/// was taken.
static TICK: AtomicU64 = AtomicU64::new(0);
static FLIPPED: AtomicU64 = AtomicU64::new(0);
static BUILT: AtomicU64 = AtomicU64::new(0);
static INPUT_FOR: AtomicU64 = AtomicU64::new(0);
/// An input read outside a tick (us since [`epoch`], 0: none), given to the
/// next tick if it comes soon.
static PENDING_INPUT_US: AtomicU64 = AtomicU64::new(0);
/// Frames posted by the render thread and not begun by the submit thread
/// (0: one no tick gave), and the frame the submit thread is in.
static POSTED: Mutex<VecDeque<u64>> = Mutex::new(VecDeque::new());
static CURRENT: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// The present of ours this thread is making: its frame, and whether it
    /// is our pacer's in-between frame.
    static PRESENTING: Cell<(u64, bool)> = const { Cell::new((0, false)) };
}

fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

/// The title's update thread begins a game tick (after Reflex's sleep, where
/// it is on).
pub fn tick_begin() {
    if !chain_on() {
        return;
    }
    let id = number();
    let now = Instant::now();
    TICK.store(id, Relaxed);
    COUNTS[TICKS].fetch_add(1, Relaxed);
    // An input read just before the tick is the tick's.
    let pending = PENDING_INPUT_US.swap(0, Relaxed);
    let before = (pending != 0)
        .then(|| epoch() + Duration::from_micros(pending))
        .filter(|&t| now.saturating_duration_since(t) < Duration::from_millis(50));
    open(id, |r| {
        r.tick = Some(now);
        r.input_before = before;
    });
}

/// The tick [`tick_begin`] opened has returned.
pub fn tick_end() {
    if chain_on() {
        let id = TICK.swap(0, Relaxed);
        let now = Instant::now();
        with(id, |r| r.tick_end = Some(now));
    }
}

/// The title reads its input (`GetCurrentReading`); `before` is when the
/// call came, before the holds ([`now_if_wanted`]). The first read of a
/// tick is the frame's.
pub fn input_read(before: Option<Instant>) {
    let Some(before) = before else { return };
    let id = TICK.load(Relaxed);
    let now = Instant::now();
    if id == 0 {
        COUNTS[OUTSIDE].fetch_add(1, Relaxed);
        let us = now.saturating_duration_since(epoch()).as_micros() as u64 + 1;
        let _ = PENDING_INPUT_US.compare_exchange(0, us, Relaxed, Relaxed);
        return;
    }
    if INPUT_FOR.swap(id, Relaxed) == id {
        return;
    }
    with(id, |r| {
        r.input = Some(now);
        r.held = Some(now.saturating_duration_since(before));
    });
}

/// The update thread flips the frame heaps: the tick's frame is built.
pub fn frame_built() {
    if !chain_on() {
        return;
    }
    let frame = TICK.load(Relaxed);
    if frame != 0 && FLIPPED.swap(frame, Relaxed) != frame {
        BUILT.store(frame, Relaxed);
        let now = Instant::now();
        with(frame, |r| r.built = Some(now));
    }
}

/// The render thread posts a frame's token item (0: a new frame, whose item
/// the submit thread runs as the origin event).
pub fn frame_posted(token: u64) {
    if !chain_on() {
        return;
    }
    let built = BUILT.swap(0, Relaxed);
    if token != 0 {
        return;
    }
    let now = Instant::now();
    with(built, |r| r.posted = Some(now));
    let mut posted = POSTED.lock().unwrap_or_else(PoisonError::into_inner);
    posted.push_back(built);
    while posted.len() > 4 {
        posted.pop_front();
    }
}

/// The submit thread begins a frame at the origin event: the oldest posted
/// one, or one of its own.
pub(crate) fn submit_begin() {
    if !chain_on() {
        return;
    }
    let now = Instant::now();
    let posted = POSTED.lock().unwrap_or_else(PoisonError::into_inner).pop_front().unwrap_or(0);
    let id = if posted != 0 {
        with(posted, |r| r.origin = Some(now));
        posted
    } else {
        let id = number();
        open(id, |r| r.origin = Some(now));
        id
    };
    CURRENT.store(id, Relaxed);
}

/// The title presents: its frame's number for [`line_shows`] (0 with the
/// switch off).
pub(crate) fn title_present() -> u64 {
    if !wanted() {
        return 0;
    }
    let now = Instant::now();
    match CURRENT.swap(0, Relaxed) {
        0 => {
            let id = number();
            open(id, |r| r.called = Some(now));
            id
        }
        id => {
            with(id, |r| r.called = Some(now));
            id
        }
    }
}

/// The title's present of frame `id` has the present's number `frame`.
pub(crate) fn title_frame(id: u64, frame: u64) {
    with(id, |r| r.frame = frame);
}

/// The frame of the title's present numbered `frame` (0: not kept).
fn by_present(frame: u64) -> u64 {
    if frame == 0 {
        return 0;
    }
    records().iter().rev().find(|r| r.frame == frame).map_or(0, |r| r.id)
}

/// The title's present call of frame `id` returns.
pub(crate) fn title_returned(id: u64) {
    let now = Instant::now();
    with(id, |r| r.returned = Some(now));
}

/// Our line's thread reaches the present of frame `id`.
pub(crate) fn line_shows(id: u64) {
    if wanted() {
        let now = Instant::now();
        with(id, |r| r.reached = Some(now));
    }
}

/// Our pacer of in-between frames took the title's present numbered
/// `frame` (`crate::host::multi`): its thread presents it.
pub(crate) fn paced(frame: u64) {
    // (Anti-Lag 2's mark of the frame's end, `MUD_ANTILAG_FG_MARKS`: the
    // frame's work is submitted.)
    crate::antilag::end_of_rendering();
    if !wanted() {
        return;
    }
    let now = Instant::now();
    with(by_present(frame), |r| r.taken = Some(now));
}

thread_local! {
    /// Our `Present` under way on this thread, for the swap chain's own
    /// present made inside it: its frame, whether it is our pacer's
    /// in-between frame, and whether the system's present was seen yet.
    ///
    /// (Until 2026-12-12 our presents waited in a queue, oldest first, for
    /// the system's presents to take them in turn. Presents of ours the hook
    /// did not see (83 at drive E's hitch at 10:22:13) left it 16 entries
    /// behind for good, its cap: every frame then took the system's present
    /// of the frame 8 later as its own, and "card done → real frame handed
    /// over" read 185-300 ms from then on. The swap chain's present is made
    /// inside ours, on our thread: it is ours by the thread, and one not seen
    /// is said and costs nothing after it.)
    static OURS_HERE: Cell<Option<(u64, bool, bool)>> = const { Cell::new(None) };
}

/// Our presents so far, and whether the hook on DXGI's presents turned out
/// to see none of them (then frames count as shown at our return).
static OURS: AtomicU64 = AtomicU64::new(0);
static BLIND: AtomicBool = AtomicBool::new(false);

/// Whether the swap chain's own presents are seen.
fn hooked() -> bool {
    os::installed() && !BLIND.load(Relaxed)
}

/// Our `Present` is called for the title's present numbered `frame`: on our
/// pacer's thread its in-between frame (or a gap frame, shown before the
/// late real one) or its real one, else on our line.
pub(crate) fn presenting(frame: u64) {
    let pacer = crate::host::multi::pacing();
    let between = pacer && crate::host::multi::shown() != crate::framegen::Shown::Real;
    if !pacer {
        // (Anti-Lag 2's mark of the frame's end, `MUD_ANTILAG_FG_MARKS`.)
        crate::antilag::end_of_rendering();
    }
    let id = if wanted() { by_present(frame) } else { 0 };
    PRESENTING.set((id, between));
    if wanted() {
        let now = Instant::now();
        with(id, |r| {
            if between {
                r.first_line.get_or_insert(now);
            } else {
                r.line = Some(now);
            }
        });
    }
    if hooked() {
        OURS_HERE.set(Some((id, between, false)));
    }
}

/// Our `Present` returned (`ok`: it succeeded); `fence` reaches `value` when
/// the card has run the present's copy (none: not known).
pub(crate) fn presented(ok: bool, fence: Option<(&ID3D12Fence, u64)>) {
    let (id, between) = PRESENTING.replace((0, false));
    // The system's present of this one of ours not seen: said; nothing
    // after it is taken for it.
    if let Some((_, _, false)) = OURS_HERE.take()
        && hooked()
    {
        COUNTS[UNMATCHED].fetch_add(1, Relaxed);
    }
    if !wanted() {
        return;
    }
    let now = Instant::now();
    if OURS.fetch_add(1, Relaxed) == 300 && os::installed() && OS_EVER.load(Relaxed) == 0 {
        BLIND.store(true, Relaxed);
        tracing::warn!(
            "latency (MUD_LATENCY): the hook on DXGI's presents saw none of 300; frames count as shown when our Present returns"
        );
    }
    let hooked = hooked();
    if between {
        if !hooked {
            with(id, |r| {
                r.first_shown.get_or_insert(now);
                r.generated = true;
            });
        }
        return;
    }
    let card = fence.filter(|&(_, value)| value != 0 && ok);
    with(id, |r| {
        r.line_back = Some(now);
        r.awaits_card = card.is_some();
        if !hooked {
            // No hook: the frame counts as handed over at our return.
            r.shown = Some(now);
            r.first_shown.get_or_insert(now);
        }
    });
    if let Some((fence, value)) = card {
        card_wait(id, fence, value);
    }
    finish(id);
}

/// A fence of ours, for the card's waiting thread.
struct Fence(ID3D12Fence);
// SAFETY: D3D12 fences are free-threaded.
unsafe impl Send for Fence {}

/// Frame `id`'s copy is run when `fence` reaches `value`: a thread of ours
/// waits for it and takes the time.
fn card_wait(id: u64, fence: &ID3D12Fence, value: u64) {
    static WAITS: OnceLock<Option<Mutex<std::sync::mpsc::Sender<(u64, Fence, u64)>>>> = OnceLock::new();
    let Some(waits) = WAITS.get_or_init(|| {
        let (send, take) = std::sync::mpsc::channel::<(u64, Fence, u64)>();
        std::thread::Builder::new()
            .name("mudskipper latency: the card".into())
            .spawn(move || card_waiter(take))
            .map_err(|e| tracing::warn!(error = %e, "latency (MUD_LATENCY): no thread to wait for the card; its times are left out"))
            .ok()
            .map(|_| Mutex::new(send))
    }) else {
        return;
    };
    let _ = waits.lock().unwrap_or_else(PoisonError::into_inner).send((id, Fence(fence.clone()), value));
}

fn card_waiter(take: std::sync::mpsc::Receiver<(u64, Fence, u64)>) {
    use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
    // SAFETY: a plain event of our own.
    let Ok(event) = (unsafe { CreateEventW(None, false, false, None) }) else {
        return;
    };
    for (id, Fence(fence), value) in take {
        // SAFETY: a live fence and this thread's event.
        unsafe {
            if fence.GetCompletedValue() < value && fence.SetEventOnCompletion(value, event).is_ok() {
                WaitForSingleObject(event, INFINITE);
            }
        }
        let now = Instant::now();
        with(id, |r| r.card = Some(now));
        finish(id);
    }
}

/// The swap chain's own `Present` is about to be called with `flags`: for
/// Anti-Lag 2's frame type, whether the frame is an in-between one.
fn os_before(flags: u32) -> Option<bool> {
    if flags & DXGI_PRESENT_TEST != 0 {
        return None;
    }
    OURS_HERE.get().map(|(_, between, _)| between)
}

/// The swap chain's own presents ever seen.
static OS_EVER: AtomicU64 = AtomicU64::new(0);

/// `DXGI_PRESENT_TEST`: a present that shows nothing.
const DXGI_PRESENT_TEST: u32 = 1;

/// The swap chain's own `Present` returned `hr` (`sync`, `flags`), called
/// at `called`.
fn os_after(sync: u32, flags: u32, called: Instant, hr: i32) {
    if flags & DXGI_PRESENT_TEST != 0 {
        return;
    }
    let now = Instant::now();
    COUNTS[OS_PRESENTS].fetch_add(1, Relaxed);
    OS_EVER.fetch_add(1, Relaxed);
    // How the system's presents are asked for (said when it changes): the
    // sync interval and the flags (0x200: tearing allowed).
    static MODE: AtomicU64 = AtomicU64::new(u64::MAX);
    let mode = u64::from(sync) << 32 | u64::from(flags);
    if MODE.swap(mode, Relaxed) != mode {
        tracing::info!(sync, flags = format_args!("{flags:#x}"), "the swap chain's own presents (DXGI_PRESENT_ALLOW_TEARING is 0x200)");
    }
    let mut here = OURS_HERE.get();
    let shown = shown_here(&mut here, hr >= 0);
    OURS_HERE.set(here);
    match shown {
        Shown::Between(id) => {
            COUNTS[OS_GENERATED].fetch_add(1, Relaxed);
            with(id, |r| {
                r.first_shown.get_or_insert(now);
                r.generated = true;
            });
        }
        Shown::Real(id) => {
            with(id, |r| {
                r.shown = Some(now);
                r.shown_in = Some(now.saturating_duration_since(called));
                r.first_shown.get_or_insert(now);
            });
            finish(id);
        }
        Shown::Unexpected => {
            COUNTS[UNEXPECTED].fetch_add(1, Relaxed);
        }
        Shown::Failed => {}
    }
}

/// What one of the swap chain's own presents showed.
#[derive(Debug, PartialEq, Eq)]
enum Shown {
    /// An in-between frame (FFX's, or our pacer's) before the real one of
    /// the frame with this number.
    Between(u64),
    /// The real frame of the frame with this number.
    Real(u64),
    /// No present of ours under way on this thread, or one whose system
    /// present was seen already.
    Unexpected,
    /// The system's present failed (a refused flag, retried): nothing shown.
    Failed,
}

/// The swap chain's own present returned (`ok`: it succeeded) inside our
/// present under way on this thread (`here`, [`OURS_HERE`], marked seen):
/// what it showed.
fn shown_here(here: &mut Option<(u64, bool, bool)>, ok: bool) -> Shown {
    match here {
        Some((id, between, seen @ false)) => {
            if !ok {
                return Shown::Failed;
            }
            *seen = true;
            if *between { Shown::Between(*id) } else { Shown::Real(*id) }
        }
        _ => Shown::Unexpected,
    }
}

/// Counted since the last line.
const TICKS: usize = 0;
const OUTSIDE: usize = 1;
const LOST: usize = 2;
const UNMATCHED: usize = 3;
const UNEXPECTED: usize = 4;
const OS_PRESENTS: usize = 5;
const OS_GENERATED: usize = 6;
const HELD: usize = 7;
const HELD_US: usize = 8;
static COUNTS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];
static HELD_MOST_US: AtomicU64 = AtomicU64::new(0);

/// Anti-Lag 2's per-frame update held the title for `held`.
pub(crate) fn al2_held(held: Duration) {
    let us = held.as_micros() as u64;
    COUNTS[HELD].fetch_add(1, Relaxed);
    COUNTS[HELD_US].fetch_add(us, Relaxed);
    HELD_MOST_US.fetch_max(us, Relaxed);
}

/// The stretches of a frame's way, as the line names them.
const STRETCHES: [&str; 19] = [
    "the input read to the first frame made with it handed to the system (an in-between one with frame generation)",
    "the input read to the real frame handed to the system",
    "the tick's start to the real frame (frames with no input read in their tick too)",
    "the holds before the input read (Anti-Lag 2, MUD_FRAME_LATENCY, MUD_INPUT_LATE)",
    "the input read to the heap flip (the tick's simulation)",
    "the heap flip to the tick's end",
    "the heap flip to the render thread's token (the frame waits for the render thread)",
    "the token to the origin event (the frame waits for the submit thread)",
    "the origin event to the title's present",
    "the title's present waiting for our line",
    "the title's present to our line reaching it (the line's work before it)",
    "our line reaching the present to our pacer taking the frame",
    "our pacer taking the frame to its in-between present",
    "our line reaching the present to our real Present",
    "inside our real Present",
    "our real Present to the card done with its copy",
    "the card done to the real frame handed to the system",
    "the first frame handed over to the real one",
    "the system's Present of the real frame",
];

/// One finished frame's stretches (ms; none where a time is missing).
fn stretches(r: &Record) -> [Option<f32>; 19] {
    let ms = |a: Option<Instant>, b: Option<Instant>| -> Option<f32> {
        let (a, b) = (a?, b?);
        Some(if b >= a { (b - a).as_secs_f32() * 1e3 } else { -((a - b).as_secs_f32() * 1e3) })
    };
    let hold_from = if r.card.is_some() { r.card } else { r.line_back };
    let input = r.input.or(r.input_before);
    [
        ms(input, r.first_shown),
        ms(input, r.shown),
        ms(r.tick, r.shown),
        r.held.map(|d| d.as_secs_f32() * 1e3),
        ms(input, r.built),
        ms(r.built, r.tick_end),
        ms(r.built, r.posted),
        ms(r.posted, r.origin),
        ms(r.origin, r.called),
        ms(r.called, r.returned),
        ms(r.called, r.reached),
        ms(r.reached, r.taken),
        ms(r.taken, r.first_line),
        ms(r.reached, r.line),
        ms(r.line, r.line_back),
        ms(r.line, r.card),
        ms(hold_from, r.shown),
        ms(r.first_shown, r.shown),
        r.shown_in.map(|d| d.as_secs_f32() * 1e3),
    ]
}

/// The line's sums.
struct Sums {
    since: Instant,
    frames: u32,
    generated: u32,
    values: Vec<Vec<f32>>,
    last_shown: Option<Instant>,
    intervals: Vec<f32>,
}

static SUMS: Mutex<Option<Sums>> = Mutex::new(None);

/// Frame `id`'s record is taken for the line once its real frame was handed
/// over, our `Present` returned and the card's time (if waited for) came.
fn finish(id: u64) {
    if id == 0 {
        return;
    }
    let record = {
        let mut all = records();
        let Some(at) = all.iter().rposition(|r| r.id == id) else { return };
        let r = &all[at];
        if r.shown.is_none() || r.line_back.is_none() || (r.awaits_card && r.card.is_none()) {
            return;
        }
        all.remove(at)
    };
    let Some(record) = record else { return };
    let mut sums = SUMS.lock().unwrap_or_else(PoisonError::into_inner);
    let now = Instant::now();
    let s = sums.get_or_insert_with(|| Sums {
        since: now,
        frames: 0,
        generated: 0,
        values: vec![Vec::new(); STRETCHES.len()],
        last_shown: None,
        intervals: Vec::new(),
    });
    s.frames += 1;
    s.generated += u32::from(record.generated);
    for (values, value) in s.values.iter_mut().zip(stretches(&record)) {
        if let Some(v) = value {
            values.push(v);
        }
    }
    if let (Some(last), Some(shown)) = (s.last_shown, record.shown) {
        s.intervals.push(shown.saturating_duration_since(last).as_secs_f32() * 1e3);
    }
    s.last_shown = record.shown;
    if now.saturating_duration_since(s.since) >= Duration::from_secs(5) {
        say(s);
        s.since = now;
        s.frames = 0;
        s.generated = 0;
        s.values.iter_mut().for_each(Vec::clear);
        s.intervals.clear();
    }
}

/// The median and 90th percentile of `values` (sorted here).
fn spread(values: &mut [f32]) -> Option<(f32, f32)> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f32::total_cmp);
    let at = |q: f32| values[((values.len() - 1) as f32 * q).round() as usize];
    Some((at(0.5), at(0.9)))
}

/// The line every 5 s.
fn say(s: &mut Sums) {
    let counts: Vec<u64> = COUNTS.iter().map(|c| c.swap(0, Relaxed)).collect();
    let parts: Vec<String> = STRETCHES
        .iter()
        .zip(s.values.iter_mut())
        .filter_map(|(name, values)| {
            let n = values.len();
            spread(values).map(|(median, p90)| format!("{name}: {median:.1} ms (90% {p90:.1}; {n} frames)"))
        })
        .collect();
    let interval = spread(&mut s.intervals).map_or_else(|| "none".to_owned(), |(m, p)| format!("{m:.1} ms (90% {p:.1})"));
    let held_most = HELD_MOST_US.swap(0, Relaxed);
    tracing::info!(
        "latency (MUD_LATENCY), the last 5 s: {} frames, {} with an in-between frame before them; real frames handed over every \
         {interval}; {}; ticks {}, input reads outside a tick {}; the system's presents {}, {} of them in-between frames ({} not \
         of a present of ours, {} of ours not seen there, {} frames let go unfinished); Anti-Lag 2 {} (its updates held the \
         title {} times, {:.2} ms on average, at most {:.2}; frame generation marks {}); the end: {}",
        s.frames,
        s.generated,
        parts.join("; "),
        counts[TICKS],
        counts[OUTSIDE],
        counts[OS_PRESENTS],
        counts[OS_GENERATED],
        counts[UNEXPECTED],
        counts[UNMATCHED],
        counts[LOST],
        if crate::antilag::active() { "on" } else { "off" },
        counts[HELD],
        counts[HELD_US] as f64 / 1000.0 / counts[HELD].max(1) as f64,
        held_most as f64 / 1000.0,
        crate::antilag::marks_said(),
        if hooked() { "the swap chain's own Present (hooked)" } else { "our Present's return (no hook)" },
    );
}

/// Before our swap chain is made (`factory`, `queue`): the hook on DXGI's
/// swap chain presents, where the latency is measured or Anti-Lag 2's frame
/// types are sent (`crate::antilag::fg_marks`).
pub(crate) fn before_swap_chain(factory: &IDXGIFactory2, queue: &ID3D12CommandQueue) {
    if !(wanted() || crate::antilag::fg_marks_armed()) || os::installed() {
        return;
    }
    match os::install(factory, queue) {
        Ok(()) => tracing::info!(
            "DXGI's swap chain presents are seen (the class's Present and Present1; MUD_LATENCY, MUD_ANTILAG_FG_MARKS)"
        ),
        Err(why) => tracing::warn!(
            "DXGI's swap chain presents are not seen ({why}): MUD_LATENCY counts frames as shown when our Present returns, \
             MUD_ANTILAG_FG_MARKS sends no frame types"
        ),
    }
}

/// The hook on DXGI's swap chain class: its table's `Present` and
/// `Present1`, taken from a small swap chain of ours for composition (no
/// window), which is then let go. Every swap chain of the class goes through
/// it (FFX's real one too).
mod os {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
    use windows::Win32::Graphics::Dxgi::{
        DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
        IDXGISwapChain1,
    };
    use windows::core::Interface;

    type Present = unsafe extern "system" fn(*mut c_void, u32, u32) -> i32;
    type Present1 = unsafe extern "system" fn(*mut c_void, u32, u32, *const c_void) -> i32;

    /// The functions as they were.
    static PRESENT: AtomicUsize = AtomicUsize::new(0);
    static PRESENT1: AtomicUsize = AtomicUsize::new(0);
    static INSTALLED: AtomicBool = AtomicBool::new(false);

    /// `IDXGISwapChain::Present` and `IDXGISwapChain1::Present1`'s places in
    /// the table.
    const AT_PRESENT: usize = 8;
    const AT_PRESENT1: usize = 22;

    pub(super) fn installed() -> bool {
        INSTALLED.load(Relaxed)
    }

    unsafe extern "system" fn present(this: *mut c_void, sync: u32, flags: u32) -> i32 {
        // SAFETY: the function as it was, stored before the table pointed here.
        let original: Present = unsafe { std::mem::transmute::<usize, Present>(PRESENT.load(std::sync::atomic::Ordering::Acquire)) };
        let between = os_before(flags);
        crate::antilag::frame_type(between);
        let called = Instant::now();
        // SAFETY: the caller's own call, passed on.
        let hr = unsafe { original(this, sync, flags) };
        os_after(sync, flags, called, hr);
        hr
    }

    unsafe extern "system" fn present1(this: *mut c_void, sync: u32, flags: u32, parameters: *const c_void) -> i32 {
        // SAFETY: as above.
        let original: Present1 = unsafe { std::mem::transmute::<usize, Present1>(PRESENT1.load(std::sync::atomic::Ordering::Acquire)) };
        let between = os_before(flags);
        crate::antilag::frame_type(between);
        let called = Instant::now();
        // SAFETY: the caller's own call, passed on.
        let hr = unsafe { original(this, sync, flags, parameters) };
        os_after(sync, flags, called, hr);
        hr
    }

    pub(super) fn install(factory: &IDXGIFactory2, queue: &ID3D12CommandQueue) -> Result<(), String> {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: 16,
            Height: 16,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            ..Default::default()
        };
        // SAFETY: a plain swap chain for composition on our queue.
        let chain: IDXGISwapChain1 = unsafe { factory.CreateSwapChainForComposition(queue, &desc, None) }
            .map_err(|e| format!("no swap chain to find the class's table by: {e}"))?;
        // SAFETY: a COM object's first word is its table.
        let table = unsafe { *(chain.as_raw() as *const *mut usize) };
        // SAFETY: the table of a live DXGI swap chain, which has both places.
        unsafe {
            patch(table, AT_PRESENT, present as *const () as usize, &PRESENT)?;
            patch(table, AT_PRESENT1, present1 as *const () as usize, &PRESENT1)?;
        }
        INSTALLED.store(true, Relaxed);
        Ok(())
    }

    /// Points `table[at]` at `hook`, the function it held kept in `original`.
    ///
    /// # Safety
    /// `table` is a live COM table with a function at `at`.
    unsafe fn patch(table: *mut usize, at: usize, hook: usize, original: &AtomicUsize) -> Result<(), String> {
        use windows_sys::Win32::System::Memory::{PAGE_PROTECTION_FLAGS, PAGE_READWRITE, VirtualProtect};
        // SAFETY: by the contract.
        let slot = unsafe { table.add(at) };
        // SAFETY: as above.
        if unsafe { slot.read_volatile() } == hook {
            return Ok(());
        }
        let mut was: PAGE_PROTECTION_FLAGS = 0;
        // SAFETY: one pointer of a table in a loaded module.
        if unsafe { VirtualProtect(slot.cast(), size_of::<usize>(), PAGE_READWRITE, &mut was) } == 0 {
            return Err(format!("the table's place {at} could not be written"));
        }
        // SAFETY: as above; the function as it was is kept before the place
        // points at the hook.
        unsafe {
            original.store(slot.read_volatile(), std::sync::atomic::Ordering::Release);
            slot.write_volatile(hook);
            let mut back: PAGE_PROTECTION_FLAGS = 0;
            VirtualProtect(slot.cast(), size_of::<usize>(), was, &mut back);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stretches_are_taken_between_the_times_a_frame_has() {
        let t0 = Instant::now();
        let at = |ms: u64| Some(t0 + Duration::from_millis(ms));
        let r = Record {
            id: 1,
            tick: at(0),
            input: at(2),
            held: Some(Duration::from_millis(1)),
            built: at(6),
            tick_end: at(7),
            posted: at(10),
            origin: at(20),
            called: at(30),
            returned: at(45),
            reached: at(48),
            taken: at(49),
            first_line: at(55),
            line: at(65),
            line_back: at(66),
            generated: true,
            awaits_card: true,
            card: at(68),
            first_shown: at(56),
            shown: at(70),
            shown_in: Some(Duration::from_micros(500)),
            ..Record::default()
        };
        let s = stretches(&r);
        let want = [54.0, 68.0, 70.0, 1.0, 4.0, 1.0, 4.0, 10.0, 10.0, 15.0, 18.0, 1.0, 6.0, 17.0, 1.0, 3.0, 2.0, 14.0, 0.5];
        for (i, (got, want)) in s.iter().zip(want).enumerate() {
            assert!(got.is_some_and(|v| (v - want).abs() < 0.01), "stretch {i}: {got:?} against {want}");
        }
        // The card done before our Present was called: a negative stretch.
        let early = Record { card: at(63), ..r };
        assert!(stretches(&early)[15].is_some_and(|v| (v + 2.0).abs() < 0.01));
        // No card time: the hold is from our Present's return.
        let no_card = Record { card: None, ..r };
        assert!(stretches(&no_card)[16].is_some_and(|v| (v - 4.0).abs() < 0.01));
        assert_eq!(stretches(&Record::default()), [None; 19]);
        // No read in the tick: the one just before it.
        let before = Record { input: None, input_before: at(1), ..r };
        assert!(stretches(&before)[1].is_some_and(|v| (v - 69.0).abs() < 0.01));
    }

    /// The system's presents are ours by the thread: a present of ours
    /// whose system present was never seen (drive E's hitch) leaves no
    /// offset behind it, and a refused one retried counts once.
    #[test]
    fn the_systems_presents_are_matched_to_ours_by_the_thread() {
        let mut shown = Vec::new();
        // Our pacer's in-between frame of 10, then its real one.
        for (id, between) in [(10, true), (10, false)] {
            let mut here = Some((id, between, false));
            shown.push(shown_here(&mut here, true));
            // A second system present inside the same one of ours.
            shown.push(shown_here(&mut here, true));
        }
        // Ours of 11 to 30 never seen there; then 31, whose first try was
        // refused (tearing) and retried.
        let mut here = Some((31, false, false));
        shown.push(shown_here(&mut here, false));
        shown.push(shown_here(&mut here, true));
        // None of ours under way on this thread.
        shown.push(shown_here(&mut None, true));
        assert_eq!(
            shown,
            [
                Shown::Between(10),
                Shown::Unexpected,
                Shown::Real(10),
                Shown::Unexpected,
                Shown::Failed,
                Shown::Real(31),
                Shown::Unexpected,
            ]
        );
        assert_eq!(here, Some((31, false, true)));
    }

    #[test]
    fn spread_gives_the_median_and_the_90th_percentile() {
        let mut v: Vec<f32> = (1..=10).map(|n| n as f32).collect();
        assert_eq!(spread(&mut v), Some((6.0, 9.0)));
        assert_eq!(spread(&mut []), None);
    }
}
