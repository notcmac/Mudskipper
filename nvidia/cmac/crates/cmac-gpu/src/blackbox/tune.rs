//! The self-tuning and leaner-shader events for the black box (the learning plan's Systems B and
//! C, 2026-12-23): 862-869 and 875-881, recorded as thin calls over the pure builders of
//! `mudskipper_blackbox::payload::learning` (`TuningChoice`, `TuningReject`, `ConstSpecialize`,
//! `LdsAutoTrim`, `TuningSession`, `TuningCheck`, `ConstGuard`, `TuningSafety`,
//! `TuneTranslate`, `TuneSiblings`, `TuneSlot`, `TuningCheckCost`, `TuningDuel`,
//! `TuningDuelDrops`, `TuningConfirm`).
//!
//! A skeleton made by the black-box registry lane (wave 0) so later lanes add their recorders
//! here without touching `blackbox.rs`. Event 860's new `shader_opt` bits (41-55) and the `why`
//! words are the constants of `mudskipper_blackbox::detect::submit_shape`; engine code uses
//! them, never literals. No event here fires on a card whose part is off.

use mudskipper_blackbox::{self as bb, payload::learning::LdsAutoTrim};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

// ---- C2, the automatic group-memory trim (`CMAC_LDS_AUTO_TRIM`; event 865) ----

/// The trimmed programs with the most group memory taken off, the largest first:
/// (dwords saved, program, groups a unit before, after).
static LDS_TOP: Mutex<Vec<(u32, u64, u32, u32)>> = Mutex::new(Vec::new());
/// How many trimmed programs the meta and the event name.
const LDS_TOP_KEPT: usize = 8;
/// When event 865 was last recorded (`bb::now_us`, 0: never). It counts fresh translations
/// only and grows with them, so it is recorded again at most every [`LDS_EVENT_GAP_US`] while
/// they come; the last one of a run is the run's count up to then (the meta
/// `shader.lds_auto_trim.counts` has the count to the end).
static LDS_EVENT_AT: AtomicU64 = AtomicU64::new(0);
const LDS_EVENT_GAP_US: u64 = 10_000_000;
/// The host device is AMD's (said at [`lds_auto_trim_start`]): event 865's maker bits.
static LDS_AMD: AtomicBool = AtomicBool::new(false);

/// At the host device, once the learning parts are resolved: the translator's trim tells each
/// program it looks at here, and the meta `shader.lds_auto_trim` says whether it is on and why
/// (`crate::new_work`), on every card (off on NVIDIA's until a tester turns it on).
pub(crate) fn lds_auto_trim_start(is_amd: bool) {
    LDS_AMD.store(is_amd, Relaxed);
    cmac_shader::emit::set_lds_trim_note(lds_auto_trim_note);
    let part = crate::new_work::Part::LdsTrim;
    let on = crate::new_work::on(part);
    let why = crate::new_work::why(part).words();
    tracing::info!(on, amd = is_amd, "group-memory trim (CMAC_LDS_AUTO_TRIM): {} ({why})", if on { "on" } else { "off" });
    if bb::running() {
        bb::set_meta("shader.lds_auto_trim", &format!("{} ({why})", if on { "on" } else { "off" }));
    }
    // 2026-12-28 (to-do item 15): with the trim on, the programs earlier runs of the same trim code
    // laid out again (`REMEMBERED_FILE`): a warm run serves them from the shader cache, where the
    // pass never runs, so without this a lost card could not be matched to them. Off: nothing.
    LDS_ON.store(on, Relaxed);
    if on {
        remembered_load(is_amd);
    }
}

// ---- C2's crash trail (to-do item 15, 2026-12-28) ----
//
// A user drive with the trim on lost the card (2026-12-23, cause never found). With the trim on,
// every program it laid out again is kept by hash with what it did (fresh this run, or remembered
// from an earlier run of the same trim code), and a lost card names them all
// ([`lds_auto_trim_removal`], from `host::log_removal_context`), to be matched against the
// programs `CMAC_D3D12_DRED=1` names in flight. Nothing of this runs with the trim off.

/// The trim is on this run (said at [`lds_auto_trim_start`]).
static LDS_ON: AtomicBool = AtomicBool::new(false);
/// Every program the trim laid out again: program -> (fresh this run, what it did).
static LDS_TRIMMED: Mutex<std::collections::BTreeMap<u64, (bool, String)>> = Mutex::new(std::collections::BTreeMap::new());
/// This run's trim identity and maker word for [`REMEMBERED_FILE`]'s lines (set when on).
static LDS_TAG: std::sync::OnceLock<(String, &'static str)> = std::sync::OnceLock::new();
/// The programs the trim laid out again, one line each, in the pipeline cache's folder.
const REMEMBERED_FILE: &str = "lds-auto-trim.txt";
/// How many programs the removal line names (the meta has the same; the count is whole).
const REMOVAL_NAMED: usize = 64;

/// What a trim did to one program, in words: sizes, the model's waves and groups, and each
/// segment as `lo-hi>to` (dword indices before, and where `lo` went).
pub(crate) fn trim_words(t: &cmac_shader::emit::LdsTrim, wave: u32) -> String {
    trim_words_with(t, &t.segments.iter().map(|s| (s.lo, s.hi, s.to)).collect::<Vec<_>>(), wave)
}

/// [`trim_words`] with the segments as `(lo, hi, to)` (pure; the translator's segment type is not
/// named outside it).
fn trim_words_with(t: &cmac_shader::emit::LdsTrim, segments: &[(u32, u32, u32)], wave: u32) -> String {
    let segments: Vec<String> = segments.iter().map(|(lo, hi, to)| format!("{lo}-{hi}>{to}")).collect();
    format!(
        "{} -> {} dwords, {} -> {} waves a SIMD, {} -> {} groups a unit (model, wave {wave}), segments [{}]{}",
        t.before,
        t.after,
        t.waves_before,
        t.waves_after,
        t.groups_before,
        t.groups_after,
        segments.join(" "),
        if t.rebased { ", rebased" } else { "" }
    )
}

/// The trim code's identity for [`REMEMBERED_FILE`] (16 hex digits): a line of another trim code
/// is not read, its program would be translated afresh and noted again.
fn remembered_tag() -> String {
    let key = cmac_shader::emit::amd_code_key_for(cmac_shader::emit::NEW_WORK_LDS_TRIM);
    format!("{:016x}", u64::from_le_bytes(std::array::from_fn(|i| key[i])))
}

/// One line of [`REMEMBERED_FILE`].
fn remembered_line(tag: &str, maker: &str, program: u64, words: &str) -> String {
    format!("{tag} {maker} {program:016x} {words}\n")
}

/// The lines of [`REMEMBERED_FILE`] made by this trim code on this maker's model (pure).
fn remembered_parse(text: &str, tag: &str, maker: &str) -> Vec<(u64, String)> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(4, ' ');
            let (t, m, p, words) = (parts.next()?, parts.next()?, parts.next()?, parts.next().unwrap_or(""));
            (t == tag && m == maker && p.len() == 16).then_some(())?;
            Some((u64::from_str_radix(p, 16).ok()?, words.trim().to_owned()))
        })
        .collect()
}

fn remembered_load(is_amd: bool) {
    let tag = LDS_TAG.get_or_init(|| (remembered_tag(), if is_amd { "amd" } else { "nv" }));
    let Some(dir) = crate::pipeline::blobs_dir() else { return };
    let text = std::fs::read_to_string(dir.join(REMEMBERED_FILE)).unwrap_or_default();
    let read = remembered_parse(&text, &tag.0, tag.1);
    if read.is_empty() {
        return;
    }
    let mut all = LDS_TRIMMED.lock().unwrap_or_else(|e| e.into_inner());
    for (program, words) in read {
        all.entry(program).or_insert((false, words));
    }
    let names: Vec<String> = all.keys().take(REMOVAL_NAMED).map(|p| format!("{p:016x}")).collect();
    tracing::info!(
        remembered = all.len(),
        "group-memory trim: {} programs remembered as laid out again by this trim code ({REMEMBERED_FILE}): {}",
        all.len(),
        names.join(", ")
    );
    if bb::running() {
        bb::set_meta("shader.lds_auto_trim.remembered", &format!("{}: {}", all.len(), names.join(", ")));
    }
}

/// A program the trim laid out again this run: kept, and added to [`REMEMBERED_FILE`] when new.
fn trimmed_now(program: u64, words: &str) {
    let mut all = LDS_TRIMMED.lock().unwrap_or_else(|e| e.into_inner());
    let known = all.get(&program).is_some_and(|(_, w)| w == words);
    all.insert(program, (true, words.to_owned()));
    if known {
        return;
    }
    let (Some(tag), Some(dir)) = (LDS_TAG.get(), crate::pipeline::blobs_dir()) else { return };
    use std::io::Write;
    let line = remembered_line(&tag.0, tag.1, program, words);
    let wrote = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(REMEMBERED_FILE)).and_then(|mut f| f.write_all(line.as_bytes()));
    if let Err(e) = wrote {
        tracing::debug!(error = %e, "group-memory trim: {REMEMBERED_FILE} not written");
    }
}

/// [`lds_auto_trim_removal`]'s words (pure): `(program, fresh this run, what it did)`.
pub(crate) fn removal_text(all: &[(u64, bool, String)]) -> String {
    let fresh = all.iter().filter(|t| t.1).count();
    let named: Vec<String> = all
        .iter()
        .take(REMOVAL_NAMED)
        .map(|(p, f, w)| format!("{p:016x} ({}{w})", if *f { "" } else { "remembered; " }))
        .collect();
    let more = all.len().saturating_sub(REMOVAL_NAMED);
    format!(
        "device removal: the group-memory trim (CMAC_LDS_AUTO_TRIM) was on, {} programs laid out again ({fresh} this run, {} remembered); \
         match them with the programs in flight (CMAC_D3D12_DRED=1): {}{}",
        all.len(),
        all.len() - fresh,
        if named.is_empty() { "none".to_owned() } else { named.join("; ") },
        if more > 0 { format!("; and {more} more") } else { String::new() }
    )
}

/// The card was lost (`host::log_removal_context`): with the trim on, one error line and the
/// meta `shader.lds_auto_trim.removal` name every program it laid out again. Off: nothing.
pub(crate) fn lds_auto_trim_removal() {
    if !LDS_ON.load(Relaxed) {
        return;
    }
    // (not waited for: a translator thread may hold it as the card goes)
    let all: Vec<(u64, bool, String)> = match LDS_TRIMMED.try_lock() {
        Ok(m) => m.iter().map(|(p, (f, w))| (*p, *f, w.clone())).collect(),
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner().iter().map(|(p, (f, w))| (*p, *f, w.clone())).collect(),
        Err(std::sync::TryLockError::WouldBlock) => {
            tracing::error!("device removal: the group-memory trim was on; its list was held by another thread");
            return;
        }
    };
    let text = removal_text(&all);
    tracing::error!("{text}");
    if bb::running() {
        bb::set_meta("shader.lds_auto_trim.removal", &text);
    }
}

/// One program the trim looked at: a log line (level 3, target `cmac_shader::lds_trim`), the
/// meta's counts and top programs, and event 865 now and then.
fn lds_auto_trim_note(n: &cmac_shader::emit::LdsTrimNote) {
    let program = format!("{:016x}", n.program);
    let message = match &n.outcome {
        // (2026-12-28, to-do item 15: each segment and the groups, and the program kept for the
        // lost card's line, [`trimmed_now`].)
        Ok(t) => {
            let words = trim_words(t, n.wave);
            trimmed_now(n.program, &words);
            format!("program {program}: {words}")
        }
        Err(kept) => format!("program {program}: {} dwords kept ({})", n.declared, kept.words()),
    };
    if let Ok(t) = &n.outcome {
        // info, not debug (2026-12-23): a lost card is matched against the programs trimmed.
        tracing::info!(program, "group-memory trim: {message}");
        let mut top = LDS_TOP.lock().unwrap_or_else(|e| e.into_inner());
        top.push((t.before - t.after, n.program, t.groups_before, t.groups_after));
        top.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        top.truncate(LDS_TOP_KEPT);
    }
    if !bb::running() {
        return;
    }
    // Kept for want of a gain or for not being compute is the usual case: not a log line each.
    if n.outcome.is_ok() || matches!(n.outcome, Err(cmac_shader::emit::LdsTrimKept::Unbounded | cmac_shader::emit::LdsTrimKept::PastDeclared | cmac_shader::emit::LdsTrimKept::Escapes)) {
        let shape = bb::payload::fnv64(&[b"lds_auto_trim", &[u8::from(n.outcome.is_ok())]]);
        bb::log_event(3, "cmac_shader::lds_trim", shape, &message);
    }
    let c = cmac_shader::emit::lds_trim_counts();
    bb::set_meta("shader.lds_auto_trim.counts", &counts_text(&c));
    if n.outcome.is_ok() {
        let top = LDS_TOP.lock().unwrap_or_else(|e| e.into_inner());
        let names: Vec<String> = top.iter().map(|t| format!("{:016x} -{} dwords", t.1, t.0)).collect();
        bb::set_meta("shader.lds_auto_trim.top", &names.join(", "));
    }
    let now = bb::now_us();
    let last = LDS_EVENT_AT.load(Relaxed);
    if (last == 0 || now.saturating_sub(last) >= LDS_EVENT_GAP_US) && LDS_EVENT_AT.compare_exchange(last, now.max(1), Relaxed, Relaxed).is_ok() {
        lds_auto_trim_event();
    }
}

fn counts_text(c: &cmac_shader::emit::LdsTrimCounts) -> String {
    let kept: Vec<String> =
        cmac_shader::emit::LdsTrimKept::ALL.iter().zip(c.kept).filter(|(_, n)| *n > 0).map(|(k, n)| format!("{} {n}", k.words())).collect();
    format!("examined {}, trimmed {}, KiB saved {}; kept: {}", c.examined, c.trimmed, c.dwords_saved * 4 / 1024, kept.join(", "))
}

/// Event 865 `lds_auto_trim` with this run's counts so far (fresh translations only: a warm
/// run shows about 0), the `NoGain` count in its note. Also for the end of the preparation
/// and the run's end, where a later lane hooks it.
pub(crate) fn lds_auto_trim_event() {
    if !bb::running() {
        return;
    }
    let c = cmac_shader::emit::lds_trim_counts();
    let kept_at = |k: cmac_shader::emit::LdsTrimKept| {
        cmac_shader::emit::LdsTrimKept::ALL.iter().position(|x| *x == k).map_or(0, |i| c.kept[i])
    };
    use cmac_shader::emit::LdsTrimKept as K;
    let top = LDS_TOP.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let first = top.first().copied().unwrap_or_default();
    let second = top.get(1).copied().unwrap_or_default();
    let amd = LDS_AMD.load(Relaxed);
    let e = LdsAutoTrim {
        amd,
        nvidia: !amd,
        all_hot: false,
        trimmed: c.trimmed,
        examined: c.examined,
        kib_saved: c.dwords_saved * 4 / 1024,
        kept: kept_at(K::Unbounded) + kept_at(K::PastDeclared) + kept_at(K::Escapes),
        top_before: u64::from(first.2),
        top_after: u64::from(first.3),
        second_before: u64::from(second.2),
        second_after: u64::from(second.3),
        top: first.1,
    };
    let (aux, p) = e.event();
    let note = format!("no_gain={}; {}", kept_at(K::NoGain), counts_text(&c));
    bb::event_raw(LdsAutoTrim::KIND as u16, aux, bb::StrId::NONE, p, Some(&note));
}

// ---- §6c, the rewrite search (`crate::tune::search`; part of `CMAC_TUNE`, `nosearch` off) ----
//
// No event code of its own (the TUNING ranges are full): a log line at the run's end and at
// each ban, and the meta `shader.tune.search`. The `tuning_state` detector (862) reads the
// lines by their shape: `search_line_shape()` and `search_ban_shape()`.

/// The run's search line, in words (the log, the meta and the black box's line).
pub(crate) fn search_text(on: bool, why: &str, c: &crate::tune::search::RunCounts, suspects: &[u8]) -> String {
    let suspects = if suspects.is_empty() { "-".to_owned() } else { suspects.iter().map(u8::to_string).collect::<Vec<_>>().join(",") };
    format!(
        "rewrite search {} ({why}): programs {}, planned {}, made {}, checked {}, won {}, banned {}, finished {}; suspect rules {suspects}",
        if on { "on" } else { "off" },
        c.programs,
        c.planned,
        c.made,
        c.checked,
        c.won,
        c.banned,
        c.done
    )
}

/// The shape of the run's search line (its fixed text).
pub(crate) fn search_line_shape() -> u64 {
    bb::payload::fnv64(&[b"tune_search_run"])
}

/// The shape of a ban's line.
pub(crate) fn search_ban_shape() -> u64 {
    bb::payload::fnv64(&[b"tune_search_ban"])
}

/// At the run's end (beside `tune::end_clean`) and at the tuning's open with `on` false: the
/// run's search line. Level 2 (a warning) when a rule is suspect: a broken rule is our bug.
// Called from `tune::end_clean` (a run that tuned) and `tune::open` (the search off).
pub(crate) fn search_line(on: bool, why: &str, c: &crate::tune::search::RunCounts, suspects: &[u8]) {
    let text = search_text(on, why, c, suspects);
    tracing::info!("{text}");
    if !bb::running() {
        return;
    }
    bb::set_meta("shader.tune.search", &text);
    bb::log_event(if suspects.is_empty() { 3 } else { 2 }, "cmac_gpu::tune::search", search_line_shape(), &text);
}

/// A chain banned (it differed, crashed or was refused): one warning line, program and rule ids
/// only.
pub(crate) fn search_ban(program: u64, chain: crate::tune::search::Chain, verdict: crate::tune::Verdict) {
    let text = format!("rewrite search: program {program:016x}, chain {} banned ({verdict:?})", chain.words());
    tracing::warn!("{text}");
    if bb::running() {
        bb::log_event(2, "cmac_gpu::tune::search", search_ban_shape(), &text);
    }
}

/// The words of what the search's carry did at the tuning's open (a change of rule set, driver,
/// game build or translator).
pub(crate) fn search_carried_text(c: &crate::tune::search::SearchCarried) -> String {
    format!(
        "rewrite search carried: {}chains dropped {}, banned kept {}, searches started again {}, variants dropped {}",
        if c.new_rules { "a new rule set; " } else { "" },
        c.chains_dropped,
        c.banned_kept,
        c.restarted,
        c.variants_dropped
    )
}

/// The shape of the carry's line.
pub(crate) fn search_carried_shape() -> u64 {
    bb::payload::fnv64(&[b"tune_search_carried"])
}

/// At the tuning's open, when the search's carry changed something: one line (level 3).
pub(crate) fn search_carried(c: &crate::tune::search::SearchCarried) {
    let text = search_carried_text(c);
    tracing::info!("{text}");
    if bb::running() {
        bb::log_event(3, "cmac_gpu::tune::search", search_carried_shape(), &text);
    }
}

/// The words of a search estimate whose translation panicked.
pub(crate) fn search_estimate_panicked_text(program: u64) -> String {
    format!("rewrite search: program {program:016x}, the estimate's translation panicked; its chains are not tried this run")
}

/// The shape of the panicked estimate's line.
pub(crate) fn search_estimate_panicked_shape() -> u64 {
    bb::payload::fnv64(&[b"tune_search_estimate_panicked"])
}

/// On the search's estimate thread, when a translation panicked: one warning (level 2, a bug
/// for us: the same translation would panic in the making).
pub(crate) fn search_estimate_panicked(program: u64) {
    let text = search_estimate_panicked_text(program);
    tracing::warn!("{text}");
    if bb::running() {
        bb::log_event(2, "cmac_gpu::tune::search", search_estimate_panicked_shape(), &text);
    }
}

// ---- B1, each tuned translation (event 875 `tune_translate`; 2026-12-28, to-do item 11) ----

/// Event 875's text: the knob word, the pass knobs' and the part knobs' lanes (bit `i` done, bit
/// `8 + i` refused; `cmac_shader`'s `TuneNote::pass_lanes` / `part_lanes`), every refusal met and
/// the first in words.
pub(crate) fn tune_translate_text(n: &cmac_shader::emit::TuneNote) -> String {
    let o = &n.outcome;
    let first = o.refusal.map_or("none", |r| r.words());
    format!(
        "knobs {:08x}{} passes {:04x} parts {:04x} refusals {:08x} first: {first}",
        n.knobs,
        if n.knobs & cmac_shader::emit::TUNE_PART_FLAG_BIT != 0 { " (part knobs)" } else { "" },
        n.pass_lanes(),
        n.part_lanes(),
        o.refusals,
    )
}

/// The translator's note for each tuned translation asked for (registered at the tuning's open on
/// an AMD card with the tuning on): event 875 and a debug line.
pub(crate) fn tune_translate_note(n: &cmac_shader::emit::TuneNote) {
    let text = tune_translate_text(n);
    tracing::debug!(program = format_args!("{:016x}", n.program), failed = n.failed, "tuned translation: {text}");
    if !bb::running() {
        return;
    }
    let [declared_wave, wave32_form, split_joins, refusal] = n.lanes().map(u64::from);
    let e = bb::payload::learning::TuneTranslate {
        amd: n.amd,
        failed: n.failed,
        program: n.program,
        knobs: u64::from(n.knobs),
        declared_wave,
        wave32_form,
        split_joins,
        refusal,
        lds_before: u64::from(n.outcome.lds_before),
        lds_after: u64::from(n.outcome.lds_after),
    };
    let (aux, p) = e.event();
    bb::event_raw(
        bb::payload::learning::TuneTranslate::KIND as u16,
        aux,
        bb::intern(&format!("{:016x}", n.program)),
        p,
        Some(&text),
    );
}

#[cfg(test)]
mod tune_translate_tests {
    use super::*;

    #[test]
    fn the_tuned_translation_text_names_the_part_knobs() {
        use cmac_shader::emit::{AmdKnobs, TuneApplied, TuneGuardForm, TuneNote, TuneOutcome, TunePartKnobs};
        let knobs = AmdKnobs { parts: TunePartKnobs { guard: Some(TuneGuardForm::If), ..TunePartKnobs::NONE }, ..AmdKnobs::default() };
        let mut outcome = TuneOutcome::default();
        outcome.parts[1] = TuneApplied::Done;
        let n = TuneNote { program: 0x15c3, knobs: knobs.word(), amd: true, failed: false, outcome };
        let text = tune_translate_text(&n);
        assert!(text.contains("(part knobs)") && text.contains("parts 0002") && text.ends_with("first: none"), "{text}");
        let plain = TuneNote { knobs: 1, outcome: TuneOutcome::default(), ..n };
        assert!(!tune_translate_text(&plain).contains("part knobs"));
        // The black box's knob kind is the translator's.
        let kind = bb::payload::learning::knob::PART;
        assert_eq!(kind, cmac_shader::emit::TUNE_KIND_PART);
        assert_eq!(bb::payload::learning::knob::NAMES[usize::from(kind)], "translator part form");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panicked_estimate_reads_as_words() {
        assert_eq!(
            search_estimate_panicked_text(0x5e),
            "rewrite search: program 000000000000005e, the estimate's translation panicked; its chains are not tried this run"
        );
        for other in [search_line_shape(), search_ban_shape(), search_carried_shape()] {
            assert_ne!(search_estimate_panicked_shape(), other);
        }
    }

    #[test]
    fn the_search_carry_reads_as_words() {
        let c = crate::tune::search::SearchCarried { new_rules: true, chains_dropped: 3, banned_kept: 0, restarted: 0, variants_dropped: 2 };
        assert_eq!(
            search_carried_text(&c),
            "rewrite search carried: a new rule set; chains dropped 3, banned kept 0, searches started again 0, variants dropped 2"
        );
        assert_ne!(search_carried_shape(), search_line_shape());
        assert_ne!(search_carried_shape(), search_ban_shape());
    }

    #[test]
    fn the_search_line_reads_as_words() {
        let c = crate::tune::search::RunCounts { programs: 3, planned: 6, made: 5, checked: 4, won: 1, banned: 2, done: 1 };
        assert_eq!(
            search_text(true, "default", &c, &[3, 7]),
            "rewrite search on (default): programs 3, planned 6, made 5, checked 4, won 1, banned 2, finished 1; suspect rules 3,7"
        );
        assert!(search_text(false, "CMAC_TUNE=nosearch", &crate::tune::search::RunCounts::default(), &[]).ends_with("suspect rules -"));
        assert_ne!(search_line_shape(), search_ban_shape());
    }

    #[test]
    fn the_counts_read_as_words() {
        let c = cmac_shader::emit::LdsTrimCounts { examined: 5, trimmed: 2, dwords_saved: 1024, kept: [0, 0, 1, 0, 0, 2, 0] };
        assert_eq!(counts_text(&c), "examined 5, trimmed 2, KiB saved 4; kept: an index not bounded 1, no more groups would fit 2");
    }

    fn a_trim() -> cmac_shader::emit::LdsTrim {
        cmac_shader::emit::LdsTrim {
            before: 4096,
            after: 1100,
            segments: Vec::new(),
            waves_before: 4,
            waves_after: 12,
            groups_before: 8,
            groups_after: 29,
            rebased: false,
        }
    }

    #[test]
    fn a_trim_reads_as_words_with_its_segments() {
        assert_eq!(
            trim_words_with(&a_trim(), &[(0, 63, 0), (3000, 4035, 64)], 64),
            "4096 -> 1100 dwords, 4 -> 12 waves a SIMD, 8 -> 29 groups a unit (model, wave 64), segments [0-63>0 3000-4035>64]"
        );
        let mut rebased = a_trim();
        rebased.rebased = true;
        assert!(trim_words(&rebased, 32).ends_with("segments [], rebased"));
    }

    #[test]
    fn the_remembered_file_reads_back_only_this_trim_code_and_maker() {
        let words = trim_words(&a_trim(), 64);
        let text = [
            remembered_line("00000000000000aa", "amd", 0x3592_426e_3e91_42d8, &words),
            remembered_line("00000000000000bb", "amd", 0x1, "older code"),
            remembered_line("00000000000000aa", "nv", 0x2, "the other maker"),
            "garbage\n".to_owned(),
            remembered_line("00000000000000aa", "amd", 0xf22a, "x"),
        ]
        .concat();
        assert_eq!(remembered_parse(&text, "00000000000000aa", "amd"), [(0x3592_426e_3e91_42d8, words), (0xf22a, "x".to_owned())]);
        assert!(remembered_parse("", "00000000000000aa", "amd").is_empty());
    }

    #[test]
    fn the_removal_line_names_every_trimmed_program() {
        let text = removal_text(&[(0x3592_426e_3e91_42d8, true, "a".to_owned()), (0xf22a, false, "b".to_owned())]);
        assert!(text.contains("2 programs laid out again (1 this run, 1 remembered)"), "{text}");
        assert!(text.contains("3592426e3e9142d8 (a); 000000000000f22a (remembered; b)"), "{text}");
        assert!(removal_text(&[]).ends_with("none"));
        let many: Vec<(u64, bool, String)> = (0..70).map(|p| (p, true, String::new())).collect();
        assert!(removal_text(&many).ends_with("; and 6 more"));
    }
}
