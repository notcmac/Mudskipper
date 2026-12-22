//! Lane rw-stuckslot (2026-12-20): textures found changed and never
//! uploaded again.
//!
//! In about 28 % of launches one 512x512 BC1 texture DirectStorage writes
//! was found changed every 4 frames, for hundreds to thousands of frames,
//! against the same upload, and never uploaded again: its slot showed the
//! memory's earlier bytes. The GPU crate's `draw::found_fate` tells each
//! slot's finds in a row with no re-upload (`found_dropped`, 285, at 1, 2,
//! 4, 8, ... in a row) and the fates once a second (`found_fate_tally`,
//! 286).
//!
//! `found_never_acted` ([`never_acted`], detector 180): Warning when a slot
//! was found changed [`WARN_FINDS`] or more times in a row with no re-upload
//! (Problem from [`PROBLEM_FINDS`]), naming the worst slot, what the pass
//! did instead, and the kernel's answers (`MUD_FOUND_MAPPED_ASK`).
//!
//! Lane rw-stuck2: the fates 10-12 (no texture view, the host's own, host
//! slot not made) and `found_stale_record` ([`stale_record`], detector 195,
//! event `found_fix_tally` 300).

use super::{Severity, Step, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::EventKind;

/// Finds in a row with no re-upload from which a slot is said (the GPU
/// crate's `found_fate::STREAK_WARN`).
pub const WARN_FINDS: u64 = 16;
/// Finds in a row from which it is a problem: about 17 s at 4 frames a find
/// and 60 frames a second.
pub const PROBLEM_FINDS: u64 = 256;

/// The GPU crate's `found_fate::FATE_NAMES`, by code.
pub const FATE_NAMES: [&str; 13] = [
    "uploaded",
    "same bytes",
    "handed to the lists",
    "memory away",
    "levels not all there",
    "partly uploaded, no more there",
    "no room",
    "pass ended first",
    "held (read on its way, unwritten, zeros)",
    "other",
    "no texture view there any more",
    "the host's own texture (or no host copy)",
    "host slot not made",
];

fn fate_name(code: u64) -> &'static str {
    FATE_NAMES.get(code as usize).copied().unwrap_or("other")
}

/// `found_never_acted`: see the file.
pub fn never_acted(view: &View<'_>) -> Vec<Verdict> {
    // The worst finds in a row of each slot (by slot and address).
    let mut worst: std::collections::BTreeMap<(u64, u64), &crate::schema::EventRec> = Default::default();
    for e in view.events_of(EventKind::FoundDropped) {
        let best = worst.entry((e.p[0], e.p[1])).or_insert(e);
        if e.p[2] > best.p[2] {
            *best = e;
        }
    }
    let mut stuck: Vec<_> = worst.into_values().filter(|e| e.p[2] >= WARN_FINDS).collect();
    if stuck.is_empty() {
        return Vec::new();
    }
    stuck.sort_by(|a, b| b.p[2].cmp(&a.p[2]).then(a.us.cmp(&b.us)));
    let top = stuck[0];
    let (mut acted, mut dropped, mut whole, mut partly) = (0u64, 0u64, 0u64, 0u64);
    for e in view.events_of(EventKind::FoundFateTally) {
        let [w, p] = unpack_u32x2(e.p[2]);
        acted += e.p[0];
        dropped += e.p[1];
        whole += w;
        partly += p;
    }
    let severity = if top.p[2] >= PROBLEM_FINDS { Severity::Problem } else { Severity::Warning };
    let mut v = Verdict::new(
        severity,
        format!(
            "a texture was found changed {}+ times in a row and never uploaded again (slot {}: {})",
            top.p[2],
            top.p[0],
            fate_name(top.p[3])
        ),
    );
    v.what = format!(
        "{} slot(s) found changed {WARN_FINDS} or more times in a row against the same upload with no re-upload; the worst, slot {} at \
         {:#x}, {} times, the pass each time: {}; looks that found a change, in the window: {acted} brought up to date, {dropped} left as \
         they showed; the kernel asked of those whose memory read not all mapped (MUD_FOUND_MAPPED_ASK): {whole} all there, {partly} not",
        stuck.len(),
        top.p[0],
        top.p[1],
        top.p[2],
        fate_name(top.p[3]),
    );
    v.cause = match top.p[3] {
        4 if partly > 0 => "its memory is not all mapped and no level of it is all there, by the kernel too: the slot shows its last \
                            whole upload until the rest arrives"
            .into(),
        4 => "its memory reads not all mapped by our records (the pager's arena, the views of physical pages) and no level of it is \
              all there, so the pass leaves it as it shows; the kernel was not asked or found it all there"
            .into(),
        3 => "its memory reads unmapped: the slot is let go and the change found again when it comes back".into(),
        6 => "the card has no room for its copy".into(),
        7 => "the pass ends (its budget or piece) before it uploads it".into(),
        5 => "it was uploaded in part after its whole upload and kept the whole upload's record, so each look compares the memory, \
              part of it gone, with the whole fingerprint (MUD_PARTLY_FORGETS_WHOLE drops that record)"
            .into(),
        10 => "its slot holds no texture view any more (freed), and the texture cleaner's marks put it back at each write of the \
               memory (MUD_FOUND_GONE_FORGETS makes the cleaner forget it): nothing draws it"
            .into(),
        _ => "the look found the change and the pass left the slot as it showed".into(),
    };
    v.confidence = if top.p[3] == 4 { 0.7 } else { 0.5 };
    if top.p[3] == 4 && view.default_on_was_off("MUD_FOUND_MAPPED_ASK", "found_mapped_ask") {
        v.next.push("MUD_FOUND_MAPPED_ASK was off: run with it on (the default)".into());
    }
    if top.p[3] == 5 && view.default_on_was_off("MUD_PARTLY_FORGETS_WHOLE", "partly_forgets_whole") {
        v.next.push("MUD_PARTLY_FORGETS_WHOLE was off: run with it on (the default)".into());
    }
    if top.p[3] == 10 && view.default_on_was_off("MUD_FOUND_GONE_FORGETS", "found_gone_forgets") {
        v.next.push("MUD_FOUND_GONE_FORGETS was off: run with it on (the default)".into());
    }
    if top.p[3] == 4 {
        v.next.push(
            "Compare what our records (crate::texture::mapped_bytes) and the kernel say of its memory: \
             crates/mudskipper-gpu/src/draw/found_fate.rs"
                .into(),
        );
    }
    v.next.push("Grep the run log for the slot's LATE FIND lines and 'found changed again and again'".into());
    v.us = (top.us, stuck.iter().map(|e| e.us).max().unwrap_or(top.us));
    v.frames = (top.frame.into(), top.frame.into());
    v.events = stuck.iter().take(8).map(|e| e.id).collect();
    for e in stuck.iter().take(4) {
        v.steps.push(Step {
            us: e.us,
            frame: e.frame.into(),
            text: format!("slot {} at {:#x}: {} finds in a row, {}", e.p[0], e.p[1], e.p[2], fate_name(e.p[3])),
        });
    }
    v.steps.sort_by_key(|s| s.us);
    v.key = format!("found_never_acted:{}", top.p[0]);
    vec![v]
}

/// `found_stale_record` (detector 195, lane rw-stuck2): Warning when looks
/// found a change against the whole-upload record of a slot uploaded in part
/// since (`found_fix_tally`'s `stale`): that record no longer tells what the
/// slot shows, so each such look is a find of nothing (play-1797771524 slot
/// 47662). None with `MUD_PARTLY_FORGETS_WHOLE` on; with it on, a path that
/// uploads in part without the queue's `partly`.
pub fn stale_record(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::FoundFixTally).collect();
    let (mut forgot_whole, mut forgot_gone, mut stale) = (0u64, 0u64, 0u64);
    let mut first = None;
    let mut switch_on = false;
    for e in &events {
        forgot_whole += e.p[0];
        forgot_gone += e.p[1];
        stale += e.p[2];
        if e.p[2] > 0 && first.is_none() {
            first = Some(*e);
        }
        switch_on |= e.aux & 1 != 0;
    }
    let Some(first) = first else {
        return Vec::new();
    };
    let last = events.iter().rev().find(|e| e.p[2] > 0).unwrap_or(&first);
    let mut v = Verdict::new(
        Severity::Warning,
        format!("{stale} looks found a texture changed against the record of a whole upload a part upload outlived"),
    );
    v.what = format!(
        "{stale} looks found a change against a slot's whole-upload record although the slot was uploaded in part since; whole \
         records dropped at a part upload: {forgot_whole}; slots with no texture view the cleaner forgot: {forgot_gone}"
    );
    v.cause = if switch_on {
        "MUD_PARTLY_FORGETS_WHOLE was on: a path uploads in part without the queue's partly (HostHeap::texture_slot_done with \
         again), or puts the whole record back after it"
            .into()
    } else {
        "MUD_PARTLY_FORGETS_WHOLE was off: a slot uploaded in part keeps its whole upload's record".into()
    };
    v.confidence = if switch_on { 0.5 } else { 0.9 };
    if !switch_on {
        v.next.push("Run with MUD_PARTLY_FORGETS_WHOLE on (the default)".into());
    }
    v.next.push("crates/mudskipper-gpu/src/descriptor/host/texture_queue.rs (partly, forget_whole, recheck)".into());
    v.us = (first.us, last.us);
    v.frames = (first.frame.into(), last.frame.into());
    v.events = events.iter().filter(|e| e.p[2] > 0).take(8).map(|e| e.id).collect();
    v.key = "found_stale_record".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::{Source, View};
    use crate::payload::pack_u32x2;
    use crate::schema::EventRec;

    fn ev(id: u64, kind: EventKind, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1000, frame: id as u32, kind: kind as u16, p, ..EventRec::default() }
    }

    fn view<'a>(events: &'a [EventRec]) -> View<'a> {
        View { frames: &[], events, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn few_finds_in_a_row_say_nothing() {
        assert!(never_acted(&view(&[])).is_empty());
        let events = [
            ev(1, EventKind::FoundDropped, [34_687, 0x1c_5cc2_e000, 1, 4]),
            ev(2, EventKind::FoundDropped, [34_687, 0x1c_5cc2_e000, 8, 4]),
        ];
        assert!(never_acted(&view(&events)).is_empty());
    }

    /// play-1797742419's slot 51173: thousands of finds, left as it showed
    /// each time for want of levels all there.
    #[test]
    fn the_stuck_slot_is_named_with_its_fate() {
        let events = [
            ev(1, EventKind::FoundDropped, [34_687, 0x1c_5cc2_e000, 16, 4]),
            ev(2, EventKind::FoundDropped, [51_173, 0x18_84c3_0000, 16, 4]),
            ev(3, EventKind::FoundDropped, [51_173, 0x18_84c3_0000, 2048, 4]),
            ev(4, EventKind::FoundFateTally, [900, 113, pack_u32x2(0, 0), 113]),
        ];
        let out = never_acted(&view(&events));
        assert_eq!(out.len(), 1);
        let v = &out[0];
        assert_eq!(v.severity, Severity::Problem);
        assert!(v.title.contains("2048+ times") && v.title.contains("slot 51173"), "{}", v.title);
        assert!(v.title.contains("levels not all there"), "{}", v.title);
        assert!(v.what.starts_with("2 slot(s)"), "{}", v.what);
        assert!(v.what.contains("900 brought up to date, 113 left"), "{}", v.what);
        assert!(v.cause.contains("our records"), "{}", v.cause);
        assert_eq!(v.key, "found_never_acted:51173");
        assert_eq!(v.events, vec![3, 1]);
    }

    /// play-1797771524 slot 47662 and play-1797771992 slot 1093179: the fates
    /// lane rw-stuck2 named, each with its cause.
    #[test]
    fn the_new_fates_are_named_with_their_cause() {
        let events = [ev(1, EventKind::FoundDropped, [47_662, 0x19_bd2a_8000, 256, 5])];
        let v = &never_acted(&view(&events))[0];
        assert!(v.title.contains("partly uploaded, no more there"), "{}", v.title);
        assert!(v.cause.contains("MUD_PARTLY_FORGETS_WHOLE"), "{}", v.cause);
        let events = [ev(1, EventKind::FoundDropped, [1_093_179, 0xe_2980_0000, 32, 10])];
        let v = &never_acted(&view(&events))[0];
        assert!(v.title.contains("no texture view there any more"), "{}", v.title);
        assert!(v.cause.contains("MUD_FOUND_GONE_FORGETS"), "{}", v.cause);
    }

    #[test]
    fn a_stale_whole_record_is_said_with_the_switch() {
        let mut fix = ev(1, EventKind::FoundFixTally, [3, 2, 0, 0]);
        fix.aux = 3;
        assert!(stale_record(&view(&[fix])).is_empty(), "the fixes alone say nothing");
        let mut stale = ev(2, EventKind::FoundFixTally, [0, 0, 409, 0]);
        let v = &stale_record(&view(&[fix, stale]))[0];
        assert_eq!(v.severity, Severity::Warning);
        assert!(v.what.starts_with("409 looks"), "{}", v.what);
        assert!(v.what.contains("dropped at a part upload: 3"), "{}", v.what);
        assert!(v.cause.contains("was on"), "{}", v.cause);
        assert_eq!(v.events, vec![2]);
        stale.aux = 0;
        let v = &stale_record(&view(&[stale]))[0];
        assert!(v.cause.contains("was off"), "{}", v.cause);
        assert!(v.next.iter().any(|n| n.contains("MUD_PARTLY_FORGETS_WHOLE")), "{:?}", v.next);
    }

    #[test]
    fn the_kernel_agreeing_says_the_memory_is_away() {
        let events = [
            ev(1, EventKind::FoundDropped, [7, 0x1000, 32, 4]),
            ev(2, EventKind::FoundFateTally, [0, 32, pack_u32x2(0, 32), 32]),
        ];
        let v = &never_acted(&view(&events))[0];
        assert_eq!(v.severity, Severity::Warning);
        assert!(v.cause.contains("by the kernel too"), "{}", v.cause);
        assert!(v.what.contains("0 all there, 32 not"), "{}", v.what);
    }
}
