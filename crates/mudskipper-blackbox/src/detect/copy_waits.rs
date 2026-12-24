//! Lane idle-host (2026-12-23): the card's idle gaps on the host side, from
//! the CMAC engine's events.
//! - `copy_wait_bad_state` (`copy_waits`, 920, each frame line): the graphics
//!   queue standing behind waits for the copy queue. A healthy run has about 8
//!   waits a frame at about 40 µs each (0.35 ms a frame); one run had 237 µs a
//!   wait (1.75 ms a frame) and then lost the card. With `CMAC_CARD_TIMES` a
//!   window is in the bad state when a wait costs more than
//!   [`BAD_US_A_WAIT`] or the waits more than [`BAD_US_A_FRAME`] a frame;
//!   without it only the counts are said.
//! - `present_blocks` (`present_block`, 921): swap chain Present calls of 8 ms
//!   or more (the drives' lumped presents), with the lock's share, the
//!   buffers and the mouse's state at the time (the last `mouse_yield`, 665).

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

/// A card-times window whose waits for the copy queue cost more than this a
/// wait (µs) is in the bad state.
pub const BAD_US_A_WAIT: f64 = 150.0;
/// Or more than this a frame (µs).
pub const BAD_US_A_FRAME: f64 = 1000.0;
/// `copy_waits`' `aux` bits (the GPU crate's `host::copy_line`).
pub const AUX_CARD_TIMES: u16 = 1;
pub const AUX_EARLY_LIVE: u16 = 2;
pub const AUX_AMD: u16 = 4;
/// `present_block`'s `aux` bits (the GPU crate's `host::present_block`).
pub const PRESENT_LOCKED: u16 = 1;
pub const PRESENT_OWN_QUEUE: u16 = 2;
pub const PRESENT_FRAME_GEN: u16 = 4;
/// Blocks a verdict lists.
const CITED: usize = 6;

/// A card-times window's cost: µs a frame behind copy waits, and µs a wait
/// (by the waits not reached; 0 without any).
fn window_cost(e: &EventRec) -> (f64, f64) {
    let [_, not_reached_x10] = unpack_u32x2(e.p[0]);
    let [card_us, _] = unpack_u32x2(e.p[2]);
    let a_wait = if not_reached_x10 == 0 { 0.0 } else { card_us as f64 * 10.0 / not_reached_x10 as f64 };
    (card_us as f64, a_wait)
}

/// Whether a card-times window is in the bad state.
pub fn bad_window(e: &EventRec) -> bool {
    if e.aux & AUX_CARD_TIMES == 0 {
        return false;
    }
    let (a_frame, a_wait) = window_cost(e);
    a_wait > BAD_US_A_WAIT || a_frame > BAD_US_A_FRAME
}

/// One verdict over the run's `copy_waits` windows: a warning when a
/// card-times window was in the bad state, else the counts (info).
pub fn copy_wait_bad_state(view: &View<'_>) -> Vec<Verdict> {
    let windows: Vec<&EventRec> = view.events_of(EventKind::CopyWaits).collect();
    if windows.is_empty() {
        return Vec::new();
    }
    let frames: u64 = windows.iter().map(|e| e.p[3]).sum();
    let avg = |word: usize, half: usize| {
        windows.iter().map(|e| unpack_u32x2(e.p[word])[half] * e.p[3]).sum::<u64>() as f64 / frames.max(1) as f64 / 10.0
    };
    let (placed, not_reached, busy, live) = (avg(0, 0), avg(0, 1), avg(1, 0), avg(1, 1));
    let timed: Vec<&&EventRec> = windows.iter().filter(|e| e.aux & AUX_CARD_TIMES != 0).collect();
    let bad: Vec<&&EventRec> = windows.iter().filter(|e| bad_window(e)).collect();
    let counts = format!(
        "{placed:.1} submissions a frame put behind the copy queue, {not_reached:.1} of them not reached (a wait on the \
         queue); early feed left out {busy:.2} busy, {live:.2} live"
    );
    let mut v = if bad.is_empty() {
        let mut v = Verdict::new(Severity::Info, format!("copy-queue waits: {counts}"));
        v.cause = if timed.is_empty() {
            "counts only (CMAC_CARD_TIMES off: what the waits cost is not measured)".into()
        } else {
            let cost: f64 = timed.iter().map(|e| window_cost(e).0 * e.p[3] as f64).sum::<f64>()
                / timed.iter().map(|e| e.p[3]).sum::<u64>().max(1) as f64;
            format!("healthy: the waits cost {:.0} µs a frame on the card in {} timed windows", cost, timed.len())
        };
        v.confidence = 0.9;
        v.key = "speed:copy_waits:counts".into();
        v
    } else {
        let worst = bad.iter().copied().max_by(|a, b| window_cost(a).0.total_cmp(&window_cost(b).0)).unwrap();
        let (w_frame, w_wait) = window_cost(worst);
        let mut v = Verdict::new(
            Severity::Warning,
            format!(
                "copy-queue wait bad state in {} of {} timed windows: worst {:.2} ms a frame, {:.0} µs a wait",
                bad.len(),
                timed.len(),
                w_frame / 1000.0,
                w_wait
            ),
        );
        v.cause = format!(
            "the graphics queue stood behind waits for the copy queue for more than {BAD_US_A_WAIT:.0} µs a wait or \
             {:.1} ms a frame (healthy: about 40 µs a wait, 0.35 ms a frame); the copy queue finishes its copies late \
             (bus or paging pressure suspected)",
            BAD_US_A_FRAME / 1000.0
        );
        v.confidence = 0.8;
        v.frames = (u64::from(bad[0].frame), u64::from(worst.frame));
        v.us = (bad[0].us, worst.us);
        v.events = bad.iter().map(|e| e.id).take(CITED).collect();
        v.next.push("read the card's memory and paging in the same windows; compare CMAC_FEED_EARLY_LIVE off and on".into());
        v.key = "speed:copy_waits:bad_state".into();
        v
    };
    v.what = format!(
        "Over {frames} frames in {} windows ({} with CMAC_CARD_TIMES, {} on an AMD card, {} with CMAC_FEED_EARLY_LIVE): \
         {counts}.",
        windows.len(),
        timed.len(),
        windows.iter().filter(|e| e.aux & AUX_AMD != 0).count(),
        windows.iter().filter(|e| e.aux & AUX_EARLY_LIVE != 0).count()
    );
    if v.frames == (0, 0) {
        v.frames = (u64::from(windows[0].frame), u64::from(windows[windows.len() - 1].frame));
        v.us = (windows[0].us, windows[windows.len() - 1].us);
    }
    vec![v]
}

/// The run's `mouse_yield` changes as (µs, gave way), in time order: read
/// once, so each block's look is a binary search and not a walk over every
/// event (a card-bound run can block every Present: review of lane
/// idle-host, 2026-12-23).
fn mouse_changes(view: &View<'_>) -> Vec<(u64, bool)> {
    let mut changes: Vec<(u64, bool)> = view.events_of(EventKind::MouseYield).map(|e| (e.us, e.p[0] == 1)).collect();
    changes.sort_by_key(|&(us, _)| us);
    changes
}

/// The mouse's state at `us`: the last `mouse_yield` change at or before it
/// (`Some(true)` the direct camera had given way), `None` without one.
fn mouse_gave_way_at(changes: &[(u64, bool)], us: u64) -> Option<bool> {
    let n = changes.partition_point(|&(at, _)| at <= us);
    n.checked_sub(1).map(|i| changes[i].1)
}

/// Draws a frame from which a run is in play (the test chain's bar).
pub const PLAY_DRAWS: u64 = 2000;

/// When play began: the first frame with [`PLAY_DRAWS`] draws or more; `None`
/// without frames (then every block counts).
fn play_from_us(view: &View<'_>) -> Option<u64> {
    if view.frames.is_empty() {
        return None;
    }
    Some(
        view.frames
            .iter()
            .find(|f| f.get(crate::schema::Col::Draws) >= PLAY_DRAWS)
            .map_or(u64::MAX, |f| f.get(crate::schema::Col::TimeUs)),
    )
}

/// One verdict over the run's `present_block` events: a warning, or info
/// when every block was a VSync present (sync interval 1 or more: the call
/// waits for the screen's refresh by design).
pub fn present_blocks(view: &View<'_>) -> Vec<Verdict> {
    // (Lane idle2-pacing, 2026-12-23: in play only; loading and menu blocks go to present_blocks_outside_play.)
    let play = super::pacing::Play::of(view);
    let all: Vec<&EventRec> = view.events_of(EventKind::PresentBlock).filter(|e| play.at(e)).collect();
    if all.is_empty() {
        return Vec::new();
    }
    // (Lane idle2-copy for lane 4, 2026-12-23: only in play, from the first frame of
    // [`PLAY_DRAWS`] draws; a load's block (204.6 ms with 36 draws) is no play block.)
    let play_us = play_from_us(view);
    let blocks: Vec<&EventRec> = all.iter().copied().filter(|e| play_us.is_none_or(|at| e.us >= at)).collect();
    if blocks.is_empty() {
        let longest = all.iter().map(|e| e.p[0]).max().unwrap_or(0);
        let mut v = Verdict::new(
            Severity::Info,
            format!("present blocks: {} before play, none in play (longest {:.1} ms)", all.len(), longest as f64 / 1000.0),
        );
        v.what = format!("{} Present calls of 8 ms or more, all before the first frame of {PLAY_DRAWS} draws.", all.len());
        v.cause = "loading: the swap chain waits while the world is made".into();
        v.confidence = 0.6;
        v.frames = (u64::from(all[0].frame), u64::from(all[all.len() - 1].frame));
        v.us = (all[0].us, all[all.len() - 1].us);
        v.key = "speed:present_blocks".into();
        return vec![v];
    }
    let longest = blocks.iter().map(|e| e.p[0]).max().unwrap_or(0);
    let total: u64 = blocks.iter().map(|e| e.p[0]).sum();
    let lock: u64 = blocks.iter().map(|e| e.p[1].min(e.p[0])).sum();
    let mouse = mouse_changes(view);
    let gave_way = blocks.iter().filter(|e| mouse_gave_way_at(&mouse, e.us) == Some(true)).count();
    let mut buffers: Vec<u64> = blocks.iter().map(|e| e.p[2]).collect();
    buffers.sort_unstable();
    buffers.dedup();
    let lock_share = lock as f64 / total.max(1) as f64;
    // (Review of lane idle-host, 2026-12-23: with VSync a Present waits for the refresh, which is no gap.)
    let synced = blocks.iter().filter(|e| unpack_u32x2(e.p[3])[0] >= 1).count();
    let all_synced = synced == blocks.len();
    let mut v = Verdict::new(
        if all_synced { Severity::Info } else { Severity::Warning },
        format!(
            "present blocks: {} Present calls of 8 ms or more, longest {:.1} ms, {:.0}% of it waiting for the graphics \
             queue's lock",
            blocks.len(),
            longest as f64 / 1000.0,
            lock_share * 100.0
        ),
    );
    let cited: Vec<String> = blocks
        .iter()
        .take(CITED)
        .map(|e| {
            let state = match mouse_gave_way_at(&mouse, e.us) {
                Some(true) => "mouse gave way",
                Some(false) => "mouse on the camera",
                None => "mouse not noted",
            };
            format!(
                "{:.1} s: {:.1} ms (lock {:.1}), {} buffers, {}{}",
                e.us as f64 / 1e6,
                e.p[0] as f64 / 1000.0,
                e.p[1] as f64 / 1000.0,
                e.p[2],
                state,
                if e.aux & PRESENT_FRAME_GEN != 0 { ", frame generation's" } else { "" }
            )
        })
        .collect();
    v.what = format!(
        "{} blocks, {:.1} ms in all; buffers {:?}; {} under the graphics queue's lock, {} on a present queue of its own; \
         {synced} with VSync; {gave_way} while the mouse camera had given way. First: {}",
        blocks.len(),
        total as f64 / 1000.0,
        buffers,
        blocks.iter().filter(|e| e.aux & PRESENT_LOCKED != 0).count(),
        blocks.iter().filter(|e| e.aux & PRESENT_OWN_QUEUE != 0).count(),
        cited.join("; ")
    );
    v.cause = if all_synced {
        "every block was a VSync present (sync interval 1 or more): the call waits for the screen's refresh".into()
    } else if lock_share > 0.5 {
        "the present waited for the graphics queue's lock: a submission held it".into()
    } else {
        "the Present call itself blocked: no free back buffer (the flip queue full while the card is the limit)".into()
    };
    v.confidence = 0.6;
    v.frames = (u64::from(blocks[0].frame), u64::from(blocks[blocks.len() - 1].frame));
    v.us = (blocks[0].us, blocks[blocks.len() - 1].us);
    v.events = blocks.iter().map(|e| e.id).take(CITED).collect();
    v.next.push("with 2 buffers (CMAC_SWAP_BUFFERS=2) compare against the default 3; read PresentMon's mode at the blocks".into());
    v.key = "speed:present_blocks".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;

    fn rec(id: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1000, frame: id as u32, kind: kind as u16, aux, text: 0, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn healthy_windows_give_the_counts() {
        // 8.3 placed, 8.3 not reached, 350 µs a frame: 42 µs a wait.
        let e = [
            rec(1, EventKind::CopyWaits, AUX_CARD_TIMES | AUX_AMD, [pack_u32x2(83, 83), pack_u32x2(5, 7250), pack_u32x2(350, 0), 100]),
            rec(2, EventKind::CopyWaits, AUX_AMD, [pack_u32x2(83, 40), 0, 0, 100]),
        ];
        assert!(!bad_window(&e[0]) && !bad_window(&e[1]));
        let v = copy_wait_bad_state(&view(&e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        // (83·100 + 40·100) / 200 / 10 = 6.15 not reached.
        assert!(v[0].title.contains("8.3 submissions a frame"), "{}", v[0].title);
        assert!(v[0].title.contains("6.2 of them not reached"), "{}", v[0].title);
        assert!(v[0].cause.contains("350 µs a frame"), "{}", v[0].cause);
        assert!(v[0].what.contains("1 with CMAC_CARD_TIMES, 2 on an AMD card"), "{}", v[0].what);
    }

    #[test]
    fn a_slow_wait_or_a_slow_frame_is_the_bad_state() {
        // 7.5 waits at 237 µs = 1.78 ms a frame.
        let slow = rec(5, EventKind::CopyWaits, AUX_CARD_TIMES, [pack_u32x2(75, 75), 0, pack_u32x2(1780, 0), 100]);
        // Many cheap waits over 1 ms a frame.
        let many = rec(6, EventKind::CopyWaits, AUX_CARD_TIMES, [pack_u32x2(400, 400), 0, pack_u32x2(1200, 0), 100]);
        // Without card times: counts only, never bad.
        let untimed = rec(7, EventKind::CopyWaits, 0, [pack_u32x2(75, 75), 0, pack_u32x2(5000, 0), 100]);
        assert!(bad_window(&slow) && bad_window(&many) && !bad_window(&untimed));
        let v = copy_wait_bad_state(&view(&[slow, many, untimed]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("2 of 2 timed windows: worst 1.78 ms a frame, 237 µs a wait"), "{}", v[0].title);
        assert_eq!(v[0].events, vec![5, 6]);
        assert!(copy_wait_bad_state(&view(&[])).is_empty());
    }

    #[test]
    fn present_blocks_name_the_lock_and_the_mouse() {
        let e = [
            rec(1, EventKind::MouseYield, 0, [1, 0, 0, 0]),
            rec(2, EventKind::PresentBlock, PRESENT_LOCKED, [40_300, 100, 3, 0]),
            rec(3, EventKind::MouseYield, 0, [0, 0, 0, 0]),
            rec(4, EventKind::PresentBlock, PRESENT_LOCKED, [15_000, 200, 3, 0]),
        ];
        let v = present_blocks(&view(&e));
        assert_eq!(v.len(), 1);
        assert!(v[0].title.contains("2 Present calls of 8 ms or more, longest 40.3 ms, 1% of it"), "{}", v[0].title);
        assert!(v[0].what.contains("1 while the mouse camera had given way"), "{}", v[0].what);
        assert!(v[0].what.contains("mouse gave way") && v[0].what.contains("mouse on the camera"), "{}", v[0].what);
        assert!(v[0].cause.contains("no free back buffer"), "{}", v[0].cause);
        assert!(present_blocks(&view(&e[..1])).is_empty());
        assert_eq!(v[0].severity, Severity::Warning);
        // VSync presents (sync interval 1) only: info, the refresh named.
        let synced = [rec(9, EventKind::PresentBlock, PRESENT_LOCKED, [16_600, 0, 3, pack_u32x2(1, 0)])];
        let v = present_blocks(&view(&synced));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].cause.contains("VSync") && v[0].what.contains("1 with VSync"), "{} / {}", v[0].cause, v[0].what);
    }

    /// Lane idle2-copy for lane 4: a block before the first frame of 2000 draws is the load's.
    #[test]
    fn present_blocks_count_in_play_only() {
        use crate::schema::{Col, FrameRec};
        let frames: Vec<FrameRec> = (0..80u64)
            .map(|i| {
                let mut r = FrameRec::ZERO;
                r.set(Col::Frame, i);
                r.set(Col::TimeUs, i * 1000);
                r.set(Col::Draws, if i < 5 { 36 } else { 5000 });
                r
            })
            .collect();
        let load = rec(2, EventKind::PresentBlock, 0, [204_600, 0, 3, 0]);
        let play = rec(70, EventKind::PresentBlock, 0, [15_000, 0, 3, 0]);
        let v = |e: &[EventRec]| {
            present_blocks(&View { frames: &frames, events: e, history: &[], source: Source::None, online: false })
        };
        // (Merge of lanes idle2-copy and idle2-pacing: a block before the world is out of pacing's
        // `Play`, so it goes to `present_blocks_outside_play` (957) and not to this verdict.)
        assert!(v(&[load]).is_empty());
        let outside = super::super::pacing::present_blocks_outside_play(&View {
            frames: &frames,
            events: &[load],
            history: &[],
            source: Source::None,
            online: false,
        });
        assert_eq!(outside.len(), 1);
        assert_eq!(outside[0].severity, Severity::Info);
        let both = v(&[load, play]);
        assert_eq!(both[0].severity, Severity::Warning);
        assert!(both[0].title.contains("1 Present calls of 8 ms or more, longest 15.0 ms"), "{}", both[0].title);
    }
}
