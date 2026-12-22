//! Lane name-stalls (2026-12-22): the card's stalls named, and the
//! write-watch asking's waits with their holders.
//!
//! - `card_stalls` (660), from events 780 (`card_stall`, per stall frame),
//!   781 and 782 (once a second): each game frame whose card time stood 30
//!   ms or more over its usual (the 50-100 ms frames that make the 0.1 %
//!   low, the card idle inside them) named by what the drawing queue stood
//!   at in it: a copy queue of ours, the compute queue, the paging fence,
//!   another queue of ours, else the structure memory's tile mappings, new
//!   memory made resident on the CPU, or not named.
//! - `ask_waits` (661), from events 783 (once a second) and 784 (per wait of
//!   8 ms or more): where the asking's spikes wait (the pages another thread
//!   asks about, the ranges' lock, the journal, the guards) and who held it.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec, StrId};

/// The causes of event 780's aux bits 0-3 (the GPU crate's
/// `host::stallname::CAUSE_NAMES`, short).
pub const CAUSES: [&str; 7] = [
    "a copy queue of ours",
    "the compute queue",
    "the paging fence (new memory, EnqueueMakeResident)",
    "another queue of ours (the join)",
    "the structure memory's tile mappings (UpdateTileMappings, not timed)",
    "new memory made resident on the CPU (MakeResident)",
    "not named",
];
const UNNAMED: usize = 6;

/// The asking's places (event 784's `place`).
pub const PLACES: [&str; 5] = [
    "the pages another thread asks about (ASKING's condition)",
    "the ranges' lock (ASKING.0)",
    "the journal, to read",
    "the journal, to note in",
    "the guards alone",
];
/// The holders' classes.
const CLASSES: [&str; 4] = ["the line", "a kept thread", "another thread", "not known"];

fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

/// The stalls counted by cause (the cause's index). Pure.
pub fn by_cause(stalls: &[&EventRec]) -> [usize; 7] {
    let mut n = [0usize; 7];
    for e in stalls {
        n[usize::from(e.aux & 0xf).min(UNNAMED)] += 1;
    }
    n
}

/// The CMAC Engine's named-wait groups in its `stall_waits` events (its
/// `stall::NAMED_GROUPS`, said).
pub const CMAC_GROUPS: [&str; 4] = [
    "our line's card waits",
    "the title's fence waits (SetEventOnCompletion without an event)",
    "the line of flights (and a wide refresh's jobs)",
    "pipelines (waited for or made on the thread)",
];

/// Whether a `stall_waits`/`stall_waits_more` event is the CMAC Engine's:
/// one per hitch frame, with a text (the AMD engine's carry none).
fn is_cmac(e: &EventRec) -> bool {
    e.text != StrId::NONE.0
}

/// `card_stalls` (660) for the CMAC Engine's events: per hitch frame the
/// named waits that ended in it (781: per group `pack_u32x2(waits, µs)`;
/// 782: `pack_u32x2(waits, frame µs)`, `pack_u32x2(longest µs, its kind)`,
/// `pack_u32x2(1, named a fifth of the frame)`, `pack_u32x2(card µs, line
/// µs)`).
fn cmac_named_waits(waits: &[&EventRec], more: &[&EventRec]) -> Vec<Verdict> {
    let mut by = [[0u64; 2]; 4];
    for e in waits {
        for (b, p) in by.iter_mut().zip(e.p) {
            let [n, us] = unpack_u32x2(p);
            b[0] += n;
            b[1] += us;
        }
    }
    let frames = more.len().max(waits.len()) as u64;
    let named = more.iter().filter(|e| unpack_u32x2(e.p[2])[1] > 0).count();
    let frame_us: u64 = more.iter().map(|e| unpack_u32x2(e.p[0])[1]).sum();
    let longest = more.iter().map(|e| unpack_u32x2(e.p[1])).max_by_key(|l| l[0]).unwrap_or([0, 0]);
    let parts: Vec<String> = CMAC_GROUPS
        .iter()
        .zip(by)
        .filter(|(_, b)| b[0] > 0)
        .map(|(g, b)| format!("{g} {:.1} ms in {} waits", b[1] as f64 / 1000.0, b[0]))
        .collect();
    let top = (0..4).max_by_key(|&i| by[i][1]).unwrap_or(0);
    let all_us: u64 = by.iter().map(|b| b[1]).sum();
    let mut v = Verdict::new(
        if named > 0 { Severity::Warning } else { Severity::Info },
        format!(
            "Hitch frames' named waits: {frames} hitch frames ({:.1} ms), {named} with named waits a fifth of the frame or more; {}",
            frame_us as f64 / 1000.0,
            if parts.is_empty() { "no named wait ended in them".to_owned() } else { parts.join(", ") }
        ),
    );
    v.what = "The CMAC Engine names its threads' waits (the stall watcher's slots) and times the long ones while the \
              black box records: our line's card waits, the title's fence waits, the line of flights, pipelines. On each \
              hitch frame the waits that ended in it are sent. Locks and the guards' handler are not timed."
        .into();
    v.cause = if all_us == 0 {
        "no named wait: the title's own threads, or a lock (the stall watcher's hitch lines name them)".into()
    } else {
        format!("most of it: {}; the longest wait {:.1} ms (stall::Doing {})", CMAC_GROUPS[top], longest[0] as f64 / 1000.0, longest[1])
    };
    v.confidence = 0.6;
    cite(&mut v, more);
    vec![v]
}

/// `card_stalls` (660).
pub fn card_stalls(view: &View<'_>) -> Vec<Verdict> {
    let (cmac_more, amd_more): (Vec<&EventRec>, Vec<&EventRec>) = view.events_of(EventKind::StallWaitsMore).partition(|e| is_cmac(e));
    if !cmac_more.is_empty() {
        let waits: Vec<&EventRec> = view.events_of(EventKind::StallWaits).filter(|e| is_cmac(e)).collect();
        return cmac_named_waits(&waits, &cmac_more);
    }
    let seconds = amd_more;
    let stalls: Vec<&EventRec> = view.events_of(EventKind::CardStall).collect();
    if seconds.is_empty() && stalls.is_empty() {
        return Vec::new();
    }
    let waits: Vec<&EventRec> = view.events_of(EventKind::StallWaits).collect();
    let frames: u64 = seconds.iter().map(|e| u64::from(e.aux)).sum::<u64>().max(1);
    // The drawing queue's waits over the run, a frame.
    let mut stood = [0u64; 4];
    let mut given = [0u64; 4];
    for e in &waits {
        for i in 0..4 {
            let [n, us] = unpack_u32x2(e.p[i]);
            given[i] += n;
            stood[i] += us;
        }
    }
    let all_stalls: u64 = seconds.iter().map(|e| unpack_u32x2(e.p[2])[0]).sum();
    let longest = seconds.iter().map(|e| unpack_u32x2(e.p[1])).max_by_key(|l| l[0]).unwrap_or([0, 0]);
    let waits_line = format!(
        "drawing-queue waits pending when given, a frame: copy {:.2} ({:.2} ms stood at most), compute {:.2} ({:.2}), paging \
         {:.2} ({:.2}), other {:.2} ({:.2}); the longest stand {:.1} ms ({})",
        given[0] as f64 / frames as f64,
        stood[0] as f64 / 1000.0 / frames as f64,
        given[1] as f64 / frames as f64,
        stood[1] as f64 / 1000.0 / frames as f64,
        given[2] as f64 / frames as f64,
        stood[2] as f64 / 1000.0 / frames as f64,
        given[3] as f64 / frames as f64,
        stood[3] as f64 / 1000.0 / frames as f64,
        longest[0] as f64 / 1000.0,
        CAUSES[(longest[1] as usize).min(3)],
    );
    let mut v = Verdict::new(Severity::Info, String::new());
    v.what = "A stall is a game frame whose card time is 30 ms or more over its usual: the card idle inside the frame \
              (PresentMon's GPU wait 49-102 ms in the line chain's 50-100 ms frames). Every fence the drawing queue is \
              given to wait for is watched on the CPU: the queue stands at a wait at most from when the host fence passed \
              what was sent before it to when the waited fence passed. A stall is named by the largest stand in it and the \
              frame before (a third of the excess or more, 5 ms or more), else by tile mappings or MakeResident in the \
              two frames."
        .into();
    v.confidence = 0.7;
    if stalls.is_empty() {
        v.title = format!("No card stalls over {frames} frames; {waits_line}");
        v.cause = "no frame's card time stood 30 ms over its usual".into();
        cite(&mut v, &seconds);
        return vec![v];
    }
    let n = by_cause(&stalls);
    let mut parts: Vec<(usize, usize)> = n.iter().copied().enumerate().filter(|&(_, c)| c > 0).collect();
    parts.sort_by_key(|&(i, c)| (std::cmp::Reverse(c), i));
    let named: Vec<String> = parts.iter().map(|&(i, c)| format!("{c} {}", CAUSES[i])).collect();
    let worst = stalls.iter().max_by_key(|e| unpack_u32x2(e.p[0])[0]).copied();
    let worst_line = worst.map_or(String::new(), |e| {
        let [card, usual] = unpack_u32x2(e.p[0]);
        let [copy, compute] = unpack_u32x2(e.p[1]);
        let [paging, other] = unpack_u32x2(e.p[2]);
        let [maps, resident] = unpack_u32x2(e.p[3]);
        format!(
            "; the worst {:.1} ms on the card (usual {:.1}), line fence wait {} ms: stood at copy {:.1} / compute {:.1} / \
             paging {:.1} / other {:.1} ms, {maps} tile mapping calls, MakeResident {:.1} ms: {}",
            card as f64 / 1000.0,
            usual as f64 / 1000.0,
            e.aux >> 4,
            copy as f64 / 1000.0,
            compute as f64 / 1000.0,
            paging as f64 / 1000.0,
            other as f64 / 1000.0,
            resident as f64 / 1000.0,
            CAUSES[usize::from(e.aux & 0xf).min(UNNAMED)],
        )
    });
    let total = stalls.len().max(all_stalls as usize);
    v.severity = Severity::Warning;
    v.title = format!("Card stalls: {total} frames, named {} ({} sent){worst_line}", named.join(", "), stalls.len());
    let top = parts[0].0;
    v.cause = format!("most stalls: {}; {waits_line}", CAUSES[top]);
    v.next.push(
        match top {
            0 => "the drawing queue stands at our copy queues' waits: MUD_WAIT_IF_NEEDED=1, or copy earlier (cmac's behind_copies)",
            1 => "the drawing queue stands at the compute queue: look at MUD_COMPUTE_QUEUE's plan",
            2 => "the paging fence: new memory made resident in the burst; pre-make the streaming pools resident (budget)",
            3 => "the join queue's wait: MUD_CQ_DIRECT_SIGNAL",
            4 => "A/B MUD_RT_COMMIT_WHOLE=1 (no structure memory mappings on the drawing queue)",
            5 => "MakeResident on the CPU in the burst: MUD_RESIDENT_ENQUEUE or keep the memory resident",
            _ => "not one of our waits, mappings or new memory: evictions or the title's own (an RGP capture of a stall frame)",
        }
        .into(),
    );
    v.confidence = if top == UNNAMED { 0.5 } else { 0.75 };
    cite(&mut v, &stalls);
    vec![v]
}

/// `ask_waits` (661).
pub fn ask_waits(view: &View<'_>) -> Vec<Verdict> {
    let seconds: Vec<&EventRec> = view.events_of(EventKind::AskWaits).collect();
    let long: Vec<&EventRec> = view.events_of(EventKind::AskWaitLong).collect();
    if seconds.is_empty() && long.is_empty() {
        return Vec::new();
    }
    // µs by place over the run, and the line's.
    let mut us = [0u64; 5];
    let mut line = 0u64;
    for e in &seconds {
        let [_, ranges] = unpack_u32x2(e.p[0]);
        let [lock, read] = unpack_u32x2(e.p[1]);
        let [write, guards] = unpack_u32x2(e.p[2]);
        us[0] += ranges;
        us[1] += lock;
        us[2] += read;
        us[3] += write;
        us[4] += guards;
        line += unpack_u32x2(e.p[3])[0];
    }
    let mut v = Verdict::new(Severity::Info, String::new());
    v.what = "The write-watch asking's places a thread waits at (the pages another thread asks about, the ranges' lock, the \
              journal, the guards), each with the holder noted as the wait began: the thread and where it took the place."
        .into();
    v.confidence = 0.8;
    let sums = format!(
        "waits over the run: pages asked about {:.1} ms, ranges' lock {:.1}, journal read {:.1}, journal note {:.1}, guards \
         {:.1}; the line's {:.1} ms",
        us[0] as f64 / 1000.0,
        us[1] as f64 / 1000.0,
        us[2] as f64 / 1000.0,
        us[3] as f64 / 1000.0,
        us[4] as f64 / 1000.0,
        line as f64 / 1000.0
    );
    if long.is_empty() {
        v.title = format!("No asking wait of 8 ms or more; {sums}");
        v.cause = "the asking spikes did not wait at these places in this run".into();
        cite(&mut v, &seconds);
        return vec![v];
    }
    // By place and holder: count and µs.
    let mut by: Vec<((u64, u64), usize, u64, Option<StrId>)> = Vec::new();
    for e in &long {
        let key = (e.p[2].min(4), unpack_u32x2(e.p[1])[1].min(3));
        let wait = unpack_u32x2(e.p[0])[0];
        match by.iter_mut().find(|b| b.0 == key) {
            Some(b) => {
                b.1 += 1;
                b.2 += wait;
            }
            None => by.push((key, 1, wait, Some(StrId(e.text)))),
        }
    }
    by.sort_by_key(|b| std::cmp::Reverse(b.2));
    let list: Vec<String> = by
        .iter()
        .map(|((place, class), n, wait, _)| {
            format!("{n} at {} held by {} ({:.1} ms)", PLACES[*place as usize], CLASSES[*class as usize], *wait as f64 / 1000.0)
        })
        .collect();
    let top = &by[0];
    let sample = top.3.and_then(|id| view.string(id)).map_or(String::new(), |s| format!("; e.g. \"{s}\""));
    v.severity = Severity::Warning;
    v.title = format!("Asking waits of 8 ms or more: {}{sample}", list.join(", "));
    v.cause = format!("the longest waits are at {} held by {}; {sums}", PLACES[top.0.0 as usize], CLASSES[top.0.1 as usize]);
    v.next.push(
        match top.0.0 {
            0 => "another thread's asking holds the pages (hold_all waits for every asking): MUD_ASK_ONE=0, or narrow that thread's hold",
            1 => "the ranges' lock itself: look at what holds ASKING.0 long",
            2 | 3 => "the journal's lock: MUD_PORT_JOURNAL=1 (readers no longer wait for noters)",
            _ => "the guards' lock (detector guard_lock): MUD_GUARD_VIEW_HOLD",
        }
        .into(),
    );
    cite(&mut v, &long);
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::pack_u32x2;

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    fn stall(id: u64, card: u64, copy: u64, cause: u16) -> EventRec {
        EventRec {
            id,
            us: id * 1_000_000,
            frame: (id * 60) as u32,
            kind: EventKind::CardStall as u16,
            aux: cause | 60 << 4,
            p: [pack_u32x2(card, 18_000), pack_u32x2(copy, 0), pack_u32x2(0, 0), pack_u32x2(0, 0)],
            ..Default::default()
        }
    }

    fn second(id: u64, stalls: u64) -> Vec<EventRec> {
        vec![
            EventRec {
                id,
                us: id * 1_000_000,
                kind: EventKind::StallWaits as u16,
                aux: 60,
                p: [pack_u32x2(120, 30_000), 0, pack_u32x2(6, 500), 0],
                ..Default::default()
            },
            EventRec {
                id: id + 1,
                us: id * 1_000_000,
                kind: EventKind::StallWaitsMore as u16,
                aux: 60,
                p: [pack_u32x2(126, 300), pack_u32x2(2_000, 0), pack_u32x2(stalls, stalls), 0],
                ..Default::default()
            },
        ]
    }

    #[test]
    fn no_stalls_is_info_with_the_waits() {
        let e = second(1, 0);
        let v = card_stalls(&view(&e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("No card stalls") && v[0].title.contains("copy 2.00"), "{}", v[0].title);
    }

    #[test]
    fn stalls_are_counted_by_cause_and_the_worst_told() {
        let mut e = second(1, 3);
        e.push(stall(10, 100_600, 62_000, 0));
        e.push(stall(11, 66_000, 40_000, 0));
        e.push(stall(12, 79_000, 0, UNNAMED as u16));
        assert_eq!(by_cause(&e.iter().filter(|e| e.kind == EventKind::CardStall as u16).collect::<Vec<_>>())[0], 2);
        let v = card_stalls(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("2 a copy queue of ours, 1 not named"), "{}", v[0].title);
        assert!(v[0].title.contains("the worst 100.6 ms") && v[0].title.contains("line fence wait 60 ms"), "{}", v[0].title);
        assert!(v[0].next[0].contains("MUD_WAIT_IF_NEEDED"));
        assert!(card_stalls(&view(&[])).is_empty());
    }

    /// The CMAC Engine's events (a text, one per hitch frame) get their own
    /// verdict by group.
    #[test]
    fn the_cmac_engines_named_waits_are_told_by_group() {
        let hitch = |id: u64, card_us: u64, pipes_us: u64| {
            vec![
                EventRec {
                    id,
                    kind: EventKind::StallWaits as u16,
                    aux: 1,
                    text: 7,
                    p: [pack_u32x2(u64::from(card_us > 0), card_us), 0, 0, pack_u32x2(2, pipes_us)],
                    ..Default::default()
                },
                EventRec {
                    id: id + 1,
                    kind: EventKind::StallWaitsMore as u16,
                    aux: 1,
                    text: 7,
                    p: [
                        pack_u32x2(3, 100_000),
                        pack_u32x2(card_us.max(pipes_us), 7),
                        pack_u32x2(1, u64::from((card_us + pipes_us) * 5 >= 100_000)),
                        0,
                    ],
                    ..Default::default()
                },
            ]
        };
        let mut e = hitch(1, 40_000, 2_000);
        e.extend(hitch(3, 0, 1_000));
        let v = card_stalls(&view(&e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("2 hitch frames") && v[0].title.contains("1 with named waits"), "{}", v[0].title);
        assert!(v[0].title.contains("our line's card waits 40.0 ms in 1 waits"), "{}", v[0].title);
        assert!(v[0].cause.contains("our line's card waits") && v[0].cause.contains("40.0 ms"), "{}", v[0].cause);
    }

    fn long(id: u64, place: u64, class: u64, us: u64) -> EventRec {
        EventRec {
            id,
            us: id * 1000,
            kind: EventKind::AskWaitLong as u16,
            aux: place as u16 | (class as u16) << 4,
            p: [pack_u32x2(us, 30_000), pack_u32x2(77, class), place, 0],
            ..Default::default()
        }
    }

    #[test]
    fn asking_waits_name_place_and_holder() {
        let sec = EventRec {
            id: 1,
            kind: EventKind::AskWaits as u16,
            p: [pack_u32x2(2, 30_000), pack_u32x2(10, 0), pack_u32x2(500, 0), pack_u32x2(29_000, 18_000)],
            ..Default::default()
        };
        let v = ask_waits(&view(std::slice::from_ref(&sec)));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("pages asked about 30.0 ms"), "{}", v[0].title);
        let e = vec![sec, long(2, 0, 2, 18_000), long(3, 0, 2, 12_000), long(4, 3, 1, 9_000)];
        let v = ask_waits(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.starts_with("Asking waits of 8 ms or more: 2 at the pages another thread asks about"), "{}", v[0].title);
        assert!(v[0].title.contains("held by another thread (30.0 ms)") && v[0].title.contains("1 at the journal, to note in"), "{}", v[0].title);
        assert!(v[0].next[0].contains("MUD_ASK_ONE"));
    }
}
