//! `mudskipper tune`: finds which of the game's shaders this PC's own card runs faster as
//! the translator makes them, and has Play use those.
//!
//! The engine has such a list built in (`cmac-gpu`'s `lmb081/faster.rs`), but it
//! was measured on an RTX 5070 Ti and is used on cards of that generation alone:
//! which of two translations is faster depends on how a card is built. This
//! measures it where it is played. The scene tool flies the same track again and
//! again ([`super::tool`]); in some flights the engine writes down what the card
//! took for each program (`CMAC_CARD_TIMES_FILE`). A program goes over only where
//! it was faster in both rounds, and stays over only where it still is once the
//! picked ones fly together. The list is kept only where the frame rate itself,
//! without the timing, is better than what the player has now by more than two
//! equal flights differ ([`KEPT`]).
//!
//! Nothing is sent anywhere, and no setting of the player's is changed: the list
//! is a file of its own beside the engine's cache ([`saved`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, bail, ensure};

use super::super::choices::{Choices, Maker};
use super::super::recommend::with_typed;
use super::{Entry, How, NO_GENERATION, Plan, Status, Variant, applied, folder, stopping, tool, with_switches, words};

/// The engine's switch that names the list.
pub(in crate::launcher) const ONLY: &str = "CMAC_LMB_ONLY";
/// The line that asks for the engine's own tunings of these programs too (`cmac-gpu`'s
/// `lmb081.rs`, `WITH_TUNINGS`).
const WITH_TUNINGS: &str = "# with the measured tunings";
const CARD: &str = "# card: ";
const GAIN: &str = "# fps: ";
/// About how many flights it takes.
pub(in crate::launcher) const FLIGHTS: u32 = 16;

/// Only a program that takes this much of a frame is worth a change (ms).
const LEAST: f64 = 0.0007;
/// What a program must gain before it goes over, as a part of what it takes now.
const EDGE: f64 = 0.01;
/// The engine writes a report every few seconds; the flight is the last of them.
const REPORTS: u32 = 11;
/// The least gain in frame rate a list is kept for, and what settles it without another pair.
/// (Two equal flights on one PC differ by about 1 %, 53.5 and 52.8 FPS on 2026-12-30: less than
/// this can be luck.)
const KEPT: f64 = 1.015;
const CLEAR: f64 = 1.03;

// ---- what the card took ---------------------------------------------------

/// What the card took for a program, or for two that draw together: ms a frame, and how often.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Cost {
    ms: f64,
    times: f64,
}

impl Cost {
    fn each(self) -> f64 {
        self.ms / self.times
    }
}

type Times = BTreeMap<String, Cost>;

/// The engine's file of one flight, its last [`REPORTS`] reports, each as heavy as it has frames.
fn read_times(text: &str) -> Times {
    let rows: Vec<(u32, f64, &str, Cost)> = text.lines().filter_map(row).collect();
    let last = rows.iter().map(|r| r.0).max().unwrap_or(0);
    let mut frames: BTreeMap<u32, f64> = BTreeMap::new();
    let mut times = Times::new();
    for (report, of, name, cost) in rows.into_iter().filter(|r| r.0 + REPORTS > last) {
        frames.insert(report, of);
        let sum = times.entry(name.to_owned()).or_default();
        sum.ms += cost.ms * of;
        sum.times += cost.times * of;
    }
    let all: f64 = frames.values().sum();
    times.retain(|_, sum| {
        (sum.ms, sum.times) = (sum.ms / all, sum.times / all);
        sum.times > 0.0
    });
    times
}

/// One line: report, frames, class, phase, name, ms a frame, times a frame, longest.
fn row(line: &str) -> Option<(u32, f64, &str, Cost)> {
    let mut f = line.split('\t');
    let (report, frames) = (f.next()?.parse().ok()?, f.next()?.parse().ok()?);
    let (class, phase, name) = (f.next()?, f.next()?, f.next()?);
    if phase != "all phases" || !(class == "compute" || class.starts_with("draws")) {
        return None;
    }
    Some((report, frames, name, Cost { ms: f.next()?.parse().ok()?, times: f.next()?.parse().ok()? }))
}

/// The programs a line of that file is of: `compute <hash>`, `draws: mesh <hash>`,
/// `draws: vertex <hash> + pixel <hash>`. None for anything else.
fn programs_of(name: &str) -> Vec<u64> {
    let hash = |h: &str| (h.len() == 16).then(|| u64::from_str_radix(h, 16).ok()).flatten();
    let all = if let Some(h) = name.strip_prefix("compute ") {
        vec![hash(h)]
    } else if let Some(draws) = name.strip_prefix("draws: ") {
        let (first, pixel) = draws.split_once(" + pixel ").map_or((draws, None), |(a, b)| (a, Some(b)));
        let first = first.strip_prefix("mesh ").or_else(|| first.strip_prefix("vertex ")).unwrap_or_default();
        std::iter::once(hash(first)).chain(pixel.map(hash)).collect()
    } else {
        Vec::new()
    };
    all.into_iter().collect::<Option<Vec<u64>>>().unwrap_or_default()
}

/// The programs worth trying: those of what took [`LEAST`] of a frame or more.
fn worth_trying(now: &Times) -> BTreeSet<u64> {
    now.iter().filter(|(_, cost)| cost.ms >= LEAST).flat_map(|(name, _)| programs_of(name)).collect()
}

// ---- picking ---------------------------------------------------------------

/// A program, or two that draw together, by both translators: ms a frame, for as many times.
#[derive(Clone, Debug, PartialEq)]
struct Kind {
    programs: Vec<u64>,
    now: f64,
    other: f64,
}

/// What was timed in every round of `now` and `other`. (The other translator's is the worst of
/// its rounds beside the flight it was flown with: one good round is chance as often as not.)
fn kinds(now: &[Times], other: &[Times]) -> Vec<Kind> {
    let Some(first) = now.first() else { return Vec::new() };
    let mut all = Vec::new();
    for name in first.keys() {
        let programs = programs_of(name);
        let rounds: Option<Vec<(Cost, Cost)>> = now.iter().zip(other).map(|(n, o)| Some((*n.get(name)?, *o.get(name)?))).collect();
        let Some(rounds) = rounds.filter(|r| !r.is_empty() && !programs.is_empty()) else { continue };
        let ms = rounds.iter().map(|(n, _)| n.ms).sum::<f64>() / rounds.len() as f64;
        let worst = rounds.iter().map(|(n, o)| o.each() / n.each()).fold(0.0, f64::max);
        if ms > 0.0 && worst.is_finite() {
            all.push(Kind { programs, now: ms, other: ms * worst });
        }
    }
    all
}

impl Kind {
    /// What it takes with the programs `over` made by the other translator. Two that draw together
    /// were only timed both ways at once: one of each is taken as half way, and a little more.
    fn with(&self, over: &BTreeSet<u64>) -> f64 {
        match self.programs.iter().filter(|p| over.contains(p)).count() {
            0 => self.now,
            n if n == self.programs.len() => self.other + EDGE * n as f64 * self.now,
            n => (self.now + self.other) / 2.0 + EDGE * (n + 1) as f64 * self.now,
        }
    }
}

/// The programs to put over, so that all of `kinds` take the least time together. (A program can
/// be in many of them, and be faster in one and slower in another: from none and from every one,
/// one or two that draw together are moved at a time while that makes the frame shorter.)
fn choose(kinds: &[Kind]) -> BTreeSet<u64> {
    let mut of: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
    for (at, kind) in kinds.iter().enumerate() {
        for program in &kind.programs {
            of.entry(*program).or_default().push(at);
        }
    }
    let singles: Vec<Vec<u64>> = of.keys().map(|p| vec![*p]).collect();
    let moves: Vec<Vec<u64>> = singles.into_iter().chain(kinds.iter().filter(|k| k.programs.len() > 1).map(|k| k.programs.clone())).collect();
    let cost = |touched: &BTreeSet<usize>, over: &BTreeSet<u64>| touched.iter().map(|at| kinds[*at].with(over)).sum::<f64>();
    let settle = |mut over: BTreeSet<u64>| {
        for _ in 0..40 {
            let mut moved = false;
            for group in &moves {
                let touched: BTreeSet<usize> = group.iter().flat_map(|p| of[p].iter().copied()).collect();
                for on in [true, false] {
                    let mut to = over.clone();
                    for program in group {
                        if on { to.insert(*program) } else { to.remove(program) };
                    }
                    let gain = cost(&touched, &over) + LEAST * over.len() as f64 - cost(&touched, &to) - LEAST * to.len() as f64;
                    if gain > 1e-7 {
                        (over, moved) = (to, true);
                    }
                }
            }
            if !moved {
                break;
            }
        }
        let every: BTreeSet<usize> = (0..kinds.len()).collect();
        (cost(&every, &over) + LEAST * over.len() as f64, over)
    };
    let (none, all) = (settle(BTreeSet::new()), settle(of.keys().copied().collect()));
    if all.0 < none.0 { all.1 } else { none.1 }
}

/// Those of `over` that are still faster once they fly together (`with`), over all they are in.
fn still_faster(over: &BTreeSet<u64>, now: &[Times], with: &Times) -> BTreeSet<u64> {
    let mut saved: BTreeMap<u64, f64> = BTreeMap::new();
    for (name, after) in with {
        let before: Vec<Cost> = now.iter().filter_map(|t| t.get(name).copied()).collect();
        if before.is_empty() {
            continue;
        }
        let each = before.iter().map(|c| c.each()).sum::<f64>() / before.len() as f64;
        let times = before.iter().map(|c| c.times).sum::<f64>() / before.len() as f64;
        for program in programs_of(name) {
            *saved.entry(program).or_default() += (each - after.each()) * times;
        }
    }
    over.iter().copied().filter(|p| saved.get(p).is_some_and(|s| *s > 0.0)).collect()
}

// ---- the list --------------------------------------------------------------

/// The list as the engine reads it (`CMAC_LMB_ONLY`).
fn as_list(over: &BTreeSet<u64>, tuned: bool, heading: &str) -> String {
    let mut text = heading.to_owned();
    if tuned {
        text.push_str(WITH_TUNINGS);
        text.push('\n');
    }
    for program in over {
        text.push_str(&format!("{program:016x}\n"));
    }
    text
}

/// While this program tunes: what is measured against is the player's start without a list.
static TUNING: AtomicBool = AtomicBool::new(false);

/// The lists kept for `card` in the engine's folder `own`. (Named by what is in them, so that the
/// engine and the shader preparation take another list for what it is: another choice of shaders.)
fn lists(own: &Path, card: &str) -> Vec<PathBuf> {
    let named = |p: &PathBuf| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("tuned-") && n.ends_with(".txt"));
    let of_card = |p: &PathBuf| std::fs::read_to_string(p).is_ok_and(|t| t.lines().any(|l| l.strip_prefix(CARD).is_some_and(|c| c.trim() == card)));
    std::fs::read_dir(own).into_iter().flatten().flatten().map(|e| e.path()).filter(named).filter(of_card).collect()
}

/// The list Play uses on this PC's card, if it was tuned.
pub(in crate::launcher) fn saved(own: &Path) -> Option<PathBuf> {
    if TUNING.load(Ordering::Acquire) {
        return None;
    }
    let (_, card, _) = super::super::pc::pc().card.as_ref()?;
    lists(own, card).into_iter().max()
}

/// What the list in use gained when it was made, before and after (FPS), as last looked at.
static GAINED: Mutex<Option<(f64, f64)>> = Mutex::new(None);

pub(in crate::launcher) fn gained() -> Option<(f64, f64)> {
    *GAINED.lock().unwrap_or_else(|e| e.into_inner())
}

fn gain_said(text: &str) -> Option<(f64, f64)> {
    let (from, to) = text.lines().find_map(|l| l.strip_prefix(GAIN))?.split_once(' ')?;
    Some((from.parse().ok()?, to.trim().parse().ok()?))
}

/// Looks at the list in use again.
pub(super) fn look() {
    let list = super::super::home().ok().and_then(|home| saved(&home.join("cmac")));
    let gain = list.and_then(|p| gain_said(&std::fs::read_to_string(p).ok()?));
    *GAINED.lock().unwrap_or_else(|e| e.into_inner()) = gain;
}

fn keep(own: &Path, card: &str, text: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(own)?;
    let to = own.join(format!("tuned-{}.txt", &blake3::hash(text.as_bytes()).to_hex()[..16]));
    let old = lists(own, card);
    std::fs::write(&to, text).with_context(|| format!("writing {}", to.display()))?;
    for list in old.into_iter().filter(|p| *p != to) {
        std::fs::remove_file(&list).with_context(|| format!("removing {}", list.display()))?;
    }
    Ok(to)
}

// ---- the flights -------------------------------------------------------------

struct Flights<'a> {
    c: &'a Choices,
    /// The launcher's window, for the flights' preparation progress (`tool::fly`).
    window: usize,
    track: usize,
    dir: PathBuf,
    made: u32,
    disturbed: u32,
    /// Told the number of each flight as it begins.
    say: &'a dyn Fn(u32),
}

/// How a tuning ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::launcher) enum Outcome {
    /// The list is kept: the frame rate before and with it, and how many shaders it changes.
    Better { from: f64, to: f64, shaders: usize },
    /// Nothing was changed: the frame rate was no better with the best list found.
    Same { from: f64, to: f64 },
    /// Nothing was changed: no shader is faster the other way.
    Nothing,
}

struct Flown {
    fps: f64,
    times: Times,
}

/// How often a flight that failed is flown again. (The scene tool now and then loses its place
/// at a flight's start. One such flight must not cost the player all those before it.)
const AGAIN: u32 = 2;

/// Does `once` until it goes well, [`AGAIN`] times more at most, unless it says that the player
/// ended it.
fn persisting<T>(mut once: impl FnMut() -> (Result<T>, bool)) -> Result<T> {
    let mut left = AGAIN;
    loop {
        match once() {
            (Err(e), false) if left > 0 => {
                left -= 1;
                println!("  {e:#}: flown again");
            }
            (done, _) => return done,
        }
    }
}

impl Flights<'_> {
    /// One flight with the list `list` (`None`: as the player has it now), `timed` or not. One
    /// that fails is flown again.
    fn fly(&mut self, what: &str, list: Option<&Path>, timed: bool) -> Result<Flown> {
        persisting(|| {
            let mut entry = Entry::default();
            let flown = self.once(what, list, timed, &mut entry);
            (flown, stopping() || entry.status == Status::Stopped)
        })
    }

    fn once(&mut self, what: &str, list: Option<&Path>, timed: bool, entry: &mut Entry) -> Result<Flown> {
        self.made += 1;
        (self.say)(self.made);
        let dir = self.dir.join(format!("{:02} {what}", self.made));
        std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
        let mut c = applied(self.c, &Variant::default(), true);
        c.extra = with_switches(&c.extra, NO_GENERATION);
        c.extra = with_typed(&c.extra, ONLY, list.map(|l| l.to_string_lossy()).as_deref());
        let file = dir.join("card-times.tsv");
        if timed {
            c.extra = with_switches(&c.extra, "CMAC_CARD_TIMES=1");
            c.extra = with_typed(&c.extra, "CMAC_CARD_TIMES_FILE", Some(&file.to_string_lossy()));
        }
        let plan = Plan { how: How::Track(self.track), repeats: 1, seconds: 0, warm: false, uncapped: true, variants: Vec::new(), mods: None };
        tool::fly(self.window, &c, self.track, &plan, &dir, entry, &|_| ())?;
        if stopping() {
            bail!("stopped");
        }
        ensure!(entry.whole(), "flight {} did not finish: {}", self.made, if entry.note.is_empty() { "the game closed early" } else { &entry.note });
        let fps = entry.mean().map_or(0.0, |m| m.fps);
        let note = if entry.status == Status::Disturbed { format!("  ({})", entry.note) } else { String::new() };
        self.disturbed += u32::from(entry.status == Status::Disturbed);
        println!("  flight {:>2}  {what:<34} {fps:>6.1} FPS{note}", self.made);
        let times = if timed { read_times(&std::fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?) } else { Times::new() };
        ensure!(!timed || !times.is_empty(), "the engine wrote no card times: {}", file.display());
        Ok(Flown { fps, times })
    }

    fn list(&self, name: &str, over: &BTreeSet<u64>, tuned: bool) -> Result<PathBuf> {
        let to = self.dir.join(format!("{name}.txt"));
        std::fs::write(&to, as_list(over, tuned, "")).with_context(|| format!("writing {}", to.display()))?;
        Ok(to)
    }
}

fn mean(all: &[f64]) -> f64 {
    all.iter().sum::<f64>() / all.len().max(1) as f64
}

/// Whether the frame rates `with` a list are better than `now`; `None`: too close to say.
fn better(now: &[f64], with: &[f64]) -> Option<bool> {
    let ratio = mean(with) / mean(now);
    if ratio >= CLEAR {
        Some(true)
    } else if ratio < 1.0 {
        Some(false)
    } else if now.len() > 2 {
        Some(ratio >= KEPT)
    } else {
        None
    }
}

struct Tuning;

impl Drop for Tuning {
    fn drop(&mut self) {
        TUNING.store(false, Ordering::Release);
    }
}

/// About how long it takes over the track `track` (min).
pub(in crate::launcher) fn minutes(track: usize) -> u32 {
    tool::minutes(track) * FLIGHTS
}

/// Takes the list away again: Play is as before.
pub(in crate::launcher) fn forget(own: &Path) -> Result<()> {
    let (_, card, _) = super::super::pc::pc().card.as_ref().context("no graphics card found")?;
    let all = lists(own, card);
    for list in &all {
        std::fs::remove_file(list).with_context(|| format!("removing {}", list.display()))?;
    }
    println!("{}", if all.is_empty() { "This card has no tuning." } else { "The tuning is gone. Play is as it was before it." });
    Ok(())
}

/// Tunes the shaders for this PC's card with the choices `c` over the track `track`.
pub(in crate::launcher) fn tune(c: &Choices, track: usize, own: &Path, window: usize, say: &dyn Fn(u32)) -> Result<Outcome> {
    ensure!(c.maker == Maker::NvidiaRtx, "this needs an NVIDIA RTX card: other cards do not use the translator it compares with");
    let (_, card, _) = super::super::pc::pc().card.as_ref().context("no graphics card found")?;
    TUNING.store(true, Ordering::Release);
    let _tuning = Tuning;
    let stamp = super::super::local_stamp(std::time::SystemTime::now());
    let mut f = Flights { c, window, track, dir: folder()?.join(format!("tune-{stamp}")), made: 0, disturbed: 0, say };
    println!("Tuning the shaders for {card}: about {FLIGHTS} flights, {} minutes. Leave the PC alone until it is done.", minutes(track));

    // What runs now, without any list. (The first flight of each is slow: its shaders are made.)
    std::fs::create_dir_all(&f.dir).with_context(|| format!("making {}", f.dir.display()))?;
    let none = Path::new("0");
    let first = f.fly("first look", Some(none), true)?;
    let trying = worth_trying(&first.times);
    ensure!(!trying.is_empty(), "no shader took long enough to be worth a change");
    println!("{} shaders to compare", trying.len());

    // Every one of them by the other translator, with its tunings measured elsewhere and without.
    let mut rounds = Vec::new();
    for tuned in [false, true] {
        let (what, name) = if tuned { ("tuned", "every-one-tuned") } else { ("plain", "every-one") };
        let list = f.list(name, &trying, tuned)?;
        f.fly(&format!("other version, {what}, warm-up"), Some(&list), false)?;
        rounds.push((tuned, list.clone(), f.fly(&format!("other version, {what}"), Some(&list), true)?.times));
    }
    let mut now = vec![f.fly("current version", Some(none), true)?.times];
    // (The better of the two flies the second round.)
    let after = |other: &Times| {
        let kinds = kinds(&now, std::slice::from_ref(other));
        let over = choose(&kinds);
        kinds.iter().map(|k| k.with(&over) - k.now).sum::<f64>()
    };
    let at = usize::from(after(&rounds[1].2) < after(&rounds[0].2));
    let (tuned, list, one) = rounds.swap_remove(at);
    let two = f.fly(if tuned { "other version, tuned, again" } else { "other version, plain, again" }, Some(&list), true)?.times;
    now.push(f.fly("current version, again", Some(none), true)?.times);
    let over = choose(&kinds(&now, &[one, two]));
    println!("{} were faster in both rounds", over.len());
    if over.is_empty() {
        return Ok(Outcome::Nothing);
    }

    // Those together, and only the ones that are still faster then.
    let list = f.list("picked", &over, tuned)?;
    f.fly("picked ones, warm-up", Some(&list), false)?;
    let together = f.fly("picked ones", Some(&list), true)?.times;
    let kept = still_faster(&over, &now, &together);
    println!("{} are still faster together", kept.len());
    if kept.is_empty() {
        return Ok(Outcome::Nothing);
    }
    let list = f.list("final", &kept, tuned)?;
    if kept.len() != over.len() {
        f.fly("final list, warm-up", Some(&list), false)?;
    }

    // The frame rate decides, in turn and without the timing.
    f.fly("as you play now, warm-up", None, false)?;
    let (mut before, mut with) = (Vec::new(), Vec::new());
    let won = loop {
        with.push(f.fly("final list", Some(&list), false)?.fps);
        before.push(f.fly("as you play now", None, false)?.fps);
        if with.len() > 1
            && let Some(won) = better(&before, &with)
        {
            break won;
        }
    };
    let (from, to) = (mean(&before), mean(&with));
    if f.disturbed > 0 {
        println!("{} flights were disturbed by other programs: with those closed the result is surer.", f.disturbed);
    }
    if !won {
        return Ok(Outcome::Same { from, to });
    }
    let heading = format!(
        "# Mudskipper: the shaders this card runs faster by LARP More Better's translator (mudskipper tune).\n{CARD}{card}\n{GAIN}{from:.1} {to:.1}\n# measured: {}, {}, Mudskipper {}\n",
        words(&stamp),
        tool::TRACKS[track.min(tool::TRACKS.len() - 1)],
        env!("CARGO_PKG_VERSION")
    );
    let kept_at = keep(own, card, &as_list(&kept, tuned, &heading))?;
    println!("The list is {}", kept_at.display());
    Ok(Outcome::Better { from, to, shaders: kept.len() })
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: u64 = 0x1111_1111_1111_1111;
    const B: u64 = 0x2222_2222_2222_2222;
    const C: u64 = 0x3333_3333_3333_3333;

    fn times(all: &[(&str, f64, f64)]) -> Times {
        all.iter().map(|(name, ms, times)| ((*name).to_owned(), Cost { ms: *ms, times: *times })).collect()
    }

    fn compute(program: u64) -> String {
        format!("compute {program:016x}")
    }

    #[test]
    fn a_flight_is_its_last_reports_and_only_programs() {
        let mut text = String::new();
        for report in 1..=12 {
            // (The first report is of the loading: another cost, and left out.)
            let ms = if report == 1 { 9.0 } else { 0.5 };
            text.push_str(&format!("{report}\t100\tcompute\tall phases\tcompute 1111111111111111\t{ms}\t2.0\t0.9\n"));
            text.push_str(&format!("{report}\t100\tcompute\tlighting\tcompute 1111111111111111\t{ms}\t2.0\t0.9\n"));
            text.push_str(&format!("{report}\t100\tlayer\tall phases\tlayer: something\t1.0\t1.0\t1.0\n"));
        }
        let read = read_times(&text);
        assert_eq!(read.len(), 1);
        let cost = read[&compute(A)];
        assert!((cost.ms - 0.5).abs() < 1e-9 && (cost.each() - 0.25).abs() < 1e-9, "{cost:?}");
        assert!(read_times("not a line\n\t\t\n").is_empty());
    }

    #[test]
    fn a_line_names_its_programs() {
        assert_eq!(programs_of("compute 1111111111111111"), [A]);
        assert_eq!(programs_of("draws: mesh 1111111111111111"), [A]);
        assert_eq!(programs_of("draws: vertex 1111111111111111 + pixel 2222222222222222"), [A, B]);
        for other in ["draws: mesh 1111111111111111 + pixel 2222222222222222-quad-mask", "between lists", "compute 12", ""] {
            assert!(programs_of(other).is_empty(), "{other}");
        }
        let now = times(&[("compute 1111111111111111", 0.5, 1.0), ("compute 2222222222222222", 0.0001, 1.0)]);
        assert_eq!(worth_trying(&now), BTreeSet::from([A]));
    }

    #[test]
    fn only_what_was_faster_in_both_rounds_goes_over() {
        let (a, b, c) = (compute(A), compute(B), compute(C));
        let now = times(&[(&a, 1.0, 2.0), (&b, 1.0, 1.0), (&c, 1.0, 1.0)]);
        // A is faster twice, B once, C never. (A ran half as often in the second: its time each counts.)
        let one = times(&[(&a, 0.8, 2.0), (&b, 0.8, 1.0), (&c, 1.2, 1.0)]);
        let two = times(&[(&a, 0.4, 1.0), (&b, 1.1, 1.0), (&c, 1.2, 1.0)]);
        let found = kinds(&[now.clone(), now], &[one, two]);
        assert_eq!(choose(&found), BTreeSet::from([A]));
    }

    #[test]
    fn two_that_draw_together_are_weighed_with_all_they_draw() {
        // B is a little faster beside A, and much slower beside C.
        let kinds = [
            Kind { programs: vec![A, B], now: 1.0, other: 0.8 },
            Kind { programs: vec![C, B], now: 1.0, other: 1.6 },
        ];
        assert_eq!(choose(&kinds), BTreeSet::from([A]));
        // Beside A alone, both go over together.
        assert_eq!(choose(&kinds[..1]), BTreeSet::from([A, B]));
        assert!(choose(&[Kind { programs: vec![A], now: 1.0, other: 0.995 }]).is_empty(), "too little to be sure of");
        assert!(choose(&[]).is_empty());
    }

    #[test]
    fn what_is_slower_together_goes_back() {
        let (a, b) = (compute(A), compute(B));
        let now = [times(&[(&a, 1.0, 1.0), (&b, 1.0, 1.0)])];
        let with = times(&[(&a, 0.9, 1.0), (&b, 1.05, 1.0)]);
        assert_eq!(still_faster(&BTreeSet::from([A, B, C]), &now, &with), BTreeSet::from([A]));
    }

    #[test]
    fn a_failed_flight_is_flown_again_but_not_for_ever_nor_against_the_player() {
        let flights = |good_at: u32, ended: bool| {
            let mut made = 0;
            let done = persisting(|| {
                made += 1;
                (if made == good_at { Ok(made) } else { Err(anyhow::anyhow!("flight {made} did not finish")) }, ended)
            });
            (done.ok(), made)
        };
        assert_eq!(flights(1, false), (Some(1), 1));
        assert_eq!(flights(3, false), (Some(3), 3));
        assert_eq!(flights(9, false), (None, 1 + AGAIN));
        assert_eq!(flights(2, true), (None, 1));
    }

    #[test]
    fn the_frame_rate_decides() {
        assert_eq!(better(&[50.0, 50.2], &[53.0, 53.1]), Some(true));
        assert_eq!(better(&[50.0, 50.2], &[49.0, 49.8]), Some(false));
        // Too close: another pair is flown, and one and a half percent settles it.
        assert_eq!(better(&[50.0, 50.0], &[51.0, 51.0]), None);
        assert_eq!(better(&[50.0; 3], &[50.8; 3]), Some(true));
        assert_eq!(better(&[50.0; 3], &[50.7; 3]), Some(false));
        // Two equal flights as they differed on one PC: never a gain.
        assert_eq!(better(&[52.8, 52.8], &[53.5, 53.5]), None);
        assert_eq!(better(&[52.8; 3], &[53.5; 3]), Some(false));
    }

    #[test]
    fn a_list_is_kept_for_its_own_card() {
        let own = std::env::temp_dir().join(format!("mudskipper-tune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&own);
        let text = |card: &str, over: &[u64]| as_list(&over.iter().copied().collect(), true, &format!("{CARD}{card}\n"));
        assert!(lists(&own, "Card 1").is_empty());
        let first = keep(&own, "Card 1", &text("Card 1", &[B, A])).unwrap();
        let other = keep(&own, "Card 2", &text("Card 2", &[A])).unwrap();
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "# card: Card 1\n# with the measured tunings\n1111111111111111\n2222222222222222\n");
        assert_eq!(lists(&own, "Card 1"), std::slice::from_ref(&first));
        // Tuned again: another name, and the old one gone; the other card's stays.
        let again = keep(&own, "Card 1", &text("Card 1", &[C])).unwrap();
        assert_ne!(again, first);
        assert_eq!((lists(&own, "Card 1"), lists(&own, "Card 2")), (vec![again.clone()], vec![other]));
        assert_eq!(keep(&own, "Card 1", &text("Card 1", &[C])).unwrap(), again);
        assert!(lists(&own, "Card").is_empty());
        assert_eq!(gain_said(&format!("{CARD}Card 1\n{GAIN}51.6 55.5\n")), Some((51.6, 55.5)));
        assert_eq!(gain_said("1111111111111111\n"), None);
        std::fs::remove_dir_all(&own).unwrap();
    }
}
