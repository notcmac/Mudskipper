//! The settings menu's Performance page (`larp_hle`'s `settings::perftab`),
//! after Mudskipper's Performance tab (`mudskipper-gpu` `overlay/ui.rs`,
//! GPL-3.0-or-later): what this engine measures, in sections of labelled
//! values. The frames (`super::perf`'s figures, kept while the page asks
//! for them: [`sections`]), the frame's steps as the recording counts them
//! (the card's time, the submitting thread's, the draws), the hardware and
//! the CPU's load, video memory and RAM (with the layer's pools,
//! `crate::hostmem`), the pipelines and the shader cache, and the card's
//! time by what ran (`crate::cardzones`, with `LARP_CARD_TIMES` set; its
//! last report). Mudskipper's texture queue has no counterpart here: this
//! engine streams no textures through a queue of its own.
//!
//! Nothing here runs unless the page is drawn; drawing it asks the frames'
//! figures to be kept for a few seconds ([`super::perf::keep_sampling`]).

use std::sync::Mutex;
use std::time::Instant;

use larp_core::i18n::{format, text};

/// A labelled value of the page.
#[derive(Clone, Debug, PartialEq)]
pub struct Stat {
    pub label: String,
    pub value: String,
    /// Past where it is worth a look (a long frame, memory over budget).
    pub warn: bool,
}

/// A section of the page: its title and what it is about (message keys),
/// and its values.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub title: &'static str,
    pub about: &'static str,
    pub stats: Vec<Stat>,
}

/// The section keys, in the page's order.
pub const SECTIONS: [(&str, &str); 6] = [
    ("look.section.perf_frames", "look.perf.about.frames"),
    ("look.section.perf_steps", "look.perf.about.steps"),
    ("look.section.perf_hardware", "look.perf.about.hardware"),
    ("look.section.perf_memory", "look.perf.about.memory"),
    ("look.section.perf_pipelines", "look.perf.about.pipelines"),
    ("look.section.perf_costs", "look.perf.about.costs"),
];

/// A frame this long or longer (ms) is marked: under 30 frames a second.
const SLOW_MS: f32 = 1000.0 / 30.0;
/// The layer's pools shown by name, the largest first.
const POOLS_SHOWN: usize = 4;

fn stat(label: impl Into<String>, value: impl Into<String>, warn: bool) -> Stat {
    Stat { label: label.into(), value: value.into(), warn }
}

fn gb(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1u32 << 30)
}

/// A size: GB with a decimal from 1 GB on, else MB.
fn size(bytes: u64) -> String {
    if bytes >= 1 << 30 { format!("{:.1} GB", gb(bytes)) } else { format!("{} MB", bytes >> 20) }
}

/// The page as it stands now. Asks for the frames' figures to be kept for
/// the next few seconds.
pub fn sections() -> Vec<Section> {
    super::perf::keep_sampling();
    let figures = super::perf::figures();
    let mut out: Vec<Section> = SECTIONS.iter().map(|&(title, about)| Section { title, about, stats: Vec::new() }).collect();
    out[0].stats = frames(figures.as_ref(), super::record::seconds());
    out[1].stats = steps(figures.as_ref(), super::perf::card_second());
    out[2].stats = hardware(cpu_load());
    out[3].stats = memory();
    out[4].stats = pipelines(crate::pipeline::host_counts(), crate::shader_cache::counts());
    out[5].stats = costs(crate::cardzones::times(), crate::cardzones::last_costs().as_ref());
    out
}

/// The frames: the last second's rate and time, the rate presented with
/// frame generation, the last minute's lows, the graph's frames, the
/// recording.
fn frames(f: Option<&super::perf::Figures>, recording: Option<u64>) -> Vec<Stat> {
    let mut stats = Vec::new();
    match f {
        Some(f) => {
            stats.push(stat(text("perfpage.rate"), format!("{:.0} fps · {:.1} ms", f.fps, f.frame_ms), f.frame_ms >= SLOW_MS));
            if let Some(shown) = f.shown_fps {
                stats.push(stat(text("perfpage.presented"), format!("{shown:.0} fps"), false));
            }
            for (i, key) in ["perf.1pct_low", "perf.01pct_low", "perf.longest"].into_iter().enumerate() {
                match f.lows {
                    Some(lows) => stats.push(stat(text(key), super::perf::rate_and_time(lows[i]).trim(), lows[i] >= SLOW_MS)),
                    None => stats.push(stat(text(key), "-", false)),
                }
            }
            let (n, [short, middle, long]) = f.history;
            stats.push(stat(format("perfpage.history", &[&n]), format!("{short:.1} / {middle:.1} / {long:.1} ms"), long >= SLOW_MS));
        }
        None => stats.push(stat(text("perfpage.no_frames"), "-", false)),
    }
    let rec = match recording {
        // The one overlay look's mark (2026-12-07, plan UI-8b).
        Some(s) => mudskipper_menu::hud::rec_text(s),
        None => text("menu.choice.off").to_owned(),
    };
    stats.push(stat(text("perfpage.recording"), rec, false));
    stats
}

/// The frame's steps: the card's time and busy share, the submitting
/// thread's, the draws; what makes the picture.
fn steps(f: Option<&super::perf::Figures>, card: Option<(f32, f32)>) -> Vec<Stat> {
    let mut stats = Vec::new();
    if let Some((busy, copied)) = card {
        stats.push(stat(text("perfpage.card_busy"), format!("{busy:.0}% · {copied:.0} MB/frame"), busy >= 95.0));
    }
    if let Some(f) = f {
        stats.push(stat(text("perfpage.card_ms"), format!("{:.1} ms", f.card_ms), f.card_ms >= SLOW_MS));
        stats.push(stat(text("perfpage.submit_ms"), format!("{:.1} ms", f.submit_ms), f.submit_ms >= SLOW_MS));
        stats.push(stat(text("perfpage.draws"), format!("{:.0}", f.draws), false));
    }
    let size = super::specs::output_size().map_or_else(|| "-".to_owned(), |[w, h]| format!("{w} × {h}"));
    let upscaler = match crate::dlss::upscaler() {
        crate::dlss::DLSS => "DLSS",
        crate::dlss::FSR => "FSR",
        _ => text("perfpage.upscaler_own"),
    };
    stats.push(stat(text("perfpage.output"), format!("{size} · {upscaler}"), false));
    // (Any frame generation that makes frames, Streamline's DLSS-G and XeSS's among it: MiniXS
    // c057e8c, 2026-12-11; ours only before.)
    let generation = if super::perf::generation().0 > 1 {
        super::specs::generation_text()
    } else {
        text("menu.choice.off").to_owned()
    };
    stats.push(stat(text("perfpage.generation"), generation, false));
    stats
}

/// The whole PC's CPU load (%) since the page's last drawing, at least a
/// third of a second before; none at the first.
fn cpu_load() -> Option<f64> {
    static LAST: Mutex<Option<([u64; 3], Instant, Option<f64>)>> = Mutex::new(None);
    let now = super::record::cpu_times()?;
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let load = match *last {
        Some((_, at, shown)) if at.elapsed().as_secs_f32() < 0.33 => return shown,
        Some((before, _, _)) => busy_share(before, now),
        None => None,
    };
    *last = Some((now, Instant::now(), load));
    load
}

/// The busy share (%) between two readings of the system's idle, kernel
/// (with idle) and user times.
fn busy_share(before: [u64; 3], after: [u64; 3]) -> Option<f64> {
    let [idle, kernel, user] = [0, 1, 2].map(|i| after[i].saturating_sub(before[i]));
    let all = kernel + user;
    (all > 0).then(|| 100.0 * all.saturating_sub(idle) as f64 / all as f64)
}

/// The hardware: the CPU's load and name, the card and its driver.
fn hardware(load: Option<f64>) -> Vec<Stat> {
    let mut stats = vec![stat(
        text("perfpage.cpu_load"),
        load.map_or_else(|| "-".to_owned(), |l| format!("{l:.0}%")),
        load.is_some_and(|l| l >= 95.0),
    )];
    if let Some(i) = super::specs::info() {
        stats.push(stat("CPU", i.cpu.clone(), false));
        stats.push(stat(text("perfpage.gpu"), super::specs::short_gpu(&i.gpu), false));
        stats.push(stat(text("perfpage.driver"), i.driver.clone(), false));
    }
    stats
}

/// Video memory (in use, the layer's target, the budget; shared memory once
/// used; the largest of the layer's pools) and RAM (this process's, and the
/// PC's in use).
fn memory() -> Vec<Stat> {
    let mut stats = Vec::new();
    if let Some(g) = crate::host::host().and_then(|h| h.video_memory_groups()) {
        let target = crate::cardmem::figures().map_or(g[0][0], |f| f.target());
        stats.push(stat(
            text("perfpage.vram"),
            format!("{:.1} / {:.1} / {:.1} GB", gb(g[0][1]), gb(target), gb(g[0][0])),
            g[0][1] > g[0][0],
        ));
        if g[1][1] >= 1 << 29 {
            stats.push(stat(text("perfpage.shared"), format!("{:.1} / {:.1} GB", gb(g[1][1]), gb(g[1][0])), g[1][1] > g[1][0]));
        }
        let pools = crate::hostmem::now().largest(crate::hostmem::Place::Card);
        for (pool, bytes) in pools.into_iter().take(POOLS_SHOWN) {
            stats.push(stat(format!("  {}", pool.name()), size(bytes), false));
        }
    }
    stats.push(stat(text("perfpage.process_ram"), format!("{:.1} GB", gb(crate::host::private_resident())), false));
    let (total, used) = super::specs::ram_now();
    if total > 0 {
        stats.push(stat(text("perfpage.system_ram"), format!("{:.1} / {:.1} GB", gb(used), gb(total)), used * 10 >= total * 9));
    }
    stats
}

/// The host pipelines (made, loaded; being made, queued) and the shader
/// cache (found, translated).
fn pipelines([made, loaded, making, waiting]: [u64; 4], (hits, misses): (u64, u64)) -> Vec<Stat> {
    vec![
        stat(text("perfpage.pipelines"), format!("{made} / {loaded}"), false),
        stat(text("perfpage.making"), format!("{making} / {}", waiting.saturating_sub(making)), waiting > 0),
        stat(text("perfpage.shader_cache"), format!("{hits} / {misses}"), false),
    ]
}

/// The card's time by what ran, from its last report: each queue's time a
/// frame, then the heaviest kinds of work (programs, pipelines' draws, the
/// layer's own work) with their ms and stretches a frame. With the sums off,
/// a row that says how to have them.
fn costs(on: bool, last: Option<&crate::cardzones::Costs>) -> Vec<Stat> {
    if !on {
        return vec![stat(text("perfpage.costs_off"), "LARP_CARD_TIMES=1", false)];
    }
    let Some(c) = last else {
        return vec![stat(text("perfpage.costs_wait"), "-", false)];
    };
    let mut stats = vec![
        stat(text("perfpage.costs_over"), format("perfpage.costs_frames", &[&format!("{:.0}", c.frames)]), false),
        stat(text("perfpage.queue_graphics"), format!("{:.2} ms", c.queues[0]), false),
        stat(text("perfpage.queue_compute"), format!("{:.2} ms", c.queues[1]), false),
    ];
    stats.extend(c.heaviest.iter().map(|(name, ms, n)| stat(name.clone(), format!("{ms:.2} ms · {n:.1}×"), false)));
    stats
}

#[cfg(test)]
mod tests {
    use super::*;

    fn figures() -> super::super::perf::Figures {
        super::super::perf::Figures {
            fps: 60.0,
            frame_ms: 16.7,
            shown_fps: Some(120.0),
            lows: Some([40.0, 50.0, 60.0]),
            history: (120, [15.0, 16.6, 50.0]),
            card_ms: 12.0,
            submit_ms: 5.5,
            draws: 4200.0,
        }
    }

    #[test]
    fn the_frames_rows_mark_slow_frames() {
        let stats = frames(Some(&figures()), Some(83));
        assert_eq!(stats[0].value, "60 fps · 16.7 ms");
        assert!(!stats[0].warn);
        assert_eq!(stats[1].value, "120 fps");
        // The lows: as rate and time, slow ones marked.
        assert!(stats[2].value.starts_with("25 fps"), "{}", stats[2].value);
        assert!(stats[2..5].iter().all(|s| s.warn));
        assert_eq!(stats[5].value, "15.0 / 16.6 / 50.0 ms");
        assert_eq!(stats.last().unwrap().value, "REC 01:23");
        // Nothing timed yet: one row says so.
        assert_eq!(frames(None, None).len(), 2);
    }

    #[test]
    fn the_cpu_load_is_the_busy_share_between_readings() {
        assert_eq!(busy_share([100, 300, 100], [150, 400, 200]), Some(75.0));
        assert_eq!(busy_share([1, 1, 1], [1, 1, 1]), None);
    }

    #[test]
    fn pipelines_count_being_made_apart_from_queued() {
        let stats = pipelines([10, 20, 2, 5], (7, 3));
        assert_eq!(stats[0].value, "10 / 20");
        assert_eq!(stats[1].value, "2 / 3");
        assert!(stats[1].warn);
        assert_eq!(stats[2].value, "7 / 3");
        assert!(!pipelines([1, 1, 0, 0], (0, 0))[1].warn);
    }

    #[test]
    fn the_costs_say_how_to_have_them_or_list_the_heaviest() {
        let off = costs(false, None);
        assert_eq!(off.len(), 1);
        assert_eq!(off[0].value, "LARP_CARD_TIMES=1");
        assert_eq!(costs(true, None)[0].value, "-");
        let c = crate::cardzones::Costs {
            frames: 300.0,
            queues: [14.0, 2.5],
            heaviest: vec![("ps 0123abcd".to_owned(), 3.456, 2.0)],
        };
        let rows = costs(true, Some(&c));
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[1].value, "14.00 ms");
        assert_eq!(rows[3], stat("ps 0123abcd", "3.46 ms · 2.0×", false));
    }

    #[test]
    fn sizes_read_in_mb_then_gb() {
        assert_eq!(size(300 << 20), "300 MB");
        assert_eq!(size(3 << 30), "3.0 GB");
    }

    #[test]
    fn every_section_has_its_title_and_about() {
        for (title, about) in SECTIONS {
            assert!(larp_core::i18n::lookup(title).is_some(), "{title}");
            assert!(larp_core::i18n::lookup(about).is_some(), "{about}");
        }
    }
}
