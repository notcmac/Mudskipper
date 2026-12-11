//! Diagnostics of the waste survey (docs/amd-upgrade/plan-waste.md, run
//! R-W1): who holds a slot's lock long (W1, `MUD_SLOT_HOLDER=1`), what the
//! descriptors the slots get are and how they are made (W5, with
//! `MUD_THIN_PROFILE=1`), and why a table's constant buffer is not read in
//! place (W3, `MUD_CBV_AFRESH_WHY=1`). Each is off by default and costs a
//! cached switch's look when off; none changes what is made.

use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// Whether `MUD_SLOT_HOLDER=1`: holds of a slot's lock
/// (`crate::descriptor::host` `Made::lock`) of a millisecond or more are
/// timed and said, with where the lock was taken, the thread, and its
/// longest step under it.
///
/// Why: the heaviest list waits 7-21 ms for one slot's lock in 12-24 % of
/// the world's seconds (survey W1); a translating thread holds a slot for
/// about a microsecond, so the holder is another thread, and what it does
/// under the lock is not known.
pub(crate) fn slot_holder() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_SLOT_HOLDER"))
}

/// A slot's lock this thread holds ([`slot_holder`]).
#[derive(Clone, Copy)]
struct Hold {
    since: Instant,
    site: &'static std::panic::Location<'static>,
    /// The step under way, and when it began.
    step: (&'static str, Instant),
    /// The longest step so far.
    longest: (&'static str, Duration),
}

thread_local! {
    static HOLD: Cell<Option<Hold>> = const { Cell::new(None) };
}

/// This thread took a slot's lock at `site`. Whether the hold is timed (the
/// switch is on and the thread held no other: an inner hold is part of the
/// outer one's).
pub(crate) fn took(site: &'static std::panic::Location<'static>) -> bool {
    if !slot_holder() {
        return false;
    }
    HOLD.with(|h| {
        if h.get().is_some() {
            return false;
        }
        let now = Instant::now();
        h.set(Some(Hold { since: now, site, step: ("taking", now), longest: ("", Duration::ZERO) }));
        true
    })
}

/// While this thread holds a slot's lock: the work under it is now `step`.
#[inline]
pub(crate) fn step(step: &'static str) {
    if !slot_holder() {
        return;
    }
    HOLD.with(|h| {
        if let Some(mut hold) = h.get() {
            let now = Instant::now();
            let took = now - hold.step.1;
            if took > hold.longest.1 {
                hold.longest = (hold.step.0, took);
            }
            hold.step = (step, now);
            h.set(Some(hold));
        }
    });
}

/// Holds of a millisecond or more since the last line, by where the lock was
/// taken, the longest step and the thread: count, microseconds, the most.
type Holds = std::collections::BTreeMap<(String, &'static str, String), (u64, u64, u64)>;
static HOLDS: Mutex<Option<Holds>> = Mutex::new(None);
/// Holds of 4 ms or more said one by one, since the start.
static SAID_LONG: AtomicU64 = AtomicU64::new(0);

/// Since the last line: waits for a slot's lock whose holder made the same
/// slot, and those whose holder made another slot under the same lock.
static WAITS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// [`slot_holder`]: a thread found a slot's lock held, by a holder making
/// the same slot (`same`) or another under that lock.
pub(crate) fn waited(same: bool) {
    WAITS[usize::from(!same)].fetch_add(1, Relaxed);
}

/// Since the last line (`MUD_SLOT_PREPARE` with [`slot_holder`]): a
/// texture's work done before a slot's lock, for draws and for other
/// threads: times, microseconds, the longest.
static PREPARED: [[AtomicU64; 3]; 2] = [const { [const { AtomicU64::new(0) }; 3] }; 2];

/// Times a texture's work done before a slot's lock (`crate::descriptor::host`
/// `prepare_outside`) while it lives.
pub(crate) struct Prepared(usize, Instant);

/// [`Prepared`] for a draw's slot (`for_draw`) or another thread's.
pub(crate) fn prepared(for_draw: bool) -> Prepared {
    Prepared(usize::from(!for_draw), Instant::now())
}

impl Drop for Prepared {
    fn drop(&mut self) {
        let us = self.1.elapsed().as_micros() as u64;
        let c = &PREPARED[self.0];
        c[0].fetch_add(1, Relaxed);
        c[1].fetch_add(us, Relaxed);
        c[2].fetch_max(us, Relaxed);
    }
}
/// When the last line was said (ms since the start).
static LINE_AT: AtomicU64 = AtomicU64::new(0);

/// This thread lets go of the slot's lock a timed hold took ([`took`]).
pub(crate) fn let_go() {
    let Some(mut hold) = HOLD.with(|h| h.take()) else { return };
    let now = Instant::now();
    let last = now - hold.step.1;
    if last > hold.longest.1 {
        hold.longest = (hold.step.0, last);
    }
    let held = now - hold.since;
    if held < Duration::from_millis(1) {
        return;
    }
    let thread = std::thread::current();
    let name = thread.name().unwrap_or("the title's").to_owned();
    let site = format!("{}:{}", hold.site.file().rsplit(['/', '\\']).next().unwrap_or(""), hold.site.line());
    let us = held.as_micros() as u64;
    {
        let mut holds = HOLDS.lock().unwrap_or_else(|e| e.into_inner());
        let e = holds.get_or_insert_with(Default::default).entry((site.clone(), hold.longest.0, name.clone())).or_insert((0, 0, 0));
        e.0 += 1;
        e.1 += us;
        e.2 = e.2.max(us);
    }
    if held >= Duration::from_millis(4) {
        let n = SAID_LONG.fetch_add(1, Relaxed) + 1;
        if n <= 32 || n.is_multiple_of(64) {
            tracing::warn!(
                n,
                held_ms = format_args!("{:.2}", held.as_secs_f64() * 1e3),
                site = %site,
                longest_step = hold.longest.0,
                step_ms = format_args!("{:.2}", hold.longest.1.as_secs_f64() * 1e3),
                thread = %name,
                translating = crate::list::thin::translating(),
                "a slot's lock held 4 ms or more (MUD_SLOT_HOLDER)"
            );
        }
    }
    let now_ms = crate::host::now_ms();
    let was = LINE_AT.load(Relaxed);
    if now_ms.saturating_sub(was) >= 10_000 && LINE_AT.compare_exchange(was, now_ms, Relaxed, Relaxed).is_ok() {
        let holds = HOLDS.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
        let mut rows: Vec<_> = holds.into_iter().collect();
        rows.sort_by_key(|(_, (_, total, _))| std::cmp::Reverse(*total));
        let text: Vec<String> = rows
            .iter()
            .take(16)
            .map(|((site, step, thread), (n, total, most))| {
                format!(
                    "{site} (longest step {}) on {thread}: {n} in {:.1} ms, the longest {:.1} ms",
                    if step.is_empty() { "none" } else { step },
                    *total as f64 / 1e3,
                    *most as f64 / 1e3
                )
            })
            .collect();
        let [same, other] = WAITS.each_ref().map(|n| n.swap(0, Relaxed));
        let [draws, others] = PREPARED.each_ref().map(|c| {
            let [n, us, most] = c.each_ref().map(|v| v.swap(0, Relaxed));
            format!("{n} in {:.1} ms (the longest {:.1} ms)", us as f64 / 1e3, most as f64 / 1e3)
        });
        tracing::info!(
            "slots' locks held 1 ms or more since the last line (MUD_SLOT_HOLDER=1), the most time first: {}; waits for a slot's lock \
             since the last line: {same} for the slot its holder made, {other} for another slot under the same lock; textures' work \
             done before a slot's lock (MUD_SLOT_PREPARE): for draws {draws}, for other threads {others}",
            if text.is_empty() { "none".to_owned() } else { text.join("; ") }
        );
    }
}

/// The kinds of view [`made`] counts: a constant buffer's (with renderer
/// port 5 its raw twin), a texture's, an unordered view of a texture, a
/// buffer's.
const KINDS: [&str; 4] = ["constant buffer", "texture", "unordered texture", "buffer"];
/// How a slot's view was made: copied from the thread's cache of made
/// views, made into it, or made with no cache for its kind.
const HOW: [&str; 3] = ["copied from the cache", "made into the cache", "made, no cache for it"];

/// Since the last line: views by kind and how ([`made`]).
static MADE: [[AtomicU64; 3]; 4] = [const { [const { AtomicU64::new(0) }; 3] }; 4];
/// The frame and the moment of the last line of [`made`].
static MADE_LINE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Since the last line: texture slots draws made that were not put in the
/// texture queue to be taken out again at once (`MUD_DRAW_READ_FIRST`).
pub(crate) static DRAW_READ_SKIPS: AtomicU64 = AtomicU64::new(0);

/// Since the last line (with `MUD_THIN_PROFILE=1`; survey W11): table entries
/// a list had gone through whose memo was stale, by what moved in its stamp
/// (`crate::draw` `MemoStamp`): the list's epoch alone, the count of the
/// copies' tables alone, the moment alone, more than one.
static MEMO_STALE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// A table entry's memo found stale ([`MEMO_STALE`]): which parts moved.
pub(crate) fn memo_stale(epoch: bool, copies: bool, moment: bool) {
    let which = match (epoch, copies, moment) {
        (true, false, false) => 0,
        (false, true, false) => 1,
        (false, false, true) => 2,
        _ => 3,
    };
    MEMO_STALE[which].fetch_add(1, Relaxed);
}

/// With `MUD_THIN_PROFILE=1`: a slot's view `view` was made (`how`, an
/// index of [`HOW`]); every ten seconds a line of them per frame, by kind
/// (survey W5).
pub(crate) fn made(view: &crate::descriptor::View, how: usize) {
    use crate::descriptor::View;
    if !crate::list::thin::profiling_on() {
        return;
    }
    let kind = match view {
        View::Constant(..) => 0,
        View::Placed(unordered, resource, _) if resource[0] != 1 => {
            if *unordered {
                2
            } else {
                1
            }
        }
        View::Placed(..) => 3,
        View::Shader(r, _) | View::Unordered(r, _, _) if crate::resource::buffer_bytes(*r as crate::object::This).is_some() => 3,
        View::Shader(..) => 1,
        View::Unordered(..) => 2,
        View::Sampler(_) | View::ConsoleSampler(_) => return,
    };
    MADE[kind][how.min(2)].fetch_add(1, Relaxed);
    let now = crate::host::now_ms();
    let was = MADE_LINE[1].load(Relaxed);
    if now.saturating_sub(was) < 10_000 || MADE_LINE[1].compare_exchange(was, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let frame = crate::frame::current();
    let frames = frame.saturating_sub(MADE_LINE[0].swap(frame, Relaxed)).max(1) as f64;
    let mut parts = Vec::new();
    for (k, name) in KINDS.iter().enumerate() {
        let n = MADE[k].each_ref().map(|c| c.swap(0, Relaxed) as f64 / frames);
        parts.push(format!("{name} {:.0} ({} {:.0}, {} {:.0}, {} {:.0})", n.iter().sum::<f64>(), HOW[0], n[0], HOW[1], n[1], HOW[2], n[2]));
    }
    let [epoch, copies, moment, more] = MEMO_STALE.each_ref().map(|n| n.swap(0, Relaxed) as f64 / frames);
    tracing::info!(
        "slots' views made per frame by kind (MUD_THIN_PROFILE=1; survey W5): {}; texture slots draws made not put in the texture \
         queue to be taken out again (MUD_DRAW_READ_FIRST) {:.0}; table entries whose memo was stale (survey W11), by what moved: the \
         list's epoch {epoch:.0}, the copies' tables {copies:.0}, the moment {moment:.0}, more than one {more:.0}",
        parts.join(", "),
        DRAW_READ_SKIPS.swap(0, Relaxed) as f64 / frames
    );
}

/// Whether `MUD_CBV_AFRESH_WHY=1`: a table's constant buffer found "not in
/// place" by renderer port 5 is looked at again for why (survey W3).
pub(crate) fn afresh_why() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_CBV_AFRESH_WHY"))
}

/// Why [`afresh_why`]: no copy made holds its first byte; a copy holds its
/// first byte but not all of it (the view runs past the copy's end); a copy
/// holds all of it but is no title memory in place; a copy in place holds it
/// all (another copy was found when the table was asked).
const WHY: [&str; 4] = ["no copy holds its start", "it runs past its copy's end", "its copy is not in place", "a copy in place holds it"];
static WHYS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static WHY_SAID: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static WHY_LINE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// A table's constant buffer of `size` bytes at title `address` was "not in
/// place" for renderer port 5 ([`afresh_why`]). Looks only at copies made
/// already (`crate::shadow::peek`): makes none.
pub(crate) fn not_in_place(address: u64, size: u32) {
    let whole = crate::shadow::peek(address, u64::from(size));
    let (why, span) = match &whole {
        Some(copy) if copy.in_place() => (3, Some(copy.span())),
        Some(copy) => (2, Some(copy.span())),
        None => match crate::shadow::peek(address, 1) {
            Some(copy) => (1, Some(copy.span())),
            None => (0, None),
        },
    };
    WHYS[why].fetch_add(1, Relaxed);
    if why == 0 {
        no_copy_seen(address, size);
    }
    let n = WHY_SAID[why].fetch_add(1, Relaxed) + 1;
    if n <= 32 {
        let window = whole.as_ref().is_some_and(|c| c.is_window());
        tracing::info!(
            n,
            why = WHY[why],
            address = format_args!("{address:#x}"),
            size,
            copy = ?span.map(|(start, len)| format!("{start:#x}+{len:#x}")),
            window,
            "a table's constant buffer not in place for renderer port 5 (MUD_CBV_AFRESH_WHY)"
        );
    }
    let now = crate::host::now_ms();
    let was = WHY_LINE[1].load(Relaxed);
    if now.saturating_sub(was) < 10_000 || WHY_LINE[1].compare_exchange(was, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let frame = crate::frame::current();
    let frames = frame.saturating_sub(WHY_LINE[0].swap(frame, Relaxed)).max(1) as f64;
    let parts: Vec<String> =
        WHY.iter().zip(&WHYS).map(|(name, n)| format!("{name} {:.1}", n.swap(0, Relaxed) as f64 / frames)).collect();
    tracing::info!(
        "tables' constant buffers not in place for renderer port 5, per frame, by why (MUD_CBV_AFRESH_WHY=1): {}; {}",
        parts.join(", "),
        no_copy_text()
    );
}

/// Of the constant buffers with no copy ([`not_in_place`], survey W3 phase
/// 2), over the frames since the last line: the distinct addresses a frame,
/// and of them those a title buffer object holds (a copy of it would be the
/// object's) rather than memory outside buffers (a window's, refreshed by
/// pages); and the distinct addresses over all those frames.
struct NoCopy {
    frame: u64,
    this_frame: std::collections::HashSet<u64>,
    in_objects: u64,
    frames: u64,
    distinct: u64,
    distinct_in_objects: u64,
    all: std::collections::HashSet<u64>,
}

static NO_COPY: Mutex<Option<NoCopy>> = Mutex::new(None);

/// A constant buffer of `size` bytes at `address` that no copy holds
/// ([`NoCopy`]).
fn no_copy_seen(address: u64, size: u32) {
    let frame = crate::frame::current();
    let mut seen = NO_COPY.lock().unwrap_or_else(|e| e.into_inner());
    let s = seen.get_or_insert_with(|| NoCopy {
        frame,
        this_frame: Default::default(),
        in_objects: 0,
        frames: 0,
        distinct: 0,
        distinct_in_objects: 0,
        all: Default::default(),
    });
    if s.frame != frame {
        s.frames += 1;
        s.distinct += s.this_frame.len() as u64;
        s.distinct_in_objects += s.in_objects;
        s.this_frame.clear();
        s.in_objects = 0;
        s.frame = frame;
    }
    if s.this_frame.insert(address) && crate::shadow::object_holds(address, u64::from(size)) {
        s.in_objects += 1;
    }
    s.all.insert(address);
}

/// [`NoCopy`] for the line, and cleared.
fn no_copy_text() -> String {
    let Some(s) = NO_COPY.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return "no constant buffer without a copy".to_owned();
    };
    let frames = s.frames.max(1) as f64;
    format!(
        "of those with no copy, distinct addresses a frame {:.1}, {:.1} of them held by a title buffer object (the rest outside \
         buffers); {} distinct over the frames since the last line",
        s.distinct as f64 / frames,
        s.distinct_in_objects as f64 / frames,
        s.all.len()
    )
}
