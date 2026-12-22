//! `tex_ram_release` (plan Phase G item 4, 2026-12-19): the RAM copies of
//! streamed GPU texture pages let go (`MUD_TEX_RAM_RELEASE`, `mudskipper_hle`'s
//! dstorage `release`), from its events (code [`EVENT_RELEASE`] every 10 s:
//! aux the brakes; p = [bytes let go now, pages let go | filled again << 32
//! since the start, filled again by our reads | by our looks << 32, level 3's
//! pages kept for want of a card copy | for our reads not done << 32 in the
//! stretch]; note = the line, which names where our reads that filled pages
//! again were asked).
//!
//! The form 2 thrashed in its drive (play-1797629203): 855 pages let go, 850
//! filled again, 843 by our copies and uploads, 53 MB saved at the most. The
//! pass mark: 1.5 GB or more let go, fewer than 5 fills a second, no brake.

use super::{Severity, Step, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::EventRec;

/// The event's code (the memory lane's reserved codes).
pub const EVENT_RELEASE: u16 = 149;
/// The pages' size (64 KiB).
const PAGE: u64 = 64 << 10;
/// Fills a second over the events' span from which it is a warning.
pub const WARN_FILLS_PER_S: f64 = 5.0;
/// Let go at the most from which it passes the RAM mark.
pub const PASS_BYTES: u64 = 1536 << 20;

fn mb(b: u64) -> u64 {
    b >> 20
}

/// The detector.
pub fn tex_ram_release(view: &View<'_>) -> Vec<Verdict> {
    let all: Vec<&EventRec> = view.events.iter().filter(|e| e.kind == EVENT_RELEASE).collect();
    let (Some(&first), Some(&last), Some(&peak)) = (all.first(), all.last(), all.iter().max_by_key(|e| e.p[0])) else {
        return Vec::new();
    };
    let [let_go, filled] = unpack_u32x2(last.p[1]);
    let [filled_before, _] = unpack_u32x2(first.p[1]);
    let [ours, looks] = unpack_u32x2(last.p[2]);
    let (uncopied, busy) = all.iter().fold((0, 0), |(u, b), e| {
        let [x, y] = unpack_u32x2(e.p[3]);
        (u + x, b + y)
    });
    let brakes = u64::from(last.aux & 0x7fff);
    let span_s = (last.us.saturating_sub(first.us) as f64 / 1e6).max(10.0);
    let per_s = filled.saturating_sub(filled_before) as f64 / span_s;
    let thrash = let_go > 0 && filled * 100 >= let_go * 50;
    let warn = per_s >= WARN_FILLS_PER_S || brakes > 0 || thrash;
    let severity = if warn { Severity::Warning } else { Severity::Info };
    let mark = if peak.p[0] >= PASS_BYTES && !warn { "passes" } else { "misses" };
    let mut v = Verdict::new(
        severity,
        format!(
            "texture RAM let go: {} MB at the most, {} MB at the end; {filled} of {let_go} pages filled again ({mark} the 1.5 GB mark)",
            mb(peak.p[0]),
            mb(last.p[0])
        ),
    );
    v.what = format!(
        "{} lines. Since the start {let_go} pages let go ({} MB), {filled} filled again ({per_s:.2} a second over the lines' span; \
         by our reads {ours}, by our looks {looks}), brakes {brakes}. Level 3's looks that kept a page for want of a card copy \
         {uncopied}, for our reads not done {busy}.",
        all.len(),
        mb(let_go * PAGE),
    );
    v.cause = if thrash {
        "pages let go are read again: the line's \"filled again by our reads at\" names where (re-uploads of copies the card let \
         go read title memory again)"
            .into()
    } else if per_s >= WARN_FILLS_PER_S || brakes > 0 {
        "fills come fast enough to cost frames (each a file read and decode, about 2-3 ms, on the thread that touched the page)".into()
    } else if peak.p[0] < PASS_BYTES {
        "few pages qualify: under a window, not guarded, or (level 3) no card copy made or our reads not done".into()
    } else {
        "pages whose card copy is made go, and stay gone".into()
    };
    v.confidence = 0.7;
    v.frames = (u64::from(peak.frame), u64::from(last.frame));
    v.us = (peak.us, last.us);
    v.events = vec![peak.id, last.id];
    v.steps.push(Step { us: peak.us, frame: u64::from(peak.frame), text: format!("{} MB let go", mb(peak.p[0])) });
    if warn {
        v.next.push(
            "serve the re-uploads the line names from the card copy (card-to-card) or keep those copies on the card; until then \
             MUD_TEX_RAM_RELEASE stays off"
                .into(),
        );
    }
    v.key = "memory:tex_ram_release".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::pack_u32x2;

    const MB: u64 = 1 << 20;

    #[allow(clippy::too_many_arguments)]
    fn line(id: u64, s: u32, now: u64, let_go: u64, filled: u64, ours: u64, brakes: u16, waits: (u64, u64)) -> EventRec {
        EventRec {
            id,
            us: u64::from(s) * 1_000_000,
            frame: s * 60,
            kind: EVENT_RELEASE,
            aux: brakes | 0x8000,
            text: 0,
            thread: 1,
            p: [now, pack_u32x2(let_go, filled), pack_u32x2(ours, 0), pack_u32x2(waits.0, waits.1)],
        }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_the_switch() {
        assert!(tex_ram_release(&view(&[])).is_empty());
    }

    #[test]
    fn many_gb_let_go_with_few_fills_pass() {
        let e = [line(1, 10, 500 * MB, 8_000, 0, 0, 0, (10, 5)), line(2, 310, 2048 * MB, 40_000, 300, 280, 0, (3, 2))];
        let v = tex_ram_release(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        assert!(v[0].title.contains("2048 MB at the most") && v[0].title.contains("passes"), "{}", v[0].title);
        assert!(v[0].what.contains("for want of a card copy 13, for our reads not done 7"), "{}", v[0].what);
    }

    #[test]
    fn the_form_2_thrash_warns() {
        let e = [line(1, 10, 0, 855, 850, 843, 2, (0, 0))];
        let v = tex_ram_release(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("misses"), "{}", v[0].title);
        assert!(v[0].cause.contains("read again"), "{}", v[0].cause);
    }
}
