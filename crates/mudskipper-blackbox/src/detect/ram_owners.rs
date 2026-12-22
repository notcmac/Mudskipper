//! The process's RAM by owner at its peak (lane ram-4b, 2026-12-18): the
//! goal's RAM (`ram_commit_less_card`) at its highest frame, split by the
//! `lane_ram_*` owners the `RAM by owner` line found (every 10 s), with what
//! none of them explains; and the streamed pages let go
//! (`MUD_TEX_RAM_RELEASE`) with their fills, and the trim (`MUD_RAM_TRIM`,
//! on by default since 2026-12-18: named only where the run had it off).
//! The stage's aim: at most 15 GB, never over 16.

use super::{Severity, Step, Verdict, View};
use crate::schema::{Col, FrameRec, flags};

/// The aim (bytes): 15 GB.
pub const AIM: u64 = 15 * (1 << 30);
/// The hard line (bytes): 16 GB.
pub const HARD: u64 = 16 * (1 << 30);
/// Fills a second past which the release thrashes.
pub const FILLS_A_SECOND: f64 = 5.0;

/// The owners told, with their names in the verdict.
///
/// (Rewrite Phase G, 2026-12-19: the card's memory the CPU maps
/// (`lane_ram_card_mapped`, resizable BAR) is not among them. The measure is
/// the private commit less the card's own memory in use (`ram_commit_less_card`
/// = commit − `vram_in_use`, the GPU crate's `blackbox::counters`), and that
/// memory lies in the card's own segment, so it is taken out already: in
/// play-1797722252 it was listed as 4.5 GB of RAM and the owners summed to
/// 25,978 MB against a measure of 20,398. It is told apart, as not RAM.)
const OWNERS: [(Col, &str); 9] = [
    (Col::RamTitleTexPool, "the title's texture pool window"),
    (Col::RamTitleOther, "the title's other memory"),
    (Col::RamMimalloc, "mimalloc (ours and the title's XMemAlloc)"),
    (Col::RamUnknown, "unknown (heaps of the title, runtimes, driver)"),
    (Col::RamBigBlocks, "Rust's big blocks"),
    (Col::RamD3d12Pc, "our D3D12 buffers in the PC's memory"),
    (Col::RamCommand, "command memory"),
    (Col::RamImages, "images"),
    (Col::RamStaging, "staging"),
];

fn game(f: &FrameRec) -> bool {
    f.get(Col::Flags) & (flags::LOADING | flags::GENERATED | flags::OUR_MENU) == 0 && f.get(Col::RamCommitLessCard) > 0
}

/// One verdict: the RAM peak by owner (a warning over 15 GB, an error over
/// 16), with the release's fills and the trim.
pub fn ram_by_owner(view: &View<'_>) -> Vec<Verdict> {
    let frames: Vec<&FrameRec> = view.frames.iter().filter(|f| game(f)).collect();
    let (Some(first), Some(last)) = (frames.first(), frames.last()) else { return Vec::new() };
    // The peak among frames whose owners were found (the line every 10 s).
    let told = |f: &&&FrameRec| OWNERS.iter().any(|(c, _)| f.get(*c) > 0);
    let Some(peak) = frames.iter().filter(told).max_by_key(|f| f.get(Col::RamCommitLessCard)).copied() else {
        return Vec::new();
    };
    let most = frames.iter().map(|f| f.get(Col::RamCommitLessCard)).max().unwrap_or(0);
    let gb = |b: u64| b as f64 / (1u64 << 30) as f64;
    let mb = |b: u64| b >> 20;
    let measure = peak.get(Col::RamCommitLessCard);
    let mut owners: Vec<(u64, &str)> = OWNERS.iter().map(|(c, n)| (peak.get(*c), *n)).filter(|(b, _)| *b > 0).collect();
    owners.sort_by_key(|o| std::cmp::Reverse(o.0));
    // (The owners are in the measure, so what they leave is the overlap or
    // the unnamed. The card's mapped memory is not: see [`OWNERS`].)
    let named: u64 = owners.iter().map(|o| o.0).sum();
    let card_mapped = peak.get(Col::RamCardMapped);
    let refills: u64 = frames.iter().map(|f| f.get(Col::RamTexRefills)).sum();
    let released_most = frames.iter().map(|f| f.get(Col::RamTexReleased)).max().unwrap_or(0);
    let trimmed: u64 = frames.iter().map(|f| f.get(Col::RamTrimmed)).sum();
    let secs = last.time_us().saturating_sub(first.time_us()) as f64 / 1e6;
    let fills_a_second = if secs > 0.0 { refills as f64 / secs } else { 0.0 };
    let severity = if most > HARD {
        Severity::Problem
    } else if most > AIM {
        Severity::Warning
    } else {
        Severity::Info
    };
    let top: Vec<String> = owners.iter().take(3).map(|(b, n)| format!("{n} {:.1} GB", gb(*b))).collect();
    let mut v = Verdict::new(severity, format!("RAM peak {:.1} GB (aim 15, hard 16): {}", gb(most), top.join(", ")));
    v.what = format!(
        "At the highest frame with owners told (frame {}, {:.1} GB): {}; their sum {} MB against the measure {} MB. Streamed \
         pages let go at most {} MB, {} filled again ({:.1} a second); the trim gave back {} MB.",
        peak.frame(),
        gb(measure),
        owners.iter().map(|(b, n)| format!("{n} {} MB", mb(*b))).collect::<Vec<_>>().join(", "),
        mb(named),
        mb(measure),
        mb(released_most),
        refills,
        fills_a_second,
        mb(trimmed),
    );
    if card_mapped > 0 {
        v.what.push_str(&format!(
            " The card's memory the CPU maps (resizable BAR) {} MB is not RAM: it lies in the card's own memory, which the \
             measure takes out already.",
            mb(card_mapped)
        ));
    }
    // (F2's pictures: a tool's memory, up to 1 GB of Rust's big blocks; the
    // log's `RAM by owner` line gives the measure less them.)
    if view.switch("MUD_REC_PICTURES").is_some_and(|s| s.trim() == "1") {
        v.what.push_str(
            " F2's pictures were on (MUD_REC_PICTURES=1): up to 1 GB of Rust's big blocks are the recording's \
             (MUD_REC_PICTURES_GB); read the log's RAM line \"less the recording's pictures\", or run memory A/Bs without them.",
        );
    }
    // (Lane ram-4c: the title's own level pool, first told against the
    // peak, and the arena we hold for it; its streaming batches a second.)
    let pool_first = frames.iter().map(|f| f.get(Col::RamTitlePoolUsed)).find(|&b| b > 0).unwrap_or(0);
    let pool_peak = peak.get(Col::RamTitlePoolUsed);
    let arena_peak = peak.get(Col::RamArenaCommitted);
    let batches: u64 = frames.iter().map(|f| f.get(Col::RamTitleBatches)).sum();
    let measure_first = frames.iter().find(|f| told(f)).map_or(measure, |f| f.get(Col::RamCommitLessCard));
    let grew = measure.saturating_sub(measure_first);
    let title_grew = pool_peak.saturating_sub(pool_first);
    let title_led = pool_first > 0 && grew >= 256 << 20 && title_grew * 2 >= grew;
    if pool_peak > 0 {
        v.what.push_str(&format!(
            " The title's texture level pool (its own counter) {} MB first, {} MB at the peak; the arena held for it {} MB ({} MB \
             over the title's count); the title's streaming batches {:.1} a second.",
            mb(pool_first),
            mb(pool_peak),
            mb(arena_peak),
            mb(arena_peak.saturating_sub(pool_peak)),
            if secs > 0.0 { batches as f64 / secs } else { 0.0 },
        ));
    }
    v.cause = match owners.first() {
        _ if severity != Severity::Info && title_led => format!(
            "the title streamed more: its own texture level pool grew {} MB of the RAM's {} MB rise (its detail, not a leak of ours; \
             the arena, the card's copies and the windows follow it)",
            mb(title_grew),
            mb(grew)
        ),
        Some((_, n)) if severity != Severity::Info => format!("the largest owner at the peak: {n}"),
        _ => "within the aim".into(),
    };
    v.confidence = 0.8;
    v.frames = (first.frame(), last.frame());
    v.us = (first.time_us(), last.time_us());
    v.steps.push(Step { us: peak.time_us(), frame: peak.frame(), text: format!("RAM {:.2} GB", gb(measure)) });
    if fills_a_second > FILLS_A_SECOND {
        v.next.push(format!(
            "The release thrashes ({fills_a_second:.1} fills a second): read the release's line for who touched the pages; MUD_TEX_RAM_RELEASE=2 keeps a page filled once"
        ));
    }
    if severity != Severity::Info {
        let release = view.switch("MUD_TEX_RAM_RELEASE").is_some_and(|s| s.trim() == "2");
        // (`MUD_RAM_TRIM` is on by default since 2026-12-18: named only
        // where the run had it off.)
        let trim_off = view.default_on_was_off("MUD_RAM_TRIM", "ram_trim");
        if !release {
            v.next.push("Try MUD_TEX_RAM_RELEASE=2 (the texture pool's RAM copies of pages on the card let go, at most one fill a page)".into());
        }
        if trim_off {
            v.next.push(
                "MUD_RAM_TRIM was OFF in this run: remove it (on by default since 2026-12-18; Rust's big blocks not kept for reuse)".into(),
            );
        }
    }
    v.key = "memory:ram_by_owner".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::schema::EventRec;

    fn view<'a>(f: &'a [FrameRec], e: &'a [EventRec]) -> View<'a> {
        View { frames: f, events: e, history: &[], source: Source::None, online: false }
    }

    const GB: u64 = 1 << 30;

    fn frames(n: u64, ram: u64) -> Vec<FrameRec> {
        (0..n)
            .map(|i| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, i);
                f.set(Col::TimeUs, i * 100_000);
                f.set(Col::FrameUs, 100_000);
                f.set(Col::RamCommitLessCard, ram);
                if i % 10 == 0 {
                    f.set(Col::RamTitleTexPool, 4 * GB);
                    f.set(Col::RamMimalloc, 2 * GB);
                    f.set(Col::RamUnknown, 3 * GB);
                }
                f
            })
            .collect()
    }

    #[test]
    fn nothing_without_the_columns() {
        assert!(ram_by_owner(&view(&frames(10, 0), &[])).is_empty());
        let mut f = frames(10, 14 * GB);
        for x in &mut f {
            x.set(Col::RamTitleTexPool, 0);
            x.set(Col::RamMimalloc, 0);
            x.set(Col::RamUnknown, 0);
        }
        assert!(ram_by_owner(&view(&f, &[])).is_empty(), "no owners told: older sessions");
    }

    #[test]
    fn over_the_aim_names_the_largest_owners_and_the_switches() {
        let mut f = frames(100, 15 * GB + (512 << 20));
        f[50].set(Col::RamTexRefills, 20);
        let v = ram_by_owner(&view(&f, &[]));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Warning));
        assert!(v[0].title.contains("15.5 GB") && v[0].title.starts_with("RAM peak"), "{}", v[0].title);
        assert!(v[0].title.contains("texture pool window 4.0 GB, unknown"), "{}", v[0].title);
        assert!(v[0].what.contains("20 filled again"), "{}", v[0].what);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_TEX_RAM_RELEASE=2")));
        // (`MUD_RAM_TRIM` on by default since 2026-12-18: not suggested.)
        assert!(!v[0].next.iter().any(|n| n.contains("MUD_RAM_TRIM")), "{:?}", v[0].next);
    }

    #[test]
    fn under_the_aim_is_info_and_over_the_hard_line_an_error() {
        assert_eq!(ram_by_owner(&view(&frames(20, 14 * GB), &[]))[0].severity, Severity::Info);
        assert_eq!(ram_by_owner(&view(&frames(20, 17 * GB), &[]))[0].severity, Severity::Problem);
    }

    #[test]
    fn a_rise_the_titles_pool_leads_is_named_the_titles() {
        let mut f = frames(100, 14 * GB);
        for (i, x) in f.iter_mut().enumerate() {
            x.set(Col::RamTitlePoolUsed, if i < 50 { 3 * GB } else { 4 * GB });
            x.set(Col::RamArenaCommitted, if i < 50 { 3 * GB + (600 << 20) } else { 4 * GB + (600 << 20) });
            if i >= 50 {
                x.set(Col::RamCommitLessCard, 15 * GB + (512 << 20));
            }
        }
        let v = ram_by_owner(&view(&f, &[]));
        assert!(v[0].cause.starts_with("the title streamed more"), "{}", v[0].cause);
        assert!(v[0].what.contains("3072 MB first, 4096 MB at the peak") && v[0].what.contains("(600 MB over"), "{}", v[0].what);
    }

    /// Phase G: the card's mapped memory is in the card's own memory, which
    /// the measure takes out; it is not summed as RAM nor named as an owner.
    #[test]
    fn the_cards_mapped_memory_is_not_ram() {
        let mut f = frames(100, 15 * GB + (512 << 20));
        for x in &mut f {
            if x.get(Col::RamTitleTexPool) > 0 {
                x.set(Col::RamCardMapped, 4466 << 20);
            }
        }
        let v = ram_by_owner(&view(&f, &[]));
        assert!(!v[0].title.contains("CPU maps"), "{}", v[0].title);
        assert!(v[0].what.contains("their sum 9216 MB against the measure 15872 MB"), "{}", v[0].what);
        assert!(v[0].what.contains("resizable BAR) 4466 MB is not RAM"), "{}", v[0].what);
    }

    #[test]
    fn thrashing_fills_are_named() {
        let mut f = frames(100, 14 * GB);
        f[5].set(Col::RamTexRefills, 100);
        let v = ram_by_owner(&view(&f, &[]));
        assert!(v[0].next.iter().any(|n| n.contains("thrashes")), "{:?}", v[0].next);
    }
}
