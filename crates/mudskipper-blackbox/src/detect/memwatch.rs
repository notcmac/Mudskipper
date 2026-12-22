//! Lane m-mem (2026-12-22): the memory watch's seconds (the GPU crate's
//! `memwatch`, events 570-573) turned into verdicts.
//!
//! - `ram_stalls` (460): page faults, big blocks and mimalloc's commits and
//!   purges per second, in the seconds that held a hitch against the rest.
//! - `big_block_callers` (461): who asked for blocks of 16 MiB and more.
//! - `vram_driver_split` (462): the ledger's "unknown" of the card's memory
//!   beside what the kernel counts for us (allocations, aperture, the
//!   driver's system memory), first second against the last and the peak.
//! - `card_others` (463): other programs' use of the card each second, its
//!   peak, who holds it, and what the watch itself cost.
//! - `vram_room` (464, lane fx-mem): the seconds a budget line bound, what
//!   the aim's sweeps let go and what was made again.

use super::{Severity, Verdict, View, hitch};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{EventKind, EventRec};

/// Hard faults a second in the hitches' seconds from which the RAM side is
/// named a cause (with [`RATIO`] over the other seconds).
const HARD_FLOOR: f64 = 50.0;
/// How many times the other seconds' rate a hitch second's must be.
const RATIO: f64 = 2.0;

/// Per second sums of a quantity: in the seconds holding a hitch, in the
/// rest. Pure.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Split {
    pub hitch_secs: usize,
    pub other_secs: usize,
    pub hitch_mean: f64,
    pub other_mean: f64,
}

impl Split {
    fn ratio(&self) -> f64 {
        if self.other_mean <= 0.0 {
            if self.hitch_mean > 0.0 { f64::INFINITY } else { 1.0 }
        } else {
            self.hitch_mean / self.other_mean
        }
    }

    fn text(&self, what: &str) -> String {
        format!("{what} {:.0}/s in hitch seconds, {:.0}/s in the others", self.hitch_mean, self.other_mean)
    }
}

/// Which of `events` (by frame, each covering the frames since the one
/// before) holds each of `hitch_frames`: the first event at or after the
/// frame. Pure: indexes into `events`, marked.
pub fn hitch_seconds(events: &[&EventRec], hitch_frames: &[u64]) -> Vec<bool> {
    let mut marked = vec![false; events.len()];
    for &f in hitch_frames {
        if let Some(i) = events.iter().position(|e| u64::from(e.frame) >= f) {
            marked[i] = true;
        }
    }
    marked
}

/// [`Split`] of `value` over `events` by `marked`. Pure.
pub fn split(events: &[&EventRec], marked: &[bool], value: impl Fn(&EventRec) -> u64) -> Split {
    let (mut h, mut o) = ((0usize, 0u64), (0usize, 0u64));
    for (e, &m) in events.iter().zip(marked) {
        let at = if m { &mut h } else { &mut o };
        at.0 += 1;
        at.1 += value(e);
    }
    let mean = |(n, s): (usize, u64)| if n == 0 { 0.0 } else { s as f64 / n as f64 };
    Split { hitch_secs: h.0, other_secs: o.0, hitch_mean: mean(h), other_mean: mean(o) }
}

/// `ram_stalls` (460): from event `ram_stalls` (570) and the frames'
/// hitches: page faults (all and hard), big blocks made and given back, the
/// blocks of 16 MiB and more, mimalloc's commits and purges, each a second,
/// in the seconds that held a hitch against the others. Warns when hard
/// faults in the hitch seconds are at least [`HARD_FLOOR`] a second and
/// [`RATIO`] times the others'.
pub fn ram_stalls(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RamStalls).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let hitches: Vec<u64> = hitch::find(view.frames).into_iter().map(|(i, _)| view.frames[i].frame()).collect();
    let marked = hitch_seconds(&events, &hitches);
    let faults = split(&events, &marked, |e| unpack_u32x2(e.p[0])[0]);
    let hard = split(&events, &marked, |e| unpack_u32x2(e.p[0])[1]);
    let made = split(&events, &marked, |e| unpack_u32x2(e.p[1])[0]);
    let freed = split(&events, &marked, |e| unpack_u32x2(e.p[1])[1]);
    let huge = split(&events, &marked, |e| unpack_u32x2(e.p[2])[0]);
    let commit_mb = split(&events, &marked, |e| unpack_u16x4(e.p[3])[0]);
    let purge_mb = split(&events, &marked, |e| unpack_u16x4(e.p[3])[2]);
    let peak = events.iter().copied().max_by_key(|e| unpack_u32x2(e.p[0])[1]).unwrap_or(first);
    let own_us = |e: &EventRec| u64::from(e.aux & crate::schema::AUX_FRAMES);
    let cost_us = events.iter().map(|e| own_us(e)).max().unwrap_or(0);
    let cost = split(&events, &marked, own_us);
    let cost_mean = events.iter().map(|e| own_us(e)).sum::<u64>() / events.len() as u64;
    let named = hard.hitch_secs > 0 && hard.hitch_mean >= HARD_FLOOR && hard.ratio() >= RATIO;
    let mut v = Verdict::new(
        if named { Severity::Warning } else { Severity::Info },
        format!(
            "RAM side of stalls: {}; {}; over {} hitch seconds of {}",
            hard.text("hard faults"),
            faults.text("page faults"),
            hard.hitch_secs,
            events.len(),
        ),
    );
    v.what = format!(
        "{}; {}; {}; {} (MB); {} (MB). The most hard faults in a second: {} (frame {}). The sample's own cost: {} µs a second, at most {} µs ({}).",
        made.text("big blocks made by the system"),
        freed.text("given back"),
        huge.text("blocks of 16 MiB and more"),
        commit_mb.text("mimalloc committed"),
        purge_mb.text("mimalloc purged"),
        unpack_u32x2(peak.p[0])[1],
        peak.frame,
        cost_mean,
        cost_us,
        cost.text("µs"),
    );
    v.cause = if named {
        "the process read pages from disk in the seconds of its hitches: memory paged out or files mapped (RAM aim, trims, \
         windows let go and made again)"
            .into()
    } else if hitches.is_empty() {
        "no hitch frames recorded: the rates only".into()
    } else {
        "the hitch seconds read no more from disk than the others: the RAM side is not the stalls' cause".into()
    };
    v.confidence = if named { 0.6 } else { 0.5 };
    v.next.push("big blocks churn in hitch seconds: A/B MUD_RAM_TRIM=0 with a larger kept pool (A18-3); callers: big_block_callers".into());
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = std::iter::once(peak.id).chain(events.iter().zip(&marked).filter(|(_, m)| **m).take(7).map(|(e, _)| e.id)).collect();
    v.key = "memory:ram_stalls".into();
    vec![v]
}

/// One caller of a `big_block_callers` note: thread, blocks, MiB, site.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Caller {
    pub thread: String,
    pub blocks: u64,
    pub mib: u64,
    pub site: String,
}

/// A `big_block_callers` note (`thread|blocks|MiB|site;...`) read. Pure.
pub fn callers_of(note: &str) -> Vec<Caller> {
    note.split(';')
        .filter_map(|c| {
            let mut f = c.splitn(4, '|');
            let thread = f.next()?.trim();
            if thread.is_empty() {
                return None;
            }
            Some(Caller {
                thread: thread.to_owned(),
                blocks: f.next()?.trim().parse().ok()?,
                mib: f.next()?.trim().parse().ok()?,
                site: f.next().unwrap_or("").trim().to_owned(),
            })
        })
        .collect()
}

/// Callers summed by thread and site, the most MiB first. Pure.
pub fn sum_callers(all: impl IntoIterator<Item = Caller>) -> Vec<Caller> {
    let mut out: Vec<Caller> = Vec::new();
    for c in all {
        match out.iter_mut().find(|o| o.thread == c.thread && o.site == c.site) {
            Some(o) => {
                o.blocks += c.blocks;
                o.mib += c.mib;
            }
            None => out.push(c),
        }
    }
    out.sort_by(|a, b| b.mib.cmp(&a.mib).then(b.blocks.cmp(&a.blocks)).then_with(|| a.thread.cmp(&b.thread)));
    out
}

/// `big_block_callers` (461): from event `big_block_callers` (571): blocks
/// of 16 MiB and more asked of the allocator, in all and at the busiest
/// second, and from the notes (offline) who asked: the thread and the
/// return addresses past the allocator. Information only.
pub fn big_block_callers(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::BigBlockCallers).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let blocks: u64 = events.iter().map(|e| e.p[0]).sum();
    let bytes: u64 = events.iter().map(|e| e.p[1]).sum();
    let lost: u64 = events.iter().map(|e| e.p[3]).sum();
    let peak = events.iter().copied().max_by_key(|e| e.p[1]).unwrap_or(first);
    let callers = sum_callers(events.iter().filter_map(|e| view.note(e.id)).flat_map(callers_of));
    let top: Vec<String> = callers
        .iter()
        .take(6)
        .map(|c| format!("{} {} blocks {} MB{}", c.thread, c.blocks, c.mib, if c.site.is_empty() { String::new() } else { format!(" at {}", c.site) }))
        .collect();
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "Blocks of 16 MiB and more: {blocks} asked for, {} MB, over {} seconds; the busiest second {} blocks {} MB",
            bytes >> 20,
            events.len(),
            peak.p[0],
            peak.p[1] >> 20,
        ),
    );
    v.what = if top.is_empty() {
        "the callers are in the events' notes (offline reports only)".into()
    } else {
        format!("by caller: {}{}", top.join("; "), if lost > 0 { format!("; {lost} blocks' callers lost by the ring") } else { String::new() })
    };
    v.cause = "big blocks go to the system's virtual memory one by one (VirtualAlloc/VirtualFree), each a wait for the \
               address-space lock"
        .into();
    v.next.push("resolve the sites against the build's symbols; a kept pool for the top caller (A18-3)".into());
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = std::iter::once(peak.id).chain(events.iter().take(7).map(|e| e.id)).collect();
    v.key = "memory:big_block_callers".into();
    vec![v]
}

/// MiB of the card's own memory in use from which a second counts as in
/// the world for the unknown's first reading (the boot and the menu before
/// it hold next to nothing: every MB then reads as growth).
const WORLD_MB: i64 = 4096;

/// `vram_driver_split` (462): from event `vram_driver_split` (572): the
/// ledger's "unknown" (DXGI local less what the ledger notes, signed) at
/// the first second in the world ([`WORLD_MB`]), its peak after and the
/// last, less the timed runs' stamp slabs that grew with it (event
/// `stamp_slab_memory`, 530: ours, capped, outside the ledger); beside it
/// the same difference by the kernel's count of ours (committed bytes, as
/// the ledger's are), the aperture segments, the driver's system memory,
/// pipelines and allocators. The kernel's allocations and the ledger's
/// objects are given side by side and not subtracted (placed objects share
/// one allocation: until 2026-12-22 their difference named the cause).
/// Warns when the unknown grew by 512 MB or more beyond the slabs.
pub fn vram_driver_split(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::VramDriverSplit).collect();
    let (Some(&first), Some(&last)) = (events.first(), events.last()) else { return Vec::new() };
    let mb = |e: &EventRec, word: usize, at: usize| unpack_u16x4(e.p[word])[at] as i64;
    let unknown = |e: &EventRec| mb(e, 0, 0) - mb(e, 0, 2);
    let by_kernel = |e: &EventRec| mb(e, 1, 0) - mb(e, 0, 2);
    let at = events.iter().position(|e| mb(e, 0, 0) >= WORLD_MB);
    let base = at.map_or(first, |i| events[i]);
    let peak = events[at.unwrap_or(0)..].iter().copied().max_by_key(|e| unknown(e)).unwrap_or(base);
    let growth = unknown(peak) - unknown(base);
    // The stamp slabs alive at a moment: the last 530 at or before it.
    let slabs: Vec<&EventRec> = view.events_of(EventKind::StampSlabMemory).collect();
    let slab_mb = |e: &EventRec| slabs.iter().rev().find(|s| s.us <= e.us).map_or(0, |s| (s.p[1] >> 10) as i64);
    let slab_growth = (slab_mb(peak) - slab_mb(base)).clamp(0, growth.max(0));
    let net = growth - slab_growth;
    let row = |e: &EventRec| {
        let [local, shared, noted, _] = unpack_u16x4(e.p[0]);
        let [k_local, k_aperture, k_system, pso] = unpack_u16x4(e.p[1]);
        let [objects, allocs] = unpack_u32x2(e.p[2]);
        let [psos, alloc_made, alloc_gone, heaps] = unpack_u16x4(e.p[3]);
        format!(
            "frame {}: DXGI local {local} MB, non-local {shared} MB, ledger {noted} MB, unknown {} MB; kernel: card segments \
             {k_local} MB ({} MB over the ledger) in {allocs} allocations (the ledger notes {objects} objects, another count), \
             aperture {k_aperture} MB, the driver's system memory {k_system} MB; stamp slabs {} MB; host pipelines {psos} ({pso} MB \
             of blobs), allocators made {alloc_made} let go {alloc_gone}, descriptor heaps {heaps} MB",
            e.frame,
            unknown(e),
            by_kernel(e),
            slab_mb(e),
        )
    };
    let d = |f: &dyn Fn(&EventRec) -> u64| f(peak) as i64 - f(base) as i64;
    let allocs_up = d(&|e| unpack_u32x2(e.p[2])[1]);
    let objects_up = d(&|e| unpack_u32x2(e.p[2])[0]);
    let kernel_up = by_kernel(peak) - by_kernel(base);
    let mut v = Verdict::new(
        if net >= 512 { Severity::Warning } else { Severity::Info },
        format!(
            "The card's unknown memory: {} MB at the first second in the world, {} MB at its peak, {} MB at the last ({growth:+} MB, \
             {slab_growth} MB of it the timed runs' stamp slabs); by the kernel's count of ours {kernel_up:+} MB; the kernel's \
             allocations {allocs_up:+}, the ledger's objects {objects_up:+} with it",
            unknown(base),
            unknown(peak),
            unknown(last),
        ),
    );
    v.what = format!(
        "first in the world: {}. peak: {}. last: {}.{}",
        row(base),
        row(peak),
        row(last),
        if at.is_none() { format!(" No second with {WORLD_MB} MB of the card in use: counted from the first second.") } else { String::new() },
    );
    v.cause = if net < 128 {
        if slab_growth >= 128 {
            "the unknown grew with the timed runs' stamp slabs (ours, capped at 128 MB of places, outside the ledger): the measurement's \
             own memory"
                .into()
        } else {
            "the unknown stayed flat".into()
        }
    } else if kernel_up * 2 >= net {
        "the kernel commits it for our process (its count over the ledger grew alike): objects made outside the ledger or the \
         driver's own for us; the allocation and object counts beside it are different counts and name no maker"
            .into()
    } else {
        "DXGI counts it in use but the kernel's commitment of ours did not grow alike: not new objects of ours (the system's own \
         count of what is resident for us)"
            .into()
    };
    v.next.push("a standing run with MUD_PSO_SIZES=1 to set the pipelines' blobs beside it; the ledger's line names the makers it notes".into());
    v.confidence = 0.5;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = vec![base.id, peak.id, last.id];
    v.key = "memory:vram_driver_split".into();
    vec![v]
}

/// A `card_others` naming walk's note read: `walk µs|programs asked|MiB
/// they hold|name MiB;name MiB;name MiB`. Pure.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Walk {
    pub us: u64,
    pub asked: u64,
    pub mib: u64,
    pub top: Vec<(String, u64)>,
}

/// [`Walk`] of a note; `None` where it is not one.
pub fn walk_of(note: &str) -> Option<Walk> {
    let mut f = note.splitn(4, '|');
    let us = f.next()?.trim().parse().ok()?;
    let asked = f.next()?.trim().parse().ok()?;
    let mib = f.next()?.trim().parse().ok()?;
    let top = f
        .next()
        .unwrap_or("")
        .split(';')
        .filter_map(|t| {
            let (name, mib) = t.trim().rsplit_once(' ')?;
            Some((name.to_owned(), mib.parse().ok()?))
        })
        .collect();
    Some(Walk { us, asked, mib, top })
}

/// `card_others` (463): from event `card_others` (573): other programs'
/// use of the card each second (every program's bytes committed in the
/// card's memory segments less ours committed there), its first, peak,
/// last and mean; who holds it, from the naming walks' notes (offline);
/// and the watch's cost: the sample's µs, the walks' µs, and whether the
/// walks' seconds held more hitches than the others. Warns past 3 GB at
/// the peak.
pub fn card_others(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::CardOthers).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let mb = |b: u64| b >> 20;
    let peak = events.iter().copied().max_by_key(|e| e.p[2]).unwrap_or(first);
    let mean = events.iter().map(|e| e.p[2]).sum::<u64>() / events.len() as u64;
    let [card, _] = unpack_u32x2(first.p[3]);
    let cost = events.iter().map(|e| unpack_u32x2(e.p[3])[1]).max().unwrap_or(0);
    // The naming walks: the seconds with a note.
    let walked = |e: &EventRec| e.aux & crate::schema::AUX_NOTE != 0;
    let hitches: Vec<u64> = hitch::find(view.frames).into_iter().map(|(i, _)| view.frames[i].frame()).collect();
    let marked = hitch_seconds(&events, &hitches);
    let count = |walk: bool| events.iter().zip(&marked).filter(|(e, _)| walked(e) == walk).fold((0u64, 0u64), |(n, h), (_, m)| (n + 1, h + u64::from(*m)));
    let ((walks, walk_hitches), (others, other_hitches)) = (count(true), count(false));
    let share = |h: u64, n: u64| if n == 0 { 0.0 } else { h as f64 / n as f64 };
    let walk_blamed = walk_hitches >= 3 && share(walk_hitches, walks) >= RATIO * share(other_hitches, others);
    let notes: Vec<(&EventRec, Walk)> = events.iter().filter_map(|e| Some((*e, walk_of(view.note(e.id)?)?))).collect();
    // Who held it: the walk nearest before the peak, else the first.
    let who = notes.iter().rev().find(|(e, _)| e.us <= peak.us).or(notes.first());
    let mut v = Verdict::new(
        if mb(peak.p[2]) >= 3072 { Severity::Warning } else { Severity::Info },
        format!(
            "Other programs' card memory: {} MB at the first second, peak {} MB (frame {}), last {} MB, mean {} MB over {} seconds",
            mb(first.p[2]),
            mb(peak.p[2]),
            peak.frame,
            mb(last.p[2]),
            mb(mean),
            events.len(),
        ),
    );
    v.what = format!(
        "at the peak the card ({card} MB) held {} MB committed for every program, {} MB of it ours (one count on both sides); {} MB \
         more is resident there than committed, no program's. {} The watch's cost: the sample at most {cost} µs; {walks} naming walks{}; \
         a hitch in {walk_hitches} of the walks' {walks} seconds and in {other_hitches} of the {others} others.",
        mb(peak.p[0]),
        mb(peak.p[1]),
        peak.aux & crate::schema::AUX_FRAMES,
        match who {
            Some((e, w)) => format!(
                "Who held it (frame {}, {} programs asked): {}; {} MB of the others' {} MB in programs it could not ask or name.",
                e.frame,
                w.asked,
                if w.top.is_empty() { "none with 1 MB or more".to_owned() } else { w.top.iter().map(|(n, m)| format!("{n} {m} MB")).collect::<Vec<_>>().join(", ") },
                mb(e.p[2]).saturating_sub(w.top.iter().map(|t| t.1).sum()),
                mb(e.p[2]),
            ),
            None => "Who held it is in the walks' notes (offline reports only).".to_owned(),
        },
        match notes.iter().map(|(_, w)| w.us).max() {
            Some(us) => format!(" of at most {us} µs"),
            None => String::new(),
        },
    );
    v.cause = "programs beside the game (browser, chat, recorders, the desktop) hold the card's memory the game's budget \
               leaves out"
        .into();
    v.next.push("close the programs named here and compare bad frames at matched draws (C6)".into());
    if walk_blamed {
        v.next.push("the naming walks' seconds hold more hitches than the others: lengthen or drop the walk (memwatch's WALK_EVERY)".into());
    }
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = vec![first.id, peak.id, last.id];
    v.key = "memory:card_others".into();
    vec![v]
}

/// `vram_room` (464): from event `vram_room` (574): the seconds in which a
/// line bound (ours at 97 % or more of the lower of the aim and 85 % of the
/// floor, or the aim swept), what the aim's sweeps let go and what was
/// made again after a let-go, in hitch seconds against the rest, and how
/// far the floor stood under the highest budget read (what the system
/// took back, for other programs). Information only: seconds that make
/// copies again also enter new places and hitch for other reasons.
pub fn vram_room(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::VramRoom).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let budgets = |e: &EventRec| unpack_u16x4(e.p[0]);
    let aim = |e: &EventRec| unpack_u32x2(e.p[1])[0];
    let sweeps = |e: &EventRec| unpack_u32x2(e.p[1])[1];
    let line = |e: &EventRec| {
        let floor_line = budgets(e)[1] * 85 / 100;
        if aim(e) > 0 { floor_line.min(aim(e)) } else { floor_line }
    };
    let bound = |e: &EventRec| sweeps(e) > 0 || budgets(e)[3] * 100 >= line(e) * 97;
    let binding = events.iter().filter(|e| bound(e)).count();
    let sum = |f: &dyn Fn(&EventRec) -> u64| events.iter().map(|e| f(e)).sum::<u64>();
    let (swept, let_go, again) = (sum(&|e| sweeps(e)), sum(&|e| unpack_u32x2(e.p[2])[1]), sum(&|e| unpack_u32x2(e.p[3])[1]));
    let most = events.iter().copied().max_by_key(|e| budgets(e)[3]).unwrap_or(first);
    let taken = events.iter().copied().max_by_key(|e| budgets(e)[2].saturating_sub(budgets(e)[1])).unwrap_or(first);
    let hitches: Vec<u64> = hitch::find(view.frames).into_iter().map(|(i, _)| view.frames[i].frame()).collect();
    let marked = hitch_seconds(&events, &hitches);
    let again_split = split(&events, &marked, |e| unpack_u32x2(e.p[3])[1]);
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "The card's room: a line bound in {binding} of {} seconds (ours at most {} MB against a floor of {} MB{}); the aim's \
             sweeps {swept}, {let_go} MB let go, {again} MB made again; the floor at most {} MB under the highest budget read",
            events.len(),
            budgets(most)[3],
            budgets(most)[1],
            if aim(most) > 0 { format!(", aim {} MB", aim(most)) } else { String::new() },
            budgets(taken)[2].saturating_sub(budgets(taken)[1]),
        ),
    );
    v.what = format!(
        "{} (MB) over {} hitch seconds of {}. The budget read {} MB at the first second and {} MB at the last, the highest {} MB.",
        again_split.text("made again"),
        again_split.hitch_secs,
        events.len(),
        budgets(first)[0],
        budgets(last)[0],
        budgets(last)[2],
    );
    v.cause = if binding == 0 {
        "no line bound: neither the driver's unknown nor other programs cost room that mattered in this run".into()
    } else {
        "the aim or the floor's line bound in those seconds: textures unused were let go there".into()
    };
    v.next.push(
        "only if a line binds with copies made again in the hitch seconds: A/B MUD_VRAM_AIM_MB values, one a drive; a floor far \
         under the highest budget: close the programs card_others names"
            .into(),
    );
    v.confidence = 0.5;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = vec![first.id, most.id, last.id];
    v.key = "memory:vram_room".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};
    use crate::schema::{Col, FrameRec};

    fn ev(kind: EventKind, id: u64, frame: u32, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1_000_000, frame, kind: kind as u16, p, ..Default::default() }
    }

    fn view<'a>(frames: &'a [FrameRec], events: &'a [EventRec]) -> View<'a> {
        View { frames, events, history: &[], source: Source::None, online: false }
    }

    fn frame(n: u64, ms: u64) -> FrameRec {
        let mut f = FrameRec::ZERO;
        f.set(Col::Frame, n);
        f.set(Col::FrameUs, ms * 1000);
        f
    }

    #[test]
    fn hard_faults_in_hitch_seconds_warn() {
        // 600 frames, an event every 60; hitches at 130 and 370.
        let frames: Vec<FrameRec> = (1..=600).map(|n| frame(n, if [130, 370].contains(&n) { 90 } else { 16 })).collect();
        let events: Vec<EventRec> = (1..=10u64)
            .map(|i| {
                let hard = if i == 3 || i == 7 { 400 } else { 10 };
                ev(EventKind::RamStalls, i, (i * 60) as u32, [pack_u32x2(5_000, hard), pack_u32x2(100, 98), pack_u32x2(2, 64), pack_u16x4(30, 12, 20, 9)])
            })
            .collect();
        let v = ram_stalls(&view(&frames, &events));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning, "{}", v[0].title);
        assert!(v[0].title.contains("hard faults 400/s in hitch seconds, 10/s in the others"), "{}", v[0].title);
        assert!(v[0].title.contains("over 2 hitch seconds of 10"), "{}", v[0].title);
        assert!(v[0].what.contains("mimalloc committed 30/s"), "{}", v[0].what);
        // The same faults everywhere: no cause named.
        let flat: Vec<EventRec> =
            (1..=10u64).map(|i| ev(EventKind::RamStalls, i, (i * 60) as u32, [pack_u32x2(5_000, 400), 0, 0, 0])).collect();
        assert_eq!(ram_stalls(&view(&frames, &flat))[0].severity, Severity::Info);
        assert!(ram_stalls(&view(&frames, &[])).is_empty());
    }

    #[test]
    fn hitches_go_to_the_second_that_covers_them() {
        let a = ev(EventKind::RamStalls, 1, 60, [0; 4]);
        let b = ev(EventKind::RamStalls, 2, 120, [0; 4]);
        let events = [&a, &b];
        assert_eq!(hitch_seconds(&events, &[60]), vec![true, false]);
        assert_eq!(hitch_seconds(&events, &[61, 500]), vec![false, true]);
    }

    #[test]
    fn callers_are_read_and_summed() {
        let c = callers_of("dstorage-worker|3|96|mudskipper.exe+0x12ab;translate-2|1|32|;bad");
        assert_eq!(c.len(), 2);
        assert_eq!(c[0], Caller { thread: "dstorage-worker".into(), blocks: 3, mib: 96, site: "mudskipper.exe+0x12ab".into() });
        let s = sum_callers(c.into_iter().chain(callers_of("dstorage-worker|2|64|mudskipper.exe+0x12ab")));
        assert_eq!((s[0].blocks, s[0].mib, s.len()), (5, 160, 2));
        let events = [ev(EventKind::BigBlockCallers, 1, 60, [4, 128 << 20, 4, 0]), ev(EventKind::BigBlockCallers, 2, 120, [1, 16 << 20, 1, 0])];
        let v = big_block_callers(&view(&[], &events));
        assert!(v[0].title.contains("5 asked for, 144 MB, over 2 seconds; the busiest second 4 blocks 128 MB"), "{}", v[0].title);
    }

    #[test]
    fn the_unknown_is_counted_from_the_world_less_the_stamp_slabs() {
        // (second, DXGI local, ledger, kernel's count, ledger objects, kernel allocations)
        let e = |id: u64, local: u64, noted: u64, kernel: u64, objects: u64, allocs: u64| {
            ev(
                EventKind::VramDriverSplit,
                id,
                (id * 60) as u32,
                [
                    pack_u16x4(local, 800, noted, local.saturating_sub(noted)),
                    pack_u16x4(kernel, 700, 150, 0),
                    pack_u32x2(objects, allocs),
                    pack_u16x4(5_000, 40, 10, 300),
                ],
            )
        };
        // Boot (nothing yet, the ledger ahead of DXGI), the world, the peak, the last.
        let events = [
            e(1, 40, 60, 50, 10, 617),
            e(2, 9_000, 8_651, 9_080, 4_000, 4_100),
            e(3, 10_946, 9_651, 11_030, 4_010, 4_300),
            e(4, 10_851, 9_651, 10_930, 4_010, 4_290),
        ];
        let v = vram_driver_split(&view(&[], &events));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("349 MB at the first second in the world, 1295 MB at its peak, 1200 MB at the last (+946 MB, 0 MB of it"), "{}", v[0].title);
        assert!(v[0].title.contains("by the kernel's count of ours +950 MB; the kernel's allocations +200, the ledger's objects +10"), "{}", v[0].title);
        assert!(v[0].what.contains("card segments 11030 MB (1379 MB over the ledger) in 4300 allocations (the ledger notes 4010 objects"), "{}", v[0].what);
        assert!(v[0].cause.contains("the kernel commits it for our process"), "{}", v[0].cause);
        assert_eq!(v[0].events, vec![2, 3, 4]);
        // The same growth with 880 MB of stamp slabs made meanwhile: the
        // measurement's own, no warning.
        let slab = |id: u64, mb: u64| EventRec { id, us: id * 1_000_000 - 500_000, kind: EventKind::StampSlabMemory as u16, p: [0, mb << 10, 0, 0], ..Default::default() };
        let mut timed = events.to_vec();
        timed.extend([slab(2, 14), slab(3, 894)]);
        let v = vram_driver_split(&view(&[], &timed));
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].title);
        assert!(v[0].title.contains("(+946 MB, 880 MB of it the timed runs' stamp slabs)"), "{}", v[0].title);
        assert!(v[0].cause.contains("stamp slabs"), "{}", v[0].cause);
        // Growth DXGI counts and the kernel's commitment does not.
        let apart = [e(1, 9_000, 8_651, 9_080, 4_000, 4_100), e(2, 10_946, 9_651, 10_100, 4_000, 4_100)];
        assert!(vram_driver_split(&view(&[], &apart))[0].cause.contains("did not grow alike"));
        // Never in the world: from the first second, and said so.
        let menu = [e(1, 40, 60, 50, 10, 617), e(2, 300, 250, 310, 20, 700)];
        let v = vram_driver_split(&view(&[], &menu));
        assert!(v[0].title.contains("-20 MB at the first second in the world, 50 MB at its peak"), "{}", v[0].title);
        assert!(v[0].what.contains("No second with 4096 MB"), "{}", v[0].what);
    }

    #[test]
    fn other_programs_card_use_and_its_peak() {
        let e = |id: u64, others_mb: u64| {
            let mut e = ev(EventKind::CardOthers, id, (id * 60) as u32, [(others_mb + 9_000) << 20, 9_000 << 20, others_mb << 20, pack_u32x2(24_560, 180)]);
            e.aux = 745;
            e
        };
        let events = [e(1, 2_012), e(2, 3_400), e(3, 1_986)];
        let v = card_others(&view(&[], &events));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("2012 MB at the first second, peak 3400 MB (frame 120), last 1986 MB, mean 2466 MB over 3 seconds"), "{}", v[0].title);
        assert!(v[0].what.contains("the card (24560 MB) held 12400 MB committed for every program, 9000 MB of it ours"), "{}", v[0].what);
        assert!(v[0].what.contains("745 MB more is resident there than committed"), "{}", v[0].what);
        assert!(v[0].what.contains("the sample at most 180 µs; 0 naming walks; a hitch in 0 of the walks' 0 seconds and in 0 of the 3 others"), "{}", v[0].what);
        assert_eq!(card_others(&view(&[], &events[..1]))[0].severity, Severity::Info);
    }

    #[test]
    fn the_naming_walks_note_is_read_and_its_seconds_set_against_hitches() {
        let w = walk_of("780|298|1457|Discord 1089;explorer 134;msedge webview 124").expect("a walk");
        assert_eq!((w.us, w.asked, w.mib), (780, 298, 1_457));
        assert_eq!(w.top, vec![("Discord".to_owned(), 1_089), ("explorer".to_owned(), 134), ("msedge webview".to_owned(), 124)]);
        assert_eq!(walk_of("5|2|0|").expect("an empty walk").top, Vec::new());
        assert_eq!(walk_of("thread|3|x"), None);
        // 20 seconds of 60 frames; walks at seconds 1, 11; hitches in
        // seconds 1, 11 and 5.
        let frames: Vec<FrameRec> = (1..=1200).map(|n| frame(n, if [30, 280, 630].contains(&n) { 90 } else { 16 })).collect();
        let events: Vec<EventRec> = (1..=20u64)
            .map(|i| {
                let mut e = ev(EventKind::CardOthers, i, (i * 60) as u32, [10_000 << 20, 8_000 << 20, 2_000 << 20, pack_u32x2(24_560, 20)]);
                if i % 10 == 1 {
                    e.aux |= crate::schema::AUX_NOTE;
                }
                e
            })
            .collect();
        let v = card_others(&view(&frames, &events));
        assert!(v[0].what.contains("2 naming walks; a hitch in 2 of the walks' 2 seconds and in 1 of the 18 others"), "{}", v[0].what);
        assert!(v[0].what.contains("offline reports only"), "{}", v[0].what);
        // (Two hitch seconds are too few to blame the walk.)
        assert_eq!(v[0].next.len(), 1);
    }

    #[test]
    fn the_room_and_the_seconds_a_line_bound() {
        // (budget, floor, top, used), aim, sweeps, let-go MB, again MB
        let e = |id: u64, b: [u64; 4], aim: u64, sweeps: u64, let_go: u64, again: u64| {
            ev(
                EventKind::VramRoom,
                id,
                (id * 60) as u32,
                [pack_u16x4(b[0], b[1], b[2], b[3]), pack_u32x2(aim, sweeps), pack_u32x2(sweeps * 100, let_go), pack_u32x2(again / 4, again)],
            )
        };
        // Far under every line.
        let calm = [e(1, [23_700, 23_600, 23_748, 9_000], 0, 0, 0, 0), e(2, [23_700, 23_600, 23_748, 9_500], 0, 0, 0, 0)];
        let v = vram_room(&view(&[], &calm));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("a line bound in 0 of 2 seconds (ours at most 9500 MB against a floor of 23600 MB)"), "{}", v[0].title);
        assert!(v[0].title.contains("the floor at most 148 MB under the highest budget read"), "{}", v[0].title);
        assert!(v[0].cause.contains("no line bound"), "{}", v[0].cause);
        // The aim binds (12,000 MB: from 11,640), sweeps, re-makes; the
        // floor falls 3,648 MB under the highest read.
        let tight = [
            e(1, [23_700, 23_600, 23_748, 11_000], 12_000, 0, 0, 0),
            e(2, [20_100, 20_100, 23_748, 11_700], 12_000, 0, 0, 8),
            e(3, [20_100, 20_100, 23_748, 12_300], 12_000, 2, 640, 96),
        ];
        let v = vram_room(&view(&[], &tight));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("a line bound in 2 of 3 seconds (ours at most 12300 MB against a floor of 20100 MB, aim 12000 MB)"), "{}", v[0].title);
        assert!(v[0].title.contains("sweeps 2, 640 MB let go, 104 MB made again; the floor at most 3648 MB under"), "{}", v[0].title);
        assert!(v[0].cause.contains("bound in those seconds"), "{}", v[0].cause);
        assert!(v[0].next[0].contains("MUD_VRAM_AIM_MB") && !v[0].next[0].contains("ROOM_NET"));
        assert!(vram_room(&view(&[], &[])).is_empty());
    }
}
