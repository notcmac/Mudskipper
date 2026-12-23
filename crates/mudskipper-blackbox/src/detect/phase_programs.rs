//! Lane lightzones (2026-12-23): which programs a render phase's card time
//! is made of (lighting first of all), from the `phase_program` (890) events
//! the CMAC engine's card times (`CMAC_CARD_TIMES`) write every window.

use super::{Severity, Verdict, View};
use crate::PHASE_PROGRAM_SEP;
use crate::schema::EventKind;

/// Phases with a verdict each, the heaviest first.
const PHASES_SHOWN: usize = 4;

/// One kind of work of a phase over the windows: µs, stretches ×10 and calls ×10, each
/// weighted by its window's frames.
#[derive(Default)]
struct Kind {
    us: u64,
    stretches_x10: u64,
    calls_x10: u64,
}

/// One info verdict a phase ("<phase> by program"): the phase's heaviest kinds of work as
/// ms a frame over the measured windows, with their stretches and calls a frame.
pub fn phase_programs(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::PhaseProgram).collect();
    if events.is_empty() {
        return Vec::new();
    }
    // By phase: the windows' frames (each window's rank 0 once) and the kinds.
    let mut phases: Vec<(String, u64, Vec<(String, Kind)>, (u32, u32), (u64, u64))> = Vec::new();
    for e in &events {
        let text = view.string(e.text_id()).map_or_else(|| format!("(name not kept){PHASE_PROGRAM_SEP}#{}", e.text_id().0), str::to_owned);
        let (phase, kind) = text.split_once(PHASE_PROGRAM_SEP).unwrap_or(("(no phase)", text.as_str()));
        let at = match phases.iter().position(|p| p.0 == phase) {
            Some(at) => at,
            None => {
                phases.push((phase.to_owned(), 0, Vec::new(), (e.frame, e.frame), (e.us, e.us)));
                phases.len() - 1
            }
        };
        let p = &mut phases[at];
        let frames = e.p[3];
        if e.aux == 0 {
            p.1 += frames;
        }
        p.3.1 = p.3.1.max(e.frame);
        p.4.1 = p.4.1.max(e.us);
        let k = match p.2.iter().position(|k| k.0 == kind) {
            Some(i) => &mut p.2[i].1,
            None => {
                p.2.push((kind.to_owned(), Kind::default()));
                &mut p.2.last_mut().expect("just pushed").1
            }
        };
        k.us += e.p[0] * frames;
        k.stretches_x10 += e.p[1] * frames;
        k.calls_x10 += e.p[2] * frames;
    }
    let total = |p: &(String, u64, Vec<(String, Kind)>, (u32, u32), (u64, u64))| p.2.iter().map(|k| k.1.us).sum::<u64>() as f64 / p.1.max(1) as f64 / 1000.0;
    phases.sort_by(|a, b| total(b).total_cmp(&total(a)).then_with(|| a.0.cmp(&b.0)));
    phases
        .iter()
        .take(PHASES_SHOWN)
        .map(|p| {
            let frames = p.1.max(1) as f64;
            let mut kinds: Vec<&(String, Kind)> = p.2.iter().collect();
            kinds.sort_by(|a, b| b.1.us.cmp(&a.1.us).then_with(|| a.0.cmp(&b.0)));
            let said: Vec<String> = kinds
                .iter()
                .map(|(name, k)| {
                    format!(
                        "{name} {:.2} ms ({:.1} stretches, {:.1} draws and dispatches a frame)",
                        k.us as f64 / frames / 1000.0,
                        k.stretches_x10 as f64 / frames / 10.0,
                        k.calls_x10 as f64 / frames / 10.0
                    )
                })
                .collect();
            let top: Vec<String> = kinds.iter().take(3).map(|(name, k)| format!("{name} {:.2}", k.us as f64 / frames / 1000.0)).collect();
            let mut v = Verdict::new(
                Severity::Info,
                format!("{} by program: its heaviest kinds {:.2} ms a frame (largest {})", p.0, total(p), top.join(", ")),
            );
            v.what = format!("Over {} measured frames, render phase {} by kind of work: {}.", p.1, p.0, said.join("; "));
            v.cause = "CMAC_CARD_TIMES was on: each stretch between two of a list's timestamps goes to its render phase and the \
                       kind of work behind its mark (a pipeline's programs by hash, the layer's own work), the time between two \
                       lists of one phase to the phase too; the heaviest eight kinds of each heavy phase a window"
                .into();
            v.confidence = 0.9;
            v.frames = (u64::from(p.3.0), u64::from(p.3.1));
            v.us = p.4;
            v.next.push("name the heaviest programs (CMAC_SHADER_NAMES) and look at their dispatch groups in the log's PHASE line".into());
            v.key = format!("speed:phase_programs:{}", p.0);
            v
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::schema::EventRec;

    fn rec(frame: u32, aux: u16, text: u32, p: [u64; 4]) -> EventRec {
        EventRec {
            id: u64::from(frame) * 10 + u64::from(aux),
            us: u64::from(frame) * 20_000,
            frame,
            kind: EventKind::PhaseProgram as u16,
            aux,
            text,
            p,
            ..Default::default()
        }
    }

    #[test]
    fn a_phase_by_program_over_two_windows() {
        // Two windows of 100 and 300 frames, one phase (no session: the names are not kept).
        let e = [
            rec(100, 0, 1, [1600, 20, 10, 100]),
            rec(100, 1, 2, [1000, 50, 40, 100]),
            rec(400, 0, 1, [2000, 20, 10, 300]),
            rec(400, 1, 2, [600, 50, 40, 300]),
        ];
        let v = phase_programs(&View { frames: &[], events: &e, history: &[], source: Source::None, online: false });
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        // (1600·100 + 2000·300) / 400 = 1900 µs; (1000·100 + 600·300) / 400 = 700 µs.
        assert!(v[0].title.contains("heaviest kinds 2.60 ms a frame (largest #1 1.90, #2 0.70)"), "{}", v[0].title);
        assert!(v[0].what.contains("Over 400 measured frames"), "{}", v[0].what);
        assert!(v[0].what.contains("#2 0.70 ms (5.0 stretches, 4.0 draws and dispatches a frame)"), "{}", v[0].what);
        assert_eq!(v[0].frames, (100, 400));
        assert!(phase_programs(&View { frames: &[], events: &[], history: &[], source: Source::None, online: false }).is_empty());
    }
}
