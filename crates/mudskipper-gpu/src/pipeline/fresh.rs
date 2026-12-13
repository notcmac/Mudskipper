//! Diagnostics: `MUD_FRESH_WHY=1` (off unless set): every host pipeline
//! that took 100 ms or more to make (compiled, not found in the driver's
//! cache: `library`'s `cached_ms`) is said, the first 200, with why it was
//! not made ahead: its programs, whether a draw had asked for it and whether
//! it was started at the title's creation of it (the early list), whether the
//! book knew its key before this run (`known`), whether `warm-done.txt`
//! lists it as made for this run's fingerprint (and which fingerprint the
//! warm last made), this run's fingerprint, and how many other processes of
//! this executable run (the driver's cache parts).
//!
//! Drive 1 of 2026-12-11 (play-1797001630): two freezes of 355 and 156 ms
//! were compiles of pipelines first drawn in it (`PS_DeferredTextured`,
//! `CS_RaytracingResolve`), three minutes after the launcher's warm had made
//! all 94,080 known pipelines; the run counted 10 compiled fresh and 36 from
//! the driver's cache. Not made by the warm as the run makes them (another
//! fingerprint), a key the book never had, or lost from the driver's cache?

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use super::Shader;

/// The time from which a make counts as compiled (as `library`'s
/// `MUD_PIPELINE_CACHED_MS` default).
const COMPILED_MS: u64 = 100;
/// Lines at most over the run.
const MOST: u64 = 200;

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_FRESH_WHY"))
}

/// This run's fingerprint (`known::fingerprint`: the translator with its
/// settings, and the driver).
fn fingerprint() -> &'static str {
    static FP: OnceLock<String> = OnceLock::new();
    FP.get_or_init(super::known::fingerprint)
}

/// What `warm-done.txt` holds: the keys made for this run's fingerprint by
/// a warm that kept to the driver's cache parts (`<fingerprint>/kept <key>`),
/// the last fingerprint it names, and its lines.
struct Warmed {
    kept: HashSet<String>,
    latest: String,
    lines: u64,
}

static WARMED: OnceLock<Warmed> = OnceLock::new();
static READING: AtomicBool = AtomicBool::new(false);

/// [`Warmed`], once a thread of its own has read the file (some 150 MB:
/// not on a worker's way); `None` until then.
fn warmed() -> Option<&'static Warmed> {
    if let Some(w) = WARMED.get() {
        return Some(w);
    }
    if !READING.swap(true, Ordering::Relaxed) {
        let kept = format!("{}/kept", fingerprint());
        let dir = super::library::folder();
        let _ = std::thread::Builder::new().name("fresh-why".into()).spawn(move || {
            use std::io::BufRead;
            let mut w = Warmed { kept: HashSet::new(), latest: String::new(), lines: 0 };
            if let Some(file) = dir.and_then(|d| std::fs::File::open(d.join("warm-done.txt")).ok()) {
                for line in std::io::BufReader::new(file).lines().map_while(Result::ok) {
                    w.lines += 1;
                    let Some((of, key)) = line.split_once(' ') else { continue };
                    if of == kept {
                        w.kept.insert(key.trim().to_owned());
                    }
                    if w.latest != of {
                        of.clone_into(&mut w.latest);
                    }
                }
            }
            let _ = WARMED.set(w);
        });
    }
    None
}

/// A host pipeline (`key`, of `shaders`; `graphics`, a pass over the screen
/// `screen`) was made in `ms` (`there`: whether there is one); `used`: a
/// draw or dispatch had asked for it; `early`: it was started at the title's
/// creation of it (the early list).
#[allow(clippy::too_many_arguments)]
pub(super) fn made(key: &str, shaders: &[Arc<Shader>], graphics: bool, screen: bool, used: bool, early: bool, ms: u64, there: bool) {
    if !on() {
        return;
    }
    // (Read from the first pipeline made on, whatever its time.)
    let warm = warmed();
    if ms < COMPILED_MS {
        return;
    }
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Ordering::Relaxed) >= MOST {
        return;
    }
    let programs: Vec<String> = shaders.iter().map(|s| format!("{} {} {}", s.stage, s.hash, s.program_name())).collect();
    tracing::warn!(
        ms,
        key,
        programs = programs.join(" + ").as_str(),
        graphics,
        screen_pass = screen,
        asked_by_a_draw = used,
        started_at_creation = early,
        known_before_this_run = ?super::known::known_before(key),
        warmed_for_this_fingerprint = ?warm.map(|w| w.kept.contains(key)),
        fingerprint = fingerprint(),
        warm_done_last_fingerprint = warm.map_or("not read yet", |w| w.latest.as_str()),
        warm_done_kept_for_this = ?warm.map(|w| w.kept.len()),
        warm_done_lines = ?warm.map(|w| w.lines),
        other_processes = super::known::others_of_this_executable(),
        // (`MUD_PRECOMPILED_LOG`: whether the title's own cached list named
        // it; not looked at without the switch.)
        named_by_precompiled_list = ?super::precompiled::named(key),
        frame = crate::frame::current(),
        made = there,
        "pipeline: a host pipeline took long to make, compiled rather than found in the driver's cache: why it was not made ahead (MUD_FRESH_WHY)"
    );
}
