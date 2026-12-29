//! Who had a large part of the graphics heap marked as the card's to write, which
//! `CMAC_HEAP_SAME` (`crate::same`) sends whether it changed or not from then on.
//! Ours, 2026-12-29.
//!
//! In long play the whole heap was marked so from one second to the next, and
//! nothing said by what. Such a mark is for good, so it is said when it is made
//! ([`LEAST`] bytes or more that were not marked before): the way it came
//! ([`Way`]), the program, the place. And once a minute, for each program that did
//! it, how often it was bound since: a program that comes now and then could be
//! dealt with otherwise than one that comes in every frame. Nothing here changes
//! what is marked or sent.

use std::panic::Location;
use std::sync::atomic::{
    AtomicBool, AtomicU64, AtomicUsize, Ordering::AcqRel, Ordering::Acquire, Ordering::Relaxed, Ordering::Release,
};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The fewest bytes, not marked before, that are worth a line.
pub(super) const LEAST: usize = 1 << 20;

/// The lines about one program, and the programs there are lines about.
const LINES: u32 = 4;
const PROGRAMS: usize = 64;

/// The programs whose binds are counted.
const WATCHES: usize = 16;

/// The time between two lines about their binds.
const PAUSE: Duration = Duration::from_secs(60);

/// The way a mark came.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Way {
    /// A program that keeps off what the title's processor alone writes was given the heap.
    Keeper,
    /// A view to write in a table the program names.
    Table,
    /// A root view to write, which has no size.
    Root,
    /// Title memory by address.
    Address,
    /// A view to write was made, and a program bound before may use such a view.
    View,
    /// The program may use views to write that its bind does not name.
    Picked,
    /// No program's bind: a copy, or another command that writes.
    Command,
}

impl Way {
    /// The way of a mark told by the layer's file `file`; `asker`: in a stage's bind, and
    /// whether while its tables are looked at.
    fn of(file: &str, asker: Option<bool>) -> Way {
        match asker {
            _ if file.rsplit(['/', '\\']).next() == Some("memory.rs") => Way::Address,
            Some(true) => Way::Table,
            Some(false) => Way::Root,
            None => Way::Command,
        }
    }

    fn words(self, whole: bool) -> &'static str {
        match self {
            Way::Keeper => "a program known to keep off what the title's processor alone writes, given the rest of the heap",
            Way::Table if whole => "a view of the whole heap in a table",
            Way::Table => "a view of a part of the heap in a table",
            Way::Root => "a root write view without a size, from its address to the heap's end",
            Way::Address => "title memory by address, all of the copy",
            Way::View => "a write view made after a program that may use views its bind does not name",
            Way::Picked => "write views the program may use though its bind does not name them",
            Way::Command => "a copy or another command, no program's bind",
        }
    }
}

/// A program's hash as its first 16 letters.
type Key = [u64; 2];

fn key(hash: &str) -> Key {
    let mut letters = [0u8; 16];
    let most = hash.len().min(16);
    letters[..most].copy_from_slice(&hash.as_bytes()[..most]);
    [0, 8].map(|at| u64::from_le_bytes(letters[at..at + 8].try_into().expect("eight letters")))
}

fn letters(key: Key) -> String {
    let letters: Vec<u8> = key.iter().flat_map(|half| half.to_le_bytes()).filter(|&b| b != 0).collect();
    String::from_utf8_lossy(&letters).into_owned()
}

/// The binds of one program since the line before.
struct Watch {
    key: [AtomicU64; 2],
    binds: AtomicU64,
    frames: AtomicU64,
    /// The frame of the newest, plus one.
    newest: AtomicU64,
}

struct Lost {
    /// The programs there are lines about ([`key`]; 0: none), and how many.
    said: Mutex<Vec<(Key, u32)>>,
    watches: [Watch; WATCHES],
    /// How many of them are in use.
    used: AtomicUsize,
    /// When the line before was, and at which frame.
    line: Mutex<Option<(Instant, u64)>>,
}

static LOST: Lost = Lost::new();

impl Lost {
    const fn new() -> Lost {
        Lost {
            said: Mutex::new(Vec::new()),
            watches: [const {
                Watch {
                    key: [const { AtomicU64::new(0) }; 2],
                    binds: AtomicU64::new(0),
                    frames: AtomicU64::new(0),
                    newest: AtomicU64::new(0),
                }
            }; WATCHES],
            used: AtomicUsize::new(0),
            line: Mutex::new(None),
        }
    }

    /// Whether one more line about `program` is to be written; `Some(true)`: the last one.
    /// With `watch` its binds are counted from now on.
    fn say(&self, program: Option<&str>, watch: bool) -> Option<bool> {
        let key = program.map_or([0; 2], key);
        let mut said = self.said.lock().unwrap_or_else(|e| e.into_inner());
        if watch && program.is_some() {
            let used = self.used.load(Relaxed);
            if used < WATCHES && !self.watches[..used].iter().any(|w| w.is(key)) {
                for (half, to) in key.iter().zip(&self.watches[used].key) {
                    to.store(*half, Relaxed);
                }
                self.used.store(used + 1, Release);
            }
        }
        let at = said.iter().position(|(of, _)| *of == key).unwrap_or(said.len());
        if at == PROGRAMS {
            return None;
        }
        if at == said.len() {
            said.push((key, 0));
        }
        let lines = &mut said[at].1;
        *lines += 1;
        (*lines <= LINES).then_some(*lines == LINES)
    }

    /// Program `hash` is bound, in frame `frame`.
    fn bound(&self, hash: &str, frame: u64) {
        let key = key(hash);
        if let Some(watch) = self.watches[..self.used.load(Acquire)].iter().find(|w| w.is(key)) {
            watch.binds.fetch_add(1, Relaxed);
            let this = frame + 1;
            if watch.newest.load(Relaxed) != this && watch.newest.swap(this, Relaxed) != this {
                watch.frames.fetch_add(1, Relaxed);
            }
        }
    }

    /// The line about the binds since the one before, when it is time for it.
    fn since(&self, now: Instant, frame: u64) -> Option<String> {
        let used = self.used.load(Acquire);
        if used == 0 {
            return None;
        }
        let mut line = self.line.lock().unwrap_or_else(|e| e.into_inner());
        let (at, from) = *line.get_or_insert((now, frame));
        let passed = now.saturating_duration_since(at);
        if passed < PAUSE {
            return None;
        }
        *line = Some((now, frame));
        let programs: Vec<String> = self.watches[..used]
            .iter()
            .map(|w| {
                let [binds, frames] = [&w.binds, &w.frames].map(|n| n.swap(0, Relaxed));
                format!("{} {binds} times in {frames} frames", letters([0, 1].map(|i| w.key[i].load(Relaxed))))
            })
            .collect();
        Some(format!(
            "CMAC_HEAP_SAME since: of the programs that had a part of the title's graphics heap marked as the card's, bound in the \
             last {:.0} s ({} frames): {}",
            passed.as_secs_f64(),
            frame.saturating_sub(from),
            programs.join(", ")
        ))
    }
}

impl Watch {
    fn is(&self, key: Key) -> bool {
        self.key[0].load(Relaxed) == key[0] && self.key[1].load(Relaxed) == key[1]
    }
}

/// The card was given `len` bytes at heap offset `at` to write, `new` of them ([`LEAST`] or
/// more) not marked before, of a heap of `all`. `way`: where the caller knows it.
#[cold]
pub(super) fn given(way: Option<Way>, (at, len): (usize, usize), new: usize, all: usize, by: &'static Location<'static>) {
    let asker = crate::same::asker();
    let way = way.unwrap_or_else(|| Way::of(by.file(), asker.as_ref().map(|asker| asker.tables)));
    let program = asker.as_ref().map(|asker| asker.hash.as_str());
    let Some(last) = LOST.say(program, way != Way::Keeper) else { return };
    let program = asker.as_ref().map_or_else(|| "none".to_owned(), |asker| format!("{} ({})", asker.hash, asker.stage));
    tracing::info!(
        "CMAC_HEAP_SAME marks: frame {}: {:.1} MB more of the title's graphics heap ({:.1} MB) go over from now on whether they \
         changed or not, as the card may write there: {}; program {program}, {len:#x} bytes at {at:#x}, by {by}{}",
        crate::frame::current(),
        new as f64 / 1e6,
        all as f64 / 1e6,
        way.words(len > all / 2),
        if last { " (the last line about this program)" } else { "" },
    );
}

/// A part that the title's processor alone writes (from, to and end, heap offsets) is not
/// what it `was`: `new` bytes of the heap were marked for it.
#[cold]
pub(super) fn moved(was: (usize, usize, usize), now: (usize, usize, usize), new: usize) {
    let kib = |(from, to, end): (usize, usize, usize)| format!("KiB {:x} to {:x}, end {:x}", from >> 10, to >> 10, end >> 10);
    tracing::info!(
        "CMAC_HEAP_SAME marks: frame {}: {:.1} MB more of the title's graphics heap go over from now on whether they changed or \
         not: a part that the title's processor alone writes moved ({}; now {}), so none is taken for one any more",
        crate::frame::current(),
        new as f64 / 1e6,
        kib(was),
        kib(now),
    );
}

/// The processor's part of a frame heap ends lower than ever: `new` bytes ([`LEAST`] or more)
/// at heap offset `at` were marked for it.
#[cold]
pub(super) fn lowered(at: usize, new: usize) {
    tracing::info!(
        "CMAC_HEAP_SAME marks: frame {}: {:.1} MB more of the title's graphics heap go over from now on whether they changed or \
         not: a frame heap's top cursor went lower, to {at:#x}",
        crate::frame::current(),
        new as f64 / 1e6,
    );
}

/// Program `hash`, that may write, is bound. One load as long as none had a part marked.
#[inline]
pub(super) fn bound(hash: &str) {
    if LOST.used.load(Relaxed) != 0 {
        LOST.bound(hash, crate::frame::current());
    }
}

/// Once a second (`super::line`).
pub(super) fn second() {
    if let Some(line) = LOST.since(Instant::now(), crate::frame::current()) {
        tracing::info!("{line}");
    }
    if let Some(after) = lose_after() {
        LOSE.second(after);
    }
}

/// `CMAC_HEAP_SAME_LOSE=<seconds>` (off; a measurement's): so many seconds after the world is
/// first seen, a program that is known to keep off what the title's processor alone writes is
/// taken once for one that is not, and with that the whole heap is marked as the card's for
/// good. What long play does by itself, in a short flight. 2026-12-29.
fn lose_after() -> Option<Duration> {
    static AFTER: OnceLock<Option<Duration>> = OnceLock::new();
    *AFTER.get_or_init(|| {
        let value = std::env::var("CMAC_HEAP_SAME_LOSE").ok()?;
        let after = lose_asked(&value);
        match after {
            Some(after) => tracing::warn!(
                "CMAC_HEAP_SAME_LOSE: a test: {} s after the world is first seen the whole heap is marked as the card's on purpose, \
                 and CMAC_HEAP_SAME leaves nothing out from then on",
                after.as_secs()
            ),
            None => tracing::info!("CMAC_HEAP_SAME_LOSE: \"{value}\" is no number of seconds from 1 on: off"),
        }
        after
    })
}

/// The seconds that `value` asks for; none for 0 and what is no whole number.
fn lose_asked(value: &str) -> Option<Duration> {
    value.trim().parse::<u64>().ok().filter(|&seconds| seconds > 0).map(Duration::from_secs)
}

struct Lose {
    /// When the world was first seen.
    world: Mutex<Option<Instant>>,
    /// The next program that keeps off is taken for one that does not.
    due: AtomicBool,
    /// It was due before.
    over: AtomicBool,
}

static LOSE: Lose = Lose::new();

impl Lose {
    const fn new() -> Lose {
        Lose { world: Mutex::new(None), due: AtomicBool::new(false), over: AtomicBool::new(false) }
    }

    /// Whether it is time now, `after` the first second in which the world was `seen`: once.
    fn time(&self, after: Duration, seen: bool, now: Instant) -> bool {
        let mut world = self.world.lock().unwrap_or_else(|e| e.into_inner());
        if world.is_none() && seen {
            *world = Some(now);
        }
        world.is_some_and(|at| now.saturating_duration_since(at) >= after) && !self.over.swap(true, Relaxed)
    }

    fn second(&self, after: Duration) {
        if self.over.load(Relaxed) || !self.time(after, crate::sessionwatch::clock().in_world(), Instant::now()) {
            return;
        }
        // (Not `CMAC_AMD_HEAP_SAME`'s way, which has a check of its own.)
        if !super::direct::wanted() || super::direct::known().is_none() {
            tracing::warn!("CMAC_HEAP_SAME_LOSE: CMAC_HEAP_SAME is not in use here, there is nothing to lose");
            return;
        }
        tracing::warn!(
            "CMAC_HEAP_SAME_LOSE: frame {}, {} s after the world was first seen: the next program that is given the whole heap is \
             taken for one that writes all of it",
            crate::frame::current(),
            after.as_secs()
        );
        self.due.store(true, Release);
    }

    /// Whether the program that asks now is the one: a single one is.
    fn takes(&self) -> bool {
        self.due.load(Relaxed) && self.due.swap(false, AcqRel)
    }
}

/// Whether the program that is given the whole heap now, and keeps off what the title's
/// processor alone writes, is to be taken for one that does not (`CMAC_HEAP_SAME_LOSE`).
/// One load where that is not set.
pub(super) fn takes_a_keeper() -> bool {
    LOSE.takes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_way_is_told_by_the_file_and_what_is_bound() {
        assert_eq!(Way::of(r"crates\cmac-gpu\src\draw.rs", Some(true)), Way::Table);
        assert_eq!(Way::of("crates/cmac-gpu/src/draw.rs", Some(false)), Way::Root);
        assert_eq!(Way::of("crates/cmac-gpu/src/list.rs", None), Way::Command);
        for asker in [None, Some(false), Some(true)] {
            assert_eq!(Way::of(r"crates\cmac-gpu\src\memory.rs", asker), Way::Address);
        }
        assert_eq!(Way::of("src/titlememory.rs", None), Way::Command);
        assert_ne!(Way::Table.words(true), Way::Table.words(false));
    }

    #[test]
    fn a_program_has_few_lines_and_the_last_says_so() {
        let lost = Lost::new();
        for _ in 1..LINES {
            assert_eq!(lost.say(Some("17af15c4015cb4b6"), false), Some(false));
        }
        assert_eq!(lost.say(Some("17af15c4015cb4b6"), false), Some(true));
        assert_eq!(lost.say(Some("17af15c4015cb4b6"), false), None);
        assert_eq!(lost.say(Some("17af15c4015cb4b7"), false), Some(false), "another program");
        assert_eq!(lost.say(None, true), Some(false), "no program");
        for nth in 0..2 * PROGRAMS {
            lost.say(Some(&format!("{nth:016x}")), true);
        }
        assert_eq!(lost.said.lock().unwrap().len(), PROGRAMS);
        assert_eq!(lost.used.load(Relaxed), WATCHES);
    }

    #[test]
    fn the_binds_of_the_programs_that_marked_are_counted_by_the_minute() {
        let (lost, start) = (Lost::new(), Instant::now());
        let after = |s| start + Duration::from_secs(s);
        lost.bound("aaaabbbbccccdddd", 1);
        assert_eq!(lost.since(after(500), 1), None, "nobody marked anything");
        lost.say(Some("17af15c4015cb4b6"), false);
        assert_eq!(lost.used.load(Relaxed), 0, "one that keeps off is not counted");
        lost.say(Some("aaaabbbbccccdddd"), true);
        lost.say(Some("aaaabbbbccccdddd"), true);
        lost.say(Some("eeeeffff00001111"), true);
        assert_eq!(lost.used.load(Relaxed), 2);
        assert_eq!(lost.since(after(1000), 100), None, "the first look");
        for frame in [101, 101, 101, 140, 141] {
            lost.bound("aaaabbbbccccdddd", frame);
            lost.bound("aaaabbbbccccddde", frame);
        }
        assert_eq!(lost.since(after(1059), 2400), None);
        let line = lost.since(after(1060), 2500).expect("a minute is over");
        assert!(line.contains("last 60 s (2400 frames)"), "{line}");
        assert!(line.contains("aaaabbbbccccdddd 5 times in 3 frames"), "{line}");
        assert!(line.contains("eeeeffff00001111 0 times in 0 frames"), "{line}");
        assert_eq!(lost.since(after(1100), 2600), None);
        let line = lost.since(after(1120), 2600).expect("another");
        assert!(line.contains("aaaabbbbccccdddd 0 times in 0 frames"), "{line}");
    }

    #[test]
    fn only_a_number_of_seconds_asks_for_the_loss() {
        assert_eq!(lose_asked(" 60 "), Some(Duration::from_secs(60)));
        assert_eq!(lose_asked("1"), Some(Duration::from_secs(1)));
        for value in ["", "0", "off", "-5", "1.5", "writer:60"] {
            assert_eq!(lose_asked(value), None, "{value:?}");
        }
    }

    #[test]
    fn the_loss_comes_once_and_so_long_after_the_world() {
        let (lose, start, after) = (Lose::new(), Instant::now(), Duration::from_secs(60));
        let at = |s| start + Duration::from_secs(s);
        assert!(!lose.time(after, false, at(0)) && !lose.time(after, false, at(300)), "no world yet");
        assert!(!lose.time(after, true, at(400)));
        // (A loading screen in between does not start it anew.)
        assert!(!lose.time(after, false, at(459)));
        assert!(lose.time(after, false, at(460)));
        assert!(!lose.time(after, true, at(461)) && !lose.time(after, true, at(900)), "once a run");
        assert!(!lose.takes(), "not due before it is said");
        lose.due.store(true, Release);
        assert!(lose.takes());
        assert!(!lose.takes(), "one program alone");
    }

    #[test]
    fn a_hash_comes_back_from_its_key() {
        for hash in ["17af15c4015cb4b6", "abc", ""] {
            assert_eq!(letters(key(hash)), hash);
        }
        assert_eq!(letters(key("17af15c4015cb4b6-more")), "17af15c4015cb4b6");
    }
}
