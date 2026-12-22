//! Lane rw-loose (2026-12-21): windows into blocks before buffers of their
//! own (event `window_blocks_first`, 370, once a second while the blocks of
//! windows are on; the switch `MUD_WINDOW_BLOCKS_FIRST`).
//!
//! Why: at drive 7's peak (play-1797811692, `vram_rest_split`) 3,432 MB of
//! the 4,680 MB of windows were buffers of their own, which the packing of
//! the blocks of windows (`MUD_WINDOW_PACK`) cannot reach. This detector
//! says what the switch moved into blocks, what was still made as a buffer
//! of its own, and the windows in buffers of their own on median by phase.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

/// Bytes made as buffers of their own with the switch on, over which (and
/// over [`LOOSE_SHARE`] of what was placed) [`window_blocks_first`] warns.
pub const LOOSE_LEAST: u64 = 256 << 20;
/// The share of what was placed made as buffers of their own all the same
/// from which [`window_blocks_first`] warns.
pub const LOOSE_SHARE: f64 = 0.1;

/// The median of `v` (0 when empty).
fn median(v: &mut [u64]) -> u64 {
    if v.is_empty() {
        return 0;
    }
    v.sort_unstable();
    v[v.len() / 2]
}

/// One verdict over the session: what went into blocks first, and the
/// windows in buffers of their own by phase.
pub fn window_blocks_first(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::WindowBlocksFirst).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let (mut placed, mut placed_n, mut loose_n, mut loose, mut ready_gone) = (0u64, 0u64, 0u64, 0u64, 0u64);
    // By phase (0 off, 1 on): KiB of windows in buffers of their own, KiB of
    // blocks, each second.
    let mut own: [Vec<u64>; 2] = [Vec::new(), Vec::new()];
    let mut blocks: [Vec<u64>; 2] = [Vec::new(), Vec::new()];
    for e in &events {
        let on = usize::from(e.aux & 1 != 0);
        let [n, l] = unpack_u32x2(e.p[1]);
        let [lk, gone] = unpack_u32x2(e.p[2]);
        let [ok, bk] = unpack_u32x2(e.p[3]);
        placed += e.p[0];
        placed_n += n;
        loose_n += l;
        loose += lk << 10;
        ready_gone += gone;
        own[on].push(ok << 10);
        blocks[on].push(bk << 10);
    }
    let secs = [own[0].len(), own[1].len()];
    let own_med = [median(&mut own[0]), median(&mut own[1])];
    let blocks_med = [median(&mut blocks[0]), median(&mut blocks[1])];
    let mb = |b: u64| b >> 20;
    let share = if placed == 0 { if loose > 0 { 1.0 } else { 0.0 } } else { loose as f64 / placed as f64 };
    let severity = if secs[1] > 0 && loose >= LOOSE_LEAST && share >= LOOSE_SHARE { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!(
            "windows into blocks first: {placed_n} placed ({} MB), {loose_n} still made as buffers of their own ({} MB); \
             windows in buffers of their own on median {} MB on, {} MB off",
            mb(placed),
            mb(loose),
            mb(own_med[1]),
            mb(own_med[0])
        ),
    );
    v.what = format!(
        "MUD_WINDOW_BLOCKS_FIRST on {} s, off {} s. On: windows placed in blocks before anything else {placed_n} ({} MB), \
         made as buffers of their own all the same (over half a block, or the blocks refused) {loose_n} ({} MB), buffers \
         made ahead let go unused {ready_gone}. On median: windows in buffers of their own {} MB on, {} MB off; blocks of \
         windows {} MB on, {} MB off.",
        secs[1],
        secs[0],
        mb(placed),
        mb(loose),
        mb(own_med[1]),
        mb(own_med[0]),
        mb(blocks_med[1]),
        mb(blocks_med[0]),
    );
    v.cause = if severity == Severity::Warning {
        "the blocks did not take a tenth or more of the windows: windows over half a block (16 MiB) or the blocks refused \
         (the log's \"blocks of windows refused\")"
            .into()
    } else {
        "windows go into blocks, where the recycling and the packing reach them; judge the switch by vram_rest_split \
         (windows loose against in blocks), windows_waste and the VRAM median"
            .into()
    };
    v.confidence = 0.85;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.next.push("the VRAM-by-owner line's \"windows into blocks first\" and the ledger's makers at shadow\\windowing.rs".into());
    v.key = "memory:window_blocks_first".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;

    const MB: u64 = 1 << 20;
    const K: u64 = 1 << 10;

    fn ev(frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 16_000, frame, kind: EventKind::WindowBlocksFirst as u16, aux, p, ..Default::default() }
    }

    fn run(e: &[EventRec]) -> Vec<Verdict> {
        window_blocks_first(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn the_phases_are_split_and_few_left_loose_is_info() {
        let mut e: Vec<EventRec> = (0..4).map(|i| ev(i * 60, 2, [0, 0, 0, pack_u32x2(3_432 * K, 1_216 * K)])).collect();
        e.extend((4..8).map(|i| ev(i * 60, 3, [16 * MB, pack_u32x2(4, 0), pack_u32x2(0, 1), pack_u32x2(200 * K, 2_048 * K)])));
        let v = run(&e);
        assert_eq!(v.len(), 1);
        assert_eq!(
            v[0].title,
            "windows into blocks first: 16 placed (64 MB), 0 still made as buffers of their own (0 MB); windows in buffers of their own on median 200 MB on, 3432 MB off"
        );
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("on 4 s, off 4 s") && v[0].what.contains("let go unused 4"), "{}", v[0].what);
        assert!(run(&[]).is_empty());
    }

    #[test]
    fn many_left_loose_warns() {
        let e: Vec<EventRec> = (0..10).map(|i| ev(i * 60, 3, [100 * MB, pack_u32x2(25, 8), pack_u32x2(64 * K, 0), 0])).collect();
        let v = run(&e);
        assert_eq!(v[0].severity, Severity::Warning, "{}", v[0].title);
        assert!(v[0].cause.contains("half a block"), "{}", v[0].cause);
    }
}
