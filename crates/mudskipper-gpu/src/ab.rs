//! Switches that change while the title runs, so that one run measures both
//! sides in the same scene. `MUD_AB=<seconds>,<switch>[,<switch>..]`:
//! every so many seconds, at a present, the next phase begins; switch number
//! n is on in the phases whose number has bit n, so that all combinations
//! come one after another, again and again. Each phase's frame times are
//! logged at its end (the frames of its first second left out), with all
//! phases of each combination so far ([`summary_text`], also a line of the
//! recording). A switch named here does not go by its own variable any more.
//!
//! In every build since 2026-12-10 (diagnostics builds alone before): the
//! switches of `crate::live` (F1), those read through `toggled!`, and those
//! whose reading asks [`pick`] or [`bit`] in release builds too change; the
//! others ask only in diagnostics builds. The recording's lines carry the
//! phase (`crate::overlay::record`). Launches of the same settings standing
//! at the opening spot differed by 39.5 to 49.7 fps (2026-12-10), most of it
//! from what the game shows after about 70 s in the world; phases of a few
//! seconds in one launch compare like with like.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

struct Asked {
    seconds: f64,
    switches: Vec<String>,
}

fn parse(text: &str) -> Option<Asked> {
    let mut parts = text.split(',').map(str::trim);
    let seconds = parts.next()?.parse::<f64>().ok().filter(|s| *s > 1.0)?;
    let switches: Vec<String> = parts.filter(|s| !s.is_empty()).map(str::to_string).collect();
    (!switches.is_empty() && switches.len() <= 8).then_some(Asked { seconds, switches })
}

fn asked() -> Option<&'static Asked> {
    static ASKED: OnceLock<Option<Asked>> = OnceLock::new();
    ASKED.get_or_init(|| parse(&std::env::var("MUD_AB").ok()?)).as_ref()
}

/// The switches that are on now, a bit each.
static BITS: AtomicU32 = AtomicU32::new(0);

/// Whether `switch` is on now, if it is one of those that change.
pub(crate) fn pick(switch: &str) -> Option<bool> {
    bit(switch).map(on)
}

/// The number of `switch` among those that change.
pub(crate) fn bit(switch: &str) -> Option<u32> {
    Some(asked()?.switches.iter().position(|s| s == switch)? as u32)
}

/// Whether the switch of that number is on now.
pub(crate) fn on(bit: u32) -> bool {
    BITS.load(Relaxed) >> bit & 1 != 0
}

/// Where the switches on now are (their word's address) and `switch`'s bit
/// in it, for code placed in the title's at load that looks at it at each
/// call (`mudskipper_loader::at_load`, 2026-12-11); `None` where `MUD_AB`
/// does not name it.
pub fn bit_word(switch: &str) -> Option<(usize, u32)> {
    Some((BITS.as_ptr() as usize, bit(switch)?))
}

/// The switches that are on now, a bit each (0 without `MUD_AB`).
pub(crate) fn bits() -> u32 {
    BITS.load(Relaxed)
}

/// What `bits` says of each switch that changes: `MUD_X 1 MUD_Y 0`
/// (empty without `MUD_AB`).
pub(crate) fn label(bits: u32) -> String {
    asked().map_or_else(String::new, |asked| {
        asked.switches.iter().enumerate().map(|(n, s)| format!("{s} {}", bits >> n & 1)).collect::<Vec<_>>().join(" ")
    })
}

/// What the run has seen of the phase under way.
struct Phase {
    started: std::time::Instant,
    number: u64,
    began: std::time::Instant,
    last: std::time::Instant,
    drawn: u64,
    /// The phase's frames from the world ([`world`]), and their draws.
    frames: Vec<f32>,
    draws: u64,
    /// The frames of the second under way, and their draws: kept or left
    /// out together once it is over ([`Phase::second_over`]).
    second: Vec<f32>,
    second_draws: u64,
    /// Frames left out as not the world's.
    left_out: usize,
}

/// Draws a frame from which a second's frames are the world's (a loading
/// screen draws a few dozen, the world some 10,000).
const WORLD_DRAWS: u64 = 2_000;

/// Whether a second of `frames` that drew `draws` is the world's: at least
/// [`WORLD_DRAWS`] a frame. Judged by the second, not by the frame: a
/// frame's draws are counted as our line runs them, a frame or so behind its
/// present, so a world frame may show none and its neighbour twice as many.
fn world(frames: &[f32], draws: u64) -> bool {
    !frames.is_empty() && draws / frames.len() as u64 >= WORLD_DRAWS
}

impl Phase {
    /// The second under way is over (or the phase is): its frames go with
    /// the phase's if they are the world's ([`world`]), or are left out.
    fn second_over(&mut self) {
        if world(&self.second, self.second_draws) {
            self.frames.append(&mut self.second);
            self.draws += self.second_draws;
        } else {
            self.left_out += self.second.len();
            self.second.clear();
        }
        self.second_draws = 0;
    }
}

/// The frames' mean, median and nine tenths.
fn summary(frames: &mut [f32]) -> (f32, f32, f32) {
    if frames.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let mean = frames.iter().sum::<f32>() / frames.len() as f32;
    frames.sort_by(f32::total_cmp);
    (mean, frames[frames.len() / 2], frames[frames.len() * 9 / 10])
}

/// The phases begun so far (0: the first is under way).
static PHASES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// With `MUD_AB`: the number of the phase under way, and what it says of
/// each switch (`MUD_X 1 MUD_Y 0`), for the recording's lines.
pub(crate) fn tag() -> Option<(u64, String)> {
    asked()?;
    Some((PHASES.load(Relaxed), label(bits())))
}

/// The frames of all phases of each combination so far (its bits), the
/// first second of each left out and the seconds not of the world
/// ([`world`]; before 2026-12-10 loading screens' frames of about 1 ms made
/// the medians): how many phases, and the frame times (at most [`KEPT`] a
/// combination; the oldest go first).
static BY: Mutex<Vec<(u64, std::collections::VecDeque<f32>)>> = Mutex::new(Vec::new());
const KEPT: usize = 1 << 18;

/// All phases of each combination so far: their frames' mean, median and
/// nine tenths (`None` without `MUD_AB` or before a phase has ended).
pub(crate) fn summary_text() -> Option<String> {
    asked()?;
    let by = BY.lock().unwrap_or_else(|e| e.into_inner());
    combos_text(&by, label)
}

/// [`summary_text`] of `by` (by combination: phases, frame times), each
/// combination named by `label`.
fn combos_text(by: &[(u64, std::collections::VecDeque<f32>)], label: impl Fn(u32) -> String) -> Option<String> {
    let parts: Vec<String> = by
        .iter()
        .enumerate()
        .filter(|(_, (phases, frames))| *phases > 0 && !frames.is_empty())
        .map(|(bits, (phases, frames))| {
            let mut all: Vec<f32> = frames.iter().copied().collect();
            let (mean, median, most) = summary(&mut all);
            format!(
                "[{}] {phases} phases, {} frames of the world, mean {mean:.2} ms ({:.1} fps), median {median:.2}, p90 {most:.2}",
                label(bits as u32),
                all.len(),
                if mean > 0.0 { 1000.0 / mean } else { 0.0 }
            )
        })
        .collect();
    (!parts.is_empty()).then(|| format!("A/B so far, all phases of each combination: {}", parts.join(" · ")))
}

/// The title's present ends on this thread. `change`: called when another
/// phase begins, before any switch changes, with what `switch` is and what it
/// will be.
pub(crate) fn presented(change: impl Fn(&str, bool, bool)) {
    let Some(asked) = asked() else {
        return;
    };
    static PHASE: Mutex<Option<Phase>> = Mutex::new(None);
    let now = std::time::Instant::now();
    let drawn = crate::draw::drawn();
    let mut phase = PHASE.lock().unwrap_or_else(|e| e.into_inner());
    let p = phase.get_or_insert_with(|| Phase {
        started: now,
        number: 0,
        began: now,
        last: now,
        drawn,
        frames: Vec::new(),
        draws: 0,
        second: Vec::new(),
        second_draws: 0,
        left_out: 0,
    });
    if (now - p.began).as_secs_f64() > 1.0 {
        p.second.push((now - p.last).as_secs_f32() * 1000.0);
        p.second_draws += drawn.saturating_sub(p.drawn);
        if p.second.iter().sum::<f32>() >= 1000.0 {
            p.second_over();
        }
    }
    (p.last, p.drawn) = (now, drawn);
    let number = ((now - p.started).as_secs_f64() / asked.seconds) as u64;
    if number == p.number {
        return;
    }
    p.second_over();
    let bits = |number: u64| (number % (1 << asked.switches.len())) as u32;
    let (was, will) = (bits(p.number), bits(number));
    // (Kept with the other phases of its combination, before the sort.)
    {
        let mut by = BY.lock().unwrap_or_else(|e| e.into_inner());
        if by.len() < 1 << asked.switches.len() {
            by.resize_with(1 << asked.switches.len(), Default::default);
        }
        let (phases, frames) = &mut by[was as usize];
        *phases += 1;
        frames.extend(p.frames.iter().copied());
        while frames.len() > KEPT {
            frames.pop_front();
        }
    }
    let (mean, median, most) = summary(&mut p.frames);
    let on: Vec<&str> = asked.switches.iter().enumerate().filter(|(n, _)| was >> n & 1 != 0).map(|(_, s)| s.as_str()).collect();
    tracing::info!(
        "A/B phase {} bits {was} on [{}]: {} frames of the world, mean {mean:.1} ms, median {median:.1}, p90 {most:.1}, {:.0} draws a frame; \
         {} frames left out (seconds under {WORLD_DRAWS} draws a frame: not the world)",
        p.number,
        on.join(" "),
        p.frames.len(),
        p.draws as f64 / p.frames.len().max(1) as f64,
        p.left_out
    );
    for (n, switch) in asked.switches.iter().enumerate() {
        change(switch, was >> n & 1 != 0, will >> n & 1 != 0);
    }
    BITS.store(will, Relaxed);
    PHASES.fetch_add(1, Relaxed);
    (p.number, p.began, p.draws, p.left_out) = (number, now, 0, 0);
    p.frames.clear();
    if let Some(text) = summary_text() {
        tracing::info!("{text}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_and_seconds_are_read_and_frames_summed_up() {
        let a = parse("10, MUD_A,MUD_B").unwrap();
        assert_eq!((a.seconds, a.switches), (10.0, vec!["MUD_A".to_string(), "MUD_B".to_string()]));
        assert!(parse("10").is_none());
        assert!(parse("x,MUD_A").is_none());
        assert!(parse("0,MUD_A").is_none());
        assert_eq!(summary(&mut [30.0, 10.0, 20.0]), (20.0, 20.0, 30.0));
        assert_eq!(summary(&mut []), (0.0, 0.0, 0.0));
        assert_eq!(pick("MUD_NONE_SUCH"), None);
    }

    /// All phases of each combination, those with none left out.
    #[test]
    fn the_phases_of_each_combination_are_summed_up() {
        let by = vec![
            (2, [20.0, 25.0, 30.0].into_iter().collect()),
            (0, std::collections::VecDeque::new()),
            (1, [10.0, 10.0].into_iter().collect()),
        ];
        let text = combos_text(&by, |bits| format!("bits {bits}")).unwrap();
        assert_eq!(
            text,
            "A/B so far, all phases of each combination: [bits 0] 2 phases, 3 frames of the world, mean 25.00 ms (40.0 fps), median 25.00, \
             p90 30.00 · [bits 2] 1 phases, 2 frames of the world, mean 10.00 ms (100.0 fps), median 10.00, p90 10.00"
        );
        assert_eq!(combos_text(&[], |_| String::new()), None);
        // A combination whose phases were all loading screens says nothing.
        assert_eq!(combos_text(&[(3, std::collections::VecDeque::new())], |_| String::new()), None);
    }

    /// A second's frames are the world's from 2,000 draws a frame on, judged
    /// over the second (a frame's own draws lag its present); a phase keeps
    /// only those and counts the rest left out.
    #[test]
    fn only_the_worlds_seconds_are_summed_up() {
        assert!(!world(&[], 0));
        assert!(!world(&[1.0; 60], 60 * 40));
        assert!(world(&[25.0, 25.0], 12_000));
        // One frame of the second showing none of them is still the world's.
        assert!(world(&[25.0, 25.0, 25.0], 2 * 10_000));
        let now = std::time::Instant::now();
        let mut p = Phase {
            started: now,
            number: 0,
            began: now,
            last: now,
            drawn: 0,
            frames: Vec::new(),
            draws: 0,
            second: vec![1.0; 500],
            second_draws: 500 * 30,
            left_out: 0,
        };
        p.second_over();
        (p.second, p.second_draws) = (vec![25.0; 40], 40 * 9_000);
        p.second_over();
        assert_eq!((p.frames.len(), p.draws, p.left_out), (40, 40 * 9_000, 500));
        assert!(p.second.is_empty() && p.second_draws == 0);
    }
}
