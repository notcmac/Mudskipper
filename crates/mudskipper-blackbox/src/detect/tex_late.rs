//! Lane tex-late (2026-12-18): black blocks against textures uploaded while
//! a streaming read was still landing in them.
//!
//! The drive of 2026-12-18 23:47 (session 1797637659) had 48 flat black
//! blocks; the image detector named a 512x512 BC1 texture found changed on a
//! marked look 5 to 329 frames after its upload, a DirectStorage read landed
//! 0 to 1 frames before. The GPU crate's fill hold (`MUD_TEX_FILL_COMPLETE`)
//! held such a texture only within 3 frames of its last upload, so each of
//! these was uploaded at once with the read's later pieces not landed: their
//! blocks zeros, which block-compressed formats show black. Since then
//! `MUD_FILL_HOLD_STREAMING` holds them too, the slot showing its last upload.
//!
//! - [`is_midfill`]: whether a LateFind / MarkedFind event is such a find (a
//!   texture of any format, found past the window, a streaming writer
//!   among its writers and the latest writer within 8 frames). The image
//!   detector names the mechanism with it.
//! - `tex_midfill_black` ([`midfill_black`]): the black blocks with such a
//!   find within [`NEAR_FRAMES`] frames, against the base rate, and the
//!   frame record's `lane_tex_midfill_*` columns (found, held, uploaded part
//!   filled).

use super::image::{Anomaly, Kind, NEAR_FRAMES};
use super::{Severity, Step, Verdict, View};
use crate::payload::{unpack_late_aux, unpack_u16x4};
use crate::schema::{Col, EventKind, EventRec, unpack_fmt_w_h};

/// The fill hold's window: a find this many frames after its upload or
/// fewer was held already (the GPU crate's `MUD_REUPLOAD_SETTLE_FRAMES`).
pub const WINDOW: u64 = 3;
/// The frames a streaming write counts as still landing (the GPU crate's
/// `fill_complete::STREAM_FRAMES`).
pub const STREAM_FRAMES: u64 = 8;

/// Writer bits of a streaming write (`crate::payload::WRITER_NAMES`): ds,
/// file, pager.
const STREAMING: u8 = 1 | 1 << 1 | 1 << 6;

/// Whether `e` is a find of a block-compressed texture past the window while
/// a streaming read was still landing in it (a mid-fill re-upload, unless
/// held). Pure.
pub fn is_midfill(e: &EventRec) -> bool {
    let (after, ago, writers) = match e.kind() {
        Some(EventKind::LateFind) => {
            let [after, _, _, ago] = unpack_u16x4(e.p[2]);
            (after, ago, unpack_late_aux(e.aux).0)
        }
        Some(EventKind::MarkedFind) => {
            let [after, ago, _, _] = unpack_u16x4(e.p[2]);
            (after, ago, e.aux as u8)
        }
        _ => return false,
    };
    // (Any format: the drive of 2026-12-19 00:17 had a 256x256 R8G8B8A8
    // texture so; a streaming write says the title fills it.)
    after > WINDOW && writers & STREAMING != 0 && ago <= STREAM_FRAMES
}

/// Whether the image detector's suspect text `what` is [`is_midfill`]'s.
pub fn is_midfill_text(what: &str) -> bool {
    what.contains("mid-fill re-upload")
}

/// `tex_midfill_black`: see the file.
pub fn midfill_black(view: &View<'_>) -> Vec<Verdict> {
    let sum = |c: Col| view.frames.iter().map(|f| f.get(c)).sum::<u64>();
    let (found, held, uploaded) = (
        sum(Col::TexMidfillFound),
        sum(Col::TexMidfillHeld),
        sum(Col::TexMidfillUploaded),
    );
    let mut black: Vec<Anomaly> = view
        .events
        .iter()
        .filter_map(Anomaly::from_event)
        .filter(|a| a.kind == Kind::Black)
        .collect();
    black.sort_by_key(|a| a.frame);
    let mut finds: Vec<&EventRec> = view.events.iter().filter(|e| is_midfill(e)).collect();
    finds.sort_by_key(|e| e.frame);
    if found == 0 && finds.is_empty() {
        return Vec::new();
    }
    let near = |a: &Anomaly| {
        let (lo, hi) = (
            a.frame.saturating_sub(NEAR_FRAMES),
            a.frame + u64::from(a.lasts.max(1)) - 1 + NEAR_FRAMES,
        );
        finds
            .iter()
            .filter(move |e| (lo..=hi).contains(&u64::from(e.frame)))
    };
    let with: Vec<&Anomaly> = black.iter().filter(|a| near(a).next().is_some()).collect();
    let (lo, hi) = match (view.frames.first(), view.frames.last()) {
        (Some(a), Some(b)) => (a.frame(), b.frame()),
        _ => (
            finds
                .first()
                .map_or(0, |e| u64::from(e.frame))
                .min(black.first().map_or(u64::MAX, |a| a.frame)),
            finds
                .last()
                .map_or(0, |e| u64::from(e.frame))
                .max(black.last().map_or(0, |a| a.frame)),
        ),
    };
    let base = covered(
        &finds.iter().map(|e| u64::from(e.frame)).collect::<Vec<_>>(),
        lo,
        hi,
    );
    let share = if black.is_empty() {
        0.0
    } else {
        with.len() as f64 / black.len() as f64
    };
    let lined_up = !with.is_empty() && share > base * 1.5;
    let severity = if lined_up && uploaded + (finds.len() as u64).saturating_sub(held) > 0 {
        Severity::Problem
    } else if uploaded > 0 {
        Severity::Warning
    } else {
        Severity::Info
    };
    let mut v = Verdict::new(
        severity,
        format!(
            "Textures found changed while reads were still landing in them: {} finds, {held} held, {uploaded} uploaded part filled; \
             {} of {} black blocks near one",
            found.max(finds.len() as u64),
            with.len(),
            black.len()
        ),
    );
    v.what = format!(
        "Textures found changed more than {WINDOW} frames after their upload while a DirectStorage, file or \
         pager write had reached their memory within {STREAM_FRAMES} frames: {found} counted by the fill hold ({held} held until their \
         bytes settled, {uploaded} uploaded part filled), {} such finds among the late / marked finds; {} of {} flat black \
         blocks have one within {NEAR_FRAMES} frames ({:.0}%), against {:.0}% of the run's frames that near one anyway.",
        finds.len(),
        with.len(),
        black.len(),
        share * 100.0,
        base * 100.0
    );
    v.cause = if uploaded > 0 || (held == 0 && !finds.is_empty()) {
        "uploaded while the read's later pieces had not landed: their bytes read as zeros, which show black (BC blocks, and \
         RGBA black and clear) until the next find a few frames on (a mid-fill re-upload; not a stand-in, a cleared copy or a copy freed early: \
         the upload goes into the slot's own copy)"
            .into()
    } else {
        "held until their bytes settled (MUD_FILL_HOLD_STREAMING): the slots showed their last whole upload meanwhile".into()
    };
    v.confidence = if lined_up {
        (0.5 + (share - base) / 2.0).clamp(0.5, 0.85) as f32
    } else {
        0.5
    };
    if let (Some(a), Some(b)) = (view.frames.first(), view.frames.last()) {
        v.frames = (a.frame(), b.frame());
        v.us = (a.time_us(), b.time_us());
    }
    let mut said = std::collections::BTreeSet::new();
    for a in with.iter().filter(|a| said.insert(a.frame)).take(8) {
        let e = near(a).next().expect("a find near it");
        let (format, w, h) = unpack_fmt_w_h(e.p[3]);
        v.steps.push(Step {
            us: a.us,
            frame: a.frame,
            text: format!(
                "black block at frame {}: slot {} address {:#x} ({w}x{h} format {format}) found changed {} frames after its upload, \
                 a read landed {} frames before (event {})",
                a.frame,
                e.p[0],
                e.p[1],
                unpack_u16x4(e.p[2])[0],
                if e.kind == EventKind::MarkedFind as u16 { unpack_u16x4(e.p[2])[1] } else { unpack_u16x4(e.p[2])[3] },
                e.id
            ),
        });
        v.events.push(e.id);
    }
    if found == 0 && held == 0 {
        v.missing
            .push("the lane_tex_midfill_* columns (a build from lane tex-late on)".into());
    }
    if uploaded > 0 {
        v.next.push("MUD_FILL_HOLD_STREAMING is off, or holds reached their cap: check the fill hold's 5 s line".into());
    }
    v.key = "tex_midfill_black".into();
    vec![v]
}

/// The part of frames `lo..=hi` within [`NEAR_FRAMES`] of one of `at`
/// (sorted). Pure.
fn covered(at: &[u64], lo: u64, hi: u64) -> f64 {
    if hi < lo {
        return 0.0;
    }
    let (mut n, mut end) = (0u64, None::<u64>);
    for &f in at {
        let (a, b) = (
            f.saturating_sub(NEAR_FRAMES).max(lo),
            (f + NEAR_FRAMES).min(hi),
        );
        let a = end.map_or(a, |e| a.max(e + 1));
        if b >= a {
            n += b - a + 1;
            end = Some(b);
        }
    }
    n as f64 / (hi - lo + 1) as f64
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::detect::image::Rect;
    use crate::payload::{marked_aux, pack_u16x4};
    use crate::schema::{FrameRec, pack_fmt_w_h};

    fn frames(n: u64, f: impl Fn(&mut FrameRec)) -> Vec<FrameRec> {
        (1..=n)
            .map(|i| {
                let mut r = FrameRec::ZERO;
                r.set(Col::Frame, i);
                r.set(Col::TimeUs, i * 16_000);
                f(&mut r);
                r
            })
            .collect()
    }

    fn black(id: u64, frame: u64) -> EventRec {
        let a = Anomaly {
            frame,
            us: frame * 16_000,
            kind: Kind::Black,
            lasts: 1,
            cell: Rect {
                x: 30,
                y: 30,
                w: 30,
                h: 30,
            },
            cells: 1,
            colour: [0, 0, 0],
            score: 0.8,
        };
        EventRec {
            id,
            us: frame * 16_000,
            frame: frame as u32,
            kind: EventKind::ImageAnomaly as u16,
            p: a.payload(),
            ..EventRec::default()
        }
    }

    /// A marked find: `after` frames after the upload, the latest writer `ago`
    /// frames before, writer bits `writers`, format `format`.
    fn marked(id: u64, frame: u64, (after, ago, writers, format): (u64, u64, u8, u32)) -> EventRec {
        EventRec {
            id,
            us: frame * 16_000,
            frame: frame as u32,
            kind: EventKind::MarkedFind as u16,
            aux: marked_aux(writers, 2),
            p: [
                35842,
                0x22_8764_8000,
                pack_u16x4(after, ago, 0, 0),
                pack_fmt_w_h(format, 512, 512),
            ],
            ..EventRec::default()
        }
    }

    fn run(f: &[FrameRec], e: &[EventRec]) -> Vec<Verdict> {
        midfill_black(&View {
            frames: f,
            events: e,
            history: &[],
            source: Source::None,
            online: false,
        })
    }

    /// The case of session 1797637659: BC1, 5 frames after the upload, ds a
    /// frame before. Not: within the window, no streaming writer, a writer
    /// long ago, not block-compressed.
    #[test]
    fn a_midfill_find_is_told_apart() {
        const DS: u8 = 1;
        const NOTICE: u8 = 1 << 5;
        assert!(is_midfill(&marked(1, 10, (5, 1, DS | NOTICE, 71))));
        assert!(
            is_midfill(&marked(1, 10, (329, 0, 1 << 6, 98))),
            "the pager, BC7"
        );
        assert!(
            !is_midfill(&marked(1, 10, (3, 1, DS, 71))),
            "within the window: held already"
        );
        assert!(
            !is_midfill(&marked(1, 10, (9, 1, NOTICE, 71))),
            "a notice alone"
        );
        assert!(
            !is_midfill(&marked(1, 10, (9, 12, DS, 71))),
            "the read landed long before"
        );
        assert!(
            is_midfill(&marked(1, 10, (136, 1, DS | 1 << 6, 28))),
            "R8G8B8A8, the slot 34775 case"
        );
        let late = EventRec {
            kind: EventKind::LateFind as u16,
            aux: crate::payload::late_aux(DS, 2, false),
            p: [1, 2, pack_u16x4(60, 40, 60, 1), pack_fmt_w_h(71, 256, 256)],
            ..EventRec::default()
        };
        assert!(is_midfill(&late));
    }

    #[test]
    fn nothing_without_finds() {
        let f = frames(100, |_| {});
        assert!(run(&f, &[black(1, 50)]).is_empty());
    }

    /// Black blocks next to mid-fill finds, rare otherwise: a problem naming
    /// the mechanism and the texture; the columns counted.
    #[test]
    fn black_blocks_near_midfill_finds_are_a_problem() {
        let f = frames(3000, |r| {
            if r.get(Col::Frame) % 1000 == 500 {
                r.set(Col::TexMidfillFound, 1);
                r.set(Col::TexMidfillUploaded, 1);
            }
        });
        let e = vec![
            marked(1, 500, (5, 1, 1, 71)),
            black(2, 501),
            marked(3, 1500, (17, 0, 1, 71)),
            black(4, 1502),
            black(5, 2500),
            marked(6, 2000, (2, 1, 1, 71)),
        ];
        let v = run(&f, &e);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Problem);
        assert!(v[0].title.contains("2 of 3 black blocks"), "{}", v[0].title);
        assert!(v[0].cause.contains("mid-fill"));
        assert!(
            v[0].what.contains("3 counted by the fill hold"),
            "{}",
            v[0].what
        );
        assert_eq!(v[0].steps.len(), 2);
        assert!(v[0].steps[0].text.contains("slot 35842"));
    }

    /// Held by the switch: info, saying so.
    #[test]
    fn held_ones_are_info() {
        let f = frames(100, |r| {
            if r.get(Col::Frame) == 50 {
                r.set(Col::TexMidfillFound, 4);
                r.set(Col::TexMidfillHeld, 4);
            }
        });
        let v = run(&f, &[black(1, 20)]);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].cause.contains("MUD_FILL_HOLD_STREAMING"));
    }
}
