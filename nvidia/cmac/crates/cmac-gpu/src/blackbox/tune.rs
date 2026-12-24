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
}

/// One program the trim looked at: a log line (level 3, target `cmac_shader::lds_trim`), the
/// meta's counts and top programs, and event 865 now and then.
fn lds_auto_trim_note(n: &cmac_shader::emit::LdsTrimNote) {
    let program = format!("{:016x}", n.program);
    let message = match &n.outcome {
        Ok(t) => format!(
            "program {program}: {} -> {} dwords, {} -> {} waves a SIMD (model, wave {}), {} segment(s){}",
            t.before,
            t.after,
            t.waves_before,
            t.waves_after,
            n.wave,
            t.segments.len(),
            if t.rebased { ", rebased" } else { "" }
        ),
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
}
