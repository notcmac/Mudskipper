//! NVIDIA DLSS or AMD FSR in place of the title's FidelityFX upscaler
//! (on by default; `CMAC_UPSCALER=off` leaves the title as it is).
//!
//! The title calls FidelityFX through four imports of
//! `amd_fidelityfx_loader_xbox.dll`; `apps/cmac` puts [`create_context`],
//! [`destroy_context`], [`query`] and [`dispatch`] in their slots, so the
//! console's FidelityFX code never runs. The descriptions are FidelityFX's
//! public API (`ffx_api.h`, `ffx_upscale.h`): a context is an object of
//! ours, made for DLSS or for FSR ([`crate::fsr`]) as the upscaler taken
//! when the title makes it. On a DLSS context the jitter queries are
//! answered as FSR answers them, and a dispatch is a DLSS evaluation
//! recorded into the title's host list where the dispatch stands; on an
//! FSR context both are AMD's runtime's. The title picks the FidelityFX path
//! only on a Series S; `apps/cmac` detours its pick, after [`prepare`]
//! or [`crate::fsr::prepare`] said one of the two is ready.
//!
//! DittoSR ([`DITTO`]) is a third answer, on the FSR path with its own
//! FidelityFX runtime ([`crate::ffx::Library::Ditto`]).
//!
//! Which upscaler answers (the title's own, DLSS or FSR), and at what part
//! of the output size the title renders for DLSS or FSR, is asked for at any
//! time ([`ask_upscaler`], [`ask_scale`]: the layer's settings) and taken up
//! where the title takes up its own
//! settings: at its start and at its frame reset, which makes the
//! render-size targets, the upscaler and its context again from sizes it
//! asks for anew: every reset
//! destroys the title's FidelityFX context and makes it again (its callback
//! 18, "FidelityFX upscaler (FSR)"), so a change between DLSS and FSR is
//! a context of the other kind. The reset's
//! callback that sets those sizes is detoured ([`resetting`]) and what is
//! asked is taken there, so every size the reset reads is the new one and
//! none read before it is; outside a reset the title is answered as it was
//! at the last. A change asks the title for the reset by the request its
//! own settings raise, on the title's render thread as it begins a frame
//! ([`render_frame_begins`]). The thread matters: the render thread tests
//! the request twice at a frame's end, before and after it lets the update
//! thread go on. A reset found at the first test runs while the update
//! thread waits; one found only at the second runs while the update thread
//! builds the next frame, which is then recorded with pointers the reset
//! freed (the cascade shadows' shader instance, for one). Raised on the
//! render thread at its frame's begin, the request is there at the first test.
//!
//! NGX is called by function pointer from the driver's core library
//! (`_nvngx.dll`), not linked: nothing of NVIDIA's is part of this program.
//! Its parameter maps are a C++ interface, called through its table of
//! virtual functions, whose layout is checked at start ([`Layout`]).

/// DLSS 5 neural rendering (vodka 0.7.7, 2026-12-19).
pub mod nr;
/// Super Resolution's preset by mode and card, and Super Resolution beside Ray Reconstruction (vodka v0.9.0,
/// 2026-12-22).
mod autopreset;
mod keep;

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use crate::object::This;

/// The title's upscaler is answered by DLSS or FSR where the host has one
/// (checked when the title loads; with neither, the title keeps its own).
/// `CMAC_UPSCALER=off` (or `0`, its number) leaves the title's own, unhooked.
pub fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| wanted_for(std::env::var("CMAC_UPSCALER").ok().as_deref()))
}

/// [`wanted`] for the variable's value: every value but `off` or `0`, the
/// settings' off by its text or its number (`cmac_hle::settings`).
fn wanted_for(value: Option<&str>) -> bool {
    value.is_none_or(|v| {
        let v = v.trim();
        !(v.eq_ignore_ascii_case("off") || v == "0")
    })
}

#[cfg(test)]
mod wanted_tests {
    use super::wanted_for;

    #[test]
    fn upscaler_off_by_text_or_number_is_unhooked() {
        assert!(wanted_for(None));
        for off in ["off", " OFF ", "0", " 0 "] {
            assert!(!wanted_for(Some(off)), "{off:?}");
        }
        for on in ["dlss", "fsr", "dittosr", "xess", "1", "2", "3", "4", ""] {
            assert!(wanted_for(Some(on)), "{on:?}");
        }
    }
}

/// The upscalers: the title's own (TAA2), DLSS, FSR, DittoSR, Intel XeSS
/// ([`crate::xess`]: vodka 0.8.1's third, our fourth; 2026-12-19).
pub const OWN: u32 = 0;
pub const DLSS: u32 = 1;
pub const FSR: u32 = 2;
pub const DITTO: u32 = 3;
pub const XESS: u32 = 4;
/// DLSS with Ray Reconstruction, as [`effective_upscaler`] answers it (LARP More
/// Better's number; never a value of the upscaler row, which has it as DLSS).
pub const DLSS_RR: u32 = 5;
/// Asked for: the default ([`ask_upscaler`]).
const DEFAULT: u32 = u32::MAX;

/// What is asked for: the upscaler, and the render size as a part of the
/// output size (an `f32`'s bits).
static ASKED_UPSCALER: AtomicU32 = AtomicU32::new(DEFAULT);
static ASKED_SCALE: AtomicU32 = AtomicU32::new(0x3F00_0000);

/// What the title is answered with: the scale's bits, the upscaler above
/// them ([`UPSCALER_SHIFT`]); nothing until the title first asks.
static TAKEN: AtomicU64 = AtomicU64::new(NOT_TAKEN);
const NOT_TAKEN: u64 = u64::MAX;
const UPSCALER_SHIFT: u32 = 32;

/// Why DLSS and FSR, by their number less one, cannot answer in this run.
static MISSING: [OnceLock<String>; 4] = [const { OnceLock::new() }; 4];

/// The title's request for its frame reset (`g_frame_reset_request`, a
/// byte), as an address; 0 where the reset is not hooked, and what is asked
/// later than the start is then for the next start.
static RESET_REQUEST: AtomicUsize = AtomicUsize::new(0);

/// The title's render thread tells its frames' begins
/// ([`render_frame_begins`]); without them the request is not raised.
static RENDER_THREAD: AtomicBool = AtomicBool::new(false);

/// Why neither DLSS nor FSR answers in this run, where neither can.
static NOT_USED: OnceLock<String> = OnceLock::new();

/// Both sides of the title's render size are multiples of this: it makes
/// targets of a half, a quarter and a sixteenth of the size rounding down
/// and counts the 16-pixel tiles they hold rounding up.
const GRID: i32 = 16;

/// The most tiles of [`GRID`] pixels a side of the render size has. The
/// title's tiled lighting lists a tile as `y << 8 | x`, with nothing of `x`
/// masked (`shaders/replace/b8f3f7979d6bbc50.compute.hlsl`, its stores at
/// 0x1060): tile 256 of a row is listed as tile 0 of another, so past pixel
/// 4096 no tile is lit.
const MAX_TILES: i32 = 256;

/// Whether `upscaler` can answer in this run.
fn ready(upscaler: u32) -> bool {
    match upscaler {
        DLSS => NGX.get().is_some(),
        FSR => crate::fsr::ready(crate::ffx::Library::Amd),
        DITTO => crate::fsr::ready(crate::ffx::Library::Ditto),
        XESS => crate::xess::ready(),
        _ => true,
    }
}

fn name(upscaler: u32) -> &'static str {
    match upscaler {
        DLSS => "DLSS",
        FSR => "FSR",
        DITTO => "DittoSR",
        XESS => "XeSS",
        _ => "the title's own",
    }
}

/// The upscaler of what is asked or taken.
fn upscaler_of(taken: u64) -> u32 {
    (taken >> UPSCALER_SHIFT) as u32
}

/// The upscaler asked for, as it can answer: the default is DLSS where it
/// is ready, else FSR where it is, else the title's own; one asked that is
/// not ready leaves the title's own ([`status`] says why).
fn asked_upscaler() -> u32 {
    match ASKED_UPSCALER.load(Relaxed) {
        DEFAULT => [DLSS, FSR].into_iter().find(|&u| ready(u)).unwrap_or(OWN),
        u if ready(u) => u,
        _ => OWN,
    }
}

/// The upscaler that is asked for and there, Ray Reconstruction told apart from
/// DLSS alone (2026-12-22, for `cmac_hle::rrtitle`'s gate).
pub fn effective_upscaler() -> u32 {
    match asked_upscaler() {
        DLSS if crate::rr::ready() => DLSS_RR,
        other => other,
    }
}

fn asked_for() -> u64 {
    // The scale as the console can take it ([`asked_scale`]; from vodka, 2026-12-10).
    u64::from(asked_scale().to_bits()) | u64::from(asked_upscaler()) << UPSCALER_SHIFT
}

/// The scale asked for, as the console can take it: the title asserts
/// (`+0x2219650`) on a Series S rendering at the output's size (Native /
/// DLAA), so there a native scale is answered as Quality (0.667), with one
/// warning; `settings.ini`, the F1 menu and `CMAC_UPSCALER_SCALE` alike.
/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 5fc8088, by Dal Cerro Enzo
/// (endcerro), vodka PR #46 (2026-12-10). No switch: it only keeps the
/// title from its assert.
fn asked_scale() -> f32 {
    let scale = f32::from_bits(ASKED_SCALE.load(Relaxed));
    if scale >= NATIVE && crate::console::current() == crate::console::Console::SeriesS {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!("upscaler: Native / DLAA is not supported on Series S; Quality (0.667) is used instead");
        }
        return 2.0 / 3.0;
    }
    scale
}

/// A render-to-output ratio at or above this is native (DLAA): as
/// [`perf_quality`] tells it. (From vodka 5fc8088, Dal Cerro Enzo; 2026-12-10.)
const NATIVE: f32 = 0.98;

/// Asks for an upscaler: [`OWN`], [`DLSS`] or [`FSR`]; `None` (or any other
/// number) for the default. From any thread, taken at the title's frame
/// reset (module comment).
pub fn ask_upscaler(which: Option<u32>) {
    let which = which.filter(|w| matches!(*w, OWN | DLSS | FSR | DITTO | XESS)).unwrap_or(DEFAULT);
    // (With Beer RR in, larp-more-better v0.8.1 refuses another one until a restart, for nothing but DLSS Ray
    // Reconstruction cleans the raw reflections. Here the frame reset that takes it gives the title its own
    // back first, `raw_resetting`; 2026-12-22.)
    ASKED_UPSCALER.store(which, Relaxed);
}

/// `upscaler` ([`DLSS`] or [`FSR`]) cannot answer in this run: why, for
/// [`status`].
pub fn missing(upscaler: u32, why: &str) {
    if let Some(slot) = upscaler.checked_sub(1).and_then(|i| MISSING.get(i as usize)) {
        let _ = slot.set(why.to_owned());
    }
}

/// Why `upscaler` cannot answer in this run, where [`missing`] was told.
pub(crate) fn why_missing(upscaler: u32) -> Option<&'static str> {
    MISSING.get(upscaler.checked_sub(1)? as usize)?.get().map(String::as_str)
}

/// Whether DLSS can upscale in this run, as far as is known (nothing said
/// against it by [`missing`]). For the settings menu, which offers FSR on an
/// NVIDIA card only where DLSS cannot do the job (2026-12-11, the user: (words left out)
///).
pub fn dlss_can_upscale() -> bool {
    why_missing(DLSS).is_none()
}

/// Asks for a render size of `scale` of the output size (to the title's
/// grid: [`render_size`]); from any thread, taken at the title's frame
/// reset.
pub fn ask_scale(scale: f64) {
    ASKED_SCALE.store((scale as f32).to_bits(), Relaxed);
}

/// The render scale last asked for ([`ask_scale`]; 0.5 until one is): for
/// the runner's ultrawide edits, which size the title's render pools for a
/// native render where the scale is well above the title's own two thirds
/// (`apps/cmac` `ultrawide`, `CMAC_ULTRAWIDE`; 2026-12-10).
pub fn scale_asked() -> f32 {
    f32::from_bits(ASKED_SCALE.load(Relaxed))
}

/// The title's frame reset is hooked ([`resetting`] is called from it) and
/// its request is the byte at `request`.
pub fn reset_hooked(request: usize) {
    RESET_REQUEST.store(request, Relaxed);
}

/// The begin of the render thread's frames is hooked
/// ([`render_frame_begins`] is called from it).
pub fn render_thread_hooked() {
    RENDER_THREAD.store(true, Relaxed);
}

/// Neither DLSS nor FSR can answer in this run: why, for [`status`].
pub fn not_used(why: &str) {
    let _ = NOT_USED.set(why.to_owned());
}

/// What is asked for is taken while the title runs.
pub fn live() -> bool {
    NOT_USED.get().is_none() && RESET_REQUEST.load(Relaxed) != 0 && RENDER_THREAD.load(Relaxed)
}

/// For the settings menu: how the upscaler stands against what was asked
/// for: which answers (and FSR's version), why one asked is not there, or
/// when what is asked is taken; empty with nothing to say.
pub fn status() -> String {
    if let Some(why) = NOT_USED.get() {
        return cmac_core::i18n::format("status.not_there", &[why]);
    }
    let mut said = Vec::new();
    let asked = ASKED_UPSCALER.load(Relaxed);
    if matches!(asked, DLSS | FSR | DITTO | XESS) && !ready(asked) {
        let why = MISSING[asked as usize - 1]
            .get()
            .map(String::as_str)
            .unwrap_or_else(|| cmac_core::i18n::text("status.not_readied"));
        said.push(cmac_core::i18n::format("status.upscaler_missing", &[&name(asked), &why]));
    }
    match TAKEN.load(Relaxed) {
        taken if taken != NOT_TAKEN && taken != asked_for() => {
            let key = if live() { "status.waits_frame_reset" } else { "status.taken_next_start" };
            said.push(cmac_core::i18n::text(key).to_owned());
        }
        taken => match upscaler_of(if taken == NOT_TAKEN { asked_for() } else { taken }) {
            DLSS => said.push(cmac_core::i18n::text("status.dlss_answers").to_owned()),
            DITTO => said.push(match crate::fsr::version(crate::ffx::Library::Ditto) {
                Some(v) => cmac_core::i18n::format("status.ditto_version_answers", &[&v]),
                None => cmac_core::i18n::text("status.ditto_answers").to_owned(),
            }),
            FSR => said.push(match crate::fsr::version(crate::ffx::Library::Amd) {
                Some(v) => cmac_core::i18n::format("status.fsr_version_answers", &[&v]),
                None => cmac_core::i18n::text("status.fsr_answers").to_owned(),
            }),
            XESS => said.push(match crate::xess::version() {
                Some(v) => cmac_core::i18n::format("status.xess_version_answers", &[&v]),
                None => cmac_core::i18n::text("status.xess_answers").to_owned(),
            }),
            _ => {}
        },
    }
    said.join(" ")
}

/// What the title is answered with: at its first question what is asked,
/// from then on what its last frame reset took ([`resetting`]).
fn taken() -> u64 {
    let asked = asked_for();
    match TAKEN.compare_exchange(NOT_TAKEN, asked, Relaxed, Relaxed) {
        Ok(_) => asked,
        Err(taken) => taken,
    }
}

/// The title's render thread begins a frame: while what is asked is not
/// what the title was answered with, its request for the frame reset is
/// raised, here and on this thread so that the frame's end finds it at its
/// first test (module comment), and at every frame until the reset has
/// taken it. Not before the world is up ([`asks_for_reset`]).
pub fn render_frame_begins() {
    if crate::rrraw::armed() {
        crate::rrraw::guides::surfaces::render_frame_begins();
    }
    let request = RESET_REQUEST.load(Relaxed);
    let taken = TAKEN.load(Relaxed);
    let changed = RAW_GIVE_BACK.load(Relaxed) || taken != NOT_TAKEN && taken != asked_for();
    if request != 0 && asks_for_reset(changed, crate::pipeline::before_world) {
        // SAFETY: the title's global in its mapped image, a byte its own
        // code sets to 1 (`frame_reset_request`) and reads on its update
        // and render threads.
        unsafe { (request as *mut u8).write_volatile(1) };
    }
}

/// Whether a `changed` choice asks the title for its frame reset now: once its render phases are
/// built. A reset while it still loads crashes it, on an object of theirs that is not there yet (Ray
/// Reconstruction turned off 180 frames into a start, three times out of three; 2026-12-26). The
/// change is kept: every later frame asks again.
fn asks_for_reset(changed: bool, before_world: impl FnOnce() -> bool) -> bool {
    changed && !before_world()
}

/// The upscaler that answers as the title was last told, or as asked
/// before it was told anything (for the settings menu): [`OWN`], [`DLSS`]
/// or [`FSR`].
pub(crate) fn upscaler() -> u32 {
    upscaler_of(match TAKEN.load(Relaxed) {
        NOT_TAKEN => asked_for(),
        taken => taken,
    })
}

/// DLSS or FSR answers as the title was last told, or as asked before it
/// was told anything (for the settings menu).
pub(crate) fn on() -> bool {
    upscaler() != OWN
}

/// DLSS is the upscaler (Ray Reconstruction's status, `crate::rr`, 2026-12-19).
pub(crate) fn dlss_upscaling() -> bool {
    upscaler() == DLSS
}

/// Whether the layer's upscaler (DLSS, FSR or DittoSR) is asked for and can
/// answer instead of the title's own (the settings' TAA skip,
/// `CMAC_SKIP_GAME_TAA`; LarpCity upstream b76c36ced, 2026-12-07).
pub fn external_active() -> bool {
    NOT_USED.get().is_none() && upscaler_of(asked_for()) != OWN
}

/// The title's frame reset is about to set its output and render size, the
/// first thing it makes again: what is asked is taken from here on.
pub fn resetting() {
    crate::slotfree::frame_reset();
    // The title's targets are made again: Ray Reconstruction's noted
    // G-buffer addresses go (vodka 0.8.1, 2026-12-19).
    crate::rr::reset_guides(None);
    let asked = asked_for();
    raw_resetting(upscaler_of(asked) == DLSS && crate::rr::ready());
    // The scale asked for while DLSS or FSR will answer, for `CMAC_MIP_BIAS=auto` until the first dispatch
    // gives the real sizes (vodka, skuza-oss/vodka, GPL-3.0-or-later, `dlss.rs` `resetting` at v0.5.5;
    // 2026-12-11).
    let active = wanted() && NOT_USED.get().is_none() && upscaler_of(asked) != OWN;
    crate::sampler::set_render_ratio(active.then(|| f32::from_bits(asked as u32)));
    let was = TAKEN.swap(asked, Relaxed);
    // Only a DLSS dispatch would let Ray Reconstruction's own textures go, and none comes now (`keep::frees_guides`).
    if keep::frees_guides(upscaler_of(asked) == DLSS) {
        crate::rr::release_guides();
    }
    if was != asked {
        tracing::info!(
            upscaler = name(upscaler_of(asked)),
            scale = f32::from_bits(asked as u32),
            "upscaler: the settings' choice taken at the title's frame reset"
        );
    }
}

// ---- Ray Reconstruction's standing for Beer RR (`crate::rrraw`) and the title's own denoisers ----
//
// From larp-more-better v0.8.1, commit 82a3657 (GPL-3.0-or-later), `crates/larp-gpu/src/dlss.rs` (`rr_active`,
// `rr_broken`, `rr_denoising`, `RrDenoiseRuns`, the live sizes, `raw_rr_failed`, `RawExit`, `gpu_camera_matrices`,
// `raw_trace_camera_matrices`, `note_raw_camera_origin`), fitted to vodka's Ray Reconstruction here (`crate::rr`);
// 2026-12-22. Beer RR by Beer, as credited by larp-more-better.

/// Whether DLSS Ray Reconstruction denoises in this run: asked, there, not
/// given up, and DLSS the upscaler.
pub fn rr_active() -> bool {
    dlss_upscaling() && crate::rr::ready()
}

/// Whether Ray Reconstruction was given up at any point in this run, which a
/// later frame reset or turning it on again does not forget.
pub(crate) fn rr_broken() -> bool {
    crate::rr::gave_up_once()
}

/// Whether Ray Reconstruction is denoising the frames right now:
/// [`rr_active`], and not in a sustained fallback to Super Resolution, in
/// which the title's own reflection denoisers have to stand in.
pub fn rr_denoising() -> bool {
    rr_active() && RR_DENOISING.load(Relaxed)
}

const RR_STOCK_AFTER_FALLBACKS: u32 = 4;
const RR_RAW_AFTER_RECONSTRUCTIONS: u32 = 16;

static RR_DENOISING: AtomicBool = AtomicBool::new(true);
static RR_DENOISE_RUNS: Mutex<RrDenoiseRuns> = Mutex::new(RrDenoiseRuns::new());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RrDenoiseRuns {
    denoising: bool,
    fallbacks: u32,
    reconstructions: u32,
}

impl RrDenoiseRuns {
    const fn new() -> Self {
        Self { denoising: true, fallbacks: 0, reconstructions: 0 }
    }

    fn evaluated(&mut self, reconstructed: bool) -> bool {
        if reconstructed {
            self.fallbacks = 0;
            self.reconstructions = self.reconstructions.saturating_add(1);
            if !self.denoising && self.reconstructions >= RR_RAW_AFTER_RECONSTRUCTIONS {
                self.denoising = true;
            }
        } else {
            self.reconstructions = 0;
            self.fallbacks = self.fallbacks.saturating_add(1);
            if self.denoising && self.fallbacks > RR_STOCK_AFTER_FALLBACKS {
                self.denoising = false;
            }
        }
        self.denoising
    }
}

fn note_rr_evaluated(reconstructed: bool) {
    let mut runs = RR_DENOISE_RUNS.lock().unwrap_or_else(|e| e.into_inner());
    let was = runs.denoising;
    let now = runs.evaluated(reconstructed);
    RR_DENOISING.store(now, Relaxed);
    if was != now {
        if now {
            tracing::info!(frames = runs.reconstructions, "DLSS Ray Reconstruction: denoising again");
        } else {
            tracing::info!(frames = runs.fallbacks, "DLSS Ray Reconstruction: sustained Super Resolution fallback");
        }
    }
}

fn reset_rr_denoising() {
    *RR_DENOISE_RUNS.lock().unwrap_or_else(|e| e.into_inner()) = RrDenoiseRuns::new();
    RR_DENOISING.store(true, Relaxed);
}

/// What [`resetting`] owes Beer RR; `next_rr`: Ray Reconstruction answers from this reset on.
fn raw_resetting(next_rr: bool) {
    reset_rr_denoising();
    let next_rr = !RAW_GIVE_BACK.swap(false, Relaxed) && next_rr;
    if !crate::rrraw::armed() {
        return;
    }
    // (larp-more-better ends the program here; ours goes on with the title's own reflections, and says so.)
    if !next_rr {
        crate::rrraw::state::lost_reconstruction();
    }
    if next_rr {
        crate::rrraw::state::reset_boot_generation();
    } else {
        crate::rrraw::clear();
    }
}

/// The upscaler contexts the title has, their greatest render and output size, and the sizes of the last dispatch
/// with one of them. Kept with Beer RR armed only: it takes the size of the frame being drawn from here.
static LIVE_CONTEXTS: Mutex<Vec<(usize, [u32; 2], [u32; 2])>> = Mutex::new(Vec::new());
static LIVE_MAX_RENDER_DIMS: AtomicU64 = AtomicU64::new(0);
static LIVE_MAX_OUTPUT_DIMS: AtomicU64 = AtomicU64::new(0);
static LAST_DISPATCH_RENDER_DIMS: AtomicU64 = AtomicU64::new(0);
static LAST_DISPATCH_OUTPUT_DIMS: AtomicU64 = AtomicU64::new(0);

fn pack_dims(dims: [u32; 2]) -> u64 {
    (u64::from(dims[0]) << 32) | u64::from(dims[1])
}

fn unpack_dims(packed: u64) -> [u32; 2] {
    [(packed >> 32) as u32, packed as u32]
}

fn sync_live_max_sizes(contexts: &[(usize, [u32; 2], [u32; 2])]) {
    let (mut render, mut output) = ([0u32; 2], [0u32; 2]);
    for &(_, r, o) in contexts {
        render = [render[0].max(r[0]), render[1].max(r[1])];
        output = [output[0].max(o[0]), output[1].max(o[1])];
    }
    let old = LIVE_MAX_RENDER_DIMS.load(Acquire);
    if old != 0 && old != pack_dims(render) {
        // (Does nothing outside of a Beer RR boot.)
        crate::rrraw::state::reset_boot_generation();
    }
    LIVE_MAX_RENDER_DIMS.store(pack_dims(render), Release);
    LIVE_MAX_OUTPUT_DIMS.store(pack_dims(output), Release);
    if contexts.is_empty() {
        LAST_DISPATCH_OUTPUT_DIMS.store(0, Release);
        LAST_DISPATCH_RENDER_DIMS.store(0, Release);
    }
}

fn record_dispatched_sizes(render: [u32; 2], upscale: [u32; 2]) {
    if render.contains(&0) || upscale.contains(&0) {
        return;
    }
    LAST_DISPATCH_OUTPUT_DIMS.store(pack_dims(upscale), Release);
    LAST_DISPATCH_RENDER_DIMS.store(pack_dims(render), Release);
}

fn register_live_context(ptr: usize, render: [u32; 2], output: [u32; 2]) {
    let mut contexts = LIVE_CONTEXTS.lock().unwrap_or_else(|e| e.into_inner());
    contexts.retain(|&(p, ..)| p != ptr);
    contexts.push((ptr, render, output));
    sync_live_max_sizes(&contexts);
}

fn unregister_live_context(ptr: usize) {
    let mut contexts = LIVE_CONTEXTS.lock().unwrap_or_else(|e| e.into_inner());
    contexts.retain(|&(p, ..)| p != ptr);
    sync_live_max_sizes(&contexts);
}

/// The `(render, upscale)` size of the last dispatch (the render size not below the live contexts' greatest), only
/// while a live upscaler context has dispatched. With Beer RR armed; none otherwise.
pub(crate) fn live_sizes() -> Option<([u32; 2], [u32; 2])> {
    let [live, live_output, dispatched, output] =
        [&LIVE_MAX_RENDER_DIMS, &LIVE_MAX_OUTPUT_DIMS, &LAST_DISPATCH_RENDER_DIMS, &LAST_DISPATCH_OUTPUT_DIMS]
            .map(|dims| dims.load(Acquire));
    if live == 0 || live_output == 0 || dispatched == 0 || output == 0 {
        return None;
    }
    let (live, dispatched, output) = (unpack_dims(live), unpack_dims(dispatched), unpack_dims(output));
    let render = [live[0].max(dispatched[0]), live[1].max(dispatched[1])];
    (!render.contains(&0) && !output.contains(&0)).then_some((render, output))
}

/// The render size of the frames now: the last dispatch's, before the first the live contexts' greatest.
pub(crate) fn raw_render() -> Option<[u32; 2]> {
    let dispatched = LAST_DISPATCH_RENDER_DIMS.load(Acquire);
    let live = LIVE_MAX_RENDER_DIMS.load(Acquire);
    if dispatched != 0 { Some(unpack_dims(dispatched)) } else { (live != 0).then(|| unpack_dims(live)) }
}

const RR_NO_CAMERA: &str = "no camera for this frame";

fn raw_rr_failed(why: &str, result: Option<u32>) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Relaxed) {
        tracing::warn!(
            ngx = ?result.map(|code| format!("{code:#x}")),
            "CMAC_RR_RAW_RR_FAILED why=\"{why}\" (said once; {RAW_GIVE_UP_AFTER} such frames in a row give the title its own reflections back)"
        );
    }
}

// CMAC's own, 2026-12-22: larp-more-better leaves raw reflections that Ray Reconstruction does not take to Super
// Resolution for as long as the run lasts, noise and all.
/// Upscalings in a row that had a frame's guides, or drew nothing at all, and were not Ray Reconstruction's of the
/// raw reflections.
static RAW_FAILED_IN_A_ROW: AtomicU32 = AtomicU32::new(0);
/// Half a second at 60 frames a second, as for the stock guides (`crate::rr` `GIVE_UP_AFTER`).
const RAW_GIVE_UP_AFTER: u32 = 30;
/// The title gets its own reflections back at its next frame reset, which [`render_frame_begins`] asks for.
static RAW_GIVE_BACK: AtomicBool = AtomicBool::new(false);

fn note_raw_upscaled(reconstructed: bool) {
    if reconstructed {
        RAW_FAILED_IN_A_ROW.store(0, Relaxed);
    } else if RAW_FAILED_IN_A_ROW.fetch_add(1, Relaxed) + 1 == RAW_GIVE_UP_AFTER {
        raw_give_back("Ray Reconstruction did not take the raw reflections for 30 frames in a row");
    }
}

/// The title's reflection resolves in a row whose raw light was not brought to its scale (`crate::rrraw`, the energy
/// pass). One that was, of the player's own view, sets it back: another view of the frame may have none.
static RAW_UNRESOLVED_IN_A_ROW: AtomicU32 = AtomicU32::new(0);

pub(crate) fn note_raw_resolved(recorded: bool) {
    if recorded {
        RAW_UNRESOLVED_IN_A_ROW.store(0, Relaxed);
    } else if RAW_UNRESOLVED_IN_A_ROW.fetch_add(1, Relaxed) + 1 == 4 * RAW_GIVE_UP_AFTER {
        raw_give_back("the raw reflections could not be brought to the picture's scale for 120 passes in a row");
    }
}

/// Beer RR ends for this run: the title's own reflections are back after its next frame reset, and stock Ray
/// Reconstruction goes on where it is asked for. Nothing on a run without raw reflections.
pub(crate) fn raw_give_back(why: &str) {
    if crate::rrraw::state::boot_mode() && !RAW_GIVE_BACK.swap(true, Relaxed) {
        tracing::warn!("Beer RR: {why}; the game's own reflections are taken back at a frame reset, asked for now");
    }
}

/// Reports how a dispatch ended to the raw chain on every way out of it.
struct RawExit {
    owed: bool,
    boot: Option<crate::rrraw::state::BootFrame>,
    report: fn(Option<bool>) -> bool,
}

impl RawExit {
    fn new(owed: bool, report: fn(Option<bool>) -> bool) -> Self {
        Self { owed, report, boot: None }
    }

    fn report(&mut self, reconstructed: Option<bool>) -> bool {
        self.owed = false;
        (self.report)(reconstructed)
    }
}

impl Drop for RawExit {
    fn drop(&mut self) {
        if let Some(frame) = self.boot.take() {
            crate::rrraw::state::boot_evaluated(frame, false, false, false);
            note_raw_upscaled(false);
        }
        if self.owed {
            (self.report)(None);
        }
    }
}

type RrCameraMatrices = [[[f32; 4]; 4]; 2];

fn gpu_camera_matrices(
    cam: crate::rrhit::GpuCamera,
    render: [u32; 2],
    planes: [f32; 2],
    fov: f32,
    depth_inverted: bool,
) -> Option<RrCameraMatrices> {
    if planes.iter().any(|p| p.is_nan()) || render[0] == 0 || render[1] == 0 {
        return None;
    }
    let near = f64::from(planes[0].min(planes[1]));
    let far = f64::from(planes[0].max(planes[1]));
    let aspect = if cam.scale[0] > 0.0 && cam.scale[1] > 0.0 {
        f64::from(cam.scale[1] / cam.scale[0])
    } else {
        f64::from(render[0]) / f64::from(render[1])
    };
    let (to_clip, _, _) = crate::dlssfg::perspective_lh(near, far, f64::from(fov), aspect, depth_inverted)?;
    Some([cam.world_to_view_lh, to_clip.map(|row| row.map(|v| v as f32))])
}

fn note_raw_camera_origin(camera: &crate::rrraw::hit::Camera, hint: impl FnOnce() -> Option<[[f32; 4]; 4]>) {
    static REPORTED: AtomicBool = AtomicBool::new(false);
    static PREVIOUS_POSITION: Mutex<Option<[f32; 3]>> = Mutex::new(None);
    if REPORTED.load(Relaxed) {
        return;
    }
    let previous = PREVIOUS_POSITION.lock().unwrap_or_else(|e| e.into_inner()).replace(camera.position);
    if previous.is_some_and(|prior| camera.position.iter().zip(prior).any(|(at, prior)| (at - prior).abs() > 0.01))
        && let Some(hint) = hint()
        && let Some(origin) = crate::rrraw::guides::surfaces::eye_origin_from_hint(camera, &hint)
        && !REPORTED.swap(true, Relaxed)
    {
        tracing::info!("CMAC_RR_RAW_CAMERA_ORIGIN origin={origin:?}");
    }
}

/// Converts the trace pose through the same handedness and translation path as the
/// stock resolve camera. The trace decoder has already converted the title's origin offset.
pub(crate) fn raw_trace_camera_matrices(
    camera: crate::rrraw::hit::Camera,
    render: [u32; 2],
    planes: [f32; 2],
    fov: f32,
    depth_inverted: bool,
) -> Option<RrCameraMatrices> {
    if (camera.projection[3][2] > 0.0) != depth_inverted {
        return None;
    }
    let scale = [camera.projection[0][0], camera.projection[1][1]];
    let camera = crate::rrhit::GpuCamera::from_rh_pose(camera.world_to_view, camera.position, scale)?;
    gpu_camera_matrices(camera, render, planes, fov, depth_inverted)
}

/// DLSS or FSR answers in place of the title's own upscaler (for the
/// detour of its pick): the layer answers the title's FidelityFX path.
pub fn answers() -> bool {
    wanted() && NOT_USED.get().is_none() && upscaler_of(taken()) != OWN
}

/// The render size on the path DLSS or FSR answers for an output of `width` x
/// `height`: the scale taken of it ([`scaled_size`]).
pub fn render_size(width: i32, height: i32) -> (i32, i32) {
    let asked = f64::from(f32::from_bits(taken() as u32));
    // From LarpCity (larpcity/larp, GPL-3.0-or-later) #6127 (Jeff Mitchell, b6326a02c): a render
    // size past 4096 pixels a side leaves the title's tiled lighting unlit past that line, so the
    // scale is held to keep both sides within 256 tiles (only outputs whose render side would pass
    // 4096 change). `CMAC_RENDER_LIT_CAP=0` (ours) renders the size asked, as before (2026-12-12).
    let scale = if lit_cap() { lit_scale(width, height, asked) } else { asked };
    let size = scaled_size(width, height, scale);
    if scale < asked {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::info!(
                asked,
                scale,
                output = format_args!("{width}x{height}"),
                render = format_args!("{}x{}", size.0, size.1),
                "upscaler: the render size is held to 4096 pixels a side, the most the title's tiled lighting reaches \
                 (said once)"
            );
        }
    }
    size
}

/// `CMAC_RENDER_LIT_CAP` (ours, 2026-12-12, with LarpCity #6127): on unless set to an off word,
/// read once.
fn lit_cap() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CMAC_RENDER_LIT_CAP").is_none() || cmac_core::switch::on("CMAC_RENDER_LIT_CAP"))
}

/// `scale`, or the largest one that keeps both sides of the render size
/// within [`MAX_TILES`]: one scale for the two, so the picture keeps its
/// shape.
fn lit_scale(width: i32, height: i32, scale: f64) -> f64 {
    let longest = f64::from(width.max(height).max(1));
    scale.min(f64::from(MAX_TILES * GRID) / longest)
}

/// Each side `scale` of the output's, to the nearest line of the title's
/// grid ([`GRID`]) that is not past the output's.
fn scaled_size(width: i32, height: i32, scale: f64) -> (i32, i32) {
    let side = |output: i32| {
        let lines = (f64::from(output) * scale / f64::from(GRID) + 0.5).floor() as i32;
        lines.min(output / GRID).max(1) * GRID
    };
    (side(width), side(height))
}

// FidelityFX API constants (`ffx_api.h`, `ffx_upscale.h`).
const FFX_OK: u32 = 0;
const FFX_ERROR: u32 = 1;
const FFX_UNKNOWN_DESCTYPE: u32 = 2;
const FFX_PARAMETER: u32 = 6;
const CREATE_UPSCALE: u64 = 0x0001_0000;
const DISPATCH_UPSCALE: u64 = 0x0001_0001;
const QUERY_PHASE_COUNT: u64 = 0x0001_0004;
const QUERY_JITTER_OFFSET: u64 = 0x0001_0005;
const QUERY_GPU_MEMORY: u64 = 0x0001_0008;
/// `FFX_UPSCALE_ENABLE_*` create flags.
const FFX_HDR: u32 = 1 << 0;
const FFX_DISPLAY_RESOLUTION_MV: u32 = 1 << 1;
const FFX_MV_JITTERED: u32 = 1 << 2;
pub(crate) const FFX_DEPTH_INVERTED: u32 = 1 << 3;
const FFX_AUTO_EXPOSURE: u32 = 1 << 5;

// NGX constants (`nvsdk_ngx_defs.h`).
const NGX_VERSION_API: u32 = 0x15;
const NGX_ENGINE_CUSTOM: i32 = 0;
const NGX_FEATURE_SUPER_SAMPLING: i32 = 1;
/// `NVSDK_NGX_Feature_SuperSamplingDenoising`: Ray Reconstruction (`crate::rr`).
const NGX_FEATURE_SUPER_SAMPLING_DENOISING: i32 = 13;
const DLSS_IS_HDR: i32 = 1 << 0;
const DLSS_MV_LOW_RES: i32 = 1 << 1;
const DLSS_MV_JITTERED: i32 = 1 << 2;
const DLSS_DEPTH_INVERTED: i32 = 1 << 3;
const DLSS_AUTO_EXPOSURE: i32 = 1 << 6;
/// `NVSDK_NGX_DLSS_Hint_Render_Preset_M`: the preset requested by default.
const PRESET_M: u32 = 13;

/// `NVSDK_NGX_SUCCEED`.
pub(crate) fn succeeded(result: u32) -> bool {
    result & 0xFFF0_0000 != 0xBAD0_0000
}

/// What NGX's header says of a failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ResultName {
    /// The header's name for it, without the `NVSDK_NGX_Result_` or
    /// `NVSDK_NGX_Result_FAIL_` before it.
    pub name: &'static str,
    /// The header's comment on it, in short.
    pub meaning: &'static str,
}

/// The name and meaning NGX's header gives a failure (`NVSDK_NGX_Result`).
/// None: a success, or a failure the header has no name for.
///
/// From `include/nvsdk_ngx_defs.h` of NVIDIA/DLSS (commit 9981c63), lines
/// 96 to 178; each arm names the line of its value.
pub(crate) fn result_name(result: u32) -> Option<ResultName> {
    let (name, meaning) = match result {
        // Line 102.
        0xBAD0_0000 => ("Fail", "a failure of no named kind"),
        // Line 106.
        0xBAD0_0001 => (
            "FeatureNotSupported",
            "not supported by this system, card or graphics API",
        ),
        // Line 113.
        0xBAD0_0002 => (
            "PlatformError",
            "an error in the graphics API, the operating system or a library NGX uses, such as NvAPI",
        ),
        // Line 118.
        0xBAD0_0003 => (
            "FeatureAlreadyExists",
            "a feature with the same parameters exists already",
        ),
        // Line 121.
        0xBAD0_0004 => ("FeatureNotFound", "no feature of this handle was found"),
        // Line 125.
        0xBAD0_0005 => (
            "InvalidParameter",
            "a parameter had the wrong value or type, or a required one was missing",
        ),
        // Line 130.
        0xBAD0_0006 => (
            "ScratchBufferTooSmall",
            "a scratch buffer was needed, and none or too small a one was given",
        ),
        // Line 134.
        0xBAD0_0007 => ("NotInitialized", "NGX was not initialised"),
        // Line 138.
        0xBAD0_0008 => (
            "UnsupportedInputFormat",
            "an input buffer has a format that is not supported",
        ),
        // Line 143.
        0xBAD0_0009 => (
            "RWFlagMissing",
            "an output buffer does not allow unordered access",
        ),
        // Line 146.
        0xBAD0_000A => ("MissingInput", "a required input was not given"),
        // Line 150.
        0xBAD0_000B => (
            "UnableToInitializeFeature",
            "the feature could not be initialised, likely because its library was not found",
        ),
        // Line 154.
        0xBAD0_000C => ("OutOfDate", "a newer driver or feature library is needed"),
        // Line 158.
        0xBAD0_000D => ("OutOfGPUMemory", "not enough GPU memory"),
        // Line 161.
        0xBAD0_000E => (
            "UnsupportedFormat",
            "a buffer has a format that is not supported",
        ),
        // Line 165.
        0xBAD0_000F => (
            "UnableToWriteToAppDataPath",
            "NGX has no permission to write to its data folder",
        ),
        // Line 169.
        0xBAD0_0010 => (
            "UnsupportedParameter",
            "a parameter or its value is not supported by this version",
        ),
        // Line 173.
        0xBAD0_0011 => (
            "Denied",
            "NVIDIA has restricted the feature for this application",
        ),
        // Line 177.
        0xBAD0_0012 => (
            "NotImplemented",
            "not implemented in this version of NGX, the driver or the feature library",
        ),
        _ => return None,
    };
    Some(ResultName { name, meaning })
}

/// A result code as a message shows it: the number, and where the header
/// names it ([`result_name`]) the name and meaning, as in
/// `0xbad00005 (InvalidParameter: a parameter had the wrong value ...)`.
pub(crate) fn result_text(result: u32) -> String {
    match result_name(result) {
        Some(ResultName { name, meaning }) => format!("{result:#x} ({name}: {meaning})"),
        None => format!("{result:#x}"),
    }
}

/// A feature's `FeatureInitResult` capability parameter as a message shows
/// it: a result code ([`result_text`]) NGX gives as a signed integer, or
/// that NGX gave none.
pub(crate) fn init_result_text(init_result: Option<i32>) -> String {
    init_result.map_or("not given".to_owned(), |result| result_text(result as u32))
}

#[cfg(test)]
mod result_tests {
    use super::{init_result_text, result_name, result_text, succeeded};

    /// Every failure of the header's `NVSDK_NGX_Result`, in its order.
    const NAMES: [(u32, &str); 19] = [
        (0xBAD0_0000, "Fail"),
        (0xBAD0_0001, "FeatureNotSupported"),
        (0xBAD0_0002, "PlatformError"),
        (0xBAD0_0003, "FeatureAlreadyExists"),
        (0xBAD0_0004, "FeatureNotFound"),
        (0xBAD0_0005, "InvalidParameter"),
        (0xBAD0_0006, "ScratchBufferTooSmall"),
        (0xBAD0_0007, "NotInitialized"),
        (0xBAD0_0008, "UnsupportedInputFormat"),
        (0xBAD0_0009, "RWFlagMissing"),
        (0xBAD0_000A, "MissingInput"),
        (0xBAD0_000B, "UnableToInitializeFeature"),
        (0xBAD0_000C, "OutOfDate"),
        (0xBAD0_000D, "OutOfGPUMemory"),
        (0xBAD0_000E, "UnsupportedFormat"),
        (0xBAD0_000F, "UnableToWriteToAppDataPath"),
        (0xBAD0_0010, "UnsupportedParameter"),
        (0xBAD0_0011, "Denied"),
        (0xBAD0_0012, "NotImplemented"),
    ];

    #[test]
    fn every_failure_of_the_header_has_its_name() {
        for (at, (result, name)) in NAMES.into_iter().enumerate() {
            assert_eq!(result, 0xBAD0_0000 + at as u32, "{name}");
            assert!(!succeeded(result), "{name}");
            assert_eq!(
                result_name(result).map(|named| named.name),
                Some(name),
                "{result:#x}"
            );
        }
    }

    #[test]
    fn every_name_has_a_meaning_of_its_own() {
        let meanings: std::collections::BTreeSet<&str> = NAMES
            .iter()
            .filter_map(|&(result, _)| result_name(result))
            .map(|named| named.meaning)
            .collect();
        assert_eq!(meanings.len(), NAMES.len(), "{meanings:?}");
        assert!(meanings.iter().all(|meaning| !meaning.is_empty()));
    }

    #[test]
    fn a_result_the_header_names_is_shown_with_its_name_and_meaning() {
        assert_eq!(
            result_text(0xBAD0_0005),
            "0xbad00005 (InvalidParameter: a parameter had the wrong value or type, or a required one was missing)"
        );
        assert_eq!(
            result_text(0xBAD0_0000),
            "0xbad00000 (Fail: a failure of no named kind)"
        );
        assert!(result_text(0xBAD0_0012).starts_with("0xbad00012 (NotImplemented: "));
    }

    #[test]
    fn a_result_the_header_does_not_name_is_shown_as_its_number() {
        // One past the header's last, a success and a number of another library's.
        for (result, shown) in [
            (0xBAD0_0013, "0xbad00013"),
            (1, "0x1"),
            (0x8007_000E, "0x8007000e"),
        ] {
            assert_eq!(result_name(result), None, "{shown}");
            assert_eq!(result_text(result), shown);
        }
    }

    #[test]
    fn a_feature_init_result_is_shown_as_the_result_code_it_is() {
        // 0xBAD0000B as NGX gives it, in a signed integer.
        let shown = init_result_text(Some(0xBAD0_000B_u32 as i32));
        assert!(
            shown.starts_with("0xbad0000b (UnableToInitializeFeature: "),
            "{shown}"
        );
        assert_eq!(init_result_text(Some(1)), "0x1");
        assert_eq!(init_result_text(None), "not given");
    }
}

// The core's exports (`nvsdk_ngx.h`; `__cdecl`, the Win64 convention).
type InitProjectId = unsafe extern "C" fn(
    project: *const u8,
    engine: i32,
    engine_version: *const u8,
    data_path: *const u16,
    device: *mut c_void,
    version: u32,
    info: *const CommonInfo,
) -> u32;
pub(crate) type GetParams = unsafe extern "C" fn(out: *mut *mut Params) -> u32;
pub(crate) type DestroyParams = unsafe extern "C" fn(params: *mut Params) -> u32;
pub(crate) type CreateFeature =
    unsafe extern "C" fn(list: *mut c_void, feature: i32, params: *mut Params, handle: *mut *mut c_void) -> u32;
pub(crate) type EvaluateFeature =
    unsafe extern "C" fn(list: *mut c_void, handle: *const c_void, params: *const Params, progress: *const c_void) -> u32;
pub(crate) type ReleaseFeature = unsafe extern "C" fn(handle: *mut c_void) -> u32;
type LogCallback = unsafe extern "C" fn(message: *const u8, level: u32, feature: i32);

/// `NVSDK_NGX_FeatureCommonInfo`.
#[repr(C)]
struct CommonInfo {
    paths: *const *const u16,
    path_count: u32,
    internal: *mut c_void,
    log: Option<LogCallback>,
    log_level: u32,
    other_sinks_off: bool,
}

/// `NVSDK_NGX_Parameter`: a C++ object, its virtual function table first.
#[repr(C)]
pub(crate) struct Params {
    vtable: *const usize,
}

/// Where each `Set` and `Get` overload of `NVSDK_NGX_Parameter` is in its
/// table. Declared: `Set` for u64, f32, f64, u32, i32, D3D11, D3D12,
/// pointer, the same eight `Get`, then `Reset`. MSVC places the overloads
/// of one name in reverse order of declaration; which layout the core has
/// is found at start ([`probe`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Layout {
    set_u32: usize,
    set_i32: usize,
    set_f32: usize,
    set_d3d12: usize,
    set_pointer: usize,
    get_u32: usize,
    get_i32: usize,
    get_f32: usize,
    name: &'static str,
}

const LAYOUTS: [Layout; 2] = [
    Layout {
        set_u32: 4,
        set_i32: 3,
        set_f32: 6,
        set_d3d12: 1,
        set_pointer: 0,
        get_u32: 12,
        get_i32: 11,
        get_f32: 14,
        name: "overloads in reverse order",
    },
    Layout {
        set_u32: 3,
        set_i32: 4,
        set_f32: 1,
        set_d3d12: 6,
        set_pointer: 7,
        get_u32: 11,
        get_i32: 12,
        get_f32: 9,
        name: "overloads in declared order",
    },
];

/// A parameter map of NGX's and the layout of its table.
#[derive(Clone, Copy)]
pub(crate) struct Map {
    pub(crate) params: *mut Params,
    pub(crate) layout: Layout,
}

impl Map {
    fn slot(&self, index: usize) -> usize {
        // SAFETY: a live map from the core; its table has 17 entries and
        // every index here is below that.
        unsafe { (*self.params).vtable.add(index).read() }
    }

    pub(crate) fn set_u32(&self, name: &std::ffi::CStr, value: u32) {
        // SAFETY: the table's entry for this overload ([`Layout`]).
        let f: unsafe extern "C" fn(*mut Params, *const u8, u32) =
            unsafe { std::mem::transmute(self.slot(self.layout.set_u32)) };
        // SAFETY: a live map and a terminated name.
        unsafe { f(self.params, name.as_ptr().cast(), value) };
    }

    pub(crate) fn set_i32(&self, name: &std::ffi::CStr, value: i32) {
        // SAFETY: as `set_u32`.
        let f: unsafe extern "C" fn(*mut Params, *const u8, i32) =
            unsafe { std::mem::transmute(self.slot(self.layout.set_i32)) };
        // SAFETY: as `set_u32`.
        unsafe { f(self.params, name.as_ptr().cast(), value) };
    }

    pub(crate) fn set_f32(&self, name: &std::ffi::CStr, value: f32) {
        // SAFETY: as `set_u32`.
        let f: unsafe extern "C" fn(*mut Params, *const u8, f32) =
            unsafe { std::mem::transmute(self.slot(self.layout.set_f32)) };
        // SAFETY: as `set_u32`.
        unsafe { f(self.params, name.as_ptr().cast(), value) };
    }

    pub(crate) fn set_resource(&self, name: &std::ffi::CStr, value: *mut c_void) {
        // SAFETY: as `set_u32`.
        let f: unsafe extern "C" fn(*mut Params, *const u8, *mut c_void) =
            unsafe { std::mem::transmute(self.slot(self.layout.set_d3d12)) };
        // SAFETY: as `set_u32`; NGX holds no reference to the resource.
        unsafe { f(self.params, name.as_ptr().cast(), value) };
    }

    /// A pointer the feature reads at its evaluation (a matrix): it must stay
    /// valid until then.
    pub(crate) fn set_pointer(&self, name: &std::ffi::CStr, value: *const c_void) {
        // SAFETY: as `set_u32`.
        let f: unsafe extern "C" fn(*mut Params, *const u8, *const c_void) =
            unsafe { std::mem::transmute(self.slot(self.layout.set_pointer)) };
        // SAFETY: as `set_u32`.
        unsafe { f(self.params, name.as_ptr().cast(), value) };
    }

    /// A `Get` overload into eight bytes (wider than any of the kinds read).
    fn get(&self, index: usize, name: &std::ffi::CStr) -> Option<u64> {
        let mut out = 0u64;
        // SAFETY: the table's entry; every overload takes a pointer to at
        // most eight bytes.
        let f: unsafe extern "C" fn(*const Params, *const u8, *mut u64) -> u32 =
            unsafe { std::mem::transmute(self.slot(index)) };
        // SAFETY: a live map, a terminated name and eight writable bytes.
        let result = unsafe { f(self.params, name.as_ptr().cast(), &mut out) };
        succeeded(result).then_some(out)
    }

    pub(crate) fn get_i32(&self, name: &std::ffi::CStr) -> Option<i32> {
        self.get(self.layout.get_i32, name).map(|v| v as u32 as i32)
    }

    pub(crate) fn get_u32(&self, name: &std::ffi::CStr) -> Option<u32> {
        self.get(self.layout.get_u32, name).map(|v| v as u32)
    }
}

/// The core's functions and what init gave.
pub(crate) struct Ngx {
    pub(crate) capability: GetParams,
    pub(crate) allocate: GetParams,
    pub(crate) destroy: DestroyParams,
    pub(crate) create: CreateFeature,
    pub(crate) evaluate: EvaluateFeature,
    pub(crate) release: ReleaseFeature,
    pub(crate) layout: Layout,
    preset: u32,
    negate_jitter: bool,
    /// The model folder and the other folders NGX searches, kept apart
    /// ([`crate::dlss::nr`] checks every copy of its runtime in them; from
    /// vodka 0.7.7, skuza-oss/vodka, GPL-3.0-or-later; 2026-12-19).
    pub(crate) model_dir: Option<String>,
    pub(crate) extra_dirs: Vec<String>,
    /// NGX has Ray Reconstruction and its runtime is on the search path
    /// (`crate::rr`; vodka 0.8.1, 2026-12-19).
    rr_available: bool,
}

// SAFETY: function pointers into the core, and plain values.
unsafe impl Send for Ngx {}
// SAFETY: as above; calls into NGX go under [`LOCK`].
unsafe impl Sync for Ngx {}

static NGX: OnceLock<Ngx> = OnceLock::new();

/// NGX, once [`prepare`] made it ready.
pub(crate) fn ngx() -> Option<&'static Ngx> {
    NGX.get()
}

/// Whether DLSS Ray Reconstruction can be made (`crate::rr`; vodka 0.8.1,
/// skuza-oss/vodka, GPL-3.0-or-later, 2026-12-19).
pub fn rr_available() -> bool {
    NGX.get().is_some_and(|ngx| ngx.rr_available)
}

/// The NVIDIA driver's version as NVAPI gives it (61692 is 616.92), where
/// NVAPI answers. `NvAPI_SYS_GetDriverAndBranchVersion` (nvapi_interface.h).
/// Here since vodka `07f9db8` (skuza-oss/vodka, GPL-3.0-or-later), for DLSS 5
/// ([`nr`]) and Ray Reconstruction's preset ([`crate::rr::preset`]) both; it
/// was DLSS 5's own (2026-12-22).
pub(crate) fn driver_version() -> Option<u32> {
    let query = crate::reflex::interface().ok()?;
    // SAFETY: NvAPI's initialized query interface, no reference taken.
    let ptr = unsafe { query(0x2926_AAAD) };
    if ptr.is_null() {
        return None;
    }
    let mut version = 0;
    let mut branch = [0u8; 64];
    // SAFETY: NvU32* and NvAPI_ShortString outputs of this query.
    let get: unsafe extern "C" fn(*mut u32, *mut u8) -> i32 = unsafe { std::mem::transmute(ptr) };
    // SAFETY: both outputs have the sizes declared by NVAPI.
    let status = unsafe { get(&mut version, branch.as_mut_ptr()) };
    (status == 0 && version != 0).then_some(version)
}

/// Whether Ray Reconstruction's runtime is where NGX looks: already loaded,
/// or in the model folder, a folder searched after it (`CMAC_RR_PATH`, Ready
/// Check's component) or beside the program (vodka 0.8.1 `rr_runtime_present`).
fn rr_runtime_present(model: Option<&str>, extra: &[String]) -> bool {
    const DLL: &str = "nvngx_dlssd.dll";
    let name = wide(DLL);
    // SAFETY: the module name is terminated; this lookup leaves NGX in charge of loading it.
    let loaded = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(name.as_ptr()) };
    !loaded.is_null()
        || model.into_iter().chain(extra.iter().map(String::as_str)).any(|dir| std::path::Path::new(dir).join(DLL).is_file())
        || std::env::current_exe().ok().is_some_and(|exe| exe.with_file_name(DLL).is_file())
        // The DLSS INT8 runtime (RTX 20 and 30, `crate::streamline::load_dlss_int8`) answers
        // Ray Reconstruction with its own copy, `dlssg_sm86\rr\` (its `[RayReconstruction]` mode).
        || (crate::streamline::dlss_int8_wanted()
            && crate::streamline::dlss_int8_dir().is_some_and(|d| d.join("dlssg_sm86").join("rr").join(DLL).is_file()))
}

/// NGX's calls are not thread-safe: every one goes under this.
static LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn lock() -> std::sync::MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// A UTF-16 string, terminated.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// The folders the registry names for NGX's core, in the order NVIDIA's
/// own loader reads them (`nvsdk_ngx_loader.h`): the driver's keys (a
/// driver installed into the driver store), then the older location, which
/// is the one Wine and Proton set. The loader's first source, a query of
/// the adapter for the same path, is not made.
fn core_folders() -> Vec<String> {
    [
        (r"SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\NGXCore", "NGXPath"),
        (r"SYSTEM\CurrentControlSet\Services\nvlddmkm\NGXCore", "NGXPath"),
        (r"SOFTWARE\NVIDIA Corporation\Global\NGXCore", "FullPath"),
    ]
    .into_iter()
    .filter_map(|(key, value)| registry_text(key, value))
    .collect()
}

/// A text value under `HKEY_LOCAL_MACHINE`.
fn registry_text(key: &str, value: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let key = wide(key);
    let value = wide(value);
    let mut buffer = vec![0u16; 1024];
    let mut bytes = (buffer.len() * 2) as u32;
    // SAFETY: terminated strings and a buffer of `bytes` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != 0 {
        return None;
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..len]))
}

/// Loads NGX's core: from the registry's folders, else by name.
fn load_core() -> Result<(usize, String), String> {
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;
    let mut tried = Vec::new();
    let named = core_folders().into_iter().map(|folder| format!(r"{}\_nvngx.dll", folder.trim_end_matches('\\')));
    for path in named.chain(["_nvngx.dll".to_owned(), "nvngx.dll".to_owned()]) {
        let w = wide(&path);
        // SAFETY: a terminated path.
        let module = unsafe { LoadLibraryW(w.as_ptr()) };
        if !module.is_null() {
            return Ok((module as usize, path));
        }
        tried.push(path);
    }
    Err(format!("no NGX core ({})", tried.join(", ")))
}

fn export(module: usize, name: &std::ffi::CStr) -> Result<usize, String> {
    use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
    // SAFETY: a loaded module and a terminated name.
    match unsafe { GetProcAddress(module as _, name.as_ptr().cast()) } {
        Some(f) => Ok(f as usize),
        None => Err(format!("the NGX core has no {}", name.to_string_lossy())),
    }
}

/// The model folder (`CMAC_DLSS_PATH`), or `dlss\` beside `cmac.exe` if present:
/// NGX looks for its models there after the program's own folder.
pub(crate) fn model_folder() -> Option<String> {
    folder_of(std::env::var("CMAC_DLSS_PATH").ok()).or_else(|| {
        std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|d| d.join("dlss")))
            .filter(|d| d.is_dir())
            .map(|d| d.display().to_string())
    })
}

/// The folders NGX searches after the program's own: the model's folder, then
/// the others. The model's is `CMAC_DLSS_PATH` (or `dlss\` beside `cmac.exe`).
/// The others are DLSS 5 neural rendering's signed runtime (`CMAC_NR_PATH`),
/// Reflex 2 Frame Warp's `nvngx_latewarp.dll` where it is not in the model's
/// folder, and DLSS Ray Reconstruction's `nvngx_dlssd.dll` (`CMAC_RR_PATH`;
/// vodka 0.8.1, skuza-oss/vodka, GPL-3.0-or-later).
///
/// All three are named whenever installed, whether or not the add-on is on
/// at start: each can be turned on in F1 mid-game (2026-12-19). Vodka looks
/// for Frame Warp's only with it on.
///
/// NGX is one per process and keeps the folders of its first init. With
/// Streamline frame generation (`CMAC_FG_BACKEND=streamline`), Streamline
/// starts NGX first, from `slInit`'s plugin folders, so `crate::slfg` must pass
/// these too. Without them, NGX never finds `nvngx_dlssd.dll` or
/// `nvngx_dlssnr.dll`. It then reports Ray Reconstruction unavailable and
/// offers no DLSS 5 (the owner's 2.1 run, 2026-12-19).
pub(crate) fn search_folders() -> (Option<String>, Vec<String>) {
    let model = model_folder();
    let extra = extra_folders(
        model.as_deref(),
        [
            folder_of(std::env::var("CMAC_NR_PATH").ok()),
            crate::framewarp::latewarp_search_dir(),
            folder_of(std::env::var("CMAC_RR_PATH").ok()),
        ],
    );
    (model, extra)
}

/// The folders NGX searches besides the model's: each named once, none the
/// model's own (vodka 0.7.7's list, 2026-12-19).
fn extra_folders<const N: usize>(model: Option<&str>, named: [Option<String>; N]) -> Vec<String> {
    let mut extra: Vec<String> = Vec::new();
    for folder in named.into_iter().flatten() {
        let t = folder.trim();
        if !t.is_empty() && !model.into_iter().chain(extra.iter().map(String::as_str)).any(|d| d.eq_ignore_ascii_case(t)) {
            extra.push(t.to_owned());
        }
    }
    extra
}

#[cfg(test)]
#[test]
fn extra_folders_skip_the_model_folder_and_repeats() {
    let got = extra_folders(Some(r"C:\m"), [Some(r"c:\M".into()), Some(r"C:\nr".into()), Some(r"C:\NR".into()), None, Some(" ".into())]);
    assert_eq!(got, vec![r"C:\nr".to_owned()]);
}

/// The folder a variable of the value `value` names, without the spaces
/// and quotes cmd keeps (`set CMAC_DLSS_PATH="D:\My Games\dlss"`): none where
/// it is not set or nothing is left.
fn folder_of(value: Option<String>) -> Option<String> {
    value
        .and_then(|v| cmac_core::config::env_path_value(std::ffi::OsStr::new(&v)))
        .map(|p| p.display().to_string())
}

#[cfg(test)]
#[test]
fn a_variable_that_is_unset_empty_or_blank_names_no_folder() {
    for value in [None, Some(""), Some("  "), Some("\t")] {
        assert_eq!(folder_of(value.map(str::to_owned)), None, "{value:?}");
    }
    let named = Some(r"C:\Cmac\bin\dlss".to_owned());
    assert_eq!(folder_of(named.clone()), named);
    for value in [r#""C:\Cmac\bin\dlss""#, r"C:\Cmac\bin\dlss ", r#" "C:\Cmac\bin\dlss" "#] {
        assert_eq!(folder_of(Some(value.to_owned())), named, "{value:?}");
    }
    assert_eq!(folder_of(Some(r#""""#.to_owned())), None);
}

/// NGX's own log lines (`CMAC_DLSS_LOG=1`).
unsafe extern "C" fn ngx_log(message: *const u8, _level: u32, _feature: i32) {
    if message.is_null() {
        return;
    }
    // SAFETY: NGX passes a terminated string, valid for the call.
    let text = unsafe { std::ffi::CStr::from_ptr(message.cast()) };
    // This callback is registered only when CMAC_DLSS_LOG=1. Keep it at INFO
    // so an opt-in NGX capture is available in ordinary release builds too;
    // the release logging cap intentionally filters DEBUG events.
    tracing::info!(
        "NGX: the library says: {}",
        text.to_string_lossy().trim_end()
    );
}

/// Which layout the core's parameter maps have: an integer and a float set
/// and read back on a map of its own. None if neither layout reads them.
fn probe(allocate: GetParams, destroy: DestroyParams) -> Option<Layout> {
    for layout in LAYOUTS {
        let mut params = std::ptr::null_mut();
        // SAFETY: the core's export; it writes the map's pointer.
        if !succeeded(unsafe { allocate(&mut params) }) || params.is_null() {
            return None;
        }
        let map = Map { params, layout };
        map.set_u32(c"cmac.probe.u32", 0x1234_5678);
        map.set_f32(c"cmac.probe.f32", 2.5);
        let whole = map.get_u32(c"cmac.probe.u32") == Some(0x1234_5678)
            && map.get(layout.get_f32, c"cmac.probe.f32").map(|v| v as u32) == Some(2.5f32.to_bits());
        // SAFETY: a map from `allocate`.
        unsafe { destroy(params) };
        if whole {
            return Some(layout);
        }
    }
    None
}

/// The preset asked (`CMAC_DLSS_PRESET`: a letter or the number), else one by
/// the mode and the card ([`autopreset`]), else M.
/// Read once, at NGX's start: a value it does not know is said once.
fn preset() -> u32 {
    let value = std::env::var("CMAC_DLSS_PRESET").ok();
    // (Unset or `auto`: each feature's own by its mode and the card, `autopreset::for_feature`; 2026-12-22.)
    if autopreset::asks(value.as_deref()) {
        return PRESET_M;
    }
    parse_preset(value.as_deref()).unwrap_or_else(|v| {
        tracing::warn!(
            "CMAC_DLSS_PRESET=\"{v}\" is no preset NGX has (A to O, or 0 to 15): preset M is asked"
        );
        PRESET_M
    })
}

/// `CMAC_DLSS_PRESET`'s value as NGX's preset number: `A`..`O` are 1..15,
/// and a number is taken as it is if NGX has it (0, its default, to 15).
/// Unset or blank is M; anything else is the trimmed value, refused.
fn parse_preset(value: Option<&str>) -> Result<u32, &str> {
    let v = value.unwrap_or("").trim();
    if v.is_empty() {
        return Ok(PRESET_M);
    }
    match v.parse::<u32>() {
        Ok(n @ 0..=15) => Ok(n),
        Ok(_) => Err(v),
        Err(_) => match v.to_ascii_uppercase().as_bytes() {
            [c @ b'A'..=b'O'] => Ok(u32::from(c - b'A') + 1),
            _ => Err(v),
        },
    }
}

fn preset_name(preset: u32) -> String {
    match preset {
        1..=15 => char::from(b'A' + (preset - 1) as u8).to_string(),
        n => n.to_string(),
    }
}

/// Makes NGX ready on the host device, before the title runs: loads the
/// core, initialises it with a project identifier, asks whether DLSS is
/// there and checks the parameter maps' layout. Ok: the line to print;
/// Err: why DLSS is not used.
pub fn prepare() -> Result<String, String> {
    let _zone = cmac_tracy::zone!("upscaler: prepare");
    let host = crate::host::host().ok_or("no host D3D12 device")?;
    // The DLSS INT8 runtime for RTX 20 and 30 (`CMAC_DLSS_INT8`; vodka 0.7.7,
    // 2026-12-19): loaded before NGX starts, or not at all.
    crate::streamline::load_dlss_int8();
    let (module, core) = load_core()?;
    let init = export(module, c"NVSDK_NGX_D3D12_Init_ProjectID")?;
    let get_capability = export(module, c"NVSDK_NGX_D3D12_GetCapabilityParameters")?;
    let allocate = export(module, c"NVSDK_NGX_D3D12_AllocateParameters")?;
    let destroy = export(module, c"NVSDK_NGX_D3D12_DestroyParameters")?;
    let create = export(module, c"NVSDK_NGX_D3D12_CreateFeature")?;
    let evaluate = export(module, c"NVSDK_NGX_D3D12_EvaluateFeature")?;
    let release = export(module, c"NVSDK_NGX_D3D12_ReleaseFeature")?;
    // SAFETY: the core's exports, of these signatures (`nvsdk_ngx.h`).
    let (init, get_capability, allocate, destroy, create, evaluate, release): (
        InitProjectId,
        GetParams,
        GetParams,
        DestroyParams,
        CreateFeature,
        EvaluateFeature,
        ReleaseFeature,
    ) = unsafe {
        (
            std::mem::transmute::<usize, InitProjectId>(init),
            std::mem::transmute::<usize, GetParams>(get_capability),
            std::mem::transmute::<usize, GetParams>(allocate),
            std::mem::transmute::<usize, DestroyParams>(destroy),
            std::mem::transmute::<usize, CreateFeature>(create),
            std::mem::transmute::<usize, EvaluateFeature>(evaluate),
            std::mem::transmute::<usize, ReleaseFeature>(release),
        )
    };
    let (model, extra_dirs) = search_folders();
    // Kept for the run: NGX may look in these folders after init returns.
    let paths: &'static [*const u16] = Box::leak(
        model
            .iter()
            .chain(&extra_dirs)
            .map(|p| Box::leak(wide(p).into_boxed_slice()).as_ptr())
            .collect::<Vec<_>>()
            .into_boxed_slice(),
    );
    let log = std::env::var_os("CMAC_DLSS_LOG").is_some_and(|v| v == "1");
    let info: &'static CommonInfo = Box::leak(Box::new(CommonInfo {
        paths: if paths.is_empty() { std::ptr::null() } else { paths.as_ptr() },
        path_count: paths.len() as u32,
        internal: std::ptr::null_mut(),
        log: log.then_some(ngx_log as LogCallback),
        log_level: u32::from(log),
        other_sinks_off: false,
    }));
    // NGX writes its own files (logs) under this folder.
    let data = wide(&std::env::temp_dir().to_string_lossy());
    // A project identifier of ours (GUID form), engine "custom".
    const PROJECT: &std::ffi::CStr = c"6e0c1f52-5b0a-4c1e-9d63-2f1a7c9b4d10";
    // SAFETY: the export, with terminated strings, the live host device and
    // an information block that outlives the call.
    let result = unsafe {
        init(
            PROJECT.as_ptr().cast(),
            NGX_ENGINE_CUSTOM,
            c"1.0".as_ptr().cast(),
            data.as_ptr(),
            host.device.as_raw(),
            NGX_VERSION_API,
            info,
        )
    };
    if !succeeded(result) {
        return Err(format!(
            "NGX init refused ({}; core {core})",
            result_text(result)
        ));
    }
    let layout = probe(allocate, destroy).ok_or("NGX's parameter maps have neither known layout")?;
    let mut caps = std::ptr::null_mut();
    // SAFETY: the export; it writes the map's pointer.
    let result = unsafe { get_capability(&mut caps) };
    if !succeeded(result) || caps.is_null() {
        return Err(format!(
            "NGX gave no capability parameters ({})",
            result_text(result)
        ));
    }
    let map = Map { params: caps, layout };
    let available = map.get_i32(c"SuperSampling.Available");
    let old_driver = map.get_i32(c"SuperSampling.NeedsUpdatedDriver");
    let init_result = map.get_i32(c"SuperSampling.FeatureInitResult");
    let rr_capable = map.get_i32(c"SuperSamplingDenoising.Available") == Some(1);
    let rr_available = rr_capable && rr_runtime_present(model.as_deref(), &extra_dirs);
    // SAFETY: a map from `get_capability`, which the caller destroys.
    unsafe { destroy(caps) };
    if old_driver.is_some_and(|v| v != 0) {
        return Err("DLSS needs a newer driver".to_owned());
    }
    if available != Some(1) {
        return Err(format!(
            "DLSS is not available (SuperSampling.Available {available:?}, FeatureInitResult {}; \
             model folder {})",
            init_result_text(init_result),
            model.as_deref().unwrap_or("none: CMAC_DLSS_PATH unset")
        ));
    }
    let preset = preset();
    let negate_jitter = parse_negate_jitter(std::env::var("CMAC_DLSS_JITTER").ok().as_deref());
    let _ = NGX.set(Ngx {
        capability: get_capability,
        allocate,
        destroy,
        create,
        evaluate,
        release,
        layout,
        preset,
        negate_jitter,
        model_dir: model.clone(),
        extra_dirs,
        rr_available,
    });
    Ok(format!(
        "NGX core {core}, model folder {}, preset {}, Ray Reconstruction {}, parameter maps with {}{}",
        model.as_deref().unwrap_or("none (the program's own)"),
        autopreset::start_name(preset),
        if rr_available { "available" } else if rr_capable { "without nvngx_dlssd.dll" } else { "unavailable" },
        layout.name,
        if negate_jitter { ", jitter negated (CMAC_DLSS_JITTER=negate)" } else { "" }
    ))
}

/// `CMAC_DLSS_JITTER=negate`, as [`cmac_core::switch::word`] reads it.
fn parse_negate_jitter(value: Option<&str>) -> bool {
    let value = value.map(std::ffi::OsStr::new);
    cmac_core::switch::word_in("CMAC_DLSS_JITTER", value, &["negate"]).is_some()
}

/// `CMAC_DLSS_REACTIVE`: the title's reactive mask handed to DLSS as its bias-current-colour mask. From vodka
/// (skuza-oss/vodka, GPL-3.0-or-later) accc12a (Antigravity), where it is always on; here on unless set off,
/// and off on an AMD card (round 3's pattern, `hwinfo::on_unless_amd`; DLSS runs on NVIDIA cards only, so it
/// changes nothing there). Read once (2026-12-11).
fn reactive_wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::hwinfo::on_unless_amd("CMAC_DLSS_REACTIVE"))
}

/// The title's mode pick went through the detour: `picked` is what the
/// title's function gave, `answered` what the title is told.
pub fn mode_picked(picked: u32, answered: u32) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if picked != answered && !SAID.swap(true, Relaxed) {
        tracing::debug!(picked, answered, "upscaler: the title's mode pick answered with FidelityFX in place of its own, run by DLSS or FSR");
    }
    FORCED.fetch_add(u64::from(picked != answered), Relaxed);
}

/// A DLSS feature and the parameter map it is evaluated with. Released
/// when the last share goes: the context's, and each host list's that
/// evaluated it ([`crate::host::HostList::hold`]), let go once it has run.
struct Feature {
    handle: usize,
    params: usize,
    history: History,
    /// Render and output size it was made for.
    render: [u32; 2],
    output: [u32; 2],
    /// Made to find the exposure itself (the context's flag, or a dispatch
    /// without an exposure texture).
    auto_exposure: bool,
    /// Ray Reconstruction (`crate::rr`) with roughness packed in the
    /// normals' alpha or apart; none for Super Resolution.
    packed: Option<bool>,
}

/// What a feature is made for and what a dispatch asks of one: the render
/// size (the feature's most, the dispatch's own), the output size, whether it
/// finds the exposure itself, and Ray Reconstruction's roughness packing.
type Shape = ([u32; 2], [u32; 2], bool, Option<bool>);

impl Feature {
    fn shape(&self) -> Shape {
        (self.render, self.output, self.auto_exposure, self.packed)
    }
}

/// Why a feature made for `held` cannot evaluate a dispatch asking `asked`:
/// the first of the tests it fails, none where it fits and is kept.
fn misfit(held: Shape, asked: Shape) -> Option<&'static str> {
    let ((made_render, made_output, made_auto, made_packed), (render, output, auto, packed)) = (held, asked);
    if made_output != output {
        Some("the output size changed")
    } else if render[0] > made_render[0] || render[1] > made_render[1] {
        Some("the render size is larger than it was made for")
    } else if auto && !made_auto {
        Some("the dispatch has no exposure and it was made with one")
    } else if made_packed != packed {
        Some("the roughness packing changed")
    } else {
        None
    }
}

/// Why a feature is made, for its line in the log (2026-12-22: Ray
/// Reconstruction's was seen made four times in a session and the log did
/// not say why; each followed the setting turned off and on again).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    /// The context's slot never held one.
    FirstUse,
    /// The slot's was let go, for this reason, and is asked again.
    Again(&'static str),
    /// The slot's does not fit ([`misfit`]) and is replaced.
    Misfit(&'static str),
    /// Super Resolution's, made with Ray Reconstruction's and before a dispatch needs it (`keep`).
    Standby,
}

impl Why {
    /// Why a dispatch asking `asked` makes a feature where the slot holds one
    /// made for `held` (none: an empty slot, `let_go` saying what emptied
    /// it). None where the held one is kept: nothing but its own misfit
    /// replaces a feature, whatever drew the frames between (a frame or two
    /// of DLSS SR for want of guides does not).
    fn of(held: Option<Shape>, asked: Shape, let_go: Option<&'static str>) -> Option<Why> {
        match (held, let_go) {
            (Some(held), _) => misfit(held, asked).map(Why::Misfit),
            (None, Some(reason)) => Some(Why::Again(reason)),
            (None, None) => Some(Why::FirstUse),
        }
    }
}

impl std::fmt::Display for Why {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Why::FirstUse => f.write_str("first use by this upscaler context"),
            Why::Again(reason) => write!(f, "made again: {reason} before"),
            Why::Misfit(test) => write!(f, "replaced: {test}"),
            Why::Standby => f.write_str("standby beside Ray Reconstruction's new feature"),
        }
    }
}

/// Only the dispatch following a successful evaluation can reproject from
/// this feature's history, and only within a second of it ([`LastRun`]).
/// The title's motion vectors span one frame.
#[derive(Default)]
struct History {
    /// Context dispatches start at one. Zero means the feature has no history.
    next_dispatch: AtomicU64,
    /// When the feature was last evaluated.
    last: LastRun,
}

impl History {
    /// Called under the NGX lock, together with the evaluation, at `now_us`
    /// ([`crate::host::now_us`]).
    fn needs_reset(&self, dispatch: u64, title_reset: bool, now_us: u64) -> bool {
        title_reset || self.next_dispatch.load(Relaxed) != dispatch || self.last.stale(now_us)
    }

    /// Whether the history is older than a pause ([`LastRun::stale`]) at `now_us`.
    fn paused(&self, now_us: u64) -> bool {
        self.next_dispatch.load(Relaxed) != 0 && self.last.stale(now_us)
    }

    /// Whether the feature has a history that `dispatch` does not follow:
    /// one or more dispatches since its last evaluation never reached NGX.
    fn skipped(&self, dispatch: u64) -> bool {
        let next = self.next_dispatch.load(Relaxed);
        next != 0 && next != dispatch
    }

    fn evaluated(&self, dispatch: u64, result: u32, now_us: u64) {
        self.next_dispatch.store(if succeeded(result) { dispatch.wrapping_add(1) } else { 0 }, Relaxed);
        self.last.ran(now_us);
    }
}

// From Clancy (ka1qux/clancy-larp, GPL-3.0-or-later) e942f829; ported 2026-12-22 for DLSS only, and
// without its off switch (CLANCY_UPSCALER_PAUSE_RESET): here the restart is always made.
/// How long an upscaler's history may go unused before the next dispatch
/// starts anew: a pause or a menu leaves the title's dispatches consecutive
/// while the last picture the history holds is old, and the frames after it
/// would carry that picture on (ghosting).
const PAUSE_US: u64 = 1_000_000;

/// When a feature's history was last added to (its evaluations), on the
/// host's monotonic clock ([`crate::host::now_us`]): the first dispatch more
/// than [`PAUSE_US`] later restarts it. Holds the microseconds plus one;
/// zero for never.
#[derive(Default)]
struct LastRun(AtomicU64);

impl LastRun {
    /// Whether the history is too old at `now_us` to reproject from.
    fn stale(&self, now_us: u64) -> bool {
        stale_at(self.0.load(Relaxed), now_us)
    }

    /// The history was added to at `now_us`.
    fn ran(&self, now_us: u64) {
        self.0.store(now_us.saturating_add(1), Relaxed);
    }
}

/// Whether a history last added to at `stamp` (a [`LastRun`]'s word: zero
/// for never) is older than [`PAUSE_US`] at `now_us`. One stamped after
/// `now_us` was read (by another thread) is not.
fn stale_at(stamp: u64, now_us: u64) -> bool {
    stamp != 0 && now_us.saturating_sub(stamp - 1) > PAUSE_US
}

impl Drop for Feature {
    fn drop(&mut self) {
        let Some(ngx) = NGX.get() else { return };
        let _held = lock();
        // SAFETY: a handle and a map from the core, used by nothing that is
        // still to run (every list that evaluated it held a share).
        unsafe {
            let result = (ngx.release)(self.handle as *mut c_void);
            if !succeeded(result) {
                tracing::warn!(result = %result_text(result), "DLSS: a feature could not be released");
            }
            (ngx.destroy)(self.params as *mut Params);
        }
        RELEASED.fetch_add(1, Relaxed);
        keep::released(self.packed.is_some());
    }
}

/// Whether a Ray Reconstruction feature is held (vodka's name; for the card memory's reserve, `cardmem.rs`).
#[allow(dead_code)]
pub(crate) fn rr_resident() -> bool {
    keep::rr_resident()
}

/// A context the title made.
struct Context {
    flags: u32,
    max_render: [u32; 2],
    max_upscale: [u32; 2],
    feature: Mutex<Option<Arc<Feature>>>,
    /// Includes dispatches for which the title's list or inputs were unavailable.
    dispatches: AtomicU64,
    /// What the last feature that could not be made was asked for (render
    /// and output size, auto exposure): not tried again as long as the
    /// title asks the same.
    refused: Mutex<Option<([u32; 2], [u32; 2], bool)>>,
    /// Ray Reconstruction's feature and refusal, as `feature` and `refused`
    /// are Super Resolution's (`crate::rr`; vodka 0.8.1, 2026-12-19).
    rr_feature: Mutex<Option<Arc<Feature>>>,
    rr_refused: Mutex<Option<([u32; 2], [u32; 2], bool)>>,
    /// Why `rr_feature` was let go (Ray Reconstruction turned off or given
    /// up), until it is made again: said in that making's line ([`Why`]).
    rr_let_go: Mutex<Option<&'static str>>,
    /// Super Resolution beside Ray Reconstruction (vodka v0.9.0, 2026-12-22).
    keep: keep::PerContext,
    /// Made for FSR: the runtime's side ([`crate::fsr`]); none, for DLSS.
    fsr: Option<crate::fsr::Context>,
    /// Made for XeSS: the runtime's side ([`crate::xess`]; vodka 0.8.1).
    xess: Option<crate::xess::Context>,
}

/// Since the start: features made and released, the detour's answers that
/// were not the title's.
static CREATED: AtomicU64 = AtomicU64::new(0);
static RELEASED: AtomicU64 = AtomicU64::new(0);
static FORCED: AtomicU64 = AtomicU64::new(0);
/// Since the last report: evaluations, failed evaluations or creations,
/// resets asked, dispatches with nothing recorded (no host list or
/// resource), dispatches without an exposure texture, queries by type
/// (phase count, jitter, memory, other), and descriptions not known.
static EVALUATED: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
static RESETS: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);
static NO_EXPOSURE: AtomicU64 = AtomicU64::new(0);
static QUERIES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// The last dispatch's render and output size.
static SIZES: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
/// The jitter passed since the last report: x and y, least and most.
static JITTER: Mutex<Option<[f32; 4]>> = Mutex::new(None);
/// Diagnostics: the pre-exposure passed since the last report, least and
/// most, and how many were not finite.
#[cfg(feature = "diagnostics")]
static PRE_EXPOSURE: Mutex<Option<([f32; 2], u64)>> = Mutex::new(None);

/// Diagnostics: what a dispatch asks, as far as it stays the same from
/// frame to frame: the five resources (colour, depth, motion vectors,
/// exposure, output), the render and output sizes, a reset, and whether
/// the pre-exposure and the frame's time are finite and above 0.
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Asked {
    resources: [usize; 5],
    sizes: [u32; 4],
    reset: bool,
    sound: [bool; 2],
}

/// Diagnostics: a line at each dispatch that asks something other than the
/// one before it ([`Asked`]), the first 200: the log then has the frame at
/// which the title changed a resource, asked a reset or passed a value no
/// evaluation can use (a picture that goes black and stays so after a
/// change of scene is one of these, or is not the upscaler's).
#[cfg(feature = "diagnostics")]
fn asked(now: Asked, pre_exposure: f32, frame_ms: f32) {
    static LAST: Mutex<Option<Asked>> = Mutex::new(None);
    static SAID: AtomicU64 = AtomicU64::new(0);
    {
        let mut p = PRE_EXPOSURE.lock().unwrap_or_else(|e| e.into_inner());
        let p = p.get_or_insert(([f32::MAX, f32::MIN], 0));
        if pre_exposure.is_finite() {
            p.0 = [p.0[0].min(pre_exposure), p.0[1].max(pre_exposure)];
        } else {
            p.1 += 1;
        }
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if *last == Some(now) {
        return;
    }
    let first = last.is_none();
    *last = Some(now);
    drop(last);
    if first || SAID.fetch_add(1, Relaxed) >= 200 {
        return;
    }
    let [colour, depth, vectors, exposure, output] = now.resources;
    tracing::debug!(
        frame = crate::frame::current(),
        colour = format_args!("{colour:#x}"),
        depth = format_args!("{depth:#x}"),
        motion_vectors = format_args!("{vectors:#x}"),
        exposure = format_args!("{exposure:#x}"),
        output = format_args!("{output:#x}"),
        render = format_args!("{}x{}", now.sizes[0], now.sizes[1]),
        upscale = format_args!("{}x{}", now.sizes[2], now.sizes[3]),
        reset = now.reset,
        pre_exposure,
        frame_ms,
        "upscaler: a dispatch asks other than the one before it"
    );
}

fn header_type(desc: *const u8) -> u64 {
    // SAFETY: the title passes a description, its type first.
    unsafe { desc.cast::<u64>().read_unaligned() }
}

fn read<T: Copy>(desc: *const u8, offset: usize) -> T {
    // SAFETY: a field of the description the title passed, by the layout
    // of `ffx_upscale.h`.
    unsafe { desc.add(offset).cast::<T>().read_unaligned() }
}

/// `ffxCreateContext(context, description, allocator)`: a context for the
/// upscaler taken ([`upscaler_of`]), fixed for its life; with the title's
/// own taken (the title took the FidelityFX path itself), for the default.
/// A context is written whatever the runtime answered: the title does not
/// test the result (`gctx_ffx_fsr_create_context_q`).
// Called by the title through its table of plain function pointers, so
// it cannot be `unsafe fn`; it checks for null and trusts the title's
// pointers otherwise (2026-12-07, for the code checker).
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub extern "system" fn create_context(context: *mut *mut c_void, desc: *const u8, _alloc: *const c_void) -> u32 {
    let _zone = cmac_tracy::zone!("upscaler: create context");
    if context.is_null() || desc.is_null() {
        return FFX_PARAMETER;
    }
    if header_type(desc) != CREATE_UPSCALE {
        once_unknown("create", header_type(desc));
        return FFX_UNKNOWN_DESCTYPE;
    }
    let upscaler = match upscaler_of(taken()) {
        OWN => [DLSS, FSR, DITTO].into_iter().find(|&u| ready(u)).unwrap_or(DLSS),
        u => u,
    };
    let (fsr, xess, code) = match upscaler {
        FSR | DITTO => {
            let library = if upscaler == DITTO { crate::ffx::Library::Ditto } else { crate::ffx::Library::Amd };
            let (fsr, code) = crate::fsr::create(library, desc);
            (Some(fsr), None, code)
        }
        XESS => {
            let (xess, code) = crate::xess::create(desc);
            (None, Some(xess), code)
        }
        _ => (None, None, FFX_OK),
    };
    let ctx = Context {
        flags: read(desc, 0x10),
        max_render: [read(desc, 0x14), read(desc, 0x18)],
        max_upscale: [read(desc, 0x1C), read(desc, 0x20)],
        feature: Mutex::new(None),
        dispatches: AtomicU64::new(0),
        refused: Mutex::new(None),
        rr_feature: Mutex::new(None),
        rr_refused: Mutex::new(None),
        rr_let_go: Mutex::new(None),
        keep: keep::PerContext::default(),
        fsr,
        xess,
    };
    tracing::info!(
        upscaler = name(upscaler),
        flags = format_args!("{:#x}", ctx.flags),
        hdr = ctx.flags & FFX_HDR != 0,
        depth_inverted = ctx.flags & FFX_DEPTH_INVERTED != 0,
        auto_exposure = ctx.flags & FFX_AUTO_EXPOSURE != 0,
        max_render = format_args!("{}x{}", ctx.max_render[0], ctx.max_render[1]),
        max_upscale = format_args!("{}x{}", ctx.max_upscale[0], ctx.max_upscale[1]),
        "upscaler: the title made its FidelityFX context"
    );
    // Ray Reconstruction's own pass, long before the world shows (2026-12-22).
    crate::rr::prepare_early();
    let sizes = (ctx.max_render, ctx.max_upscale);
    // Counted: an evaluate of Beer RR's keeps its context until its list is translated ([`dispatch`]).
    let ctx = Arc::into_raw(Arc::new(ctx));
    if crate::rrraw::armed() {
        register_live_context(ctx as usize, sizes.0, sizes.1);
    }
    // SAFETY: the title's slot for the context.
    unsafe { context.write(ctx.cast_mut().cast()) };
    code
}

/// `ffxDestroyContext(context, allocator)`.
// Called by the title through its table of plain function pointers, so
// it cannot be `unsafe fn`; it checks for null and trusts the title's
// pointers otherwise (2026-12-07, for the code checker).
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub extern "system" fn destroy_context(context: *mut *mut c_void, _alloc: *const c_void) -> u32 {
    if context.is_null() {
        return FFX_PARAMETER;
    }
    // SAFETY: the title's slot, holding what `create_context` wrote.
    let ctx = unsafe { context.read() };
    if ctx.is_null() {
        return FFX_PARAMETER;
    }
    if crate::rrraw::state::requested() {
        unregister_live_context(ctx as usize);
    }
    // SAFETY: made by `create_context`; the title destroys it once.
    drop(unsafe { Arc::from_raw(ctx.cast::<Context>()) });
    // SAFETY: the title's slot.
    unsafe { context.write(std::ptr::null_mut()) };
    tracing::debug!("upscaler: the title destroyed its FidelityFX context");
    FFX_OK
}

/// FSR's Halton number (`ffx_fsr3upscaler.cpp` `halton`).
fn halton(index: i32, base: i32) -> f32 {
    let (mut f, mut result) = (1.0f32, 0.0f32);
    let mut current = index;
    while current > 0 {
        f /= base as f32;
        result += f * (current % base) as f32;
        current = (current as f32 / base as f32).floor() as i32;
    }
    result
}

/// `ffxQuery(context, description)`: on an FSR context the runtime's
/// answer ([`crate::fsr::query`]), else answered here.
// Called by the title through its table of plain function pointers, so
// it cannot be `unsafe fn`; it checks for null and trusts the title's
// pointers otherwise (2026-12-07, for the code checker).
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub extern "system" fn query(context: *mut *mut c_void, desc: *mut u8) -> u32 {
    if desc.is_null() {
        return FFX_PARAMETER;
    }
    // SAFETY: the title's slot, holding what `create_context` wrote.
    let ctx = if context.is_null() { std::ptr::null_mut() } else { unsafe { context.read() } };
    if !ctx.is_null() {
        // SAFETY: made by `create_context`, alive until the title destroys
        // it.
        let ctx = unsafe { &*ctx.cast::<Context>() };
        if let Some(fsr) = &ctx.fsr
            && let Some(code) = crate::fsr::query(fsr, desc)
        {
            let i = match header_type(desc) {
                QUERY_PHASE_COUNT => 0,
                QUERY_JITTER_OFFSET => 1,
                _ => 2,
            };
            QUERIES[i].fetch_add(1, Relaxed);
            return code;
        }
    }
    let desc = desc.cast_const();
    match header_type(desc) {
        QUERY_PHASE_COUNT => {
            QUERIES[0].fetch_add(1, Relaxed);
            let render: u32 = read(desc, 0x10);
            let display: u32 = read(desc, 0x14);
            let out: *mut i32 = read(desc, 0x18);
            if render == 0 || out.is_null() {
                return FFX_PARAMETER;
            }
            // As FSR: 8 times the ratio of pixel areas.
            let count = (8.0f32 * (display as f32 / render as f32).powf(2.0)) as i32;
            // SAFETY: the title's out pointer.
            unsafe { out.write(count) };
            FFX_OK
        }
        QUERY_JITTER_OFFSET => {
            QUERIES[1].fetch_add(1, Relaxed);
            let index: i32 = read(desc, 0x10);
            let count: i32 = read(desc, 0x14);
            let (x, y): (*mut f32, *mut f32) = (read(desc, 0x18), read(desc, 0x20));
            if count <= 0 || x.is_null() || y.is_null() {
                return FFX_PARAMETER;
            }
            let i = index.rem_euclid(count) + 1;
            // SAFETY: the title's out pointers.
            unsafe {
                x.write(halton(i, 2) - 0.5);
                y.write(halton(i, 3) - 0.5);
            }
            FFX_OK
        }
        QUERY_GPU_MEMORY => {
            QUERIES[2].fetch_add(1, Relaxed);
            let out: *mut u64 = read(desc, 0x10);
            if out.is_null() {
                return FFX_PARAMETER;
            }
            // SAFETY: `FfxApiEffectMemoryUsage`: total, aliasable.
            unsafe {
                out.write_unaligned(0);
                out.add(1).write_unaligned(0);
            }
            FFX_OK
        }
        other => {
            QUERIES[3].fetch_add(1, Relaxed);
            once_unknown("query", other);
            FFX_UNKNOWN_DESCTYPE
        }
    }
}

fn once_unknown(call: &str, kind: u64) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Relaxed) {
        tracing::warn!(call, kind = format_args!("{kind:#x}"), "DLSS: a FidelityFX description of a kind not answered (said once)");
    }
}

fn once_failed(what: &str, result: u32) {
    FAILED.fetch_add(1, Relaxed);
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Relaxed) {
        tracing::error!(
            what,
            result = %result_text(result),
            "DLSS: a call failed; the title's upscaled picture is not written (said once; counted)"
        );
    }
}

/// The perf-quality value for a render-to-output ratio. A size on the
/// title's grid ([`GRID`]) lies a little to either side of its mode's
/// ratio.
fn perf_quality(ratio: f32) -> i32 {
    match ratio {
        r if r >= NATIVE => 5, // DLAA ([`NATIVE`], from vodka 5fc8088; 2026-12-10)
        r if r >= 0.65 => 2,  // MaxQuality (0.667)
        r if r >= 0.57 => 1,  // Balanced (0.58)
        r if r >= 0.49 => 0,  // MaxPerf (0.5)
        _ => 3,               // UltraPerformance (0.333)
    }
}

/// Makes a feature on `list` for a render size up to `render` and an output
/// of `output`.
fn make_feature(
    ngx: &Ngx,
    ctx: &Context,
    list: *mut c_void,
    render: [u32; 2],
    output: [u32; 2],
    auto_exposure: bool,
    packed: Option<bool>,
    why: Why,
) -> Option<Feature> {
    let _zone = cmac_tracy::zone!("upscaler: make the feature");
    let started = std::time::Instant::now();
    let mut params = std::ptr::null_mut();
    // SAFETY: the export; it writes the map's pointer.
    let result = unsafe { (ngx.allocate)(&mut params) };
    if !succeeded(result) || params.is_null() {
        once_failed("allocating a parameter map", result);
        return None;
    }
    let map = Map { params, layout: ngx.layout };
    let quality = perf_quality(render[0] as f32 / output[0].max(1) as f32);
    let mut flags = 0;
    if ctx.flags & FFX_HDR != 0 {
        flags |= DLSS_IS_HDR;
    }
    if ctx.flags & FFX_DISPLAY_RESOLUTION_MV == 0 {
        flags |= DLSS_MV_LOW_RES;
    }
    if ctx.flags & FFX_MV_JITTERED != 0 {
        flags |= DLSS_MV_JITTERED;
    }
    if ctx.flags & FFX_DEPTH_INVERTED != 0 {
        flags |= DLSS_DEPTH_INVERTED;
    }
    if auto_exposure {
        flags |= DLSS_AUTO_EXPOSURE;
    }
    map.set_u32(c"CreationNodeMask", 1);
    map.set_u32(c"VisibilityNodeMask", 1);
    map.set_u32(c"Width", render[0]);
    map.set_u32(c"Height", render[1]);
    map.set_u32(c"OutWidth", output[0]);
    map.set_u32(c"OutHeight", output[1]);
    map.set_i32(c"PerfQualityValue", quality);
    map.set_i32(c"DLSS.Feature.Create.Flags", flags);
    map.set_i32(c"DLSS.Enable.Output.Subrects", 0);
    map.set_i32(c"FreeMemOnReleaseFeature", 1);
    // Ray Reconstruction (`crate::rr`; vodka 0.8.1 `make_feature`,
    // skuza-oss/vodka, GPL-3.0-or-later, 2026-12-19): the denoiser's mode,
    // where the roughness is, the hardware depth, and its own presets.
    let (feature_id, hints, preset) = if let Some(is_packed) = packed {
        map.set_i32(c"DLSS.Denoise.Mode", 1);
        map.set_i32(c"DLSS.Roughness.Mode", i32::from(is_packed));
        map.set_i32(c"DLSS.Use.HW.Depth", 1);
        (
            NGX_FEATURE_SUPER_SAMPLING_DENOISING,
            [
                c"RayReconstruction.Hint.Render.Preset.DLAA",
                c"RayReconstruction.Hint.Render.Preset.Quality",
                c"RayReconstruction.Hint.Render.Preset.Balanced",
                c"RayReconstruction.Hint.Render.Preset.Performance",
                c"RayReconstruction.Hint.Render.Preset.UltraPerformance",
                c"RayReconstruction.Hint.Render.Preset.UltraQuality",
            ],
            crate::rr::preset(),
        )
    } else {
        (
            NGX_FEATURE_SUPER_SAMPLING,
            [
                c"DLSS.Hint.Render.Preset.DLAA",
                c"DLSS.Hint.Render.Preset.Quality",
                c"DLSS.Hint.Render.Preset.Balanced",
                c"DLSS.Hint.Render.Preset.Performance",
                c"DLSS.Hint.Render.Preset.UltraPerformance",
                c"DLSS.Hint.Render.Preset.UltraQuality",
            ],
            autopreset::for_feature(ngx.preset, quality),
        )
    };
    for hint in hints {
        map.set_u32(hint, preset);
    }
    let mut handle = std::ptr::null_mut();
    // (What the feature takes of the card is in no pool of the account:
    // the system's figures around its making say it.)
    let memory = |when| {
        if let Some(host) = crate::host::host() {
            host.log_video_memory(when);
        }
    };
    let rr = packed.is_some();
    memory(if rr { "right before the DLSS Ray Reconstruction feature is made" } else { "right before the DLSS feature is made" });
    let create_started = std::time::Instant::now();
    // SAFETY: an open host list, a map of the core's and its out pointer.
    let result = unsafe { (ngx.create)(list, feature_id, params, &mut handle) };
    let ngx_create_ms = create_started.elapsed().as_secs_f64() * 1e3;
    memory(if rr { "right after the DLSS Ray Reconstruction feature is made" } else { "right after the DLSS feature is made" });
    if !succeeded(result) || handle.is_null() {
        // SAFETY: a map from `allocate`.
        unsafe { (ngx.destroy)(params) };
        once_failed(if rr { "creating the Ray Reconstruction feature" } else { "creating the feature" }, result);
        return None;
    }
    CREATED.fetch_add(1, Relaxed);
    keep::made(rr, started);
    // How many of its kind this run, the reason and the time it took: a
    // feature made in play costs a frame, and the line said neither why nor
    // how long (2026-12-22). `ms` is this function's whole, the two memory
    // lines around NGX's call included.
    static MADE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    let made_this_run = MADE[usize::from(rr)].fetch_add(1, Relaxed) + 1;
    tracing::info!(
        render = format_args!("{}x{}", render[0], render[1]),
        output = format_args!("{}x{}", output[0], output[1]),
        perf_quality = quality,
        preset = preset_name(preset),
        flags = format_args!("{flags:#x}"),
        ray_reconstruction = rr,
        packed_roughness = ?packed,
        why = %why,
        made_this_run,
        ngx_create_ms = format_args!("{ngx_create_ms:.1}"),
        ms = format_args!("{:.1}", started.elapsed().as_secs_f64() * 1e3),
        "DLSS: feature made"
    );
    Some(Feature {
        handle: handle as usize,
        params: params as usize,
        history: History::default(),
        render,
        output,
        auto_exposure,
        packed,
    })
}

/// The feature in `slot` for `sizes` (the feature's render size, the output
/// and this dispatch's render size), made on `list` if it does not fit and
/// the same was not refused (`refused`): it, and whether NGX recorded into
/// the list making it. Super Resolution's (`packed` none) and Ray
/// Reconstruction's (`crate::rr`, 2026-12-19) each have their own slot.
#[allow(clippy::too_many_arguments)]
fn feature_for(
    ngx: &Ngx,
    ctx: &Context,
    slot: &Mutex<Option<Arc<Feature>>>,
    refused: &Mutex<Option<([u32; 2], [u32; 2], bool)>>,
    list: &crate::host::HostList,
    [wanted_render, upscale, render]: [[u32; 2]; 3],
    auto_exposure: bool,
    packed: Option<bool>,
    let_go: Option<&'static str>,
) -> (Option<Arc<Feature>>, bool) {
    let mut made_here = false;
    let (feature, old) = {
        let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
        // The slot's feature is kept unless one of its four tests fails
        // (`misfit`: the output size, the render size, the exposure, the
        // packing); `why` is the reason one is made, for its line.
        let why = Why::of(slot.as_ref().map(|f| f.shape()), (render, upscale, auto_exposure, packed), let_go);
        let asked = (wanted_render, upscale, auto_exposure);
        let mut refused = refused.lock().unwrap_or_else(|e| e.into_inner());
        let Some(why) = why else {
            return (slot.clone(), false);
        };
        if *refused == Some(asked) {
            (None, slot.take())
        } else {
            made_here = true;
            crate::cardzones::own(list, CARD_UPSCALING);
            let made = {
                let _held = lock();
                make_feature(ngx, ctx, list.list.as_raw(), wanted_render, upscale, auto_exposure, packed, why)
            };
            *refused = made.is_none().then_some(asked);
            let feature = made.map(Arc::new);
            let old = std::mem::replace(&mut *slot, feature.clone());
            (feature, old)
        }
    };
    // The context's share of a feature replaced goes outside the lock.
    drop(old);
    (feature, made_here)
}

// The owner's session of 2026-12-22: Ray Reconstruction's feature made five
// times at one size. Each of the four in play followed the setting turned off
// and on; these say that nothing else makes one again.
#[cfg(test)]
#[test]
fn a_feature_is_kept_until_it_misfits_and_made_again_only_after_it_was_let_go() {
    let quality: Shape = ([1712, 960], [2560, 1440], true, Some(true));
    // The same dispatch, frame after frame, whatever drew the frames between
    // (DLSS SR for a frame without guides leaves the slot as it was): kept.
    for let_go in [None, Some("Ray Reconstruction was turned off")] {
        assert_eq!(Why::of(Some(quality), quality, let_go), None);
    }
    // A smaller render size (dynamic resolution) and a dispatch that has an
    // exposure texture after all fit the one made.
    assert_eq!(Why::of(Some(quality), ([1488, 832], [2560, 1440], true, Some(true)), None), None);
    assert_eq!(Why::of(Some(quality), ([1712, 960], [2560, 1440], false, Some(true)), None), None);
    // Each test that replaces one, by its name in the line.
    for (asked, test) in [
        (([1712, 960], [3840, 2160], true, Some(true)), "the output size changed"),
        (([1713, 960], [2560, 1440], true, Some(true)), "the render size is larger than it was made for"),
        (([1712, 961], [2560, 1440], true, Some(true)), "the render size is larger than it was made for"),
        (([1712, 960], [2560, 1440], true, Some(false)), "the roughness packing changed"),
        (([1712, 960], [2560, 1440], true, None), "the roughness packing changed"),
    ] {
        assert_eq!(Why::of(Some(quality), asked, None), Some(Why::Misfit(test)));
        assert_eq!(misfit(quality, asked), Some(test));
    }
    let with_exposure: Shape = ([1712, 960], [2560, 1440], false, None);
    let without = ([1712, 960], [2560, 1440], true, None);
    assert_eq!(misfit(with_exposure, without), Some("the dispatch has no exposure and it was made with one"));
    // An empty slot: the context's first, or the one let go and asked again.
    assert_eq!(Why::of(None, quality, None), Some(Why::FirstUse));
    let off = "Ray Reconstruction was turned off";
    assert_eq!(Why::of(None, quality, Some(off)), Some(Why::Again(off)));
    assert_eq!(Why::FirstUse.to_string(), "first use by this upscaler context");
    assert_eq!(Why::Again(off).to_string(), "made again: Ray Reconstruction was turned off before");
    assert_eq!(Why::Misfit("the output size changed").to_string(), "replaced: the output size changed");
}

/// The camera's projection for Ray Reconstruction from the dispatch's
/// planes and field of view (vodka 0.8.1 `view_to_clip`); none where they
/// make no sense.
fn view_to_clip(planes: [f32; 2], fov: f32, aspect: f32, depth_inverted: bool) -> Option<[[f32; 4]; 4]> {
    let near = planes[0].min(planes[1]);
    let far = planes[0].max(planes[1]);
    if !(near > 0.0 && far > near && far.is_finite() && fov > 0.01 && fov < 3.1 && aspect > 0.1 && aspect < 10.0) {
        return None;
    }
    let sx = 1.0 / ((fov / 2.0).tan() * aspect);
    let sy = 1.0 / (fov / 2.0).tan();
    let (a, b) = if depth_inverted {
        (near / (far - near), near * far / (far - near))
    } else {
        (far / (near - far), near * far / (near - far))
    };
    Some([[sx, 0.0, 0.0, 0.0], [0.0, sy, 0.0, 0.0], [0.0, 0.0, a, -1.0], [0.0, 0.0, b, 0.0]])
}

#[cfg(test)]
#[test]
fn view_to_clip_refuses_planes_and_angles_that_make_no_sense() {
    assert!(view_to_clip([0.1, 1000.0], 1.0, 16.0 / 9.0, true).is_some());
    assert!(view_to_clip([0.0, 1000.0], 1.0, 16.0 / 9.0, true).is_none());
    assert!(view_to_clip([0.1, f32::INFINITY], 1.0, 16.0 / 9.0, false).is_none());
    assert!(view_to_clip([0.1, 1000.0], 3.5, 16.0 / 9.0, false).is_none());
    let m = view_to_clip([1000.0, 0.1], 1.0, 1.0, true).unwrap();
    assert_eq!(m[2][3], -1.0);
}

/// A title resource's host copy, made readable as a draw's shader view is
/// (`draw.rs` `readable`): the title hands its upscaler inputs in a layout
/// shaders read them in.
fn input(list: &crate::host::HostList, resource: This) -> Option<*mut c_void> {
    input_resource(list, resource).map(ID3D12Resource::as_raw)
}

/// As [`input`], the host copy itself (for [`crate::fsr`]).
pub(crate) fn input_resource<'a>(list: &crate::host::HostList, resource: This) -> Option<&'a ID3D12Resource> {
    const NON_PIXEL_SHADER_RESOURCE: u32 = 0x40;
    if resource.is_null() {
        return None;
    }
    let aliased = crate::resource::alias_of(resource).is_some_and(|source| crate::texture::alias(list, resource, source));
    #[cfg(feature = "diagnostics")]
    if !aliased
        && let Some(t) = crate::resource::host_resource(resource)
        && crate::texture::title_written(t)
    {
        crate::texture::used(resource);
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = aliased;
    crate::list::uses(list, resource, NON_PIXEL_SHADER_RESOURCE);
    crate::resource::host_resource(resource)
}

/// The output's host copy: the title hands its upscaler an output in the
/// unordered access layout.
fn output(list: &crate::host::HostList, resource: This) -> Option<*mut c_void> {
    output_resource(list, resource).map(ID3D12Resource::as_raw)
}

/// As [`output`], the host copy itself (for [`crate::fsr`]).
pub(crate) fn output_resource<'a>(list: &crate::host::HostList, resource: This) -> Option<&'a ID3D12Resource> {
    const UNORDERED_ACCESS: u32 = 0x8;
    if resource.is_null() {
        return None;
    }
    crate::list::uses(list, resource, UNORDERED_ACCESS);
    crate::resource::host_resource(resource)
}

// Ray Reconstruction's bias mask joined from the title's two masks: its
// reactive mask and, new here, its transparency mask (car glass and other
// see-through surfaces), which the guides' conversion reads
// (`crate::rr::convert`). From vodka `2d46a58` and `72a165b` (skuza-oss/vodka,
// GPL-3.0-or-later), with the mask's state handling they stand on (adapted
// there from ZerefDragnee1l's LarpCity #1558); ported 2026-12-22. Done only
// with Ray Reconstruction ready: without it the reactive mask is handed to
// DLSS as before, and the transparency mask is not looked at.
const MASK_READ: u32 = 0x40; // D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE
const MASK_OFFSET: usize = 0xD8;
const MASK_STATE: usize = MASK_OFFSET + std::mem::offset_of!(crate::ffx::Resource, state);
const TRANSPARENCY_OFFSET: usize = MASK_OFFSET + std::mem::size_of::<crate::ffx::Resource>();
const TRANSPARENCY_STATE: usize = TRANSPARENCY_OFFSET + std::mem::offset_of!(crate::ffx::Resource, state);
const _: () = assert!(MASK_STATE == 0x100 && TRANSPARENCY_OFFSET == 0x108 && TRANSPARENCY_STATE == 0x130);

/// The legacy D3D12 state of a texture the title states as `state`
/// (`FfxApiResourceState`), where that is a state a texture can be in. A
/// texture may combine read states, but a write layout stands alone.
/// Neither an unsupported bit nor an empty state means COMMON (bit 0).
/// (vodka's `ffx::texture_legacy_state`.)
fn texture_legacy_state(state: u32) -> Option<u32> {
    const READS: u32 = crate::ffx::STATE_PIXEL_COMPUTE_READ | (1 << 4);
    const SINGLE: u32 = (1 << 0) | crate::ffx::STATE_UNORDERED_ACCESS | (1 << 5) | (1 << 8) | (1 << 9);
    let readable = state != 0 && state & !READS == 0;
    (readable || (state.is_power_of_two() && state & SINGLE != 0)).then(|| crate::fsr::legacy_state(state))
}

/// The format the conversion's view of a title mask is made with: none for
/// a texture it cannot read as one channel over the whole render size.
fn rr_mask_format(
    desc: &windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DESC,
    render: [u32; 2],
) -> Option<windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT> {
    use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || desc.DepthOrArraySize != 1
        || desc.SampleDesc.Count != 1
        || desc.Flags.contains(D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE)
        || desc.Width < u64::from(render[0])
        || desc.Height < render[1]
    {
        return None;
    }
    match desc.Format {
        DXGI_FORMAT_R8_TYPELESS | DXGI_FORMAT_R8_UNORM => Some(DXGI_FORMAT_R8_UNORM),
        DXGI_FORMAT_R16_UNORM | DXGI_FORMAT_R16_FLOAT | DXGI_FORMAT_R32_FLOAT => Some(desc.Format),
        _ => None,
    }
}

/// The title's two masks as the conversion reads them, where it can preserve
/// any reactive one the title gives: its own mask then holds both, and the
/// guard against glints (larp-more-better v0.8.1, `mask_combine.rs`,
/// GPL-3.0-or-later), and is the one NGX gets. Otherwise NGX receives the
/// original title resource, even for an unsupported SRV. (Until 2026-12-22 a
/// title's reactive mask without glass went to NGX without the guard.)
fn rr_mask_pair<T, U>(reactive: Option<T>, glass: Option<T>, view: impl Fn(T) -> Option<U>) -> Option<[Option<U>; 2]> {
    let title = match reactive {
        Some(texture) => Some(view(texture)?),
        None => None,
    };
    Some([title, glass.and_then(view)])
}

/// The camera's width over its height by the `scale` its own projection has
/// (`rr::View`), or the `render` size's where it has none: the two differ by
/// the rounding of the render size (larp-more-better v0.8.1 `dlss.rs`
/// `gpu_camera_matrices`, GPL-3.0-or-later; 2026-12-22).
fn camera_aspect(scale: Option<[f32; 2]>, render: [u32; 2]) -> f32 {
    match scale {
        Some([x, y]) if x > 0.0 && y > 0.0 => y / x,
        _ => render[0] as f32 / render[1].max(1) as f32,
    }
}

#[cfg(test)]
#[test]
fn the_cameras_own_projection_says_its_shape() {
    assert!((camera_aspect(Some([1.0, 16.0 / 9.0]), [1712, 960]) - 16.0 / 9.0).abs() < 1e-6);
    assert_eq!(camera_aspect(Some([0.0, 1.0]), [1712, 960]), 1712.0 / 960.0);
    assert_eq!(camera_aspect(None, [1712, 0]), 1712.0);
}

/// RR and its SR fallback borrow the same title texture. Restore the
/// producer's layout once, including on a failed fallback's early return.
struct RestoreMask<F: Fn(u32, u32)> {
    transition: F,
    before: u32,
}

impl<F: Fn(u32, u32)> Drop for RestoreMask<F> {
    fn drop(&mut self) {
        (self.transition)(MASK_READ, self.before);
    }
}

/// A title mask stated in `state` (none: the title gave none, or it has no
/// host copy), made readable for the dispatch where the title left it in
/// another layout: `input`'s host copy, and what puts the layout back.
fn mask_input<T, F: Fn(u32, u32)>(
    state: Option<u32>,
    placed_alias: bool,
    transition: F,
    input: impl FnOnce() -> Option<T>,
) -> (Option<T>, Option<RestoreMask<F>>) {
    let Some(state) = state else { return (None, None) };
    let Some(before) = texture_legacy_state(state) else {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(
                state = format_args!("{state:#x}"),
                "DLSS: skipping a title mask with an unsupported texture state for Ray Reconstruction (said once)"
            );
        }
        return (None, None);
    };
    // For a format alias the input path copies into an untracked placed
    // texture in COMMON. The producer layout does not describe that copy.
    let restore = (!placed_alias && before & MASK_READ == 0).then(|| {
        transition(before, MASK_READ);
        RestoreMask { transition, before }
    });
    match input() {
        Some(resource) => (Some(resource), restore),
        None => (None, None), // drop any restore guard before returning
    }
}

// vodka's tests of the masks (2d46a58, 72a165b and the state handling
// they stand on; GPL-3.0-or-later).
#[cfg(test)]
mod rr_mask_tests {
    use super::{mask_input, rr_mask_format, rr_mask_pair};

    #[test]
    fn rr_mask_views_require_readable_single_sample_textures_covering_render() {
        use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 1920,
            Height: 1080,
            DepthOrArraySize: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Format: DXGI_FORMAT_R8_TYPELESS,
            ..Default::default()
        };
        let view = |d| rr_mask_format(&d, [1920, 1080]);
        assert_eq!(view(desc), Some(DXGI_FORMAT_R8_UNORM));
        for d in [
            D3D12_RESOURCE_DESC { Width: 1919, ..desc },
            D3D12_RESOURCE_DESC { Height: 720, ..desc },
            D3D12_RESOURCE_DESC { DepthOrArraySize: 2, ..desc },
            D3D12_RESOURCE_DESC { SampleDesc: DXGI_SAMPLE_DESC { Count: 4, Quality: 0 }, ..desc },
            D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE, ..desc },
            D3D12_RESOURCE_DESC { Format: DXGI_FORMAT_R8_UINT, ..desc },
        ] {
            assert_eq!(view(d), None);
        }
    }

    #[test]
    fn rr_mask_pair_never_replaces_an_unreadable_title_mask_with_glass() {
        use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};
        let view = |format| {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: 1280,
                Height: 720,
                DepthOrArraySize: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Format: format,
                ..Default::default()
            };
            rr_mask_format(&desc, [1280, 720])
        };
        let title = Some(DXGI_FORMAT_R16_FLOAT);
        let glass = Some(DXGI_FORMAT_R8_UNORM);
        let invalid = Some(DXGI_FORMAT_R8_UINT);
        assert_eq!(rr_mask_pair(invalid, glass, view), None);
        // A mask that can be read is joined with the guides' own, glass or none.
        assert_eq!(rr_mask_pair(title, invalid, view), Some([title, None]));
        assert_eq!(rr_mask_pair(title, None, view), Some([title, None]));
        assert_eq!(rr_mask_pair(None, None, view), Some([None, None]));
        assert_eq!(rr_mask_pair(title, glass, view), Some([title, glass]));
        assert_eq!(rr_mask_pair(None, glass, view), Some([None, glass]));
    }

    #[test]
    fn reactive_mask_missing_or_invalid_does_not_bind_or_transition() {
        // None covers an opt-out, null resource or absent host copy. The
        // unsupported state must not accidentally turn into COMMON.
        for state in [None, Some(0), Some(1 << 7), Some(1 << 6), Some(0x8000_0004), Some(2 | 4)] {
            let (input, restore) =
                mask_input::<u32, _>(state, false, |_, _| panic!("unexpected barrier"), || panic!("unexpected input"));
            assert_eq!(input, None);
            assert!(restore.is_none());
        }
    }

    #[test]
    fn reactive_mask_alias_keeps_the_copy_destination_in_common() {
        let (input, restore) = mask_input(
            Some(crate::ffx::STATE_UNORDERED_ACCESS),
            true,
            |_, _| panic!("producer state does not apply to the alias"),
            || Some(7),
        );
        assert_eq!(input, Some(7));
        assert!(restore.is_none());
    }

    #[test]
    fn reactive_mask_compute_read_needs_no_transition() {
        for state in [4, 4 | 8, 4 | 16] {
            let (input, restore) = mask_input(Some(state), false, |_, _| panic!("unexpected barrier"), || Some(7));
            assert_eq!(input, Some(7));
            assert!(restore.is_none());
        }
    }

    #[test]
    fn reactive_mask_scopes_both_evaluations_and_restores_on_early_exit() {
        use std::cell::RefCell;
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum Step {
            Barrier(u32, u32),
            Lookup,
            Rr,
            Sr,
        }
        use Step::*;
        for (state, before) in [(1, 0), (2, 8), (8, 0x80), (16, 0x800), (32, 0x400), (256, 4), (512, 0x10)] {
            for (found, rr_ok, sr_ready) in
                [(false, false, false), (true, true, false), (true, false, false), (true, false, true)]
            {
                let trace = RefCell::new(Vec::new());
                let execute = || {
                    let (input, restore) = mask_input(
                        Some(state),
                        false,
                        |from, to| trace.borrow_mut().push(Barrier(from, to)),
                        || {
                            trace.borrow_mut().push(Lookup);
                            found.then_some(7)
                        },
                    );
                    if !found {
                        assert_eq!(input, None);
                        assert!(restore.is_none());
                        return;
                    }
                    assert_eq!(input, Some(7));
                    trace.borrow_mut().push(Rr);
                    if !rr_ok {
                        if !sr_ready {
                            return; // failure to create the fallback feature
                        }
                        trace.borrow_mut().push(Sr);
                    }
                    drop(restore);
                };
                execute();
                let mut expected = vec![Barrier(before, 0x40), Lookup];
                if found {
                    expected.push(Rr);
                }
                if sr_ready {
                    expected.push(Sr);
                }
                expected.push(Barrier(0x40, before));
                assert_eq!(trace.into_inner(), expected);
            }
        }
    }
}

/// What the card's time in the feature's making and evaluation goes under
/// (`crate::cardzones`).
pub(crate) const CARD_UPSCALING: &str = "layer: DLSS upscaling";

/// `ffxDispatch(context, description)`: on an FSR context the runtime's
/// dispatch ([`crate::fsr::dispatch`]), else DLSS evaluated where the
/// title's list stands.
// Called by the title through its table of plain function pointers, so
// it cannot be `unsafe fn`; it checks for null and trusts the title's
// pointers otherwise (2026-12-07, for the code checker).
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub extern "system" fn dispatch(context: *mut *mut c_void, desc: *const u8) -> u32 {
    let _zone = cmac_tracy::zone!("upscaler: evaluate");
    if context.is_null() || desc.is_null() {
        return FFX_PARAMETER;
    }
    if header_type(desc) != DISPATCH_UPSCALE {
        once_unknown("dispatch", header_type(desc));
        return FFX_UNKNOWN_DESCTYPE;
    }
    // SAFETY: the title's slot, holding what `create_context` wrote.
    let ctx = unsafe { context.read() };
    if ctx.is_null() {
        return FFX_PARAMETER;
    }
    let ctx_ptr = ctx.cast::<Context>();
    // SAFETY: made by `create_context`, alive until the title destroys it.
    let ctx = unsafe { &*ctx_ptr };
    let title_list = read::<usize>(desc, 0x10) as This;
    // Beer RR (`crate::rrraw`; larp-more-better v0.8.1, 82a3657, GPL-3.0-or-later, `dlss.rs` `dispatch`, 2026-12-22):
    // the evaluate reads what the lists before this one were seen to draw, so it is translated behind them.
    if crate::rrraw::state::boot_surfaces()
        && ctx.fsr.is_none()
        && ctx.xess.is_none()
        && crate::rr::ready()
        && crate::list::is_deferred_front(title_list)
    {
        // The title owns one reference while the dispatch is recorded; a second one, the description and its
        // resources are kept for the translation.
        // SAFETY: `ctx_ptr` came from `Arc::into_raw` and is alive.
        let owned = unsafe {
            Arc::increment_strong_count(ctx_ptr);
            Arc::from_raw(ctx_ptr)
        };
        // SAFETY: the recognized description's last word is at 0x1ac.
        let description = unsafe { desc.cast::<[u8; 0x1b0]>().read_unaligned() };
        let mut resources = [0x18, 0x48, 0x78, 0xA8, 0x138, MASK_OFFSET, TRANSPARENCY_OFFSET].map(|offset| read::<usize>(desc, offset) as This);
        if !reactive_wanted() {
            resources[5..].fill(std::ptr::null_mut());
        }
        let inputs = crate::dlssfg::TitleFrameInputs::capture();
        let accepted = crate::list::defer_rr_evaluate(title_list, &resources, move |back| {
            let list = crate::list::host_list(back).expect("the submitted RR evaluate has a host list");
            list.hold(Box::new(owned.clone()));
            let result = inputs.replay(|| dispatch_recorded(&owned, description.as_ptr(), back));
            if result != FFX_OK {
                // (larp-more-better ends the program here. The title tests no answer of a dispatch either, and the
                // output keeps what it had, as it does without Beer RR.)
                static SAID: AtomicBool = AtomicBool::new(false);
                if !SAID.swap(true, Relaxed) {
                    tracing::warn!(result, "CMAC_RR_RAW_DEFERRED_EVALUATE a dispatch kept for its list's translation recorded nothing (said once)");
                }
            }
        });
        if accepted {
            return FFX_OK;
        }
    }
    dispatch_recorded(ctx, desc, title_list)
}

/// [`dispatch`] of a context of ours, recorded into `title_list`'s host list.
fn dispatch_recorded(ctx: &Context, desc: *const u8, title_list: This) -> u32 {
    // `FfxApiResource`: the resource first, 0x30 bytes each.
    let resource = |offset: usize| read::<usize>(desc, offset) as This;
    let (color, depth, vectors, exposure, out) =
        (resource(0x18), resource(0x48), resource(0x78), resource(0xA8), resource(0x138));
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) accc12a (Antigravity, "DLSS ... reactive mask"): the
    // title's FidelityFX reactive mask (`FfxApiResource` at 0xD8) is handed to DLSS as its bias-current-colour
    // mask, so smoke, sparks and other see-through effects trust the new frame over history (less ghosting
    // and smearing behind them). `CMAC_DLSS_REACTIVE` (`reactive_wanted`) (2026-12-11).
    let reactive = resource(0xD8);
    let mut jitter: [f32; 2] = [read(desc, 0x168), read(desc, 0x16C)];
    // The title's own sign, for the matching of Beer RR's trace.
    let title_jitter = jitter.map(|j| if j.is_finite() { j } else { 0.0 });
    // NGX's sign alone: XeSS takes FidelityFX's as the title states it (vodka 0.8.1 `dlss_negates`).
    if ctx.fsr.is_none() && ctx.xess.is_none() && NGX.get().is_some_and(|ngx| ngx.negate_jitter) {
        jitter = [-jitter[0], -jitter[1]];
    }
    let scale: [f32; 2] = [read(desc, 0x170), read(desc, 0x174)];
    let render: [u32; 2] = [read(desc, 0x178), read(desc, 0x17C)];
    let upscale: [u32; 2] = [read(desc, 0x180), read(desc, 0x184)];
    let frame_ms: f32 = read(desc, 0x190);
    let pre_exposure: f32 = read(desc, 0x194);
    let camera_cut = read::<u8>(desc, 0x198) != 0;
    // Beer RR (`crate::rrraw`): the frame whose raw reflections this dispatch evaluates, and whether the raw chain wants
    // the history restarted. One load of a flag without it.
    let (boot_raw, raw_eval) = if crate::rrraw::armed() {
        record_dispatched_sizes(render, upscale);
        let reconstructs = ctx.fsr.is_none() && ctx.xess.is_none();
        match crate::rrraw::state::boot_frame().filter(|_| reconstructs && rr_active()) {
            Some(frame) => (Some(frame), crate::rrraw::state::Eval::STOCK),
            None => (None, crate::rrraw::begin_eval(reconstructs)),
        }
    } else {
        (None, crate::rrraw::state::Eval::STOCK)
    };
    let raw_route = boot_raw.is_some() || raw_eval.raw;
    let surface_key = boot_raw.filter(|frame| frame.token.knobs.guides).and_then(|_| crate::rrraw::guides::surfaces::capture_key());
    let mut raw_exit = RawExit::new(raw_eval != crate::rrraw::state::Eval::STOCK, crate::rrraw::evaluated);
    raw_exit.boot = boot_raw;
    let raw_reset = raw_eval.reset || (boot_raw.is_some() && crate::rrraw::state::boot_eval_reset());
    let reset = camera_cut || raw_reset;
    let dispatch_flags: u32 = read(desc, 0x1AC);
    if dispatch_flags != 0 && ctx.fsr.is_none() && ctx.xess.is_none() {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(flags = format_args!("{dispatch_flags:#x}"), "DLSS: a dispatch has FidelityFX flags DLSS has no input for (said once)");
        }
    }
    for (i, v) in render.iter().chain(&upscale).enumerate() {
        SIZES[i].store(*v, Relaxed);
    }
    // The render width over the output's, for `CMAC_MIP_BIAS=auto` (vodka `dlss.rs` `dispatch` at v0.5.5;
    // 2026-12-11).
    if upscale[0] > 0 && render[0] > 0 {
        crate::sampler::set_render_ratio(Some(render[0] as f32 / upscale[0] as f32));
    }
    {
        let mut j = JITTER.lock().unwrap_or_else(|e| e.into_inner());
        let j = j.get_or_insert([f32::MAX, f32::MIN, f32::MAX, f32::MIN]);
        *j = [j[0].min(jitter[0]), j[1].max(jitter[0]), j[2].min(jitter[1]), j[3].max(jitter[1])];
    }
    {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::debug!(
                render = format_args!("{}x{}", render[0], render[1]),
                upscale = format_args!("{}x{}", upscale[0], upscale[1]),
                jitter = format_args!("{} {}", jitter[0], jitter[1]),
                motion_scale = format_args!("{} {}", scale[0], scale[1]),
                frame_ms,
                pre_exposure,
                reset,
                exposure_given = !exposure.is_null(),
                upscaler = if ctx.fsr.is_some() {
                    "FSR"
                } else if ctx.xess.is_some() {
                    "XeSS"
                } else {
                    "DLSS"
                },
                "upscaler: the title's first upscaler dispatch"
            );
        }
    }
    #[cfg(feature = "diagnostics")]
    asked(
        Asked {
            resources: [color, depth, vectors, exposure, out].map(|r| r as usize),
            sizes: [render[0], render[1], upscale[0], upscale[1]],
            reset,
            sound: [pre_exposure.is_finite() && pre_exposure > 0.0, frame_ms.is_finite() && frame_ms > 0.0],
        },
        pre_exposure,
        frame_ms,
    );
    // F2's pictures (`CMAC_REC_PICTURES`): the colour as it is given, in
    // the state the description says (`FfxApiResource::state`, 0x28 into
    // the colour's).
    if crate::overlay::pictures::taking() {
        crate::overlay::pictures::take(title_list, color, read(desc, 0x40), render);
    }
    if let Some(fsr) = &ctx.fsr {
        return crate::fsr::dispatch(fsr, ctx.flags, desc, title_list);
    }
    // XeSS records into the title's host list where the dispatch stands, as
    // DLSS does (vodka 0.8.1 `dlss.rs` `dispatch`; 2026-12-19).
    if let Some(xess) = &ctx.xess {
        let mut code = FFX_ERROR;
        let mut ran = false;
        crate::list::with_state(title_list, |list, state| {
            ran = true;
            let asked = crate::xess::Dispatch {
                color,
                depth,
                vectors,
                exposure,
                output: out,
                jitter,
                vectors_scale: scale,
                render,
                upscale,
                pre_exposure,
                reset,
            };
            let Ok(recorded) = crate::xess::dispatch(xess, list, state, &asked) else {
                // (vodka 0.8.1, skuza-oss/vodka, GPL-3.0-or-later, 0e53bc9.)
                crate::dlssfg::missed_upscale(Some(title_list));
                return;
            };
            code = FFX_OK;
            crate::dlssfg::dispatched(
                list,
                title_list,
                &crate::dlssfg::Dispatched {
                    depth,
                    vectors,
                    render,
                    upscale,
                    vectors_scale: scale,
                    jitter: recorded.jitter,
                    reset: recorded.reset,
                    planes: [read(desc, 0x19C), read(desc, 0x1A0)],
                    fov: read(desc, 0x1A4),
                    depth_inverted: ctx.flags & FFX_DEPTH_INVERTED != 0,
                    vectors_jittered: ctx.flags & FFX_MV_JITTERED != 0,
                    vectors_at_output: ctx.flags & FFX_DISPLAY_RESOLUTION_MV != 0,
                },
            );
            crate::cardzones::own(list, crate::cardzones::AFTER_UPSCALER);
        });
        if !ran {
            xess.skipped();
            crate::dlssfg::missed_upscale(None);
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(
                    list = format_args!("{:#x}", title_list as usize),
                    "XeSS: a dispatch recorded nothing; the list the title named has no host list (said once)"
                );
            }
        }
        return code;
    }
    let Some(ngx) = NGX.get() else { return FFX_ERROR };
    let dispatch = ctx.dispatches.fetch_add(1, Relaxed).wrapping_add(1);
    let mut code = FFX_ERROR;
    let mut ran = false;
    let (title_color, title_depth, title_vectors) = (color, depth, vectors);
    // A camera cut: the G-buffer bindings noted before the newest fresh frame
    // are of the old view (`crate::rr`; vodka 0.8.1 `dispatch`, 2026-12-19).
    // Those of the newest are kept though a present fell between their
    // binding and this dispatch (vodka 5f2120c, skuza-oss/vodka,
    // GPL-3.0-or-later; 2026-12-22): keeping this frame's alone left none on
    // such a frame, and DLSS SR drew it. (With Ray Reconstruction off there
    // is nothing noted to keep or forget, as before.)
    if camera_cut {
        crate::rr::gbuffer::camera_cut(crate::queue::presented() + 1);
    }
    crate::list::with_state(title_list, |list, state| {
        ran = true;
        // The colour's host copy once, for the upscaler and Ray Reconstruction
        // both (vodka 0.8.1), and the depth's (2026-12-22).
        let color_res = input_resource(list, title_color).cloned();
        let depth_res = input_resource(list, title_depth).cloned();
        let found = (color_res.as_ref().map(Interface::as_raw), depth_res.as_ref().map(Interface::as_raw), input(list, vectors), output(list, out));
        let (Some(color), Some(depth), Some(vectors), Some(out)) = found else {
            SKIPPED.fetch_add(1, Relaxed);
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(
                    colour = found.0.is_some(),
                    depth = found.1.is_some(),
                    motion_vectors = found.2.is_some(),
                    output = found.3.is_some(),
                    "DLSS: a dispatch recorded nothing; a resource the title named has no host copy (false), and the \
                     output keeps what it had (said once; counted)"
                );
            }
            return;
        };
        let exposure = input(list, exposure);
        if exposure.is_none() {
            NO_EXPOSURE.fetch_add(1, Relaxed);
        }
        // The reactive mask's host copy, read as the other inputs are (vodka accc12a; 2026-12-11). None when
        // the title gives none or the switch is off: DLSS is then told of no mask, as before.
        //
        // With Ray Reconstruction ready the mask is read by the guides'
        // conversion too, joined there with the title's transparency mask
        // (vodka 2d46a58, 72a165b; see `mask_input`): each is moved to a
        // layout a shader reads where the title states another, and moved
        // back after the dispatch. Without it nothing here differs from before.
        let title_mask = reactive;
        let combine = reactive_wanted() && crate::rr::ready();
        let (title_reactive, restore_mask) = if combine {
            let state = (!title_mask.is_null() && crate::resource::host_side(title_mask).is_some())
                .then(|| read::<u32>(desc, MASK_STATE));
            let aliased = state.is_some() && crate::resource::alias_of(title_mask).is_some();
            mask_input(
                state,
                aliased,
                |from, to| crate::barriers::title_transition(list, title_mask as usize, u32::MAX, from, to),
                || input_resource(list, title_mask),
            )
        } else {
            (None, None)
        };
        let reactive = if combine {
            title_reactive.map(Interface::as_raw)
        } else if reactive_wanted() {
            input(list, reactive)
        } else {
            None
        };
        // The transparency mask, for the conversion alone. A repeated
        // resource already has the reactive input's transition.
        let transparency: This = if combine { resource(TRANSPARENCY_OFFSET) } else { std::ptr::null_mut() };
        let glass_state = (combine
            && transparency != title_mask
            && !transparency.is_null()
            && crate::resource::host_side(transparency).is_some())
        .then(|| read::<u32>(desc, TRANSPARENCY_STATE));
        let glass_aliased = glass_state.is_some() && crate::resource::alias_of(transparency).is_some();
        let (glass, restore_glass) = mask_input(
            glass_state,
            glass_aliased,
            |from, to| crate::barriers::title_transition(list, transparency as usize, u32::MAX, from, to),
            || input_resource(list, transparency),
        );
        let masks = rr_mask_pair(title_reactive, glass, |texture| {
            // SAFETY: the dispatch owns its title resources throughout recording.
            let format = rr_mask_format(&unsafe { texture.GetDesc() }, render)?;
            Some((texture.clone(), format))
        });
        let combining = masks.is_some();
        let masks: crate::rr::Masks = masks.unwrap_or_default();
        let raw = list.list.as_raw();
        // 2026-12-15: a size change can leave a larger context maximum.
        // Bound the NGX feature request without resizing a single dispatch.
        let wanted_render = feature_render(ctx.max_render, render, upscale);
        // With no exposure texture the feature finds the exposure.
        let auto_exposure = ctx.flags & FFX_AUTO_EXPOSURE != 0 || exposure.is_none();
        let planes: [f32; 2] = [read(desc, 0x19C), read(desc, 0x1A0)];
        let fov: f32 = read(desc, 0x1A4);
        let depth_inverted = ctx.flags & FFX_DEPTH_INVERTED != 0;
        // What was evaluated, by Ray Reconstruction or Super Resolution, and
        // whether its history restarted.
        let mut evaluated: Option<bool> = None;
        // Super Resolution beside Ray Reconstruction (vodka v0.9.0; 2026-12-22).
        let beside = keep::Dispatch { ngx, ctx, list, number: dispatch, out, target: out, asked: (wanted_render, upscale, auto_exposure) };

        // DLSS Ray Reconstruction in place of Super Resolution where it is
        // asked and this frame's G-buffer is found (`crate::rr`; vodka 0.8.1
        // `dispatch`, skuza-oss/vodka, GPL-3.0-or-later, 2026-12-19). Any
        // frame without it, or a refusal, falls back to Super Resolution.
        //
        // With Beer RR's raw reflections (`crate::rrraw`) both matrices are the trace's camera's, a left-handed pair,
        // where the trace is known, else the viewport's as such a pair: never one of each.
        let raw_depth = if boot_raw.is_some() { input_resource(list, title_depth) } else { None };
        let trace_camera =
            boot_raw.zip(raw_depth).and_then(|(frame, depth)| crate::rrraw::boot_trace_camera(frame, depth, render, title_jitter));
        let raw_matrices = raw_route.then(|| {
            let mut hint = None;
            let mut viewport_matrices =
                || *hint.get_or_insert_with(|| crate::dlssfg::camera_matrices(planes, fov, depth_inverted));
            trace_camera
                .and_then(|camera| {
                    note_raw_camera_origin(&camera, || viewport_matrices().map(|matrices| matrices[0]));
                    raw_trace_camera_matrices(camera, render, planes, fov, depth_inverted)
                })
                .or_else(viewport_matrices)
        });
        let raw_camera = raw_matrices
            .flatten()
            .map(|matrices| (matrices, trace_camera.unwrap_or_else(|| crate::rrraw::hit::Camera::from_lh(matrices))));
        let mut raw_hit_recorded = false;
        let mut reconstructed = false;
        // `CMAC_SHARPEN_DIRECT` (on; `0`: None at once, and every line below as before): a
        // texture of the sharpening's for the evaluation to write in place of the output, which
        // the sharpening pass then writes alone (`crate::sharpen`, "Without the copy"; 2026-12-22).
        // Nothing between an evaluation and the sharpening below reads `out`.
        let direct = crate::sharpen::prepare_dlss_target(list, out, ctx.flags & FFX_HDR != 0, upscale);
        let dlss_out = direct.as_ref().map_or(out, crate::sharpen::Direct::output);
        // The conversion's card time under a name of its own (nothing when no timer is on; 2026-12-22).
        crate::cardzones::own(list, "layer: Ray Reconstruction's guides (conversion)");
        let guides = match &raw_camera {
            // (Merged 2026-12-22: the stock guides with the scene's depth and the camera's planes.)
            _ if !raw_route => crate::rr::gather(list, render, ctx.flags, color_res.as_ref(), &masks, depth_res.as_ref(), planes),
            Some((_, camera)) => {
                let view = crate::rr::View::of_trace(camera);
                crate::rr::gather_raw(list, render, ctx.flags, color_res.as_ref(), &masks, depth_res.as_ref(), planes, view)
            }
            None => {
                // (Ours: the stock guides then, without the raw hit distance. Super Resolution, which larp-more-better
                // falls back to, does not clean the raw reflections at all.)
                raw_rr_failed(RR_NO_CAMERA, None);
                crate::rr::gather(list, render, ctx.flags, color_res.as_ref(), &masks, depth_res.as_ref(), planes)
            }
        };
        let had_guides = guides.is_some();
        // Only the conversion reads the transparency texture. SR retains
        // the original reactive input even if RR creation or evaluation fails.
        drop(restore_glass);
        if let Some(guides) = guides {
            let packed = Some(guides.packed);
            let sizes = [wanted_render, upscale, render];
            let let_go = *ctx.rr_let_go.lock().unwrap_or_else(|e| e.into_inner());
            // Never made to find its own exposure: it takes the title's, or
            // none (larp-more-better v0.8.1 `dlss.rs`
            // `resolve_exposure_contract`, GPL-3.0-or-later, by NVIDIA's guide
            // to Ray Reconstruction 5.0; 2026-12-22). Until then it had the
            // flag of the title's upscaler, as vodka v0.9.0 still has:
            // `CMAC_RR_AUTO_EXPOSURE=1` is that way back, read once.
            let own_exposure = crate::rr::finds_own_exposure(auto_exposure);
            let (feature, made_here) = feature_for(ngx, ctx, &ctx.rr_feature, &ctx.rr_refused, list, sizes, own_exposure, packed, let_go);
            if made_here && feature.is_some() {
                *ctx.rr_let_go.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            // Beer RR: the raw hit distance and the water and glass layers into the conversion's targets.
            let feature = match (feature, &raw_camera) {
                (Some(feature), Some((_, camera))) if raw_route => {
                    crate::cardzones::own(list, "layer: Beer RR's guides");
                    let written = guides.raw_targets().and_then(|(targets, albedo)| match boot_raw {
                        Some(frame) => {
                            let depth = raw_depth.ok_or("the raw evaluate has no scene depth")?;
                            let trace = crate::rrraw::boot_hit_trace(frame, depth, render, *camera)?;
                            crate::rrraw::record_surface_chain(
                                list, &trace, depth, albedo, targets, title_jitter, frame.token, surface_key,
                            )
                            .map(|()| true)
                        }
                        None => {
                            let depth = input_resource(list, title_depth);
                            Ok(crate::rrraw::guide_hit(list, depth, albedo, targets, render, title_jitter))
                        }
                    });
                    match written {
                        Ok(has_hit) => {
                            raw_hit_recorded = has_hit;
                            Some(feature)
                        }
                        Err(why) => {
                            if let Some(frame) = boot_raw {
                                crate::rrraw::state::boot_refused(frame, why);
                            }
                            raw_rr_failed(why, None);
                            state.after_foreign(list);
                            list.hold(Box::new(feature));
                            None
                        }
                    }
                }
                (feature, _) => feature,
            };
            if let Some(feature) = feature {
                crate::cardzones::own(list, "layer: DLSS Ray Reconstruction");
                let map = Map { params: feature.params as *mut Params, layout: ngx.layout };
                let (wtv, vtc) = match raw_camera {
                    Some(([wtv, vtc], _)) => (Some(wtv), Some(vtc)),
                    None => (
                        guides.view.map(|v| v.world_to_view),
                        // (Merged 2026-12-22: the camera's shape from its projection, as the stock guides have it.)
                        view_to_clip(planes, fov, camera_aspect(guides.view.map(|v| v.scale), render), depth_inverted),
                    ),
                };
                let hit = guides.hit.as_ref().filter(|_| !raw_route || raw_hit_recorded);
                // The guides' own first, which holds the title's masks too where the conversion could read
                // them (`combining`; vodka 2d46a58), else the title's.
                let generated = guides.reactive.as_ref().map(Interface::as_raw);
                let color = guides.color.as_ref().map_or(color, Interface::as_raw);
                let rr_reactive = if combining { generated.or(reactive) } else { reactive.or(generated) };
                let null = std::ptr::null_mut();
                let (result, rr_reset) = {
                    let _held = lock();
                    let now_us = crate::host::now_us();
                    let rr_reset = feature.history.needs_reset(dispatch, reset || crate::rr::switching(true), now_us);
                    map.set_resource(c"Color", color);
                    map.set_resource(c"Output", dlss_out);
                    map.set_resource(c"Depth", depth);
                    map.set_resource(c"MotionVectors", vectors);
                    map.set_resource(c"ExposureTexture", exposure.unwrap_or(null));
                    map.set_resource(c"DLSS.Input.Bias.Current.Color.Mask", rr_reactive.unwrap_or(null));
                    map.set_f32(c"Jitter.Offset.X", jitter[0]);
                    map.set_f32(c"Jitter.Offset.Y", jitter[1]);
                    map.set_f32(c"MV.Scale.X", if scale[0] == 0.0 { 1.0 } else { scale[0] });
                    map.set_f32(c"MV.Scale.Y", if scale[1] == 0.0 { 1.0 } else { scale[1] });
                    map.set_i32(c"Reset", i32::from(rr_reset));
                    map.set_f32(c"Sharpness", 0.0);
                    map.set_u32(c"DLSS.Render.Subrect.Dimensions.Width", render[0]);
                    map.set_u32(c"DLSS.Render.Subrect.Dimensions.Height", render[1]);
                    map.set_f32(c"DLSS.Pre.Exposure", sanitize_pre_exposure(pre_exposure));
                    map.set_f32(c"DLSS.Exposure.Scale", 1.0);
                    map.set_f32(c"FrameTimeDeltaInMsec", frame_ms);
                    map.set_resource(c"DLSS.Input.DiffuseAlbedo", guides.albedo.as_raw());
                    map.set_resource(c"DLSS.Input.SpecularAlbedo", guides.specular.as_raw());
                    map.set_resource(c"GBuffer.Normals", guides.normals.as_raw());
                    map.set_resource(c"GBuffer.Roughness", guides.roughness.as_ref().map_or(null, Interface::as_raw));
                    map.set_resource(c"DLSSD.SpecularHitDistance", hit.map_or(null, Interface::as_raw));
                    map.set_resource(c"GBuffer.SpecularMvec", guides.specular_mv.as_ref().map_or(null, Interface::as_raw));
                    map.set_pointer(c"WorldToViewMatrix", wtv.as_ref().map_or(std::ptr::null(), |m| m.as_ptr().cast()));
                    map.set_pointer(c"ViewToClipMatrix", vtc.as_ref().map_or(std::ptr::null(), |m| m.as_ptr().cast()));
                    // SAFETY: an open host list, a live Ray Reconstruction feature, its map and live guides.
                    let result = unsafe { (ngx.evaluate)(raw, feature.handle as *const c_void, map.params, std::ptr::null()) };
                    feature.history.evaluated(dispatch, result, now_us);
                    (result, rr_reset)
                };
                // NGX (and the guides' conversion) left the list in a state of its own.
                state.after_foreign(list);
                list.hold(Box::new(feature));
                if succeeded(result) {
                    crate::rr::note_evaluation(rr_reset, exposure.is_some());
                    crate::rr::took(true);
                    crate::rr::eval_succeeded();
                    evaluated = Some(rr_reset);
                    reconstructed = true;
                    beside.reconstructed(state, made_here);
                } else if raw_route {
                    // (Not counted towards giving Ray Reconstruction up: that is the stock guides' measure.)
                    raw_rr_failed("DLSSD evaluation failed", Some(result));
                } else {
                    crate::rr::eval_failed(result);
                }
            } else {
                if made_here || guides.converted {
                    state.after_foreign(list);
                }
                if raw_route {
                    raw_rr_failed("the Ray Reconstruction feature or its raw guides", None);
                } else {
                    crate::rr::creation_failed();
                }
            }
        }

        // A brief miss keeps the last picture and a menu gets a plain upscale, where no Super Resolution feature
        // stands ready; else, as before, Super Resolution draws the dispatch.
        let miss = if evaluated.is_some() {
            keep::Miss::Upscale
        } else {
            beside.missed(state, title_list, title_color, color_res.as_ref(), render, upscale)
        };
        if miss == keep::Miss::Plain {
            evaluated = Some(reset);
        }
        if evaluated.is_none() && miss != keep::Miss::Held {
            // Ray Reconstruction turned off (or given up): its feature and
            // guide textures go (vodka 0.8.1).
            // Nothing else lets it go: a frame DLSS SR draws for want of
            // guides (a menu, a camera cut) keeps the feature, its history
            // restarting when it is next evaluated (`crate::rr::not_ready`).
            if let Some(why) = crate::rr::why_not_ready() {
                let idle = ctx.rr_feature.lock().unwrap_or_else(|e| e.into_inner()).take();
                if idle.is_some() {
                    drop(idle);
                    crate::rr::release_guides();
                    *ctx.rr_let_go.lock().unwrap_or_else(|e| e.into_inner()) = Some(why);
                    // Said with its time: the settings line beside it has
                    // none, and the feature's next making was unexplained.
                    tracing::info!(
                        why,
                        dispatch,
                        "DLSS: the Ray Reconstruction feature and its guide textures were let go; they are made again when \
                         it is next used"
                    );
                }
            }
            // The feature for these sizes, made on this list if it is not yet.
            // NGX's creation records into the list (`make_feature`), failed or
            // not: the list's state is NGX's from then on.
            let sizes = [wanted_render, upscale, render];
            let (feature, made_here) = feature_for(ngx, ctx, &ctx.feature, &ctx.refused, list, sizes, auto_exposure, None, ctx.keep.sr_asked());
            let Some(feature) = feature else {
                if made_here {
                    // A failed creation may have set heaps, a root signature or
                    // a pipeline of NGX's: the title's next draw sets its own.
                    state.after_foreign(list);
                    crate::cardzones::own(list, crate::cardzones::AFTER_UPSCALER);
                }
                return;
            };
            crate::cardzones::own(list, "layer: upscaler (DLSS)");
            let map = Map { params: feature.params as *mut Params, layout: ngx.layout };
            crate::cardzones::own(list, CARD_UPSCALING);
            let (result, reset) = {
                let _held = lock();
                let now_us = crate::host::now_us();
                if feature.history.skipped(dispatch) && !reset {
                    // Said for the first few: a release build counts resets nowhere else.
                    static SAID: AtomicU64 = AtomicU64::new(0);
                    if SAID.fetch_add(1, Relaxed) < 3 {
                        tracing::info!(
                            dispatch,
                            "DLSS: history restarted, the upscaler did not get the dispatch before this one (said 3 times at most)"
                        );
                    }
                } else if feature.history.paused(now_us) && !reset {
                    // A pause or a menu (from Clancy e942f829, 2026-12-22).
                    static SAID: AtomicU64 = AtomicU64::new(0);
                    if SAID.fetch_add(1, Relaxed) < 3 {
                        tracing::info!(dispatch, "DLSS: history restarted after more than a second unused (said 3 times at most)");
                    }
                }
                // (Back from Ray Reconstruction: a history of its own to restart, vodka 0.8.1.)
                let reset = feature.history.needs_reset(dispatch, reset || crate::rr::switching(false), now_us);
                map.set_resource(c"Color", color);
                map.set_resource(c"Output", dlss_out);
                map.set_resource(c"Depth", depth);
                map.set_resource(c"MotionVectors", vectors);
                map.set_resource(c"ExposureTexture", exposure.unwrap_or(std::ptr::null_mut()));
                // Set each evaluation, null without one, so a mask of an earlier frame is never kept in the map
                // (vodka accc12a; 2026-12-11).
                map.set_resource(c"DLSS.Input.Bias.Current.Color.Mask", reactive.unwrap_or(std::ptr::null_mut()));
                map.set_f32(c"Jitter.Offset.X", jitter[0]);
                map.set_f32(c"Jitter.Offset.Y", jitter[1]);
                map.set_f32(c"MV.Scale.X", if scale[0] == 0.0 { 1.0 } else { scale[0] });
                map.set_f32(c"MV.Scale.Y", if scale[1] == 0.0 { 1.0 } else { scale[1] });
                map.set_i32(c"Reset", i32::from(reset));
                map.set_f32(c"Sharpness", 0.0);
                map.set_u32(c"DLSS.Render.Subrect.Dimensions.Width", render[0]);
                map.set_u32(c"DLSS.Render.Subrect.Dimensions.Height", render[1]);
                // (A NaN, infinite or negative one too, not only 0: vodka 9ce1d88, PR #151; 2026-12-10.)
                map.set_f32(c"DLSS.Pre.Exposure", sanitize_pre_exposure(pre_exposure));
                map.set_f32(c"DLSS.Exposure.Scale", 1.0);
                map.set_f32(c"FrameTimeDeltaInMsec", frame_ms);
                // SAFETY: an open host list, a live feature and its map.
                let result = unsafe { (ngx.evaluate)(raw, feature.handle as *const c_void, map.params, std::ptr::null()) };
                feature.history.evaluated(dispatch, result, now_us);
                (result, reset)
            };
            // NGX left the list in a state of its own.
            state.after_foreign(list);
            // The list's run needs the feature: released only after it.
            list.hold(Box::new(feature));
            if succeeded(result) {
                crate::rr::took(false);
                evaluated = Some(reset);
            } else {
                once_failed("evaluating", result);
            }
        }
        // The reactive mask back in the layout the title left it in (moved
        // only with Ray Reconstruction ready; an early return above drops it too).
        drop(restore_mask);
        if let Some(frame) = raw_exit.boot.take() {
            // (Without guides and with a picture it is a menu, a loading screen or a camera cut: not counted.)
            if had_guides || evaluated.is_none() {
                note_raw_upscaled(raw_hit_recorded && reconstructed);
            }
            list.after_signal(move |fence| {
                let submitted = fence.queue == crate::queues::GRAPHICS && fence.value != u64::MAX;
                crate::rrraw::state::boot_evaluated(frame, raw_hit_recorded && submitted, reconstructed && submitted, submitted);
            });
        }
        let outcome = evaluated.map(|_| reconstructed && (raw_hit_recorded || !raw_eval.raw));
        let counts_as_fallback = raw_exit.report(outcome);
        if evaluated.is_some() && rr_active() && (reconstructed || counts_as_fallback) {
            note_rr_evaluated(reconstructed);
        }
        if let Some(reset) = evaluated {
            EVALUATED.fetch_add(1, Relaxed);
            RESETS.fetch_add(u64::from(reset), Relaxed);
            code = FFX_OK;
            match direct {
                Some(direct) => crate::sharpen::record_from(list, state, direct, out, ctx.flags & FFX_HDR != 0),
                None => crate::sharpen::record(list, state, out, ctx.flags & FFX_HDR != 0),
            }
            // The frame's depth, motion vectors and camera, for the frame
            // generated at its present.
            crate::dlssfg::dispatched(
                list,
                title_list,
                &crate::dlssfg::Dispatched {
                    depth: title_depth,
                    vectors: title_vectors,
                    render,
                    upscale,
                    vectors_scale: scale,
                    jitter,
                    reset,
                    planes,
                    fov,
                    depth_inverted,
                    vectors_jittered: ctx.flags & FFX_MV_JITTERED != 0,
                    vectors_at_output: ctx.flags & FFX_DISPLAY_RESOLUTION_MV != 0,
                },
            );
        }
        crate::cardzones::own(list, crate::cardzones::AFTER_UPSCALER);
    });
    if !ran {
        SKIPPED.fetch_add(1, Relaxed);
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(
                list = format_args!("{:#x}", title_list as usize),
                "DLSS: a dispatch recorded nothing; the list the title named has no host list, and the output keeps \
                 what it had (said once; counted)"
            );
        }
    }
    code
}

// 2026-12-15: LarpCity ed28be4 (#6894, GPL-3.0-or-later). NGX can
// refuse an upscaling feature made for a render size above the output.
// Never shrink the current dispatch or change the player's chosen scale.
fn feature_render(max_render: [u32; 2], render: [u32; 2], output: [u32; 2]) -> [u32; 2] {
    std::array::from_fn(|i| max_render[i].min(output[i]).max(render[i]))
}

#[test]
fn dlss_feature_limits_follow_each_axis_across_output_changes() {
    let dispatch = [1712, 960];
    let output = [2560, 1440];
    assert_eq!(feature_render([3840, 2160], dispatch, output), output);
    assert_eq!(feature_render([1280, 720], dispatch, output), dispatch);
    assert_eq!(feature_render([1920, 2160], dispatch, output), [1920, 1440]);
    assert_eq!(feature_render(output, output, output), output);
    assert_eq!(feature_render(dispatch, [1280, 720], output), dispatch);
}

/// The title's pre-exposure where DLSS can use it (finite and above 0),
/// else 1: a NaN, an infinity, a 0 or a negative one would darken or blank
/// the picture DLSS hands back (only 0 was caught before). From vodka
/// (skuza-oss/vodka, GPL-3.0-or-later) 9ce1d88, its PR #151 by NAJEMWEHBE
/// (issue #88), ported 2026-12-10. No switch: only values DLSS cannot use
/// are changed.
fn sanitize_pre_exposure(pre_exposure: f32) -> f32 {
    if pre_exposure.is_finite() && pre_exposure > 0.0 { pre_exposure } else { 1.0 }
}

#[cfg(test)]
#[test]
fn a_pre_exposure_dlss_cannot_use_becomes_one() {
    // From vodka 9ce1d88 (PR #151), 2026-12-10.
    for bad in [0.0, -0.0, -2.5, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(sanitize_pre_exposure(bad), 1.0, "{bad}");
    }
    for good in [f32::MIN_POSITIVE, 0.25, 4.0] {
        assert_eq!(sanitize_pre_exposure(good), good);
    }
}

// Of Beer RR's part above; the first two from larp-more-better v0.8.1's `dlss.rs` (82a3657, GPL-3.0-or-later).
#[cfg(test)]
mod raw_tests {
    use super::*;

    thread_local! {
        static RAW_REPORTS: std::cell::RefCell<Vec<Option<bool>>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    fn record_raw_report(reconstructed: Option<bool>) -> bool {
        RAW_REPORTS.with(|reports| reports.borrow_mut().push(reconstructed));
        reconstructed == Some(true)
    }

    fn raw_reports() -> Vec<Option<bool>> {
        RAW_REPORTS.with(|reports| std::mem::take(&mut *reports.borrow_mut()))
    }

    #[test]
    fn rr_raw_evaluate_that_leaves_by_any_exit_reports_exactly_once() {
        let early_return = || {
            let _exit = RawExit::new(true, record_raw_report);
        };
        early_return();
        assert_eq!(raw_reports(), [None], "an exit that never reached the evaluate reports that nothing ran");

        let mut exit = RawExit::new(true, record_raw_report);
        assert!(exit.report(Some(true)));
        drop(exit);
        assert_eq!(raw_reports(), [Some(true)], "a reported evaluate is not reported again on the way out");

        let mut refused = RawExit::new(true, record_raw_report);
        assert!(!refused.report(Some(false)));
        drop(refused);
        assert_eq!(raw_reports(), [Some(false)]);

        drop(RawExit::new(false, record_raw_report));
        assert_eq!(raw_reports(), [], "the control: an evaluate that owes no report sends none");
        let mut stock = RawExit::new(false, record_raw_report);
        stock.report(Some(true));
        drop(stock);
        assert_eq!(raw_reports(), [Some(true)], "its own result still goes through the one report call");
    }

    #[test]
    fn rr_denoising_hands_back_to_stock_only_after_a_sustained_sr_fallback() {
        let mut runs = RrDenoiseRuns::new();
        for _ in 0..RR_STOCK_AFTER_FALLBACKS {
            assert!(runs.evaluated(false));
        }
        assert!(!runs.evaluated(false), "the fifth consecutive fallback restores the stock denoisers");
        for _ in 1..RR_RAW_AFTER_RECONSTRUCTIONS {
            assert!(!runs.evaluated(true));
        }
        assert!(runs.evaluated(true), "sixteen reconstructed frames bypass the stock denoisers again");

        let mut flicker = RrDenoiseRuns::new();
        for _ in 0..40 {
            for _ in 0..RR_STOCK_AFTER_FALLBACKS {
                assert!(flicker.evaluated(false));
            }
            assert!(flicker.evaluated(true), "a single RR frame resets the fallback run");
        }
    }

    /// (Of larp-more-better's `rr_camera_rejects_identity_fallback_uses_gpu_cbv_and_validates_degenerate_planes` the part
    /// that is here.)
    #[test]
    fn rr_raw_camera_matrices_are_finite_and_refuse_degenerate_planes_and_sizes() {
        let cam = crate::rrhit::GpuCamera {
            world_to_view_lh: [[0.0, 0.0, -1.0, 0.0], [-1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [10.0, -20.0, 30.0, 1.0]],
            scale: [1.0, 16.0 / 9.0],
        };
        assert!(gpu_camera_matrices(cam, [0, 1440], [0.1, 100.0], 1.0, true).is_none());
        assert!(gpu_camera_matrices(cam, [1920, 1080], [f32::NAN, 100.0], 1.0, true).is_none());
        let lh = gpu_camera_matrices(cam, [2560, 1440], [0.1, 1000.0], 1.0472, true).expect("a camera");
        assert_eq!(lh[0], cam.world_to_view_lh);
        assert!(lh[1].iter().flatten().all(|v| v.is_finite()));
        assert!(lh[1][0][0] > 0.0 && lh[1][1][1] > 0.0);
        assert_eq!(lh[1][2][3], 1.0, "a left-handed projection");
    }

    /// The sizes the raw chain takes a frame's extent from: none before a context has dispatched, none after the last
    /// one went.
    #[test]
    fn rr_raw_render_size_follows_the_live_contexts_and_their_last_dispatch() {
        let (a, b) = (0x7001_0000usize, 0x7002_0000usize);
        assert_eq!((live_sizes(), raw_render()), (None, None));
        register_live_context(a, [2560, 1440], [3840, 2160]);
        assert_eq!((live_sizes(), raw_render()), (None, Some([2560, 1440])), "before the first dispatch the context's");
        record_dispatched_sizes([1920, 1080], [3840, 2160]);
        record_dispatched_sizes([0, 1080], [3840, 2160]);
        assert_eq!(live_sizes(), Some(([2560, 1440], [3840, 2160])));
        assert_eq!(raw_render(), Some([1920, 1080]), "a dispatch without a size is not one");
        register_live_context(b, [1280, 720], [2560, 1440]);
        unregister_live_context(a);
        assert_eq!(raw_render(), Some([1920, 1080]));
        unregister_live_context(b);
        assert_eq!((live_sizes(), raw_render()), (None, None));
    }

    /// Off, nothing of it is kept or asked (the test process runs with `CMAC_RR_RAW` unset).
    #[test]
    fn rr_raw_off_holds_nothing_and_loses_nothing() {
        assert!(!crate::rrraw::armed() && !crate::rrraw::state::boot_mode() && !crate::rrraw::state::boot_surfaces());
        assert!(crate::rrraw::state::lost_reconstruction(), "nothing to lose");
        raw_resetting(false);
        raw_resetting(true);
        assert_eq!(crate::rrraw::begin_eval(true), crate::rrraw::state::Eval::STOCK);
    }
}

#[cfg(test)]
mod tests {
    use super::{GRID, History, MAX_TILES, lit_scale, parse_negate_jitter, parse_preset, scaled_size};

    #[test]
    fn a_reset_is_not_asked_for_while_the_title_loads() {
        assert!(super::asks_for_reset(true, || false), "in the world");
        assert!(!super::asks_for_reset(true, || true), "kept until the world is up");
        assert!(!super::asks_for_reset(false, || panic!("nothing changed: not even looked at")));
    }

    const NGX_SUCCESS: u32 = 1;
    const NGX_FAIL: u32 = 0xBAD0_0000;

    #[test]
    fn negate_jitter_flag_trims_environment_whitespace() {
        assert!(parse_negate_jitter(Some("negate")));
        assert!(parse_negate_jitter(Some(" negate \r\n")));
        assert!(!parse_negate_jitter(None));
        assert!(!parse_negate_jitter(Some("")));
        assert!(!parse_negate_jitter(Some("on")));
        assert!(!parse_negate_jitter(Some("negated")));
    }

    #[test]
    fn negate_jitter_word_ignores_case() {
        assert!(parse_negate_jitter(Some("NEGATE")));
        assert!(parse_negate_jitter(Some(" Negate\r")));
    }

    /// The render size for an output and a scale asked for.
    fn rendered(width: i32, height: i32, scale: f64) -> (i32, i32) {
        scaled_size(width, height, lit_scale(width, height, scale))
    }

    #[test]
    fn a_render_size_stays_within_the_tiles_the_lighting_lists() {
        // #6093: native at 5120x1440 was dark right of x = 4096.
        assert_eq!(rendered(5120, 1440, 1.0), (4096, 1152));
        assert_eq!(rendered(5120, 2880, 1.0), (4096, 2304));
        assert_eq!(rendered(7680, 2160, 2.0 / 3.0), (4096, 1152));
        for (width, height) in [(5120, 1440), (5120, 2160), (5120, 2880), (7680, 2160), (7680, 4320), (2160, 5120)] {
            for scale in [1.0, 0.95, 0.81, 0.8, 0.77, 0.58, 1.0 / 3.0] {
                let (w, h) = rendered(width, height, scale);
                let tile = [(w - 1) / GRID, (h - 1) / GRID];
                assert!(tile.iter().all(|&t| t < MAX_TILES), "{width}x{height} at {scale}: {w}x{h}");
                // What the title lists for the last tile reads back as it.
                let listed = tile[1] << 8 | tile[0];
                assert_eq!([listed & 0xff, listed >> 8], tile);
            }
        }
    }

    #[test]
    fn a_render_size_the_lighting_reaches_is_the_one_asked_for() {
        // The sizes #6093's log has for the modes under native.
        assert_eq!(rendered(5120, 1440, f64::from(0.77f32)), (3936, 1104));
        assert_eq!(rendered(5120, 1440, f64::from(2.0f32 / 3.0)), (3408, 960));
        assert_eq!(rendered(5120, 1440, f64::from(0.58f32)), (2976, 832));
        assert_eq!(rendered(5120, 1440, 0.5), (2560, 720));
        for (width, height) in [(1920, 1080), (2560, 1440), (3440, 1440), (3840, 2160)] {
            for scale in [1.0, 0.77, 0.5] {
                assert_eq!(lit_scale(width, height, scale), scale);
            }
        }
        assert_eq!(rendered(3840, 2160, 1.0), (3840, 2160));
    }

    #[test]
    fn a_missed_dispatch_resets_history_once() {
        let history = History::default();
        assert!(history.needs_reset(1, false, 0));
        history.evaluated(1, NGX_SUCCESS, 0);
        assert!(!history.needs_reset(2, false, 0));
        // Dispatch 2 has no host list or input, so NGX never sees it.
        assert!(history.needs_reset(3, false, 0));
        history.evaluated(3, NGX_SUCCESS, 0);
        assert!(!history.needs_reset(4, false, 0));
    }

    #[test]
    fn a_failed_camera_cut_is_retried_on_the_next_evaluation() {
        let history = History::default();
        history.evaluated(1, NGX_SUCCESS, 0);
        assert!(history.needs_reset(2, true, 0));
        history.evaluated(2, NGX_FAIL, 0);
        assert!(history.needs_reset(3, false, 0));
        history.evaluated(3, NGX_FAIL, 0);
        assert!(history.needs_reset(4, false, 0));
        history.evaluated(4, NGX_SUCCESS, 0);
        assert!(!history.needs_reset(5, false, 0));
        assert!(History::default().needs_reset(5, false, 0));
    }

    #[test]
    fn only_a_history_a_dispatch_does_not_follow_counts_as_skipped() {
        let history = History::default();
        // A new feature and one whose evaluation failed have no history to skip from.
        assert!(!history.skipped(1));
        history.evaluated(1, NGX_SUCCESS, 0);
        assert!(!history.skipped(2));
        assert!(history.skipped(3));
        history.evaluated(3, NGX_FAIL, 0);
        assert!(!history.skipped(4));
    }

    // From Clancy (ka1qux/clancy-larp, GPL-3.0-or-later) e942f829; 2026-12-22.
    #[test]
    fn a_history_unused_for_over_a_second_restarts_once() {
        let history = History::default();
        assert!(!history.paused(5_000_000), "no history: nothing to restart from a pause");
        assert!(history.needs_reset(1, false, 0));
        history.evaluated(1, NGX_SUCCESS, 0);
        assert!(!history.needs_reset(2, false, 16_000));
        history.evaluated(2, NGX_SUCCESS, 16_000);
        // Exactly a second later: kept.
        assert!(!history.needs_reset(3, false, 1_016_000));
        assert!(!history.paused(1_016_000));
        history.evaluated(3, NGX_SUCCESS, 1_016_000);
        // A pause: dispatch 4 follows dispatch 3, but over a second later.
        assert!(history.paused(2_016_001));
        assert!(history.needs_reset(4, false, 2_016_001));
        history.evaluated(4, NGX_SUCCESS, 2_016_001);
        // Only the first after the pause.
        assert!(!history.needs_reset(5, false, 2_032_001));
    }

    #[test]
    fn a_pause_is_measured_on_a_clock_that_never_goes_back() {
        use super::{LastRun, PAUSE_US, stale_at};
        // Never stamped: no pause, whatever the time.
        assert!(!stale_at(0, 0));
        assert!(!stale_at(0, u64::MAX));
        // Stamps hold the microseconds plus one.
        assert!(!stale_at(1, PAUSE_US));
        assert!(stale_at(1, PAUSE_US + 1));
        // Stamped by another thread after this one read the clock: no pause.
        assert!(!stale_at(5_000_001, 1_000));
        let last = LastRun::default();
        assert!(!last.stale(u64::MAX));
        last.ran(u64::MAX);
        assert!(!last.stale(u64::MAX), "a stamp at the clock's end does not wrap to never");
        // The host's clock does not go back.
        let first = crate::host::now_us();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let second = crate::host::now_us();
        assert!(second >= first + 1_000, "{first} then {second}");
        last.ran(first);
        assert!(!last.stale(second));
        assert!(last.stale(first + PAUSE_US + 1));
    }

    #[test]
    fn the_dlss_preset_is_a_letter_or_a_number_ngx_knows_else_refused() {
        // Unset or blank: M, nothing to say.
        for value in [None, Some(""), Some("  "), Some("\t")] {
            assert_eq!(parse_preset(value), Ok(13), "{value:?}");
        }
        assert_eq!(parse_preset(Some("L")), Ok(12));
        assert_eq!(parse_preset(Some(" k ")), Ok(11));
        assert_eq!(parse_preset(Some("13")), Ok(13));
        assert_eq!(parse_preset(Some("0")), Ok(0));
        assert_eq!(parse_preset(Some("15")), Ok(15));
        // Refused, with the trimmed value for the warning: the caller asks M.
        assert_eq!(parse_preset(Some("Z")), Err("Z"));
        assert_eq!(parse_preset(Some(" z ")), Err("z"));
        assert_eq!(parse_preset(Some("KL")), Err("KL"));
        assert_eq!(parse_preset(Some("16")), Err("16"));
        assert_eq!(parse_preset(Some("99")), Err("99"));
        assert_eq!(parse_preset(Some("-1")), Err("-1"));
        assert_eq!(parse_preset(Some("1.5")), Err("1.5"));
    }
}

/// The report's line (diagnostics builds): what was counted since the last.
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) {
    if NGX.get().is_none()
        && !crate::fsr::ready(crate::ffx::Library::Amd)
        && !crate::fsr::ready(crate::ffx::Library::Ditto)
        && !crate::xess::loaded()
    {
        return;
    }
    let per = |v: &AtomicU64| v.swap(0, Relaxed) as f64 / frames;
    let jitter = JITTER.lock().unwrap_or_else(|e| e.into_inner()).take();
    let jitter = jitter.map_or("none".to_owned(), |j| format!("x {:.3}..{:.3}, y {:.3}..{:.3}", j[0], j[1], j[2], j[3]));
    let s: Vec<u32> = SIZES.iter().map(|v| v.load(Relaxed)).collect();
    let pre = PRE_EXPOSURE.lock().unwrap_or_else(|e| e.into_inner()).take();
    let pre = pre.map_or("none".to_owned(), |(p, bad)| format!("{}..{}, {bad} not finite", p[0], p[1]));
    let fsr = crate::fsr::report(frames);
    let xess = crate::xess::report(frames);
    tracing::debug!(
        "  upscaler (CMAC_UPSCALER) per frame: DLSS {:.2} evaluated, {:.2} failed, {:.2} resets, {:.2} dispatches \
         with nothing recorded (no host list or resource), {:.2} without an exposure texture; {fsr}; {xess}; queries {:.2} \
         phase counts, {:.2} jitters, {:.2} memory, {:.2} other; jitter passed {jitter}; pre-exposure passed {pre}; \
         last render {}x{}, output {}x{}; since the start {} DLSS features made, {} released, {} mode picks answered \
         with FidelityFX",
        per(&EVALUATED),
        per(&FAILED),
        per(&RESETS),
        per(&SKIPPED),
        per(&NO_EXPOSURE),
        per(&QUERIES[0]),
        per(&QUERIES[1]),
        per(&QUERIES[2]),
        per(&QUERIES[3]),
        s[0],
        s[1],
        s[2],
        s[3],
        CREATED.load(Relaxed),
        RELEASED.load(Relaxed),
        FORCED.load(Relaxed),
    );
}
