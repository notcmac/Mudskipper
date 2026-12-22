//! Lane idle-gaps (2026-12-19): the card standing at the system's paging.
//!
//! A Radeon GPU Profiler capture standing in the opening area (named1, its
//! queue events) had the drawing queue idle 112 of 212 ms, every gap over
//! 50 µs but one ending at a wait for the paging fence (no queue signals
//! it; every queue waits for it): each new allocation is mapped by the
//! system's paging queue and every queue's next submission waits for that.
//! The lists' upload buffers (~150 made a second) were pooled
//! (`MUD_UPLOAD_POOL`) and the capture's waits stayed (pool1: 96 ms of 214):
//! the captured frames were 144-364 ms hitches against 18-20 ms, so those
//! waits are the capture's own work, not the game's. [`new_memory`] counts what is still made a frame
//! (event `new_memory`, every run); [`card_held`] the card held at queue
//! waits in an ordinary run (event `card_held`, with `MUD_SHADER_COSTS`);
//! [`upload_pool`] weighs
//! `MUD_UPLOAD_POOL` (event `upload_pool`).

use super::{Severity, Verdict, View};
use crate::schema::EventKind;

/// New allocations a frame from which a verdict warns: at 48 fps the
/// capture's ~150 a second were ~3 a frame, and its waits cost 1.5-35 ms
/// each.
const WARN_A_FRAME: f64 = 0.5;

/// The frames the events cover: their `aux`'s sum, at least one.
fn frames_of<'a>(events: impl Iterator<Item = &'a crate::schema::EventRec>) -> u64 {
    events.map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1)
}

/// One verdict where new memory was made while frames were made: how many
/// a frame, the maker of the most; a warning past [`WARN_A_FRAME`].
pub fn new_memory(view: &View<'_>) -> Vec<Verdict> {
    let tallies: Vec<_> = view.events_of(EventKind::NewMemory).filter(|e| e.aux & 0x7fff > 0).collect();
    if tallies.is_empty() {
        return Vec::new();
    }
    let made: u64 = tallies.iter().map(|e| e.p[0]).sum();
    let frames = frames_of(tallies.iter().copied());
    let a_frame = made as f64 / frames as f64;
    // The slot that led most often, and what it made then.
    let mut by_slot: std::collections::BTreeMap<u64, u64> = std::collections::BTreeMap::new();
    for e in &tallies {
        *by_slot.entry(e.p[2]).or_default() += e.p[1];
    }
    let (slot, slot_made) = by_slot.iter().max_by_key(|(_, n)| **n).map_or((0, 0), |(s, n)| (*s, *n));
    let severity = if a_frame >= WARN_A_FRAME { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!("{a_frame:.2} new allocations a frame while frames were made: each one makes every queue wait for the system's paging"),
    );
    v.what = format!(
        "over {frames} frames the ledger saw {made} buffers, blocks or committed textures made; the busiest maker (ledger slot {slot}, \
         named in the event's text) made {slot_made} of them"
    );
    v.cause = "a new allocation is mapped into the card's addresses by the system's paging queue, and D3D12 has every queue's next \
               submission wait for it (and for the paging before it): the card stands with lists in hand (RGP 2026-12-19: 1.5-35 ms a wait)"
        .into();
    v.confidence = 0.7;
    if let (Some(a), Some(b)) = (tallies.first(), tallies.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    // (Since 2026-12-20: the next maker, `pack_u32x2(slot + 1, made)`.)
    let mut seconds: std::collections::BTreeMap<u64, u64> = std::collections::BTreeMap::new();
    for e in tallies.iter().filter(|e| e.p[3] & 0xFFFF_FFFF > 0) {
        *seconds.entry((e.p[3] & 0xFFFF_FFFF) - 1).or_default() += e.p[3] >> 32;
    }
    if let Some((s, n)) = seconds.iter().filter(|(s, _)| **s != slot).max_by_key(|(_, n)| **n) {
        v.what.push_str(&format!("; the next maker (slot {s}) made {n} while not the busiest"));
    }
    v.next.push("make it once and keep it: the lists' uploads with MUD_UPLOAD_POOL (on by default since 2026-12-19: check meta settings.upload_pool); a host list's own budgets, indirect arguments and timestamps with MUD_SMALL_POOL (verdict small_pool); others by the ledger's maker".into());
    v.next.push("compare card_between_lists_us by MUD_AB phase (MUD_AB=<s>,MUD_UPLOAD_POOL)".into());
    v.key = "speed:new_memory".into();
    vec![v]
}

/// One verdict where `MUD_UPLOAD_POOL` gave uploads their buffers: taken
/// again against made a frame; a warning where most were still made.
pub fn upload_pool(view: &View<'_>) -> Vec<Verdict> {
    let tallies: Vec<_> = view.events_of(EventKind::UploadPool).collect();
    if tallies.is_empty() {
        return Vec::new();
    }
    let reused: u64 = tallies.iter().map(|e| e.p[0]).sum();
    let made: u64 = tallies.iter().map(|e| e.p[1]).sum();
    let let_go: u64 = tallies.iter().map(|e| e.p[2]).sum();
    let kept_kb = tallies.iter().map(|e| e.p[3]).max().unwrap_or(0);
    let frames = frames_of(tallies.iter().copied());
    let per = |n: u64| n as f64 / frames as f64;
    let share = made as f64 / (reused + made).max(1) as f64 * 100.0;
    let severity = if per(made) >= WARN_A_FRAME { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!(
            "{:.2} list uploads a frame from the pool (MUD_UPLOAD_POOL), {:.2} made ({share:.0} %): that many fewer waits for the system's paging",
            per(reused),
            per(made)
        ),
    );
    v.what = format!(
        "over {frames} frames: {reused} uploads took a kept buffer, {made} a new one, {let_go} buffers freed with the pool full; \
         the most kept {:.1} MB",
        kept_kb as f64 / 1024.0
    );
    v.cause = if per(made) >= WARN_A_FRAME {
        "the pool keeps too little for the uploads in flight (MUD_UPLOAD_POOL_MB), or their sizes vary past its classes".into()
    } else {
        "the same bytes copied from a buffer made once: no new allocation, so no queue waits for the paging".into()
    };
    v.confidence = 0.6;
    if let (Some(a), Some(b)) = (tallies.first(), tallies.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.next.push("compare card_us, card_between_lists_us and the frame time by MUD_AB phase (MUD_AB=<s>,MUD_UPLOAD_POOL)".into());
    v.key = "speed:upload_pool".into();
    vec![v]
}

/// One verdict where a host list's own small buffers went through the pool
/// (rewrite Phase E S1, `MUD_SMALL_POOL`; the timestamps whatever the
/// switch): taken again against made a frame, by maker; a warning where
/// one a frame or more was still made.
pub fn small_pool(view: &View<'_>) -> Vec<Verdict> {
    let tallies: Vec<_> = view.events_of(EventKind::SmallPool).collect();
    if tallies.is_empty() {
        return Vec::new();
    }
    let frames = frames_of(tallies.iter().copied());
    let sum = |i: usize, high: bool| -> u64 { tallies.iter().map(|e| if high { e.p[i] >> 32 } else { e.p[i] & 0xFFFF_FFFF }).sum() };
    let names = ["budgets", "indirect arguments", "timestamps"];
    let (mut reused, mut made) = (0, 0);
    let mut parts = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let (r, m) = (sum(i, false), sum(i, true));
        reused += r;
        made += m;
        if r + m > 0 {
            parts.push(format!("{name} {r} taken again, {m} made"));
        }
    }
    let let_go: u64 = tallies.iter().map(|e| e.p[3] & 0xFFFF_FFFF).sum();
    // (Rewrite small gains 3: indirect argument buffers replaced mid-list, back at the reset.)
    let replaced: u64 = tallies.iter().map(|e| e.p[3] >> 32).sum();
    let per = |n: u64| n as f64 / frames as f64;
    let severity = if per(made) >= WARN_A_FRAME { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!(
            "{:.2} of a host list's own small buffers a frame taken again (MUD_SMALL_POOL), {:.2} made: that many fewer waits for the system's paging",
            per(reused),
            per(made)
        ),
    );
    v.what = format!(
        "over {frames} frames: {}; {let_go} freed with the pool full; {replaced} indirect argument buffers replaced mid-list given back at the reset",
        parts.join("; ")
    );
    v.cause = if per(made) >= WARN_A_FRAME {
        "more host lists alive at once than the pool keeps for, or new lists outpace those that go".into()
    } else {
        "buffers a list that went gave back: no new allocation, so no queue waits for the paging".into()
    };
    v.confidence = 0.6;
    if let (Some(a), Some(b)) = (tallies.first(), tallies.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.next.push("compare card_held and card_between_lists_us by MUD_AB phase (MUD_AB=<s>,MUD_SMALL_POOL with MUD_SHADER_COSTS=1)".into());
    v.key = "speed:small_pool".into();
    vec![v]
}

/// One verdict where the drawing queue's waits for our copy queues were
/// held for its next call (rewrite Phase E S2, `MUD_WAIT_IF_NEEDED`): how
/// many were left out as the copy was done, against waited for on the queue.
pub fn wait_if_needed(view: &View<'_>) -> Vec<Verdict> {
    let tallies: Vec<_> = view.events_of(EventKind::WaitIfNeeded).collect();
    if tallies.is_empty() {
        return Vec::new();
    }
    let frames = frames_of(tallies.iter().copied());
    let sum = |i: usize| -> u64 { tallies.iter().map(|e| e.p[i]).sum() };
    let (held, skipped, issued, upq) = (sum(0), sum(1), sum(2), sum(3));
    let per = |n: u64| n as f64 / frames as f64;
    let share = skipped as f64 / (skipped + issued).max(1) as f64 * 100.0;
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "{:.2} copy-queue waits a frame left out as the copy was done (MUD_WAIT_IF_NEEDED, {share:.0} %), {:.2} still waited for on the drawing queue",
            per(skipped),
            per(issued)
        ),
    );
    v.what = format!("over {frames} frames: {held} waits held at the copies' sends ({upq} of the up queue), {skipped} left out at the next call, {issued} issued there");
    v.cause = if share >= 50.0 {
        "the copies go well ahead of the drawing queue's call of the lists that read them: no Wait splits its submissions there".into()
    } else {
        "the drawing queue's call follows the copy too closely for it to be done: the Wait goes on the queue as before, only later".into()
    };
    v.confidence = 0.6;
    if let (Some(a), Some(b)) = (tallies.first(), tallies.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.next.push("compare card_between_lists_us and card_held by MUD_AB phase (MUD_AB=<s>,MUD_WAIT_IF_NEEDED with MUD_SHADER_COSTS=1)".into());
    v.key = "speed:wait_if_needed".into();
    vec![v]
}

/// The card held at queue waits a frame from which a verdict warns, ms.
const HELD_WARN_MS: f64 = 0.5;

/// One verdict where the card's costs were measured (`MUD_SHADER_COSTS`):
/// how long a frame the card held sent lists at queue waits (the paging
/// fence, another queue), against the time between lists. A Radeon GPU
/// Profiler capture showed 2.4-35 ms waits at the paging fence, but its
/// frames were 144-364 ms hitches (the capture's own work): this is the
/// ordinary run's number. A warning from [`HELD_WARN_MS`].
pub fn card_held(view: &View<'_>) -> Vec<Verdict> {
    let windows: Vec<_> = view.events_of(EventKind::CardHeld).filter(|e| e.aux & 0x7fff > 0).collect();
    if windows.is_empty() {
        return Vec::new();
    }
    let frames = frames_of(windows.iter().copied());
    // (Per-frame values weighed by each window's frames.)
    let mean = |i: usize, scale: f64| {
        windows.iter().map(|e| e.p[i] as f64 * f64::from(e.aux & 0x7fff)).sum::<f64>() / frames as f64 / scale
    };
    let (held_ms, held_n, between_ms, in_hand_ms) = (mean(0, 1000.0), mean(1, 100.0), mean(2, 1000.0), mean(3, 1000.0));
    let severity = if held_ms >= HELD_WARN_MS { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!("the card held sent lists at queue waits {held_ms:.2} ms a frame ({held_n:.1} waits of 200 µs or more; between lists {between_ms:.2} ms)"),
    );
    v.what = format!(
        "over {frames} measured frames: between lists {between_ms:.2} ms a frame, {in_hand_ms:.2} of it with the list in hand; \
         gaps of 200 µs or more with the list in hand {held_ms:.2} ms ({held_n:.1} a frame)"
    );
    v.cause = if held_ms >= HELD_WARN_MS {
        "the queue had the list and waited: the system's paging fence (new allocations, residency, tile mappings) or another queue's \
         fence; see new_memory and the copy queues"
            .into()
    } else {
        "no queue waits of note: the time between lists is changes of list and the line's calls coming late, not the paging fence".into()
    };
    v.confidence = 0.6;
    if let (Some(a), Some(b)) = (windows.first(), windows.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.next.push("a profiler capture's queue waits are its own: compare with this run's number, not the capture's frames".into());
    v.key = "speed:card_held".into();
    vec![v]
}
#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::schema::EventRec;

    fn ev(kind: EventKind, frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 1000, frame, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_the_events() {
        assert!(new_memory(&view(&[])).is_empty());
        assert!(upload_pool(&view(&[])).is_empty());
    }

    #[test]
    fn new_memory_warns_from_half_an_allocation_a_frame() {
        let e = [ev(EventKind::NewMemory, 48, 48, [150, 147, 7, 0]), ev(EventKind::NewMemory, 96, 48, [140, 138, 7, 0])];
        let v = new_memory(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.starts_with("3.02 new allocations a frame"), "{}", v[0].title);
        assert!(v[0].what.contains("ledger slot 7") && v[0].what.contains("made 285 of them"), "{}", v[0].what);
        let e = [ev(EventKind::NewMemory, 480, 480, [12, 5, 3, 0])];
        assert_eq!(new_memory(&view(&e))[0].severity, Severity::Info);
        // (Made with no frame since: loading, not counted.)
        let e = [ev(EventKind::NewMemory, 1, 0, [900, 900, 3, 0])];
        assert!(new_memory(&view(&e)).is_empty());
    }

    #[test]
    fn card_held_weighs_by_frames_and_warns_from_half_a_ms() {
        assert!(card_held(&view(&[])).is_empty());
        let e = [ev(EventKind::CardHeld, 100, 100, [100, 50, 3000, 1400]), ev(EventKind::CardHeld, 200, 300, [300, 160, 3000, 1400])];
        let v = card_held(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("0.25 ms a frame (1.3 waits") && v[0].title.contains("between lists 3.00 ms"), "{}", v[0].title);
        let e = [ev(EventKind::CardHeld, 100, 100, [2500, 600, 6000, 3000])];
        assert_eq!(card_held(&view(&e))[0].severity, Severity::Warning);
    }

    #[test]
    fn the_pool_weighs_taken_against_made() {
        let e = [ev(EventKind::UploadPool, 48, 48, [140, 4, 0, 2048]), ev(EventKind::UploadPool, 96, 48, [146, 0, 1, 4096])];
        let v = upload_pool(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("2.98 list uploads a frame") && v[0].title.contains("0.04 made (1 %)"), "{}", v[0].title);
        assert!(v[0].what.contains("the most kept 4.0 MB"), "{}", v[0].what);
        let e = [ev(EventKind::UploadPool, 48, 48, [10, 100, 90, 64])];
        assert_eq!(upload_pool(&view(&e))[0].severity, Severity::Warning);
    }

    #[test]
    fn new_memory_names_the_next_maker() {
        let second = 4 | 30 << 32;
        let e = [ev(EventKind::NewMemory, 48, 48, [150, 100, 7, second]), ev(EventKind::NewMemory, 96, 48, [140, 100, 7, second])];
        let v = new_memory(&view(&e));
        assert!(v[0].what.contains("the next maker (slot 3) made 60"), "{}", v[0].what);
    }

    #[test]
    fn the_small_pool_weighs_taken_against_made_by_maker() {
        assert!(small_pool(&view(&[])).is_empty());
        let pack = crate::payload::pack_u32x2;
        let e = [ev(EventKind::SmallPool, 48, 48, [pack(40, 2), pack(10, 0), pack(0, 0), 0]), ev(EventKind::SmallPool, 96, 48, [pack(46, 0), 0, 0, pack(1, 5)])];
        let v = small_pool(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("1.00 of a host list's own small buffers a frame taken again") && v[0].title.contains("0.02 made"), "{}", v[0].title);
        assert!(v[0].what.contains("budgets 86 taken again, 2 made; indirect arguments 10 taken again, 0 made; 1 freed"), "{}", v[0].what);
        assert!(v[0].what.contains("5 indirect argument buffers replaced mid-list"), "{}", v[0].what);
        assert!(!v[0].what.contains("timestamps"), "{}", v[0].what);
        let e = [ev(EventKind::SmallPool, 48, 48, [0, 0, pack(0, 96), 0])];
        assert_eq!(small_pool(&view(&e))[0].severity, Severity::Warning);
    }

    #[test]
    fn held_copy_waits_weigh_left_out_against_issued() {
        assert!(wait_if_needed(&view(&[])).is_empty());
        let e = [ev(EventKind::WaitIfNeeded, 48, 48, [110, 100, 10, 0]), ev(EventKind::WaitIfNeeded, 96, 48, [110, 92, 18, 4])];
        let v = wait_if_needed(&view(&e));
        assert!(v[0].title.starts_with("2.00 copy-queue waits a frame left out") && v[0].title.contains("(MUD_WAIT_IF_NEEDED, 87 %), 0.29 still"), "{}", v[0].title);
        assert!(v[0].what.contains("220 waits held at the copies' sends (4 of the up queue)"), "{}", v[0].what);
        assert!(v[0].cause.starts_with("the copies go well ahead"), "{}", v[0].cause);
    }
}
