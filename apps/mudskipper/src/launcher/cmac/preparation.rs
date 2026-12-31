//! 2026-12-17. Ready Check and Play share a shader-only CMAC process. A background pass
//! cannot execute the title, change the player's settings, or seed any saves.

use super::{BTreeMap, Cmac, HWND, Mark, Path, Result};
use crate::launcher::choices::Maker;
use crate::launcher::{self, Choices, Progress, compile, window};
use mudskipper_core::i18n::{format as tf, text as t};
use std::fs::File;
use std::io::Write as _;
use std::process::Child;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static READY: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);
static SHADERS: Mutex<Option<Child>> = Mutex::new(None);
static STOP: AtomicBool = AtomicBool::new(false);
static FORCE: AtomicBool = AtomicBool::new(false);

pub(in crate::launcher) fn request_reprepare() {
    FORCE.store(true, Ordering::Release);
}

// 2026-12-17. On window destruction the launcher may exit before another
// progress tick. Kill only the child we own, never a process found by name.
pub(in crate::launcher) fn stop_preparing() {
    STOP.store(true, Ordering::Release);
    if let Some(child) = SHADERS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        let _ = child.kill();
    }
}

/// 2026-12-19. Whether the shader pass begun at the launcher's start
/// ([`prepare_early`]) is running with no Play waiting on it: its bar is
/// shown, and Play starts Play (`window::shell`'s PLAY button).
pub(in crate::launcher) fn preparing_early() -> bool {
    !launcher::BUSY.load(Ordering::Acquire)
        && READY.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|h| !h.is_finished())
}

pub(super) fn enabled(c: &Choices) -> bool {
    super::prepares_offline(c.maker)
        && !c
            .settings(false)
            .get("MUD_CMAC_PRELOAD")
            .cloned()
            .or_else(|| std::env::var("MUD_CMAC_PRELOAD").ok())
            .is_some_and(|v| v.trim() == "0")
}

pub(in crate::launcher) fn prepare_early(window: HWND, c: &Choices) {
    // 2026-12-17. Translating in advance is independent of the later
    // compile-all decision. The player's explicit preload opt-out wins.
    if !enabled(c) || !launcher::whole(Path::new(&c.exe)) {
        return;
    }
    let mut slot = READY.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_some() || launcher::BUSY.load(Ordering::Acquire) || STOP.load(Ordering::Acquire) {
        return;
    }
    let target = window as usize;
    let c = c.clone();
    *slot = std::thread::Builder::new()
        .name("prepare-shaders".to_owned())
        .spawn(move || {
            let window = target as HWND;
            if let Err(e) = ready(window, &c) {
                tracing::warn!("Early shader pass deferred to Play ({e:#})");
            }
            // (Play's own countdown begins with its passes, `super::preload`.)
            launcher::countdown::end();
            if !STOP.load(Ordering::Acquire) {
                window::progress(window, None);
            }
        })
        .ok();
}

fn ready(window: HWND, c: &Choices) -> Result<()> {
    let home = launcher::home()?;
    let cmac = super::find(&launcher::here()).map_err(anyhow::Error::msg)?;
    let own = cmac.own(&home);
    let (env, _, _) = super::cmac_env(c, &cmac, &home, &launcher::fidelityfx(&home)?);
    shaders(&cmac, c, &own, &env, window, false)?;
    Ok(())
}

// 2026-12-17. Only the job thread waits. The UI can repaint, queue Play
// or cancel at any point. A changed profile is checked again by preload.
pub(super) fn wait_for_ready(c: &Choices) -> bool {
    let handle = READY.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(handle) = handle {
        if (!enabled(c) || launcher::PLAY_NOW.load(Ordering::Acquire))
            && let Some(child) = SHADERS.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
        {
            let _ = child.kill();
        }
        let _ = handle.join();
    }
    !launcher::CANCELLED.load(Ordering::Acquire)
}

/// 2026-12-22. The shader pass begun at the launcher's start ended, where one
/// runs: a cache pack is about to bring what it would make (`cachepack`). It
/// begins again once that is over (`window::refresh_cache`) and takes what
/// the cache holds by then. False where the player pressed Stop meanwhile.
pub(super) fn leave_early() -> bool {
    let handle = READY.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(handle) = handle {
        while !handle.is_finished() {
            if let Some(child) = SHADERS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                let _ = child.kill();
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = handle.join();
    }
    !launcher::CANCELLED.load(Ordering::Acquire)
}

// A pass stamp is only a shortcut. CMAC checks every shader and pipeline
// against its actual content, translator and adapter before accepting it.
// Modes have different coverage, but translate the same shader profile.
pub(super) fn stamp(c: &Choices, pipelines: bool) -> String {
    let game = std::fs::metadata(&c.exe).ok().map(|m| (m.len(), m.modified().ok()));
    // 2026-12-17. CPU, queue and memory comparisons on 1.6 have identical
    // shader inputs. Avoid scanning every source again for those controls.
    // Each translation experiment still receives its own pass stamp.
    // 2026-12-18. The mode Play uses, the default one included. Build 13d's
    // promoted candidate translates with another translator and passes: its own.
    let trial = super::trial_mode(c);
    let variant = match trial.as_deref() {
        Some(name) if name.starts_with("r16-") && !pipelines => super::nv_trial(c.maker, Some(name))
            .and_then(|pairs| {
                let translate = pairs.iter().find(|(key, _)| *key == "CMAC_TRIAL_TRANSLATE");
                let translator = pairs.iter().any(|(key, _)| *key == "CMAC_SHADER_TRANSLATOR");
                translate.map(|(_, value)| (*value).to_owned()).or_else(|| translator.then(|| name.to_owned()))
            })
            .or_else(|| Some("r16".to_owned())),
        _ => trial,
    };
    // (2026-12-31. An effect turned on by its switch has the shaders it has without it.)
    let own = |mut set: BTreeMap<String, String>| {
        set.retain(|switch, value| !super::effect_on(switch, value));
        set
    };
    let profile = format!(
        "{:?} {:?} {:?} {} {} {} {} {} {:?} {:?} {}",
        c.exe,
        game,
        own(c.settings(false)),
        c.graphics,
        c.series_s,
        c.output,
        c.rt_level,
        c.fsr,
        variant,
        own(super::typed(&c.extra)),
        window::found().line
    );
    let digest = blake3::hash(profile.as_bytes()).to_hex();
    let mode = if pipelines { c.prepare_mode } else { 0 };
    format!("{}-{mode}-{}", super::PRELOAD_MARK, &digest[..20])
}

// 2026-12-17. A player can change post-processing in F1 without touching
// the launcher's profile. Only compiler inputs should invalidate a scan.
pub(super) fn effects(c: &Choices, own: &Path) -> String {
    let mut files = Vec::new();
    if let Some(text) = super::store_for(c).and_then(|s| s.read(mudskipper_menu::store::CMAC)) {
        files.push(text);
    } else if let Ok(entries) = std::fs::read_dir(own.join("data")) {
        files.extend(
            entries
                .flatten()
                .filter_map(|e| std::fs::read_to_string(e.path().join("settings.ini")).ok()),
        );
    }
    let mut values = Vec::new();
    for text in files {
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let value = value.split([';', '#']).next().unwrap_or_default().trim();
            if matches!(key, "depth_of_field" | "dark_edges" | "heat_haze")
                && matches!(value.to_ascii_lowercase().as_str(), "off" | "false" | "0")
            {
                values.push(key.to_owned());
            }
        }
    }
    // 2026-12-22. 16x filtering (the static samplers) is a compiler input too: the row is kept
    // in the menu's own file, or in the launcher's Extra settings until Play, so without this its
    // pipelines would be made in the game instead of before it. (On is the default and says
    // nothing. The groups of new switches had rows with shaders behind them too until 2026-12-23.)
    let menus = match super::store_for(c).and_then(|s| s.read(mudskipper_menu::store::CMAC_MENU)) {
        Some(text) => vec![text],
        None => std::fs::read_dir(own.join("data"))
            .map(|entries| {
                entries.flatten().filter_map(|e| std::fs::read_to_string(e.path().join("menu_style.ini")).ok()).collect()
            })
            .unwrap_or_default(),
    };
    let here = super::test_build::row("aniso16").is_some_and(|row| super::test_build::handed(&c.extra, row) == "0");
    if here || menus.iter().any(|text| super::ini_value(text, "aniso16").as_deref() == Some("0")) {
        values.push("aniso0".to_owned());
    }
    // 2026-12-24. And which shaders were tuned for this card (`mudskipper tune`): the list's own
    // name says what is in it.
    if let Some(list) = launcher::benchmark::tune::saved(own).and_then(|p| Some(p.file_stem()?.to_str()?.to_owned())) {
        values.push(list);
    }
    // (The engine's status file is this PC's: never read in a test.)
    let tuning_key = if cfg!(test) { None } else { super::learning::status(c).map(|s| s.tuning_key) };
    values.extend(learning_words(&c.extra, c.maker, tuning_key));
    values.sort_unstable();
    values.join("-")
}

/// 2026-12-23. The learning rows that move shader keys (the self-tuning B, learned constants C1,
/// the group-memory trim C2), on either card: a part in effect is a word, so a change (a row
/// chosen, a gate passed, "Adaptive Engine" turned off) prepares again before Play, not in the
/// game. A part off is no word: a card untouched keeps the mark it had (the library moves no
/// shader key and says nothing). The tuner's choices, as the engine last said them (`tuning_key`,
/// B5), are one word more: a new winner is made before the world.
fn learning_words(extra: &str, maker: Maker, tuning_key: Option<String>) -> Vec<String> {
    let mut words = Vec::new();
    // ("Adaptive Engine" off by hand: the engine runs every part off, whatever a row says.)
    let rows: &[&str] = if super::test_build::adaptive_off_by_hand(extra) { &[] } else { &["shader_tuning", "const_learn", "lds_auto_trim"] };
    for &key in rows {
        let Some(row) = super::test_build::row(key) else { continue };
        let at = super::test_build::at_for(extra, row, maker);
        let v = row.values[at].0;
        if v != "0" || at != super::test_build::rest_for(extra, row, maker) {
            words.push(format!("{key}{v}"));
        }
    }
    if let Some(k) = tuning_key.filter(|k| !k.is_empty()) {
        words.push(format!("tune{}", &k[..8.min(k.len())]));
    }
    words
}

pub(super) fn force() -> bool {
    FORCE.swap(false, Ordering::AcqRel)
}

// 2026-12-17. Never mark a partial pass ready. A retry reuses translated
// entries via CMAC's real cache rather than deleting the player's files.
pub(super) fn shaders(
    cmac: &Cmac,
    c: &Choices,
    own: &Path,
    env: &BTreeMap<String, String>,
    window: HWND,
    force: bool,
) -> Result<bool> {
    let cache = own.join("cache").join("shaders");
    let mark_path = cache.join(format!("{}-{}", stamp(c, false), effects(c, own)));
    let now = Mark::now(cmac, c.maker, 0, 0).text();
    let Some(fresh) = shader_work(&cache, &mark_path, &now, force) else {
        launcher::countdown::with(|cd, _| cd.shaders_skipped());
        return Ok(true);
    };
    // 2026-12-23. The mark above is of every setting there is, and most change no shader: the
    // engine is asked, a second or two with no device made and nothing of the game read. A pass
    // finished for the same answer is this profile's too. (Until now each change of a setting,
    // the crowd's density even, ran the whole pass: 24 to 74 s here, minutes on a slow disk, and
    // nothing new to make in almost all of them.)
    let answer = super::engine_inputs(cmac, c, Path::new(&c.exe), own, env).map(|asked| cache.join(answer_name(asked, &effects(c, own))));
    let done = done_text(&now, c);
    if !force && answer.as_ref().is_some_and(|path| said_by(path, &done)) {
        std::fs::write(&mark_path, &now)?;
        launcher::countdown::with(|cd, _| cd.shaders_skipped());
        return Ok(true);
    }
    let stuck_path = cache.join(STUCK_MARK);
    if !force && stuck_lately(&stuck_path, &now) {
        tracing::warn!("The shader pass stood still here within the last day: left out, the pipelines' pass makes what is missing");
        launcher::countdown::with(|cd, _| cd.shaders_skipped());
        return Ok(true);
    }
    // 2026-12-19. The whole preparation's countdown, the work known up
    // front (`launcher::countdown`): this stage, and the pipelines after it.
    // (Play's passes began it already, `super::preload`.)
    launcher::countdown::begin(own, super::countdown_plan(cmac, c, own, Some(fresh), force));
    launcher::countdown::with(|cd, at| cd.shaders_began(at));
    std::fs::create_dir_all(&cache)?;
    let home = own.parent().unwrap_or(own);
    let logs = home.join("logs");
    std::fs::create_dir_all(&logs)?;
    let path = launcher::start_log(&logs, "shaders", &own.join("shaders.log"));
    let mut log = File::create(&path)?;
    let mut cmd = super::engine_command(cmac, c, Path::new(&c.exe), own, env, false);
    cmd.env("CMAC_PRELOAD", "1")
        .env("CMAC_PRELOAD_STAGE", "shaders")
        .stdout(log.try_clone()?)
        .stderr(log.try_clone()?);
    let cancelled = || {
        STOP.load(Ordering::Acquire)
            || launcher::CANCELLED.load(Ordering::Acquire)
            || launcher::PLAY_NOW.load(Ordering::Acquire)
    };
    {
        let mut child = SHADERS.lock().unwrap_or_else(|e| e.into_inner());
        if cancelled() {
            return Ok(false);
        }
        *child = Some(cmd.spawn()?);
    }
    let started = Instant::now();
    let missing = super::to_compile(cmac, c, home);
    let following = (missing as f64 / compile::rate(home, compile::Engine::Cmac).0.max(0.01)).round() as u64;
    let mut eta = compile::StageEta::new(own, true, following);
    let mut detail = t("launcher.pop.job.checking").to_owned();
    // How much it had said at the last look, and how many looks it has said nothing for (looks,
    // not the clock: a PC put to sleep meanwhile is not a pass that stands still).
    let (mut said, mut still) = (0, 0u32);
    let mut searched = false;
    let status = loop {
        {
            let mut slot = SHADERS.lock().unwrap_or_else(|e| e.into_inner());
            let Some(child) = slot.as_mut() else { return Ok(false) };
            if cancelled() {
                let _ = child.kill();
                let _ = child.wait();
                *slot = None;
                return Ok(false);
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    *slot = None;
                    break status;
                }
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    *slot = None;
                    return Err(error.into());
                }
                Ok(None) => {}
            }
            let size = log.metadata().map_or(said, |m| m.len());
            still = if size == said { still + 1 } else { 0 };
            said = size;
            // 2026-12-23. It says something twice a second while it works, so one that is silent
            // this long stands still: ended, and Play goes on without it (it waited for ever).
            if still >= STUCK_LOOKS {
                let _ = child.kill();
                let _ = child.wait();
                *slot = None;
                let _ = std::fs::write(&stuck_path, &now);
                anyhow::bail!("the shader pass said nothing for {} s and was ended", STUCK_LOOKS / 2);
            }
        }
        let elapsed = started.elapsed().as_secs_f64();
        let tail = super::said_since(&path, log.metadata().map_or(0, |m| m.len().saturating_sub(8192)));
        let (mut done, mut total) = (0, 0);
        if let Some((read, of)) = search_counts(&tail) {
            // The game's files searched for its shaders, once: the bytes, which move all the time.
            searched = true;
            (done, total) = (bar_share(Some(read as f64 / of.max(1) as f64), 0.0, searched), 10_000);
            let gb = |bytes: u64| format!("{:.1}", bytes as f64 / 1e9);
            detail = tf("launcher.pop.job.searching", &[&gb(read), &gb(of)]);
        } else if let Some([at, of, hits, fresh, workers, limit]) = shader_counts(&tail) {
            let sample = compile::Sample {
                done: at,
                total: of,
                cached: hits,
                fresh,
                workers,
            };
            // No time left is shown (2026-12-19:
            // it said about 2 h for a pass far shorter): the time so far instead. The
            // estimates are still kept for the log and the countdown's learning.
            let _ = eta.update(elapsed, sample);
            // The bar by the shaders done, not the bytes read (2026-12-18:
            // the bytes stood at 98% for minutes; `StageEta::fraction`).
            let fraction = eta.fraction(sample);
            (done, total) = (bar_share(None, fraction, searched), 10_000);
            // The whole preparation's time left (2026-12-19), else this stage's.
            let read = if of > 0 { at.min(of) as f64 / of as f64 } else { 0.0 };
            let items = eta.items();
            launcher::countdown::with(|cd, now| cd.shaders_count(now, read, hits, fresh, items, workers));
            detail = tf(
                "launcher.pop.job.shaders",
                &[&launcher::fmt_num(hits), &launcher::fmt_num(fresh), &workers_note(workers, limit), &launcher::fmt_elapsed(elapsed as u64)],
            );
        }
        window::progress(
            window,
            Some(Progress {
                step: 1,
                steps: if c.prepare_mode == 2 { 1 } else { 3 },
                title: t("launcher.pop.job.title_shaders").to_owned(),
                done,
                total,
                detail: detail.clone(),
            }),
        );
        std::thread::sleep(Duration::from_millis(500));
    };
    let tail = super::said_since(&path, log.metadata()?.len().saturating_sub(8192));
    let elapsed = started.elapsed().as_secs_f64();
    writeln!(
        log,
        "shader time    predicted through pipelines at 10% {:?} s, pipelines estimated {following} s, shader actual {elapsed:.2} s",
        eta.predicted
    )?;
    let finished = status.success() && tail.contains("shaders: preparation done");
    let counts = shader_counts(&tail);
    launcher::countdown::with(|cd, at| {
        let [cached, fresh] = counts.map_or([0, 0], |[_, _, cached, fresh, ..]| [cached, fresh]);
        cd.shaders_done(at, cached, fresh, finished);
    });
    anyhow::ensure!(finished, "incomplete shader preparation ({status})");
    if let Some([done, total, cached, fresh, workers, _]) = counts {
        eta.update(
            elapsed,
            compile::Sample {
                done,
                total,
                cached,
                fresh,
                workers,
            },
        );
        eta.finish();
    }
    std::fs::write(mark_path, now)?;
    if let Some(answer) = answer {
        std::fs::write(answer, done)?;
    }
    let _ = std::fs::remove_file(stuck_path);
    Ok(true)
}

/// The looks, two a second, a shader pass may say nothing for before it is taken to stand still
/// (2026-12-23). The device it makes first took up to 33 s here with 48 GB of driver cache.
const STUCK_LOOKS: u32 = 360;
/// The file, among the shader stage's marks, of a pass that stood still.
const STUCK_MARK: &str = "stood-still.txt";

/// Whether a pass of this same CMAC and driver (`now`) stood still within the last day: not tried
/// at every start again.
fn stuck_lately(path: &Path, now: &str) -> bool {
    let young = std::fs::metadata(path).and_then(|m| m.modified()).is_ok_and(|at| at.elapsed().is_ok_and(|ago| ago < Duration::from_secs(24 * 3600)));
    young && said_by(path, now)
}

/// The name of the mark of a shader pass finished for the engine's answer `asked`
/// (`super::engine_inputs`: what shaders follow from) with the screen effects `effects` left out,
/// which the answer does not hold.
fn answer_name((a, b): (u64, u64), effects: &str) -> String {
    format!("translated-for-{a:016x}{b:016x}-{effects}")
}

/// What stands in it: this CMAC and driver, and the game as it is on disk.
fn done_text(now: &str, c: &Choices) -> String {
    let game = std::fs::metadata(&c.exe).ok().map(|m| (m.len(), m.modified().ok()));
    format!("{now}game {:?} {game:?}\n", c.exe)
}

fn said_by(path: &Path, text: &str) -> bool {
    std::fs::read_to_string(path).is_ok_and(|said| said == text)
}

/// How far the stage is, in ten thousandths, for its bar: the search of the game's files
/// (`reading`, how far it is) takes the first tenth where there is one (`searched`), 15 s of 120
/// here, and the shaders (`made`) the rest, else all of it.
fn bar_share(reading: Option<f64>, made: f64, searched: bool) -> usize {
    let share = match reading {
        Some(read) => 0.1 * read.clamp(0.0, 1.0),
        None if searched => 0.1 + 0.9 * made.clamp(0.0, 1.0),
        None => made.clamp(0.0, 1.0),
    };
    (share * 10_000.0).round() as usize
}

/// How far the search of the game's files is, where that is the last thing `tail` tells:
/// `PROGRESS find <bytes> <of>` (2026-12-23).
fn search_counts(tail: &str) -> Option<(u64, u64)> {
    // (Its last line may still be in the writing: only whole ones.)
    let whole = &tail[..tail.rfind('\n')?];
    let line = whole.lines().rev().find(|line| line.starts_with("PROGRESS "))?;
    let mut words = line.strip_prefix("PROGRESS find ")?.split_whitespace();
    let (read, of): (u64, u64) = (words.next()?.parse().ok()?, words.next()?.parse().ok()?);
    // (All of it read: the shaders are next, whose count is not there yet.)
    (read <= of).then_some((read, of))
}

/// Whether the shader stage runs for `c`'s profile (`None`: its mark covers
/// it), and if so whether its shaders are mostly new (2026-12-19, for the
/// countdown's plan, `super::preload`).
pub(super) fn shader_stage(cmac: &Cmac, c: &Choices, own: &Path, force: bool) -> Option<bool> {
    let cache = own.join("cache").join("shaders");
    let mark_path = cache.join(format!("{}-{}", stamp(c, false), effects(c, own)));
    shader_work(&cache, &mark_path, &Mark::now(cmac, c.maker, 0, 0).text(), force)
}

/// [`shader_stage`] with the stage's mark at `mark_path` and the mark of now
/// (`now`): mostly new unless this CMAC has finished one before here.
fn shader_work(cache: &Path, mark_path: &Path, now: &str, force: bool) -> Option<bool> {
    if !force && std::fs::read_to_string(mark_path).is_ok_and(|text| text == now) {
        return None;
    }
    Some(!same_cmac_finished(cache, now))
}

/// Whether a shader stage of this same CMAC and driver (`now`, the mark's
/// text) finished here for any profile: its translations are then mostly in
/// the cache, where a new translator's are all new (2026-12-19, the
/// countdown's plan; a guess the stage's own counts correct).
fn same_cmac_finished(cache: &Path, now: &str) -> bool {
    std::fs::read_dir(cache).is_ok_and(|entries| {
        entries.flatten().any(|e| {
            e.file_name().to_string_lossy().starts_with(super::PRELOAD_MARK)
                && std::fs::read_to_string(e.path()).is_ok_and(|text| text == now)
        })
    })
}

fn shader_counts(tail: &str) -> Option<[usize; 6]> {
    tail.lines().rev().find_map(|line| {
        let mut words = line.strip_prefix("PROGRESS shaders ")?.split_whitespace();
        let mut values = [0; 6];
        for value in &mut values {
            *value = words.next()?.parse().ok()?;
        }
        Some(values)
    })
}

pub(super) fn workers_note(workers: usize, limit: usize) -> String {
    if workers < limit {
        tf("launcher.pop.job.workers_limit", &[&workers, &limit])
    } else {
        tf("launcher.pop.job.workers", &[&workers])
    }
}

// 2026-12-17. The last stage flushes driver blobs through the engine's
// existing writer fence. Completion is reported only after acknowledgement.
pub(super) fn pipeline_banner(said: &str, elapsed: f64, eta: &mut compile::StageEta, progress: &mut Progress) {
    progress.step = 2;
    progress.steps = 3;
    progress.title = t("launcher.pop.job.title_card").to_owned();
    let Some([cached, fresh, workers, limit]) = said.lines().rev().find_map(|line| {
        let mut words = line.strip_prefix("PROGRESS preload ")?.split_whitespace().skip(4);
        let mut values = [0; 4];
        for value in &mut values {
            *value = words.next()?.parse().ok()?;
        }
        Some(values)
    }) else {
        return;
    };
    let sample = compile::Sample {
        done: progress.done,
        total: progress.total,
        cached,
        fresh,
        workers,
    };
    // No time left is shown (2026-12-19): the time so far instead.
    let _ = eta.update(elapsed, sample);
    launcher::countdown::with(|cd, at| {
        cd.pipelines_count(at, progress.done as u64, progress.total as u64, cached as u64, fresh as u64, workers);
    });
    progress.detail = tf(
        "launcher.pop.job.card",
        &[&launcher::fmt_num(progress.done), &launcher::fmt_num(progress.total), &workers_note(workers, limit), &launcher::fmt_elapsed(elapsed as u64)],
    );
    if said.lines().any(|line| line.trim() == "PROGRESS flush") {
        progress.step = 3;
        progress.title = t("launcher.pop.job.title_saving").to_owned();
        progress.detail = tf("launcher.pop.job.saving", &[&launcher::fmt_num(progress.done)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Maker;

    // 2026-12-17. Verify the child contract without spawning the game or
    // writing the player's cache. The caller deliberately supplies a bad
    // menu override to prove that even Extra cannot load it in this pass.
    #[test]
    fn offline_command_never_enters_the_title_or_loads_the_menu() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let c = Choices {
            series_s: true,
            extra: "MUD_SKIP_INTRO=1".to_owned(),
            ..Choices::default()
        };
        let cmac = Cmac {
            exe: root.join("cmac.exe"),
            shaders: root.join("shaders"),
        };
        let env = BTreeMap::from([("CMAC_VISE_DIR".to_owned(), "elsewhere".to_owned())]);
        let cmd = super::super::engine_command(&cmac, &c, Path::new("title"), root, &env, false);
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            ["run", "title", "--console", "series-s"]
        );
        assert!(!cmd.get_envs().any(|(k, v)| k == "CMAC_VISE_DIR" && v.is_some()));
    }

    #[test]
    fn coverage_distinguishes_profiles_and_modes_but_reuses_translations() {
        let mut c = Choices {
            maker: Maker::NvidiaRtx,
            ..Choices::default()
        };
        let shaders = stamp(&c, false);
        let full = stamp(&c, true);
        c.prepare_mode = 1;
        assert_ne!(stamp(&c, true), full);
        assert_eq!(stamp(&c, false), shaders);
        // (An effect turned on by its switch is as it is without one, 2026-12-31.)
        let typed = std::mem::take(&mut c.extra);
        let without = stamp(&c, false);
        for on in ["CMAC_HEAT_HAZE=1", "CMAC_DEPTH_OF_FIELD=on; CMAC_DARK_EDGES=1", "CMAC_MOTION_BLUR=1; CMAC_AIM_VIGNETTE=1"] {
            c.extra = on.to_owned();
            assert_eq!(stamp(&c, false), without, "{on}");
        }
        c.extra = typed;
        assert_eq!(stamp(&c, false), shaders);
        c.extra = "CMAC_HEAT_HAZE=off".to_owned();
        assert_ne!(stamp(&c, false), shaders);
        assert_ne!(stamp(&c, false), without);
        c.extra = "MUD_CMAC_PRELOAD=0".to_owned();
        assert!(!enabled(&c));
        // 2026-12-22: an AMD card prepares its shaders too (one engine for both makers).
        c.maker = Maker::Amd;
        c.extra.clear();
        assert!(enabled(&c));
    }

    /// 16x filtering turned off in F1 (`menu_style.ini`) is another preparation's mark; without the
    /// row's value the mark is the one there was before the row (2026-12-22).
    #[test]
    fn filtering_chosen_in_the_menu_asks_for_its_own_preparation() {
        let c = Choices { maker: Maker::NvidiaRtx, extra: "MUD_SETTINGS_STORE=0".into(), ..Choices::default() };
        if super::super::store_for(&c).is_some() {
            return; // One settings store asked for where the tests run: not this folder's files.
        }
        let tmp = tempfile::tempdir().unwrap();
        let title = tmp.path().join("data").join("0000AAAA");
        std::fs::create_dir_all(&title).unwrap();
        std::fs::write(title.join("settings.ini"), "[picture]\nheat_haze = off\n").unwrap();
        assert_eq!(effects(&c, tmp.path()), "heat_haze");
        for (text, wanted) in [("aniso16 = 16\n", "heat_haze"), ("vsync = 1\naniso16 = 0\n", "aniso0-heat_haze"), ("new_picture_work = 0\n", "heat_haze")] {
            std::fs::write(title.join("menu_style.ini"), text).unwrap();
            assert_eq!(effects(&c, tmp.path()), wanted, "{text:?}");
        }
    }

    /// 2026-12-23: the learning rows' words. Untouched on another card than AMD's (and on AMD
    /// before the gates) none: the mark is the one before; a row turned on is a word, the
    /// tuner's choices are one, and "Adaptive Engine" off takes them away again.
    #[test]
    fn the_learning_rows_that_move_shader_keys_are_words() {
        use super::super::test_build;
        for maker in [Maker::NvidiaRtx, Maker::Other, Maker::Amd] {
            // AMD: the trim passed its gate (2026-12-23) and rests on, so it is a word untouched.
            let rest: &[&str] = if test_build::NOT_YET_ON_AMD.contains(&"lds_auto_trim") || maker != Maker::Amd { &[] } else { &["lds_auto_trim1"] };
            assert_eq!(learning_words("", maker, None), rest, "{maker:?}");
            let r = test_build::row("lds_auto_trim").unwrap();
            let on = test_build::set_for("", r, 0, maker);
            assert_eq!(learning_words(&on, maker, None), ["lds_auto_trim1"], "{maker:?}: {on}");
            let off = test_build::set_adaptive(&on, Some(maker), false);
            let off = if off == on { format!("{on};CMAC_ADAPTIVE=0") } else { off };
            assert!(learning_words(&off, maker, None).is_empty(), "{maker:?}: {off}");
        }
        assert_eq!(learning_words("", Maker::NvidiaRtx, Some("9f3a01c2aa".into())), ["tune9f3a01c2"]);
        let saved = test_build::set_for("", test_build::row("shader_tuning").unwrap(), 1, Maker::NvidiaRtx);
        assert_eq!(learning_words(&saved, Maker::NvidiaRtx, None), ["shader_tuningsaved"]);
    }

    /// 2026-12-23. A setting that changes no shader asks for no pass; a new engine, driver or
    /// game does, and one that stood still is not tried at every start.
    #[test]
    fn a_pass_done_for_the_same_answer_is_not_done_again() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("game.exe");
        std::fs::write(&game, b"1").unwrap();
        let c = Choices { exe: game.display().to_string(), ..Choices::default() };
        let mark = tmp.path().join(answer_name((1, 2), ""));
        assert!(!said_by(&mark, &done_text("engine 1\n", &c)), "none finished yet");
        std::fs::write(&mark, done_text("engine 1\n", &c)).unwrap();
        let fewer = Choices { extra: "CMAC_CROWD_DENSITY=0.5".into(), ..c.clone() };
        assert_ne!(stamp(&c, false), stamp(&fewer, false), "another profile to the launcher");
        assert!(said_by(&mark, &done_text("engine 1\n", &fewer)), "the same shaders");
        assert!(!said_by(&mark, &done_text("engine 2\n", &c)), "another engine or driver");
        std::fs::write(&game, b"12").unwrap();
        assert!(!said_by(&mark, &done_text("engine 1\n", &c)), "the game was updated");
        let names = [answer_name((1, 2), ""), answer_name((2, 1), ""), answer_name((1, 2), "heat_haze")];
        assert!(names[0] != names[1] && names[0] != names[2] && names.iter().all(|n| !n.starts_with(super::super::PRELOAD_MARK)));

        let stuck = tmp.path().join(STUCK_MARK);
        assert!(!stuck_lately(&stuck, "engine 1\n"));
        std::fs::write(&stuck, "engine 1\n").unwrap();
        assert!(stuck_lately(&stuck, "engine 1\n") && !stuck_lately(&stuck, "engine 2\n"));
        let old = std::time::SystemTime::now() - Duration::from_secs(25 * 3600);
        File::options().write(true).open(&stuck).unwrap().set_modified(old).unwrap();
        assert!(!stuck_lately(&stuck, "engine 1\n"), "tried again the next day");
    }

    #[test]
    fn the_search_of_the_game_is_told_until_the_shaders_are() {
        assert_eq!(search_counts("PROGRESS find 5 90\nPROGRESS find 12 90\nPROGRESS fi"), Some((12, 90)));
        assert_eq!(search_counts("PROGRESS find 90 90\nPROGRESS shaders 0 7 0 0 16 16\n"), None);
        assert_eq!(search_counts("PROGRESS find 12 9"), None, "a line cut short");
        assert_eq!(search_counts("nothing\n"), None);
        // One bar for both, never back, and whole only with the last shader.
        let bar = [bar_share(Some(0.0), 0.0, true), bar_share(Some(0.5), 0.0, true), bar_share(Some(1.0), 0.0, true), bar_share(None, 0.0, true), bar_share(None, 0.5, true), bar_share(None, 1.0, true)];
        assert_eq!(bar, [0, 500, 1_000, 1_000, 5_500, 10_000]);
        assert_eq!([bar_share(None, 0.0, false), bar_share(None, 0.5, false), bar_share(None, 1.0, false)], [0, 5_000, 10_000], "nothing to search: from the start");
    }

    #[test]
    fn progress_ignores_partial_lines_and_distinguishes_driver_flush() {
        assert_eq!(
            shader_counts("PROGRESS shaders 10 90 2 3 4 8\nPROGRESS shaders 4"),
            Some([10, 90, 2, 3, 4, 8])
        );
        let tmp = tempfile::tempdir().unwrap();
        let mut eta = compile::StageEta::new(tmp.path(), false, 0);
        let mut progress = Progress {
            step: 1,
            steps: 1,
            title: String::new(),
            done: 10,
            total: 100,
            detail: String::new(),
        };
        let said = "PROGRESS preload 10 100 8 80 7 3 2 8\n";
        pipeline_banner(said, 2.0, &mut eta, &mut progress);
        assert_eq!(progress.step, 2);
        assert!(progress.detail.contains("2 of 8 at a time (memory is short)"));
        pipeline_banner(&format!("{said}PROGRESS flush\n"), 3.0, &mut eta, &mut progress);
        assert_eq!(progress.step, 3);
    }

    #[test]
    fn motion_blur_uses_the_settings_handoff_even_on_first_launch() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let cmac = Cmac {
            exe: root.join("cmac.exe"),
            shaders: root.join("shaders"),
        };
        for (request, wanted) in [("0", "off"), ("1", "on"), ("default", "default")] {
            let c = Choices {
                maker: Maker::NvidiaRtx,
                extra: format!("CMAC_MOTION_BLUR={request}"),
                ..Choices::default()
            };
            let (env, _, menu) = super::super::cmac_env(&c, &cmac, root, &root.join("fsr"));
            assert!(!env.contains_key("CMAC_MOTION_BLUR"));
            let setting = menu.iter().find(|m| m.key == "motion_blur").unwrap();
            assert_eq!(setting.value, wanted);
            assert_eq!(setting.switch_value, wanted);
        }
    }
}
