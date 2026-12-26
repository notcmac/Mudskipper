//! The AMD speed plan's `translator-pipeline` lane (`research/speed-plan/exec/lanes.md` section 4, row 16):
//! its black-box codes 704-711 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! ## sc-gpu-23: the second try's reason filter (`CMAC_AMD_WAVE32_RETRY_FILTER`, 2026-12-26)
//!
//! The translator side is `cmac_shader::emit::amd_speed::translator_pipeline`: with the switch on
//! (an AMD card) a program the 64-lane forms refuse for a reason wave size does not touch takes
//! no second try with 32-lane forms; with it or `CMAC_AMD_W0_COUNTERS` on, each second try that
//! runs is timed. Each skip or timed try is told here ([`retry_filter_note`]): the log line
//! "wave32 retry: tried T, skipped S by reason (...)" and black-box event [`EV_WAVE32_RETRY`]
//! (`amd.wave32_retry`). Off (and on any other card) the translator tells nothing, so nothing is
//! logged or recorded.

use cmac_shader::emit::amd_speed::translator_pipeline as tp;

/// `amd.wave32_retry`: one program the filter skipped (aux 0, the text the reason) or one timed
/// second try (aux 1, the text "second try"). Words: the program's hash; tried (low 32 bits) and
/// skipped (high 32 bits) since the start; this try's ns (0 when skipped); the timed tries' ns
/// in all.
pub const EV_WAVE32_RETRY: u16 = 704;

/// The host is made (`blackbox::wave32_retry_start`): the translator tells this lane of each
/// skip or timed second try. On an AMD card the switches are read here, so a set one logs and
/// sets its meta once (`super::switch`).
pub fn start(is_amd: bool) {
    tp::set_note(retry_filter_note);
    if is_amd {
        let _ = super::switch(tp::FILTER_SWITCH);
        let _ = super::w0::on();
    }
}

/// The log line's text for these counts and skips by reason. Pure.
pub fn line(c: &tp::RetryFilterCounts, by_reason: &[(&'static str, u64)]) -> String {
    let reasons: Vec<String> = by_reason
        .iter()
        .map(|(what, n)| format!("{what}: {n}"))
        .collect();
    format!(
        "wave32 retry: tried {}, skipped {} by reason ({}); second tries timed {}, {:.3} ms in all",
        c.tried,
        c.skipped,
        reasons.join(", "),
        c.timed,
        c.timed_ns as f64 / 1e6
    )
}

/// The event's aux, text and words for one note. Pure.
pub fn event_of(n: &tp::RetryFilterNote) -> (u16, &'static str, [u64; 4]) {
    let c = n.counts;
    let counts = mudskipper_blackbox::payload::pack_u32x2(c.tried, c.skipped);
    let (aux, text) = match n.skipped {
        Some(what) => (0, what),
        None => (1, "second try"),
    };
    (aux, text, [n.program, counts, n.ns, c.timed_ns])
}

fn retry_filter_note(n: &tp::RetryFilterNote) {
    let what = match n.skipped {
        Some(reason) => format!("program {:016x} skipped ({reason})", n.program),
        None => format!(
            "program {:016x} second try {:.3} ms",
            n.program,
            n.ns as f64 / 1e6
        ),
    };
    tracing::info!(
        switch = tp::FILTER_SWITCH,
        "{}: {what}",
        line(&n.counts, &tp::skipped_by_reason())
    );
    let (aux, text, p) = event_of(n);
    super::event_text(EV_WAVE32_RETRY, aux, text, p);
}

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none (the second
/// tries are worker time at load, not card time).
pub fn card_rows(_frames: f64, _rows: &mut Vec<super::CardRow>) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(skipped: Option<&'static str>, ns: u64) -> tp::RetryFilterNote {
        tp::RetryFilterNote {
            program: 0x002e_93a6_cc2a_a355,
            skipped,
            ns,
            counts: tp::RetryFilterCounts {
                tried: 0,
                timed: 0,
                timed_ns: 0,
                skipped: 5,
            },
        }
    }

    #[test]
    fn the_line_names_tries_skips_and_reasons() {
        let c = tp::RetryFilterCounts {
            tried: 0,
            timed: 2,
            timed_ns: 12_500_000,
            skipped: 5,
        };
        assert_eq!(
            line(&c, &[("a descriptor read only as data", 5)]),
            "wave32 retry: tried 0, skipped 5 by reason (a descriptor read only as data: 5); second tries timed 2, 12.500 ms in all"
        );
    }

    #[test]
    fn the_event_packs_program_counts_and_times() {
        let (aux, text, p) = event_of(&note(Some("a descriptor read only as data"), 0));
        assert_eq!((aux, text), (0, "a descriptor read only as data"));
        assert_eq!(p[0], 0x002e_93a6_cc2a_a355);
        assert_eq!(p[1], mudskipper_blackbox::payload::pack_u32x2(0, 5));
        assert_eq!((p[2], p[3]), (0, 0));
        let (aux, text, p) = event_of(&note(None, 3_000_000));
        assert_eq!((aux, text, p[2]), (1, "second try", 3_000_000));
        assert!(
            super::super::plan_code(EV_WAVE32_RETRY),
            "in a lane's reserved range"
        );
    }

    /// Off: the switch is off on another card whatever is set, and unset on an AMD card.
    #[test]
    fn the_filter_is_off_on_another_card_and_unset() {
        super::super::test_card(false, || assert!(!super::super::switch(tp::FILTER_SWITCH)));
        if std::env::var_os(tp::FILTER_SWITCH).is_none() {
            super::super::test_card(true, || assert!(!super::super::switch(tp::FILTER_SWITCH)));
        }
        assert!(!super::super::on_for(true, false));
    }
}
