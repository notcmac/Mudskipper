//! The CPU lane's third part (plan stage 7, lane cpu-7c, 2026-12-19): the
//! hitches and the 1 % lows.
//!
//! Over the eight drives of 2026-12-18/19 (847 hitches, sessions 1797637659
//! to 1797650657) two things made most hitches:
//!
//! - multi-frame batches (424): two of the title's presents in one record,
//!   the next record about 1 ms and empty; the card busy 1.9 times its usual
//!   time per title frame in them ([`batch_card`] tells it per run);
//! - hitches put on "the title being late" (252) by `wait_title_us`, which
//!   adds the line at lists the title submitted and our translators had not
//!   finished (ours) to the line with nothing submitted (the title's).
//!   Event 183 (the GPU crate's `blackbox::cpu_7c`) splits the two on the
//!   frames that matter, and [`title_wait_split`] counts the hitches that
//!   were ours.

use super::{Severity, Step, Verdict, View, batch, hitch};
use crate::schema::{Col, FrameRec, flags};

/// Event 183: `[untranslated_us, nothing_us, frame_us, split_by_draws]`.
pub const EVENT_LINE_WAIT_SPLIT: u16 = 183;
/// Event 184: `[longest_us, kind, jobs_over, over_us]`.
pub const EVENT_LINE_LONG_JOB: u16 = 184;
/// Event 184's kinds, by their code.
pub const JOB_KINDS: [&str; 4] = ["a submission", "submissions joined", "a present", "another job"];
/// Batches cited.
const STEPS: usize = 8;
/// Game frames before a batch whose median card time is the usual.
const WINDOW: usize = 60;
/// A batch's card time per title frame this many times the usual or more:
/// the batch is the card's.
pub const CARD_TIMES: f64 = 1.5;

fn game(f: &FrameRec) -> bool {
    f.get(Col::Flags) & (flags::LOADING | flags::GENERATED | flags::OUR_MENU) == 0 && f.get(Col::FrameUs) > 0
}

/// Hitches put on the title being late, against event 183: how many were
/// the line at lists not translated yet (ours) rather than nothing submitted.
pub fn title_wait_split(view: &View<'_>) -> Vec<Verdict> {
    let split: Vec<_> = view.events.iter().filter(|e| e.kind == EVENT_LINE_WAIT_SPLIT).collect();
    if split.is_empty() {
        return Vec::new();
    }
    let hitches = hitch::attribute(view);
    let title: Vec<_> = hitches.iter().filter(|h| h.cause == hitch::Cause::Title).collect();
    let mut ours = 0;
    let mut ours_us = 0;
    let mut theirs_us = 0;
    let mut steps = Vec::new();
    let mut events = Vec::new();
    for h in &title {
        let Some(e) = split.iter().find(|e| u64::from(e.frame) == h.frame) else { continue };
        let [untranslated, nothing, _, _] = e.p;
        ours_us += untranslated;
        theirs_us += nothing;
        if untranslated > nothing {
            ours += 1;
            if steps.len() < STEPS {
                steps.push(Step {
                    us: h.us,
                    frame: h.frame,
                    text: format!(
                        "frame {}: {:.1} ms; the line stood {:.1} ms at lists not translated yet, {:.1} ms with nothing submitted",
                        h.frame,
                        h.frame_us as f64 / 1e3,
                        untranslated as f64 / 1e3,
                        nothing as f64 / 1e3
                    ),
                });
                events.push(e.id);
            }
        }
    }
    let by_draws: u64 = split.iter().map(|e| e.p[3]).sum();
    let n = title.len();
    let mut v = if ours > 0 && ours * 4 >= n {
        let mut v = Verdict::new(
            Severity::Warning,
            format!("{ours} of {n} hitches put on the title being late were our translators: the line stood at lists the title had submitted"),
        );
        v.cause = "the heaviest lists of a frame are translated on one thread each and reach the line after their submission".into();
        v.next.push("MUD_THIN_SPLIT_DRAWS is 150 by default since 2026-12-19 (meta settings.thin_split_draws): A/B a lower count (MUD_THIN_SPLIT_DRAWS=100), heavy lists split sooner by their draws".into());
        v.confidence = 0.7;
        v
    } else {
        let mut v = Verdict::new(
            Severity::Info,
            format!("{ours} of {n} hitches put on the title being late were our translators; the rest the title's"),
        );
        v.cause = "the title had not submitted: its own threads were late".into();
        v.confidence = 0.6;
        v
    };
    v.what = format!(
        "In the {n} hitches the hitch report puts on the title being late: the line at lists not translated {:.1} ms in all, \
         with nothing submitted {:.1} ms; {ours} of them mostly the first. Split points by the draws (MUD_THIN_SPLIT_DRAWS) \
         in the frames the event covers: {by_draws}.",
        ours_us as f64 / 1e3,
        theirs_us as f64 / 1e3,
    );
    if let (Some(a), Some(b)) = (split.first(), split.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.steps = steps;
    v.events = events;
    v.key = "title_wait_split".into();
    vec![v]
}

/// Hitches put on our line, against event 184: which job on the line took
/// the time (a submission, joined ones, a present), by count and time.
pub fn line_long_jobs(view: &View<'_>) -> Vec<Verdict> {
    let jobs: Vec<_> = view.events.iter().filter(|e| e.kind == EVENT_LINE_LONG_JOB).collect();
    if jobs.is_empty() {
        return Vec::new();
    }
    let hitches = hitch::attribute(view);
    let line: Vec<_> = hitches.iter().filter(|h| h.cause == hitch::Cause::Line).collect();
    let mut by_kind = [(0u64, 0u64); 4];
    let mut with = 0;
    let mut steps = Vec::new();
    for h in &line {
        let Some(e) = jobs.iter().find(|e| u64::from(e.frame) == h.frame) else { continue };
        let [longest, kind, over, over_us] = e.p;
        let k = (kind as usize).min(3);
        by_kind[k].0 += 1;
        by_kind[k].1 += longest;
        with += 1;
        if steps.len() < STEPS {
            steps.push(Step {
                us: h.us,
                frame: h.frame,
                text: format!(
                    "frame {}: {:.1} ms; the longest job on the line {} {:.1} ms, {over} jobs of 8 ms or more {:.1} ms",
                    h.frame,
                    h.frame_us as f64 / 1e3,
                    JOB_KINDS[k],
                    longest as f64 / 1e3,
                    over_us as f64 / 1e3
                ),
            });
        }
    }
    let top = (0..4).max_by_key(|k| by_kind[*k].1).unwrap_or(0);
    let parts: Vec<String> = (0..4)
        .filter(|k| by_kind[*k].0 > 0)
        .map(|k| format!("{} {} ({:.0} ms)", JOB_KINDS[k], by_kind[k].0, by_kind[k].1 as f64 / 1e3))
        .collect();
    let mut v = Verdict::new(
        if with > 0 { Severity::Warning } else { Severity::Info },
        format!("{with} of {} hitches put on our line had one job of 8 ms or more on it; most time: {}", line.len(), JOB_KINDS[top]),
    );
    v.what = format!(
        "Event 184 on the hitch frames the hitch report puts on our line: the longest job by kind: {}. Frames with such a job in the run: {}.",
        if parts.is_empty() { "none".to_owned() } else { parts.join(", ") },
        jobs.len()
    );
    v.cause = match top {
        2 => "the present's job on the line (copy, overlay, swap chain) held it: look at present_call_us and the swap chain's waits".into(),
        _ => "one submission's preparation (its steps, uploads, refreshes or a lock) held the line".into(),
    };
    v.next.push("MUD_LOCK_HOLDS=1 names the locks held long in these frames".into());
    v.confidence = 0.6;
    if let (Some(a), Some(b)) = (jobs.first(), jobs.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.steps = steps;
    v.key = "line_long_jobs".into();
    vec![v]
}

/// Multi-frame batches with two or more title presents: the card's time per
/// title frame against the usual (the median of the [`WINDOW`] game frames
/// before with one present). A batch whose card did its frames at their
/// usual time is pacing; one whose card took [`CARD_TIMES`] or more is the
/// card's (speed lane), however it shows.
pub fn batch_card(view: &View<'_>) -> Vec<Verdict> {
    if !view.frames.iter().any(|f| f.get(Col::CpuC1) > 0) {
        return Vec::new();
    }
    let g: Vec<&FrameRec> = view.frames.iter().filter(|f| game(f)).collect();
    let batches = batch::batches(view.frames);
    let mut ratios = Vec::new();
    let mut steps = Vec::new();
    for b in &batches {
        let Some(i) = g.iter().position(|f| f.frame() == b.frame) else { continue };
        let f = g[i];
        let presents = f.get(Col::CpuC1);
        // (Lane s3-pair, 2026-12-21: not with our menu open, whose pictures
        // made the card's own spikes; they read as the card 1.5x per title
        // frame in the batches of 2026-12-21.)
        if presents < 2 || f.get(Col::Flags) & flags::OUR_MENU != 0 {
            continue;
        }
        let mut usual: Vec<u64> =
            g[i.saturating_sub(WINDOW)..i].iter().filter(|x| x.get(Col::CpuC1) == 1).map(|x| x.get(Col::CardUs)).collect();
        if usual.is_empty() {
            continue;
        }
        let mid = usual.len() / 2;
        let usual = (*usual.select_nth_unstable(mid).1).max(1);
        let per = f.get(Col::CardUs) as f64 / presents as f64;
        let ratio = per / usual as f64;
        ratios.push(ratio);
        if steps.len() < STEPS {
            steps.push(Step {
                us: b.us,
                frame: b.frame,
                text: format!(
                    "frame {}: {presents} title presents in {:.1} ms, the card {:.1} ms a title frame against {:.1} usual ({ratio:.2}x), \
                     RT builds {:.0} MB, uploads {:.1} MB",
                    b.frame,
                    b.frame_us as f64 / 1e3,
                    per / 1e3,
                    usual as f64 / 1e3,
                    f.get(Col::RtBuildBytes) as f64 / 1e6,
                    f.get(Col::UploadBytes) as f64 / 1e6,
                ),
            });
        }
    }
    if ratios.is_empty() {
        return Vec::new();
    }
    ratios.sort_by(f64::total_cmp);
    let median = ratios[ratios.len() / 2];
    let card = ratios.iter().filter(|r| **r >= CARD_TIMES).count();
    let theirs = median >= CARD_TIMES;
    let mut v = Verdict::new(
        if theirs { Severity::Warning } else { Severity::Info },
        format!(
            "{} multi-frame batches with two title presents: the card {median:.2}x its usual time per title frame in them ({card} at {CARD_TIMES}x or more)",
            ratios.len()
        ),
    );
    v.what = format!(
        "Each batch's card time over its title presents against the median card time of up to {WINDOW} game frames before with one present: \
         median {median:.2}x, {card} of {} at {CARD_TIMES}x or more.",
        ratios.len()
    );
    if theirs {
        v.cause = "the card took about twice as long over these title frames: the two presents reached our line while the card was still on the first (card-bound, not pacing)".into();
        v.next.push("Card time by pass (the speed lane's MUD_CARD_PASS timing) in a stretch of batches".into());
        v.confidence = 0.7;
    } else {
        v.cause = "the card did these frames in its usual time: our presents bunched (pacing)".into();
        v.next.push("Look at the present path's waits (present_wait_us, present_age_max_us) in these frames".into());
        v.confidence = 0.6;
    }
    if let (Some(a), Some(b)) = (steps.first(), steps.last()) {
        v.frames = (a.frame, b.frame);
        v.us = (a.us, b.us);
    }
    v.steps = steps;
    v.key = "batch_card".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::schema::EventRec;

    fn frames(n: usize, each: impl Fn(usize, &mut FrameRec)) -> Vec<FrameRec> {
        (0..n)
            .map(|i| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, i as u64 + 1);
                f.set(Col::TimeUs, (i as u64 + 1) * 22_000);
                f.set(Col::FrameUs, 22_000);
                f.set(Col::CardUs, 20_000);
                f.set(Col::Draws, 8_000);
                f.set(Col::CpuC1, 1);
                each(i, &mut f);
                f
            })
            .collect()
    }

    fn view<'a>(f: &'a [FrameRec], e: &'a [EventRec]) -> View<'a> {
        View { frames: f, events: e, history: &[], source: Source::None, online: false }
    }

    fn split_event(id: u64, frame: u64, p: [u64; 4]) -> EventRec {
        EventRec { id, us: frame * 22_000 + 10, frame: frame as u32, kind: EVENT_LINE_WAIT_SPLIT, aux: 0, text: 0, thread: 0, p }
    }

    /// A hitch whose line waited 60 ms: the title's own lateness by the
    /// columns; event 183 says whose.
    fn title_hitch(f: &mut FrameRec) {
        f.set(Col::FrameUs, 90_000);
        f.set(Col::WaitTitleUs, 60_000);
        f.set(Col::PresentLateUs, 30_000);
    }

    #[test]
    fn title_late_hitches_are_told_ours_by_the_split_event() {
        let f = frames(300, |i, f| {
            if i == 150 || i == 250 {
                title_hitch(f);
            }
        });
        // Frame 151 the line at untranslated lists, frame 251 nothing submitted.
        let e = [split_event(1, 151, [55_000, 5_000, 90_000, 3]), split_event(2, 251, [2_000, 58_000, 90_000, 0])];
        let h = hitch::attribute(&view(&f, &e));
        assert!(h.iter().filter(|h| h.cause == hitch::Cause::Title).count() == 2, "{h:?}");
        let v = title_wait_split(&view(&f, &e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning, "{}", v[0].title);
        assert!(v[0].title.starts_with("1 of 2 hitches"), "{}", v[0].title);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_THIN_SPLIT_DRAWS")));
        assert_eq!(v[0].steps.len(), 1);
        assert!(v[0].what.contains("by the draws (MUD_THIN_SPLIT_DRAWS) in the frames the event covers: 3"), "{}", v[0].what);
        // No events: nothing said.
        assert!(title_wait_split(&view(&f, &[])).is_empty());
    }

    #[test]
    fn line_hitches_name_their_longest_job() {
        let f = frames(300, |i, f| {
            if i == 150 {
                f.set(Col::FrameUs, 90_000);
                f.set(Col::LineWorkUs, 60_000);
            }
        });
        let e = [EventRec {
            id: 7,
            us: 151 * 22_000 + 10,
            frame: 151,
            kind: EVENT_LINE_LONG_JOB,
            aux: 0,
            text: 0,
            thread: 0,
            p: [40_000, 2, 2, 52_000],
        }];
        let h = hitch::attribute(&view(&f, &e));
        assert!(h.iter().any(|h| h.cause == hitch::Cause::Line), "{h:?}");
        let v = line_long_jobs(&view(&f, &e));
        assert_eq!(v.len(), 1);
        assert!(v[0].title.starts_with("1 of 1 hitches") && v[0].title.ends_with("a present"), "{}", v[0].title);
        assert!(v[0].what.contains("a present 1 (40 ms)"), "{}", v[0].what);
        assert!(line_long_jobs(&view(&f, &[])).is_empty());
    }

    #[test]
    fn batches_whose_card_doubled_are_the_cards() {
        let batch_at = |card: u64| {
            frames(300, move |i, f| {
                if i == 150 || i == 220 {
                    f.set(Col::Draws, 17_000);
                    f.set(Col::FrameUs, 85_000);
                    f.set(Col::CardUs, card);
                    f.set(Col::CpuC1, 2);
                }
                if i == 151 || i == 221 {
                    f.set(Col::Draws, 0);
                    f.set(Col::FrameUs, 1_000);
                    f.set(Col::CardUs, 0);
                    f.set(Col::CpuC1, 0);
                }
            })
        };
        let f = batch_at(80_000);
        let v = batch_card(&view(&f, &[]));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("2 multi-frame batches") && v[0].title.contains("2.00x"), "{}", v[0].title);
        assert_eq!(v[0].steps.len(), 2);
        let f = batch_at(40_000);
        let v = batch_card(&view(&f, &[]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].cause.contains("pacing"), "{}", v[0].cause);
        // Records without the title's presents: nothing.
        let f = frames(300, |_, f| f.set(Col::CpuC1, 0));
        assert!(batch_card(&view(&f, &[])).is_empty());
    }
}
