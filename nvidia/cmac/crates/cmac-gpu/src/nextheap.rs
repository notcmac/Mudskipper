//! The next heap of placed buffers made ahead of the ask that would make it
//! (`CMAC_NEXT_HEAP_AHEAD`; on by default, `0` turns it off: heaps are then
//! made by the asks, as before, and nothing of this file runs).
//!
//! **On by default** since 2026-12-22 (the owner: everything on). It is this
//! tree's own addition on a path every player meets, and nobody has seen it
//! in the game yet, nor beside the release thread another port of the same
//! day adds (`crate::releases`, which holds releases back while a creation
//! is under way). With `0`, `off`, `false` or `no`: no thread is started, no
//! look is taken, no heap is made ahead or given back by this file
//! ([`start_from`], and the tests).
//!
//! This tree's own, 2026-12-22, which does it for one kind: "upload heaps are made ahead
//! in the background when their room runs low" (`perf_flags.rs`), with `request_growth`
//! handing the making to a thread `larp-upload-heaps` when `needs_room` finds under two
//! free pieces of the largest size, "so small command-list scratch chunks cannot drain
//! the pool to zero and hit a synchronous 128 MiB CreateHeap stall on a translator
//! thread" (its comment at `heaps.rs:540`). Another port has no such thing for heaps of
//! placed buffers.
//!
//! **Why.** `crate::heaps` makes a heap (128 MiB; 4 MiB for the fixed tiles)
//! on the thread whose ask finds no room: a recording or submitting thread,
//! in the middle of a frame. Here a worker thread of its own
//! (`cmac-next-heap`) looks at every kind twenty times a second, and when a
//! kind that is in use has no free piece of a quarter heap left in any of its
//! heaps (the newest is three quarters used, none is empty) it makes that
//! kind's next heap, as `crate::heaps` makes one, and leaves it empty: the
//! asks that come find it. A kind nothing uses gets no heap.
//!
//! **Never a burst.** One heap at a time, by one thread, and at least
//! [`GAP`] between two.
//!
//! **Memory.** The most that is held empty is what it was: `crate::heaps`
//! already keeps one empty heap of each kind as a spare, and releases a
//! second. So at most 128 MiB of the card's memory (and 4 MiB for the fixed
//! tiles) and 128 MiB of the PC's for each of its three kinds are held
//! empty. What changes is how often: a kind had its spare only after a heap
//! happened to empty, and a kind in use now has one most of the time.
//! - A heap in the card's memory is made ahead only while the card's use, by
//!   the layer's own figures (`crate::cardmem::last_figures`, read only),
//!   stays a whole heap under the layer's target after it: it never takes
//!   memory a texture is placed by, and no budget or texture is lowered.
//! - A heap in the PC's memory only while the commit valve is not pressed
//!   (`crate::commit::pressed`).
//! - Given back under pressure: while the card's use is at or over the target, the card's
//!   empty heap of buffers is released once it has stayed empty for five seconds
//!   (`crate::heaps::release_idle_empty`), on any card. (`crate::heaps`' own release of
//!   that spare, another port, is for cards under 10 GiB only and stays as it is. A spare
//!   in use every frame is never empty for five seconds, and stays.) The PC kinds' and
//!   the fixed tiles' one spare stays under pressure, as before: none is made ahead then.
//! - Since 2026-12-28 this worker also says where there is room for two more empty heaps of a
//!   kind (`crate::heaps::room_to_keep`, `CMAC_KEEP_EMPTY_HEAPS`): the driver can take 200 ms to
//!   destroy one, in the middle of play. Without room they are given back, one at a time.
//! - Since 2026-12-29 nothing is made ahead once the card's use is within the textures' reserve of
//!   the target, where `crate::cardmem::trim` lets idle copies go, and that trimmer leaves the
//!   empty heaps to this worker ([`watches`]). Before, the trimmer threw the spare away and this
//!   made it again, several times a second, until the use went down.
//! - With `CMAC_GEOMETRY_MIX` this worker also gives the empty heaps of the streamed geometry's
//!   chunks back: at a pace, quicker from where the kept mip textures give way, and over the
//!   budget one at each look (`crate::heaps::pace_geometry`). Without the mix they go as they
//!   empty, as before.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::heaps::Kind;

/// Whether the next heap of a kind is made ahead: unless
/// `CMAC_NEXT_HEAP_AHEAD=0`. Then: by the ask that finds no room, as before.
/// Read once, said once.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = on_of(std::env::var("CMAC_NEXT_HEAP_AHEAD").ok().as_deref());
        tracing::info!(on, "perf: the next heap of placed buffers made ahead by a worker thread (CMAC_NEXT_HEAP_AHEAD, on unless 0)");
        on
    })
}

/// The switch's value: off for `0` and the words for off only (trimmed, as a
/// `.cmd` keeps a trailing space); on unset and for anything else.
fn on_of(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// Between two looks.
const LOOK: Duration = Duration::from_millis(50);
/// Between two heaps made, at least.
const GAP: Duration = Duration::from_millis(250);

/// Heaps made ahead, asks to the host that made none, times a wanted heap
/// was not made for want of memory (each time it began), heaps given back
/// under pressure.
static COUNT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// What the worker does for one kind at a look.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Step {
    Nothing,
    Make,
    /// Wanted, and memory is short.
    Refuse,
    /// An empty heap under pressure: `crate::heaps` is asked to release it,
    /// which it does once the heap has stayed empty for five seconds.
    GiveBack,
}

/// One kind at a look. `wanted`, `empty`: `crate::heaps::Room`. `room`: a
/// heap of the kind may be made now (the card stays a heap under its target
/// after it; the PC's commit is not pressed). `pressed`: the card is at its
/// target (the commit valve is pressed).
fn step(wanted: bool, empty: bool, room: bool, pressed: bool) -> Step {
    if pressed && empty {
        Step::GiveBack
    } else if wanted && !empty {
        if room && !pressed { Step::Make } else { Step::Refuse }
    } else {
        Step::Nothing
    }
}

/// Whether a card heap of `size` bytes may be made ahead with the card's use
/// at `used` and the layer's target at `target`: the use stays a whole heap
/// under the target less `reserve` after it, so that making it never has the
/// trimmer let anything go.
fn card_room(used: u64, target: u64, reserve: u64, size: u64) -> bool {
    used.saturating_add(reserve).saturating_add(size.saturating_mul(2)) <= target
}

/// Whether the worker looks after the empty heaps, so that nobody else needs to release them
/// within the budget (`crate::cardmem::trim`).
pub(crate) fn watches() -> bool {
    STARTED.load(Relaxed) && crate::heaps::keep_empties_on()
}

/// Whether the card has room to keep empty heaps of `size` bytes beyond the spare
/// (`crate::heaps::room_to_keep`), with `was` the answer before: from two heaps under the point
/// where the streamed textures begin to be held back (`reserve` under the target), until that
/// point is reached. So no texture has less room for them, and an answer does not come and go
/// with one heap.
fn card_keeps(was: bool, used: u64, target: u64, reserve: u64, size: u64) -> bool {
    let more = if was { 0 } else { size.saturating_mul(2) };
    used.saturating_add(reserve).saturating_add(more) <= target
}

/// Whether the worker was started. Never while the switch is off.
static STARTED: AtomicBool = AtomicBool::new(false);

/// Starts the worker the first time, if the switch is on (from the host's
/// sweep, once the host is there: `crate::madeahead::second`). Off, this is
/// one read of the switch and nothing else.
pub(crate) fn start() {
    static ONCE: OnceLock<()> = OnceLock::new();
    start_from(on(), &ONCE, || match std::thread::Builder::new().name("cmac-next-heap".into()).spawn(worker) {
        Ok(_) => STARTED.store(true, Relaxed),
        Err(e) => {
            tracing::warn!(error = %e, "CMAC_NEXT_HEAP_AHEAD: the worker did not start; heaps are made by the asks, as before")
        }
    });
}

/// [`start`] apart from the switch and the thread, for the tests: with `on`
/// false nothing is done at all (`spawn` is not called, `once` not touched),
/// however often it is called; with it true `spawn` is called once. The
/// worker is the one caller of `crate::heaps::rooms`, `make_next`,
/// `release_idle_empty` and `pace_geometry`, and this file has no other thread
/// or timer: so off, no heap is made ahead and none is given back by it.
fn start_from(on: bool, once: &OnceLock<()>, spawn: impl FnOnce()) {
    if on {
        once.get_or_init(spawn);
    }
}

fn worker() {
    // (Below them, it could be put aside with the lock held on a busy processor and hold them
    // all up. It sleeps but for some microseconds twenty times a second, so it takes no time
    // from them.)
    let mut refusing: Vec<bool> = Vec::new();
    let mut keeping: Vec<bool> = Vec::new();
    let mut made_at: Option<Instant> = None;
    loop {
        std::thread::sleep(LOOK);
        let Some(host) = crate::host::host_if_initialized() else { continue };
        let rooms = crate::heaps::rooms(&host.device);
        refusing.resize(rooms.len(), false);
        keeping.resize(rooms.len(), false);
        // The card's figures as last looked at: this thread never asks the system for them.
        let card = crate::cardmem::last_figures();
        let commit_pressed = crate::commit::pressed();
        let now = Instant::now();
        for (i, r) in rooms.iter().enumerate() {
            let (room, pressed) = if r.on_card {
                // (No figures: nothing is made ahead in the card's memory, and nothing given back.)
                let reserve = |f: &crate::cardmem::Figures| if crate::heaps::keep_empties_on() { f.reserve() } else { 0 };
                (card.is_some_and(|f| card_room(f.used, f.target(), reserve(&f), r.size)), card.is_some_and(|f| f.used >= f.target()))
            } else {
                (!commit_pressed, commit_pressed)
            };
            // Whether more empty heaps than the spare stay (2026-12-28). While there is no room
            // for them, one goes at each look. (No figures at this look, as while another thread
            // takes them: the answer stays, so that no heap goes for that.)
            keeping[i] = if r.on_card {
                card.map_or(keeping[i], |f| card_keeps(keeping[i], f.used, f.target(), f.reserve(), r.size))
            } else {
                !commit_pressed
            };
            if crate::heaps::room_to_keep(r.kind, keeping[i]) {
                tracing::debug!(kind = r.kind as usize, mb = r.size >> 20, "next heap ahead: a kept empty heap given back");
            }
            if r.kind == Kind::CardGeometryTiles && crate::heaps::pace_geometry(card) {
                tracing::debug!("next heap ahead: an empty heap of the streamed geometry's chunks given back");
            }
            let what = step(r.wanted, r.empty, room, pressed);
            if what != Step::Refuse {
                refusing[i] = false;
            }
            match what {
                Step::Nothing => {}
                Step::Refuse => {
                    if !std::mem::replace(&mut refusing[i], true) {
                        COUNT[2].fetch_add(1, Relaxed);
                    }
                }
                Step::GiveBack => {
                    // (Only the card's heaps of buffers know since when they are empty.)
                    if r.kind == Kind::Card && crate::heaps::release_idle_empty(r.kind) {
                        COUNT[3].fetch_add(1, Relaxed);
                        tracing::debug!(mb = r.size >> 20, "next heap ahead: the card's empty heap given back under pressure");
                    }
                }
                Step::Make => {
                    if made_at.is_some_and(|at| now.duration_since(at) < GAP) {
                        continue;
                    }
                    let began = Instant::now();
                    let made = crate::heaps::make_next(&host.device, r.kind, r.size);
                    COUNT[if made { 0 } else { 1 }].fetch_add(1, Relaxed);
                    if made {
                        tracing::debug!(
                            kind = r.kind as usize,
                            mb = r.size >> 20,
                            ms = began.elapsed().as_millis() as u64,
                            "next heap ahead: made"
                        );
                    }
                    made_at = Some(Instant::now());
                    // One a look.
                    break;
                }
            }
        }
    }
}

/// For the session watch's minute line (`crate::madeahead::minute`). `None`
/// while off.
pub(crate) fn minute() -> Option<String> {
    if !on() {
        return None;
    }
    let [made, none, refused, back] = [0, 1, 2, 3].map(|i| COUNT[i].load(Relaxed));
    let [heaps, bytes, free, largest] = crate::heaps::kind_figures(Kind::Card);
    Some(format!(
        "next heap ahead (CMAC_NEXT_HEAP_AHEAD): {made} heaps made ahead by the worker since the start, {none} asks that made \
         none, {refused} times not made for want of memory, {back} empty heaps given back under pressure; the card's heaps of \
         buffers now: {heaps} heaps {} MB, in use {:.1} MB, free {:.1} MB, largest free run {:.1} MB",
        bytes >> 20,
        (bytes - free) as f64 / 1048576.0,
        free as f64 / 1048576.0,
        largest as f64 / 1048576.0,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On by default: only `0` and the words for off leave the heaps to the
    /// asks, as before.
    #[test]
    fn it_is_on_unless_0_or_off() {
        for off in ["0", " 0 ", "off", "OFF", "false", "no"] {
            assert!(!on_of(Some(off)), "{off:?}");
        }
        for on in [None, Some(""), Some(" "), Some("1"), Some(" 1 "), Some("on"), Some("yes")] {
            assert!(on_of(on), "{on:?}");
        }
    }

    /// Off, the sweep's call a second starts no thread, however often it
    /// comes: so no look is taken and no heap is made ahead or given back
    /// (the worker alone calls into `crate::heaps` for that, and there is no
    /// timer). On, one thread is started, once.
    #[test]
    fn off_starts_no_worker_and_on_starts_one_once() {
        let once = OnceLock::new();
        let mut spawned = 0;
        for _ in 0..10_000 {
            start_from(false, &once, || spawned += 1);
        }
        assert_eq!(spawned, 0);
        assert!(once.get().is_none(), "off leaves no trace");
        for _ in 0..10_000 {
            start_from(true, &once, || spawned += 1);
        }
        assert_eq!(spawned, 1);
    }

    /// The real `start`, `minute` and counters in a process of its own, where
    /// the switch is off: no worker, nothing counted, no line.
    #[test]
    fn switched_off_nothing_of_this_file_runs() {
        const NAME: &str = "nextheap::tests::switched_off_nothing_of_this_file_runs";
        if crate::pager::alone::run(NAME, &[("CMAC_NEXT_HEAP_AHEAD", "0")]) {
            return;
        }
        assert!(!on());
        for _ in 0..100 {
            start();
        }
        assert!(!STARTED.load(Relaxed), "no worker thread while the switch is off");
        assert!(COUNT.iter().all(|n| n.load(Relaxed) == 0), "nothing made ahead, refused or given back");
        assert!(minute().is_none(), "and no line in the minute's log");
    }

    #[test]
    fn a_heap_is_made_ahead_only_when_wanted_with_room_and_no_pressure() {
        let s = step;
        assert_eq!(s(true, false, true, false), Step::Make);
        // Not wanted, or an empty heap is there already.
        assert_eq!(s(false, false, true, false), Step::Nothing);
        assert_eq!(s(true, true, true, false), Step::Nothing);
        // Wanted, and no room or pressure: not made, and counted.
        assert_eq!(s(true, false, false, false), Step::Refuse);
        assert_eq!(s(true, false, true, true), Step::Refuse);
    }

    /// (That it has stayed empty for five seconds is `crate::heaps`' own test.)
    #[test]
    fn an_empty_heap_is_asked_back_only_under_pressure() {
        assert_eq!(step(false, true, true, true), Step::GiveBack);
        assert_eq!(step(true, true, false, true), Step::GiveBack);
        assert_eq!(step(false, true, true, false), Step::Nothing, "no pressure: the spare stays, as before");
        assert_eq!(step(false, false, true, true), Step::Nothing);
    }

    /// The card stays a whole heap under the layer's target after a heap made
    /// ahead: on a 16 GB card with 10 GB in use there is room, at the target
    /// there is none.
    #[test]
    fn a_card_heap_is_made_ahead_only_with_two_heaps_of_room_under_the_target() {
        const HEAP: u64 = 128 << 20;
        let target = (16u64 << 30) - (16u64 << 30) / 32;
        assert!(card_room(10 << 30, target, 0, HEAP));
        assert!(card_room(target - 2 * HEAP, target, 0, HEAP));
        assert!(!card_room(target - 2 * HEAP + 1, target, 0, HEAP));
        assert!(!card_room(target, target, 0, HEAP));
        assert!(!card_room(u64::MAX, target, 1 << 30, HEAP), "no overflow");
        // Not within the reserve either.
        assert!(card_room(target - (1 << 30) - 2 * HEAP, target, 1 << 30, HEAP));
        assert!(!card_room(target - (1 << 30) - 2 * HEAP + 1, target, 1 << 30, HEAP));
    }

    /// 2026-12-29: ten minutes on cards of 8, 12 and 16 GB with the use going up and down by four
    /// heaps around each of the marks. As it was, the trimmer let the spare go and this made it
    /// again hundreds of times; now a heap goes every half minute at the very most.
    #[test]
    fn a_card_near_its_line_does_not_make_and_release_over_and_over() {
        const LOOKS: u64 = 12_000;
        let look_ms = LOOK.as_millis() as u64;
        for (budget, size) in [(7u64 << 30, 32u64 << 20), (10_900 << 20, 128 << 20), (14_350 << 20, 128 << 20)] {
            let figures = crate::cardmem::Figures { budget, system: budget, used: 0 };
            let (target, reserve) = (figures.base_target(), figures.reserve());
            let line = target - reserve;
            let run = |around: u64, before: bool| {
                let (mut empty_since, mut gone_at) = (None::<u64>, 0u64);
                let (mut made, mut released) = (0u64, 0u64);
                for look in 1..=LOOKS {
                    let now = look * look_ms;
                    // Up and down again in eight seconds.
                    let at = look % 160;
                    let wave = if at < 80 { at } else { 160 - at } * size / 20;
                    let used = around - 2 * size + wave + if empty_since.is_some() { size } else { 0 };
                    let room = card_room(used, target, if before { 0 } else { reserve }, size);
                    let pressed = used >= target;
                    if before {
                        // The trimmer, four times a second.
                        if look % 5 == 0 && used + reserve > target && empty_since.take().is_some() {
                            released += 1;
                            continue;
                        }
                    }
                    match step(true, empty_since.is_some(), room, pressed) {
                        Step::Make => (empty_since, made) = (Some(now), made + 1),
                        Step::GiveBack
                            if empty_since.is_some_and(|since| now - since >= 5_000)
                                && (before || crate::heaps::idle_gap_over(gone_at, now)) =>
                        {
                            (empty_since, gone_at, released) = (None, now, released + 1);
                        }
                        _ => {}
                    }
                }
                (made, released)
            };
            for around in [line - 4 * size, line - size, line, line + size, target - size, target, budget] {
                let (made, released) = run(around, false);
                assert!(made <= 21 && released <= 21, "{budget} around {around}: {made} made, {released} released");
            }
            let (made, _) = run(line, true);
            assert!(made > 300, "{budget}: as it was, {made}");
        }
    }

    /// Empty heaps are kept from two heaps under the textures' reserve on, and given back once
    /// the use reaches it.
    #[test]
    fn empty_heaps_are_kept_while_the_textures_have_their_reserve() {
        const HEAP: u64 = 128 << 20;
        let (target, reserve) = (15u64 << 30, 512u64 << 20);
        let line = target - reserve;
        assert!(card_keeps(false, 10 << 30, target, reserve, HEAP));
        assert!(card_keeps(false, line - 2 * HEAP, target, reserve, HEAP));
        assert!(!card_keeps(false, line - 2 * HEAP + 1, target, reserve, HEAP));
        assert!(card_keeps(true, line, target, reserve, HEAP), "kept until the reserve is reached");
        assert!(!card_keeps(true, line + 1, target, reserve, HEAP));
        assert!(!card_keeps(true, u64::MAX, target, reserve, HEAP), "no overflow");
    }

    /// A long random run of looks, with heaps wanted, made, used up, emptied
    /// and pressure coming and going: there is never more than one empty heap
    /// made ahead at a time, none is made under pressure or without room, and
    /// what pressure finds empty for five seconds goes.
    #[test]
    fn a_long_random_run_never_holds_more_than_one_empty_heap_ahead() {
        let mut seed = 0x6a09_e667_f3bc_c908u64;
        let mut random = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        // The kind's heaps as the worker sees them: full ones, and at most one empty.
        let (mut full, mut empty) = (1u32, false);
        let mut empty_for: Option<Duration> = None;
        let (mut made, mut back, mut refused) = (0u32, 0u32, 0u32);
        for look in 0..200_000u32 {
            // Pressure and room come in stretches.
            let pressed = (look / 3_000) % 4 == 3;
            let room = !pressed && (look / 1_000) % 5 != 4;
            // The title takes the empty heap into use now and then.
            if empty && random(400) == 0 {
                (full, empty, empty_for) = (full + 1, false, None);
            }
            empty_for = if empty { Some(empty_for.map_or(Duration::ZERO, |d| d + LOOK)) } else { None };
            // (`wanted`: every heap is full and none is empty, as `Pool::wants_next` has it.)
            match step(!empty, empty, room, pressed) {
                Step::Make => {
                    assert!(room && !pressed && !empty);
                    (empty, made) = (true, made + 1);
                }
                Step::GiveBack => {
                    assert!(pressed && empty);
                    // (`crate::heaps::release_idle_empty`: only after five seconds empty.)
                    if empty_for.is_some_and(|d| d >= Duration::from_secs(5)) {
                        (empty, empty_for, back) = (false, None, back + 1);
                    }
                }
                Step::Refuse => refused += 1,
                Step::Nothing => {}
            }
        }
        // (Each happened at all; how often is the pattern's, not the code's.)
        assert!(made > 10 && back > 0 && refused > 0, "{made} made, {back} given back, {refused} refused");
        // Every heap made ahead was taken into use or given back, but for the one there may be now.
        assert_eq!(made, (full - 1) + back + u32::from(empty));
    }
}
