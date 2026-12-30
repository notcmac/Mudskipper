//! Where the card's time goes: as zones in the profiler (builds that are
//! its client, `cmac_tracy::ON`), and in any build with
//! `CMAC_CARD_TIMES` set as sums by what ran, printed with the frame
//! line ([`report`]). Nothing otherwise.
//!
//! A host list recorded while a profiler is connected, or with the sums
//! on, takes a timestamp
//! of the card's clock at its start ([`START`]) and wherever the work
//! recorded into it becomes another kind ([`mark`]): draws into another set of targets, dispatches of
//! another program, work of the layer's own, the title's next render
//! phase ([`title_records`]). Each of these places ends the host's render
//! pass anyway, or follows a call that did. The list's close takes the last
//! one and copies them all into a buffer of the list's that stays mapped.
//!
//! Nothing waits for them. When the list's flight lands
//! ([`landed`], the thread that lands flights) the values are there, and
//! each stretch between two of them goes to the profiler as a zone on the
//! row of the host queue that ran the list, inside a zone for the title's
//! phase where one was named.
//!
//! What a zone's length is: the time between two timestamps on one queue.
//! The card runs both queues at once, so a zone holds whatever the other
//! queue's work took from it.
//! A list holds at most [`limit`] marks; what it records past them is in
//! the last zone.
//!
//! The layer's own lists, those no title list is recorded into, take
//! timestamps the same way ([`layer`]): each is one kind of work under a
//! name of its own, its first timestamp at its start, the last at its
//! close ([`layer_close`]). They are the sends ahead of a submission's
//! lists on the graphics queue (uploads into texture objects, the texture
//! events' uploads, readback objects' bytes,
//! card copies brought up to date, copies between card copies), and among
//! its lists on its queue the title's waits recorded again, the state
//! preludes, the copies back behind the lists, the compare of card copies,
//! and the present's copy. Their marks are kept on the thread that
//! prepares the submission ([`LAYERS`]) and go with its flight
//! ([`layers_sent`]), whose landing lands them in the order the queues ran
//! them ([`layers_landed`]). The time between two lists' zones on a queue
//! is the card idle, or lists that take no timestamps: the copy queue's
//! (below), the relay's fetch of card copies' pieces, which is no flight's,
//! and every list of a submission that was waited for at once, which lands
//! nothing.
//!
//! Frame generation's lists are no flight's either: with the sums on they
//! keep their marks themselves ([`OwnerLanded`]), and their owner lands each
//! once its fence says the list has run, when it next looks: at the title's
//! next present, before the next list it records, where its pacer wakes,
//! and when frame generation goes off. That is later than the flights
//! around it land, so a list that ran right before a report is summed in
//! the next one, and its time is in the time between lists of the first as
//! well: at most the lists of one of the title's frames.
//!
//! The copy queue's lists take none. Its timestamps are a query heap of
//! their own kind, and under vkd3d-proton the copy queue is the card's
//! transfer-only queue family where it has one (`device.c`,
//! `VKD3D_QUEUE_FAMILY_TRANSFER`), while the runtime resets and reads a
//! timestamp heap with `vkCmdResetQueryPool` and
//! `vkCmdCopyQueryPoolResults` in the list's own command buffer
//! (`command.c`, `d3d12_command_list_EndQuery`, `_ResolveQueryData`),
//! commands Vulkan allows on graphics and compute queues only. With them
//! on the copy queue's lists the card stopped at the third frame on the
//! NVIDIA driver. What the copy queue costs the host queues is in the time
//! their submissions stand behind a wait for it ([`behind`]).
//!
//! The sums (`CMAC_CARD_TIMES`, [`times`]): each stretch between two
//! timestamps is added to its mark's name when the list lands, by queue, and
//! the frame line is followed by the heaviest forty. Dispatches go under
//! their program, and with the sums on so do draws, under their pipeline's
//! programs (not their set of targets, the profiler's coarser zones): a
//! timestamp wherever the draws change pipeline. Under vkd3d-proton that
//! does not end its render pass: a timestamp whose index the list has not
//! used yet is written inside the open pass, its reset moved to the list's
//! start (`d3d12_command_list_EndQuery`). A stretch runs to the
//! next mark, so it holds what the title recorded after the work it is
//! named for (clears, copies, barriers) and the layer's own work there.
//! The layer's upscaler is the exception: a mark behind it
//! ([`AFTER_UPSCALER`]) ends its stretch where its work ends.
//! Marks a full list could not take are counted ([`FULL`]): their work is
//! in the stretch of the list's last mark. With the sums on, the time
//! between the end of one list and the start of the next on a queue goes
//! there too ([`BETWEEN`], [`between`]): what no timestamp accounts for.
//! It is told apart by how the next list came to the queue ([`sending`]):
//! between two lists of one submission, which the queue had together;
//! before a submission's first list, the part before the submission was
//! sent, where the queue had nothing to run, and the part after, where it
//! had the list and did not begin it, by the waits the queue was told to
//! make ahead of the submission ([`behind`]: for the copy queue's fence,
//! the other queue's, the relay's fetch), with how long the submission
//! had been sent when the list ahead of it ended: one sent long before
//! did not stand for work that was sent just ahead of it. What else stands where the queue
//! had the list: lists that take no timestamps, the host's own step from
//! one list to the next, and the read-back of the list before, which is
//! behind its last timestamp. That last is measured: one
//! close in [`PROBE_EVERY`] reads its timestamps back twice with a
//! timestamp between, and the report scales what the first took.
//!
//! 2026-12-22. By pass (`CMAC_CARD_PASS_TIMES`, [`pass`]): the same marks as
//! the profiler's (draws by their targets, not by their pipeline), summed
//! by the title's render phase and the layer's own stages into a line every
//! ten seconds with each group's average and worst frame. With it, and with
//! the sums, a title list that is written down and translated by a thread
//! of ours (`crate::list::thin`) carries the title's render phase in its
//! stream ([`phased`], [`phase_words`], [`phase_told`]): the phase is the
//! recording thread's, and the marks are taken where the list is
//! translated.
//!
//! 2026-12-23. The self-tuning's timing duel and listing mode ([`duel`], the learning plan's
//! B4): timestamps around one program's dispatches only, from a pool of their own, kept in a
//! list's [`OnList`] beside its marks. Nothing with the tuning off.
//!
//! 2026-12-23, idle-gap plan M2: with `CMAC_CARD_TIMES` a title list's
//! timestamps are no work of the list's ([`unseen`]), so lists with state
//! alone are left out as in normal play, and its close leaves their
//! read-back to the submission ([`resolve_once`]): one list of the layer's
//! own behind the submission's title lists reads all of them back
//! ([`resolve_all`], timed under [`READ_BACKS_NAME`]). The time between two
//! title lists then holds no read-back; the measured read-backs
//! ([`PROBE_EVERY`]) are those of the layer's own lists alone. By pass
//! (`CMAC_CARD_PASS_TIMES`) the same since 2026-12-25 (cut plan T1).

pub(crate) mod duel;
mod pass;

use crate::host::HostList;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK, D3D12_QUERY_HEAP_DESC,
    D3D12_QUERY_HEAP_TYPE_TIMESTAMP, D3D12_QUERY_TYPE_TIMESTAMP, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12GraphicsCommandList, ID3D12QueryHeap,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

/// The mark at the start of a list ([`own`]): what the title records before
/// its first draw or dispatch there (clears, copies, barriers).
pub(crate) const START: &str = "list start, before a draw or dispatch";

/// The mark behind the layer's answer to the title's upscaler dispatch
/// ([`own`]; `crate::dlss`, `crate::fsr`): what the title records from
/// there to its next draw or dispatch (copies, clears, barriers), which
/// the stretches of the upscaler and of the layer's work with it would
/// hold otherwise.
pub(crate) const AFTER_UPSCALER: &str = "the title's work behind its upscaler dispatch";

/// Whether the card's time is summed by what ran (`CMAC_CARD_TIMES` on, in the switch
/// words of `cmac_core::switch`: `set CMAC_CARD_TIMES=0 && ...` stores `"0 "`, which is
/// off). 2026-12-20: once known, answered by one byte (1 off, 2 on) with no `OnceLock`
/// check, unless `CMAC_HOT_FLAGS_CACHE=0`.
#[inline(always)]
pub(crate) fn times() -> bool {
    static CARDZONES_STATE: AtomicU8 = AtomicU8::new(0);
    static ON: OnceLock<bool> = OnceLock::new();
    match CARDZONES_STATE.load(Ordering::Relaxed) {
        0 => times_init(&CARDZONES_STATE, &ON),
        state => state == 2,
    }
}

#[cold]
#[inline(never)]
fn times_init(state: &AtomicU8, on: &OnceLock<bool>) -> bool {
    *on.get_or_init(|| {
        let enabled = cmac_core::switch::on("CMAC_CARD_TIMES");
        // Nothing depends on it: the byte is the whole answer.
        if crate::pipeline::hot_flags_cache() {
            state.store(1 + u8::from(enabled), Ordering::Relaxed);
        }
        enabled
    })
}

// 2026-12-15: sample whole recordings, not every Nth draw. A timestamp
// pair can then never charge intervening unsampled work to another pipeline.
// A detached list owns its heap until it lands. Skip duplicate executions
// that write the same timestamp slots, and reject partial captures.
const SKIP_SAMPLE: u64 = 2; // real mark keys are odd, reset is zero
static OBSERVED: AtomicU64 = AtomicU64::new(0);
static RECORDED: AtomicU64 = AtomicU64::new(0);
static LANDED: AtomicU64 = AtomicU64::new(0);
static REPEATED: AtomicU64 = AtomicU64::new(0);

#[inline]
pub(crate) fn sparse() -> bool {
    // (Not with the sums by pass, which need every list: 2026-12-22.)
    crate::rev5::sample() && !times() && !cmac_tracy::ON && !pass::on()
}

/// Whether the card's time is summed at all: by what ran ([`times`]) or by
/// pass ([`pass::on`], `CMAC_CARD_PASS_TIMES`). 2026-12-22.
#[inline(always)]
pub(crate) fn summed() -> bool {
    times() || pass::on()
}

fn chosen(id: u64, frame: u64) -> bool {
    // A permutation's high bits spread sequential list IDs. Rotate the bin
    // with frame number to avoid locking onto one position in a fixed scene.
    id.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 60 == (frame & 15)
}

#[test]
fn sampling_rotates_and_avoids_a_fixed_list_period() {
    for id in [0, 1, 32, 1 << 40, u64::MAX] {
        assert_eq!((0..16).filter(|&frame| chosen(id, frame)).count(), 1);
    }
    for stride in [1, 16, 97, 128] {
        let n = (0..4096).filter(|&frame| chosen(frame * stride, frame)).count();
        assert!((200..320).contains(&n));
    }
}

// Report only raw sampled time, including per-program totals for programs
// identified in the last stress run. There is no extrapolation to frame time.
fn sample_report() {
    tracing::info!(
        frame = crate::rev5::frame(),
        eligible = OBSERVED.swap(0, Ordering::Relaxed),
        selected = RECORDED.swap(0, Ordering::Relaxed),
        landed = LANDED.swap(0, Ordering::Relaxed),
        repeated = REPEATED.swap(0, Ordering::Relaxed),
        overflow = FULL.swap(0, Ordering::Relaxed),
        "rev5 sampled GPU recordings, separate recording and retirement windows"
    );
    for queue in 0..2 {
        let Some(sums) = take_sums(queue) else { continue };
        let Some((_, hz)) = crate::host::host_if_initialized().and_then(|h| h.queue_clock(queue)).filter(|&(_, hz)| hz != 0) else {
            continue;
        };
        let micros = |ticks: u64| ticks as f64 * 1e6 / hz as f64;
        for program in ["3b8e20bfbc47af72", "2af15279e972b948", "87df99711607dd60"] {
            let mut total = Sum::default();
            for (_, s) in sums.marks.iter().filter(|(k, _)| k.contains(program)) {
                total.stretches += s.stretches;
                total.ticks += s.ticks;
                total.longest = total.longest.max(s.longest);
            }
            if total.stretches != 0 {
                tracing::info!(queue, program, stretches = total.stretches, us = micros(total.ticks),
                    longest_us = micros(total.longest), "rev5 sampled program groups");
            }
        }
        let mut top: Vec<_> = sums.marks.into_iter().collect();
        top.sort_unstable_by_key(|(_, s)| std::cmp::Reverse(s.ticks));
        for (group, s) in top.into_iter().take(12) {
            tracing::info!(queue, group, stretches = s.stretches, us = micros(s.ticks), longest_us = micros(s.longest),
                "rev5 sampled GPU work");
        }
    }
}

/// Whether lists take timestamps at all in this run.
/// 2026-12-22: answered by one byte once known (1 off, 2 on), as every
/// switch it is made of is read once a run; a bind with everything off
/// loads that byte and nothing else, where it looked at two switches.
#[inline(always)]
pub fn on() -> bool {
    static ANY: AtomicU8 = AtomicU8::new(0);
    match ANY.load(Ordering::Relaxed) {
        0 => on_init(&ANY),
        state => state == 2,
    }
}

#[cold]
#[inline(never)]
fn on_init(state: &AtomicU8) -> bool {
    let on = cmac_tracy::ON || times() || sparse() || pass::on();
    state.store(1 + u8::from(on), Ordering::Relaxed);
    on
}

/// Whether a written-down title list carries the title's render phase in
/// its stream (`crate::list::thin`): whenever lists take timestamps, as the
/// phase is what their marks are grouped by. 2026-12-22. And with
/// `CMAC_CUT_DIAG` (`crate::cutdiag`'s counters are by phase; 2026-12-25).
#[inline(always)]
pub(crate) fn phased() -> bool {
    on() || crate::cutdiag::on() || crate::rtq::on() || crate::twinreaders::on() || crate::queryreport::on()
        // (Speed plan p07-s1: the phases named with CMAC_AMD_W0_COUNTERS on AMD; off, false.)
        || crate::amd_speed::submission::pipe_stats::on()
        // (Mud-Vision, 2026-12-29: its phase edges and STAMPS on AMD, `mudvision::switches::wants_phases`; off, false.)
        || crate::gdfg::mudvision::switches::wants_phases()
}

/// The render phase the title records on this thread ([`title_records`]),
/// as two words for a written-down list's stream: the address and length of
/// its name (0, 0: none). Read back by [`phase_told`].
pub(crate) fn phase_words() -> [u64; 2] {
    SCOPE.get().map_or([0, 0], |name| [name.as_ptr() as u64, name.len() as u64])
}

/// On a thread that translates a written-down list, at the phase word of
/// its stream: the title recorded what follows in this render phase
/// ([`phase_words`]'s two words), so this thread's marks are under it from
/// here on. The translation puts the thread's own phase back when it leaves
/// the list (`crate::list::thin`).
pub(crate) fn phase_told(words: [u64; 2]) {
    let [at, len] = words;
    let name = (at != 0).then(|| {
        // SAFETY: the two words are of a `&'static str` that `phase_words`
        // wrote into the stream in this process: its text lives for good.
        unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(at as *const u8, len as usize)) }
    });
    SCOPE.set(name);
}

/// Whether a draw is marked by its pipeline and not by its targets.
#[inline(always)]
pub(crate) fn draws_by_pipeline() -> bool {
    // (Speed plan sc-everything-16, CMAC_AMD_RGP_MARKS: `untimed()` is false whenever `on()` is.)
    times() || sparse() || crate::amd_speed::shader_replace::rgp_marks::untimed()
}

/// 2026-12-25, cut plan T2 (phase 11 K12a): whether a compute dispatch is marked by the
/// family of its program ([`family_mark`]) and not by its pipeline, so that a run of
/// dispatches of one family in one render phase takes one timestamp, not one a dispatch
/// (the timer's own marks slowed the issue of phase 11's dispatches from 0.15-0.21 µs to
/// 0.34-0.43 µs each in the captures). By pass alone (`CMAC_CARD_PASS_TIMES`, whose line
/// sums dispatches by family anyway, `pass::named`), on an AMD card, not with the profiler
/// or `CMAC_DRIVER_MARKERS` (a capture that names each program). On any other card, and in
/// every other mode, the marks are as they were.
#[inline]
pub(crate) fn dispatches_by_family() -> bool {
    static STATE: AtomicU8 = AtomicU8::new(0);
    let on = match STATE.load(Ordering::Relaxed) {
        0 => {
            let on = by_family(pass::on(), times(), crate::hwinfo::amd_card(), cmac_tracy::ON);
            if on {
                tracing::info!(
                    "card pass times (CMAC_CARD_PASS_TIMES): compute dispatches marked by family on this AMD card, one \
                     timestamp a run of one family in one render phase (none with CMAC_DRIVER_MARKERS)"
                );
            }
            STATE.store(1 + u8::from(on), Ordering::Relaxed);
            on
        }
        state => state == 2,
    };
    on && !crate::host::driver_markers_on()
}

/// [`dispatches_by_family`] from what it is made of: the pass timer on, the sums by what ran
/// off, an AMD card, no profiler's build.
fn by_family(pass: bool, times: bool, amd: bool, profiler: bool) -> bool {
    pass && !times && amd && !profiler
}

#[test]
fn dispatches_go_by_family_only_by_pass_alone_on_an_amd_card() {
    assert!(by_family(true, false, true, false));
    // Another card maker's marks are as they were; so are the sums', the profiler's, and
    // those of a run with no pass timer.
    for (pass, times, amd, profiler) in [
        (true, false, false, false),
        (true, true, true, false),
        (true, false, true, true),
        (false, false, true, false),
        (false, true, false, false),
    ] {
        assert!(!by_family(pass, times, amd, profiler), "{pass} {times} {amd} {profiler}");
    }
}

/// The name a compute pipeline's dispatches are marked under with [`dispatches_by_family`]:
/// its program's family (`compute: <family>`, or `compute: other programs`), which the pass
/// line sums under the same group as a mark by the program. Found once a pipeline.
pub(crate) fn family_mark(p: &crate::pipeline::host::HostPipeline) -> &'static str {
    p.card_family.get_or_init(|| {
        let hash: Option<&str> = p.stages.first().map(|s| &*s.shader.hash);
        pass::family_mark(hash)
    })
}

/// 2026-12-25, cut plan T2 for the sums (`CMAC_CARD_TIMES_BY_NAME`, an AMD card, with
/// `CMAC_CARD_TIMES`): whether a draw's or dispatch's mark is keyed by its pipeline's name (its
/// programs, [`pipeline`]) and not by the pipeline object, so that pipelines of the same programs
/// (another blend, depth or raster state, another root signature) one after another take one
/// timestamp, not one each.
///
/// Why it is exact for the lines by program: the sums are by the mark's name ([`sum`],
/// [`accumulate_phase_programs`]), so two stretches one after the other under the same name in
/// the same phase add to the same row whether a timestamp stands between them or not, and their
/// calls merge as [`Calls::merge`] would merge them. What the row's figures then say: its ms a
/// frame are the same work less what the left-out timestamps cost the card; its stretches a frame
/// are fewer and its longest stretch may be longer (two stretches are one). Every name, every row
/// and its format stay. Not with the profiler (its zones are by targets anyway), and only on an
/// AMD card: another card maker's marks are as they were.
#[inline]
pub(crate) fn marks_by_name() -> bool {
    static STATE: AtomicU8 = AtomicU8::new(0);
    match STATE.load(Ordering::Relaxed) {
        0 => {
            let asked = cmac_core::switch::on("CMAC_CARD_TIMES_BY_NAME");
            let on = by_name(times(), asked, crate::hwinfo::amd_card(), cmac_tracy::ON);
            if asked || on {
                tracing::info!(
                    "card times by name (CMAC_CARD_TIMES_BY_NAME): {}",
                    if on {
                        "on: a draw's or dispatch's mark is keyed by its programs, not its pipeline; pipelines of the \
                         same programs one after another take one timestamp (the lines by program keep every row)"
                    } else {
                        "asked, off: only with CMAC_CARD_TIMES on an AMD card, not in a profiler's build"
                    }
                );
            }
            STATE.store(1 + u8::from(on), Ordering::Relaxed);
            on
        }
        state => state == 2,
    }
}

/// [`marks_by_name`] from what it is made of: the sums by what ran on, the switch asked for, an
/// AMD card, no profiler's build.
fn by_name(times: bool, asked: bool, amd: bool, profiler: bool) -> bool {
    times && asked && amd && !profiler
}

#[test]
fn marks_go_by_name_only_with_the_sums_and_the_switch_on_an_amd_card() {
    assert!(by_name(true, true, true, false));
    // Another card maker's marks are as they were; so are those of a run without the switch,
    // without the sums (by pass, T2's families are its own), and of the profiler's build.
    for (times, asked, amd, profiler) in [
        (true, true, false, false),
        (true, false, true, false),
        (false, true, true, false),
        (true, true, true, true),
    ] {
        assert!(!by_name(times, asked, amd, profiler), "{times} {asked} {amd} {profiler}");
    }
}

/// Draws and dispatches marked by name whose pipeline was another than the last one's under the
/// same name and phase: the timestamps [`marks_by_name`] left out since the last report.
static BY_NAME_MERGED: AtomicU64 = AtomicU64::new(0);
/// The marks taken by name since the last report.
static BY_NAME_TAKEN: AtomicU64 = AtomicU64::new(0);

/// [`mark`] of a draw or dispatch of pipeline `p` (the object `pipe`) with [`marks_by_name`]:
/// keyed by its name, whose text is one for all pipelines of the same programs ([`interned`]).
pub(crate) fn mark_by_name(list: &HostList, pipe: u64, p: &crate::pipeline::host::HostPipeline) {
    if !on() {
        return;
    }
    let Cow::Borrowed(name) = pipeline(p) else {
        // (`pipeline` always lends its kept text.)
        return mark(list, pipe, || pipeline(p));
    };
    let scope = SCOPE.get();
    let (by_name, by_pipe) = (mark_key(name.as_ptr() as u64, scope), mark_key(pipe, scope));
    let last_pipe = list.zones.pipe.swap(by_pipe, Ordering::Relaxed);
    match merged(list.zones.key.load(Ordering::Relaxed), by_name, last_pipe, by_pipe) {
        Some(true) => {
            BY_NAME_MERGED.fetch_add(1, Ordering::Relaxed);
        }
        Some(false) => {
            BY_NAME_TAKEN.fetch_add(1, Ordering::Relaxed);
        }
        None => {}
    }
    mark(list, name.as_ptr() as u64, || Cow::Borrowed(name));
}

/// What a draw or dispatch marked by name does to the count: a mark taken (`Some(false)`: the
/// last mark is of another name or phase, where a mark by pipeline is taken too), a mark left out
/// (`Some(true)`: the same name and phase, another pipeline, where one by pipeline would have been
/// taken), or neither (the same pipeline: no mark either way). `last`: the list's last mark's key;
/// `last_pipe`: the pipeline key at the list's last draw or dispatch marked by name.
fn merged(last: u64, by_name: u64, last_pipe: u64, by_pipe: u64) -> Option<bool> {
    if last != by_name {
        Some(false)
    } else if last_pipe != by_pipe {
        Some(true)
    } else {
        None
    }
}

#[test]
fn a_mark_by_name_is_left_out_only_for_another_pipeline_of_the_same_programs() {
    let (a, b) = (mark_key(0x1000, None), mark_key(0x2000, None));
    let (p, q) = (mark_key(0x10, None), mark_key(0x20, None));
    // Another name (or the list's first): a mark, as by pipeline.
    assert_eq!(merged(0, a, 0, p), Some(false));
    assert_eq!(merged(b, a, q, p), Some(false));
    // The same name, the same pipeline: no mark either way.
    assert_eq!(merged(a, a, p, p), None);
    // The same name, another pipeline: the one left out.
    assert_eq!(merged(a, a, q, p), Some(true));
    // Another phase is another key, so the same name there takes a mark.
    let phase: &'static str = "phase 11";
    assert_ne!(mark_key(0x1000, Some(phase)), a);
}

#[test]
fn the_same_text_is_kept_once() {
    let a = interned(String::from("draws: pixel 0123456789abcdef + vertex fedcba9876543210"));
    let b = interned(String::from("draws: pixel 0123456789abcdef + vertex fedcba9876543210"));
    let c = interned(String::from("draws: pixel 0123456789abcdef + vertex 0000000000000000"));
    assert_eq!(a.as_ptr(), b.as_ptr());
    assert_ne!(a.as_ptr(), c.as_ptr());
    assert_eq!(a, "draws: pixel 0123456789abcdef + vertex fedcba9876543210");
}

/// The line and the black box's window of [`marks_by_name`] at a report of the sums over
/// `frames` frames.
fn by_name_report(frames: f64) {
    if !marks_by_name() {
        return;
    }
    let (merged, taken) = (BY_NAME_MERGED.swap(0, Ordering::Relaxed), BY_NAME_TAKEN.swap(0, Ordering::Relaxed));
    tracing::info!(
        "card times by name (CMAC_CARD_TIMES_BY_NAME), per frame over {frames:.0} frames: {:.1} draw and dispatch \
         marks taken, {:.1} left out (another pipeline of the same programs right behind)",
        taken as f64 / frames,
        merged as f64 / frames
    );
    if mudskipper_blackbox::running() {
        mudskipper_blackbox::set_meta("card_times.by_name", "on");
        crate::blackbox::note_card_times_by_name([merged, taken, frames as u64, 0]);
    }
}

/// Marks a list keeps: one timestamp each and one at the close. By
/// pipeline a list marks far more often than for the profiler's zones.
fn limit() -> usize {
    // (By pass 1023 since 2026-12-23: with 255 a drive left 200 marks a frame out, whose work
    // went to their list's last group.)
    if times() { 4095 } else if sparse() || pass::on() { 1023 } else { 255 }
}

/// Marks not taken since the last report because their list was full.
static FULL: AtomicU64 = AtomicU64::new(0);

/// Frames presented since the last report: what the sums are divided by.
/// (The frame line's own count is of its last second only, and the line
/// and the report come every five.)
static FRAMES: AtomicU64 = AtomicU64::new(0);

/// At each frame presented.
#[inline(always)]
pub(crate) fn frame() {
    if times() {
        FRAMES.fetch_add(1, Ordering::Relaxed);
    }
    // (By pass: a frame begins on each queue's clock, 2026-12-22.)
    if pass::on() {
        pass::frame();
    }
}

thread_local! {
    /// What the title is recording on this thread ([`title_records`]).
    static SCOPE: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// Says what the title records on this thread from here on (`None`:
/// nothing named), and what was said before: the name of a zone around
/// the work recorded meanwhile. For a hook around a stretch of the
/// title's recording, which puts back what it got.
pub fn title_records(what: Option<&'static str>) -> Option<&'static str> {
    SCOPE.replace(what)
}

/// The render phase the title records on this thread ([`title_records`]).
pub(crate) fn scope() -> Option<&'static str> {
    SCOPE.get()
}

/// Whether the title's render phases are to be named: the card's times, or
/// `CMAC_RT_STATE_LOG` (`crate::rtstate`, which reads [`scope`]; 2026-12-23). And
/// `CMAC_CUT_DIAG` (`crate::cutdiag`, by phase number; 2026-12-25). And
/// `CMAC_AMD_RT_BUILD_QUEUE` (`crate::rtq`, which moves phase 78's builds; 2026-12-25). And
/// `CMAC_AMD_QUERY_REPORT` (`crate::queryreport`, by phase number; 2026-12-25).
pub fn phases_named() -> bool {
    on() || crate::rtstate::on() || crate::cutdiag::on() || crate::rtq::on() || crate::twinreaders::on() || crate::queryreport::on()
        // (Speed plan p07-s1: the phases named with CMAC_AMD_W0_COUNTERS on AMD; off, false.)
        || crate::amd_speed::submission::pipe_stats::on()
        // (Mud-Vision, 2026-12-29: its phase edges and STAMPS on AMD, `mudvision::switches::wants_phases`; off, false.)
        || crate::gdfg::mudvision::switches::wants_phases()
}

/// The timestamps of a list and where they are read.
struct Stamps {
    heap: ID3D12QueryHeap,
    /// Room for the heap's timestamps twice: a close reads them back into
    /// the first half, and a close that measures the read-back
    /// ([`PROBE_EVERY`]) into the second half first.
    back: ID3D12Resource,
    /// `back`, mapped for as long as it lives.
    at: *const u64,
    /// The heap's timestamps: the bytes of half of `back`, over 8.
    count: u32,
}

/// A place in a list where its work became another kind.
struct Mark {
    scope: Option<&'static str>,
    name: Cow<'static, str>,
    /// The draws and dispatches recorded behind it ([`work`]).
    calls: Calls,
}

/// A draw or dispatch just recorded ([`work`]).
#[derive(Clone, Copy, Debug)]
pub(crate) enum Work {
    /// A dispatch of so many thread groups, of the program's thread-group
    /// size where known.
    Dispatch([u32; 3], Option<[u32; 3]>),
    /// A draw (a mesh draw too).
    Draw,
    /// An indirect command: a dispatch (`true`) or a draw.
    Indirect(bool),
}

/// The draws and dispatches recorded behind a mark, or under a kind of
/// work in a render phase ([`report`]'s lines by program). With
/// `CMAC_CARD_TIMES` only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Calls {
    dispatches: u64,
    draws: u64,
    indirect_dispatches: u64,
    indirect_draws: u64,
    /// The first direct dispatch's groups, and its thread-group size.
    groups: Option<[u32; 3]>,
    size: Option<[u32; 3]>,
    /// A direct dispatch of other groups than `groups` came too.
    varied: bool,
    /// The groups of all direct dispatches together.
    all_groups: u64,
}

impl Calls {
    fn add(&mut self, work: Work) {
        match work {
            Work::Dispatch(groups, size) => {
                self.dispatches += 1;
                self.all_groups += groups.iter().map(|&n| u64::from(n)).product::<u64>();
                match self.groups {
                    None => (self.groups, self.size) = (Some(groups), size),
                    Some(first) => self.varied |= first != groups,
                }
            }
            Work::Draw => self.draws += 1,
            Work::Indirect(true) => self.indirect_dispatches += 1,
            Work::Indirect(false) => self.indirect_draws += 1,
        }
    }

    fn merge(&mut self, other: &Calls) {
        self.dispatches += other.dispatches;
        self.draws += other.draws;
        self.indirect_dispatches += other.indirect_dispatches;
        self.indirect_draws += other.indirect_draws;
        self.all_groups += other.all_groups;
        match (self.groups, other.groups) {
            (None, _) => (self.groups, self.size) = (other.groups, other.size),
            (Some(a), Some(b)) => self.varied |= a != b,
            (Some(_), None) => {}
        }
        self.varied |= other.varied;
    }

    /// The calls over `frames`: so many a frame of each kind there was,
    /// and the first dispatch's groups (`x`x`y`x`z`), its thread-group
    /// size, whether others differed and the mean groups of a dispatch.
    /// Empty for none.
    fn said(&self, frames: f64) -> String {
        let mut parts = Vec::new();
        for (n, what) in [
            (self.dispatches, "dispatches"),
            (self.draws, "draws"),
            (self.indirect_dispatches, "indirect dispatches"),
            (self.indirect_draws, "indirect draws"),
        ] {
            if n > 0 {
                parts.push(format!("{:.1} {what}", n as f64 / frames));
            }
        }
        if let Some([x, y, z]) = self.groups {
            let size = self.size.map_or(String::new(), |[a, b, c]| format!(" of {a}x{b}x{c} threads"));
            let mean = self.all_groups as f64 / self.dispatches.max(1) as f64;
            let varied = if self.varied { format!(", others differ, {mean:.0} groups a dispatch") } else { String::new() };
            parts.push(format!("groups {x}x{y}x{z}{size}{varied}"));
        }
        parts.join(", ")
    }

    /// Draws and dispatches of all kinds.
    fn count(&self) -> u64 {
        self.dispatches + self.draws + self.indirect_dispatches + self.indirect_draws
    }
}

/// After a draw or dispatch is recorded into `list`, with `CMAC_CARD_TIMES`:
/// counted under the list's last mark (where its time is), with a
/// dispatch's groups. Nothing otherwise; `what` is not called.
#[inline(always)]
pub(crate) fn work(list: &HostList, what: impl FnOnce() -> Work) {
    if times() {
        worked(&list.zones, what());
    }
}

/// [`work`] for the marks `zones`.
#[inline(never)]
fn worked(zones: &OnList, what: Work) {
    let mut m = zones.marks();
    if !m.on {
        return;
    }
    if let Some(last) = m.marks.last_mut() {
        last.calls.add(what);
    }
}

#[derive(Default)]
struct Marks {
    stamps: Option<Stamps>,
    /// Mark `i` is at timestamp `i`.
    marks: Vec<Mark>,
    /// Whether this recording takes timestamps: a profiler was connected
    /// at its first mark.
    on: bool,
    /// Timestamps the close copied out (0: none): one for each mark and
    /// the close's.
    closed: usize,
    /// The close measured its read-back ([`PROBE_EVERY`]): one more
    /// timestamp is behind those, taken after a read-back.
    probed: bool,
    /// The timestamps the close took are in the read-back buffer once the
    /// list has run: read back by the close itself, or, a title list's with
    /// `CMAC_CARD_TIMES`, by its submission's list of read-backs
    /// ([`resolve_once`], [`resolve_all`]) that was sent behind it.
    resolved: bool,
    /// With `CMAC_CARD_TIMES`, the native list's COM identity at its close
    /// ([`identity`]): whether it began an `ExecuteCommandLists` call
    /// ([`began_call`]). 0: not known.
    native: usize,
}

// SAFETY: the pointer is into a mapped buffer the struct owns.
unsafe impl Send for Marks {}

/// A host list's marks.
#[derive(Default)]
pub(crate) struct OnList {
    /// What the last mark was for (0: none since the reset).
    key: AtomicU64,
    /// With [`marks_by_name`]: the key a mark by pipeline would have had at the last draw or
    /// dispatch marked by name (0: none since the reset), to count the marks that saved.
    pipe: AtomicU64,
    marks: Mutex<Marks>,
    /// The timing duel's and the listing's pairs (`duel`, 2026-12-23).
    pub(crate) duel: duel::OnList,
}

impl OnList {
    fn marks(&self) -> std::sync::MutexGuard<'_, Marks> {
        self.marks.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// For a list taken into use again.
    pub(crate) fn reset(&self) {
        // (The duel's pairs first: they are kept without the card's times. One load with
        // none held; 2026-12-23.)
        self.duel.reset();
        if !on() {
            // (Speed plan sc-everything-16, CMAC_AMD_RGP_MARKS: a reused list starts its untimed marks afresh.)
            if crate::amd_speed::shader_replace::rgp_marks::untimed() {
                self.key.store(0, Ordering::Relaxed);
            }
            return;
        }
        self.key.store(0, Ordering::Relaxed);
        self.pipe.store(0, Ordering::Relaxed);
        let mut m = self.marks();
        m.marks.clear();
        (m.on, m.closed, m.probed, m.resolved, m.native) = (false, 0, false, false, 0);
    }
}

/// Discards any recorded marks on a list that is skipped without submission,
/// so `landed` does not read stale or unpopulated GPU timestamps for it.
pub(crate) fn discard(list: &HostList) {
    list.zones.reset();
}

/// A heap of `count` timestamps for a list and its read-back buffer: one
/// for each mark the list may take, the close's, and the one a close that
/// measures its read-back takes.
fn stamps(count: u32) -> Option<Stamps> {
    let device = &crate::host::host()?.device;
    let mut heap: Option<ID3D12QueryHeap> = None;
    let mut back: Option<ID3D12Resource> = None;
    let readback = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: u64::from(count) * 8 * 2,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut at = std::ptr::null_mut();
    // SAFETY: plain object creation; a read-back buffer may stay mapped.
    unsafe {
        device
            .CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: count, NodeMask: 0 },
                &mut heap,
            )
            .ok()?;
        device
            .CreateCommittedResource(&readback, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back)
            .ok()?;
        back.as_ref()?.Map(0, None, Some(&mut at)).ok()?;
    }
    crate::hostmem::committed(crate::hostmem::Pool::Diagnostics, &readback, back.as_ref()?);
    Some(Stamps { heap: heap?, back: back?, at: at.cast(), count })
}

/// Before work of kind `what` (not 0) is recorded into `list`: a mark
/// named by `name` if the last one was for another kind or under another
/// phase of the title's.
#[inline(always)]
pub(crate) fn mark(list: &HostList, what: u64, name: impl FnOnce() -> Cow<'static, str>) {
    if !on() {
        // (Speed plan sc-everything-16, CMAC_AMD_RGP_MARKS on AMD: an "ours:" mark with no timestamp.)
        if crate::amd_speed::shader_replace::rgp_marks::untimed() {
            let (scope, key) = (SCOPE.get(), mark_key(what, SCOPE.get()));
            if list.zones.key.swap(key, Ordering::Relaxed) != key {
                crate::amd_speed::shader_replace::rgp_marks::untimed_mark(list.list.quiet(), scope, &name());
            }
        }
        return;
    }
    // 2026-12-15: freeze selection at the first mark through close or discard.
    if sparse() {
        match list.zones.key.load(Ordering::Relaxed) {
            SKIP_SAMPLE => return,
            0 => {
                OBSERVED.fetch_add(1, Ordering::Relaxed);
                if !chosen(list.id(), crate::rev5::frame()) {
                    list.zones.key.store(SKIP_SAMPLE, Ordering::Relaxed);
                    return;
                }
                RECORDED.fetch_add(1, Ordering::Relaxed);
            }
            _ => {}
        }
    }
    let scope = SCOPE.get();
    let key = mark_key(what, scope);
    if list.zones.key.load(Ordering::Relaxed) != key {
        // (With the sums, the timestamp is no work of the list's: [`unseen`]. By pass since
        // 2026-12-22, `CMAC_CARD_TIMES` since 2026-12-23.)
        let to = if unseen() { list.list.quiet() } else { list.list.stamps() };
        marked(to, &list.zones, key, scope, name());
    }
}

/// The key of a mark for work of kind `what` under the title's phase `scope`: a mark is taken
/// where the key changes.
#[inline(always)]
fn mark_key(what: u64, scope: Option<&'static str>) -> u64 {
    (what ^ scope.map_or(0, |s| (s.as_ptr() as u64).rotate_left(32))) | 1
}

/// Whether a title list's timestamps are kept from counting as work of the
/// list's (`crate::rec`): with the sums (`CMAC_CARD_PASS_TIMES` since
/// 2026-12-22, `CMAC_CARD_TIMES` since 2026-12-23, idle-gap plan M2), not
/// with the profiler. A list in which nothing but state was recorded then
/// takes no read-back ([`close`]) and is left out of its submission as in a
/// run that measures nothing, so the run sends the lists an unmeasured one
/// sends and the time between lists is that of normal play (before, every
/// list was sent with `CMAC_CARD_TIMES`, ~200 a frame, and the time between
/// lists counted boundaries normal play does not have).
#[inline]
fn unseen() -> bool {
    summed() && !cmac_tracy::ON
}

/// Whether a title list's close leaves the read-back of its timestamps to
/// its submission ([`resolve_all`]): with the sums, `CMAC_CARD_TIMES`
/// (2026-12-23, idle-gap plan M2) or by pass, `CMAC_CARD_PASS_TIMES`
/// (2026-12-25, cut plan T1), not with the profiler. A read-back at every
/// close stood on the card between every two lists (0.28-0.30 ms a frame
/// measured, "the lists' read-backs of their timestamps"); one list of
/// read-backs behind the submission's lists takes them all, timed as the
/// layer's own work under [`READ_BACKS_NAME`].
///
/// (Why the pass timer was left out on 2026-12-23: no reason is written in
/// that change, 42b86abe, which was scoped to `CMAC_CARD_TIMES`, the one
/// plan M2 asked about. None was found in the code either: a pass landing
/// reads only lists told resolved, as the sums' does ([`landed_on`]); the
/// list of read-backs is one of the layer's own, which the pass line sums
/// under its own name; and the lists of a submission waited for at once
/// land nothing with or without it. What changes for a pass run: no
/// read-back stands between two title lists, and the title lists'
/// read-backs are in the group of [`READ_BACKS_NAME`], not in the line's
/// "the lists' read-backs", which then measures the layer's own lists'.)
#[inline]
pub(crate) fn resolve_once() -> bool {
    summed() && !cmac_tracy::ON
}

/// The name a submission's list of read-backs ([`resolve_all`]) is timed
/// under.
pub(crate) const READ_BACKS_NAME: &str = "layer: read-backs of the timestamps of a submission's lists";

/// The mark of the list of copies back behind a submission's lists
/// (`crate::host::HostList::record_behind`, `crate::copyback`).
pub(crate) const COPYBACK_NAME: &str = "layer: copies back behind the lists";

/// [`mark`] for work of the layer's own, by its name.
#[inline(always)]
pub(crate) fn own(list: &HostList, name: &'static str) {
    mark(list, name.as_ptr() as u64, || Cow::Borrowed(name));
}

/// [`own`] for the copy of a depth texture into its colour twin (`into`) or of the twin back, by
/// the texture's shape, the range `sub` and the program this thread bound last: behind a copy back
/// that is the one that wrote the twin. 2026-12-25.
#[inline(always)]
pub(crate) fn twin(list: &HostList, depth: &windows::Win32::Graphics::Direct3D12::ID3D12Resource, stencil: bool, sub: [u32; 6], into: bool) {
    if times() {
        twin_mark(list, depth, stencil, sub, into);
    }
}

#[cold]
fn twin_mark(list: &HostList, depth: &windows::Win32::Graphics::Direct3D12::ID3D12Resource, stencil: bool, sub: [u32; 6], into: bool) {
    use std::hash::{Hash, Hasher};
    // SAFETY: a live texture.
    let d = unsafe { depth.GetDesc() };
    let program = crate::same::bound_last();
    let mut key = std::collections::hash_map::DefaultHasher::new();
    (d.Width, d.Height, d.DepthOrArraySize, d.MipLevels, d.Format.0, stencil, sub, into, &program).hash(&mut key);
    mark(list, key.finish(), || {
        let (way, by) = if into { ("into its twin", "before it") } else { ("back from its twin", "by") };
        let part = if sub == crate::barriers::WHOLE { String::new() } else { format!(", part {sub:?}") };
        let plane = if stencil { ", stencil" } else { "" };
        Cow::Owned(format!(
            "layer: depth texture {}x{}x{}, {} levels, format {}{plane}{part}, {way}, {by} {program}",
            d.Width, d.Height, d.DepthOrArraySize, d.MipLevels, d.Format.0
        ))
    });
}

/// A mark of `zones`, the marks of `list`, open.
fn marked(
    list: &ID3D12GraphicsCommandList,
    zones: &OnList,
    key: u64,
    scope: Option<&'static str>,
    name: Cow<'static, str>,
) {
    let limit = limit();
    zones.key.store(key, Ordering::Relaxed);
    let mut m = zones.marks();
    if m.marks.is_empty() {
        m.on = summed() || sparse() || cmac_tracy::connected();
        if m.on && m.stamps.is_none() {
            m.stamps = stamps(limit as u32 + 2);
            m.on = m.stamps.is_some();
        }
    }
    if !m.on {
        return;
    }
    if m.marks.len() == limit {
        if sparse() {
            // No close query or resolve for a partial recording.
            m.on = false;
        }
        FULL.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let at = m.marks.len() as u32;
    if crate::host::driver_markers_on() {
        // 2026-12-24, profiling only (`CMAC_DRIVER_MARKERS`, AMD): the same
        // name as a marker the driver sees, so AMD's GPU profiler can tell
        // the work behind this timestamp by phase and program. ANSI text
        // (metadata 0), "ours: <phase> / <kind>".
        let text = format!("ours: {} / {}\0", scope.unwrap_or("no phase"), name);
        // SAFETY: an open list; the runtime copies the bytes on record.
        unsafe { list.SetMarker(0, Some(text.as_ptr().cast()), text.len() as u32) };
    }
    if let Some(stamps) = &m.stamps {
        // SAFETY: an open list and its own heap.
        unsafe { list.EndQuery(&stamps.heap, D3D12_QUERY_TYPE_TIMESTAMP, at) };
    }
    m.marks.push(Mark { scope, name, calls: Calls::default() });
}

/// At the close of `list`, behind everything recorded into it: the last
/// timestamp, and all of them into the list's buffer (with
/// [`resolve_once`], by its submission instead).
pub(crate) fn close(list: &HostList) {
    if !on() {
        return;
    }
    if sparse() && list.zones.key.load(Ordering::Relaxed) == SKIP_SAMPLE {
        return;
    }
    // (With the sums: a list with nothing but state and our own timestamps
    // drops its marks and stays as it would be unmeasured; [`unseen`].)
    if unseen() && !list.list.worked() {
        list.zones.reset();
        return;
    }
    close_on(list.list.stamps(), &list.zones, resolve_once());
}

/// [`close`] of `list`, whose marks are `zones`. `later`: the read-back is
/// left to the submission ([`resolve_all`]), and none is measured.
fn close_on(list: &ID3D12GraphicsCommandList, zones: &OnList, later: bool) {
    let mut m = zones.marks();
    let count = m.marks.len() as u32;
    if !m.on || count == 0 {
        return;
    }
    if m.stamps.is_none() {
        return;
    }
    // (Lane idle2-copy, 2026-12-23: which list begins a call, for the time between lists.)
    m.native = if times() { identity(list) } else { 0 };
    let Some(stamps) = &m.stamps else {
        return;
    };
    if later {
        // SAFETY: an open list and its own heap.
        unsafe { list.EndQuery(&stamps.heap, D3D12_QUERY_TYPE_TIMESTAMP, count) };
        (m.closed, m.probed, m.resolved) = (count as usize + 1, false, false);
        return;
    }
    // One close in so many measures what the read-back takes: the same
    // read-back first, into the buffer's second half, and a timestamp
    // behind it. The read-back that counts then takes that timestamp too.
    // (Tidied for the code checker, 2026-12-07: same behaviour.)
    let probed = summed() && PROBES.fetch_add(1, Ordering::Relaxed).is_multiple_of(PROBE_EVERY);
    // SAFETY: an open list, its own heap and read-back buffer.
    unsafe {
        list.EndQuery(&stamps.heap, D3D12_QUERY_TYPE_TIMESTAMP, count);
        if probed {
            let half = u64::from(stamps.count) * 8;
            list.ResolveQueryData(&stamps.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, count + 1, &stamps.back, half);
            list.EndQuery(&stamps.heap, D3D12_QUERY_TYPE_TIMESTAMP, count + 1);
        }
        list.ResolveQueryData(&stamps.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, count + 1 + u32::from(probed), &stamps.back, 0);
    }
    (m.closed, m.probed, m.resolved) = (count as usize + 1, probed, true);
}

/// Whether one of `lists`, title lists a submission sends, has timestamps
/// its close left to be read back ([`resolve_once`]).
pub(crate) fn unresolved<'a>(mut lists: impl Iterator<Item = &'a HostList>) -> bool {
    lists.any(|list| {
        let m = list.zones.marks();
        m.on && m.closed != 0 && !m.resolved
    })
}

/// Into `list`, open, a list of the layer's own that goes behind the title
/// lists of a submission on their queue (2026-12-23, idle-gap plan M2): the
/// read-back of the timestamps of each of `lists` whose close left it
/// ([`resolve_once`]), each once. Those read are told resolved, so their
/// landing reads them; one whose list of read-backs never goes is not read.
/// How many were read back.
pub(crate) fn resolve_all<'a>(list: &ID3D12GraphicsCommandList, lists: impl Iterator<Item = &'a HostList>) -> usize {
    let mut read = 0;
    for host in lists {
        let mut m = host.zones.marks();
        if !m.on || m.closed == 0 || m.resolved {
            continue;
        }
        let Some(stamps) = &m.stamps else {
            continue;
        };
        // SAFETY: an open list of ours; the heap and buffer are the title
        // list's, which runs ahead of this one on the same queue and lands
        // with it.
        unsafe {
            list.ResolveQueryData(&stamps.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, m.closed as u32, &stamps.back, 0);
        }
        m.resolved = true;
        read += 1;
    }
    read
}

/// A list's read-back of its timestamps is on the card behind its last
/// timestamp, in the time before the next list ([`between`]). One close in
/// this many measures it, on lists as they come.
const PROBE_EVERY: u64 = 8;

/// The closes since the start, for [`PROBE_EVERY`].
static PROBES: AtomicU64 = AtomicU64::new(0);

/// What the measured read-backs took since the last report, per host queue.
static READ_BACKS: [Mutex<Sum>; 2] = [const { Mutex::new(Sum { stretches: 0, ticks: 0, longest: 0 }) }; 2];

/// A list of the layer's own ([`layer`]), one recording of it: its one
/// mark, the host queue that runs it, and where among its submission's
/// lists it runs.
pub(crate) struct Layer {
    /// The list, for [`layer_close`] to find it by.
    list: usize,
    zones: OnList,
    queue: usize,
    /// Sent to the graphics queue at once, ahead of its submission's
    /// lists; else among them, on the submission's queue.
    ahead: bool,
    /// Among them: before the submission's title list of this place in
    /// the order they run (their number: behind all of them). Set by
    /// [`layers_before`].
    at: Option<usize>,
    /// Ahead of the others of its place, whenever it was recorded
    /// ([`layer_first`]).
    first: bool,
    /// Sent ahead: how it was sent, a submission of its own. Among the
    /// submission's lists, it is sent as they are.
    sent: Sending,
}

thread_local! {
    /// The layer's own lists recorded on this thread for the submission
    /// it prepares, in the order they were closed ([`layers_sent`] takes
    /// them).
    static LAYERS: RefCell<Vec<Layer>> = const { RefCell::new(Vec::new()) };
}

/// Layers whose runs were read, or will not be: their timestamps are
/// used again by the next [`layer`].
static SPARE: Mutex<Vec<Layer>> = Mutex::new(Vec::new());

/// At the start of `list`, a list of the layer's own, open and recorded
/// while a submission is prepared on this thread (or, the present's copy,
/// right before it): its first timestamp, under `name`. `ahead`: the list
/// goes to the graphics queue at once, ahead of the submission's lists;
/// else it runs among them. A send ahead held for the submission's own call
/// (`crate::foldsends`) runs among them, before its first title list.
/// [`layer_close`] takes its last.
pub(crate) fn layer(list: &ID3D12GraphicsCommandList, ahead: bool, name: &'static str) {
    if !on() || !(summed() || cmac_tracy::connected()) {
        return;
    }
    let spare = SPARE.lock().unwrap_or_else(|e| e.into_inner()).pop();
    let mut layer = match spare {
        Some(layer) => layer,
        None => {
            // One mark, the close's, and a measured read-back's.
            // (Speed plan sc-gpu-05: two marks more with CMAC_AMD_W0_COUNTERS on AMD; off, 3.)
            let Some(stamps) = stamps(crate::amd_speed::texture_upload::layer_stamps()) else {
                return;
            };
            let zones = OnList::default();
            zones.marks().stamps = Some(stamps);
            Layer { list: 0, zones, queue: 0, ahead: false, at: None, first: false, sent: Sending::default() }
        }
    };
    layer.zones.reset();
    // A send ahead held for the submission's own call (`crate::foldsends`) runs among its
    // lists, before its first title list.
    let held = ahead && crate::foldsends::holding();
    (layer.list, layer.queue, layer.ahead, layer.at) =
        (list.as_raw() as usize, crate::queues::GRAPHICS, ahead && !held, held.then_some(0));
    (layer.first, layer.sent) = (false, Sending::default());
    marked(list, &layer.zones, key(name), None, Cow::Borrowed(name));
    LAYERS.with(|l| l.borrow_mut().push(layer));
}

/// A mark under `name` inside `list`, a list of the layer's own that [`layer`] began and that is
/// not closed yet: its work from here on is summed under `name` (the AMD speed plan's sc-gpu-05,
/// `crate::amd_speed::texture_upload::split_on`). Only where the layer's heap has room for it, its
/// close's and a measured read-back's timestamps ([`stamps`]); nothing otherwise.
pub(crate) fn layer_mark(list: &ID3D12GraphicsCommandList, name: &'static str) {
    if !on() {
        return;
    }
    let at = list.as_raw() as usize;
    LAYERS.with(|layers| {
        if let Some(layer) = layers.borrow().iter().rev().find(|x| x.list == at && x.zones.marks().closed == 0) {
            let room = {
                let m = layer.zones.marks();
                m.on && !m.marks.is_empty() && m.stamps.as_ref().is_some_and(|s| m.marks.len() + 3 <= s.count as usize)
            };
            if room {
                marked(list, &layer.zones, key(name), None, Cow::Borrowed(name));
            }
        }
    });
}

/// Before `list`, a list of the layer's own that [`layer`] began, is
/// closed: [`close`] for it.
pub(crate) fn layer_close(list: &ID3D12GraphicsCommandList) {
    if !on() {
        return;
    }
    let at = list.as_raw() as usize;
    LAYERS.with(|layers| {
        if let Some(layer) = layers.borrow_mut().iter_mut().rev().find(|x| x.list == at && x.zones.marks().closed == 0) {
            close_on(list, &layer.zones, false);
            // (A send ahead goes to its queue right after its close.)
            if layer.ahead
                && times()
                && let Some(host) = crate::host::host()
            {
                layer.sent = Sending::now(host, crate::queues::GRAPHICS, ORIGIN_AHEAD);
            }
        }
    });
}

/// `list`, one that [`layer`] began, runs ahead of the lists of its place
/// recorded before it (`crate::foldsends::hold_first`).
pub(crate) fn layer_first(list: &ID3D12GraphicsCommandList) {
    if !on() {
        return;
    }
    let at = list.as_raw() as usize;
    LAYERS.with(|layers| {
        if let Some(layer) = layers.borrow_mut().iter_mut().rev().find(|x| x.list == at) {
            layer.first = true;
        }
    });
}

/// What a mark of the layer's own work under `name` is told from the one
/// before it by ([`OnList::key`]).
fn key(name: &'static str) -> u64 {
    name.as_ptr() as u64 | 1
}

/// Marks a list its owner lands keeps ([`OwnerLanded`]): frame generation's
/// take two.
const OWNER_LANDED_MARKS: usize = 2;

/// The marks of a list of the layer's own that is no flight's (frame
/// generation's, `crate::dlssfg`): its owner sends it to the graphics
/// queue itself, and lands it once it knows the list has run. With the
/// sums on only; nothing otherwise.
#[derive(Default)]
pub(crate) struct OwnerLanded {
    zones: OnList,
    /// How the list was sent, a submission of its own.
    sent: Sending,
}

impl OwnerLanded {
    /// At the start of `list`, open: its first timestamp, under `name`.
    /// The marks of a run before it that did not land ([`Self::landed`])
    /// are dropped.
    pub(crate) fn begin(&mut self, list: &ID3D12GraphicsCommandList, name: &'static str) {
        if !summed() {
            return;
        }
        self.zones.reset();
        {
            let mut m = self.zones.marks();
            if m.stamps.is_none() {
                // Its marks, the close's, and a measured read-back's.
                m.stamps = stamps(OWNER_LANDED_MARKS as u32 + 2);
            }
            if m.stamps.is_none() {
                return;
            }
        }
        marked(list, &self.zones, key(name), None, Cow::Borrowed(name));
    }

    /// Before work of another kind is recorded into `list`: a mark under
    /// `name`, if the last one was under another. Nothing if [`Self::begin`]
    /// took no timestamp; a mark past [`OWNER_LANDED_MARKS`] is not taken
    /// but counted ([`FULL`]).
    pub(crate) fn mark(&self, list: &ID3D12GraphicsCommandList, name: &'static str) {
        if !summed() {
            return;
        }
        let key = key(name);
        if self.zones.key.load(Ordering::Relaxed) == key {
            return;
        }
        let taken = self.zones.marks().marks.len();
        if taken == 0 {
            return;
        }
        if taken == OWNER_LANDED_MARKS {
            FULL.fetch_add(1, Ordering::Relaxed);
            return;
        }
        marked(list, &self.zones, key, None, Cow::Borrowed(name));
    }

    /// Before `list` is closed and sent to the graphics queue, behind
    /// everything recorded into it: [`close`] for it, and how it is sent.
    pub(crate) fn close(&mut self, host: &crate::host::Host, list: &ID3D12GraphicsCommandList) {
        if !summed() {
            return;
        }
        close_on(list, &self.zones, false);
        // (How it was sent is for the time between lists, which the sums
        // by what ran alone say.)
        if times() && self.zones.marks().closed != 0 {
            self.sent = Sending::now(host, crate::queues::GRAPHICS, ORIGIN_OWNER);
        }
    }

    /// The list was closed and not sent after all: nothing of it lands.
    pub(crate) fn not_sent(&mut self) {
        if summed() {
            self.zones.reset();
        }
    }

    /// The card has run the list, which the caller knows by the fence it
    /// signalled behind it: [`landed`] for it, once for each run. Lists of
    /// one owner land in the order they ran.
    pub(crate) fn landed(&mut self) {
        if !summed() {
            return;
        }
        landed_on(crate::queues::GRAPHICS, &self.zones, self.sent);
        self.zones.reset();
    }
}

/// A wait a host queue was told to make before it runs what is sent to it
/// from then on ([`behind`]): for the copy queue's fence.
pub(crate) const WAIT_COPY: u8 = 1;
/// For the other host queue's fence.
pub(crate) const WAIT_OTHER: u8 = 2;
/// The compute queue's, for the relay's fetch of card copies.
pub(crate) const WAIT_FETCH: u8 = 4;

/// The last [`report`] window's time the graphics queue stood sent and not
/// begun behind a wait for the copy queue, µs a frame, and of it behind the
/// present, as `pack_u32x2` (lane idle-host, 2026-12-23; 0 without
/// `CMAC_CARD_TIMES`): the black box's `copy_waits` event
/// (`crate::host::copy_line`).
static COPY_WAIT_US: AtomicU64 = AtomicU64::new(0);

/// [`COPY_WAIT_US`], taken (so a window is sent once).
pub(crate) fn take_copy_wait_us() -> u64 {
    COPY_WAIT_US.swap(0, Ordering::Relaxed)
}

/// The waits (`WAIT_`) put on each host queue since a submission's first
/// lists were last sent to it.
static WAITS: [AtomicU8; 2] = [const { AtomicU8::new(0) }; 2];

/// Host queue `queue` was told to make the wait `what` (a `WAIT_`): the
/// next submission sent to it stands behind it. With the sums on only.
pub(crate) fn behind(queue: usize, what: u8) {
    if times() {
        WAITS[queue].fetch_or(what, Ordering::Relaxed);
    }
}

/// What a submission stood behind, for the report: the waits `behind`
/// (`WAIT_` bits) put on its queue ahead of it.
fn behind_name(behind: u8) -> &'static str {
    match behind {
        0 => "no wait put on the queue",
        WAIT_COPY => "behind a wait for the copy queue",
        WAIT_OTHER => "behind a wait for the other queue",
        WAIT_FETCH => "behind a wait for the relay's fetch",
        _ => "behind waits of several kinds",
    }
}

/// How lists came to their queue: the submission they were sent as, by a
/// number of its own (0: none taken); what the queue's clock read before
/// the call that sent its first lists (0: not read); the waits put on
/// the queue ahead of them (`WAIT_` bits); and who sent it (`ORIGIN_`).
#[derive(Clone, Copy, Default)]
pub(crate) struct Sending {
    submission: u64,
    clock: u64,
    behind: u8,
    origin: u8,
}

impl Sending {
    /// A submission about to go to host queue `queue`, sent by `origin`.
    fn now(host: &crate::host::Host, queue: usize, origin: u8) -> Self {
        static SUBMISSIONS: AtomicU64 = AtomicU64::new(0);
        Sending {
            submission: SUBMISSIONS.fetch_add(1, Ordering::Relaxed) + 1,
            clock: host.queue_clock(queue).map_or(0, |(now, _)| now),
            behind: WAITS[queue].swap(0, Ordering::Relaxed),
            origin,
        }
    }
}

/// Who sent a submission (lane idle2-copy, 2026-12-23, idle-2 plan 2a): the
/// time a submission stood sent and not begun, by its sender, so that the
/// boundaries that are not the title's own calls are named.
pub(crate) const ORIGIN_OTHER: u8 = 0;
/// `Host::submit`'s submission sent ahead (a title `ExecuteCommandLists`).
pub(crate) const ORIGIN_TITLE: u8 = 1;
/// `Host::submit`'s submission waited for at once.
pub(crate) const ORIGIN_SYNC: u8 = 2;
/// The present's copy, a submission of its own before the present.
pub(crate) const ORIGIN_PRESENT: u8 = 3;
/// A list of the layer's own sent ahead of a submission's lists (texture
/// sends, tile mappings: [`layer`] with `ahead`).
pub(crate) const ORIGIN_AHEAD: u8 = 4;
/// A list its owner sends and lands (frame generation's, [`OwnerLanded`]).
pub(crate) const ORIGIN_OWNER: u8 = 5;
const ORIGINS: usize = 6;

/// An `ORIGIN_`'s name in the report.
fn origin_name(origin: u8) -> &'static str {
    match origin {
        ORIGIN_TITLE => "the title's submissions",
        ORIGIN_SYNC => "submissions waited for at once",
        ORIGIN_PRESENT => "the present's copy",
        ORIGIN_AHEAD => "the layer's sends ahead",
        ORIGIN_OWNER => "frame generation's lists",
        _ => "others",
    }
}

thread_local! {
    /// How the submission this thread prepares was sent, from its first
    /// lists' send on.
    static SENT: Cell<Sending> = const { Cell::new(Sending { submission: 0, clock: 0, behind: 0, origin: 0 }) };
    /// Who sends the submission this thread prepares ([`origin`]).
    static ORIGIN: Cell<u8> = const { Cell::new(ORIGIN_OTHER) };
    /// `ExecuteCommandLists` calls made for the submission this thread
    /// prepares ([`calling`]).
    static CALLS: Cell<u32> = const { Cell::new(0) };
}

/// The submission this thread prepares is sent by `origin` (an `ORIGIN_`):
/// told before its first lists go ([`sending`]). With the sums on only.
pub(crate) fn origin(origin: u8) {
    if times() {
        ORIGIN.set(origin);
    }
}

/// The lists that begin an `ExecuteCommandLists` call of a submission after
/// its first call (lane idle2-copy, 2026-12-23, idle-2 plan 2b), by the
/// submission's number and the list's COM identity: the time before such a
/// list is told apart from the time between two lists of one call
/// ([`Gaps::next_call`]). Taken as the list lands.
static CALL_FIRSTS: Mutex<Vec<(u64, usize)>> = Mutex::new(Vec::new());
/// [`CALL_FIRSTS`] is cleared past this many (lists sent and never landed:
/// a submission waited for at once).
const CALL_FIRSTS_MOST: usize = 512;

/// A list's COM identity: its `IUnknown` (the one pointer COM keeps the
/// same for every interface of an object).
fn identity(list: &impl Interface) -> usize {
    list.cast::<windows::core::IUnknown>().map_or(0, |u| u.as_raw() as usize)
}

/// An `ExecuteCommandLists` call of `lists` is about to go to a queue for
/// the submission this thread prepares ([`sending`] noted it): its first
/// list, after the submission's first call, begins a call. With the sums
/// on only.
pub(crate) fn calling<T: Interface>(lists: &[Option<T>]) {
    if !times() {
        return;
    }
    let submission = SENT.get().submission;
    if submission == 0 {
        return;
    }
    let calls = CALLS.get();
    CALLS.set(calls + 1);
    if calls == 0 {
        return;
    }
    if let Some(Some(first)) = lists.first() {
        let id = identity(first);
        let mut firsts = CALL_FIRSTS.lock().unwrap_or_else(|e| e.into_inner());
        if firsts.len() >= CALL_FIRSTS_MOST {
            firsts.clear();
        }
        firsts.push((submission, id));
    }
}

/// Whether the list `native` (its [`identity`]) of `submission` began an
/// `ExecuteCommandLists` call after the submission's first ([`calling`]):
/// taken.
fn began_call(submission: u64, native: usize) -> bool {
    if submission == 0 || native == 0 {
        return false;
    }
    let mut firsts = CALL_FIRSTS.lock().unwrap_or_else(|e| e.into_inner());
    match firsts.iter().position(|&f| f == (submission, native)) {
        Some(i) => {
            firsts.swap_remove(i);
            true
        }
        None => false,
    }
}

/// Before lists of the submission this thread prepares go to host queue
/// `queue`: noted at the first of them, for the time between lists
/// ([`between`]). With the sums on only.
pub(crate) fn sending(host: &crate::host::Host, queue: usize) {
    // (`CMAC_CARD_DRY_COUNTS`: what the card's time without work was made of, if it had none.)
    crate::host::sendprep::dry::sending(host);
    if !times() {
        return;
    }
    if SENT.get().submission == 0 {
        SENT.set(Sending::now(host, queue, ORIGIN.take()));
        CALLS.set(0);
    } else {
        // A wait put between a submission's sends holds lists inside it,
        // not the next submission.
        WAITS[queue].store(0, Ordering::Relaxed);
    }
}

/// What [`sending`] noted for the submission this thread prepared, for its
/// flight, which lands its lists with it ([`landed`]).
pub(crate) fn sent_at() -> Sending {
    ORIGIN.set(ORIGIN_OTHER);
    CALLS.set(0);
    SENT.take()
}

/// In a submission's preparing on host queue `queue`, once the lists of
/// the layer's own that run before its title list of place `run` (in the
/// order they run) are recorded: those not placed yet are placed there.
pub(crate) fn layers_before(run: usize, queue: usize) {
    if !on() {
        return;
    }
    LAYERS.with(|layers| {
        for layer in layers.borrow_mut().iter_mut().filter(|x| !x.ahead && x.at.is_none()) {
            (layer.at, layer.queue) = (Some(run), queue);
        }
    });
}

/// At the end of a submission's preparing on host queue `queue`, with
/// `runs` title lists: the lists of the layer's own it recorded, those not
/// placed yet behind every title list, in the order the queues run them
/// (the sends ahead first). For its flight, which lands them
/// ([`layers_landed`]).
pub(crate) fn layers_sent(runs: usize, queue: usize) -> Vec<Layer> {
    if !on() {
        return Vec::new();
    }
    layers_before(runs, queue);
    let mut layers = LAYERS.with(|l| std::mem::take(&mut *l.borrow_mut()));
    layers.sort_by_key(|l| (l.at.unwrap_or(0), !l.ahead, !l.first));
    layers
}

/// At the end of a submission waited for at once, once it has run: the
/// lists of the layer's own it recorded are not read, as its title lists
/// are not.
pub(crate) fn layers_unread() {
    if !on() {
        return;
    }
    sent_at();
    let layers = LAYERS.with(|l| std::mem::take(&mut *l.borrow_mut()));
    SPARE.lock().unwrap_or_else(|e| e.into_inner()).extend(layers);
}

/// As a flight lands, before its title list of place `run` in the order
/// they ran (`usize::MAX`: behind the last): its lists of the layer's own
/// that ran before it ([`layers_sent`]), each as [`landed`] lands a list.
/// `sent`: the flight's [`sent_at`].
pub(crate) fn layers_landed(layers: &mut Vec<Layer>, run: usize, sent: Sending) {
    if layers.is_empty() {
        return;
    }
    let n = layers.iter().take_while(|l| l.at.unwrap_or(0) <= run).count();
    let done: Vec<Layer> = layers.drain(..n).collect();
    for layer in &done {
        landed_on(layer.queue, &layer.zones, if layer.ahead { layer.sent } else { sent });
    }
    SPARE.lock().unwrap_or_else(|e| e.into_inner()).extend(done);
}

/// A host queue's row in the profiler, and when the profiler was last told
/// what the queue's clock reads.
struct Row {
    row: cmac_tracy::CardRow,
    synced: Mutex<std::time::Instant>,
}

/// Host queue `queue`'s row, made at its first use; the profiler is told
/// the clock's reading again every second.
fn row(queue: usize) -> Option<&'static cmac_tracy::CardRow> {
    static ROWS: [OnceLock<Option<Row>>; 2] = [const { OnceLock::new() }; 2];
    let host = crate::host::host()?;
    let row = ROWS[queue]
        .get_or_init(|| {
            let made = host.queue_clock(queue).and_then(|(now, hz)| {
                let name = ["card: graphics queue", "card: compute queue"][queue];
                cmac_tracy::CardRow::new(name, now as i64, (1e9 / hz.max(1) as f64) as f32)
            });
            if made.is_none() {
                tracing::warn!(queue, "card time zones: none for this queue; its clock could not be read against ours");
            }
            made.map(|row| Row { row, synced: Mutex::new(std::time::Instant::now()) })
        })
        .as_ref()?;
    let mut synced = row.synced.lock().unwrap_or_else(|e| e.into_inner());
    if synced.elapsed().as_secs() >= 1
        && let Some((now, _)) = host.queue_clock(queue)
    {
        row.row.sync(now as i64);
        *synced = std::time::Instant::now();
    }
    Some(&row.row)
}

/// After the card ran `list` on host queue `queue`, lists in the order it
/// ran them: the list's zones, to the profiler. `sent`: how the list's
/// submission was sent ([`sent_at`]).
pub(crate) fn landed(queue: usize, list: &HostList, sent: Sending) {
    if !on() {
        return;
    }
    if sparse() && list.zones.key.load(Ordering::Relaxed) == SKIP_SAMPLE {
        return;
    }
    landed_on(queue, &list.zones, sent);
}

pub(crate) fn repeated() {
    REPEATED.fetch_add(1, Ordering::Relaxed);
}

/// Whether `a` and `b` are under the same render phase. Compared by the
/// name's text, not its address: `&'static str` promises neither that equal
/// names share an address nor that distinct ones do not.
#[inline(always)]
fn same_scope(a: Option<&str>, b: Option<&str>) -> bool {
    a == b
}

/// [`landed`] for a list whose marks are `zones`.
fn landed_on(queue: usize, zones: &OnList, sent: Sending) {
    let m = zones.marks();
    let Some(stamps) = m.stamps.as_ref().filter(|_| m.closed == m.marks.len() + 1 && m.resolved) else {
        return;
    };
    // SAFETY: the mapped buffer the list's run copied `closed` timestamps
    // into; the run is over.
    let t = unsafe { std::slice::from_raw_parts(stamps.at, m.closed + usize::from(m.probed)) };
    if sparse() {
        LANDED.fetch_add(1, Ordering::Relaxed);
        sum(queue, &m.marks, t);
        return;
    }
    // (By pass, `CMAC_CARD_PASS_TIMES`: each stretch to its group and the
    // frame it began in; a measured read-back as the cost it is. 2026-12-22.)
    if pass::on() {
        let read_back = m.probed.then(|| t[m.closed].saturating_sub(t[m.closed - 1]));
        pass::landed(queue, &m.marks, &t[..m.closed], read_back);
    }
    if times() {
        sum(queue, &m.marks, t);
        // The list's end: its close, or behind the read-back a close that
        // measured it took first, so that the time to the next list holds
        // one read-back as any list's does.
        let mut end = t[m.closed - 1];
        if m.probed {
            READ_BACKS[queue].lock().unwrap_or_else(|e| e.into_inner()).add(t[m.closed].saturating_sub(end));
            end = end.max(t[m.closed]);
        }
        let call_first = began_call(sent.submission, m.native);
        SPANS[queue].lock().unwrap_or_else(|e| e.into_inner()).spans.push(Span {
            start: t[0],
            end,
            sent,
            last: m.marks[m.marks.len() - 1].name.clone(),
            first_scope: m.marks[0].scope,
            last_scope: m.marks[m.marks.len() - 1].scope,
            call_first,
        });
    }
    if !cmac_tracy::ON || !cmac_tracy::connected() {
        return;
    }
    let Some(row) = row(queue) else {
        return;
    };
    let mut i = 0;
    while i < m.marks.len() {
        let scope = m.marks[i].scope;
        let end = (i + 1..m.marks.len())
            .find(|&j| !same_scope(m.marks[j].scope, scope))
            .unwrap_or(m.marks.len());
        if let Some(scope) = scope {
            row.begin(scope, t[i] as i64);
        }
        for k in i..end {
            row.begin(&m.marks[k].name, t[k] as i64);
            row.end(t[k + 1] as i64);
        }
        if scope.is_some() {
            row.end(t[end] as i64);
        }
        i = end;
    }
}

/// What the card's time by what ran holds of one kind of work on one queue
/// since the last report: its stretches, their ticks, the longest one's.
#[derive(Default, Clone, Copy)]
struct Sum {
    stretches: u64,
    ticks: u64,
    longest: u64,
}

/// Per-mark and per-render-phase [`Sum`]s collected together for one host queue
/// since the last report, kept under one lock so updates and report snapshots
/// always cover the same completed lists.
#[derive(Default)]
struct QueueSums {
    marks: std::collections::HashMap<String, Sum>,
    phases: std::collections::HashMap<&'static str, Sum>,
    /// By the black box's passes and parts (`crate::blackbox::cardpass`).
    bb: crate::blackbox::cardpass::Ticks,
    /// By render phase and, in each, by mark name ([`accumulate_phase_programs`]).
    programs: PhasePrograms,
}

/// One kind of work in one render phase: its stretches and the draws and
/// dispatches recorded under it.
#[derive(Default, Clone, Copy)]
struct PhaseKind {
    sum: Sum,
    calls: Calls,
}

/// [`PhaseKind`]s by render phase ([`OUTSIDE_PHASES`] for none), then by
/// mark name.
type PhasePrograms = std::collections::HashMap<&'static str, std::collections::HashMap<String, PhaseKind>>;

/// 2026-12-23. Adds each stretch of a landed list to its render phase's row
/// of its kind of work, with the calls recorded behind its mark: which
/// programs a phase's time is made of. The rows of a phase add up to the
/// phase's time ([`accumulate_phase_spans`]).
fn accumulate_phase_programs(by: &mut PhasePrograms, marks: &[Mark], t: &[u64]) {
    for (k, mark) in marks.iter().enumerate() {
        let ticks = t[k + 1].saturating_sub(t[k]);
        let phase = by.entry(mark.scope.unwrap_or(OUTSIDE_PHASES)).or_default();
        let row = match phase.get_mut(mark.name.as_ref()) {
            Some(row) => row,
            None => phase.entry(mark.name.as_ref().to_owned()).or_default(),
        };
        row.sum.stretches += 1;
        row.sum.ticks += ticks;
        row.sum.longest = row.sum.longest.max(ticks);
        row.calls.merge(&mark.calls);
    }
}

/// [`QueueSums`] per host queue.
static SUMS: [Mutex<Option<QueueSums>>; 2] = [const { Mutex::new(None) }; 2];

const OUTSIDE_PHASES: &str = "outside render phases";

fn accumulate_phase_spans(
    phase_sums: &mut std::collections::HashMap<&'static str, Sum>,
    marks: &[Mark],
    t: &[u64],
) {
    let mut i = 0;
    while i < marks.len() {
        let scope = marks[i].scope;
        let end = (i + 1..marks.len())
            .find(|&j| !same_scope(marks[j].scope, scope))
            .unwrap_or(marks.len());
        let ticks = t[end].saturating_sub(t[i]);
        let key = scope.unwrap_or(OUTSIDE_PHASES);
        let s = phase_sums.entry(key).or_default();
        s.stretches += 1;
        s.ticks += ticks;
        s.longest = s.longest.max(ticks);
        i = end;
    }
}

/// Adds a landed list's per-mark and per-phase stretches to `queue` atomically.
fn sum(queue: usize, marks: &[Mark], t: &[u64]) {
    let mut guard = SUMS[queue].lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.get_or_insert_with(Default::default);
    let bb_on = mudskipper_blackbox::running();
    // (2026-12-25, `CMAC_CUT_DIAG`, T8: long stretches said with their program's groups.)
    let cut_hz = crate::cutdiag::on()
        .then(|| crate::host::host_if_initialized().and_then(|h| h.queue_clock(queue)).map(|(_, hz)| hz))
        .flatten()
        .filter(|&hz| hz != 0);
    for (k, mark) in marks.iter().enumerate() {
        let ticks = t[k + 1].saturating_sub(t[k]);
        if let Some(hz) = cut_hz {
            crate::cutdiag::groups::stretch(queue, mark.scope, mark.name.as_ref(), ticks as f64 * 1e3 / hz as f64);
        }
        let s = match entry.marks.get_mut(mark.name.as_ref()) {
            Some(s) => s,
            None => entry.marks.entry(mark.name.as_ref().to_owned()).or_default(),
        };
        s.stretches += 1;
        s.ticks += ticks;
        s.longest = s.longest.max(ticks);
        // (The black box's passes and parts, while it records; 2026-12-22.)
        if bb_on {
            entry.bb.add(mark.scope, mark.name.as_ref(), ticks);
        }
    }
    accumulate_phase_spans(&mut entry.phases, marks, t);
    if times() {
        accumulate_phase_programs(&mut entry.programs, marks, t);
    }
}

/// Drains a queue's per-mark and per-phase sums in one atomic snapshot.
fn take_sums(queue: usize) -> Option<QueueSums> {
    SUMS[queue].lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// The name of the time on a queue between its lists ([`between`]).
const BETWEEN: &str = "between lists";

/// The name of the present's copy as its list's last mark (`crate::host`, where the copy is
/// recorded under it): the stretch behind it holds the swap chain's present ([`Gaps`]).
const PRESENT_COPY: &str = "layer: the present's copy";

/// A list landed on a host queue: its first and last timestamp, how it was
/// sent, and the name of its last mark.
struct Span {
    start: u64,
    end: u64,
    sent: Sending,
    last: Cow<'static, str>,
    /// The render phases of its first and last marks.
    first_scope: Option<&'static str>,
    last_scope: Option<&'static str>,
    /// It began an `ExecuteCommandLists` call after its submission's first
    /// ([`began_call`]).
    call_first: bool,
}

/// A host queue's lists landed since the last report, and of those before
/// the one that reached furthest: its last timestamp, its last mark, its
/// submission and its last mark's render phase.
struct Spans {
    spans: Vec<Span>,
    reach: u64,
    last: Cow<'static, str>,
    submission: u64,
    last_scope: Option<&'static str>,
}

impl Spans {
    const fn new() -> Self {
        Spans { spans: Vec::new(), reach: 0, last: Cow::Borrowed(""), submission: 0, last_scope: None }
    }
}

/// [`Spans`] per host queue.
static SPANS: [Mutex<Spans>; 2] = [const { Mutex::new(Spans::new()) }; 2];

/// The time on a host queue that no landed list's timestamps cover
/// ([`between`]).
#[derive(Default)]
struct Gaps {
    all: Sum,
    /// Between two lists of one submission.
    inside: Sum,
    /// Before a submission's first list, until the submission was sent:
    /// the queue had nothing to run.
    unsent: Sum,
    /// Before a submission's first list, from when it was sent; and by the
    /// waits put on the queue ahead of the submission (`WAIT_` bits).
    sent: Sum,
    sent_behind: [Sum; 8],
    /// Of `sent_behind`, the stretches before a submission sent less than
    /// [`SENT_LATE_MS`] before the list ahead of it ended, or after: what
    /// the queue was told to wait for may still have been running.
    sent_late: [Sum; 8],
    /// By the same waits: how long a submission had been sent when the
    /// list ahead of it ended, of those sent before that.
    sent_lead: [Sum; 8],
    /// Of `sent_behind`, the stretches that follow the present's copy ([`PRESENT_COPY`]): the
    /// swap chain's present stands between the two lists there, whatever wait the next
    /// submission was put behind (2026-12-18: the whole of what a wait for the copy queue
    /// seemed to cost was this one stretch a frame).
    sent_present: [Sum; 8],
    /// Before a submission's first list, when it was sent not read.
    unknown: Sum,
    /// `inside` and `sent`, by the last kind of work before the stretch.
    after: std::collections::HashMap<String, Sum>,
    /// 2026-12-23. All of them between a list whose last mark and the next
    /// list whose first mark are under one render phase, by that phase:
    /// the time between lists inside it.
    in_phase: std::collections::HashMap<&'static str, Sum>,
    /// Lane idle2-copy, 2026-12-23 (idle-2 plan 2b): of `inside`, the
    /// stretches before a list that begins an `ExecuteCommandLists` call of
    /// its submission after the first ([`Span::call_first`]); the rest are
    /// between two lists of one call.
    next_call: Sum,
    /// (Plan 2a.) `sent` by who sent the submission (`ORIGIN_`).
    sent_origin: [Sum; ORIGINS],
    /// (Plan 2c.) `inside` and `sent` by the last kind of work before the
    /// stretch and by the stretch's class ([`after_class`]).
    after_class: std::collections::HashMap<(String, u8), Sum>,
}

/// [`Gaps::after_class`]'s class of a stretch inside a submission, before a
/// list in the same call; and before one that begins another call. The
/// classes of a stretch before a submission are its `WAIT_` bits (0-7).
const AFTER_SAME_CALL: u8 = 8;
const AFTER_NEXT_CALL: u8 = 9;

/// A [`Gaps::after_class`] class's name.
fn after_class_name(class: u8) -> &'static str {
    match class {
        AFTER_SAME_CALL => "inside a call",
        AFTER_NEXT_CALL => "at a call of the same submission",
        behind => behind_name(behind),
    }
}

impl Sum {
    fn add(&mut self, ticks: u64) {
        if ticks > 0 {
            self.stretches += 1;
            self.ticks += ticks;
            self.longest = self.longest.max(ticks);
        }
    }
}

/// A submission sent less than this before the list ahead of it ended is
/// counted apart ([`Gaps`]): the copies and the other queue's work it was
/// put behind are sent just ahead of it, and take about this long or less.
const SENT_LATE_MS: u64 = 1;

/// The time on host queue `queue` since the last report that no landed
/// list's timestamps cover: each stretch from the end of one list to the
/// start of the next, in the order of their timestamps, by how the next
/// came to the queue ([`Gaps`]). The clock at a send is read on the
/// sending thread before the call that sends, so what the host's own
/// queueing of the call takes counts as time the queue had the list.
/// `late`: [`SENT_LATE_MS`] in the queue's ticks.
fn between(queue: usize, late: u64) -> Gaps {
    gaps_of(&mut SPANS[queue].lock().unwrap_or_else(|e| e.into_inner()), late)
}

/// [`between`] of the lists `spans` holds.
fn gaps_of(spans: &mut Spans, late: u64) -> Gaps {
    let mut landed = std::mem::take(&mut spans.spans);
    landed.sort_unstable_by_key(|s| s.start);
    let mut gaps = Gaps::default();
    for s in landed {
        if spans.reach != 0 && s.start > spans.reach {
            let gap = s.start - spans.reach;
            gaps.all.add(gap);
            if let Some(phase) = spans.last_scope
                && s.first_scope == Some(phase)
            {
                gaps.in_phase.entry(phase).or_default().add(gap);
            }
            let mut class = AFTER_SAME_CALL;
            let had = if s.sent.submission != 0 && s.sent.submission == spans.submission {
                gaps.inside.add(gap);
                if s.call_first {
                    gaps.next_call.add(gap);
                    class = AFTER_NEXT_CALL;
                }
                gap
            } else if s.sent.clock == 0 {
                gaps.unknown.add(gap);
                0
            } else {
                let cut = s.sent.clock.clamp(spans.reach, s.start);
                gaps.unsent.add(cut - spans.reach);
                gaps.sent.add(s.start - cut);
                let behind = usize::from(s.sent.behind & 7);
                class = behind as u8;
                gaps.sent_behind[behind].add(s.start - cut);
                gaps.sent_origin[usize::from(s.sent.origin).min(ORIGINS - 1)].add(s.start - cut);
                let lead = spans.reach.saturating_sub(s.sent.clock);
                gaps.sent_lead[behind].add(lead);
                if lead < late {
                    gaps.sent_late[behind].add(s.start - cut);
                }
                if &*spans.last == PRESENT_COPY {
                    gaps.sent_present[behind].add(s.start - cut);
                }
                s.start - cut
            };
            if had > 0 {
                match gaps.after.get_mut(spans.last.as_ref()) {
                    Some(sum) => sum.add(had),
                    None => gaps.after.entry(spans.last.as_ref().to_owned()).or_default().add(had),
                }
                gaps.after_class.entry((spans.last.as_ref().to_owned(), class)).or_default().add(had);
            }
        }
        if s.end >= spans.reach {
            (spans.reach, spans.last, spans.submission, spans.last_scope) =
                (s.end, s.last, s.sent.submission, s.last_scope);
        }
    }
    gaps
}

/// With `CMAC_CARD_TIMES`, behind the frame line: the card's time since
/// the last report by what ran, over the frames presented since. Per queue the sum of all
/// stretches a frame and the marks full lists did not take; then the
/// heaviest forty kinds of both queues with their milliseconds a frame,
/// stretches a frame and longest stretch, the time between lists
/// ([`between`]) among them but not in the queue's sum (all of it, its
/// parts, what the lists' read-backs took by those measured, and on the
/// graphics queue the three heaviest kinds of work that the time a list
/// was the queue's and not begun followed); then the draws
/// summed over all pipelines by the program of their last stage, the
/// heaviest thirty.
pub(crate) fn report() {
    if sparse() {
        sample_report();
        return;
    }
    if !times() {
        return;
    }
    let frames = FRAMES.swap(0, Ordering::Relaxed).max(1) as f64;
    let mut all: Vec<(f64, f64, f64, String)> = Vec::new();
    let mut queues = [(0.0, 0); 2];
    // The draws again by the program of their last stage: one pixel
    // program is in many pipelines, each too light for the forty.
    let mut last_stage: std::collections::HashMap<String, f64> = Default::default();
    // Per queue, by the waits put on it: how its submissions stood.
    let mut stood: Vec<String> = Vec::new();
    let mut phases_all: Vec<(f64, f64, f64, String)> = Vec::new();
    let mut classes = [ClassSum::default(); CLASSES.len()];
    let mut bb_window = crate::blackbox::cardpass::Window::default();
    let mut details: Vec<PhaseDetail> = Vec::new();
    let mut bounds: Option<String> = None;
    for queue in 0..2 {
        let hz = crate::host::host_if_initialized()
            .and_then(|h| h.queue_clock(queue))
            .map(|(_, hz)| hz)
            .filter(|&hz| hz != 0);
        let gaps = between(queue, hz.map_or(0, |hz| hz * SENT_LATE_MS / 1000));
        let Some(QueueSums { marks: sums, phases: phase_sums, bb: bb_ticks, programs }) = take_sums(queue) else {
            continue;
        };
        let Some(hz) = hz else {
            continue;
        };
        let ms = |ticks: u64| ticks as f64 * 1e3 / hz as f64;
        let tag = ["", " (compute queue)"][queue];
        // 2026-12-23. Each render phase by program, before its sums go to the phase line.
        details.extend(phase_details(programs, &phase_sums, &gaps.in_phase, &ms, frames, tag));
        queues[queue] = (sums.values().map(|s| ms(s.ticks)).sum::<f64>() / frames, sums.len());
        // (The black box's window: this queue's passes, parts, timed and
        // between-lists time; 2026-12-22.)
        if mudskipper_blackbox::running() {
            let timed: u64 = sums.values().map(|s| s.ticks).sum();
            let kinds = sums.iter().filter(|(_, s)| s.ticks > 0).map(|(n, _)| n.as_str());
            bb_window.add(&bb_ticks, hz, frames, timed, gaps.all.ticks, kinds);
        }
        phases_all.extend(
            phase_sums
                .into_iter()
                .map(|(name, s)| (ms(s.ticks) / frames, s.stretches as f64 / frames, ms(s.longest), format!("{name}{tag}"))),
        );
        for (name, s) in &sums {
            if let Some(programs) = name.strip_prefix(DRAWS) {
                let last = programs.rsplit(" + ").next().unwrap_or(programs);
                *last_stage.entry(last.to_owned()).or_default() += ms(s.ticks) / frames;
            }
        }
        // 2026-12-18. And by class over all kinds of both queues (the line after the
        // costs): the heaviest forty are a quarter of the queue's time.
        for (name, s) in &sums {
            classes[class_of(name)].add(ms(s.ticks) / frames, s.stretches as f64 / frames);
        }
        classes[CLASSES.len() - 1].add(ms(gaps.all.ticks) / frames, gaps.all.stretches as f64 / frames);
        all.extend(
            sums.into_iter()
                .map(|(name, s)| (ms(s.ticks) / frames, s.stretches as f64 / frames, ms(s.longest), format!("{name}{tag}"))),
        );
        let mut gap = |s: Sum, name: String| {
            if s.stretches > 0 {
                all.push((ms(s.ticks) / frames, s.stretches as f64 / frames, ms(s.longest), name));
            }
        };
        gap(gaps.all, format!("{BETWEEN}{tag}"));
        gap(gaps.inside, format!("{BETWEEN}: lists of one submission{tag}"));
        // (Lane idle2-copy, 2026-12-23, idle-2 plan 2b: those before a list that begins a call.)
        gap(gaps.next_call, format!("{BETWEEN}: lists of one submission, at a call after its first{tag}"));
        // (Plans 2a and 2c: the graphics queue's stretches by sender and by the kind before and
        // the wait, a line of their own and the black box's `copy_boundary`.)
        if queue == crate::queues::GRAPHICS {
            let parts = copy_boundary_parts(&gaps);
            bounds = Some(bounds_line(&gaps, &parts, &ms, frames));
            copy_boundary_event(&parts, hz, frames);
        }
        gap(gaps.unsent, format!("{BETWEEN}: a submission not yet sent{tag}"));
        gap(gaps.sent, format!("{BETWEEN}: a submission sent and not begun{tag}"));
        // (Lane idle-host, 2026-12-23: the graphics queue's time behind waits for the copy queue, for
        // the black box's `copy_waits` window, `crate::host::copy_line`.)
        if queue == crate::queues::GRAPHICS {
            let (s, present) = (gaps.sent_behind[WAIT_COPY as usize], gaps.sent_present[WAIT_COPY as usize]);
            let us = |ticks: u64| (ms(ticks) * 1e3 / frames).round() as u64;
            COPY_WAIT_US.store(mudskipper_blackbox::payload::pack_u32x2(us(s.ticks), us(present.ticks)), Ordering::Relaxed);
        }
        for (behind, s) in gaps.sent_behind.into_iter().enumerate() {
            if s.stretches > 0 {
                let (late, lead) = (gaps.sent_late[behind], gaps.sent_lead[behind]);
                // The stretch behind the present apart, and what one of the others takes.
                let present = gaps.sent_present[behind];
                let others = s.stretches.saturating_sub(present.stretches);
                stood.push(format!(
                    "{}{tag} {:.3} ms in {:.1} stretches, of them {:.3} ms in {:.1} before a submission sent under \
                     {SENT_LATE_MS} ms before the list ahead of it ended or after; {:.1} were sent before that, by {:.2} \
                     ms on average and {:.2} at most; of all of them {:.3} ms in {:.1} followed the present's copy (the \
                     present stands there), the other {:.1} took {:.1} microseconds each",
                    behind_name(behind as u8),
                    ms(s.ticks) / frames,
                    s.stretches as f64 / frames,
                    ms(late.ticks) / frames,
                    late.stretches as f64 / frames,
                    lead.stretches as f64 / frames,
                    ms(lead.ticks) / lead.stretches.max(1) as f64,
                    ms(lead.longest),
                    ms(present.ticks) / frames,
                    present.stretches as f64 / frames,
                    others as f64 / frames,
                    ms(s.ticks.saturating_sub(present.ticks)) * 1e3 / others.max(1) as f64,
                ));
            }
            gap(s, format!("{BETWEEN}: a submission sent and not begun, {}{tag}", behind_name(behind as u8)));
        }
        gap(gaps.unknown, format!("{BETWEEN}: when a submission was sent not read{tag}"));
        // What the read-backs of all the lists took, by those measured.
        let mut read = std::mem::take(&mut *READ_BACKS[queue].lock().unwrap_or_else(|e| e.into_inner()));
        (read.ticks, read.stretches) = (read.ticks * PROBE_EVERY, read.stretches * PROBE_EVERY);
        gap(read, format!("{BETWEEN}: the lists' read-backs of their timestamps, by one in {PROBE_EVERY} measured{tag}"));
        if queue == crate::queues::GRAPHICS {
            let mut after: Vec<(String, Sum)> = gaps.after.into_iter().collect();
            after.sort_by_key(|(_, s)| std::cmp::Reverse(s.ticks));
            for (name, s) in after.into_iter().take(3) {
                gap(s, format!("{BETWEEN}: a list the queue had and not begun, after {name}"));
            }
        }
    }
    if bb_window.frames > 0 {
        crate::blackbox::note_card(bb_window);
    }
    // 2026-12-26 (the AMD speed plan's registry step 0): the lanes' own rows
    // (`crate::amd_speed::card_rows`); none while their switches are off, so the line is as it was.
    crate::amd_speed::card_rows(frames, &mut all);
    all.sort_by(|a, b| b.0.total_cmp(&a.0));
    // (o66-measure T06-P2: the texture-area rows always, `CMAC_AMD_O66_MEASURE` on an AMD card only.)
    crate::amd_speed::o66_measure::texture_rows(frames, &all);
    // 2026-12-18. And every kind into the file `CMAC_CARD_TIMES_FILE` names, where the line
    // below says the heaviest forty.
    kinds_filed(frames, &all, &details);
    // (2026-12-30, `CMAC_NVIDIA_PROGRAM_TURNS`: what the two forms of its programs took. One load without it.)
    crate::pipeline::nvidia_turns::report(&all);
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(Costs {
        frames,
        queues: [queues[0].0, queues[1].0],
        heaviest: all
            .iter()
            .filter(|(_, _, _, name)| !name.starts_with(BETWEEN))
            .take(COSTS_SHOWN)
            .map(|(ms, n, _, name)| (name.clone(), *ms, *n))
            .collect(),
    });
    let heaviest: Vec<String> =
        all.iter().take(40).map(|(ms, n, longest, name)| format!("{name} {ms:.3} ({n:.1}, {longest:.3})")).collect();
    let mut last_stage: Vec<(String, f64)> = last_stage.into_iter().collect();
    last_stage.sort_by(|a, b| b.1.total_cmp(&a.1));
    let draws: Vec<String> = last_stage.iter().take(30).map(|(name, ms)| format!("{name} {ms:.3}")).collect();
    crate::overlay::record::logged("COSTS", format!(
        "the card's time by what ran (CMAC_CARD_TIMES), per frame over {frames:.0} frames: graphics queue {:.2} ms in {} kinds, compute \
         queue {:.2} ms in {} kinds, {:.1} marks not taken (list full); the heaviest as ms a frame (stretches a \
         frame, the longest stretch in ms): {}; the draws of all pipelines by their last stage's program (the pixel \
         program where there is one), the heaviest thirty of {} as ms a frame: {}",
        queues[0].0,
        queues[0].1,
        queues[1].0,
        queues[1].1,
        FULL.swap(0, Ordering::Relaxed) as f64 / frames,
        heaviest.join("; "),
        last_stage.len(),
        draws.join("; ")
    ));
    // 2026-12-18. The same time by class, over every kind and not the heaviest forty: where
    // two engines' queues differ below the forty, this says in which class. A line of its
    // own, so that what reads the costs line reads what it did.
    tracing::info!(
        "the card's time by class over all kinds (CMAC_CARD_TIMES), per frame over {frames:.0} frames as ms a frame \
         (kinds, stretches a frame, microseconds a stretch): {}",
        classes_said(&classes)
    );
    // (2026-12-25, cut plan T2 for the sums: the marks `CMAC_CARD_TIMES_BY_NAME` left out.)
    by_name_report(frames);
    // 2026-12-11 (round 3 upstream sync): upstream #3000 (Juliano Laranjeira,
    // f7a5e70d) adds the render-phase line after the costs; this tree sends the
    // costs line through logged (F2 recordings), the phase line is upstream's.
    if !phases_all.is_empty() {
        phases_all.sort_by(|a, b| b.0.total_cmp(&a.0));
        let by_phase: Vec<String> = phases_all
            .iter()
            .map(|(ms, n, longest, name)| format!("{name} {ms:.3} ({n:.1}, {longest:.3})"))
            .collect();
        tracing::info!(
            "the card's time by render phase (CMAC_CARD_TIMES), per frame over {frames:.0} frames as ms a frame \
             (stretches a frame, the longest stretch in ms): {}",
            by_phase.join("; ")
        );
    }
    // 2026-12-23. The heavy phases by program, a line each (`PHASE:` in a recording), and
    // their heaviest to the black box.
    details.sort_by(|a, b| b.ms.total_cmp(&a.ms));
    let bb_on = mudskipper_blackbox::running();
    for d in details.iter().filter(|d| d.detailed()) {
        crate::overlay::record::logged("PHASE", phase_line(d, frames));
        if bb_on {
            crate::blackbox::note_phase_programs(d, frames);
        }
    }
    crate::framewaits::report(frames);
    // (2026-12-25, cut plan T7: the hand-offs between the host queues, in any build.)
    crate::queues::handoffs_report(frames);
    crate::tablefill::report(frames);
    crate::vmcalls::report_plain(frames);
    crate::descriptor::stage::ways::report(frames);
    if !stood.is_empty() {
        crate::overlay::record::logged("STOOD", format!(
            "the time submissions stood sent and not begun (CMAC_CARD_TIMES), per frame over {frames:.0} frames, by the \
             waits put on their queue ahead of them: {}",
            stood.join("; ")
        ));
    }
    if let Some(bounds) = bounds {
        crate::overlay::record::logged("BOUNDS", bounds);
    }
}

/// The graphics queue's time between lists in the parts that tell where the
/// copy boundary's cost lies (lane idle2-copy, 2026-12-23, idle-2 plan 2c),
/// in this order ([`copy_boundary_parts`]): after the copies back, at a
/// submission boundary with a wait for the copy queue; at one with no wait;
/// inside the submission (the read-backs of the timestamps follow it); after
/// the read-backs of the timestamps at a submission boundary; after any
/// other list at a submission boundary; after the present's copy; inside a
/// submission at a call after its first; inside one call (those two not
/// after the copies back). They add up to all of it.
const BOUNDARY_PARTS: [&str; 8] = [
    "after the copies back, at a submission behind a wait for the copy queue",
    "after the copies back, at a submission with no wait",
    "after the copies back, inside their submission",
    "after the read-backs of the timestamps, at a submission",
    "after any other list, at a submission",
    "after the present's copy",
    "inside a submission, at a call after its first",
    "inside one call",
];

/// [`BOUNDARY_PARTS`] of `gaps`. Pure.
fn copy_boundary_parts(gaps: &Gaps) -> [Sum; 8] {
    let mut parts = [Sum::default(); 8];
    let mut put = |i: usize, s: &Sum| {
        parts[i].stretches += s.stretches;
        parts[i].ticks += s.ticks;
        parts[i].longest = parts[i].longest.max(s.longest);
    };
    for ((name, class), s) in &gaps.after_class {
        let boundary = *class < AFTER_SAME_CALL;
        let i = match name.as_str() {
            COPYBACK_NAME if !boundary => 2,
            COPYBACK_NAME if class & WAIT_COPY != 0 => 0,
            COPYBACK_NAME => 1,
            READ_BACKS_NAME if boundary => 3,
            PRESENT_COPY if boundary => 5,
            _ if boundary => 4,
            _ if *class == AFTER_NEXT_CALL => 6,
            _ => 7,
        };
        put(i, s);
    }
    parts
}

/// The line after the stood line (`BOUNDS:` in a recording): [`BOUNDARY_PARTS`],
/// the submission boundaries by sender, and the heaviest kinds before a
/// stretch by class, as ms a frame (stretches a frame, µs each).
fn bounds_line(gaps: &Gaps, parts: &[Sum; 8], ms: &impl Fn(u64) -> f64, frames: f64) -> String {
    let said = |s: &Sum| {
        format!(
            "{:.3} ({:.1}, {:.1})",
            ms(s.ticks) / frames,
            s.stretches as f64 / frames,
            ms(s.ticks) * 1e3 / s.stretches.max(1) as f64
        )
    };
    let parts: Vec<String> = BOUNDARY_PARTS.iter().zip(parts).map(|(name, s)| format!("{name} {}", said(s))).collect();
    let origins: Vec<String> = gaps
        .sent_origin
        .iter()
        .enumerate()
        .filter(|(_, s)| s.stretches > 0)
        .map(|(o, s)| format!("{} {}", origin_name(o as u8), said(s)))
        .collect();
    let mut after: Vec<(&(String, u8), &Sum)> = gaps.after_class.iter().collect();
    after.sort_by_key(|(_, s)| std::cmp::Reverse(s.ticks));
    let after: Vec<String> = after
        .into_iter()
        .take(6)
        .map(|((name, class), s)| format!("after {name}, {} {}", after_class_name(*class), said(s)))
        .collect();
    format!(
        "the time between lists on the graphics queue by the kind before it and the wait (CMAC_CARD_TIMES), per frame \
         over {frames:.0} frames as ms a frame (stretches a frame, microseconds each): {}; submissions sent and not \
         begun by who sent them: {}; the heaviest by kind and class: {}",
        parts.join("; "),
        if origins.is_empty() { "none".to_owned() } else { origins.join("; ") },
        after.join("; ")
    )
}

/// The black box's `copy_boundary` event (940) of [`BOUNDARY_PARTS`]
/// ([`copy_boundary_payload`]); `aux` the window's frames.
fn copy_boundary_event(parts: &[Sum; 8], hz: u64, frames: f64) {
    if !mudskipper_blackbox::running() {
        return;
    }
    let p = copy_boundary_payload(parts, hz, frames);
    let aux = frames.round().clamp(1.0, f64::from(u16::MAX)) as u16;
    mudskipper_blackbox::event_with(mudskipper_blackbox::EventKind::CopyBoundary, aux, mudskipper_blackbox::StrId::NONE, p);
}

/// [`copy_boundary_event`]'s payload: each part as µs a frame and stretches
/// ×10 a frame, two parts to a word (`pack_u16x4`), in [`BOUNDARY_PARTS`]'
/// order. Pure.
fn copy_boundary_payload(parts: &[Sum; 8], hz: u64, frames: f64) -> [u64; 4] {
    let frames = frames.max(1.0);
    let us = |s: &Sum| (s.ticks as f64 * 1e6 / hz.max(1) as f64 / frames).round() as u64;
    let x10 = |s: &Sum| (s.stretches as f64 * 10.0 / frames).round() as u64;
    std::array::from_fn(|w| {
        let (a, b) = (&parts[2 * w], &parts[2 * w + 1]);
        mudskipper_blackbox::payload::pack_u16x4(us(a), x10(a), us(b), x10(b))
    })
}

/// 2026-12-18. The classes [`report`]'s second line sums every kind into, by the kind's
/// name ([`class_of`]); the last is the time between lists, which is in no queue's sum.
const CLASSES: [&str; 7] = [
    "draws with a mesh stage",
    "draws without one",
    "compute",
    "layer",
    "list start",
    "other",
    "between lists (not in the queues' sums)",
];

/// One class's sums a frame: milliseconds, kinds and stretches.
#[derive(Clone, Copy, Default)]
struct ClassSum {
    ms: f64,
    kinds: u32,
    stretches: f64,
}

impl ClassSum {
    fn add(&mut self, ms: f64, stretches: f64) {
        *self = ClassSum { ms: self.ms + ms, kinds: self.kinds + 1, stretches: self.stretches + stretches };
    }
}

/// The class ([`CLASSES`]) of a kind of work by its name: a pipeline's by [`pipeline`]
/// (draws by [`DRAWS`], a compute pipeline's programs each `compute <hash>` with or without a
/// name before it), the layer's own by "layer: ", [`START`], and whatever else there is.
fn class_of(name: &str) -> usize {
    if name == "draws" || name.starts_with(DRAWS) {
        usize::from(!name.contains("mesh "))
    } else if name == "dispatches" || name.starts_with("compute ") || name.contains(" compute ") {
        2
    } else if name.starts_with("layer: ") {
        3
    } else if name == START {
        4
    } else {
        5
    }
}

/// [`report`]'s line of the classes: each with its milliseconds a frame, then its kinds, its
/// stretches a frame and the microseconds of one stretch.
fn classes_said(classes: &[ClassSum; CLASSES.len()]) -> String {
    let said: Vec<String> = CLASSES
        .iter()
        .zip(classes)
        .map(|(name, c)| {
            format!("{name} {:.3} ({}, {:.1}, {:.2})", c.ms, c.kinds, c.stretches, c.ms * 1e3 / c.stretches.max(1e-9))
        })
        .collect();
    said.join("; ")
}

/// 2026-12-23. A render phase gets a line of its own by program ([`phase_line`]) from this
/// many ms a frame (and any phase named for lighting, or of [`AREA_PHASES`], however light).
const PHASE_DETAIL_MS: f64 = 1.0;

/// 2026-12-25, cut plan T3: the render phases of the plan's four areas, which get a line by
/// program however light (lighting 1, scene and water 11, post effects 15, the g-buffer's
/// 65 to 77), by the number of their name (`phase <n>` or `phase <n>: <name>`).
const AREA_PHASES: &[std::ops::RangeInclusive<u32>] = &[1..=1, 11..=11, 15..=15, 65..=77];

/// The number of a render phase by its name (`phase <n>`, `phase <n>: <name>`, with or
/// without the compute queue's tag behind it).
fn phase_number(phase: &str) -> Option<u32> {
    let rest = phase.strip_prefix("phase ")?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let after = rest.as_bytes().get(digits).copied();
    if digits == 0 || !matches!(after, None | Some(b':' | b' ')) {
        return None;
    }
    rest[..digits].parse().ok()
}

/// Whether a render phase is one of [`AREA_PHASES`].
fn area_phase(phase: &str) -> bool {
    // (p12-s1: with CMAC_AMD_W0_COUNTERS on an AMD card, phases 17/18/33/36/44/58 too; off, false.)
    phase_number(phase).is_some_and(|n| {
        AREA_PHASES.iter().any(|r| r.contains(&n))
            || crate::amd_speed::draw_indirect::more_area_phase(n)
            // (o66-measure T13-P4: the cascade's phases 21-26, `CMAC_AMD_O66_MEASURE` on an AMD card only.)
            || crate::amd_speed::o66_measure::cascade_phase(n)
    })
}

/// The rows of a phase's line the black box keeps ([`crate::blackbox::note_phase_programs`]).
pub(crate) const PHASE_ROWS_KEPT: usize = 8;

/// The name of the time between lists inside a render phase ([`Gaps::in_phase`]) among the
/// phase's rows.
const IN_PHASE_BETWEEN: &str = "between lists inside the phase";

/// One kind of work in one render phase, a frame ([`phase_details`]).
pub(crate) struct PhaseRow {
    pub(crate) name: String,
    pub(crate) ms: f64,
    pub(crate) stretches: f64,
    pub(crate) longest: f64,
    pub(crate) calls: Calls,
}

impl PhaseRow {
    /// Draws and dispatches a frame.
    pub(crate) fn calls_a_frame(&self, frames: f64) -> f64 {
        self.calls.count() as f64 / frames
    }
}

/// One render phase on one queue by kind of work ([`phase_details`]).
pub(crate) struct PhaseDetail {
    /// Its name, with the queue's tag on the compute queue.
    pub(crate) phase: String,
    /// Its ms a frame, as the phase line has it.
    pub(crate) ms: f64,
    /// The heaviest first; the time between lists inside it among them.
    pub(crate) rows: Vec<PhaseRow>,
}

impl PhaseDetail {
    /// Whether it gets a line of its own ([`PHASE_DETAIL_MS`], [`AREA_PHASES`]).
    fn detailed(&self) -> bool {
        self.ms >= PHASE_DETAIL_MS || self.phase.to_ascii_lowercase().contains("lighting") || area_phase(&self.phase)
    }
}

/// 2026-12-23. A queue's render phases by kind of work, a frame, the heaviest first: each
/// phase's time (`phases`, as the phase line has it), its kinds' rows from `programs` and
/// the time between lists inside it (`in_phase`, not in the phase's time). `ms`: ticks to ms.
fn phase_details(
    programs: PhasePrograms,
    phases: &std::collections::HashMap<&'static str, Sum>,
    in_phase: &std::collections::HashMap<&'static str, Sum>,
    ms: &dyn Fn(u64) -> f64,
    frames: f64,
    tag: &str,
) -> Vec<PhaseDetail> {
    let mut details: Vec<PhaseDetail> = programs
        .into_iter()
        .map(|(phase, kinds)| {
            let row = |name: String, s: Sum, calls: Calls| PhaseRow {
                name,
                ms: ms(s.ticks) / frames,
                stretches: s.stretches as f64 / frames,
                longest: ms(s.longest),
                calls,
            };
            let mut rows: Vec<PhaseRow> = kinds.into_iter().map(|(name, k)| row(name, k.sum, k.calls)).collect();
            if let Some(&s) = in_phase.get(phase).filter(|s| s.stretches > 0) {
                rows.push(row(IN_PHASE_BETWEEN.to_owned(), s, Calls::default()));
            }
            rows.sort_by(|a, b| b.ms.total_cmp(&a.ms).then_with(|| a.name.cmp(&b.name)));
            let total = phases.get(phase).map_or(0, |s| s.ticks);
            PhaseDetail { phase: format!("{phase}{tag}"), ms: ms(total) / frames, rows }
        })
        .collect();
    details.sort_by(|a, b| b.ms.total_cmp(&a.ms).then_with(|| a.phase.cmp(&b.phase)));
    details
}

/// 2026-12-23. [`report`]'s line of one render phase by program: every kind of work in it
/// with its ms a frame, stretches a frame, longest stretch, and its draws and dispatches a
/// frame with the first dispatch's groups and thread-group size ([`Calls::said`]).
fn phase_line(d: &PhaseDetail, frames: f64) -> String {
    let rows: Vec<String> = d
        .rows
        .iter()
        .map(|r| {
            let calls = r.calls.said(frames);
            let calls = if calls.is_empty() { String::new() } else { format!("; {calls}") };
            format!("{} {:.3} ({:.1}, {:.3}{calls})", r.name, r.ms, r.stretches, r.longest)
        })
        .collect();
    format!(
        "the card's time in render phase {} by program (CMAC_CARD_TIMES), per frame over {frames:.0} frames: {:.3} ms; \
         each as ms a frame (stretches a frame, the longest stretch in ms; draws and dispatches a frame, the first \
         dispatch's thread groups and their size): {}",
        d.phase,
        d.ms,
        rows.join("; ")
    )
}

/// 2026-12-18. `CMAC_CARD_TIMES_FILE=<path>`, with `CMAC_CARD_TIMES`: every kind of work of
/// each report as a line of the file ([`kind_line`]), where the log's line has the heaviest
/// forty; its phase "all phases". 2026-12-23: then every kind again in each render phase
/// (`details`), under the phase's name: the rows of one phase add up to its time (and the
/// time between lists inside it, which is not in it). The file is added to, never emptied: a
/// run names its own. A measurement's output only; nothing else reads it and nothing changes
/// with it.
fn kinds_filed(frames: f64, all: &[(f64, f64, f64, String)], details: &[PhaseDetail]) {
    use std::io::Write;
    static FILE: OnceLock<Option<Mutex<std::fs::File>>> = OnceLock::new();
    static REPORTS: AtomicU64 = AtomicU64::new(0);
    let file = FILE.get_or_init(|| {
        let path = std::env::var_os("CMAC_CARD_TIMES_FILE").filter(|p| !p.is_empty())?;
        match std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            Ok(file) => {
                tracing::info!("the card's time by what ran: every kind of each report goes to the file CMAC_CARD_TIMES_FILE names");
                Some(Mutex::new(file))
            }
            Err(e) => {
                tracing::warn!("CMAC_CARD_TIMES_FILE: the file cannot be opened ({e}), nothing is written");
                None
            }
        }
    });
    let Some(file) = file else {
        return;
    };
    let report = REPORTS.fetch_add(1, Ordering::Relaxed) + 1;
    let mut text = String::with_capacity(all.len() * 96);
    for (ms, stretches, longest, name) in all {
        text.push_str(&kind_line(report, frames, ALL_PHASES, name, *ms, *stretches, *longest));
    }
    for d in details {
        for r in &d.rows {
            text.push_str(&kind_line(report, frames, &d.phase, &r.name, r.ms, r.stretches, r.longest));
        }
    }
    if let Err(e) = file.lock().unwrap_or_else(|e| e.into_inner()).write_all(text.as_bytes()) {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!("CMAC_CARD_TIMES_FILE: a report could not be written ({e})"));
    }
}

/// The phase of [`kinds_filed`]'s rows summed over all phases.
const ALL_PHASES: &str = "all phases";

/// One kind of work of one report as [`kinds_filed`] writes it, tab between the fields: the
/// report's number in the run (from 1), the frames it is over, the kind's class ([`CLASSES`]),
/// its render phase (2026-12-23; [`ALL_PHASES`] for the sum over all), its name as the log
/// has it (a pipeline's programs by their hashes), its milliseconds a frame, its stretches a
/// frame, its longest stretch in milliseconds.
fn kind_line(report: u64, frames: f64, phase: &str, name: &str, ms: f64, stretches: f64, longest: f64) -> String {
    let class = if name.starts_with(BETWEEN) || name == IN_PHASE_BETWEEN {
        CLASSES[CLASSES.len() - 1]
    } else {
        CLASSES[class_of(name)]
    };
    format!("{report}\t{frames:.0}\t{class}\t{phase}\t{name}\t{ms:.6}\t{stretches:.3}\t{longest:.4}\n")
}

/// The kinds of work the performance page shows ([`last_costs`]).
const COSTS_SHOWN: usize = 12;

/// The last report's sums, for the settings menu's performance page
/// (`crate::overlay::perfpage`).
#[derive(Clone, Debug, Default)]
pub(crate) struct Costs {
    /// The frames the report was over.
    pub(crate) frames: f64,
    /// Each host queue's time a frame, ms (graphics, compute).
    pub(crate) queues: [f64; 2],
    /// The heaviest kinds of work (the time between lists left out): name,
    /// ms a frame, stretches a frame.
    pub(crate) heaviest: Vec<(String, f64, f64)>,
}

static LAST: Mutex<Option<Costs>> = Mutex::new(None);

/// The last report's sums, if the sums are on and one was made.
pub(crate) fn last_costs() -> Option<Costs> {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// What the name of a graphics pipeline's work starts with ([`pipeline`];
/// [`report`] finds the draws by it).
const DRAWS: &str = "draws: ";

/// What a pipeline's work goes under: its programs, each by [`program`] and joined by " +
/// ". Made once per pipeline and kept, written straight into one string with no list of
/// names first.
pub(crate) fn pipeline(p: &crate::pipeline::host::HostPipeline) -> Cow<'static, str> {
    Cow::Borrowed(p.card_name.get_or_init(|| {
        if p.stages.is_empty() {
            return if p.compute { "dispatches" } else { "draws" };
        }
        let text = name_of(p);
        // (2026-12-25, cut plan T2 for the sums: one text for every pipeline of the same
        // programs, so that its address can be the mark's key, [`mark_by_name`].)
        if marks_by_name() {
            return interned(text);
        }
        Box::leak(text.into_boxed_str())
    }))
}

/// The programs of a pipeline as [`pipeline`] has them, and nothing kept.
pub(crate) fn name_of(p: &crate::pipeline::host::HostPipeline) -> String {
    let names = program_names();
    let timed = times() || sparse();
    let mut text = String::with_capacity(DRAWS.len() + 32 * p.stages.len());
    if !p.compute {
        text.push_str(DRAWS);
    }
    for (i, s) in p.stages.iter().enumerate() {
        if i != 0 {
            text.push_str(" + ");
        }
        append_program(&mut text, names, s.shader.stage, &s.shader.hash, timed);
    }
    text
}

/// The one kept copy of `text`: the same address for the same text (2026-12-25,
/// [`marks_by_name`]).
fn interned(text: String) -> &'static str {
    static TEXTS: OnceLock<Mutex<std::collections::HashSet<&'static str>>> = OnceLock::new();
    let mut texts = TEXTS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&kept) = texts.get(text.as_str()) {
        return kept;
    }
    let kept: &'static str = Box::leak(text.into_boxed_str());
    texts.insert(kept);
    kept
}

/// A program's name in a mark: the name the names file gives its hash
/// (`CMAC_SHADER_NAMES`: a file of lines `hash<TAB>name`, read once),
/// else its stage and hash. With the sums on, the stage and hash follow a
/// name: the sums are read to find a program by.
#[allow(dead_code)]
pub(crate) fn program(stage: &str, hash: &str) -> Cow<'static, str> {
    let mut text = String::new();
    append_program(&mut text, program_names(), stage, hash, times() || sparse());
    Cow::Owned(text)
}

/// [`program`] written onto `text`.
fn append_program(text: &mut String, names: &std::collections::HashMap<String, String>, stage: &str, hash: &str, timed: bool) {
    use std::fmt::Write;
    match names.get(hash) {
        Some(name) if timed => write!(text, "{name} [{stage} {hash}]").unwrap(),
        Some(name) => text.push_str(name),
        None => write!(text, "{stage} {hash}").unwrap(),
    }
}

/// The names file's names by hash, read once.
fn program_names() -> &'static std::collections::HashMap<String, String> {
    static NAMES: OnceLock<std::collections::HashMap<String, String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let text = std::env::var_os("CMAC_SHADER_NAMES").and_then(|path| std::fs::read_to_string(path).ok());
        text.iter()
            .flat_map(|t| t.lines())
            .filter_map(|line| {
                let mut columns = line.split('\t');
                let (hash, name) = (columns.next()?, columns.next()?);
                (!name.is_empty()).then(|| (hash.to_owned(), name.to_owned()))
            })
            .collect()
    })
}

#[test]
fn times_matches_the_once_lock_with_or_without_the_cache() {
    let expected = cmac_core::switch::on("CMAC_CARD_TIMES");
    let state = AtomicU8::new(0);
    let on = OnceLock::new();
    assert_eq!(times_init(&state, &on), expected);
    let byte = if crate::pipeline::hot_flags_cache() { 1 + u8::from(expected) } else { 0 };
    assert_eq!(state.load(Ordering::Relaxed), byte);
    assert_eq!(times(), expected);
    let mut text = String::new();
    append_program(&mut text, &std::collections::HashMap::new(), "pixel", "ab", false);
    assert_eq!(text, "pixel ab");
}

#[cfg(test)]
mod name_tests {
    use super::{AFTER_UPSCALER, CLASSES, ClassSum, START, class_of, classes_said};
    use crate::ffx::Library;

    /// The card's time is summed by a mark's name: two kinds of work under
    /// one name are one row, and a name changed changes the rows a report
    /// is read by.
    #[test]
    fn the_upscalers_and_the_work_around_them_have_card_names_of_their_own() {
        let names = [
            START,
            crate::dlss::CARD_UPSCALING,
            crate::fsr::card_name(Library::Amd),
            crate::fsr::card_name(Library::Ditto),
            crate::dlssfg::CARD_INPUTS,
            AFTER_UPSCALER,
            crate::hudless::CARD_COPY,
        ];
        let wanted = [
            "list start, before a draw or dispatch",
            "layer: DLSS upscaling",
            "layer: FSR upscaling",
            "layer: DittoSR upscaling",
            "layer: frame generation's copies of depth and motion vectors",
            "the title's work behind its upscaler dispatch",
            "layer: frame generation's copy of the colour without the interface",
        ];
        assert_eq!(names, wanted);
    }

    /// 2026-12-18. Every kind of work falls in one class by its name, and the line says each
    /// class's time, kinds, stretches and time a stretch.
    // 2026-12-18, `CMAC_CARD_TIMES_FILE`: a kind's line names its class and keeps its name whole.
    #[test]
    fn a_kind_of_work_is_written_as_one_line_with_its_class() {
        use super::{ALL_PHASES, BETWEEN, kind_line};
        assert_eq!(
            kind_line(3, 265.0, ALL_PHASES, "compute 3b471c122be79b3e", 0.118, 21.0, 0.037),
            "3\t265\tcompute\tall phases\tcompute 3b471c122be79b3e\t0.118000\t21.000\t0.0370\n"
        );
        let draws = kind_line(1, 60.0, "phase 40: lighting", "draws: mesh 89a622617919c92a + pixel 6539386abadf88c7", 0.402, 15.0, 0.485);
        assert_eq!(draws.split('\t').nth(2), Some(CLASSES[0]));
        assert_eq!(draws.split('\t').nth(3), Some("phase 40: lighting"));
        assert_eq!(draws.split('\t').nth(4), Some("draws: mesh 89a622617919c92a + pixel 6539386abadf88c7"));
        // The time between lists is in no queue's sum, and says so here too.
        let between = kind_line(1, 60.0, ALL_PHASES, &format!("{BETWEEN}: lists of one submission"), 1.0, 2.0, 3.0);
        assert_eq!(between.split('\t').nth(2), Some(CLASSES[CLASSES.len() - 1]));
        assert_eq!(between.matches('\n').count(), 1);
    }

    #[test]
    fn every_kind_of_work_is_summed_into_its_class() {
        let kinds = [
            ("draws: mesh 89a622617919c92a + pixel 6539386abadf88c7", 0),
            ("draws: a name mesh 89a622617919c92a + pixel 6539386abadf88c7", 0),
            ("draws: vertex 7affbd5bbaa830f3 + pixel 6318f669e4f17d65", 1),
            ("draws: vertex 7affbd5bbaa830f3", 1),
            ("draws", 1),
            ("compute 34fb51b8a0312e82", 2),
            ("a name compute 34fb51b8a0312e82", 2),
            ("dispatches", 2),
            ("layer: DLSS upscaling", 3),
            (START, 4),
            (AFTER_UPSCALER, 5),
        ];
        let mut classes = [ClassSum::default(); CLASSES.len()];
        for (name, class) in kinds {
            assert_eq!(class_of(name), class, "{name}");
            classes[class].add(0.5, 2.0);
        }
        classes[CLASSES.len() - 1].add(2.0, 100.0);
        let said = classes_said(&classes);
        assert!(said.starts_with("draws with a mesh stage 1.000 (2, 4.0, 250.00); draws without one 1.500 (3, 6.0, 250.00); "), "{said}");
        assert!(said.contains("; compute 1.500 (3, 6.0, 250.00); layer 0.500 (1, 2.0, 250.00); list start 0.500 (1, 2.0, 250.00); "), "{said}");
        assert!(said.ends_with("; other 0.500 (1, 2.0, 250.00); between lists (not in the queues' sums) 2.000 (1, 100.0, 20.00)"), "{said}");
    }
}

#[cfg(test)]
mod owner_landed_tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_FENCE_FLAG_NONE, D3D12_HEAP_TYPE_DEFAULT,
        D3D12_RESOURCE_STATE_COMMON, ID3D12CommandAllocator, ID3D12Fence,
    };

    const NOTHING: &str = "test: nothing recorded";
    const FIRST: &str = "test: the first copies";
    const SECOND: &str = "test: the second copies";
    const REFUSED: &str = "test: a mark past the list's two";
    const UNSENT: &str = "test: a list not sent";
    const UNLANDED: &str = "test: a run not landed";

    /// The bytes of each buffer the copies read and write.
    const BYTES: u64 = 256 << 20;

    /// A buffer of [`BYTES`] on the card.
    fn buffer(host: &crate::host::Host) -> ID3D12Resource {
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: BYTES,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        let state = D3D12_RESOURCE_STATE_COMMON;
        // SAFETY: plain object creation.
        unsafe {
            host.device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                state,
                None,
                &mut made,
            )
        }
        .expect("a buffer on the card");
        made.expect("a buffer on the card")
    }

    /// The sum under `name` on the graphics queue, if a list landed one.
    fn summed(name: &str) -> Option<Sum> {
        let sums = SUMS[crate::queues::GRAPHICS].lock().unwrap();
        sums.as_ref().and_then(|sums| sums.marks.get(name).copied())
    }

    /// With a D3D12 device and the sums on (the switch is read once, so it
    /// is set for the whole process):
    /// `CMAC_CARD_TIMES=1 <cmac-gpu test binary> --ignored owner_landed`.
    /// Without the switch nothing is taken and there is nothing to check.
    #[test]
    #[ignore = "requires a D3D12 device and CMAC_CARD_TIMES=1"]
    fn a_list_its_owner_lands_is_summed_stretch_by_stretch_under_its_names() {
        if !times() {
            eprintln!("skipped: CMAC_CARD_TIMES is not set, so no list takes timestamps");
            return;
        }
        let host = crate::host::host().expect("a D3D12 device");
        // SAFETY: plain object creation.
        let (allocator, list, fence) = unsafe {
            let allocator: ID3D12CommandAllocator = host
                .device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .unwrap();
            let list: ID3D12GraphicsCommandList = host
                .device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .unwrap();
            list.Close().unwrap();
            let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            (allocator, list, fence)
        };
        let (from, to) = (buffer(host), buffer(host));
        let copies = || {
            for _ in 0..4 {
                // SAFETY: an open list and two live buffers of this size.
                unsafe { list.CopyBufferRegion(&to, 0, &from, 0, BYTES) };
            }
        };
        let open = || {
            // SAFETY: the list's last run is over, or it never ran.
            unsafe {
                allocator.Reset().unwrap();
                list.Reset(&allocator, None).unwrap();
            }
        };
        let run = |value: u64| {
            // SAFETY: an open list, closed before it runs; our fence.
            unsafe { list.Close().unwrap() };
            host.run_own(&list, &fence, value).unwrap();
            let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
            // SAFETY: our fence.
            while unsafe { fence.GetCompletedValue() } < value {
                assert!(std::time::Instant::now() < until, "the list did not run");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        };
        let mut marks = OwnerLanded::default();

        // Work behind the second mark only; a third mark is not taken but
        // counted (other tests' lists may count theirs meanwhile).
        open();
        marks.begin(&list, NOTHING);
        marks.mark(&list, FIRST);
        copies();
        let full = FULL.load(Ordering::Relaxed);
        marks.mark(&list, REFUSED);
        assert!(FULL.load(Ordering::Relaxed) > full);
        marks.close(host, &list);
        run(1);
        marks.landed();

        // A run that is not landed: the list's next run drops its marks.
        open();
        marks.begin(&list, UNLANDED);
        marks.close(host, &list);
        run(2);

        // Work behind the first mark; the same name again is no mark; a
        // second landing of one run adds nothing.
        open();
        marks.begin(&list, SECOND);
        copies();
        marks.mark(&list, SECOND);
        marks.close(host, &list);
        run(3);
        marks.landed();
        marks.landed();

        // A list closed and not sent lands nothing.
        open();
        marks.begin(&list, UNSENT);
        marks.close(host, &list);
        // SAFETY: an open list.
        unsafe { list.Close().unwrap() };
        marks.not_sent();
        marks.landed();

        let (first, second) = (summed(FIRST).expect(FIRST), summed(SECOND).expect(SECOND));
        let nothing = summed(NOTHING).expect(NOTHING);
        eprintln!(
            "ticks: {NOTHING} {}, {FIRST} {}, {SECOND} {}",
            nothing.ticks, first.ticks, second.ticks
        );
        assert_eq!(
            (first.stretches, second.stretches, nothing.stretches),
            (1, 1, 1)
        );
        assert!(first.ticks > 0 && second.ticks > 0);
        // The control: a stretch holds the work behind its own mark only.
        assert!(nothing.ticks < first.ticks / 100);
        for name in [REFUSED, UNSENT, UNLANDED] {
            assert!(summed(name).is_none(), "{name}");
        }
    }
}

#[cfg(test)]
mod phase_tests {
    use super::{Mark, OUTSIDE_PHASES, accumulate_phase_spans, sum, take_sums};
    use std::borrow::Cow;
    use std::collections::HashMap;
    use std::sync::Arc;

    #[test]
    fn phase_spans_coalesce_contiguous_marks_and_bucket_unscoped() {
        const P21: &str = "phase 21: paraboloid shadows";
        const P35: &str = "phase 35: gbuffer";
        let marks = vec![
            Mark { scope: Some(P21), name: Cow::Borrowed("draws: vs a + ps b"), calls: Default::default() },
            Mark { scope: Some(P21), name: Cow::Borrowed("draws: vs c + ps d"), calls: Default::default() },
            Mark { scope: None, name: Cow::Borrowed("barriers"), calls: Default::default() },
            Mark { scope: Some(P35), name: Cow::Borrowed("draws: vs e + ps f"), calls: Default::default() },
            Mark { scope: Some(P21), name: Cow::Borrowed("draws: vs a + ps b"), calls: Default::default() },
        ];
        let t = [100u64, 140, 210, 230, 530, 590];
        let mut sums = HashMap::new();
        accumulate_phase_spans(&mut sums, &marks, &t);

        let s21 = sums.get(P21).copied().expect("phase 21 present");
        assert_eq!(s21.stretches, 2);
        assert_eq!(s21.ticks, (210 - 100) + (590 - 530));
        assert_eq!(s21.longest, 110);

        let s35 = sums.get(P35).copied().expect("phase 35 present");
        assert_eq!(s35.stretches, 1);
        assert_eq!(s35.ticks, 300);

        let out = sums.get(OUTSIDE_PHASES).copied().expect("outside present");
        assert_eq!(out.stretches, 1);
        assert_eq!(out.ticks, 20);
    }

    #[test]
    fn equal_scopes_at_distinct_addresses_stay_one_phase() {
        // Two equal but separately allocated `'static` slices: pointer
        // identity would call these different phases and split one stretch
        // into two, overcounting stretches and under-reporting the longest.
        let a: &'static str = Box::leak("phase 21: paraboloid shadows".to_string().into_boxed_str());
        let b: &'static str = Box::leak("phase 21: paraboloid shadows".to_string().into_boxed_str());
        assert_eq!(a, b);
        assert_ne!(a.as_ptr(), b.as_ptr(), "the test needs distinct allocations");

        let marks = vec![
            Mark { scope: Some(a), name: Cow::Borrowed("draws: vs a + ps b"), calls: Default::default() },
            Mark { scope: Some(b), name: Cow::Borrowed("draws: vs c + ps d"), calls: Default::default() },
        ];
        let t = [100u64, 140, 210];
        let mut sums = HashMap::new();
        accumulate_phase_spans(&mut sums, &marks, &t);

        let s = sums.get("phase 21: paraboloid shadows").copied().expect("one phase");
        assert_eq!(s.stretches, 1, "an equal scope at another address is the same phase");
        assert_eq!(s.ticks, 110);
        assert_eq!(s.longest, 110);
    }

    #[test]
    fn report_snapshot_matches_mark_and_phase_totals_under_concurrent_updates() {
        const P21: &str = "phase 21: paraboloid shadows";
        const P35: &str = "phase 35: gbuffer";
        const ITERS: u64 = 2_048;
        const EVERY: u64 = 256;
        let queue = crate::queues::COMPUTE;

        // Clear any prior state on this queue before exercising the report boundary.
        let _ = take_sums(queue);

        // Both threads rendezvous every `EVERY` updates, so each drain provably
        // interleaves with the writer instead of racing to run before or after it.
        let step = Arc::new(std::sync::Barrier::new(2));
        let writer_step = Arc::clone(&step);
        let writer = std::thread::spawn(move || {
            let marks = [
                Mark { scope: Some(P21), name: Cow::Borrowed("draws: vs a + ps b"), calls: Default::default() },
                Mark { scope: Some(P21), name: Cow::Borrowed("draws: vs c + ps d"), calls: Default::default() },
                Mark { scope: None, name: Cow::Borrowed("barriers"), calls: Default::default() },
                Mark { scope: Some(P35), name: Cow::Borrowed("draws: vs e + ps f"), calls: Default::default() },
            ];
            let t = [100u64, 140, 210, 230, 530];
            for i in 0..ITERS {
                sum(queue, &marks, &t);
                if i % EVERY == EVERY - 1 {
                    writer_step.wait();
                }
            }
        });

        let mut total_mark_ticks = 0u64;
        let mut total_phase_ticks = 0u64;
        let mut drain_once = || {
            if let Some(snapshot) = take_sums(queue) {
                let mark_ticks: u64 = snapshot.marks.values().map(|s| s.ticks).sum();
                let phase_ticks: u64 = snapshot.phases.values().map(|s| s.ticks).sum();
                assert_eq!(
                    mark_ticks, phase_ticks,
                    "per-mark and per-phase totals diverged across a report snapshot boundary"
                );
                total_mark_ticks += mark_ticks;
                total_phase_ticks += phase_ticks;
            }
        };

        for _ in 0..ITERS / EVERY {
            step.wait();
            drain_once();
        }
        writer.join().expect("writer thread panicked");
        drain_once();

        let expected_ticks = ITERS * (530 - 100);
        assert_eq!(total_mark_ticks, expected_ticks);
        assert_eq!(total_phase_ticks, expected_ticks);
    }
}

#[cfg(test)]
mod phase_program_tests {
    use super::*;
    use std::collections::HashMap;

    const LIGHTING: &str = "phase 40: lighting";
    const GBUFFER: &str = "phase 35: gbuffer";

    fn mark(scope: Option<&'static str>, name: &'static str, calls: Calls) -> Mark {
        Mark { scope, name: Cow::Borrowed(name), calls }
    }

    fn dispatches(groups: &[[u32; 3]], size: Option<[u32; 3]>) -> Calls {
        let mut c = Calls::default();
        for g in groups {
            c.add(Work::Dispatch(*g, size));
        }
        c
    }

    /// A mark's calls: the first dispatch's groups and size kept, others told apart by
    /// "others differ" and the mean groups; draws and indirect commands counted apart.
    #[test]
    fn a_marks_calls_say_their_counts_and_the_first_dispatchs_groups() {
        let same = dispatches(&[[240, 135, 1], [240, 135, 1]], Some([8, 8, 1]));
        assert_eq!(same.said(2.0), "1.0 dispatches, groups 240x135x1 of 8x8x1 threads");
        let mut varied = dispatches(&[[10, 10, 1], [30, 10, 1]], None);
        varied.add(Work::Draw);
        varied.add(Work::Indirect(true));
        varied.add(Work::Indirect(false));
        assert_eq!(
            varied.said(1.0),
            "2.0 dispatches, 1.0 draws, 1.0 indirect dispatches, 1.0 indirect draws, groups 10x10x1, others differ, 200 \
             groups a dispatch"
        );
        assert_eq!(varied.count(), 5);
        assert_eq!(Calls::default().said(1.0), "");
        // Merged: the first's groups stay, a second group size marks them varied.
        let mut merged = same;
        merged.merge(&dispatches(&[[240, 135, 1]], Some([8, 8, 1])));
        assert!(!merged.varied && merged.dispatches == 3);
        merged.merge(&dispatches(&[[60, 34, 1]], Some([8, 8, 1])));
        assert!(merged.varied && merged.groups == Some([240, 135, 1]));
        let mut empty = Calls::default();
        empty.merge(&same);
        assert_eq!(empty, same);
    }

    /// Each stretch goes to its phase's row of its kind with the calls behind its mark: a
    /// phase's rows add up to the phase's time, and one program in two phases is two rows.
    #[test]
    fn a_phases_rows_by_program_add_up_to_the_phase() {
        let marks = [
            mark(Some(GBUFFER), "draws: vertex a + pixel b", Calls { draws: 3, ..Default::default() }),
            mark(Some(LIGHTING), START, Calls::default()),
            mark(Some(LIGHTING), "compute 39f0e9aeb156a61c", dispatches(&[[120, 68, 1]], Some([16, 16, 1]))),
            mark(Some(LIGHTING), "draws: vertex a + pixel b", Calls { draws: 1, ..Default::default() }),
            mark(Some(LIGHTING), "compute 39f0e9aeb156a61c", dispatches(&[[120, 68, 1]], Some([16, 16, 1]))),
            mark(None, "barriers", Calls::default()),
        ];
        let t = [0u64, 50, 60, 260, 300, 400, 410];
        let mut by = PhasePrograms::new();
        accumulate_phase_programs(&mut by, &marks, &t);
        let mut spans = HashMap::new();
        accumulate_phase_spans(&mut spans, &marks, &t);
        for (phase, kinds) in &by {
            let rows: u64 = kinds.values().map(|k| k.sum.ticks).sum();
            assert_eq!(rows, spans[phase].ticks, "{phase}");
        }
        let lighting = &by[LIGHTING];
        let gi = lighting["compute 39f0e9aeb156a61c"];
        assert_eq!((gi.sum.stretches, gi.sum.ticks, gi.sum.longest), (2, 300, 200));
        assert_eq!((gi.calls.dispatches, gi.calls.groups, gi.calls.size), (2, Some([120, 68, 1]), Some([16, 16, 1])));
        assert_eq!(lighting["draws: vertex a + pixel b"].sum.ticks, 40);
        assert_eq!(by[GBUFFER]["draws: vertex a + pixel b"].calls.draws, 3);
        assert_eq!(by[OUTSIDE_PHASES]["barriers"].sum.ticks, 10);
    }

    fn span(start: u64, end: u64, first: Option<&'static str>, last: Option<&'static str>) -> Span {
        Span {
            start,
            end,
            sent: Sending::default(),
            last: Cow::Borrowed("x"),
            first_scope: first,
            last_scope: last,
            call_first: false,
        }
    }

    /// The time between two lists is the phase's only where the list before ends in it and
    /// the next begins in it.
    #[test]
    fn the_time_between_lists_inside_a_phase_is_the_phases() {
        let mut spans = Spans::new();
        spans.spans = vec![
            span(0, 100, Some(GBUFFER), Some(LIGHTING)),
            span(130, 200, Some(LIGHTING), Some(LIGHTING)),
            span(205, 300, None, Some(LIGHTING)),
            span(400, 500, Some(LIGHTING), Some(GBUFFER)),
            span(510, 600, Some(GBUFFER), None),
        ];
        let gaps = gaps_of(&mut spans, 0);
        assert_eq!(gaps.all.ticks, 30 + 5 + 100 + 10);
        let l = gaps.in_phase[LIGHTING];
        assert_eq!((l.stretches, l.ticks, l.longest), (2, 130, 100));
        assert_eq!(gaps.in_phase[GBUFFER].ticks, 10);
        assert_eq!(gaps.in_phase.len(), 2);
    }

    fn sent_span(start: u64, end: u64, submission: u64, behind: u8, origin: u8, last: &'static str, call_first: bool) -> Span {
        Span {
            start,
            end,
            sent: Sending { submission, clock: 1, behind, origin },
            last: Cow::Borrowed(last),
            first_scope: None,
            last_scope: None,
            call_first,
        }
    }

    /// Lane idle2-copy (idle-2 plan 2a-2c): a stretch after the copies back is filed by its
    /// wait or as inside its submission, one before a list that begins a call apart from one
    /// inside a call, a submission boundary by its sender; the eight parts add up to every
    /// stretch, and the payload is µs and tenths a frame.
    #[test]
    fn the_copy_boundary_parts_follow_the_kind_before_and_the_wait() {
        let mut spans = Spans::new();
        spans.spans = vec![
            sent_span(0, 100, 1, 0, ORIGIN_TITLE, "draws", false),
            // Inside submission 1: 10 ticks in one call, 20 at its second call.
            sent_span(110, 200, 1, 0, ORIGIN_TITLE, "draws", false),
            sent_span(220, 300, 1, 0, ORIGIN_TITLE, COPYBACK_NAME, true),
            // Submission 2 behind a copy wait after the copies back: 70 ticks.
            sent_span(370, 400, 2, WAIT_COPY, ORIGIN_TITLE, COPYBACK_NAME, false),
            // Submission 3 with no wait after the copies back: 60.
            sent_span(460, 500, 3, 0, ORIGIN_PRESENT, PRESENT_COPY, false),
            // Submission 4 after the present's copy: 90.
            sent_span(590, 600, 4, WAIT_COPY, ORIGIN_TITLE, "draws", false),
            // Submission 5 after another list: 25; inside it after the copies back: 40.
            sent_span(625, 700, 5, 0, ORIGIN_AHEAD, COPYBACK_NAME, false),
            sent_span(740, 800, 5, 0, ORIGIN_AHEAD, READ_BACKS_NAME, false),
            // Submission 6 after the read-backs: 30.
            sent_span(830, 900, 6, 0, ORIGIN_TITLE, "draws", false),
        ];
        let gaps = gaps_of(&mut spans, 0);
        assert_eq!((gaps.next_call.stretches, gaps.next_call.ticks), (1, 20));
        let parts = copy_boundary_parts(&gaps);
        let ticks: Vec<u64> = parts.iter().map(|s| s.ticks).collect();
        assert_eq!(ticks, [70, 60, 40, 30, 25, 90, 20, 10]);
        assert_eq!(parts.iter().map(|s| s.ticks).sum::<u64>(), gaps.all.ticks);
        assert_eq!(gaps.sent_origin[ORIGIN_PRESENT as usize].ticks, 60);
        assert_eq!(gaps.sent_origin[ORIGIN_AHEAD as usize].ticks, 25);
        assert_eq!(gaps.sent_origin[ORIGIN_TITLE as usize].ticks, 70 + 90 + 30);
        // Ticks at 1 MHz are µs: over 2 frames.
        let p = copy_boundary_payload(&parts, 1_000_000, 2.0);
        use mudskipper_blackbox::payload::unpack_u16x4;
        assert_eq!(unpack_u16x4(p[0]), [35, 5, 30, 5]);
        assert_eq!(unpack_u16x4(p[1]), [20, 5, 15, 5]);
        assert_eq!(unpack_u16x4(p[2]), [13, 5, 45, 5]);
        assert_eq!(unpack_u16x4(p[3]), [10, 5, 5, 5]);
        let ms = |t: u64| t as f64 / 1e3;
        let line = bounds_line(&gaps, &parts, &ms, 2.0);
        assert!(line.contains("after the copies back, at a submission behind a wait for the copy queue 0.035 (0.5, 70.0)"), "{line}");
        assert!(line.contains("the present's copy 0.030 (0.5, 60.0)"), "{line}");
        assert!(line.contains("inside a submission, at a call after its first 0.010 (0.5, 20.0)"), "{line}");
        assert!(line.contains("after layer: the present's copy, behind a wait for the copy queue 0.045"), "{line}");
    }

    /// The phases by program: the heaviest first, the time between lists among the rows,
    /// a line for each heavy phase and for lighting however light.
    #[test]
    fn a_heavy_phase_gets_a_line_by_program() {
        let marks = [
            mark(Some(LIGHTING), "compute 39f0e9aeb156a61c", dispatches(&[[120, 68, 1]], Some([16, 16, 1]))),
            mark(Some(LIGHTING), "draws: vertex 25ebc92075b62822 + pixel 48e74d16cbfa45e3", Calls { draws: 2, ..Default::default() }),
            mark(Some(GBUFFER), "draws: vertex a + pixel b", Calls { draws: 4, ..Default::default() }),
        ];
        // Ticks are µs (ms = ticks / 1000) over 2 frames.
        let t = [0u64, 3_000, 4_000, 4_500];
        let mut by = PhasePrograms::new();
        accumulate_phase_programs(&mut by, &marks, &t);
        let mut phases = HashMap::new();
        accumulate_phase_spans(&mut phases, &marks, &t);
        let in_phase = HashMap::from([(LIGHTING, Sum { stretches: 2, ticks: 400, longest: 300 })]);
        let ms = |ticks: u64| ticks as f64 / 1e3;
        let details = phase_details(by, &phases, &in_phase, &ms, 2.0, "");
        assert_eq!(details.len(), 2);
        let l = &details[0];
        assert_eq!(l.phase, LIGHTING);
        assert!((l.ms - 2.0).abs() < 1e-9 && l.detailed());
        let names: Vec<&str> = l.rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            names,
            ["compute 39f0e9aeb156a61c", "draws: vertex 25ebc92075b62822 + pixel 48e74d16cbfa45e3", IN_PHASE_BETWEEN]
        );
        assert!((l.rows[0].calls_a_frame(2.0) - 0.5).abs() < 1e-9);
        let line = phase_line(l, 2.0);
        assert!(line.starts_with("the card's time in render phase phase 40: lighting by program (CMAC_CARD_TIMES), per frame over 2 frames: 2.000 ms; "), "{line}");
        assert!(line.contains("compute 39f0e9aeb156a61c 1.500 (0.5, 3.000; 0.5 dispatches, groups 120x68x1 of 16x16x1 threads); "), "{line}");
        assert!(line.contains("pixel 48e74d16cbfa45e3 0.500 (0.5, 1.000; 1.0 draws); "), "{line}");
        assert!(line.ends_with("between lists inside the phase 0.200 (1.0, 0.300)"), "{line}");
        // A light phase not named for lighting has no line; one named for it has.
        let g = &details[1];
        assert!((g.ms - 0.25).abs() < 1e-9 && !g.detailed());
        let light = PhaseDetail { phase: "phase 41: Deferred Lighting (compute queue)".into(), ms: 0.1, rows: Vec::new() };
        assert!(light.detailed());
        // Cut plan T3: the four areas' phases (1, 11, 15, 65-77) have a line however light;
        // their neighbours do not.
        let light_phase = |phase: &str| PhaseDetail { phase: phase.into(), ms: 0.01, rows: Vec::new() };
        for phase in [
            "phase 11: scene, water",
            "phase 15: scene, post effects",
            "phase 65: g-buffer, depth prepass",
            "phase 71",
            "phase 77: g-buffer, grass (compute queue)",
        ] {
            assert!(light_phase(phase).detailed(), "{phase}");
        }
        for phase in ["phase 10: scene", "phase 64: end of the frame's draws", "phase 78: g-buffer, ray-tracing structures", "phase 111", "phase 7x", "no phase"] {
            assert!(!light_phase(phase).detailed(), "{phase}");
        }
        assert_eq!(phase_number("phase 1: lighting"), Some(1));
        assert_eq!(phase_number("phase 66"), Some(66));
        assert_eq!(phase_number("phase 66 (compute queue)"), Some(66));
        assert_eq!(phase_number("phase : x"), None);
        assert_eq!(phase_number("phase 6a"), None);
        // In the file each row under its phase.
        let row = kind_line(1, 2.0, &l.phase, &l.rows[2].name, l.rows[2].ms, l.rows[2].stretches, l.rows[2].longest);
        assert_eq!(row, "1\t2\tbetween lists (not in the queues' sums)\tphase 40: lighting\tbetween lists inside the phase\t0.200000\t1.000\t0.3000\n");
    }
}
