//! Cut plan X13 follow-up (2026-12-25): the title's occlusion queries on the host, by render
//! phase, and one exact cut of their host segments. AMD cards alone (vendor 0x1002): the report
//! off unless asked, the cut on unless turned off (its AMD default since 2026-12-26); on any other
//! card the report is off whatever its value, and the cut on only as a trial typed there
//! (`crate::amd_speed::NVIDIA_TRIAL`, 2026-12-30; what makes it exact names no card).
//!
//! **What the host records per title query** (`crate::query`, read in code). At every title
//! `BeginQuery`/`EndQuery` of the occlusion kind the host query open on the host list (a
//! "segment") is ended (`EndQuery` on a slot of the list's own heap), and if title queries are
//! still open a new one is begun (`BeginQuery` on the next slot), so one host occlusion query is
//! active at a time although the title nests them. Nothing else per title Begin/End: no
//! predication, no barrier, no resolve. Once per host list, at its close, one
//! `ResolveQueryData` per 512-slot chunk into a mapped read-back buffer; the answers are summed on
//! the CPU after the list has run (`crate::queue::Written::Add`). The layer's own draws inside an
//! open title query end and begin a segment around them (`crate::query::outside`).
//!
//! **What a host Begin/End costs on AMD** (read in AMD's public PAL source, `gfx9OcclusionQueryPool.cpp`
//! and `gfx9UniversalCmdBuffer.cpp`, dev branch; amdxc, the D3D12 driver built on PAL, is closed,
//! so what it adds is not known): `Begin` and `End` each write one sample event,
//! `PIXEL_PIPE_STAT_DUMP`, into the slot's begin or end pair, with no wait. The DB's count
//! control (`DB_COUNT_CONTROL`, a context register) is set at the next draw, not at Begin/End
//! ("apps tend to do sequences of {BeginQuery, Draw, EndQuery}"); an End then a Begin with no
//! draw between leaves its dirty bit as it was, so a segment boundary inside nested queries rolls
//! no context. A slot's reset waits for the end of the pipe only in the list's first reset or
//! where an outstanding End wrote the same range; cmac takes each slot once a list. So a
//! boundary is two sample-event packets [read in code]; whether it costs the 0.2-0.85 µs a
//! G-buffer execution is seen to cost (X13) is [unproven], and the counts here say how many
//! boundaries a frame there are, by phase, to set against that.
//!
//! - `CMAC_AMD_QUERY_REPORT=1`: counts only, nothing drawn changes. With it on the title's render
//!   phases are named (`crate::cardzones::phases_named`) and every report (about 5 s, [`report`])
//!   logs one `amd query report` line per phase and one for the run, and gives the black box its
//!   `amd_query_report` (1001) events (`aux` the phase; 256 the run's line).
//! - `CMAC_AMD_QUERY_IDLE_KEEP` (unset: on, the AMD default since 2026-12-26; `0`/`off` turns it
//!   off, any value set is read as a switch): at a title Begin or End that would end the open segment and
//!   begin another for the queries still open, the segment is kept open instead where nothing was
//!   recorded into the host list since its `BeginQuery` ([`idle`]). Its count is given, when it
//!   ends, to the title queries open then, as every segment's is.
//!   **Why exact.** A host occlusion query counts the samples of the draws recorded between its
//!   Begin and its End. A segment in which nothing has been recorded yet has counted nothing, so
//!   its count at its end is the count of what was recorded after the boundary, which is what the
//!   segment the boundary would have begun counts; the segment that would have ended there counts
//!   0, and 0 added to an answer leaves it as it was. The queries the kept segment's count goes to
//!   are those open at its end, which are those open over all it counted (it counted nothing
//!   before the last boundary it was kept across). "Nothing recorded": the host list's count of
//!   commands (`crate::rec::Rec::commands`, every use of the list through its deref, its `mark`,
//!   `dispatching` and the self-tuning's checks; X9c's count) has not moved since the segment's
//!   `BeginQuery`, and no title draw was noted in it (`crate::query::drawn`, which also sees the
//!   mesh draw recorded through the list7 cast). Barriers, which draw nothing, are not counted.
//!   Where the queries open would be none the segment is still ended (draws with no query open
//!   must not count), and a host list's close, its cut ([`crate::query`] `hand_over`) and the
//!   layer's own draws end it as before. The answers, the old-answer rules (no slot, no draw
//!   reached the host, open at the close) and what a resolve stores are unchanged.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

/// The report's switch.
pub(crate) const REPORT: &str = "CMAC_AMD_QUERY_REPORT";
/// The cut's switch.
pub(crate) const IDLE_KEEP: &str = "CMAC_AMD_QUERY_IDLE_KEEP";

/// Switch `name`'s value (`asked`, by its default or set) on a card (`amd`): off on any other card's,
/// but for a trial set there (`crate::amd_speed::on_for_name`).
fn parse(name: &str, asked: bool, default: bool, amd: bool) -> bool {
    asked && crate::amd_speed::on_for_name(name, !default, asked, amd)
}

/// The cut's switch as asked (2026-12-26, its AMD default): `value` its reading where it is set
/// (cmac's switch words, `0`/`off` off), on where it is unset (`None`). [`parse`] keeps the default
/// off on any other card.
fn keep_asked(value: Option<bool>) -> bool {
    value.unwrap_or(true)
}

/// Whether this process takes the cut's AMD default (its switch unset; never in tests, so a test
/// never reads the card or the environment for it).
fn keep_from_default() -> bool {
    !cfg!(test) && std::env::var_os(IDLE_KEEP).is_none()
}

/// The meta's and the start line's words for a switch: `on`/`off`, and where it is on by the AMD
/// default (unset) that it is.
fn switch_words(on: bool, default: bool) -> String {
    crate::blackbox::by_default(if on { "on" } else { "off" }.to_owned(), on && default)
}

/// A switch read once: `asked` its value as asked (set or by its default, `default`).
#[cold]
fn switch_on(name: &str, what: &str, asked: bool, default: bool) -> bool {
    let amd = asked && crate::hwinfo::amd_card();
    let on = parse(name, asked, default, amd);
    if on && amd {
        let by = if default { ", the AMD default" } else { "" };
        tracing::info!("amd queries: {what} ({name}, cut plan X13{by}; AMD cards only)");
    } else if on {
        tracing::info!("amd queries: {what} ({name}, cut plan X13; a trial on a card that is not AMD's: on)");
    } else if asked && !default {
        tracing::info!("amd queries: {name} is for AMD cards alone; off on this card");
    }
    if mudskipper_blackbox::running() {
        mudskipper_blackbox::set_meta(&format!("query.{}", name.to_ascii_lowercase()), &switch_words(on, default));
    }
    on
}

/// Whether the report is on: one byte once known (1 off, 2 on).
#[inline(always)]
pub(crate) fn on() -> bool {
    static STATE: AtomicU8 = AtomicU8::new(0);
    match STATE.load(Relaxed) {
        0 => on_init(&STATE),
        state => state == 2,
    }
}

#[cold]
#[inline(never)]
fn on_init(state: &AtomicU8) -> bool {
    let on = switch_on(
        REPORT,
        "the title's occlusion queries are counted by render phase (counts only)",
        cmac_core::switch::on(REPORT),
        false,
    );
    state.store(1 + u8::from(on), Relaxed);
    on
}

/// Whether the cut is on, and whether by the AMD default, read once.
fn keep_state() -> (bool, bool) {
    static ON: OnceLock<(bool, bool)> = OnceLock::new();
    *ON.get_or_init(|| {
        let default = keep_from_default();
        let value = if default { None } else { Some(cmac_core::switch::on(IDLE_KEEP)) };
        let on = switch_on(
            IDLE_KEEP,
            "a query segment with nothing recorded in it yet is kept open across a title Begin or End",
            keep_asked(value),
            default,
        );
        (on, default)
    })
}

/// Whether the cut is on, read once (on by default on an AMD card since 2026-12-26).
#[inline]
pub(crate) fn keep_on() -> bool {
    keep_state().0
}

/// Whether the cut is on by its switch set, not by the AMD default: its own line is then said
/// ([`say_kept`], 2026-12-30).
#[inline]
fn keep_typed() -> bool {
    keep_state() == (true, false)
}

/// Boundaries the segment was kept open across, and title presents, since the last line
/// ([`say_kept`]), while [`keep_typed`].
static TYPED_KEPT: AtomicU64 = AtomicU64::new(0);
static TYPED_FRAMES: AtomicU64 = AtomicU64::new(0);

/// The cut kept a segment open across a boundary.
#[inline]
pub(crate) fn kept_open() {
    if keep_typed() {
        TYPED_KEPT.fetch_add(1, Relaxed);
    }
}

fn kept_line(kept: u64, frames: u64) -> String {
    format!(
        "amd queries: {:.1} query segments a frame kept open across a title Begin or End over {frames} frames, each one \
         host EndQuery and BeginQuery fewer ({IDLE_KEEP})",
        kept as f64 / frames.max(1) as f64
    )
}

/// Every 5 s with the cut's switch set: how often it acted, with the report off too.
fn say_kept() {
    if !keep_typed() {
        return;
    }
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    {
        let now = std::time::Instant::now();
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        match *last {
            Some(l) if now.duration_since(l) < std::time::Duration::from_secs(5) => return,
            _ => *last = Some(now),
        }
    }
    let (kept, frames) = (TYPED_KEPT.swap(0, Relaxed), TYPED_FRAMES.swap(0, Relaxed));
    if frames > 0 {
        crate::cutdiag::logged(kept_line(kept, frames));
    }
}

/// Whether host lists count their commands for this module (the report's idle count, the cut).
#[inline]
pub(crate) fn commands_counted() -> bool {
    on() || keep_on()
}

/// The cut's decision: the list's count of commands `now` against `mark`, the count right after
/// the open segment's `BeginQuery`, and whether a title draw was noted in the segment. Idle (the
/// segment counted nothing yet) only where nothing was recorded between.
#[inline]
pub(crate) fn idle(now: u64, mark: u64, drawn: bool) -> bool {
    now == mark && !drawn
}

// ---- the report's counts ----

/// Per phase: title begins, ends; host BeginQuery, EndQuery; segments ended by title draws in them
/// (0, 1, 2-4, 5-16, 17+); boundaries at which the segment was idle, kept; title draws, inside a
/// query; begins with another open; title resolves, queries resolved.
const BEGINS: usize = 0;
const ENDS: usize = 1;
const HOST_BEGINS: usize = 2;
const HOST_ENDS: usize = 3;
const SEG: usize = 4; // 4..9
const IDLE: usize = 9;
const KEPT: usize = 10;
const DRAWS: usize = 11;
const DRAWS_IN: usize = 12;
const NESTED: usize = 13;
const RESOLVES: usize = 14;
const RESOLVED: usize = 15;
const N: usize = 16;

/// The segment buckets' names.
const SEG_BUCKETS: [&str; 5] = ["0", "1", "2-4", "5-16", "17+"];

/// Phase 255 is "none named".
static PHASES: [[AtomicU64; N]; 256] = [const { [const { AtomicU64::new(0) }; N] }; 256];
static DEEPEST: [AtomicU64; 256] = [const { AtomicU64::new(0) }; 256];

/// The run's counts: answers landed 0, 1-16, 17-1023, 1024+; host lists closed with slots; their
/// host resolves; the most slots a list.
static LANDED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static CLOSES: AtomicU64 = AtomicU64::new(0);
static HOST_RESOLVES: AtomicU64 = AtomicU64::new(0);
static SLOTS_MOST: AtomicU64 = AtomicU64::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);

/// The render phase the title records on this thread (255: none named).
#[inline]
pub(crate) fn phase() -> u8 {
    crate::cutdiag::phase().unwrap_or(255)
}

#[inline]
fn add(phase: u8, at: usize, n: u64) {
    PHASES[usize::from(phase)][at].fetch_add(n, Relaxed);
}

fn seg_bucket(draws: u64) -> usize {
    match draws {
        0 => 0,
        1 => 1,
        2..=4 => 2,
        5..=16 => 3,
        _ => 4,
    }
}

/// A title occlusion Begin (`nested`: with `open` others open on the list) or End.
pub(crate) fn title(begin: bool, open: usize) {
    let p = phase();
    add(p, if begin { BEGINS } else { ENDS }, 1);
    if begin && open > 0 {
        add(p, NESTED, 1);
        DEEPEST[usize::from(p)].fetch_max(open as u64 + 1, Relaxed);
    }
}

/// A host `BeginQuery` (a segment begun) in phase `p`.
pub(crate) fn host_begin(p: u8) {
    add(p, HOST_BEGINS, 1);
}

/// A host `EndQuery` of a segment begun in phase `p`, with `draws` title draws noted in it.
pub(crate) fn host_end(p: u8, draws: u64) {
    add(p, HOST_ENDS, 1);
    add(p, SEG + seg_bucket(draws), 1);
}

/// A boundary (title Begin/End with a segment open and queries left open) at which the segment was
/// idle; `kept` with the cut on.
pub(crate) fn idle_boundary(kept: bool) {
    let p = phase();
    add(p, IDLE, 1);
    if kept {
        add(p, KEPT, 1);
    }
}

/// A title draw (`inside`: with a title query open on its list).
#[inline]
pub(crate) fn draw(inside: bool) {
    let p = phase();
    add(p, DRAWS, 1);
    if inside {
        add(p, DRAWS_IN, 1);
    }
}

/// A title `ResolveQueryData` of the occlusion kind, of `n` queries.
pub(crate) fn resolve(n: u64) {
    let p = phase();
    add(p, RESOLVES, 1);
    add(p, RESOLVED, n);
}

/// An answer stored into the title's buffer.
pub(crate) fn landed(value: u64) {
    let band = match value {
        0 => 0,
        1..=16 => 1,
        17..=1023 => 2,
        _ => 3,
    };
    LANDED[band].fetch_add(1, Relaxed);
}

/// A host list closed with `slots` slots taken, resolved in `resolves` calls.
pub(crate) fn closed(slots: u64, resolves: u64) {
    CLOSES.fetch_add(1, Relaxed);
    HOST_RESOLVES.fetch_add(resolves, Relaxed);
    SLOTS_MOST.fetch_max(slots, Relaxed);
}

/// A title present.
#[inline(always)]
pub(crate) fn frame() {
    if on() {
        FRAMES.fetch_add(1, Relaxed);
    }
    if keep_typed() {
        TYPED_FRAMES.fetch_add(1, Relaxed);
    }
}

fn phase_line(phase: usize, c: &[u64; N], deepest: u64, frames: u64) -> String {
    let f = frames.max(1) as f64;
    let a = |i: usize| c[i] as f64 / f;
    let segs: Vec<String> = SEG_BUCKETS.iter().enumerate().map(|(i, n)| format!("{n} {:.1}", a(SEG + i))).collect();
    let draws_in = c[DRAWS_IN].max(1) as f64;
    format!(
        "amd query report (X13, CMAC_AMD_QUERY_REPORT) phase {phase} over {frames} frames, a frame: title occlusion \
         begins {:.1}, ends {:.1} (with another open {:.1}, deepest {deepest}); host BeginQuery {:.1}, EndQuery {:.1}; \
         segments by title draws in them: {}; boundaries with nothing recorded in the segment yet {:.1}, kept open \
         {:.1}; title draws {:.1}, inside a query {:.1}, host BeginQuery per draw inside {:.2}; resolves {:.1} of \
         queries {:.1}",
        a(BEGINS),
        a(ENDS),
        a(NESTED),
        a(HOST_BEGINS),
        a(HOST_ENDS),
        segs.join(", "),
        a(IDLE),
        a(KEPT),
        a(DRAWS),
        a(DRAWS_IN),
        c[HOST_BEGINS] as f64 / draws_in,
        a(RESOLVES),
        a(RESOLVED),
    )
}

/// The black box's `amd_query_report` (1001) for one phase: title begins ×10 (high 32) and ends
/// ×10 (low 32); host BeginQuery ×10 (high 32) and idle boundaries ×10 (low 32); segments with 0,
/// 1, 2-4, 5+ title draws ×10 (16 bits each); title draws inside a query ×10 (high 32) and all
/// title draws ×10 (low 32).
fn phase_event(c: &[u64; N], frames: u64) -> [u64; 4] {
    use crate::cutdiag::{pack16, pack32, x10};
    [
        pack32(x10(c[BEGINS], frames), x10(c[ENDS], frames)),
        pack32(x10(c[HOST_BEGINS], frames), x10(c[IDLE], frames)),
        pack16([
            x10(c[SEG], frames),
            x10(c[SEG + 1], frames),
            x10(c[SEG + 2], frames),
            x10(c[SEG + 3] + c[SEG + 4], frames),
        ]),
        pack32(x10(c[DRAWS_IN], frames), x10(c[DRAWS], frames)),
    ]
}

fn run_line(landed: [u64; 4], closes: u64, resolves: u64, slots: u64, kept: u64, frames: u64) -> String {
    let f = frames.max(1) as f64;
    format!(
        "amd query report (X13, CMAC_AMD_QUERY_REPORT) run over {frames} frames, a frame: answers stored by value 0 \
         {:.1}, 1-16 {:.1}, 17-1023 {:.1}, 1024 or more {:.1}; host lists closed with query slots {:.1}, their \
         ResolveQueryData {:.1}, slots at most {slots} a list; boundaries kept open {:.1} (CMAC_AMD_QUERY_IDLE_KEEP {})",
        landed[0] as f64 / f,
        landed[1] as f64 / f,
        landed[2] as f64 / f,
        landed[3] as f64 / f,
        closes as f64 / f,
        resolves as f64 / f,
        kept as f64 / f,
        if keep_on() { "on" } else { "off" },
    )
}

/// The run's event (`aux` 256): answers 0 ×10 (high 32) and not 0 ×10 (low 32); lists closed
/// with slots ×10 (high 32) and their resolves ×10 (low 32); boundaries kept ×10 (high 32) and the
/// most slots a list (low 32); the frames, with bit 63 the cut's switch.
fn run_event(landed: [u64; 4], closes: u64, resolves: u64, slots: u64, kept: u64, frames: u64) -> [u64; 4] {
    use crate::cutdiag::{pack32, x10};
    [
        pack32(x10(landed[0], frames), x10(landed[1] + landed[2] + landed[3], frames)),
        pack32(x10(closes, frames), x10(resolves, frames)),
        pack32(x10(kept, frames), slots),
        frames.min(u64::from(u32::MAX)) | (u64::from(keep_on()) << 63),
    ]
}

/// Every second from the host's report; every 5 s: the lines and events.
pub(crate) fn report() {
    say_kept();
    if !on() {
        return;
    }
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    {
        let now = std::time::Instant::now();
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        match *last {
            Some(l) if now.duration_since(l) < std::time::Duration::from_secs(5) => return,
            _ => *last = Some(now),
        }
    }
    let frames = FRAMES.swap(0, Relaxed);
    if frames == 0 {
        return;
    }
    let bb = mudskipper_blackbox::running();
    if bb {
        mudskipper_blackbox::set_meta("query.cmac_amd_query_report", "on");
        let (keep, default) = keep_state();
        mudskipper_blackbox::set_meta("query.cmac_amd_query_idle_keep", &switch_words(keep, default));
    }
    let mut kept = 0;
    for (phase, counts) in PHASES.iter().enumerate() {
        let c: [u64; N] = counts.each_ref().map(|v| v.swap(0, Relaxed));
        let deepest = DEEPEST[phase].swap(0, Relaxed);
        if c.iter().all(|&n| n == 0) {
            continue;
        }
        kept += c[KEPT];
        // Phases with draws but no query at all say only their draw count: one line for those.
        if c[BEGINS] == 0 && c[ENDS] == 0 && c[HOST_BEGINS] == 0 && c[HOST_ENDS] == 0 && c[RESOLVES] == 0 {
            continue;
        }
        crate::cutdiag::logged(phase_line(phase, &c, deepest, frames));
        if bb {
            crate::blackbox::note_amd_query_report(phase as u16, phase_event(&c, frames));
        }
    }
    let landed = LANDED.each_ref().map(|v| v.swap(0, Relaxed));
    let closes = CLOSES.swap(0, Relaxed);
    let resolves = HOST_RESOLVES.swap(0, Relaxed);
    let slots = SLOTS_MOST.swap(0, Relaxed);
    crate::cutdiag::logged(run_line(landed, closes, resolves, slots, kept, frames));
    if bb {
        crate::blackbox::note_amd_query_report(256, run_event(landed, closes, resolves, slots, kept, frames));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switches_are_off_unless_asked_and_on_amd() {
        assert!(!parse(REPORT, false, false, true));
        assert!(!parse(REPORT, true, false, false));
        assert!(!parse(REPORT, false, false, false));
        assert!(parse(REPORT, true, false, true));
    }

    #[test]
    fn the_cut_is_on_unset_on_amd_a_value_wins_and_another_card_takes_it_only_typed() {
        // Unset: the AMD default, on, on an AMD card alone.
        assert!(parse(IDLE_KEEP, keep_asked(None), true, true));
        assert!(!parse(IDLE_KEEP, keep_asked(None), true, false), "the default never reaches another card");
        // A value set wins: `0`/`off` off, `1` on, on AMD, and on another card as a trial.
        assert!(!parse(IDLE_KEEP, keep_asked(Some(false)), false, true));
        assert!(parse(IDLE_KEEP, keep_asked(Some(true)), false, true));
        assert!(parse(IDLE_KEEP, keep_asked(Some(true)), false, false));
        assert!(!parse(IDLE_KEEP, keep_asked(Some(false)), false, false));
        assert!(!keep_from_default(), "tests never take the default: keep_on is off in them");
        // The black box's words say where it came from the default, and only where it is on.
        assert_eq!(
            switch_words(true, true),
            "on, the AMD default: on by default on an AMD card since 2026-12-25 (the cut plan)"
        );
        assert_eq!(switch_words(true, false), "on");
        assert_eq!(switch_words(false, true), "off", "another card: off, no default named");
        assert_eq!(switch_words(false, false), "off");
    }

    #[test]
    fn the_typed_cut_says_how_often_it_acted() {
        assert!(!keep_typed(), "nothing is typed in tests");
        let l = kept_line(25, 10);
        assert!(l.starts_with("amd queries: 2.5 query segments a frame kept open"), "{l}");
        assert!(l.ends_with("(CMAC_AMD_QUERY_IDLE_KEEP)"), "{l}");
        assert!(kept_line(0, 0).starts_with("amd queries: 0.0 "));
    }

    #[test]
    fn a_segment_is_idle_only_with_nothing_recorded_since_its_begin() {
        assert!(idle(7, 7, false));
        assert!(!idle(8, 7, false), "a command since");
        assert!(!idle(7, 7, true), "a title draw noted (the mesh draw through the list7 cast)");
        assert!(!idle(8, 7, true));
    }

    /// A model of `crate::query`'s segments (the attribution at a segment's end to the queries
    /// open then, `keep_across`'s rule) over a title's events: Begin/End of query `i`, a draw
    /// (its samples `1 << step`, so each answer says which draws it counted), another command.
    #[derive(Clone, Copy)]
    enum Ev {
        Begin(u8),
        End(u8),
        Draw,
        Command,
    }

    /// The answers in the order the queries end, and the host Begin/End pairs, with the cut `keep`
    /// on or off.
    fn run(events: &[Ev], keep: bool) -> (Vec<(u8, u64)>, u32) {
        let mut open: Vec<u8> = Vec::new();
        let mut acc = [0u64; 3];
        // The open segment: its count, and whether something was recorded since its Begin.
        let mut segment: Option<(u64, bool)> = None;
        let mut answers = Vec::new();
        let mut pairs = 0;
        let end_segment = |segment: &mut Option<(u64, bool)>, open: &[u8], acc: &mut [u64; 3]| {
            if let Some((n, _)) = segment.take() {
                for &q in open {
                    acc[usize::from(q)] += n;
                }
            }
        };
        for (step, ev) in events.iter().enumerate() {
            match *ev {
                Ev::Begin(i) => {
                    let kept = keep && segment.is_some_and(|(_, since)| idle(u64::from(since), 0, false));
                    if !kept {
                        end_segment(&mut segment, &open, &mut acc);
                    }
                    open.retain(|&q| q != i);
                    open.push(i);
                    acc[usize::from(i)] = 0;
                    if !kept {
                        segment = Some((0, false));
                        pairs += 1;
                    }
                }
                Ev::End(i) => {
                    let Some(at) = open.iter().position(|&q| q == i) else { continue };
                    let kept = keep
                        && open.len() > 1
                        && segment.is_some_and(|(_, since)| idle(u64::from(since), 0, false));
                    if !kept {
                        end_segment(&mut segment, &open, &mut acc);
                    }
                    open.remove(at);
                    answers.push((i, acc[usize::from(i)]));
                    if !kept && !open.is_empty() {
                        segment = Some((0, false));
                        pairs += 1;
                    }
                }
                Ev::Draw => {
                    if let Some((n, since)) = segment.as_mut() {
                        *n += 1 << step;
                        *since = true;
                    }
                }
                Ev::Command => {
                    if let Some((_, since)) = segment.as_mut() {
                        *since = true;
                    }
                }
            }
        }
        (answers, pairs)
    }

    #[test]
    fn keeping_idle_segments_leaves_every_answer_the_same() {
        // Every sequence of 7 events over three queries: the same answers, in the same order,
        // with the cut on as off; never more host pairs, and fewer in some.
        let all = [
            Ev::Begin(0),
            Ev::Begin(1),
            Ev::Begin(2),
            Ev::End(0),
            Ev::End(1),
            Ev::End(2),
            Ev::Draw,
            Ev::Command,
        ];
        let mut fewer = 0u64;
        let mut seq = [Ev::Draw; 7];
        for code in 0..all.len().pow(7) {
            let mut c = code;
            for e in &mut seq {
                *e = all[c % all.len()];
                c /= all.len();
            }
            let (off, off_pairs) = run(&seq, false);
            let (on, on_pairs) = run(&seq, true);
            assert_eq!(off, on, "sequence {code}");
            assert!(on_pairs <= off_pairs, "sequence {code}");
            fewer += u64::from(on_pairs < off_pairs);
        }
        assert!(fewer > 0);
        // Nested Begins with nothing between: one pair, not two; the inner query's answer is its
        // own draws, the outer's all of them.
        let nested = [Ev::Begin(0), Ev::Begin(1), Ev::Draw, Ev::End(1), Ev::Draw, Ev::End(0)];
        assert_eq!(run(&nested, false), (vec![(1, 4), (0, 4 + 16)], 3));
        assert_eq!(run(&nested, true), (vec![(1, 4), (0, 4 + 16)], 2));
    }

    #[test]
    fn segments_are_bucketed_by_draws() {
        assert_eq!([0, 1, 2, 4, 5, 16, 17, 1000].map(seg_bucket), [0, 1, 2, 2, 3, 3, 4, 4]);
    }

    #[test]
    fn the_phase_line_and_event_are_a_frame() {
        let mut c = [0u64; N];
        c[BEGINS] = 40;
        c[ENDS] = 40;
        c[HOST_BEGINS] = 60;
        c[HOST_ENDS] = 60;
        c[SEG] = 20;
        c[SEG + 1] = 30;
        c[SEG + 3] = 10;
        c[IDLE] = 20;
        c[DRAWS] = 100;
        c[DRAWS_IN] = 40;
        let l = phase_line(65, &c, 2, 10);
        assert!(l.contains("phase 65 over 10 frames, a frame: title occlusion begins 4.0, ends 4.0"), "{l}");
        assert!(l.contains("deepest 2"), "{l}");
        assert!(l.contains("segments by title draws in them: 0 2.0, 1 3.0, 2-4 0.0, 5-16 1.0, 17+ 0.0"), "{l}");
        assert!(l.contains("host BeginQuery per draw inside 1.50"), "{l}");
        let e = phase_event(&c, 10);
        assert_eq!(e[0], (40 << 32) | 40);
        assert_eq!(e[1], (60 << 32) | 20);
        assert_eq!(e[2], (20 << 48) | (30 << 32) | 10);
        assert_eq!(e[3], (40 << 32) | 100);
    }

    #[test]
    fn the_run_event_packs() {
        let e = run_event([10, 5, 0, 5], 20, 20, 300, 0, 10);
        assert_eq!(e[0], (10 << 32) | 10);
        assert_eq!(e[1], (20 << 32) | 20);
        assert_eq!(e[2], 300);
        assert_eq!(e[3] & 0xFFFF_FFFF, 10);
    }
}
