//! Lane r-title (2026-12-22): verdicts on four title guards ported from
//! larp-more-better v0.8.1 (GPL-3.0).
//!
//! - `hair_tile_shadows` (489), from event 603: the hair patch placed, left
//!   out (bytes differ) or not asked.
//! - `job_pool` (490), from event 604: the parallel-for batch pool's count
//!   given and made, its peak in use, frames with every context taken
//!   (Warning: the next batch then traps at title+0x8F67E7).
//! - `record_pools` (491), from event 605: the record pools grown at boot.
//! - `pool_full` (492), from event 606: takes of a full pool that came back
//!   empty instead of trapping (each a crash kept away).
//! - `title_capacities` (493), from event 607: the write-combined heap and
//!   alias pool sizes given to the title (bit 64: the heap alone,
//!   `MUD_TITLE_CAPACITY=heap`, swarm 6 D10).

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{EventKind, EventRec};

fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

/// `hair_tile_shadows` (489).
pub fn hair_tile_shadows(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::HairTileShadows).collect();
    let Some(last) = events.last() else {
        return Vec::new();
    };
    let (severity, words) = match last.p[0] {
        0 => (
            Severity::Info,
            "off (not asked: MUD_HAIR_TILE_SHADOWS=1 places it)",
        ),
        1 => (Severity::Info, "placed"),
        2 => (
            Severity::Warning,
            "asked but left out: the title's bytes differ",
        ),
        _ => (
            Severity::Warning,
            "asked but left out: the code could not be written",
        ),
    };
    let mut v = Verdict::new(
        severity,
        format!(
            "Hair tile shadows (title+{:#x}, {} bytes compared, {} written): {words}",
            last.p[1], last.p[2], last.p[3]
        ),
    );
    v.what = "A title patch: hair gets its box in the sun's tiled shadows whatever rt_local_shadows is, so the four hair shadow \
              programs run on its tiles. A look change away from the console's picture, off until a picture pair is approved."
        .into();
    v.cause = match last.p[0] {
        1 => {
            "placed: hair lit from behind or beside should no longer glow through its volume".into()
        }
        2 | 3 => "another build of the title, or the page refused the write".into(),
        _ => "off by default".into(),
    };
    if last.p[0] == 1 {
        v.next.push("compare a window picture with the sun behind the character's head, on and off; watch for a first-use compile hitch".into());
    }
    v.confidence = 0.9;
    cite(&mut v, &events);
    v.key = "title:hair_tile_shadows".into();
    vec![v]
}

/// `job_pool` (490).
pub fn job_pool(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::JobPool).collect();
    let Some(last) = events.last() else {
        return Vec::new();
    };
    let [given, made] = unpack_u32x2(last.p[0]);
    let [peak, full] = unpack_u32x2(last.p[2]);
    let (state, scale) = (last.p[3] & 0xFF, last.p[3] >> 8);
    let state_words = match state {
        1 => format!("scaled x{scale}"),
        2 => "left out (bytes differ or no table)".to_owned(),
        3 => "off (the title's count)".to_owned(),
        _ => "failed to place".to_owned(),
    };
    let mut v = Verdict::new(
        if full > 0 {
            Severity::Warning
        } else {
            Severity::Info
        },
        format!(
            "Job batch pool (MUD_JOBPOOL_SCALE): {state_words}; the title's config gives {given} contexts, made with {made}; peak {peak} in use, \
             {full} frames with every context taken"
        ),
    );
    v.what = "The frame task graph's parallel-for batch contexts: when every one is taken, the next batch traps (int3 at \
              title+0x8F67E7). The pool is made larger at boot (4x by default)."
        .into();
    v.cause = if full > 0 {
        "the pool ran full: the job workers were short of the processor while batches kept starting"
            .into()
    } else if made > 0 && peak > 0 {
        format!(
            "headroom: the peak used {:.0} % of the pool",
            100.0 * peak as f64 / made.max(1) as f64
        )
    } else {
        "the pool's numbers were not read (not made yet, or another build)".into()
    };
    if full > 0 {
        v.next.push(
            "raise MUD_JOBPOOL_SCALE (8), and look at the title's job workers' priority".into(),
        );
    }
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "title:job_pool".into();
    vec![v]
}

/// `record_pools` (491).
pub fn record_pools(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RecordPools).collect();
    let Some(last) = events.last() else {
        return Vec::new();
    };
    let bits = last.p[0];
    let [r48_old, r48_new] = unpack_u32x2(last.p[1]);
    let [r32_old, r32_new] = unpack_u32x2(last.p[2]);
    let [r3_old, r3_new, r4_old, r4_new] = unpack_u16x4(last.p[3]);
    let placed = bits & 1 != 0;
    let words = if bits & 32 != 0 {
        "off (MUD_RECORD_POOL=0)".to_owned()
    } else if bits & 16 != 0 {
        "left out: the title's bytes differ (or no table)".to_owned()
    } else if bits & 64 != 0 {
        "left out: a detour could not be placed (all taken back)".to_owned()
    } else if bits & 128 != 0 {
        "placed, but the grown slabs could not be allocated: the title's sizes".to_owned()
    } else if placed && bits & 2 == 0 {
        "placed; the slabs not made yet".to_owned()
    } else {
        format!(
            "placed: 48-byte render records {r48_old} -> {r48_new}, 32-byte GPU records {r32_old} -> {r32_new}; slabs R3 {r3_old} -> {r3_new} MiB, \
             R4 {r4_old} -> {r4_new} MiB"
        )
    };
    let failed = bits & (16 | 64 | 128) != 0;
    let mut v = Verdict::new(
        if failed {
            Severity::Warning
        } else {
            Severity::Info
        },
        format!("Record pools (MUD_RECORD_POOL): {words}"),
    );
    v.what = "The title's 48-byte render record pool and 32-byte GPU record pool, grown at boot to 40,000 records: emptied in a \
              dense scene, the title writes through a null pointer."
        .into();
    v.cause = if failed {
        "another build, no room near the image, or not enough memory for the grown slabs".into()
    } else {
        "headroom for dense scenes".into()
    };
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "title:record_pools".into();
    vec![v]
}

/// `pool_full` (492).
pub fn pool_full(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::PoolFull).collect();
    let Some(last) = events.last() else {
        return Vec::new();
    };
    let [_, total] = unpack_u32x2(last.p[1]);
    let [full, unbacked] = unpack_u32x2(last.p[2]);
    let [count, in_use] = unpack_u32x2(last.p[3]);
    let words = match last.p[0] {
        1 => "placed, empty takes counted",
        2 => "the trap turned, empty takes NOT counted",
        3 => "left out: the title's bytes differ (a full pool still traps)",
        _ => "off (MUD_POOL_FULL_RETURN=0: a full pool still traps)",
    };
    let mut v = Verdict::new(
        if total > 0 || last.p[0] == 3 {
            Severity::Warning
        } else {
            Severity::Info
        },
        format!(
            "Pool-full guard (MUD_POOL_FULL_RETURN): {words}; {total} takes came back empty instead of trapping ({full} of a full pool, \
             {unbacked} of one never made; the last: {in_use} in use of {count})"
        ),
    );
    v.what = "A take from the title's element pool that finds it full returns empty (every caller checks) instead of the trap \
              at title+0xC32642 that ended the process."
        .into();
    v.cause = if total > 0 {
        "the pool ran full: each empty take is a crash kept away (that object is not made)".into()
    } else {
        "the guard never fired".into()
    };
    v.confidence = 0.85;
    cite(&mut v, &events);
    v.key = "title:pool_full".into();
    vec![v]
}

/// `title_capacities` (493).
pub fn title_capacities(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::TitleCapacities).collect();
    let Some(last) = events.last() else {
        return Vec::new();
    };
    let bits = last.p[0];
    let [rows, all_rows] = unpack_u32x2(last.p[1]);
    let [counts, all_counts, moved, uses] = unpack_u16x4(last.p[2]);
    let [heap_mib, pages] = unpack_u32x2(last.p[3]);
    let title = if bits & 32 != 0 {
        "Title capacities (MUD_TITLE_CAPACITY): off, the console's write-combined heap and alias pool sizes".to_owned()
    } else if bits & 64 != 0 {
        // Swarm 6 D10 (VIS-3a): MUD_TITLE_CAPACITY=heap, the heap alone.
        format!(
            "Title capacities (MUD_TITLE_CAPACITY=heap): heap only, write-combined heap {heap_mib} MiB in {rows} of {all_rows} rows; alias \
             pool left at the console's"
        )
    } else {
        format!(
            "Title capacities (MUD_TITLE_CAPACITY): write-combined heap {heap_mib} MiB in {rows} of {all_rows} rows; alias pool {pages:#x} pages in \
             {counts} of {all_counts} counts, its page table's uses moved {moved} of {uses}"
        )
    };
    let mut v = Verdict::new(
        if bits & 16 != 0 {
            Severity::Warning
        } else {
            Severity::Info
        },
        title,
    );
    v.what = "Addresses only: the title's write-combined heap and render-target alias pool larger than the console's, so a set \
              of targets that does not fit no longer ends the title at a break. Their pages are committed as used."
        .into();
    v.cause = if bits & 16 != 0 {
        "another build of the title, or no room near the image for the page table".into()
    } else {
        "as asked".into()
    };
    if bits & 2 != 0 {
        v.next.push("compare video memory against a run without it (the card mirrors the alias pages the title uses)".into());
    }
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "title:title_capacities".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn ev(id: u64, kind: EventKind, p: [u64; 4]) -> EventRec {
        EventRec {
            id,
            us: id * 1_000_000,
            frame: (id * 60) as u32,
            kind: kind as u16,
            aux: 60,
            p,
            ..Default::default()
        }
    }

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        View {
            frames: &[],
            events: e,
            history: &[],
            source: Source::None,
            online: false,
        }
    }

    #[test]
    fn nothing_without_events() {
        assert!(hair_tile_shadows(&view(&[])).is_empty());
        assert!(job_pool(&view(&[])).is_empty());
        assert!(record_pools(&view(&[])).is_empty());
        assert!(pool_full(&view(&[])).is_empty());
        assert!(title_capacities(&view(&[])).is_empty());
    }

    #[test]
    fn heap_only_is_told_apart() {
        let e = [ev(1, EventKind::TitleCapacities, [1 | 64, pack_u32x2(2, 2), 0, pack_u32x2(3840, 0)])];
        let v = title_capacities(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("heap only, write-combined heap 3840 MiB in 2 of 2 rows; alias pool left at the console's"), "{}", v[0].title);
        assert!(v[0].next.is_empty());
    }

    #[test]
    fn hair_says_placed_or_left_out() {
        let v = hair_tile_shadows(&view(&[ev(
            1,
            EventKind::HairTileShadows,
            [1, 0x3b10a5, 35, 15],
        )]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(
            v[0].title
                .contains("0x3b10a5, 35 bytes compared, 15 written): placed"),
            "{}",
            v[0].title
        );
        let v = hair_tile_shadows(&view(&[ev(
            1,
            EventKind::HairTileShadows,
            [2, 0x3b10a5, 35, 15],
        )]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("bytes differ"));
        let v = hair_tile_shadows(&view(&[ev(
            1,
            EventKind::HairTileShadows,
            [0, 0x3b10a5, 35, 15],
        )]));
        assert!(v[0].title.contains("off"));
    }

    #[test]
    fn a_full_job_pool_warns() {
        let ok = [ev(
            1,
            EventKind::JobPool,
            [
                pack_u32x2(64, 256),
                pack_u32x2(30, 0),
                pack_u32x2(40, 0),
                1 | 4 << 8,
            ],
        )];
        let v = job_pool(&view(&ok));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("scaled x4; the title's config gives 64 contexts, made with 256; peak 40 in use, 0 frames"), "{}", v[0].title);
        assert!(v[0].cause.contains("16 %"), "{}", v[0].cause);
        let full = [ev(
            1,
            EventKind::JobPool,
            [
                pack_u32x2(64, 64),
                pack_u32x2(64, 2),
                pack_u32x2(64, 3),
                3 | 1 << 8,
            ],
        )];
        let v = job_pool(&view(&full));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(
            v[0].title.contains("off (the title's count)")
                && v[0].title.contains("3 frames with every context taken")
        );
    }

    #[test]
    fn record_pools_tell_the_counts() {
        let ok = [ev(
            1,
            EventKind::RecordPools,
            [
                1 | 2 | 4 | 8,
                pack_u32x2(20_000, 40_000),
                pack_u32x2(20_000, 40_000),
                pack_u16x4(100, 104, 50, 54),
            ],
        )];
        let v = record_pools(&view(&ok));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(
            v[0].title.contains("48-byte render records 20000 -> 40000")
                && v[0].title.contains("R4 50 -> 54 MiB"),
            "{}",
            v[0].title
        );
        let v = record_pools(&view(&[ev(1, EventKind::RecordPools, [16, 0, 0, 0])]));
        assert_eq!(v[0].severity, Severity::Warning);
        let v = record_pools(&view(&[ev(1, EventKind::RecordPools, [32, 0, 0, 0])]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("off"));
    }

    #[test]
    fn empty_takes_warn() {
        let quiet = [ev(1, EventKind::PoolFull, [1, 0, 0, 0])];
        assert_eq!(pool_full(&view(&quiet))[0].severity, Severity::Info);
        let fired = [ev(
            1,
            EventKind::PoolFull,
            [1, pack_u32x2(2, 5), pack_u32x2(4, 1), pack_u32x2(8, 8)],
        )];
        let v = pool_full(&view(&fired));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("5 takes came back empty instead of trapping (4 of a full pool, 1 of one never made; the last: 8 in use of 8)"), "{}", v[0].title);
    }

    #[test]
    fn capacities_tell_what_was_placed() {
        let v = title_capacities(&view(&[ev(1, EventKind::TitleCapacities, [32, 0, 0, 0])]));
        assert!(v[0].title.contains("off"));
        let on = [ev(
            1,
            EventKind::TitleCapacities,
            [
                3,
                pack_u32x2(2, 2),
                pack_u16x4(2, 2, 4, 4),
                pack_u32x2(3840, 0xFFFF),
            ],
        )];
        let v = title_capacities(&view(&on));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("3840 MiB in 2 of 2 rows; alias pool 0xffff pages in 2 of 2 counts, its page table's uses moved 4 of 4"), "{}", v[0].title);
    }
}
