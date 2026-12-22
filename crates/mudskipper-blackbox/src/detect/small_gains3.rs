//! Rewrite small gains 3 (2026-12-20): copies' CPU sides placed in blocks of
//! the PC's memory (`MUD_CPU_SIDE_BLOCKS`, event `cpu_side_blocks`) and the
//! old copies' pass on its own quarter-second cadence (`MUD_UNPIN_QUICK`,
//! event `unpin_cadence`).

use super::{Severity, Verdict, View};
use crate::schema::EventKind;

/// The frames the events cover: their `aux`'s sum, at least one.
fn frames_of<'a>(events: impl Iterator<Item = &'a crate::schema::EventRec>) -> u64 {
    events.map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1)
}

/// Sides still made on their own a frame from which the verdict warns.
const SIDES_MADE_WARN: f64 = 0.5;

/// The old copies' pass's cost a second (ms) from which the verdict warns.
const UNPIN_MS_A_SECOND_WARN: f64 = 2.0;

/// One verdict where copies' CPU sides were made with `MUD_CPU_SIDE_BLOCKS`:
/// placed against still made on their own, a frame, and what each cost its
/// asking thread; a warning from [`SIDES_MADE_WARN`] made a frame.
pub fn cpu_side_blocks(view: &View<'_>) -> Vec<Verdict> {
    let tallies: Vec<_> = view.events_of(EventKind::CpuSideBlocks).collect();
    if tallies.is_empty() {
        return Vec::new();
    }
    let frames = frames_of(tallies.iter().copied());
    let placed: u64 = tallies.iter().map(|e| e.p[0] & 0xFFFF_FFFF).sum();
    let zeroed: u64 = tallies.iter().map(|e| e.p[0] >> 32).sum();
    // (`made` = `pack_u16x4(made, later CPU sides, ready windows, ray
    // tracing pages)` since small gains 4; the made alone before.)
    let lanes = |i: usize| -> u64 { tallies.iter().map(|e| crate::payload::unpack_u16x4(e.p[1])[i]).sum() };
    let (made, filled, ready, rt_pages) = (lanes(0), lanes(1), lanes(2), lanes(3));
    let placed_us: u64 = tallies.iter().map(|e| e.p[2]).sum();
    let made_us: u64 = tallies.iter().map(|e| e.p[3]).sum();
    let per = |n: u64| n as f64 / frames as f64;
    let mean = |us: u64, n: u64| if n == 0 { 0.0 } else { us as f64 / n as f64 };
    let severity = if per(made) >= SIDES_MADE_WARN { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!(
            "{placed} copies' CPU sides placed in blocks of the PC's memory (MUD_CPU_SIDE_BLOCKS), {made} still made on their own: that many fewer waits for the system's paging"
        ),
    );
    v.what = format!(
        "over {frames} frames: {:.2} placed a frame ({zeroed} zeroed), {:.2} made; a placed side took its thread {:.0} µs on average, one made {:.0} µs",
        per(placed),
        per(made),
        mean(placed_us, placed),
        mean(made_us, made)
    );
    if filled + ready + rt_pages > 0 {
        v.what.push_str(&format!(
            "; of those placed, {filled} CPU sides made later for copies on the card, {ready} windows' buffers made ahead, {rt_pages} ray tracing pages of compacted sizes"
        ));
    }
    v.cause = if per(made) >= SIDES_MADE_WARN {
        "sides too large for a block (over 16 MiB), or the blocks were refused".into()
    } else {
        "pieces of blocks made resident once: no new allocation, so no queue waits for the paging".into()
    };
    v.confidence = 0.6;
    if let (Some(a), Some(b)) = (tallies.first(), tallies.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.next.push("compare card_held, new_memory and the frame time by MUD_AB phase (MUD_AB=<s>,MUD_CPU_SIDE_BLOCKS) on a streaming route".into());
    v.key = "speed:cpu_side_blocks".into();
    vec![v]
}

/// One verdict where the old copies' pass ran on its own cadence
/// (`MUD_UNPIN_QUICK`): passes, their cost a second and the longest, and the
/// slots they changed; a warning from [`UNPIN_MS_A_SECOND_WARN`] a second.
pub fn unpin_cadence(view: &View<'_>) -> Vec<Verdict> {
    let tallies: Vec<_> = view.events_of(EventKind::UnpinCadence).collect();
    if tallies.is_empty() {
        return Vec::new();
    }
    let passes: u64 = tallies.iter().map(|e| e.p[0]).sum();
    let us: u64 = tallies.iter().map(|e| e.p[1]).sum();
    let most = tallies.iter().map(|e| e.p[2]).max().unwrap_or(0);
    let shown: u64 = tallies.iter().map(|e| e.p[3] & 0xFFFF_FFFF).sum();
    let due: u64 = tallies.iter().map(|e| e.p[3] >> 32).sum();
    let seconds = match (tallies.first(), tallies.last()) {
        (Some(a), Some(b)) => ((b.us.saturating_sub(a.us)) as f64 / 1e6).max(1.0),
        _ => 1.0,
    };
    let ms_a_second = us as f64 / 1000.0 / seconds;
    let severity = if ms_a_second >= UNPIN_MS_A_SECOND_WARN { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!(
            "The old copies' pass ran {passes} times on its own quarter-second cadence (MUD_UNPIN_QUICK): {ms_a_second:.2} ms a second beside the frame's threads, the longest {:.2} ms",
            most as f64 / 1000.0
        ),
    );
    v.what = format!("{shown} slots made to show the current copy or null, {due} made due for the texture pass");
    v.cause = if ms_a_second >= UNPIN_MS_A_SECOND_WARN {
        "many old copies due at once, or a large part of the view heap walked a pass".into()
    } else {
        "a quarter of the walk a pass, four times a second: pinned blocks let go sooner at the same cost".into()
    };
    v.confidence = 0.6;
    if let (Some(a), Some(b)) = (tallies.first(), tallies.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.next.push("compare the holes' line and the blocks given back by MUD_AB phase (MUD_AB=<s>,MUD_UNPIN_QUICK)".into());
    v.key = "memory:unpin_cadence".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::schema::EventRec;

    fn ev(kind: EventKind, frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 20_000, frame, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_the_events() {
        assert!(cpu_side_blocks(&view(&[])).is_empty());
        assert!(unpin_cadence(&view(&[])).is_empty());
    }

    #[test]
    fn placed_sides_weigh_against_made() {
        let pack = crate::payload::pack_u32x2;
        let e = [ev(EventKind::CpuSideBlocks, 48, 48, [pack(40, 2), 1, 400, 3_000]), ev(EventKind::CpuSideBlocks, 96, 48, [pack(8, 0), 0, 80, 0])];
        let v = cpu_side_blocks(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("48 copies' CPU sides placed") && v[0].title.contains("1 still made"), "{}", v[0].title);
        assert!(v[0].what.contains("(2 zeroed)") && v[0].what.contains("10 µs on average, one made 3000 µs"), "{}", v[0].what);
        assert!(!v[0].what.contains("of those placed"), "{}", v[0].what);
        let e = [ev(EventKind::CpuSideBlocks, 48, 48, [0, 48, 0, 1_000])];
        assert_eq!(cpu_side_blocks(&view(&e))[0].severity, Severity::Warning);
        // (Small gains 4: the made beside the later sides, ready windows and
        // ray tracing pages.)
        let lanes = crate::payload::pack_u16x4(1, 5, 2, 1);
        let e = [ev(EventKind::CpuSideBlocks, 48, 48, [pack(8, 2), lanes, 80, 900])];
        let v = cpu_side_blocks(&view(&e));
        assert!(v[0].title.contains("1 still made"), "{}", v[0].title);
        assert!(v[0].what.contains("5 CPU sides made later") && v[0].what.contains("2 windows' buffers") && v[0].what.contains("1 ray tracing pages"), "{}", v[0].what);
    }

    #[test]
    fn the_unpin_cadence_states_its_cost() {
        let pack = crate::payload::pack_u32x2;
        // (One second apart: 1 ms of passes in it.)
        let e = [ev(EventKind::UnpinCadence, 50, 50, [4, 600, 300, pack(3, 1)]), ev(EventKind::UnpinCadence, 100, 50, [4, 400, 500, pack(2, 0)])];
        let v = unpin_cadence(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("ran 8 times") && v[0].title.contains("1.00 ms a second"), "{}", v[0].title);
        assert!(v[0].title.contains("the longest 0.50 ms"), "{}", v[0].title);
        assert!(v[0].what.contains("5 slots made to show") && v[0].what.contains("1 made due"), "{}", v[0].what);
        let e = [ev(EventKind::UnpinCadence, 50, 50, [4, 9_000, 3_000, 0])];
        assert_eq!(unpin_cadence(&view(&e))[0].severity, Severity::Warning);
    }
}
