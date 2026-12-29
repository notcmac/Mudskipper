//! The AMD speed plan's `twin-frame` lane (`research/speed-plan/exec/lanes.md` section 4, row 2):
//! its black-box codes 785-792 (overflow 923-929) (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! p09-s6 step 1: the raised cap of `CMAC_TWIN_READERS` (`crate::twinreaders`). That counter keeps
//! at most 64 depth textures, each taken at its first copy out, and the 64 slots fill with shadow
//! twins before the 4K one of phase 15 is seen, so it was never counted [measured in the 12-25
//! flights: slots #0 2224x1248 and #1-#63 shadow twins]. With `CMAC_AMD_W0_COUNTERS` on as well
//! (an AMD card, [`super::w0::on`]) the table keeps [`RAISED_DEPTHS`], of them the last
//! [`BIG_SLOTS`] only for textures of 1920x1080 or more, so the 4K twin always gets a slot; a use's
//! quick look then goes through a bit filter first, so the longer table costs no longer scan on
//! the textures not counted. The textures turned away are counted, and every report window says so
//! (the line [`cap_line`], `twin readers cap ...`; the black box's [`CAP_EVENT`]).
//!
//! Off (`CMAC_AMD_W0_COUNTERS` unset, or another card) the cap stays 64 and the quick look is the
//! old scan: the counter's lines and events are as they were. Counters and log lines only, with
//! `CMAC_TWIN_READERS` on: nothing the card draws changes.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// `CMAC_TWIN_READERS`'s old cap, kept while the raised one is off.
pub(crate) const OLD_DEPTHS: usize = 64;

/// The raised cap (texture numbers 0-255 fit the black box's 8-bit `aux` number).
pub(crate) const RAISED_DEPTHS: usize = 256;

/// Of [`RAISED_DEPTHS`], the last slots kept for textures of [`BIG_PIXELS`] or more.
pub(crate) const BIG_SLOTS: usize = 16;

/// A texture this large or larger is big (1920x1080).
pub(crate) const BIG_PIXELS: u64 = 1920 * 1080;

/// The black box's `amd.w0.twin_readers_cap` (785), one a report window: `aux` 0; words
/// (16 bits each, highest first) the textures counted, the cap, the big ones counted, the slots
/// kept for them; the textures turned away in the window; of them big; the window's frames.
pub(crate) const CAP_EVENT: u16 = 785;

/// Whether the raised cap is on: [`super::w0::on`] (`CMAC_AMD_W0_COUNTERS` on an AMD card).
#[inline]
pub(crate) fn raised() -> bool {
    super::w0::on()
}

/// The table's size as asked (`raised`): what `crate::twinreaders`'s scan bounds and caps by.
pub(crate) const fn cap(raised: bool) -> usize {
    if raised { RAISED_DEPTHS } else { OLD_DEPTHS }
}

/// Whether a texture of `width` x `height` is big.
pub(crate) const fn big(width: u64, height: u32) -> bool {
    width.saturating_mul(height as u64) >= BIG_PIXELS
}

/// Whether the table, `n` textures in it, takes one more (`big` or not), the cap `raised` or not.
/// Not raised it is the old rule, `n < 64`, whatever the texture.
pub(crate) const fn admit(n: usize, raised: bool, big: bool) -> bool {
    if !raised {
        n < OLD_DEPTHS
    } else if big {
        n < RAISED_DEPTHS
    } else {
        n < RAISED_DEPTHS - BIG_SLOTS
    }
}

/// The bit filter in front of the scan (raised alone): 4096 bits of the textures' pointers.
static FILTER: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];

/// A pointer's bit in the filter (word, bit).
const fn filter_bit(key: usize) -> (usize, u32) {
    let h = (key >> 4) ^ (key >> 16) ^ (key >> 28);
    ((h >> 6) & 63, (h & 63) as u32)
}

/// A texture is counted (raised): its bit set, before it is published to the scan.
pub(crate) fn filter_add(key: usize) {
    let (w, b) = filter_bit(key);
    FILTER[w].fetch_or(1 << b, Relaxed);
}

/// Whether a texture may be counted (raised): false means it is not.
#[inline]
pub(crate) fn filter_may(key: usize) -> bool {
    let (w, b) = filter_bit(key);
    FILTER[w].load(Relaxed) >> b & 1 != 0
}

static TURNED: super::w0::Counter = super::w0::Counter::new();
static TURNED_BIG: super::w0::Counter = super::w0::Counter::new();

/// `crate::twinreaders::out`: a texture (`big` or not) was turned away at the cap.
pub(crate) fn turned_away(big: bool) {
    TURNED.add(1);
    TURNED_BIG.add(u64::from(big));
}

/// The window's line.
pub(crate) fn cap_line(counted: u64, cap: u64, big: u64, turned: u64, turned_big: u64, frames: u64) -> String {
    format!(
        "twin readers cap (p09-s6, CMAC_AMD_W0_COUNTERS): depth textures counted {counted} of {cap} ({big} of them \
         1920x1080 or more, {BIG_SLOTS} slots kept for those); turned away over {frames} frames: {turned} \
         ({turned_big} of them 1920x1080 or more)"
    )
}

/// The window's event's words.
pub(crate) fn cap_words(counted: u64, cap: u64, big: u64, turned: u64, turned_big: u64, frames: u64) -> [u64; 4] {
    [crate::cutdiag::pack16([counted, cap, big, BIG_SLOTS as u64]), turned, turned_big, frames]
}

/// `crate::twinreaders::report`, each window it reports, `counted` textures in its table (`big` of
/// them big): the line and the event, raised alone.
pub(crate) fn cap_report(counted: usize, big: usize, frames: u64) {
    if !raised() {
        return;
    }
    let (counted, big) = (counted as u64, big as u64);
    let (turned, turned_big) = (TURNED.take(), TURNED_BIG.take());
    let cap = RAISED_DEPTHS as u64;
    crate::overlay::record::logged("TWINREAD", cap_line(counted, cap, big, turned, turned_big, frames));
    if mudskipper_blackbox::running() {
        super::event(CAP_EVENT, 0, cap_words(counted, cap, big, turned, turned_big, frames));
    }
}

// sc-gpu-03: whether the title hands FSR an exposure texture.
//
// The title makes its upscaler context with flags 0x29, auto exposure among them [measured in the
// 12-26 flights' "the title's upscaler context made" line], and no release log says whether its
// dispatches also name an exposure texture (`resources[3]`; the only line is a diagnostics-only
// debug one in `crate::dlss`). The plan's existing `CMAC_FSR_AUTO_EXPOSURE=0` (clears the flag, FSR
// alone) is only worth a flight if the texture is there: with no texture, FSR would run with no
// exposure at all and the picture would change. This line says which, once, on an AMD card
// (0x1002) at the first FSR dispatch. A log line and an event only: nothing recorded changes.

/// The black box's `amd.fsr_exposure` (786), once a run: `aux` 0; words: 1 if the title named an
/// exposure texture, 1 if it has a host copy (what FSR is handed), 1 if auto exposure is on for the
/// context (the title's flag less `CMAC_FSR_AUTO_EXPOSURE=0`), the runtime (0 FSR, 1 DittoSR).
pub(crate) const FSR_EXPOSURE_EVENT: u16 = 786;

static FSR_EXPOSURE_SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the line is said: an AMD card and not said yet. Pure.
pub(crate) const fn fsr_exposure_says(amd: bool, said: bool) -> bool {
    amd && !said
}

/// The line.
pub(crate) fn fsr_exposure_line(named: bool, host: bool, auto_exposure: bool, runtime: &str) -> String {
    let yes = |b: bool| if b { "yes" } else { "no" };
    let on = if auto_exposure { "on" } else { "off" };
    format!(
        "fsr exposure (sc-gpu-03): title texture present {}, host copy {}, auto_exposure {on} ({runtime}, first dispatch)",
        yes(named),
        yes(host)
    )
}

/// The event's words.
pub(crate) const fn fsr_exposure_words(named: bool, host: bool, auto_exposure: bool, ditto: bool) -> [u64; 4] {
    [named as u64, host as u64, auto_exposure as u64, ditto as u64]
}

/// `crate::fsr::dispatch`, each dispatch with a host list: says [`fsr_exposure_line`] and records
/// [`FSR_EXPOSURE_EVENT`] the first time, on an AMD card with `CMAC_AMD_W0_COUNTERS` alone (audit P1:
/// an all-off run says nothing). True when it said them. Otherwise it does nothing (one atomic load
/// and the W0 check).
pub(crate) fn fsr_exposure(named: bool, host: bool, auto_exposure: bool, ditto: bool) -> bool {
    use std::sync::atomic::Ordering::Relaxed as R;
    let said = FSR_EXPOSURE_SAID.load(R);
    if !fsr_exposure_says(!said && super::w0::on(), said) || FSR_EXPOSURE_SAID.swap(true, R) {
        return false;
    }
    let runtime = if ditto { "DittoSR" } else { "FSR" };
    crate::overlay::record::logged("FSREXPO", fsr_exposure_line(named, host, auto_exposure, runtime));
    if mudskipper_blackbox::running() {
        super::event(FSR_EXPOSURE_EVENT, 0, fsr_exposure_words(named, host, auto_exposure, ditto));
    }
    true
}

// sc-gpu-15: the RT build calls' post-build slots by kind (the counter alone; gate-a2-rt-check 2).
//
// `crate::rt::record_jobs` gives every job built with ALLOW_COMPACTION a qword of the call's
// post-build buffer, the card writing its compacted size there. Two kinds of those slots are
// counted, on updates only:
// - (2) "empty-posts": an update slot the title asked no size of (`job.posts` empty). It still
//   serves a later compaction copy (`Structure::compacted_size` reads an update's own qword), so
//   it is not dead.
// - (1) "on compaction results": of those (2), the ones on a compaction copy's result (or a
//   clone or an update of one, `Structure::of_compaction`). Only these are dead posts. A slot on
//   such an update that the title asks a size of answers that ask, so it is not counted.
// Also counted: the calls with slots, and of them the calls whose every slot is kind (1), the only
// case where a skip also drops the post buffer's transitions and give_sizes' barrier. The skip
// (round 2, `CMAC_AMD_RT_SKIP_DEAD_POST`, [`post_skip`]; the C1 gate, kind (1) >= 10 a frame,
// passed on s2 and F) leaves out a bottom level's kind (1) slot; such a slot is still counted here
// as kind (1), and "skipped" says how many were left out (0 with the skip off: the text as
// before). Counters and a log line only: nothing recorded changes.

/// The black box's `amd.rt_dead_post` (787), one a report window with the counters on: `aux` the
/// slots skipped (0 with `CMAC_AMD_RT_SKIP_DEAD_POST` off); words: kind (1) slots, kind (2)
/// slots, (the calls whose every slot is kind (1)) << 32 | the calls with slots, the window's
/// frames (whole).
pub(crate) const RT_POST_EVENT: u16 = 787;

/// One build call's slots (`crate::rt::record_jobs`, kept only while [`super::w0::on`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PostSlots {
    /// The slots taken.
    pub slots: u32,
    /// Kind (2): update slots with no title ask.
    pub empty: u32,
    /// Kind (1): of those, on a compaction result.
    pub dead: u32,
}

impl PostSlots {
    /// A slot was taken: by an update or not, on a compaction result or not, the title asking
    /// its size or not.
    pub(crate) fn slot(&mut self, updating: bool, of_compaction: bool, asked: bool) {
        self.slots += 1;
        if updating && !asked {
            self.empty += 1;
            self.dead += u32::from(of_compaction);
        }
    }

    /// Every slot the call took is kind (1).
    pub(crate) const fn all_dead(&self) -> bool {
        self.slots > 0 && self.dead == self.slots
    }
}

static RT_DEAD: super::w0::Counter = super::w0::Counter::new();
static RT_EMPTY: super::w0::Counter = super::w0::Counter::new();
static RT_SLOTS: super::w0::Counter = super::w0::Counter::new();
static RT_CALLS: super::w0::Counter = super::w0::Counter::new();
static RT_CALLS_DEAD: super::w0::Counter = super::w0::Counter::new();

/// `crate::rt::record_jobs`, each call's builds made: its slots counted (while
/// [`super::w0::on`]; off nothing is counted).
pub(crate) fn rt_post_call(s: PostSlots) {
    let on = super::w0::on();
    if !on || s.slots == 0 {
        return;
    }
    RT_SLOTS.add_if(on, u64::from(s.slots));
    RT_EMPTY.add_if(on, u64::from(s.empty));
    RT_DEAD.add_if(on, u64::from(s.dead));
    RT_CALLS.add_if(on, 1);
    RT_CALLS_DEAD.add_if(on, u64::from(s.all_dead()));
}

/// The window's line (`skipped`: the kind (1) slots left out, 0 with the skip off).
pub(crate) fn rt_post_line(dead: u64, empty: u64, skipped: u64, slots: u64, calls: u64, calls_dead: u64, frames: f64) -> String {
    let f = frames.max(1.0);
    let per = |n: u64| n as f64 / f;
    format!(
        "RT post slots (sc-gpu-15, CMAC_AMD_W0_COUNTERS): on compaction results {dead}, empty-posts {empty}, \
         skipped {skipped}; of {slots} slots in {calls} build calls, calls with every slot on a compaction result \
         {calls_dead}; over {frames:.0} frames, a frame: on compaction results {:.2}, empty-posts {:.2}, slots {:.2}, \
         calls all on compaction results {:.2} (the skip's gate: on compaction results >= 10 a frame)",
        per(dead),
        per(empty),
        per(slots),
        per(calls_dead)
    )
}

/// The window's event's words.
pub(crate) fn rt_post_words(dead: u64, empty: u64, calls: u64, calls_dead: u64, frames: f64) -> [u64; 4] {
    let c = |n: u64| n.min(u64::from(u32::MAX));
    [dead, empty, c(calls_dead) << 32 | c(calls), frames.max(0.0) as u64]
}

static RT_FRAMES: super::w0::Counter = super::w0::Counter::new();

/// A title present (`crate::host`'s frame meter, next to `crate::twinreaders::frame`; hook
/// request in `exec/hooks/twin-frame.md`): counted while [`super::w0::on`].
#[inline]
// (Called once the registry applies the host.rs hook.)
#[allow(dead_code)]
pub(crate) fn rt_post_frame() {
    // (p09-s3's window counts its frames with `CMAC_AMD_CLEAR_HINT` alone.)
    clear_hint::frame();
    // (p04-a1's window counts its frames with `CMAC_AMD_TWIN_IN_SKIP` alone.)
    twin_skip::frame();
    // (p09-a4(ii)'s window counts its frames with `CMAC_AMD_SHADOW_TWIN_SKIP` on.)
    shadow_skip::frame();
    // (p04-s3's window counts its frames with `CMAC_AMD_TWIN_OUT_SKIP` alone; slots of freed textures go.)
    out_skip::frame();
    // (sc-gpu-15's skip counts its frames with `CMAC_AMD_RT_SKIP_DEAD_POST` alone.)
    post_skip::frame();
    RT_FRAMES.add(1);
}

/// `crate::host`'s every-second report (next to `crate::twinreaders::report`; hook request in
/// `exec/hooks/twin-frame.md`): every 5 s, with frames and slots counted, [`rt_post_report`].
/// Off it returns at once.
#[allow(dead_code)]
pub(crate) fn rt_post_window() {
    // (p09-s3: the clear hints' own 5 s window, with `CMAC_AMD_CLEAR_HINT` alone.)
    clear_hint::window();
    // (p04-a1: the twin_in skip's own 5 s window, with `CMAC_AMD_TWIN_IN_SKIP` alone.)
    twin_skip::window();
    // (p09-a4(ii): the shadow twin_in skip's own 5 s window, with `CMAC_AMD_SHADOW_TWIN_SKIP` on.)
    shadow_skip::window();
    // (p04-s3: the twin copy out skip's own 5 s window, with `CMAC_AMD_TWIN_OUT_SKIP` alone.)
    out_skip::window();
    // (sc-gpu-15: the dead post slots' skip's own 5 s window, with `CMAC_AMD_RT_SKIP_DEAD_POST` on.)
    post_skip::window();
    if !super::w0::on() {
        return;
    }
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    {
        let now = std::time::Instant::now();
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        match *last {
            Some(l) if now.duration_since(l) < std::time::Duration::from_secs(5) => return,
            _ => *last = Some(now),
        }
    }
    let frames = RT_FRAMES.take();
    if frames == 0 {
        return;
    }
    // (p09-a0's census tables share the window and its frames.)
    census::window(frames);
    // (No build call with a slot in the window: no ray tracing then, and no line.)
    if RT_CALLS.get() == 0 {
        return;
    }
    rt_post_report(frames as f64);
}

/// The line and the event over `frames`, while [`super::w0::on`] alone.
pub(crate) fn rt_post_report(frames: f64) {
    if !super::w0::on() {
        return;
    }
    let (dead, empty, slots) = (RT_DEAD.take(), RT_EMPTY.take(), RT_SLOTS.take());
    let (calls, calls_dead) = (RT_CALLS.take(), RT_CALLS_DEAD.take());
    // (0 with `CMAC_AMD_RT_SKIP_DEAD_POST` off: the line and `aux` as before.)
    let skipped = post_skip::take_skipped_for_w0();
    crate::overlay::record::logged("RTPOST", rt_post_line(dead, empty, skipped, slots, calls, calls_dead, frames));
    if mudskipper_blackbox::running() {
        super::event(RT_POST_EVENT, skipped.min(0x7FFF) as u16, rt_post_words(dead, empty, calls, calls_dead, frames));
    }
}

// sc-gpu-15 (round 2): a bottom level's dead post-build slot left out,
// `CMAC_AMD_RT_SKIP_DEAD_POST`, `post_skip`.
pub(crate) mod post_skip;

// p02-a2 (+ p03-a1's wait columns): the static RGA table next to the card times, `rga`.
pub(crate) mod rga;

// p09-a0: the W0 census (clears, targets made, the depth copy's grid, phase words), `census`.
pub(crate) mod census;

// p09-s3 (+ p09-a2 part 1): the clear value a target is made with, `CMAC_AMD_CLEAR_HINT`, `clear_hint`.
pub(crate) mod clear_hint;

// p04-a1: the copy into a depth twin left out where the window has no use, `CMAC_AMD_TWIN_IN_SKIP`,
// `twin_skip`.
pub(crate) mod twin_skip;

// p09-a4(ii): the copy into a shadow depth twin left out where the depth copy program overwrites
// the whole twin, `CMAC_AMD_SHADOW_TWIN_SKIP` (on top of p04-a1), `shadow_skip`.
pub(crate) mod shadow_skip;

// p04-s3: the copy out of a one-plane depth twin left out where nothing reads the depth texture,
// `CMAC_AMD_TWIN_OUT_SKIP` (the plan row's TWIN_REDIRECT, corrected), `out_skip`.
pub(crate) mod out_skip;

// p09-a0: the twin readers named, the layer's own readers among them.
//
// `crate::twinreaders` names a shader read by its program; the layer's own copies of a counted
// texture (the frame generation inputs' copy that GDFG and DLSS FG read, the HUD-less copy, the
// present's copy) were copy sources with no name. With `CMAC_AMD_W0_COUNTERS` on as well, they are
// named readers ([`LayerReader`]), and a big 10-bit colour target (p04-a6's dithered target) is
// counted beside the depth textures ([`ten_bit`], `crate::twinreaders::watch`), its reads after its
// last write being the readers of its bytes. Counters only: nothing the card draws changes.

/// A reader of the layer's own (its "program" in `crate::twinreaders`: [`LAYER_PROGRAM`] | the
/// reader).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LayerReader {
    /// The frame's depth and motion vectors copied for frame generation (`crate::dlssfg`'s
    /// `dispatched`; GDFG and DLSS FG read the copies, as Streamline's and XeSS's do).
    FrameGenInputs = 1,
    /// The colour without the interface copied for frame generation (`crate::hudless`).
    Hudless = 2,
    /// The present's copy of the title's picture into the back buffer (`crate::host`), which frame
    /// generation then reads.
    PresentCopy = 3,
}

/// The "program" of a layer reader in `crate::twinreaders`' readers (no translation hash has it).
pub(crate) const LAYER_PROGRAM: u64 = 0xFFFF_FFFF_FFFF_FF00;

impl LayerReader {
    pub(crate) const fn program(self) -> u64 {
        LAYER_PROGRAM | self as u64
    }
}

/// A reader's name, for a layer reader's "program" alone.
pub(crate) const fn layer_name(program: u64) -> Option<&'static str> {
    const FG: u64 = LayerReader::FrameGenInputs.program();
    const HUDLESS: u64 = LayerReader::Hudless.program();
    const PRESENT: u64 = LayerReader::PresentCopy.program();
    match program {
        FG => Some("(layer: frame generation inputs, GDFG / DLSS FG)"),
        HUDLESS => Some("(layer: frame generation HUD-less copy)"),
        PRESENT => Some("(layer: the present's copy)"),
        _ => None,
    }
}

thread_local! {
    static LAYER: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// While it lives, copy sources noted on this thread are the layer reader's.
pub(crate) struct LayerReading(u64);

impl Drop for LayerReading {
    fn drop(&mut self) {
        LAYER.set(self.0);
    }
}

/// The layer reader's guard around its `crate::list::uses` (`crate::dlssfg`): none while off.
pub(crate) fn layer_reading(r: LayerReader) -> Option<LayerReading> {
    (super::w0::on() && crate::twinreaders::on()).then(|| LayerReading(LAYER.replace(r.program())))
}

/// The layer reader on this thread (0 none). Off it is always 0.
#[inline]
pub(crate) fn layer_now() -> u64 {
    LAYER.get()
}

/// A layer copy out of host texture `texture` (its pointer) that passes no `crate::list::uses`
/// (`crate::hudless`, the present's copy): noted as the reader's copy source. Off: one load.
pub(crate) fn layer_read(texture: usize, r: LayerReader) {
    if let Some(_named) = layer_reading(r) {
        const COPY_SOURCE: u32 = 0x800;
        crate::twinreaders::used(0, texture, COPY_SOURCE);
    }
}

/// Whether a format is one of the 10-bit colour formats (R10G10B10A2 typeless, unorm, uint).
pub(crate) const fn ten_bit(format: u32) -> bool {
    matches!(format, 23..=25)
}

/// Whether a format is R32G32B32A32_UINT (3): the waste hunt's item 7 (2026-12-29), the render-size
/// target the title clears whole before phase 81, watched for who writes it and who reads what the
/// clear left (`crate::twinreaders`'s clear counts).
pub(crate) const fn wide_uint(format: u32) -> bool {
    format == 3
}

/// This lane's part of the `CMAC_CARD_TIMES` report ([`super::card_rows`]): no rows of its own; with
/// `CMAC_AMD_W0_COUNTERS` on an AMD card, p02-a2's RGA line next to the window's rows (only read).
#[allow(clippy::ptr_arg)] // the seam shape every lane's `card_rows` shares (`super::card_rows`)
pub fn card_rows(frames: f64, rows: &mut Vec<super::CardRow>) {
    rga::report(super::w0::on(), frames, rows);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_raised_the_cap_is_the_old_one_for_any_texture() {
        assert_eq!(cap(false), 64);
        for n in 0..300 {
            for b in [false, true] {
                assert_eq!(admit(n, false, b), n < 64, "n {n} big {b}");
            }
        }
    }

    #[test]
    fn off_an_amd_card_the_cap_is_not_raised() {
        // (CMAC_AMD_W0_COUNTERS is never set in the tests: off on either card; on another card off
        // whatever it is.)
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                assert!(!raised());
                assert_eq!(cap(raised()), OLD_DEPTHS);
                // Nothing counted while off.
                turned_away(true);
            });
        }
        assert_eq!(TURNED.get(), 0);
        assert_eq!(TURNED_BIG.get(), 0);
    }

    #[test]
    fn raised_the_last_slots_are_the_big_textures() {
        assert_eq!(cap(true), 256);
        assert!(admit(239, true, false));
        assert!(!admit(240, true, false));
        assert!(admit(240, true, true));
        assert!(admit(255, true, true));
        assert!(!admit(256, true, true));
        assert!(big(3840, 2160));
        assert!(big(1920, 1080));
        assert!(!big(2224, 900));
        assert!(!big(1024, 1024));
    }

    #[test]
    fn the_filter_finds_what_it_was_given() {
        let keys: Vec<usize> = (0..200).map(|i| 0x1_2340_0000 + i * 0x1_0040).collect();
        for &k in &keys {
            filter_add(k);
        }
        assert!(keys.iter().all(|&k| filter_may(k)));
    }

    #[test]
    fn fsr_exposure_is_said_on_an_amd_card_alone_and_once() {
        assert!(!fsr_exposure_says(false, false));
        assert!(!fsr_exposure_says(false, true));
        assert!(!fsr_exposure_says(true, true));
        assert!(fsr_exposure_says(true, false));
        // Another card: nothing said, and the one-shot is still open.
        crate::amd_speed::test_card(false, || {
            for _ in 0..3 {
                assert!(!fsr_exposure(true, true, true, false));
            }
        });
        assert!(!FSR_EXPOSURE_SAID.load(std::sync::atomic::Ordering::Relaxed));
    }

    #[test]
    fn the_fsr_exposure_line_and_event() {
        let l = fsr_exposure_line(false, false, true, "FSR");
        assert_eq!(
            l,
            "fsr exposure (sc-gpu-03): title texture present no, host copy no, auto_exposure on (FSR, first dispatch)"
        );
        let l = fsr_exposure_line(true, true, false, "DittoSR");
        assert!(l.contains("title texture present yes, host copy yes, auto_exposure off (DittoSR"), "{l}");
        assert_eq!(fsr_exposure_words(true, false, true, false), [1, 0, 1, 0]);
        assert_eq!(fsr_exposure_words(false, false, false, true), [0, 0, 0, 1]);
        assert!(crate::amd_speed::plan_code(FSR_EXPOSURE_EVENT));
    }

    #[test]
    fn rt_post_slots_by_kind() {
        let mut s = PostSlots::default();
        // A full build's slot: neither kind, whatever it is.
        s.slot(false, false, false);
        s.slot(false, true, false);
        assert_eq!(s, PostSlots { slots: 2, empty: 0, dead: 0 });
        // An update the title asks a size of: neither kind.
        s.slot(true, true, true);
        assert_eq!(s, PostSlots { slots: 3, empty: 0, dead: 0 });
        // An update with no ask: kind (2); on a compaction result also kind (1).
        s.slot(true, false, false);
        s.slot(true, true, false);
        assert_eq!(s, PostSlots { slots: 5, empty: 2, dead: 1 });
        assert!(!s.all_dead());
        let mut d = PostSlots::default();
        assert!(!d.all_dead());
        d.slot(true, true, false);
        d.slot(true, true, false);
        assert!(d.all_dead());
    }

    #[test]
    fn off_or_another_card_the_rt_post_counter_counts_nothing() {
        // (CMAC_AMD_W0_COUNTERS is never set in the tests: off on either card.)
        let all = PostSlots { slots: 4, empty: 4, dead: 4 };
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                rt_post_call(all);
                rt_post_frame();
                rt_post_window();
                rt_post_report(300.0);
            });
        }
        for c in [&RT_DEAD, &RT_EMPTY, &RT_SLOTS, &RT_CALLS, &RT_CALLS_DEAD, &RT_FRAMES] {
            assert_eq!(c.get(), 0);
        }
    }

    #[test]
    fn the_rt_post_line_and_event() {
        let l = rt_post_line(30, 60, 0, 90, 20, 5, 3.0);
        // With the skip off (`skipped` 0) the line is the one before the skip, byte for byte.
        assert_eq!(
            l,
            "RT post slots (sc-gpu-15, CMAC_AMD_W0_COUNTERS): on compaction results 30, empty-posts 60, skipped 0; of 90 \
             slots in 20 build calls, calls with every slot on a compaction result 5; over 3 frames, a frame: on \
             compaction results 10.00, empty-posts 20.00, slots 30.00, calls all on compaction results 1.67 (the skip's \
             gate: on compaction results >= 10 a frame)"
        );
        assert!(rt_post_line(30, 60, 12, 90, 20, 5, 3.0).contains("empty-posts 60, skipped 12; of 90 slots"), "{l}");
        // Off (the tests never set the switch) nothing is skipped for the line.
        assert_eq!(post_skip::take_skipped_for_w0(), 0);
        assert!(l.contains("of 90 slots in 20 build calls, calls with every slot on a compaction result 5;"), "{l}");
        assert!(l.contains("over 3 frames, a frame: on compaction results 10.00, empty-posts 20.00, slots 30.00"), "{l}");
        assert_eq!(rt_post_words(30, 60, 20, 5, 3.0), [30, 60, 5 << 32 | 20, 3]);
        assert!(crate::amd_speed::plan_code(RT_POST_EVENT));
    }

    #[test]
    fn off_the_layer_readers_are_not_named() {
        // (CMAC_AMD_W0_COUNTERS and CMAC_TWIN_READERS are never set in the tests.)
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                assert!(layer_reading(LayerReader::FrameGenInputs).is_none());
                layer_read(0xBEEF_0000, LayerReader::PresentCopy);
                assert_eq!(layer_now(), 0);
            });
        }
        assert_eq!(layer_name(LayerReader::Hudless.program()), Some("(layer: frame generation HUD-less copy)"));
        assert_eq!(layer_name(0xec98_2aaa_dc62_3a49), None);
        assert_eq!(layer_name(0), None);
        assert!(ten_bit(24) && ten_bit(23) && !ten_bit(26) && !ten_bit(10));
    }

    #[test]
    fn the_cap_line_and_event() {
        let l = cap_line(130, 256, 2, 7, 0, 300);
        assert!(l.starts_with("twin readers cap (p09-s6, CMAC_AMD_W0_COUNTERS): depth textures counted 130 of 256"), "{l}");
        assert!(l.contains("(2 of them 1920x1080 or more, 16 slots kept for those)"), "{l}");
        assert!(l.contains("turned away over 300 frames: 7 (0 of them"), "{l}");
        let w = cap_words(130, 256, 2, 7, 0, 300);
        assert_eq!(w, [crate::cutdiag::pack16([130, 256, 2, 16]), 7, 0, 300]);
        assert!(crate::amd_speed::plan_code(CAP_EVENT));
    }
}
