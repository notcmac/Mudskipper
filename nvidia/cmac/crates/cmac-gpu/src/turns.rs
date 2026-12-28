//! Two ways of doing one thing compared within one run, by turns: a tool for
//! measuring, off unless `CMAC_TURNS` names what takes turns.
//!
//! Two runs never show the same scene: the same flight over the same city
//! differs by a frame a second or more from one to the next, which is as much
//! as most changes are worth. Here the frames go by blocks (`CMAC_TURNS_BLOCK`,
//! 60 frames). The odd blocks run what `CMAC_TURNS` names, the even ones do
//! not, and each odd block is compared with the two around it. The first fifth
//! of a block is left out (lists recorded before the turn, the card's queue),
//! and so is a block beside one of fewer than [`DRAWS`] draws a frame: a menu
//! or a loading screen.
//!
//! `CMAC_TURNS` holds words with commas between them, which take a block each
//! one after the other; `+` joins what belongs to one block. A word is one of
//! [`WAYS`], or `option=choice`, an option of the F1 menu that takes effect at
//! once, by its key and a choice's text in the settings file: lent for the
//! block and taken back after it, the file untouched. `nothing` shows how much
//! two equal ways differ. The frame rate must not be capped.
//!
//! Beside the frame's time it says what a draw costs the threads that translate the title's lists,
//! in processor cycles ([`Translating`]): a few percent of that work are far below what a frame's
//! time can show, and are plain there.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// What can take turns, by its bit in the masks.
#[derive(Clone, Copy)]
#[repr(u32)]
pub(crate) enum Way {
    /// Nothing: how much two equal ways differ.
    Nothing = 0,
    /// The title's own checkerboard program for the sun's shadows
    /// (`CMAC_FULL_SUN_SHADOWS`).
    HalfSun = 1,
    /// Windows' background compiler threads beside the title's cores
    /// (`CMAC_DRIVER_THREADS_ASIDE`, `crate::aside`).
    DriverThreadsAside = 2,
    /// Streamline's spinning flip tracker on the last core, idle while no frame is generated
    /// (`crate::aside`).
    QuietTracker = 3,
    /// Binds as with `CMAC_LEAN_BINDS=0` (`crate::lean`).
    HeavyBinds = 4,
    /// Tables as with `CMAC_TABLES_AT_FILL=0` (`crate::tabletold`).
    TablesAtBind = 5,
    /// Tables filled by the title's own function, as with `CMAC_NATIVE_TABLES=0`
    /// (`crate::nativefill`).
    TitlesFill = 6,
    /// Buffers' copies found again after any change, as with `CMAC_NATIVE_FINDS=0`
    /// (`crate::nativefind`).
    FindsAnew = 7,
    /// Programs asked at every bind, as with `CMAC_NATIVE_BINDS=0` (`crate::nativebind`).
    BindsAsked = 8,
    /// Every table told and built, as with `CMAC_NATIVE_REPEATS=0` (`crate::nativeagain`).
    TablesTold = 9,
    /// A list made for every stage's tables, as with `CMAC_NATIVE_DIRECT=0`
    /// (`crate::nativedirect`).
    ListsMade = 10,
    /// Every entry of a stage worked out at every bind, as with `CMAC_NATIVE_KEEP=0`
    /// (`crate::nativekeep`).
    BoundAnew = 11,
}

const WAYS: [(&str, Way); 12] = [
    ("nothing", Way::Nothing),
    ("halfsun", Way::HalfSun),
    ("asidethreads", Way::DriverThreadsAside),
    ("quiettracker", Way::QuietTracker),
    ("heavybinds", Way::HeavyBinds),
    ("tablesatbind", Way::TablesAtBind),
    ("titlesfill", Way::TitlesFill),
    ("findsanew", Way::FindsAnew),
    ("bindsasked", Way::BindsAsked),
    ("tablestold", Way::TablesTold),
    ("listsmade", Way::ListsMade),
    ("boundanew", Way::BoundAnew),
];

/// Fewer draws a frame than this, and a block tells nothing.
const DRAWS: u64 = 2000;

/// What takes one turn: its name, the ways' mask and the options lent.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Turn {
    name: String,
    mask: u32,
    options: Vec<String>,
}

fn named(text: &str) -> Vec<Turn> {
    text.split(',')
        .map(|together| {
            let words = || together.split('+').map(str::trim);
            let bit = |w: &str| WAYS.iter().find(|(n, _)| n.eq_ignore_ascii_case(w)).map_or(0, |(_, way)| 1 << *way as u32);
            Turn {
                name: together.trim().to_owned(),
                mask: words().fold(0, |m, w| m | bit(w)),
                options: words().filter(|w| w.contains('=')).map(str::to_owned).collect(),
            }
        })
        .filter(|t| t.mask != 0 || !t.options.is_empty())
        .collect()
}

fn asked() -> &'static [Turn] {
    static ASKED: OnceLock<Vec<Turn>> = OnceLock::new();
    ASKED.get_or_init(|| named(&std::env::var("CMAC_TURNS").unwrap_or_default()))
}

/// The frames of a block.
fn block() -> u64 {
    static FRAMES: OnceLock<u64> = OnceLock::new();
    *FRAMES.get_or_init(|| {
        let asked = std::env::var("CMAC_TURNS_BLOCK").ok().and_then(|v| v.trim().parse().ok());
        asked.filter(|n| (20..=2000).contains(n)).unwrap_or(60)
    })
}

/// The mask in force now.
static NOW: AtomicU32 = AtomicU32::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);

/// Whether `way` runs now.
pub(crate) fn on(way: Way) -> bool {
    NOW.load(Relaxed) & 1 << way as u32 != 0
}

/// Whether `way` is among those that take turns.
pub(crate) fn takes(way: Way) -> bool {
    asked().iter().any(|t| t.mask & 1 << way as u32 != 0)
}

/// Lends the title the options of a turn, and takes back those of the one before.
static LEND: OnceLock<fn(&[String])> = OnceLock::new();

/// What lends them (`cmac_hle::settings`).
pub fn options_lent_by(lend: fn(&[String])) {
    let _ = LEND.set(lend);
}

#[derive(Default)]
struct Blocks {
    now: Vec<u32>,
    /// The mean frame of each block's middle half, in microseconds; none for one of few draws.
    means: Vec<Option<f64>>,
    /// The mean of each block's slowest tenth: what the middle's mean leaves out, hitches among it.
    slowest: Vec<Option<f64>>,
    /// The draws a frame.
    draws: Vec<Option<f64>>,
    /// The draws made at the last block's end.
    drawn: u64,
    /// The cycles of translation a draw, and those spent at the last block's end.
    cycles: Vec<Option<f64>>,
    spent: u64,
}

static BLOCKS: Mutex<Blocks> = Mutex::new(Blocks {
    now: Vec::new(),
    means: Vec::new(),
    slowest: Vec::new(),
    draws: Vec::new(),
    drawn: 0,
    cycles: Vec::new(),
    spent: 0,
});

/// The processor cycles spent translating the title's lists so far, on every thread that does.
static SPENT: AtomicU64 = AtomicU64::new(0);

/// A piece of a list being translated on this thread: what it takes is counted at its end.
pub(crate) struct Translating(u64);

/// Counts from here on; none with nothing in turn.
pub(crate) fn translating() -> Option<Translating> {
    (!asked().is_empty()).then(|| Translating(crate::thinhitch::thread_cycles()))
}

impl Drop for Translating {
    fn drop(&mut self) {
        SPENT.fetch_add(crate::thinhitch::thread_cycles().saturating_sub(self.0), Relaxed);
    }
}

/// A frame was presented, `interval` after the one before.
pub(crate) fn presented(interval: Duration) {
    let turns = asked();
    if turns.is_empty() {
        return;
    }
    let (frame, block) = (FRAMES.fetch_add(1, Relaxed), block());
    let mut b = BLOCKS.lock().unwrap_or_else(|e| e.into_inner());
    if frame % block >= block / 5 {
        b.now.push(interval.as_micros().min(u128::from(u32::MAX)) as u32);
    }
    if frame % block != block - 1 {
        return;
    }
    let next = frame / block + 1;
    let turn = (next % 2 == 1).then(|| &turns[(next / 2) as usize % turns.len()]);
    NOW.store(turn.map_or(0, |t| t.mask), Relaxed);
    let options = turns.iter().any(|t| !t.options.is_empty());
    let threads = takes(Way::DriverThreadsAside) || takes(Way::QuietTracker);
    if options || threads {
        // (Not on this thread, which holds the frame counter's lock.)
        let options = options.then(|| turn.map_or(Vec::new(), |t| t.options.clone()));
        let _ = std::thread::Builder::new().name("cmac-turns".into()).spawn(move || {
            if let (Some(options), Some(lend)) = (options, LEND.get()) {
                lend(&options);
            }
            if threads {
                crate::aside::turn();
            }
        });
    }
    let mut now = std::mem::take(&mut b.now);
    now.sort_unstable();
    let drawn = crate::draw::drawn();
    let made = drawn.saturating_sub(std::mem::replace(&mut b.drawn, drawn));
    let of = |frames: &[u32]| frames.iter().map(|&m| f64::from(m)).sum::<f64>() / frames.len().max(1) as f64;
    // (A block in turn may draw less by what it leaves out: those beside it say.)
    let counts = made >= DRAWS * block || b.means.len() % 2 == 1;
    b.means.push(counts.then(|| of(&now[now.len() / 4..now.len() * 3 / 4])));
    b.slowest.push(counts.then(|| of(&now[now.len() - now.len().div_ceil(10)..])));
    b.draws.push(counts.then(|| made as f64 / block as f64));
    let spent = SPENT.load(Relaxed);
    let cycles = spent.saturating_sub(std::mem::replace(&mut b.spent, spent));
    b.cycles.push(counts.then(|| cycles as f64 / made.max(1) as f64));
    let n = b.means.len();
    if n < 11 || n % 10 != 1 {
        return;
    }
    for (i, Turn { name, .. }) in turns.iter().enumerate() {
        let middle = compared(&b.means, i, turns.len());
        let slow = compared(&b.slowest, i, turns.len());
        let draws = compared(&b.draws, i, turns.len());
        let cycles = compared(&b.cycles, i, turns.len());
        tracing::info!(
            "turns (CMAC_TURNS), {name}: {:+.2} ms a frame, give or take {:.2}, over {} turns, of {:.2} ms without; {:+.0} of {:.0} draws; the slowest tenth {:+.2} ms, give or take {:.2}, of {:.2}; translating a draw {:+.0} cycles, give or take {:.0}, of {:.0}",
            middle.mean / 1e3,
            2.0 * middle.error / 1e3,
            middle.pairs,
            middle.around / 1e3,
            draws.mean,
            draws.around,
            slow.mean / 1e3,
            2.0 * slow.error / 1e3,
            slow.around / 1e3,
            cycles.mean,
            2.0 * cycles.error,
            cycles.around
        );
    }
}

struct Compared {
    /// By how much the turns differ from the blocks around them, and its standard error.
    mean: f64,
    error: f64,
    pairs: usize,
    /// The mean of the blocks around.
    around: f64,
}

/// Of the blocks' means, the odd ones of way `way` of `ways` against the two
/// around each. The first and last tenth of the differences are left out (a
/// scene that changed).
fn compared(means: &[Option<f64>], way: usize, ways: usize) -> Compared {
    let mut by: Vec<(f64, f64)> = (1 + 2 * way..means.len().saturating_sub(1))
        .step_by(2 * ways)
        .filter_map(|i| {
            let around = (means[i - 1]? + means[i + 1]?) / 2.0;
            Some((means[i]? - around, around))
        })
        .collect();
    by.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let cut = by.len() / 10;
    let by = &by[cut..by.len() - cut];
    let n = by.len().max(1) as f64;
    let mean = by.iter().map(|d| d.0).sum::<f64>() / n;
    let spread = by.iter().map(|d| (d.0 - mean).powi(2)).sum::<f64>() / (n - 1.0).max(1.0);
    Compared { mean, error: (spread / n).sqrt(), pairs: by.len(), around: by.iter().map(|d| d.1).sum::<f64>() / n }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_way_is_compared_with_the_blocks_around_it() {
        // A scene that gets heavier all along; of two ways the second is one
        // unit faster. Menus ahead of it, which count for nothing.
        let means: Vec<Option<f64>> = (0..101)
            .map(|i| (i >= 20 || i % 2 == 1).then(|| 30.0 + f64::from(i) * 0.5 - f64::from(u8::from(i % 4 == 3))))
            .collect();
        for (way, gain) in [(0, 0.0), (1, 1.0)] {
            let c = compared(&means, way, 2);
            assert!((c.mean + gain).abs() < 1e-9 && c.error < 1e-9, "{} {}", c.mean, c.error);
            assert_eq!(c.pairs, 16);
        }
        assert_eq!(compared(&[], 0, 1).pairs, 0);
    }

    #[test]
    fn the_words_of_a_turn() {
        assert!(named("").is_empty() && named("unknown, ,").is_empty());
        let turns = named("nothing, HalfSun + ray_reconstruction=off,frame_rate=60");
        let turn = |name: &str, mask, options: &[&str]| Turn {
            name: name.into(),
            mask,
            options: options.iter().map(|&o| o.into()).collect(),
        };
        assert_eq!(
            turns,
            [
                turn("nothing", 1, &[]),
                turn("HalfSun + ray_reconstruction=off", 2, &["ray_reconstruction=off"]),
                turn("frame_rate=60", 0, &["frame_rate=60"]),
            ]
        );
    }
}
