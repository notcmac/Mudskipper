//! `windows_waste` (lane mem-4a6, 2026-12-19): the windows' memory that
//! holds nothing a frame reads, at the peak of VRAM in use, and what
//! `MUD_WINDOW_RECYCLE` and `MUD_WINDOW_PACK` took off it.
//!
//! - **Held for nothing** (warning from [`WORTH`]): windows let go waiting
//!   out their quarantine (`lane_mem_win_quarantine_bytes`) plus the blocks
//!   of card sides' and windows' slack (`lane_mem_vram_buffer_block_slack`)
//!   at the peak. In drive 7 of 2026-12-19 up to 1.2 GB waited in
//!   quarantine and the blocks of windows held 424 MB of slack.
//! - **Saved** (info, with either switch on): the bytes the quarantine would
//!   still hold at the peak but for the recycling
//!   (`lane_mem_win_saved_bytes`), the bytes recycled and packed over the
//!   session, the most blocks emptied at once.

use super::{Severity, Step, Verdict, View};
use crate::schema::{Col, FrameRec, flags};

/// Bytes held for nothing at the peak from which it is a warning.
pub const WORTH: u64 = 384 << 20;

fn game(f: &FrameRec) -> bool {
    f.get(Col::Flags) & (flags::LOADING | flags::GENERATED | flags::OUR_MENU) == 0 && f.get(Col::VramInUse) > 0
}

fn mb(b: u64) -> u64 {
    b >> 20
}

/// The detector.
pub fn windows_waste(view: &View<'_>) -> Vec<Verdict> {
    let mut out = Vec::new();
    let frames: Vec<&FrameRec> = view.frames.iter().filter(|f| game(f)).collect();
    let Some(peak) = frames.iter().max_by_key(|f| f.get(Col::VramInUse)).copied() else { return out };
    let (Some(first), Some(last)) = (frames.first(), frames.last()) else { return out };
    let quarantine = peak.get(Col::MemWinQuarantineBytes);
    let slack = peak.get(Col::MemVramBufferBlockSlack);
    let saved = peak.get(Col::MemWinSavedBytes);
    let sum = |c: Col| frames.iter().map(|f| f.get(c)).sum::<u64>();
    let (recycled_bytes, packed_bytes) = (sum(Col::MemWinRecycledBytes), sum(Col::MemWinPackedBytes));
    let packing = frames.iter().map(|f| f.get(Col::MemWinBlocksPacking)).max().unwrap_or(0);
    let held = quarantine + slack;
    if held >= WORTH {
        let mut v = Verdict::new(
            Severity::Warning,
            format!(
                "windows' memory held for nothing at the peak: {:.2} GB (quarantine {} MB, buffer blocks' slack {} MB)",
                held as f64 / f64::from(1 << 30),
                mb(quarantine),
                mb(slack)
            ),
        );
        v.what = format!(
            "At frame {} ({} MB in use, windows {} MB): {} MB of windows let go waited out their quarantine with their memory, and the \
             blocks of card sides and windows held {} MB no buffer holds.",
            peak.frame(),
            mb(peak.get(Col::VramInUse)),
            mb(peak.get(Col::VramOwnWindows)),
            mb(quarantine),
            mb(slack)
        );
        v.cause = "windows let go (over pages the title unmapped, idle, packed) keep their memory 15 s (MUD_WINDOWS_QUARANTINE_S) while \
                   new ones are made beside them; new windows take a buffer made ahead before a hole of a block"
            .into();
        v.confidence = 0.8;
        v.frames = (peak.frame(), peak.frame());
        v.us = (peak.time_us(), peak.time_us());
        if switch_off(view.switch("MUD_WINDOW_RECYCLE").as_deref()) && quarantine >= 128 << 20 {
            v.next.push("MUD_WINDOW_RECYCLE on (the default since 2026-12-20; it was set off): new windows take the quarantined windows' buffers (their addresses stay mapped)".into());
        }
        if switch_off(view.switch("MUD_WINDOW_PACK").as_deref()) && slack >= 128 << 20 {
            v.next.push("MUD_WINDOW_PACK on (the default since 2026-12-20; it was set off): new windows fill the blocks' holes first; sparse blocks of windows are emptied".into());
        }
        v.key = "windows_held_for_nothing".into();
        out.push(v);
    }
    if recycled_bytes + packed_bytes > 0 || packing > 0 {
        let mut v = Verdict::new(
            Severity::Info,
            format!("windows' waste taken off: {} MB at the peak by the recycling; {} MB of windows packed", mb(saved), mb(packed_bytes)),
        );
        v.what = format!(
            "MUD_WINDOW_RECYCLE: {} MB of windows took a quarantined window's buffer, {} MB the quarantine would have held at the \
             peak (frame {}); MUD_WINDOW_PACK: {} MB of windows moved out of sparse blocks, up to {packing} blocks emptied at once; \
             slack at the peak {} MB (the VRAM-by-owner line counts the windows and those placed in a hole first).",
            mb(recycled_bytes),
            mb(saved),
            peak.frame(),
            mb(packed_bytes),
            mb(slack)
        );
        v.cause = "lane mem-4a6's switches".into();
        v.confidence = 1.0;
        v.frames = (first.frame(), last.frame());
        v.us = (first.time_us(), last.time_us());
        v.steps.push(Step {
            us: peak.time_us(),
            frame: peak.frame(),
            text: format!("peak: quarantine {} MB, saved {} MB, slack {} MB", mb(quarantine), mb(saved), mb(slack)),
        });
        v.key = "windows_waste_saved".into();
        out.push(v);
    }
    out
}

/// Whether a switch on by default since 2026-12-20 (`MUD_WINDOW_RECYCLE`,
/// `MUD_WINDOW_PACK`) was set off: `0`, `off`, `false`, `no` or empty. Unset is on.
fn switch_off(value: Option<&str>) -> bool {
    value.is_some_and(|s| matches!(s.trim().to_ascii_lowercase().as_str(), "" | "0" | "off" | "false" | "no"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;

    const MB: u64 = 1 << 20;

    /// Frames of (in use, quarantine, slack, saved, recycled a frame).
    fn frames(rows: &[(u64, u64, u64, u64, u64)]) -> Vec<FrameRec> {
        rows.iter()
            .enumerate()
            .map(|(i, &(in_use, q, slack, saved, rec))| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, i as u64 + 1);
                f.set(Col::TimeUs, (i as u64 + 1) * 16_000);
                f.set(Col::FrameUs, 16_000);
                f.set(Col::VramInUse, in_use);
                f.set(Col::MemWinQuarantineBytes, q);
                f.set(Col::MemVramBufferBlockSlack, slack);
                f.set(Col::MemWinSavedBytes, saved);
                f.set(Col::MemWinRecycledBytes, rec * 4 * MB);
                f
            })
            .collect()
    }

    fn run(f: &[FrameRec]) -> Vec<Verdict> {
        windows_waste(&View { frames: f, events: &[], history: &[], source: Source::None, online: false })
    }

    #[test]
    fn held_for_nothing_is_read_at_the_peak() {
        let v = run(&frames(&[(10_000 * MB, 900 * MB, 0, 0, 0), (14_000 * MB, 300 * MB, 200 * MB, 0, 0)]));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("quarantine 300 MB, buffer blocks' slack 200 MB"), "{}", v[0].title);
        assert_eq!(v[0].frames, (2, 2));
    }

    #[test]
    fn little_held_and_nothing_recycled_says_nothing() {
        assert!(run(&frames(&[(14_000 * MB, 100 * MB, 100 * MB, 0, 0)])).is_empty());
    }

    #[test]
    fn the_saving_is_told_when_the_switches_worked() {
        let v = run(&frames(&[(12_000 * MB, 100 * MB, 64 * MB, 500 * MB, 3), (11_000 * MB, 0, 0, 0, 2)]));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("500 MB at the peak"), "{}", v[0].title);
        assert!(v[0].what.contains("RECYCLE: 20 MB"), "{}", v[0].what);
    }
}
