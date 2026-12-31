//! Frame generation between the title's presented frames, by one of two
//! generators: NVIDIA's DLSS frame generation, or AMD's FSR frame
//! generation ([`crate::fsrfg`]). How many frames are generated to each of
//! the title's (none, or one to five: 2x to 6x) and by which
//! generator are asked for at any time ([`ask`], [`ask_generator`], from the
//! layer's settings: at the start and from its menu), within what the
//! generator offers ([`offered`]: DLSS what the card's driver says, up to
//! five, FSR one); off until
//! asked. Unless one is named, DLSS generates where NGX offers frame
//! generation, else FSR where AMD's runtime does. Either generator works
//! with either of the layer's upscalers: both answer the title's upscaler
//! dispatch, which gives frame generation its inputs.
//!
//! DittoSR's generator ([`Generator::Ditto`]) is the FSR path
//! ([`crate::fsrfg`]) on DittoSR's runtime ([`crate::ffx::Library::Ditto`]),
//! one frame to each of the title's. It is named, never the default.
//!
//! DLSS's feature is NGX's frame generation, made and evaluated through the
//! same core the upscaler uses ([`crate::dlss`]); nothing of NVIDIA's is
//! linked. FSR's context is made and driven through AMD's runtime
//! ([`crate::ffx`]). Both write into the same pictures of ours, and need
//! the same three things of each of the title's frames:
//!
//! - its depth and motion vectors, which the title names in its upscaler
//!   dispatch and may write again before its present: [`dispatched`] copies
//!   them, in the title's list where the dispatch stands, into textures of
//!   ours;
//! - its camera, read from the title's viewport record at the same point
//!   (through what `apps/cmac` set with [`set_camera_source`]);
//! - its final picture, which is what the title presents: [`present`].
//!
//! The title records a frame's dispatch, submits its lists and presents on
//! different threads, and it records the next frame while this one is still
//! to be presented; so what [`dispatched`] gathers waits by title list until
//! that list is submitted ([`submitted`], on the thread that also presents).
//!
//! At a present the frames between the last picture and this one are generated on a list
//! of ours and the first is shown at once; the others and the title's own picture, kept
//! in a texture of ours, are shown at even steps of the title's frame time by a thread of
//! ours ([`pacer`]). At 2x an early next present waits for the kept picture's time before
//! reusing its textures; from 3x up it never waits.
//!
//! Where the title presents more planes than its picture (`crate::planes`:
//! its interface, of another size), frames are generated from the picture
//! alone, at its own size. The other planes are copied into textures of
//! ours at the present, since the title draws into its own again before
//! the last of the frame's pictures is shown, and every picture shown is
//! drawn over the window with those copies blended over it: the generated
//! ones carry the interface of the frame they lead up to, and no interface
//! goes through the generation.
//!
//! A count asked for is taken at the title's next present ([`switch`]),
//! the one point where nothing of ours is between two of its frames but
//! what still waits to be shown of the last, which every present catches
//! up with:
//!
//! - on: the presenting side ([`Presenting`]) is made there and the pacer
//!   started; inputs gathered before are let go, so the first frame
//!   generated to is one whose dispatch was copied after; the feature is
//!   made at the first frame with inputs;
//! - off: what waits of the last frame is caught up with, the input copies
//!   are released, and the presenting side, the feature and our pictures go
//!   once our lists have run, not waited for; the title's presents go the plain way, as
//!   in a run that never had frame generation;
//! - from one count to another: the feature stays, since the count is
//!   given to it with each evaluation (`DLSSG.MultiFrameCount`), not at its
//!   making; our pictures are made again for the new count and its next
//!   evaluation starts anew;
//! - from one generator to the other: the other's feature is made at the
//!   next frame with inputs, and the one before goes once the lists that
//!   named it have run; the generation starts anew.
//!
//! A generator given up after failures ([`give_up`]) goes off at the next
//! present and stays off: a count asked of it later is not taken, and
//! [`offered`] says why; unless one is named, the other generates if it
//! can. A feature a generator refuses to make is not asked of it again
//! for the same picture, render size and flags; it steps aside meanwhile,
//! and the other does not take over.
//!
//! A generator the card had no memory for goes off as well, but only rests
//! ([`rest`]): it comes back by itself, a few times, each later than the last.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_FENCE_FLAG_NONE, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_NONE,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_RENDER_TARGET,
    D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATES, ID3D12CommandAllocator, ID3D12Fence,
    ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGISwapChain3;
use windows::core::Interface;

use crate::dlss::{Map, Params, init_result_text, result_text, succeeded};
use crate::gdfg::mudvision;
pub(crate) use crate::gdfg::mudvision::{PresentingMv, SlideSources};
use crate::host::{Host, HostList, transition};
use crate::object::This;

/// GDFG's side of the presenting: the AMD engine's pacing, gap frames, compute lane, Anti-Lag 2 marks and
/// shot key, for [`Generator::Gdfg`] alone (lane gdfg2; ported from Mudskipper's AMD engine).
mod gdfg_side;

/// `NVSDK_NGX_Feature_FrameGeneration`.
const NGX_FEATURE_FRAME_GENERATION: i32 = 11;

// Our `MOST_GENERATED` below stayed 3 then; 5 since 2026-12-22.
/// `NVSDK_NGX_Result_FAIL_InvalidParameter`.
const NGX_INVALID_PARAMETER: u32 = 0xBAD0_0005;
const NGX_OUT_OF_CARD_MEMORY: u32 = 0xBAD0_000D;

/// The most frames generated to one of the title's (a 6x rate). It was 3 (4x) until
/// 2026-12-22: 5x and 6x What is generated stays within what each generator says it gives
/// ([`offered`], and DLSS-G's own word through Streamline, `crate::slfg`).
pub(crate) const MOST_GENERATED: u32 = 5;

/// The state our input copies are in between the lists that use them.
const INPUT_REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;

/// The state our pictures (the kept frame and the generated ones) are in
/// between the lists that use them: the two they are shown from, a copy
/// where a picture has the window's size and nothing lies over it, a draw
/// where not.
const PICTURE_REST: D3D12_RESOURCE_STATES =
    D3D12_RESOURCE_STATES(D3D12_RESOURCE_STATE_COPY_SOURCE.0 | D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0);

/// The state our copies of the planes over the picture are in between the
/// lists that use them: the one they are drawn from.
const OVER_REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;

/// Evaluations that fail in a row before a generator is given up for the
/// run.
const FAILURES_TO_GIVE_UP: u32 = 8;

/// The frames FSR generates to one of the title's: the one between two of
/// them (`frame-interpolation.md`).
const FSR_MOST: u32 = 1;

/// What generates the frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Generator {
    /// NVIDIA's, through NGX.
    Dlss,
    /// AMD's, through its FidelityFX runtime ([`crate::fsrfg`]).
    Fsr,
    /// The layer's own, from the title's motion vectors ([`crate::mvfg`]).
    Mvfg,
    /// DittoSR's, through its runtime, on the same path as AMD's.
    Ditto,
    /// Mudskipper's AMD engine's own, from the title's motion vectors, depth and camera ([`crate::gdfg`]; GDFG,
    /// game data frame generation): its passes and shader as there. The default where DLSS cannot generate (an AMD card; 2026-12-22).
    Gdfg,
}

impl Generator {
    const ALL: [Generator; 5] = [Generator::Dlss, Generator::Fsr, Generator::Mvfg, Generator::Ditto, Generator::Gdfg];

    fn index(self) -> usize {
        self as usize
    }

    pub fn name(self) -> &'static str {
        match self {
            Generator::Dlss => "DLSS",
            Generator::Fsr => "FSR",
            Generator::Mvfg => "MVFG",
            Generator::Ditto => "DittoSR",
            Generator::Gdfg => "GDFG",
        }
    }

    /// What the card's time in its generation goes under
    /// (`crate::cardzones`).
    fn card_name(self) -> &'static str {
        match self {
            Generator::Dlss => "layer: DLSS frame generation",
            Generator::Fsr => "layer: FSR frame generation",
            Generator::Mvfg => "layer: MVFG frame generation",
            Generator::Ditto => "layer: DittoSR frame generation",
            Generator::Gdfg => "layer: GDFG frame generation",
        }
    }

    /// The FidelityFX runtime of a generator on the FSR path.
    fn library(self) -> crate::ffx::Library {
        match self {
            Generator::Ditto => crate::ffx::Library::Ditto,
            _ => crate::ffx::Library::Amd,
        }
    }
}

/// The count last given to [`ask`].
static ASKED: AtomicU32 = AtomicU32::new(0);

/// The generator last given to [`ask_generator`]: 1 DLSS, 2 FSR, 3 MVFG,
/// 4 DittoSR, 5 GDFG, 0 the default.
static ASKED_GENERATOR: AtomicU32 = AtomicU32::new(0);

/// [`prepare`]'s findings by generator: the most frames it generates to one
/// of the title's, or why it is not there.
static OFFERED: [OnceLock<Result<u32, String>>; 5] = [const { OnceLock::new() }; 5];

/// The versions of FSR frame generation AMD's runtime offers on the card,
/// newest first; and the one it runs for the last context made.
static FSR_VERSIONS: OnceLock<Vec<String>> = OnceLock::new();
static FSR_RUNS: Mutex<Option<String>> = Mutex::new(None);

/// Why a generator was given up for the run, once it was.
static GAVE_UP: [OnceLock<String>; 5] = [const { OnceLock::new() }; 5];

/// The pauses of the generators that memory was refused to ([`rest`]), and whether there
/// ever was one: until then nobody asks.
static RESTS: [Mutex<Rest>; 5] = [const { Mutex::new(Rest { times: 0, until: None }) }; 5];
static RESTED: AtomicBool = AtomicBool::new(false);

/// The first pause; each in a row is twice as long as the one before.
const FIRST_REST: Duration = Duration::from_secs(5);

/// The most in a row (the last 160 s): with one more the generator is given up.
const MOST_RESTS: u32 = 6;

/// A refusal this long after a pause is no longer in a row with it.
const REST_FORGOTTEN: Duration = Duration::from_secs(60);

struct Rest {
    /// Pauses in a row.
    times: u32,
    until: Option<Instant>,
}

impl Rest {
    /// Refused at `now`: how long the pause that begins is; none after too many in a row.
    fn refused(&mut self, now: Instant) -> Option<Duration> {
        let in_a_row = self.until.is_some_and(|until| now.saturating_duration_since(until) < REST_FORGOTTEN);
        self.times = if in_a_row { self.times + 1 } else { 1 };
        if self.times > MOST_RESTS {
            return None;
        }
        let pause = FIRST_REST * (1 << (self.times - 1));
        self.until = Some(now + pause);
        Some(pause)
    }

    /// What is left of the pause at `now`, if it is not over.
    fn left(&self, now: Instant) -> Option<Duration> {
        self.until.and_then(|until| until.checked_duration_since(now)).filter(|left| !left.is_zero())
    }
}

/// What is left of `generator`'s pause, if it rests now.
fn rests(generator: Generator) -> Option<Duration> {
    if !RESTED.load(Relaxed) {
        return None;
    }
    held(&RESTS[generator.index()]).left(Instant::now())
}

/// The card had no memory for what `generator` needs (`what`): it goes off at the title's
/// next present, which lets go of what it holds, and on again after a pause. Given up only
/// after too many in a row.
fn rest(generator: Generator, what: &str) {
    let pause = held(&RESTS[generator.index()]).refused(Instant::now());
    let Some(pause) = pause else {
        give_up(generator, format_args!("{what}, also after {MOST_RESTS} pauses"), || None);
        return;
    };
    RESTED.store(true, Relaxed);
    tracing::warn!(
        "{} frame generation: {what}; tried again in {} s, the title's frames are presented as they are until then",
        generator.name(),
        pause.as_secs()
    );
}

/// The list that makes `generator`'s frames did not run. The next one may (memory was short,
/// say), so it rests as where memory is refused it, no more often in a row than there.
fn list_did_not_run(generator: Generator) {
    rest(generator, "a list of ours did not run");
}

/// Frame generation does without [`prepare`] only where the layer does not
/// answer the title's upscaler.
const NO_UPSCALER: &str =
    "the layer does not answer the title's upscaler, and the frame's depth and motion vectors come from its dispatch";

const NO_CAMERA_HOOK: &str = "no hook for this build (the title's viewport records): no camera";

/// Why `generator` has no answer of [`prepare`]'s: the layer does not answer
/// the title's upscaler. Where that is because the generator's own runtime
/// is not there (no `fsr\` or `dlss\` folder, as with an UPDATE package
/// extracted alone), that is what is said: it is what the user can mend.
fn not_prepared(generator: Generator) -> String {
    let upscaler = match generator {
        Generator::Dlss => Some(crate::dlss::DLSS),
        Generator::Fsr => Some(crate::dlss::FSR),
        Generator::Ditto => Some(crate::dlss::DITTO),
        Generator::Mvfg | Generator::Gdfg => None,
    };
    no_upscaler(upscaler.and_then(crate::dlss::why_missing))
}

/// [`not_prepared`]'s words, by why the generator's runtime is not there.
fn no_upscaler(runtime: Option<&str>) -> String {
    match runtime {
        Some(why) => format!("its runtime is not there ({why}), so the layer does not answer the title's upscaler"),
        None => NO_UPSCALER.to_owned(),
    }
}

/// `generator` can generate in this run.
fn can(generator: Generator) -> bool {
    GAVE_UP[generator.index()].get().is_none() && matches!(OFFERED[generator.index()].get(), Some(Ok(_)))
}

/// The most frames `generator` can generate to one of the title's, or why
/// it cannot in this run.
fn offered_by(generator: Generator) -> Result<u32, String> {
    if let Some(why) = GAVE_UP[generator.index()].get() {
        return Err(format!("given up for the rest of the run: {why}"));
    }
    // Cmac's clearer message when nothing was prepared (merged 2026-12-09);
    // its MFG unlocker's limit (`crate::mfg`) is not ported, as before.
    OFFERED[generator.index()].get().cloned().unwrap_or_else(|| Err(not_prepared(generator)))
}

/// Whether DLSS frame generation can generate in this run (an RTX 40 or 50
/// card with its model, nothing given up). For the settings menu, which
/// offers FSR's frame generation on an NVIDIA card only where DLSS's cannot
/// (an RTX 20 or 30 card; 2026-12-11: each maker's card is offered its own
/// settings).
pub fn dlss_generates() -> bool {
    can(Generator::Dlss)
}

/// The generator [`ask_generator`] named; unless it named one, [`auto_choice`].
fn chosen() -> Generator {
    match ASKED_GENERATOR.load(Relaxed) {
        1 => Generator::Dlss,
        2 => Generator::Fsr,
        3 => Generator::Mvfg,
        4 => Generator::Ditto,
        5 => Generator::Gdfg,
        _ => auto_choice(can(Generator::Dlss), can(Generator::Gdfg)),
    }
}

/// The generator with none named: DLSS where it can generate (an NVIDIA RTX 40 or 50 card), else GDFG
/// where it can (any card: an AMD card's), else DLSS (its reason said). Never FSR's frame generation
/// (2026-12-22); FSR's is had only by naming it (`CMAC_FRAME_GENERATOR=fsr`). Pure.
fn auto_choice(dlss: bool, gdfg: bool) -> Generator {
    if !dlss && gdfg { Generator::Gdfg } else { Generator::Dlss }
}

/// The generator that generates when frames are asked for, and the most
/// frames it can generate to one of the title's (DLSS and MVFG 1 to 5, FSR 1); or
/// why there is no frame generation in this run (no upscaler of the
/// layer's, no camera hook, an old driver, no AMD runtime, given up after
/// failures, ...).
pub fn offered() -> Result<(Generator, u32), String> {
    let generator = chosen();
    offered_by(generator).map(|most| (generator, most)).map_err(|why| {
        if ASKED_GENERATOR.load(Relaxed) == 0 {
            let gdfg = offered_by(Generator::Gdfg).err().unwrap_or_default();
            format!("DLSS: {why}; GDFG: {gdfg}")
        } else {
            format!("{}: {why}", generator.name())
        }
    })
}

/// Asks for `count` frames generated to each of the title's (0: off), from
/// any thread at any time; taken at the title's next present. What will be
/// generated: `count` within what [`offered`] says, 0 where it offers none.
pub fn ask(count: u32) -> u32 {
    ASKED.store(count.min(MOST_GENERATED), Relaxed);
    wanted().1
}

/// Asks for a generator (1 DLSS, 2 FSR, 3 MVFG, 4 DittoSR, 5 GDFG; `None`: the
/// default, DLSS where it can generate, else GDFG), from any thread at any
/// time; taken at the title's next present.
pub fn ask_generator(which: Option<u32>) {
    ASKED_GENERATOR.store(generator_number(which), Relaxed);
}

/// The stored number of an asked generator: 1 to 5 as asked, anything else
/// the default (0), as the match here said. The code checker's automatic
/// `unwrap_or_default` would have kept 5 and up, so it was taken back for
/// this form (2026-12-07).
fn generator_number(which: Option<u32>) -> u32 {
    which.filter(|n| (1..=5).contains(n)).unwrap_or(0)
}

/// For the settings menu: how frame generation stands against what was
/// asked for, and which generator generates; empty while none is asked for.
pub fn status() -> String {
    // Intel's swap chain generates in this run (`crate::xefg`, asked for at the start with
    // `CMAC_XESS_FG`): the menu's frame generation rows wait for a run without it.
    if crate::xefg::presents() {
        let said = match crate::xefg::status() {
            Some((version, shown)) => cmac_core::i18n::format("status.fg_xess_active", &[&version, &shown]),
            None => cmac_core::i18n::text("status.fg_xess_waiting").to_owned(),
        };
        // The multiplier Intel capped it to, where lower than asked.
        return match crate::xefg::capped() {
            Some((asked, cap)) => format!("{said} {}", cmac_core::i18n::format("status.fg_xess_capped", &[&asked, &cap])),
            None => said,
        };
    }
    let asked = asked();
    if asked == 0 {
        return String::new();
    }
    if let Some(said) = crate::slfg::status() {
        return said;
    }
    let (generator, most) = match offered() {
        Ok(found) => found,
        Err(why) => return cmac_core::i18n::format("status.not_there", &[&why]),
    };
    if let Some(left) = rests(generator) {
        let why = format!("{}: the card could not do it, tried again in {} s", generator.name(), left.as_secs() + 1);
        return cmac_core::i18n::format("status.not_there", &[&why]);
    }
    // The layer's upscaler, whose dispatch gives the inputs: as the title
    // was last told, without fixing what it is told first.
    if !crate::dlss::on() {
        return cmac_core::i18n::text("status.fg_needs_upscaler").to_owned();
    }
    let count = asked.min(most);
    let mut said = if (running(), generated_each()) != (Some(generator), count) {
        cmac_core::i18n::format("status.fg_next_present", &[&generator.name()])
    } else {
        match generator {
            Generator::Dlss => cmac_core::i18n::format("status.fg_dlss_active", &[&count, &(count + 1)]),
            Generator::Fsr => cmac_core::i18n::format("status.fg_fsr_active", &[&count, &(count + 1), &fsr_version()]),
            Generator::Mvfg => cmac_core::i18n::format("status.fg_mvfg_active", &[&count, &(count + 1)]),
            Generator::Ditto => cmac_core::i18n::format("status.fg_ditto_active", &[&count, &(count + 1)]),
            // (Mud-Vision's slides in place of GDFG's frames: up to as many as its slide cap.)
            Generator::Gdfg if mudvision::on() => {
                cmac_core::i18n::format("menu.fg.mud_vision", &[&mudvision::switches::slide_cap(asked)])
            }
            Generator::Gdfg => cmac_core::i18n::format("status.fg_gdfg_active", &[&count, &(count + 1)]),
        }
    };
    if asked > most {
        said.push(' ');
        said.push_str(&cmac_core::i18n::format("status.fg_most", &[&(most + 1)]));
    }
    said
}

/// The version of FSR frame generation that runs: the one AMD's runtime
/// named for the last context made, else the newest it offers, which it
/// makes unless told otherwise.
fn fsr_version() -> String {
    held(&FSR_RUNS).clone().unwrap_or_else(|| {
        FSR_VERSIONS.get().and_then(|v| v.first()).map_or_else(|| "?".to_owned(), |v| format!("{v} (offered)"))
    })
}

/// What was asked for. (Also Frame Warp's test for Streamline's generation, `crate::host`.)
pub(crate) fn asked() -> u32 {
    ASKED.load(Relaxed)
}

/// The generator asked for, and the count asked for within what it offers (0 while it
/// rests: the other one does not take over for a pause).
fn wanted() -> (Generator, u32) {
    let generator = chosen();
    match OFFERED[generator.index()].get() {
        Some(Ok(most)) if can(generator) && rests(generator).is_none() => (generator, asked().min(*most)),
        _ => (generator, 0),
    }
}

/// Whether a generator of the layer's own is asked for and can run now: what a plain swap
/// chain made now gets a queue of its own for.
pub(crate) fn own_wanted() -> bool {
    wanted().1 != 0
}

/// Whether the presents of the layer's own frame generation are paced for a
/// single queue (`CMAC_FG_MIDFRAME`, [`midframe_on`]): then a plain swap
/// chain gets no queue of its own by itself (`crate::present_queue::wanted`).
pub(crate) fn paced_for_one_queue() -> bool {
    midframe_on()
}

/// The frames generated to each of the title's as of its last present (0:
/// off), and the generator (its index and one; 0: off); changed only by
/// [`switch`], under the lock of [`PRESENTING`], which holds a presenting
/// side exactly while they are not 0.
static GENERATED_EACH: AtomicU32 = AtomicU32::new(0);
static RUNNING: AtomicU32 = AtomicU32::new(0);

/// The frames generated to each of the title's now (0: off).
pub fn generated_each() -> u32 {
    GENERATED_EACH.load(Relaxed)
}

/// The title's frames in a row presented with nothing generated for them
/// (no upscaler inputs: the map, the pause menu; or a refusal), set back to
/// 0 by a frame that is generated. Added 2026-12-09 for the frame cap
/// ([`generating_now`]).
static PASSED_OVER: AtomicU32 = AtomicU32::new(0);

/// After this many frames in a row with nothing generated, the cap counts
/// no generated frames (about a tenth of a second at 30): one frame without
/// a camera does not move the cap, a map opened does (2026-12-09).
const PASSED_OVER_FOR_FULL_RATE: u32 = 4;

/// The frames generated to each of the title's as the frame cap counts them
/// (`crate::frame`): [`generated_each`] while frames are generated, 0 once
/// [`PASSED_OVER_FOR_FULL_RATE`] frames in a row had none. Added 2026-12-09:
/// with the cap at 60 and 2x the game rendered 30 and showed 60, but the map
/// (which gives the upscaler nothing, so nothing is generated for it) was
/// held at 30 rendered and showed 30, unlike the game. Now the map
/// renders at the cap itself, and the first generated
/// frame after it puts the game back to 30 rendered.
pub fn generating_now() -> u32 {
    counted(generated_each(), PASSED_OVER.load(Relaxed))
}

/// [`generating_now`] for `each` generated and `passed_over` frames in a row
/// without (2026-12-09).
fn counted(each: u32, passed_over: u32) -> u32 {
    if passed_over >= PASSED_OVER_FOR_FULL_RATE { 0 } else { each }
}

/// One more of the title's frames presented with nothing generated
/// ([`PASSED_OVER`], 2026-12-09).
fn passed_over() {
    let _ = PASSED_OVER.fetch_update(Relaxed, Relaxed, |n| Some(n.saturating_add(1)));
}

/// The generator that generates now.
pub fn running() -> Option<Generator> {
    Generator::ALL.into_iter().find(|g| g.index() as u32 + 1 == RUNNING.load(Relaxed))
}

/// Whether a generator of the layer's, or DLSS-G through Streamline, runs now or will
/// (also across a menu's pause). A request that cannot be served, or one while the
/// title's own upscaler answers, is none: the title's flips are then paced as without
/// frame generation.
pub(crate) fn generator_effective() -> bool {
    running().is_some()
        || (!crate::xefg::on()
            && crate::dlss::on()
            && (wanted().1 != 0 || (crate::slfg::live() && asked() != 0)))
}

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The title's camera for the frame it is drawing: its camera matrix (rows
/// right, up, back and position in the world; a point of the camera's
/// space times the matrix is the point in the world) and its projection's
/// near and far distance, vertical field of view in degrees and aspect.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub matrix: [[f32; 4]; 4],
    pub near: f32,
    pub far: f32,
    pub fov_degrees: f32,
    pub aspect: f32,
}

static CAMERA_SOURCE: OnceLock<fn() -> Option<Camera>> = OnceLock::new();

/// Sets what reads the title's camera on the thread that records its
/// upscaler dispatch. Without one no frame is generated.
pub fn set_camera_source(source: fn() -> Option<Camera>) {
    let _ = CAMERA_SOURCE.set(source);
}

/// What [`dispatched`] reads of the title at the moment of its upscaler
/// dispatch, taken there for a dispatch that is recorded later
/// (`crate::list::defer_rr_evaluate`, with Beer RR alone).
#[derive(Clone, Copy)]
pub(crate) struct TitleFrameInputs {
    camera: Option<Camera>,
    consumed: crate::framewarp::ConsumedInput,
}

thread_local! {
    static TITLE_FRAME_INPUTS: std::cell::Cell<Option<TitleFrameInputs>> = const { std::cell::Cell::new(None) };
}

impl TitleFrameInputs {
    pub(crate) fn capture() -> Self {
        Self { camera: title_camera(), consumed: crate::framewarp::snapshot_consumed() }
    }

    /// Runs `run` with these in place of what the title has by then.
    pub(crate) fn replay<T>(self, run: impl FnOnce() -> T) -> T {
        let previous = TITLE_FRAME_INPUTS.replace(Some(self));
        let result = run();
        TITLE_FRAME_INPUTS.set(previous);
        result
    }
}

fn title_camera() -> Option<Camera> {
    match TITLE_FRAME_INPUTS.get() {
        Some(kept) => kept.camera,
        None => CAMERA_SOURCE.get().and_then(|read| read()),
    }
}

/// The title's viewport camera as the left-handed pair `[world to view, view
/// to clip]` (`+Z` forward), if it is the camera the dispatch names.
pub(crate) fn camera_matrices(planes: [f32; 2], fov: f32, depth_inverted: bool) -> Option<[[[f32; 4]; 4]; 2]> {
    let view = View::of_dispatch(&title_camera()?, planes, fov, depth_inverted)?;
    // (`View` looks down its negative third axis: that axis is turned round in both.)
    let world_to_view = view.from_world.map(|[x, y, z, w]| [x, y, -z, w]);
    let mut to_clip = view.to_clip;
    to_clip[2] = to_clip[2].map(|v| -v);
    Some([single(&world_to_view), single(&to_clip)])
}

/// Upper bound on far-plane distance when a title uses an infinite or very large far plane.
const FAR_LIMIT: f64 = 1e30;

/// Left-handed row-vector perspective (`+X` right, `+Y` up, `+Z` forward), its inverse and the far plane used.
/// Depth maps to `[0, 1]` (or `[1, 0]` when `depth_inverted` is true).
pub(crate) fn perspective_lh(near: f64, far: f64, fov: f64, aspect: f64, depth_inverted: bool) -> Option<(M4, M4, f32)> {
    if !(near.is_finite()
        && !far.is_nan()
        && near > 0.0
        && near < far.min(FAR_LIMIT)
        && fov.is_finite()
        && fov > 0.01
        && fov < 3.1
        && aspect.is_finite()
        && aspect > 0.1
        && aspect < 10.0)
    {
        return None;
    }
    let sy = 1.0 / (fov * 0.5).tan();
    let sx = sy / aspect;
    let (a, b) = match (far >= FAR_LIMIT, depth_inverted) {
        (false, false) => (far / (far - near), -near * far / (far - near)),
        (false, true) => (-near / (far - near), near * far / (far - near)),
        (true, false) => (1.0, -near),
        (true, true) => (0.0, near),
    };
    let to_clip = [[sx, 0.0, 0.0, 0.0], [0.0, sy, 0.0, 0.0], [0.0, 0.0, a, 1.0], [0.0, 0.0, b, 0.0]];
    let from_clip = [[1.0 / sx, 0.0, 0.0, 0.0], [0.0, 1.0 / sy, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0 / b], [0.0, 0.0, 1.0, -a / b]];
    if !to_clip.iter().chain(&from_clip).flatten().all(|v| v.is_finite()) {
        return None;
    }
    Some((to_clip, from_clip, far.min(FAR_LIMIT) as f32))
}

/// Asks each generator whether it is there, and keeps the answers for
/// [`offered`]: NGX, once [`crate::dlss::prepare`] made it ready, and AMD's
/// runtime, once [`crate::ffx::prepare`] loaded it. The lines to print:
/// each generator's answer, and what frame generation starts with.
pub fn prepare() -> Vec<String> {
    let mut lines = Vec::new();
    for generator in Generator::ALL {
        let found = OFFERED[generator.index()]
            .get_or_init(|| match generator {
                Generator::Dlss => available_dlss(),
                Generator::Fsr => available_fsr(),
                Generator::Mvfg => available_mvfg(),
                Generator::Ditto => available_ditto(),
                Generator::Gdfg => available_gdfg(),
            })
            .clone();
        let name = generator.name();
        lines.push(match found {
            Ok(most) => format!(
                "frame generation by {name} available: at most {most} generated to each frame of the title ({}x){}",
                most + 1,
                match generator {
                    Generator::Dlss | Generator::Mvfg | Generator::Ditto | Generator::Gdfg => String::new(),
                    Generator::Fsr => format!("; versions {}", FSR_VERSIONS.get().map_or(String::new(), |v| v.join(", "))),
                }
            ),
            Err(why) => format!("frame generation by {name} not there: {why}"),
        });
    }
    let ((generator, start), asked) = (wanted(), asked());
    let name = generator.name();
    lines.push(format!(
        "frame generation {}; changed in the layer's menu, made at the first present it is on for",
        match start {
            0 => "off at the start".to_owned(),
            n if n < asked => format!("by {name} at the start, {n} generated to each frame ({}x; asked {}x)", n + 1, asked + 1),
            n => format!("by {name} at the start, {n} generated to each frame ({}x)", n + 1),
        },
    ));
    lines
}

/// The most frames NGX's feature generates to one of the title's, or why
/// it is not there.
fn available_dlss() -> Result<u32, String> {
    let ngx = crate::dlss::ngx().ok_or("NGX is not ready (DLSS's line says why)")?;
    if CAMERA_SOURCE.get().is_none() {
        return Err(NO_CAMERA_HOOK.to_owned());
    }
    let _held = crate::dlss::lock();
    let mut caps = std::ptr::null_mut();
    // SAFETY: the core's export; it writes the map's pointer.
    let result = unsafe { (ngx.capability)(&mut caps) };
    if !succeeded(result) || caps.is_null() {
        return Err(format!(
            "NGX gave no capability parameters ({})",
            result_text(result)
        ));
    }
    let map = Map { params: caps, layout: ngx.layout };
    let available = map.get_i32(c"FrameGeneration.Available");
    let old_driver = map.get_i32(c"FrameGeneration.NeedsUpdatedDriver");
    let init_result = map.get_i32(c"FrameGeneration.FeatureInitResult");
    let driver = (map.get_u32(c"FrameGeneration.MinDriverVersionMajor"), map.get_u32(c"FrameGeneration.MinDriverVersionMinor"));
    let most = map.get_u32(c"DLSSG.MultiFrameCountMax");
    // SAFETY: a map from the capability call, which the caller destroys.
    unsafe { (ngx.destroy)(caps) };
    if old_driver.is_some_and(|v| v != 0) {
        return Err(format!("frame generation needs a newer driver (at least {:?}.{:?})", driver.0, driver.1));
    }
    if available != Some(1) {
        return Err(format!(
            "frame generation is not available (FrameGeneration.Available {available:?}, FeatureInitResult \
             {}; the model nvngx_dlssg.dll is looked for in {})",
            init_result_text(init_result),
            models_place(crate::dlss::model_folder().is_some())
        ));
    }
    if let Some(note) = count_note(most, crate::dlss::model_folder().is_some(), dlssg_version) {
        tracing::info!("{note}");
    }
    Ok(held_to_most(most))
}

/// What a generator reports as its most generated frames (`None`: it reports none),
/// within what the layer generates at all: 1 to [`MOST_GENERATED`]. A driver that reports
/// more is held to five (6x), one that reports none or 0 makes one (2x), as another port
/// does (its `available_dlss`, and `num_frames_to_generate_max.clamp(1, 5)` under
/// Streamline).
pub(crate) fn held_to_most(reported: Option<u32>) -> u32 {
    reported.unwrap_or(1).clamp(1, MOST_GENERATED)
}

#[cfg(test)]
#[test]
fn a_reported_most_is_held_to_one_to_five() {
    assert_eq!(MOST_GENERATED, 5, "6x is the highest rate, as in More Better v0.8.1");
    assert_eq!(held_to_most(None), 1, "no word: one frame (2x)");
    assert_eq!(held_to_most(Some(0)), 1);
    for most in 1..=5 {
        assert_eq!(held_to_most(Some(most)), most);
    }
    assert_eq!(held_to_most(Some(6)), 5);
    assert_eq!(held_to_most(Some(u32::MAX)), 5);
}

/// Where NGX looks for the model `nvngx_dlssg.dll`, as a message says it:
/// `folder_named` is whether `CMAC_DLSS_PATH` names a model folder
/// (`crate::dlss::model_folder`); without one NGX has the program's own.
fn models_place(folder_named: bool) -> &'static str {
    let named = folder_named;
    if named {
        "the model folder CMAC_DLSS_PATH"
    } else {
        "cmac.exe's folder, as CMAC_DLSS_PATH names no model folder"
    }
}

/// What is said where NGX reports no maximum of generated frames and 1 is
/// taken: `most` is its `DLSSG.MultiFrameCountMax`, none where it has none.
/// Nothing where it reports one. `folder_named` is as for [`models_place`];
/// `dlssg_version` gives what is said of the model's version
/// ([`dlssg_version`]), and is asked only for a note.
fn count_note(
    most: Option<u32>,
    folder_named: bool,
    dlssg_version: impl FnOnce() -> String,
) -> Option<String> {
    most.is_none().then(|| {
        format!(
            "frame generation by DLSS: NGX reports no maximum number of generated frames \
             (DLSSG.MultiFrameCountMax), so at most 1 is generated to each frame of the title (2x)\n  3x and up may \
             need a newer nvngx_dlssg.dll in {}; {}",
            models_place(folder_named),
            dlssg_version()
        )
    })
}

/// The file version of a program file (a DLL), as its version resource
/// holds it: major, minor, build and revision. Read from the resource's
/// `VS_FIXEDFILEINFO`, found by its signature with the structure version
/// 1.0 behind it (`verrsrc.h`); the signature alone is also in the code of
/// a file that reads version resources itself.
fn file_version(file: &[u8]) -> Option<[u16; 4]> {
    // The signature, then the structure's version where the whole is sought.
    let start = [0xFEEF_04BD_u32.to_le_bytes(), 0x0001_0000_u32.to_le_bytes()].concat();
    let at = file.windows(start.len()).position(|w| w == start)?;
    let u32_at = |at: usize| Some(u32::from_le_bytes(file.get(at..at + 4)?.try_into().ok()?));
    let (most, least) = (u32_at(at + 8)?, u32_at(at + 12)?);
    Some([
        (most >> 16) as u16,
        most as u16,
        (least >> 16) as u16,
        least as u16,
    ])
}

/// Formats a 4-part DLL file version (`VS_FIXEDFILEINFO`) as
/// `major.minor.build.revision`.
fn format_version(version: [u16; 4]) -> String {
    format!("{}.{}.{}.{}", version[0], version[1], version[2], version[3])
}

/// A DLL loaded in this process: its full path and its `VS_FIXEDFILEINFO` file
/// version.
#[cfg_attr(test, derive(Clone))]
struct LoadedDll {
    path: String,
    version: [u16; 4],
}

/// Queries the loaded module `name` for its on-disk path and `VS_FIXEDFILEINFO`
/// version, pinning the module handle with `GetModuleHandleExW` while reading
/// its path. Returns `None` if the module is not loaded, its path is truncated,
/// or its version resource cannot be read.
fn loaded_dll_path_and_version(name: &str) -> Option<(std::ffi::OsString, [u16; 4])> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleExW};
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let mut module = std::ptr::null_mut();
    // SAFETY: null-terminated module name and valid out-pointer; increments refcount on success.
    if unsafe { GetModuleHandleExW(0, wide.as_ptr(), &mut module) } == 0 || module.is_null() {
        return None;
    }
    let mut path = [0u16; 1024];
    // SAFETY: pinned module handle and buffer of the length given.
    let length =
        unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) } as usize;
    // SAFETY: releases the reference acquired by GetModuleHandleExW above.
    unsafe { FreeLibrary(module) };
    // The whole buffer: a path cut short.
    let path = path
        .get(..length)
        .filter(|p| !p.is_empty() && p.len() < 1024)?;
    let os_path = std::ffi::OsString::from_wide(path);
    let version = file_version(&std::fs::read(&os_path).ok()?)?;
    Some((os_path, version))
}

/// Queries the loaded module `name` for its display path and version (used only
/// on `0xbad00005` failure diagnostics).
fn loaded_dll_info(name: &str) -> Option<LoadedDll> {
    let (os_path, version) = loaded_dll_path_and_version(name)?;
    Some(LoadedDll {
        path: os_path.to_string_lossy().into_owned(),
        version,
    })
}

/// Whether the loaded `nvngx_dlss.dll` and `nvngx_dlssg.dll` 4-part file
/// versions differ.
fn version_mismatch(sr_ver: [u16; 4], fg_ver: [u16; 4]) -> bool {
    sr_ver != fg_ver
}

/// Warning text when loaded `nvngx_dlss.dll` and `nvngx_dlssg.dll` versions
/// disagree after `0xbad00005` (`InvalidParameter`); `None` when all four
/// version components match.
fn version_mismatch_warning(
    sr: &LoadedDll,
    fg: &LoadedDll,
    model_folder: Option<&str>,
    on_wine: bool,
) -> Option<String> {
    if !version_mismatch(sr.version, fg.version) {
        return None;
    }
    let place = match model_folder {
        Some(folder) => format!("the DLSS model folder ({folder}) or cmac.exe's folder"),
        None => "cmac.exe's folder (or a folder named by CMAC_DLSS_PATH)".to_owned(),
    };
    let wine_note = if on_wine {
        "; under Wine/Proton, the host NVIDIA driver's Wine copy of nvngx_dlssg.dll can shadow or mismatch a bundled nvngx_dlss.dll"
    } else {
        ""
    };
    Some(format!(
        "DLSS frame generation: nvngx_dlss.dll ({sr_ver} at {sr_path}) and nvngx_dlssg.dll \
         ({fg_ver} at {fg_path}) have mismatched versions; mismatched DLSS / DLSS-G DLLs can \
         fail evaluation with 0xbad00005 (InvalidParameter); place a matching pair in {place} \
         (NGX searches cmac.exe's folder before the model folder; if 0xbad00005 recurs after \
         restarting, re-check the loaded paths reported here{wine_note})",
        sr_ver = format_version(sr.version),
        sr_path = sr.path,
        fg_ver = format_version(fg.version),
        fg_path = fg.path,
    ))
}

/// State for the one-shot `0xbad00005` DLL version mismatch check.
///
/// Retains already-read metadata for either DLL across retries so a loaded DLL
/// is not re-read from disk on repeated `0xbad00005` failures while the
/// companion DLL is absent, and stops all probing once both DLLs have been
/// compared.
struct VersionMismatchCheck {
    done: bool,
    sr: Option<LoadedDll>,
    fg: Option<LoadedDll>,
}

impl VersionMismatchCheck {
    const fn new() -> Self {
        Self {
            done: false,
            sr: None,
            fg: None,
        }
    }

    fn evaluate<F, M>(
        &mut self,
        mut lookup: F,
        model_folder: M,
        on_wine: bool,
    ) -> Option<([u16; 4], [u16; 4], String)>
    where
        F: FnMut(&str) -> Option<LoadedDll>,
        M: FnOnce() -> Option<String>,
    {
        if self.done {
            return None;
        }
        if self.sr.is_none() {
            self.sr = lookup("nvngx_dlss.dll");
        }
        if self.fg.is_none() {
            self.fg = lookup("nvngx_dlssg.dll");
        }
        let (Some(sr), Some(fg)) = (&self.sr, &self.fg) else {
            return None;
        };
        self.done = true;
        let sr_ver = sr.version;
        let fg_ver = fg.version;
        let folder = model_folder();
        let message = version_mismatch_warning(sr, fg, folder.as_deref(), on_wine);
        self.sr = None;
        self.fg = None;
        message.map(|msg| (sr_ver, fg_ver, msg))
    }
}

/// Checks once (only after an `InvalidParameter` / `0xbad00005` evaluation
/// failure) whether loaded `nvngx_dlss.dll` and `nvngx_dlssg.dll` have
/// mismatched versions, emitting at most one warning per run. Caches
/// already-read per-module metadata across retries if only one DLL is loaded,
/// and does zero work on healthy runs.
fn warn_if_dlss_version_mismatch() {
    static CHECKED: AtomicBool = AtomicBool::new(false);
    static STATE: Mutex<VersionMismatchCheck> = Mutex::new(VersionMismatchCheck::new());
    if CHECKED.load(Acquire) {
        return;
    }
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let warning = state.evaluate(loaded_dll_info, crate::dlss::model_folder, crate::host::on_wine());
    if state.done {
        CHECKED.store(true, Release);
    }
    drop(state);
    if let Some((sr_ver, fg_ver, message)) = warning {
        tracing::warn!(
            sr_version = %format_version(sr_ver),
            fg_version = %format_version(fg_ver),
            "{message}"
        );
    }
}

/// What a message says of the version of DLSS frame generation's model,
/// `nvngx_dlssg.dll`: `loaded` is the version of the file the process has
/// loaded by that name, `in_folder` that of the file in the model folder.
/// NGX may load a model from elsewhere (one it downloaded, under a name of
/// its own), so only a loaded file's version is said to be the one in use.
fn dlssg_version_said(loaded: Option<[u16; 4]>, in_folder: Option<[u16; 4]>) -> String {
    match (loaded, in_folder) {
        (Some(version), _) => {
            format!("the nvngx_dlssg.dll loaded is version {}", format_version(version))
        }
        (None, Some(version)) => format!(
            "the nvngx_dlssg.dll in the model folder is version {}; NGX may have loaded another",
            format_version(version)
        ),
        (None, None) => {
            "no nvngx_dlssg.dll is loaded by that name or in the model folder: its version is not known".to_owned()
        }
    }
}

/// [`dlssg_version_said`] of this process and its model folder; the
/// folder's file is read only where none is loaded.
fn dlssg_version() -> String {
    const FILE: &str = "nvngx_dlssg.dll";
    let in_folder = || {
        let folder = crate::dlss::model_folder()?;
        file_version(&std::fs::read(std::path::Path::new(&folder).join(FILE)).ok()?)
    };
    let loaded = loaded_dll_path_and_version(FILE).map(|(_, version)| version);
    let in_folder = if loaded.is_none() { in_folder() } else { None };
    dlssg_version_said(loaded, in_folder)
}

#[cfg(test)]
mod dlssg_version_tests {
    use super::{
        LoadedDll, NO_UPSCALER, VersionMismatchCheck, count_note, dlssg_version,
        dlssg_version_said, file_version, format_version, models_place, no_upscaler,
        version_mismatch, version_mismatch_warning,
    };

    /// A `VS_FIXEDFILEINFO` up to its file version.
    fn fixed(structure: u32, version: [u16; 4]) -> Vec<u8> {
        let [major, minor, build, revision] = version.map(u32::from);
        [
            0xFEEF_04BD,
            structure,
            (major << 16) | minor,
            (build << 16) | revision,
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect()
    }

    /// #4191: with no `fsr\` folder the menu said only that the layer does
    /// not answer the title's upscaler, not that the runtime is missing.
    #[test]
    fn a_generator_not_prepared_says_why_its_runtime_is_not_there() {
        let said = no_upscaler(Some("no fsr/amd_fidelityfx_loader_dx12.dll"));
        assert!(said.starts_with("its runtime is not there (no fsr/amd_fidelityfx_loader_dx12.dll)"), "{said}");
        assert_eq!(no_upscaler(None), NO_UPSCALER);
    }

    #[test]
    fn a_file_version_is_read_from_the_version_resource() {
        let mut file = vec![0x4D, 0x5A, 0x90, 0x00, 0x03];
        file.extend(fixed(0x0001_0000, [310, 2, 1, 0]));
        file.extend([0u8; 16]);
        assert_eq!(file_version(&file), Some([310, 2, 1, 0]));
    }

    /// The driver's `nvngx_dlssg.dll` 310.2.1 has the signature three times
    /// in its code before its resource, each with other bytes behind it.
    #[test]
    fn the_signature_in_code_before_the_resource_is_passed_over() {
        let mut file = fixed(0x00D8_850F, [442, 0, 18432, 0]);
        file.extend([0xCC; 3]);
        file.extend(fixed(0x0001_0000, [310, 9, 16, 0]));
        assert_eq!(file_version(&file), Some([310, 9, 16, 0]));
    }

    #[test]
    fn a_file_without_a_version_resource_has_no_version() {
        assert_eq!(file_version(b"MZ, and nothing of a version"), None);
        assert_eq!(file_version(&fixed(0x00D8_850F, [442, 0, 18432, 0])), None);
        // The resource cut short of its version.
        assert_eq!(
            file_version(&fixed(0x0001_0000, [310, 2, 1, 0])[..12]),
            None
        );
        assert_eq!(file_version(&[]), None);
    }

    #[test]
    fn the_loaded_file_is_the_one_whose_version_is_said_to_be_in_use() {
        let said = dlssg_version_said(Some([310, 2, 1, 0]), Some([310, 9, 16, 0]));
        assert_eq!(said, "the nvngx_dlssg.dll loaded is version 310.2.1.0");
    }

    #[test]
    fn the_folders_file_is_not_said_to_be_the_one_in_use() {
        let said = dlssg_version_said(None, Some([310, 9, 16, 0]));
        assert_eq!(
            said,
            "the nvngx_dlssg.dll in the model folder is version 310.9.16.0; NGX may have loaded another"
        );
    }

    #[test]
    fn no_file_found_is_said_so() {
        let said = dlssg_version_said(None, None);
        assert_eq!(
            said,
            "no nvngx_dlssg.dll is loaded by that name or in the model folder: its version is not known"
        );
    }

    /// Whatever this process and its environment have, one of the three is said.
    #[test]
    fn something_is_said_of_this_process() {
        let said = dlssg_version();
        assert!(said.contains("nvngx_dlssg.dll"), "{said}");
    }

    #[test]
    fn a_missing_most_count_is_noted_with_the_models_version() {
        let note = count_note(None, true, || {
            "the nvngx_dlssg.dll loaded is version 310.2.1.0".to_owned()
        })
        .expect("a note");
        assert!(
            note.contains("at most 1 is generated to each frame of the title (2x)"),
            "{note}"
        );
        assert!(note.starts_with("frame generation by DLSS: "), "{note}");
        assert!(note.contains("DLSSG.MultiFrameCountMax"), "{note}");
        assert!(
            note.contains("3x and up may need a newer nvngx_dlssg.dll"),
            "{note}"
        );
        assert!(
            note.ends_with(
                "in the model folder CMAC_DLSS_PATH; the nvngx_dlssg.dll loaded is version 310.2.1.0"
            ),
            "{note}"
        );
    }

    #[test]
    fn without_a_model_folder_the_note_names_the_programs_own() {
        let note =
            count_note(None, false, || "its version is not known".to_owned()).expect("a note");
        assert!(
            note.ends_with(
                "nvngx_dlssg.dll in cmac.exe's folder, as CMAC_DLSS_PATH names no model folder; its version is not known"
            ),
            "{note}"
        );
        assert!(!note.contains("the model folder CMAC_DLSS_PATH"), "{note}");
    }

    #[test]
    fn the_models_place_is_the_folder_named_or_the_programs_own() {
        assert_eq!(models_place(true), "the model folder CMAC_DLSS_PATH");
        assert_eq!(
            models_place(false),
            "cmac.exe's folder, as CMAC_DLSS_PATH names no model folder"
        );
    }

    #[test]
    fn a_most_count_ngx_reports_is_not_noted_and_no_file_is_read() {
        for most in [1, 3] {
            assert_eq!(
                count_note(Some(most), true, || panic!("the version was asked for")),
                None
            );
            assert_eq!(
                count_note(Some(most), false, || panic!("the version was asked for")),
                None
            );
        }
    }

    #[test]
    fn format_version_joins_all_four_parts() {
        assert_eq!(format_version([310, 9, 16, 0]), "310.9.16.0");
        assert_eq!(format_version([310, 2, 1, 0]), "310.2.1.0");
        assert_eq!(format_version([3, 7, 20, 4]), "3.7.20.4");
    }

    #[test]
    fn matching_dlss_versions_are_not_mismatched() {
        assert!(!version_mismatch([310, 9, 16, 0], [310, 9, 16, 0]));
        assert!(!version_mismatch([3, 7, 20, 4], [3, 7, 20, 4]));
    }

    #[test]
    fn differing_dlss_and_dlssg_versions_are_mismatched() {
        assert!(version_mismatch([310, 9, 16, 0], [310, 2, 1, 0]));
        assert!(version_mismatch([310, 9, 16, 0], [310, 9, 15, 0]));
        assert!(version_mismatch([310, 9, 16, 0], [310, 9, 16, 1]));
        assert!(version_mismatch([3, 7, 20, 0], [310, 2, 1, 0]));
    }

    #[test]
    fn version_mismatch_warning_names_both_paths_versions_and_remediation() {
        let sr = LoadedDll {
            path: r"Z:\cmac\dlss\nvngx_dlss.dll".to_owned(),
            version: [310, 9, 16, 0],
        };
        let fg_old = LoadedDll {
            path: r"C:\windows\system32\nvngx_dlssg.dll".to_owned(),
            version: [310, 2, 1, 0],
        };
        let fg_same = LoadedDll {
            path: r"Z:\cmac\dlss\nvngx_dlssg.dll".to_owned(),
            version: [310, 9, 16, 0],
        };

        assert_eq!(
            version_mismatch_warning(&sr, &fg_same, Some(r"Z:\cmac\dlss"), true),
            None
        );

        let warned_wine = version_mismatch_warning(&sr, &fg_old, Some(r"Z:\cmac\dlss"), true)
            .expect("mismatch warning on Wine");
        assert!(warned_wine.contains("310.9.16.0"), "{warned_wine}");
        assert!(warned_wine.contains("310.2.1.0"), "{warned_wine}");
        assert!(warned_wine.contains(&sr.path), "{warned_wine}");
        assert!(warned_wine.contains(&fg_old.path), "{warned_wine}");
        assert!(warned_wine.contains("0xbad00005"), "{warned_wine}");
        assert!(warned_wine.contains(r"Z:\cmac\dlss"), "{warned_wine}");
        assert!(warned_wine.contains("Wine/Proton"), "{warned_wine}");

        let warned_win = version_mismatch_warning(&sr, &fg_old, None, false)
            .expect("mismatch warning on native Windows");
        assert!(warned_win.contains("cmac.exe's folder"), "{warned_win}");
        assert!(warned_win.contains("CMAC_DLSS_PATH"), "{warned_win}");
        assert!(!warned_win.contains("Wine/Proton"), "{warned_win}");
    }

    #[test]
    fn mismatch_check_caches_present_dll_across_retries_until_companion_loads() {
        use std::cell::Cell;

        let sr = LoadedDll {
            path: r"Z:\cmac\dlss\nvngx_dlss.dll".to_owned(),
            version: [310, 9, 16, 0],
        };
        let fg = LoadedDll {
            path: r"C:\windows\system32\nvngx_dlssg.dll".to_owned(),
            version: [310, 2, 1, 0],
        };

        let mut check = VersionMismatchCheck::new();
        let sr_lookups = Cell::new(0usize);
        let fg_lookups = Cell::new(0usize);
        let fg_loaded = Cell::new(false);

        let lookup = |name: &str| match name {
            "nvngx_dlss.dll" => {
                sr_lookups.set(sr_lookups.get() + 1);
                Some(sr.clone())
            }
            "nvngx_dlssg.dll" => {
                fg_lookups.set(fg_lookups.get() + 1);
                fg_loaded.get().then(|| fg.clone())
            }
            other => panic!("unexpected module query: {other}"),
        };

        // First two retries: only nvngx_dlss.dll is loaded. It must be read once and cached.
        assert!(check.evaluate(lookup, || panic!("folder queried early"), true).is_none());
        assert!(check.evaluate(lookup, || panic!("folder queried early"), true).is_none());
        assert!(!check.done);
        assert_eq!(sr_lookups.get(), 1);
        assert_eq!(fg_lookups.get(), 2);

        // Third retry: companion DLL loads; cached SR metadata is reused and warning fires once.
        fg_loaded.set(true);
        let (sr_ver, fg_ver, msg) = check
            .evaluate(lookup, || Some(r"Z:\cmac\dlss".to_owned()), true)
            .expect("mismatch warning once both DLLs are loaded");
        assert_eq!(sr_ver, [310, 9, 16, 0]);
        assert_eq!(fg_ver, [310, 2, 1, 0]);
        assert!(msg.contains("310.9.16.0") && msg.contains("310.2.1.0"), "{msg}");
        assert!(check.done);
        assert_eq!(sr_lookups.get(), 1);
        assert_eq!(fg_lookups.get(), 3);

        // Subsequent retries after completion must perform zero lookups.
        assert!(check.evaluate(lookup, || panic!("folder queried after done"), true).is_none());
        assert_eq!(sr_lookups.get(), 1);
        assert_eq!(fg_lookups.get(), 3);
    }

    #[test]
    fn mismatch_check_does_not_reread_fg_dll_when_sr_is_never_loaded() {
        let fg = LoadedDll {
            path: r"C:\windows\system32\nvngx_dlssg.dll".to_owned(),
            version: [310, 2, 1, 0],
        };

        let mut check = VersionMismatchCheck::new();
        let mut sr_lookups = 0usize;
        let mut fg_lookups = 0usize;

        for _ in 0..8 {
            let res = check.evaluate(
                |name| match name {
                    "nvngx_dlss.dll" => {
                        sr_lookups += 1;
                        None
                    }
                    "nvngx_dlssg.dll" => {
                        fg_lookups += 1;
                        Some(fg.clone())
                    }
                    other => panic!("unexpected module query: {other}"),
                },
                || panic!("folder queried while SR absent"),
                false,
            );
            assert!(res.is_none());
        }

        // Only nvngx_dlss.dll (not loaded) is probed on retries; loaded nvngx_dlssg.dll is read once.
        assert_eq!(sr_lookups, 8);
        assert_eq!(fg_lookups, 1);
        assert!(!check.done);
    }
}

/// The most frames FSR generates to one of the title's, or why it is not
/// there: AMD's runtime, and a version of its frame generation for the card.
/// The layer's own generator needs only the frame's inputs, which come with the title's upscaler dispatch.
fn available_mvfg() -> Result<u32, String> {
    if CAMERA_SOURCE.get().is_none() {
        return Err(NO_CAMERA_HOOK.to_owned());
    }
    Ok(crate::mvfg::MOST)
}

/// The most frames GDFG generates to one of the title's, or why it is not there: as the layer's own generator,
/// it needs only the frame's inputs (and the camera hook every generator here needs).
fn available_gdfg() -> Result<u32, String> {
    if CAMERA_SOURCE.get().is_none() {
        return Err(NO_CAMERA_HOOK.to_owned());
    }
    Ok(crate::gdfg::MOST)
}

fn available_fsr() -> Result<u32, String> {
    let amd = crate::ffx::Library::Amd;
    crate::ffx::prepare(amd).map_err(|why| format!("AMD's FidelityFX runtime is not there: {why}"))?;
    if CAMERA_SOURCE.get().is_none() {
        return Err(NO_CAMERA_HOOK.to_owned());
    }
    let versions: Vec<String> =
        crate::ffx::versions(amd, crate::ffx::CREATE_FRAMEGENERATION).into_iter().map(|(_, name)| name).collect();
    if versions.is_empty() {
        return Err("AMD's FidelityFX runtime offers no frame generation on this card".to_owned());
    }
    let _ = FSR_VERSIONS.set(versions);
    Ok(FSR_MOST)
}

/// The most frames DittoSR generates to one of the title's, or why it is
/// not there: its runtime. It lists no frame generation versions; whether
/// it makes a context (its ini's `frame_gen=1`) is found when one is made.
fn available_ditto() -> Result<u32, String> {
    crate::ffx::prepare(crate::ffx::Library::Ditto).map_err(|why| format!("DittoSR is not there: {why}"))?;
    if CAMERA_SOURCE.get().is_none() {
        return Err(NO_CAMERA_HOOK.to_owned());
    }
    Ok(FSR_MOST)
}

/// What the layer's answer to the title's upscaler dispatch (DLSS's or
/// FSR's) knows of the frame.
pub(crate) struct Dispatched {
    /// The title's depth and motion vector textures.
    pub depth: This,
    pub vectors: This,
    pub render: [u32; 2],
    pub upscale: [u32; 2],
    pub vectors_scale: [f32; 2],
    /// As passed to the upscaler, in render pixels.
    pub jitter: [f32; 2],
    pub reset: bool,
    /// The two plane distances of the description (the title swaps them
    /// when its depth is inverted) and its vertical field of view, radians.
    pub planes: [f32; 2],
    pub fov: f32,
    pub depth_inverted: bool,
    pub vectors_jittered: bool,
    pub vectors_at_output: bool,
}

/// Our copies of a frame's depth and motion vectors. Whoever names them in
/// a list holds a share until the list has run.
struct InputCopies {
    depth: ID3D12Resource,
    vectors: ID3D12Resource,
    /// Width, height and format of the title's two textures.
    made_for: [(u64, u32, i32); 2],
}

/// A frame's inputs, from its dispatch to its present.
struct Inputs {
    copies: Arc<InputCopies>,
    render: [u32; 2],
    /// The part of the motion vector texture the frame uses.
    vectors_size: [u32; 2],
    vectors_scale: [f32; 2],
    jitter: [f32; 2],
    reset: bool,
    planes: [f32; 2],
    fov: f32,
    depth_inverted: bool,
    vectors_jittered: bool,
    vectors_at_output: bool,
    camera: Option<Camera>,
    /// GDFG's camera: the velocity pass's of this dispatch ([`crate::fgcamera::take`], the AMD engine's rule:
    /// taken at the upscaler dispatch), where read (`MUD_FRAMEGEN_CAMERA`; on by default on an AMD card only).
    gdfg_camera: Option<crate::fgcamera::Camera>,
    /// The mouse and stick input the title had used by this dispatch, for Frame Warp.
    consumed: crate::framewarp::ConsumedInput,
    /// Which dispatch these are of, counted while DLSS 5 neural rendering
    /// is on (0 otherwise), and its activation then ([`peek_for_nr`]).
    serial: u64,
    nr_epoch: u64,
    /// Mud-Vision's copies of the game's reactive and transparency masks (`mudvision::masks`; the STEADY switch's
    /// `masks` part), for its stash alone.
    masks: Option<Arc<mudvision::masks::MaskCopies>>,
}

/// 2026-12-20. The pool of input copy pairs: a pair no list, pending input or present
/// holds (no share outside the pool) is written again; else another is taken, up to
/// [`COPY_SLOTS`]. One pair for every frame let a frame's copy overwrite the pair a list
/// recorded ahead, a submitted frame's inputs or a pacer's hold still read.
const COPY_SLOTS: usize = 12;
static COPIES: Mutex<Vec<Arc<InputCopies>>> = Mutex::new(Vec::new());

#[derive(Debug, PartialEq, Eq)]
enum CopySlot {
    Reuse(usize),
    Replace(usize),
    New,
}

/// Which slot of `pool` a pair of copies `fits` goes in: an idle one that
/// fits as it is, else an idle one made again, else a new one while the pool
/// has room; `None` when every slot is held.
fn copy_slot<T>(pool: &[Arc<T>], fits: impl Fn(&T) -> bool) -> Option<CopySlot> {
    let mut idle = None;
    for (index, copies) in pool.iter().enumerate() {
        if Arc::strong_count(copies) == 1 {
            if fits(copies) {
                return Some(CopySlot::Reuse(index));
            }
            idle = Some(index);
        }
    }
    idle.map(CopySlot::Replace).or_else(|| (pool.len() < COPY_SLOTS).then_some(CopySlot::New))
}
/// A copy pair was made or kept since the last trim: [`clean_idle_inputs`] looks at the
/// slot again.
static TRIM: AtomicBool = AtomicBool::new(false);

/// Inputs by the title list their dispatch was recorded into, until that
/// list is submitted; and whether there are any. None: the list's upscaler
/// dispatch recorded nothing ([`missed_upscale`]).
static PENDING: Mutex<Vec<(usize, Option<Inputs>)>> = Mutex::new(Vec::new());
/// A missed dispatch was submitted since the last inputs: the next ones start anew.
static MISSED: AtomicBool = AtomicBool::new(false);
static PENDING_ANY: AtomicBool = AtomicBool::new(false);

/// The inputs of the dispatch last submitted, until a present takes them.
static SUBMITTED: Mutex<Option<Inputs>> = Mutex::new(None);

// A recording that captured inputs before they were let go ([`forget_inputs`]) publishes
// nothing after: neither a copy slot nor a pending entry nor a Frame Warp view. PENDING
// orders the epoch's change and each publication; COPIES never nests with it.
static INPUT_EPOCH: AtomicU64 = AtomicU64::new(0);
/// Dispatches whose inputs were let go while they were recorded.
static STALE: AtomicU64 = AtomicU64::new(0);

fn current_inputs<'a, T>(lock: &'a Mutex<T>, epoch: &AtomicU64, captured: u64) -> Option<MutexGuard<'a, T>> {
    let guard = held(lock);
    (epoch.load(Acquire) == captured).then_some(guard)
}

#[derive(Debug, PartialEq, Eq)]
enum Publication {
    Stale,
    Accepted { cut: bool },
}

/// Runs `publish` under `lock` only if the inputs captured at `captured` are
/// still current and still wanted.
fn publish_current<T>(
    lock: &Mutex<T>,
    epoch: &AtomicU64,
    captured: u64,
    demand: impl FnOnce() -> bool,
    publish: impl FnOnce(&mut T) -> bool,
) -> Publication {
    let Some(mut pending) = current_inputs(lock, epoch, captured) else {
        return Publication::Stale;
    };
    if !demand() {
        return Publication::Stale;
    }
    let cut = publish(&mut pending);
    Publication::Accepted { cut }
}

// Since the last report.
/// By generator ([`Generator::index`]).
static GENERATED: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
static PRESENTED: AtomicU64 = AtomicU64::new(0);
// The presentation outcomes of our own presents: every call, the generated pictures among
// those that succeeded, the calls that returned a status (occluded and the like) or an
// error, the pictures a resize let go, and the title's own pictures that did not reach
// the window.
static ATTEMPTS: AtomicU64 = AtomicU64::new(0);
static GENERATED_PRESENTED: AtomicU64 = AtomicU64::new(0);
static STATUS: AtomicU64 = AtomicU64::new(0);
static ERRORS: AtomicU64 = AtomicU64::new(0);
static CANCELED: AtomicU64 = AtomicU64::new(0);
static UNDELIVERED: AtomicU64 = AtomicU64::new(0);
static TITLE_FRAMES: AtomicU64 = AtomicU64::new(0);
/// By generator.
static FAILED: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
static NO_INPUTS: AtomicU64 = AtomicU64::new(0);
static NO_CAMERA: AtomicU64 = AtomicU64::new(0);
static STEPPED_ASIDE: AtomicU64 = AtomicU64::new(0);
static RESETS: AtomicU64 = AtomicU64::new(0);
static LATE: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);
static COPIED: AtomicU64 = AtomicU64::new(0);
static UNSUBMITTED: AtomicU64 = AtomicU64::new(0);
/// Since the start; by generator.
static FEATURES: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
static COPIES_MADE: AtomicU64 = AtomicU64::new(0);

fn describe(texture: &ID3D12Resource) -> (D3D12_RESOURCE_DESC, (u64, u32, i32)) {
    // SAFETY: a live resource.
    let desc = unsafe { texture.GetDesc() };
    (desc, (desc.Width, desc.Height, desc.Format.0))
}

/// A texture of ours like `desc`, in `state`.
pub(crate) fn texture(desc: &D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES) -> Option<ID3D12Resource> {
    let host = crate::host::host()?;
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a texture.
    match unsafe { host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut made) } {
        Ok(()) => made.inspect(|t| {
            crate::hostmem::committed(crate::hostmem::Pool::FrameGen, &heap, t);
            crate::residency::set_resource(&host.device, t, crate::residency::Priority::Critical);
        }),
        Err(e) => {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(
                    error = %e,
                    width = desc.Width,
                    height = desc.Height,
                    format = desc.Format.0,
                    "frame generation: a texture of ours could not be made (said once)"
                );
            }
            None
        }
    }
}

/// Our copies for a depth and a motion vector texture of the title: the
/// ones there are if they fit, else new ones.
fn input_copies(epoch: u64, depth: &ID3D12Resource, vectors: &ID3D12Resource) -> Option<Arc<InputCopies>> {
    let (depth_desc, depth_key) = describe(depth);
    let (vectors_desc, vectors_key) = describe(vectors);
    // Not made or kept for a recording whose inputs were let go meanwhile.
    let mut pool = current_inputs(&COPIES, &INPUT_EPOCH, epoch)?;
    // Armed before reuse or allocation, failed or stale recordings included.
    TRIM.store(true, Release);
    let replace = match copy_slot(&pool, |c| c.made_for == [depth_key, vectors_key])? {
        CopySlot::Reuse(index) => return Some(pool[index].clone()),
        CopySlot::Replace(index) => Some(index),
        CopySlot::New => None,
    };
    // As the title's, less what only its own use needs: a copy is written
    // by copies and read by the feature.
    let like = |mut desc: D3D12_RESOURCE_DESC| {
        desc.Alignment = 0;
        desc.Flags &= D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
        desc
    };
    let made = Arc::new(InputCopies {
        depth: texture(&like(depth_desc), INPUT_REST)?,
        vectors: texture(&like(vectors_desc), INPUT_REST)?,
        made_for: [depth_key, vectors_key],
    });
    COPIES_MADE.fetch_add(1, Relaxed);
    tracing::debug!(
        depth = format_args!("{}x{} format {}", depth_key.0, depth_key.1, depth_key.2),
        motion_vectors = format_args!("{}x{} format {}", vectors_key.0, vectors_key.1, vectors_key.2),
        "frame generation: copies of the frame's depth and motion vectors made"
    );
    if let Some(index) = replace {
        pool[index] = made.clone();
    } else {
        pool.push(made.clone());
    }
    Some(made)
}

/// What the card's time in [`dispatched`]'s copies goes under
/// (`crate::cardzones`).
pub(crate) const CARD_INPUTS: &str = "layer: frame generation's copies of depth and motion vectors";

/// The title's upscaler dispatch was answered on `list`, the host side of
/// `title_list`: the frame's depth and motion vectors are copied where the
/// dispatch stands, and its camera is read.
pub(crate) fn dispatched(list: &HostList, title_list: This, d: &Dispatched) {
    // Streamline's frame generation (`crate::slfg`) tags the same copies. So does Intel's XeSS
    // frame generation where its swap chain presents. DLSS 5 neural rendering reads the same
    // copies. Reflex 2 Frame Warp reads them too. Read before what is wanted: a change after
    // it makes this recording stale.
    let epoch = INPUT_EPOCH.load(Acquire);
    // (Mud-Vision's mask copies of this dispatch, if made: taken first, so none is left for a later one.)
    let masks = mudvision::masks::take();
    // (The test scripts' view line, `CMAC_VIEW_PROBE`; 2026-12-22.)
    crate::testtools::dispatched(d.fov, d.render);
    if !wants_inputs() {
        return;
    }
    let _zone = cmac_tracy::zone!("frame generation: copy the frame's inputs");
    let (Some(depth), Some(vectors)) = (crate::resource::host_resource(d.depth), crate::resource::host_resource(d.vectors)) else {
        return;
    };
    // (Mud-Vision: the upscaler's depth and motion against what its G-buffer-end copy takes.)
    if mudvision::on() {
        mudvision::inputs::at_dispatch(depth, vectors, d.render);
        // (The motion scale, depth inversion and the upscaler's depth, for the slides' N+1 motion.)
        mudvision::inputs::dispatch_details(d);
    }
    let Some(copies) = input_copies(epoch, depth, vectors) else { return };
    // (Speed plan sc-gpu-08, CMAC_AMD_TERMINAL_KEEP on AMD: these inputs are copied inside title
    // lists, so their terminal entries stay widened. Only marks; frame generation is unchanged.)
    crate::amd_speed::barrier_tally::terminal_keep::layer_reads(depth);
    crate::amd_speed::barrier_tally::terminal_keep::layer_reads(vectors);
    const COPY_SOURCE: u32 = 0x800;
    // (Speed plan p09-a0, CMAC_AMD_W0_COUNTERS with CMAC_TWIN_READERS on AMD: the two uses below
    // named as frame generation's inputs in the twin readers' count; nothing recorded changes.)
    let _named = crate::amd_speed::twin_frame::layer_reading(crate::amd_speed::twin_frame::LayerReader::FrameGenInputs);
    crate::list::uses(list, d.depth, COPY_SOURCE);
    crate::list::uses(list, d.vectors, COPY_SOURCE);
    if crate::rtstate::on() {
        use windows::core::Interface;
        crate::rtstate::layer_use(depth.as_raw() as usize, COPY_SOURCE);
        crate::rtstate::layer_use(vectors.as_raw() as usize, COPY_SOURCE);
    }
    crate::cardzones::own(list, CARD_INPUTS);
    // SAFETY: an open host list; the title's two textures in the layouts
    // it hands them to its upscaler in, which shaders read and so a copy
    // may (`crate::barriers`); our two, which every list leaves in their
    // state of rest.
    unsafe {
        list.list.ResourceBarrier(&[
            transition(&copies.depth, INPUT_REST, D3D12_RESOURCE_STATE_COPY_DEST),
            transition(&copies.vectors, INPUT_REST, D3D12_RESOURCE_STATE_COPY_DEST),
        ]);
        list.list.CopyResource(&copies.depth, depth);
        list.list.CopyResource(&copies.vectors, vectors);
        list.list.ResourceBarrier(&[
            transition(&copies.depth, D3D12_RESOURCE_STATE_COPY_DEST, INPUT_REST),
            transition(&copies.vectors, D3D12_RESOURCE_STATE_COPY_DEST, INPUT_REST),
        ]);
    }
    list.hold(Box::new(copies.clone()));
    COPIED.fetch_add(1, Relaxed);
    // COPIED resets at each report and cannot name a frame.
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let nr_epoch = crate::dlss::nr::epoch();
    let serial = if nr_epoch == 0 { 0 } else { SERIAL.fetch_add(1, Relaxed) + 1 };
    let inputs = Inputs {
        copies,
        render: d.render,
        vectors_size: if d.vectors_at_output { d.upscale } else { d.render },
        vectors_scale: d.vectors_scale,
        jitter: d.jitter,
        reset: d.reset,
        planes: d.planes,
        fov: d.fov,
        depth_inverted: d.depth_inverted,
        vectors_jittered: d.vectors_jittered,
        vectors_at_output: d.vectors_at_output,
        camera: title_camera(),
        gdfg_camera: if crate::fgcamera::wanted() { crate::fgcamera::take(d.render, d.jitter) } else { None },
        consumed: TITLE_FRAME_INPUTS.get().map_or_else(crate::framewarp::snapshot_consumed, |kept| kept.consumed),
        serial,
        nr_epoch,
        masks,
    };
    // Frame Warp learns the camera's motion from each dispatch's view: none across a cut.
    let warp = crate::framewarp::active().then(|| {
        let view = inputs.camera.as_ref().filter(|_| !inputs.reset).and_then(|c| View::of(c, &inputs));
        (view, inputs.consumed)
    });
    // (The list the submission will name: with calls written down, not the title's,
    // `crate::list::thin`. The title's own with `CMAC_DEFER_LISTS` off.)
    let key = crate::list::submitted_as(title_list) as usize;
    // Published only while these inputs are still current.
    let published = publish_current(&PENDING, &INPUT_EPOCH, epoch, || true, |pending| {
        let mut inputs = inputs;
        // A list may record another upscaler dispatch before it is submitted; after a
        // miss on it, or a reset, this one starts anew.
        if let Some(prior) = take_pending(pending, key) {
            inputs.reset |= prior.as_ref().is_none_or(|p| p.reset);
        }
        let cut = inputs.reset;
        record_pending(pending, key, Some(inputs));
        if let Some((view, consumed)) = warp {
            crate::framewarp::publish_view(view.filter(|_| !cut), consumed);
        }
        cut
    });
    if published == Publication::Stale {
        STALE.fetch_add(1, Relaxed);
    }
}

/// Whether anything takes a frame's inputs now: a generator of ours or
/// Streamline's, Intel's swap chain, DLSS 5 neural rendering or Frame Warp.
fn wants_inputs() -> bool {
    generated_each() != 0
        || (crate::slfg::live() && asked() != 0)
        || crate::xefg::presents()
        || crate::dlss::nr::epoch() != 0
        || crate::framewarp::wants_inputs()
}

fn record_pending<T>(pending: &mut Vec<(usize, Option<T>)>, key: usize, item: Option<T>) {
    if pending.len() >= 8 {
        pending.remove(0);
        UNSUBMITTED.fetch_add(1, Relaxed);
    }
    pending.push((key, item));
    PENDING_ANY.store(true, Relaxed);
}

/// The upscaler's dispatch on `title_list` recorded nothing (XeSS refused it; None: there
/// was no host list to name). An earlier dispatch's inputs are not this frame's: the list
/// submits a miss, the next inputs start anew, and Frame Warp learns no motion across it.
pub(crate) fn missed_upscale(title_list: Option<This>) {
    let epoch = INPUT_EPOCH.load(Acquire);
    let key = title_list.filter(|list| !list.is_null()).map_or(0, |list| crate::list::submitted_as(list) as usize);
    let _ = publish_current(&PENDING, &INPUT_EPOCH, epoch, wants_inputs, |pending| {
        if key != 0 {
            let _ = take_pending(pending, key);
            record_pending(pending, key, None);
        }
        if crate::framewarp::active() {
            crate::framewarp::publish_view(None, crate::framewarp::snapshot_consumed());
        }
        true
    });
}

fn take_pending<T>(pending: &mut Vec<(usize, T)>, list: usize) -> Option<T> {
    let index = pending.iter().position(|(key, _)| *key == list)?;
    Some(pending.remove(index).1)
}

/// The title discards this recording on list reset or destruction. Inputs
/// already moved to SUBMITTED still belong to the upcoming present.
pub(crate) fn discard_recording(list: This) {
    if !PENDING_ANY.load(Relaxed) {
        return;
    }
    let mut pending = held(&PENDING);
    let _ = take_pending(&mut pending, list as usize);
    PENDING_ANY.store(!pending.is_empty(), Relaxed);
}

/// The title submits `lists`, in this order, on the thread that presents:
/// on the card's queue now, or held by their queue until its waits are met
/// or that queue presents.
pub(crate) fn submitted(lists: &[This]) {
    if !PENDING_ANY.load(Relaxed) {
        return;
    }
    let mut pending = held(&PENDING);
    for &list in lists {
        match take_pending(&mut pending, list as usize) {
            Some(Some(mut inputs)) => {
                let mut submitted = held(&SUBMITTED);
                // A dispatch no present took, or a miss since: its reset still counts.
                inputs.reset |= MISSED.swap(false, Relaxed) || submitted.as_ref().is_some_and(|earlier| earlier.reset);
                *submitted = Some(inputs);
            }
            // A miss: no present takes an earlier frame's inputs for this one.
            Some(None) => {
                *held(&SUBMITTED) = None;
                MISSED.store(true, Relaxed);
                // Frame Warp's predictor starts over across a miss.
                if crate::framewarp::active() {
                    crate::framewarp::missed_present();
                }
            }
            None => {}
        }
    }
    PENDING_ANY.store(!pending.is_empty(), Relaxed);
}

/// What XeSS frame generation ([`crate::xefg`]) takes of the frame the title presents next: our
/// copies of its depth and motion vectors (kept by the layer until the next dispatch), the part
/// of the motion vectors used, their scale, the jitter, a reset, the flags, and the camera as
/// world-to-view and view-to-clip matrices (row vectors, row-major), if the title's record is its
/// camera.
pub(crate) struct XefgInputs {
    pub(crate) depth: ID3D12Resource,
    pub(crate) vectors: ID3D12Resource,
    pub(crate) vectors_size: [u32; 2],
    pub(crate) vectors_scale: [f32; 2],
    pub(crate) jitter: [f32; 2],
    pub(crate) reset: bool,
    pub(crate) depth_inverted: bool,
    pub(crate) vectors_jittered: bool,
    pub(crate) vectors_at_output: bool,
    pub(crate) camera: Option<([[f32; 4]; 4], [[f32; 4]; 4])>,
}

/// The inputs of the last frame submitted, taken. Our copies rest in [`INPUT_REST`] between
/// lists.
pub(crate) fn take_for_xefg() -> Option<XefgInputs> {
    let i = held(&SUBMITTED).take()?;
    let camera = i.camera.as_ref().and_then(|c| View::of(c, &i)).map(|v| (single(&v.from_world), single(&v.to_clip)));
    Some(XefgInputs {
        depth: i.copies.depth.clone(),
        vectors: i.copies.vectors.clone(),
        vectors_size: i.vectors_size,
        vectors_scale: i.vectors_scale,
        jitter: i.jitter,
        reset: i.reset,
        depth_inverted: i.depth_inverted,
        vectors_jittered: i.vectors_jittered,
        vectors_at_output: i.vectors_at_output,
        camera,
    })
}

/// The depth and camera of the last frame submitted, taken for Reflex 2 Frame Warp's
/// direct path, when no frame generation presented it.
pub(crate) fn take_for_framewarp() -> Option<crate::framewarp::WarpFrameInputs> {
    let i = held(&SUBMITTED).take()?;
    framewarp_inputs(&i)
}

/// The same, left in place for Streamline's frame generation, which takes them at this
/// present (`crate::slfg::before_present`), with the motion vectors' scale as Streamline
/// has it (over the vectors' size). For Frame Warp under DLSS-G.
pub(crate) fn peek_for_framewarp() -> Option<(crate::framewarp::WarpFrameInputs, [f32; 2])> {
    let submitted = held(&SUBMITTED);
    let i = submitted.as_ref()?;
    let scale = |v: f32| if v == 0.0 { 1.0 } else { v };
    let mvec_scale = [
        scale(i.vectors_scale[0]) / i.vectors_size[0].max(1) as f32,
        scale(i.vectors_scale[1]) / i.vectors_size[1].max(1) as f32,
    ];
    Some((framewarp_inputs(i)?, mvec_scale))
}

fn framewarp_inputs(i: &Inputs) -> Option<crate::framewarp::WarpFrameInputs> {
    let view = i.camera.as_ref().and_then(|c| View::of(c, i))?;
    Some(crate::framewarp::WarpFrameInputs {
        depth: i.copies.depth.clone(),
        depth_size: i.render,
        depth_inverted: i.depth_inverted,
        reset: i.reset,
        view,
        consumed: i.consumed,
    })
}

/// The frames DLSS Frame Generation is asked to make to each of the title's now. Through
/// Streamline it is the count asked for: what it offers is one on an RTX 40 also where
/// the MFG Unlocker makes more of it.
pub(crate) fn dlss_wanted_count() -> u32 {
    let own = match wanted() {
        (Generator::Dlss, count) if !crate::xefg::on() => count,
        _ => 0,
    };
    if crate::slfg::live() { own.max(asked()) } else { own }
}

/// Whether DLSS Frame Generation is asked for now ([`dlss_wanted_count`]).
pub(crate) fn dlss_wanted() -> bool {
    dlss_wanted_count() != 0
}

/// Whether one of the layer's other generators (FSR's, DittoSR's) is asked for now: its
/// pacing needs Reflex's sleep before its first present too.
pub(crate) fn fsr_wanted() -> bool {
    !crate::xefg::on() && {
        let (generator, count) = wanted();
        generator != Generator::Dlss && count != 0
    }
}

/// What DLSS 5 neural rendering ([`crate::dlss::nr`]) reads of the frame the title
/// presents next.
pub(crate) struct NrInputs {
    pub(crate) depth: ID3D12Resource,
    pub(crate) vectors: ID3D12Resource,
    /// The part of the depth texture the frame uses.
    pub(crate) render: [u32; 2],
    /// The part of the motion vector texture the frame uses.
    pub(crate) vectors_size: [u32; 2],
    pub(crate) vectors_scale: [f32; 2],
    pub(crate) reset: bool,
    pub(crate) depth_inverted: bool,
    /// Which dispatch they are of.
    pub(crate) serial: u64,
    /// The copies' share: kept until the list that names them has run.
    pub(crate) hold: Box<dyn std::any::Any + Send>,
}

/// The inputs of the last frame submitted, for neural rendering, which runs
/// at the present before any generator: left in place for a generator that
/// takes them at the same present, taken where none will (so a reset no
/// present took is not counted twice). Our copies rest in [`INPUT_REST`].
pub(crate) fn peek_for_nr(epoch: u64) -> Option<NrInputs> {
    let taken_later = crate::xefg::presents()
        || wanted().1 != 0
        || generated_each() != 0
        || crate::slfg::live()
        || crate::framewarp::active();
    let mut submitted = held(&SUBMITTED);
    let found = submitted.as_ref().filter(|i| i.nr_epoch == epoch).map(|i| NrInputs {
        depth: i.copies.depth.clone(),
        vectors: i.copies.vectors.clone(),
        render: i.render,
        vectors_size: i.vectors_size,
        vectors_scale: i.vectors_scale,
        reset: i.reset,
        depth_inverted: i.depth_inverted,
        serial: i.serial,
        hold: Box::new(i.copies.clone()),
    });
    if !taken_later {
        *submitted = None;
    }
    found
}

/// Lets go of the input copy pairs when nothing takes a frame's inputs any more and no
/// list or present holds them: never waits for the pool. Tried again while a pair is
/// held.
fn clean_idle_inputs() {
    if !TRIM.load(Acquire) || wants_inputs() || wanted().1 != 0 {
        return;
    }
    let epoch = INPUT_EPOCH.load(Acquire);
    trim_copies(&COPIES, &TRIM, || INPUT_EPOCH.load(Acquire) == epoch && !wants_inputs() && wanted().1 == 0);
}

fn trim_copies<T>(pool: &Mutex<Vec<Arc<T>>>, retry: &AtomicBool, idle: impl FnOnce() -> bool) {
    let mut pool = match pool.try_lock() {
        Ok(pool) => pool,
        Err(std::sync::TryLockError::WouldBlock) => return,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
    };
    if !idle() {
        return;
    }
    let detached: Vec<Arc<T>> = pool.extract_if(.., |pair| Arc::strong_count(pair) == 1).collect();
    retry.store(!pool.is_empty(), Release);
    drop(pool);
    drop(detached);
}

/// Neural rendering turned off: our copies go where nothing else uses them.
pub(crate) fn release_nr_inputs() {
    if generated_each() == 0 && !crate::slfg::live() && !crate::xefg::presents() && !crate::framewarp::active() {
        *held(&SUBMITTED) = None;
        held(&COPIES).clear();
    }
}

/// The state our input copies rest in between lists, for [`crate::xefg`].
pub(crate) const XEFG_INPUT_STATE: D3D12_RESOURCE_STATES = INPUT_REST;

#[cfg(test)]
#[test]
fn a_discarded_recording_has_no_inputs_when_its_list_is_reused() {
    let mut pending = vec![(1, "discarded recording"), (2, "another list")];
    assert_eq!(take_pending(&mut pending, 1), Some("discarded recording"));
    assert_eq!(take_pending(&mut pending, 1), None);
    assert_eq!(take_pending(&mut pending, 2), Some("another list"));
}

pub(crate) type M4 = [[f64; 4]; 4];

fn mul(a: &M4, b: &M4) -> M4 {
    let mut out = [[0.0; 4]; 4];
    for (i, row) in out.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = (0..4).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    out
}

fn single(m: &M4) -> [[f32; 4]; 4] {
    m.map(|row| row.map(|v| v as f32))
}

/// A camera as the feature wants it. Vectors are rows and a matrix stands
/// to their right, as in the title: translation in the fourth row.
#[derive(Clone, Copy)]
pub(crate) struct View {
    /// Camera space to the world, and back.
    pub(crate) to_world: M4,
    pub(crate) from_world: M4,
    /// Camera space to clip space without jitter, and back.
    pub(crate) to_clip: M4,
    pub(crate) from_clip: M4,
    pub(crate) near: f32,
    pub(crate) far: f32,
    /// Radians.
    pub(crate) fov: f32,
    pub(crate) aspect: f32,
}

impl View {
    /// From the title's camera, if it is one: finite, its axes of length
    /// one and at right angles, and its projection the one the dispatch
    /// names.
    fn of(camera: &Camera, inputs: &Inputs) -> Option<View> {
        View::of_dispatch(camera, inputs.planes, inputs.fov, inputs.depth_inverted)
    }

    /// [`View::of`], from what it reads of the dispatch: its two planes, its
    /// field of view in radians and whether its depth is inverted.
    fn of_dispatch(camera: &Camera, planes: [f32; 2], dispatch_fov: f32, depth_inverted: bool) -> Option<View> {
        let m = camera.matrix;
        let axis = |i: usize| [f64::from(m[i][0]), f64::from(m[i][1]), f64::from(m[i][2])];
        let (right, up, back, at) = (axis(0), axis(1), axis(2), axis(3));
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let all = [right, up, back, at];
        if !all.iter().flatten().all(|v| v.is_finite()) {
            return None;
        }
        let unit = |a: [f64; 3]| (dot(a, a) - 1.0).abs() < 0.02;
        let square = |a: [f64; 3], b: [f64; 3]| dot(a, b).abs() < 0.02;
        if !(unit(right) && unit(up) && unit(back) && square(right, up) && square(up, back) && square(back, right)) {
            return None;
        }
        // Whichever way round the record has them (the title swaps the
        // dispatch's two when its depth is inverted).
        let (near, far) = (f64::from(camera.near.min(camera.far)), f64::from(camera.near.max(camera.far)));
        let fov = f64::from(camera.fov_degrees).to_radians();
        let aspect = f64::from(camera.aspect);
        if !(near > 0.0 && far > near && far.is_finite() && fov > 0.01 && fov < 3.1 && aspect > 0.1 && aspect < 10.0) {
            return None;
        }
        // The dispatch's planes and field of view come from this record.
        let (least, most) = (f64::from(planes[0].min(planes[1])), f64::from(planes[0].max(planes[1])));
        let close = |a: f64, b: f64| (a - b).abs() <= 1e-3 * a.abs().max(b.abs());
        if !(close(near, least) && close(far, most) && close(fov, f64::from(dispatch_fov))) {
            return None;
        }
        let to_world = [
            [right[0], right[1], right[2], 0.0],
            [up[0], up[1], up[2], 0.0],
            [back[0], back[1], back[2], 0.0],
            [at[0], at[1], at[2], 1.0],
        ];
        // The inverse of a rotation and a translation.
        let from_world = [
            [right[0], up[0], back[0], 0.0],
            [right[1], up[1], back[1], 0.0],
            [right[2], up[2], back[2], 0.0],
            [-dot(at, right), -dot(at, up), -dot(at, back), 1.0],
        ];
        // The camera looks down its negative third axis; depth runs from 0
        // at the near plane to 1 at the far one, or the other way round.
        let (sx, sy) = (1.0 / ((fov / 2.0).tan() * aspect), 1.0 / (fov / 2.0).tan());
        let (a, b) = if depth_inverted {
            (near / (far - near), near * far / (far - near))
        } else {
            (far / (near - far), near * far / (near - far))
        };
        let to_clip = [[sx, 0.0, 0.0, 0.0], [0.0, sy, 0.0, 0.0], [0.0, 0.0, a, -1.0], [0.0, 0.0, b, 0.0]];
        let from_clip = [[1.0 / sx, 0.0, 0.0, 0.0], [0.0, 1.0 / sy, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0 / b], [0.0, 0.0, -1.0, a / b]];
        Some(View { to_world, from_world, to_clip, from_clip, near: near as f32, far: far as f32, fov: fov as f32, aspect: aspect as f32 })
    }

    /// The projection of an upscaler dispatch alone: a camera at the origin that never moves, with
    /// the dispatch's planes, field of view and render size's aspect. Two of them name no motion
    /// between their frames, which leaves the camera's motion to the motion vectors
    /// ([`FgCamera::Projection`]).
    fn projection_only(planes: [f32; 2], fov: f32, render: [u32; 2], depth_inverted: bool) -> Option<View> {
        if render.contains(&0) {
            return None;
        }
        let still = Camera {
            matrix: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]],
            near: planes[0],
            far: planes[1],
            fov_degrees: fov.to_degrees(),
            aspect: render[0] as f32 / render[1] as f32,
        };
        View::of_dispatch(&still, planes, fov, depth_inverted)
    }

    /// This camera's clip space to `other`'s.
    pub(crate) fn clip_to_clip_of(&self, other: &View) -> M4 {
        mul(&mul(&mul(&self.from_clip, &self.to_world), &other.from_world), &other.to_clip)
    }

    /// The camera in the world: its right, up and forward axes and its
    /// position.
    fn axes(&self) -> [[f32; 3]; 4] {
        let row = |i: usize, sign: f64| [0, 1, 2].map(|j| (self.to_world[i][j] * sign) as f32);
        [row(0, 1.0), row(1, 1.0), row(2, -1.0), row(3, 1.0)]
    }
}

/// A list of ours and its allocator, our fence's value behind its last
/// run, and that run's marks for the card's time.
struct OwnList {
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    sent: u64,
    zones: crate::cardzones::OwnerLanded,
}

/// What the card's time goes under (`crate::cardzones`) in the list that
/// generates, before the generation; and in a list that shows a picture.
const CARD_KEPT: &str = "layer: frame generation's copies of the title's picture";
const CARD_SHOWN: &str = "layer: frame generation's pictures into the window";

/// Of lists whose last runs our fence was signalled `sent` behind (0: never
/// run), the places of those that have run by the fence's value `finished`,
/// in the order they ran.
fn ran_in_order(sent: impl Iterator<Item = u64>, finished: u64) -> Vec<usize> {
    let mut ran: Vec<(u64, usize)> = sent
        .enumerate()
        .filter(|&(_, sent)| sent != 0 && sent <= finished)
        .map(|(place, sent)| (sent, place))
        .collect();
    ran.sort_unstable();
    ran.into_iter().map(|(_, place)| place).collect()
}

/// The pictures of ours a frame goes through: the title's own, kept until
/// it is shown, and the generated ones; and our copies of the planes the
/// title lays over its picture, each with the format it is read in.
struct Pictures {
    kept: ID3D12Resource,
    generated: Vec<ID3D12Resource>,
    over: Vec<(ID3D12Resource, DXGI_FORMAT)>,
    made_for: (u32, u32, i32),
    /// Width, height and format of each of the title's planes over it.
    over_for: Vec<(u64, u32, i32)>,
}

/// What a generator's feature is made for: one is made again when any of
/// it changes.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Made {
    generator: Generator,
    /// The pictures' width, height and format.
    picture: (u32, u32, i32),
    render: [u32; 2],
    /// FSR's creation flags ([`crate::fsrfg::flags`]); 0 for DLSS.
    flags: u32,
}

/// A generator's feature: NGX's, or AMD's context.
struct Feature {
    of: Of,
    made_for: Made,
}

enum Of {
    Ngx(NgxFeature),
    Fsr(crate::fsrfg::Context),
    Mvfg(crate::mvfg::Context),
    Gdfg(crate::gdfg::Context),
}

/// NGX's feature and the map it is evaluated with.
struct NgxFeature {
    handle: usize,
    params: usize,
}

impl Drop for NgxFeature {
    fn drop(&mut self) {
        let Some(ngx) = crate::dlss::ngx() else { return };
        let _held = crate::dlss::lock();
        // SAFETY: a handle and a map from the core; every list of ours that
        // evaluated the feature has run ([`Presenting::retire`], or waited
        // for when frame generation goes off: [`switch`]).
        unsafe {
            let result = (ngx.release)(self.handle as *mut c_void);
            if !succeeded(result) {
                tracing::warn!(result = %result_text(result), "DLSS frame generation: the feature could not be released");
            }
            (ngx.destroy)(self.params as *mut Params);
        }
    }
}

/// One of our pictures to show.
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Generated(usize),
    Kept,
    /// A gap frame of GDFG's ([`gdfg_side`]): never waits to be shown, never counted as generated.
    Gap,
    /// Mud-Vision's slide `k` of the title's last frame (`crate::gdfg::mudvision`): shown from
    /// `Pictures::generated[k]`, written there first by the slide staged for it ([`stage_slide`]).
    /// Never made while Mud-Vision is off.
    Slide(u8),
}

/// Which of our pictures `shown` is shown from, of `generated` generated ones (`None`: there is
/// none, a slide past the frame's count). The gap frame's is GDFG's own ([`gdfg_side`]).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Source {
    Kept,
    Generated(usize),
    Gap,
}

fn source_of(shown: Shown, generated: usize) -> Option<Source> {
    match shown {
        Shown::Kept => Some(Source::Kept),
        Shown::Generated(i) => Some(Source::Generated(i)),
        Shown::Gap => Some(Source::Gap),
        Shown::Slide(k) => (usize::from(k) < generated).then_some(Source::Generated(usize::from(k))),
    }
}

/// How many generated pictures a frame's [`Pictures`] hold: the menu's count, or under Mud-Vision
/// its slide cap (`mudvision::switches::slide_cap`), the slides being written there.
fn picture_count(mudvision: bool, each: u32, slide_cap: u8) -> usize {
    if mudvision { usize::from(slide_cap) } else { each as usize }
}

/// What Mud-Vision keeps of the title's last frame N for its slides ([`SlideSources`]).
#[derive(Default)]
struct MvFrameN {
    /// Our copy of N's picture without the interface (GDFG's, `gdfg_side::Side::hudless_copy`), in the
    /// state of a shader's read outside the pixel stage between uses.
    hudless: Option<ID3D12Resource>,
    /// N's stash of the game's motion (`crate::gdfg::with_stash`); 0: none.
    stash_game: u64,
    /// Our fence's value behind the list that made N's pictures (the picture ring's presents wait for it).
    made: u64,
}

/// The card grid's picture ring (`mudvision::present::ring_on`): an earlier frame's pictures, kept while its
/// slides are still to be sent ([`Presenting::mv_ring`]).
struct MvSet {
    /// The frame (`mudvision::frame::FrameId`).
    n: u64,
    pictures: Arc<Pictures>,
    mv_n: MvFrameN,
    /// Its HUD-less copy as `gdfg_side` keeps it (taken from there and put back when the set is used again).
    hudless: Option<(ID3D12Resource, (u64, u32, i32))>,
}

/// Mud-Vision's picture ring: our lists on the graphics queue signal a fence of their own (on one
/// fence the card could stop for good). With the ring a present of N's slide waits only for the list that made N's
/// pictures, so it can run before N+1's picture list on the graphics queue, sent before it. On one fence that
/// list's later signal took the value back down: a list waiting for a value already passed then waited for good (the graphics
/// queue for the slide's value, the slide after for the picture list: a cycle on the card, no timeout), and a list
/// whose value read as passed was taken again while it still ran. Split, each fence only rises (each queue runs in
/// order) and what has run is read from both ([`split_done`]). Made only with the ring; GDFG and the other
/// generators never make one.
struct MvSplit {
    /// The graphics queue's lists' fence.
    gfx: ID3D12Fence,
    /// Our fence's value when the split began: every list up to it signalled the one fence, in order.
    from: u64,
    /// The first graphics list of the split (it waited for everything before it) and the last one.
    first_gfx: u64,
    last_gfx: u64,
    /// The main fence's last value: the last present's, or where the split began. (The last list's value is not
    /// it once a graphics list was sent since: the main fence never gets that one.)
    last_main: u64,
    /// Lists sent since the split began and not yet seen run: value, on the graphics queue.
    inflight: VecDeque<(u64, bool)>,
}

/// What a graphics list of ours waits for with the split ([`MvSplit`]), on the main fence (pure; tested): the
/// split's first one for every list before it (`sent`), a later one for the last present, unless the list before
/// was on the graphics queue too. After the swap chain was made again (`On::Elsewhere`) the list before may have
/// been a graphics one, whose value the main fence never gets.
fn split_graphics_wait(first_gfx: u64, last_was_graphics: bool, last_main: u64, sent: u64) -> Option<u64> {
    let v = match (first_gfx, last_was_graphics) {
        (0, _) => sent,
        (_, true) => 0,
        _ => last_main,
    };
    (v != 0).then_some(v)
}

/// What a present of ours waits for with the split ([`MvSplit`]) (pure; tested): `ring_made` the value behind the
/// list that made the frame's pictures (the picture ring's present), else the last graphics list when the list
/// before was one; on the graphics queue's fence. Values from before the split are covered by its first list.
fn split_present_wait(ring_made: Option<u64>, last_was_graphics: bool, from: u64, first_gfx: u64, last_gfx: u64) -> Option<u64> {
    let v = match ring_made {
        Some(made) => {
            if made > from {
                made
            } else {
                first_gfx
            }
        }
        None if last_was_graphics => last_gfx,
        None => 0,
    };
    (v != 0).then_some(v)
}

/// The value up to which every list of ours has run, with the split (pure; tested): `main` and `gfx` the two fences'
/// completed values (`u64::MAX`: the device is gone), `inflight` the lists sent since the split (value, on the graphics
/// queue; the split's start counts as a list on the main fence), `sent` the last value sent.
fn split_done(main: u64, gfx: u64, inflight: &VecDeque<(u64, bool)>, sent: u64) -> u64 {
    if main == u64::MAX || gfx == u64::MAX {
        return u64::MAX;
    }
    inflight
        .iter()
        .find(|&&(v, on_gfx)| (if on_gfx { gfx } else { main }) < v)
        .map_or(sent, |&(v, _)| v - 1)
}

/// The stash numbers Mud-Vision gives N's motion: apart from GDFG's own (counted up from 1 in
/// `crate::gdfg`), so a stash of one is never taken for the other's after a switch between them.
pub(crate) const MV_STASH_BASE: u64 = 1 << 48;
/// The stash numbers of N+1's early motion (Mud-Vision's STEADY NEXT, `mudvision::inputs::next_stash_game`): this plus
/// N+1's frame id, past every number of N's stashes; `crate::gdfg::stash` gives them a ring of their own.
pub(crate) const MV_NEXT_BASE: u64 = 1 << 49;
static MV_STASH: AtomicU64 = AtomicU64::new(0);

fn next_mv_stash() -> u64 {
    MV_STASH_BASE + MV_STASH.fetch_add(1, Relaxed) + 1
}

/// The states a staged slide ([`stage_slide`]) finds our pictures in while it records: N's kept
/// picture and our HUD-less copy as they rest; the slide's picture (`SlideSources::out`) open to
/// unordered access, which it leaves it in.
pub(crate) const SLIDE_KEPT_STATE: D3D12_RESOURCE_STATES = PICTURE_REST;
pub(crate) const SLIDE_HUDLESS_STATE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
pub(crate) const SLIDE_OUT_STATE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;

/// Records a slide into `SlideSources::out` on the list that then shows it; false: not made (N's own
/// picture is shown in its place).
pub(crate) type SlideRecord = Box<dyn FnOnce(&ID3D12GraphicsCommandList, &SlideSources<'_>) -> bool>;

/// What the next [`PresentingMv::show_slide`] on this thread does first (Mud-Vision's `present.rs`
/// stages it right before the call, on the pacer's thread): `record` the slide in the list that shows
/// it (the present queue's, or the graphics queue's), and/or wait on the card for `after` (a value
/// whose `Signal` call has returned, e.g. the compute queue's behind a slide made there) before it.
#[derive(Default)]
pub(crate) struct SlideStage {
    pub record: Option<SlideRecord>,
    pub after: Option<(ID3D12Fence, u64)>,
}

thread_local! {
    static SLIDE_STAGE: std::cell::RefCell<Option<SlideStage>> = const { std::cell::RefCell::new(None) };
}

/// Stages what the next slide shown on this thread records (or waits for). Replaces one not used.
pub(crate) fn stage_slide(stage: SlideStage) {
    SLIDE_STAGE.with(|s| *s.borrow_mut() = Some(stage));
}

fn take_slide_stage() -> Option<SlideStage> {
    SLIDE_STAGE.with(|s| s.borrow_mut().take())
}

/// A late pacer cannot display pictures at deadlines already passed.
/// Keep the newest one due, but never skip the title's own picture.
fn take_due(waiting: &mut VecDeque<(Instant, Shown)>, now: Instant) -> Option<(Shown, u64)> {
    let mut skipped = 0;
    while let Some(&(at, shown)) = waiting.front() {
        if at > now { break; }
        waiting.pop_front();
        if shown == Shown::Kept || waiting.front().is_none_or(|&(next, _)| next > now) {
            return Some((shown, skipped));
        }
        skipped += 1;
    }
    None
}

/// An asked generator outside 1 to 5 is the default, as before the code
/// checker's tidy-up (2026-12-07).
#[cfg(test)]
#[test]
fn a_generator_outside_one_to_five_is_the_default() {
    assert_eq!(generator_number(None), 0);
    assert_eq!(generator_number(Some(0)), 0);
    assert_eq!(generator_number(Some(6)), 0, "kept by unwrap_or_default");
    for n in 1..=5 {
        assert_eq!(generator_number(Some(n)), n);
    }
}

/// With none named: DLSS where it can, else GDFG, never FSR's frame generation (2026-12-22).
#[cfg(test)]
#[test]
fn the_default_generator_is_dlss_else_gdfg_never_fsr() {
    assert_eq!(auto_choice(true, true), Generator::Dlss);
    assert_eq!(auto_choice(true, false), Generator::Dlss);
    assert_eq!(auto_choice(false, true), Generator::Gdfg);
    assert_eq!(auto_choice(false, false), Generator::Dlss);
}

// Upstream #2577 (release/v1.3.1 rc.4, taken 2026-12-10): from 4x up the title's
// own picture keeps its deadline and the generated ones are fitted before it.
/// From 4× up (three or more pictures waiting), shifting every pending
/// deadline can consume the entire gap before the next render. Fit them
/// between the first generated frame and the original title-frame deadline
/// instead. The title frame never moves later: when the first generated frame
/// is ready only after its deadline, the generated ones are clamped to it and
/// `take_due` skips them. 2× and 3× keep the uniform shift.
fn anchor_deadlines(waiting: &mut VecDeque<(Instant, Shown)>, start: Instant, shift: Duration) {
    let n = waiting.len() as u32;
    if n >= 3 {
        let last = waiting.back().unwrap().0;
        let first = (start + shift).min(last);
        let span = last.saturating_duration_since(first);
        for (i, (at, _)) in waiting.iter_mut().enumerate() {
            *at = first + span * (i as u32 + 1) / n;
        }
    } else {
        for (at, _) in waiting {
            *at += shift;
        }
    }
}

#[cfg(test)]
#[test]
fn four_x_anchor_preserves_the_title_deadline() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let times = |q: &VecDeque<(Instant, Shown)>| q.iter().map(|(at, _)| *at).collect::<Vec<_>>();
    let mut pending = VecDeque::from([
        (at(8), Shown::Generated(1)),
        (at(16), Shown::Generated(2)),
        (at(24), Shown::Kept),
    ]);
    anchor_deadlines(&mut pending, start, Duration::from_millis(6));
    assert_eq!(times(&pending), [at(12), at(18), at(24)]);

    // 5× and 6×: the title's own deadline stays, the generated ones are fitted before it.
    let mut five_x = VecDeque::from([
        (at(10), Shown::Generated(1)),
        (at(20), Shown::Generated(2)),
        (at(30), Shown::Generated(3)),
        (at(40), Shown::Kept),
    ]);
    anchor_deadlines(&mut five_x, start, Duration::from_millis(8));
    assert_eq!(times(&five_x), [at(16), at(24), at(32), at(40)]);
    let mut six_x = VecDeque::from([
        (at(8), Shown::Generated(1)),
        (at(16), Shown::Generated(2)),
        (at(24), Shown::Generated(3)),
        (at(32), Shown::Generated(4)),
        (at(40), Shown::Kept),
    ]);
    anchor_deadlines(&mut six_x, start, Duration::from_millis(5));
    assert_eq!(times(&six_x), [at(12), at(19), at(26), at(33), at(40)]);

    // 2× and 3× keep the uniform shift.
    let mut two_x = VecDeque::from([(at(16), Shown::Kept)]);
    anchor_deadlines(&mut two_x, start, Duration::from_millis(6));
    assert_eq!(times(&two_x), [at(22)]);
    let mut three_x = VecDeque::from([(at(10), Shown::Generated(1)), (at(20), Shown::Kept)]);
    anchor_deadlines(&mut three_x, start, Duration::from_millis(6));
    assert_eq!(times(&three_x), [at(16), at(26)]);

    // A first frame made after the title's deadline keeps the title at 24 ms;
    // the late generated frames are clamped to it and skipped.
    let mut late = VecDeque::from([
        (at(8), Shown::Generated(1)),
        (at(16), Shown::Generated(2)),
        (at(24), Shown::Kept),
    ]);
    anchor_deadlines(&mut late, start, Duration::from_millis(30));
    assert_eq!(times(&late), [at(24), at(24), at(24)]);
    assert!(take_due(&mut late, at(24)) == Some((Shown::Kept, 2)));
    assert!(late.is_empty());
}

#[cfg(test)]
#[test]
fn four_x_wake_past_the_cap_keeps_the_title_deadline() {
    // The pacer's own path at 4x: a 32 ms title interval, a fence wake at
    // 25 ms, the shift capped by `anchor_wait_cap` (7 ms).
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let most = anchor_wait_cap(Duration::from_millis(32), 3);
    assert_eq!(most, Duration::from_millis(7));
    let took = Duration::from_millis(25);
    let mut pending = VecDeque::from([
        (at(8), Shown::Generated(1)),
        (at(16), Shown::Generated(2)),
        (at(24), Shown::Kept),
    ]);
    anchor_deadlines(&mut pending, start, took.min(most));
    assert_eq!(pending.back().map(|&(at, _)| at), Some(at(24)));
    // A uniform shift would leave `Kept` due at 31 ms and show `Generated(2)` at 25.
    assert!(take_due(&mut pending, start + took) == Some((Shown::Kept, 2)));
    assert!(pending.is_empty());
}

#[cfg(test)]
#[test]
fn late_pacer_skips_only_superseded_generated_pictures() {
    let t = Instant::now();
    let at = |ms| t + Duration::from_millis(ms);
    let batch = || VecDeque::from([(at(8), Shown::Generated(1)), (at(16), Shown::Generated(2)), (at(24), Shown::Kept)]);
    let mut q = batch();
    assert!(take_due(&mut q, at(7)).is_none());
    for (ms, want) in [(8, Shown::Generated(1)), (16, Shown::Generated(2)), (24, Shown::Kept)] {
        assert!(take_due(&mut q, at(ms)) == Some((want, 0)));
    }
    let mut q = batch();
    assert!(take_due(&mut q, at(17)) == Some((Shown::Generated(2), 1)));
    assert!(take_due(&mut q, at(24)) == Some((Shown::Kept, 0)));
    let mut q = batch();
    assert!(take_due(&mut q, at(40)) == Some((Shown::Kept, 2)));
    assert!(q.is_empty());
}

/// Everything the presenting side has, under one lock: the thread that
/// presents the title's frames and [`pacer`] take turns.
// At 2x the title's own picture follows the generated one by half the title's interval
// from when that one's Present was entered, a generated picture is shown only where it
// keeps the pair evenly spaced, and warm-up, focus loss or a step over 100 ms present the
// real frame alone. The layer's 3x and 4x keep their own steps and anchor, and the
// midframe pacer (`CMAC_FG_MIDFRAME`), none of which another port has.
#[derive(Default)]
struct Cadence {
    arrival: Option<Instant>,
    interval: Option<Duration>,
    /// When the title's own picture was last presented, and whether it was
    /// the pair of a generated one.
    kept: Option<Instant>,
    paired: bool,
}

impl Cadence {
    /// The title presents at `now`: the step since its last present, none on
    /// warm-up, out of focus or after a step over 100 ms.
    fn arrive(&mut self, now: Instant, focused: bool) -> Option<Duration> {
        if !focused {
            *self = Self::default();
            return None;
        }
        let step = now.saturating_duration_since(self.arrival.replace(now)?);
        if step > Duration::from_millis(100) {
            *self = Self { arrival: Some(now), ..Self::default() };
            return None;
        }
        let sample = step.max(Duration::from_millis(4));
        self.interval = Some(self.interval.map_or(sample, |prev| (prev + sample) / 2));
        Some(step)
    }

    /// Whether a generated picture shown at `now` keeps the spacing.
    fn permit(&self, now: Instant, caught_up: bool) -> bool {
        let Some(interval) = self.interval else { return false };
        if caught_up {
            return false;
        }
        let Some(kept) = self.kept else { return true };
        let elapsed = now.saturating_duration_since(kept);
        let tolerance = interval / 4;
        // A real-only recovery breaks the pair. Its next arrival may be a
        // full interval later, so only enforce the lower bound in that case.
        elapsed >= tolerance && (!self.paired || elapsed <= interval - tolerance)
    }

    fn earliest_real(&self) -> Option<Instant> {
        self.kept?.checked_add(self.interval? / 4)
    }
}

pub(crate) fn focused_window(swap_chain: &IDXGISwapChain3) -> bool {
    // SAFETY: query the live chain and compare window handles without taking focus.
    unsafe {
        swap_chain.GetHwnd().ok().is_none_or(|hwnd| {
            let fg = windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
            fg.0.is_null() || fg == hwnd
        })
    }
}

fn wait_for_picture(at: Instant) {
    let remaining = at.saturating_duration_since(Instant::now());
    if !remaining.is_zero() {
        std::thread::sleep(remaining);
    }
}

// A removed device reads u64::MAX from every fence: that completes no work, even at sent
// zero, so nothing is let go and no list is reused on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Finished(u64);

fn completion(value: u64) -> Option<Finished> {
    (value != u64::MAX).then_some(Finished(value))
}

/// The next value to signal; none once the next would read as a removed device.
fn next_signal(sent: u64) -> Option<u64> {
    sent.checked_add(1).filter(|&n| n != u64::MAX)
}

fn retire_completed<T>(holds: &mut Vec<(u64, T)>, finished: Finished) {
    holds.retain(|(target, _)| *target > finished.0);
}

#[derive(Debug, PartialEq, Eq)]
enum ResizeError {
    Removed(usize),
    TimedOut([u64; 2]),
}

/// Waits, until `deadline`, for both owners' fences to pass what was sent on them. Time
/// is sampled before observing, so the deadline always gets a final poll.
fn preflight(
    sent: [u64; 2],
    deadline: Instant,
    mut now: impl FnMut() -> Instant,
    mut observe: impl FnMut() -> [u64; 2],
    mut sleep: impl FnMut(Duration),
) -> Result<[Finished; 2], ResizeError> {
    loop {
        let at = now();
        let values = observe();
        let done = [
            completion(values[0]).ok_or(ResizeError::Removed(0))?,
            completion(values[1]).ok_or(ResizeError::Removed(1))?,
        ];
        if done[0].0 >= sent[0] && done[1].0 >= sent[1] {
            return Ok(done);
        }
        if at >= deadline {
            return Err(ResizeError::TimedOut(values));
        }
        sleep((deadline - at).min(Duration::from_micros(200)));
    }
}

/// Starts a worker once; its failure is kept, not tried again each frame.
fn start_worker(slot: &OnceLock<Result<(), String>>, spawn: impl FnOnce() -> Result<(), String>) -> Result<(), &str> {
    slot.get_or_init(spawn).as_ref().map(|_| ()).map_err(String::as_str)
}

/// A presenting side whose generation went off is kept until its last list
/// has run ([`drop_finished`]), not waited for on the title's present.
static STOPPED: AtomicBool = AtomicBool::new(false);

/// Lets a stopped presenting side go once its last submitted list finished.
fn drop_finished(presenting: &mut Option<Presenting>) {
    if presenting.as_mut().is_some_and(|p| {
        p.land();
        // (And GDFG's compute lane done with what it was given, `gdfg_side`.)
        p.reap() >= p.sent && p.gdfg.reap_lane()
    }) {
        *presenting = None;
        STOPPED.store(false, Relaxed);
    }
}

struct Presenting {
    swap_chain: IDXGISwapChain3,
    /// The queue `swap_chain` was made on, where that is not the graphics queue. The
    /// lists that put a picture into the swap chain's buffer then run there
    /// ([`Presenting::show`]), and its presents are made there; the lists that make the
    /// pictures stay on the graphics queue. One fence for both, as before: each list runs
    /// behind the one sent before it, on whichever queue that was
    /// (`crate::present_queue::wait_before`), so `sent` and the fence mean what they
    /// meant. None: everything on the graphics queue, as before.
    own: Option<Arc<crate::present_queue::PresentQueue>>,
    /// The queue the list sent last ran on; none before the first.
    last_on: Option<crate::present_queue::On>,
    // The pacer must use the chain it owns.
    tearing: Option<bool>,
    /// The size and format of the swap chain's buffers.
    window: ([u32; 2], DXGI_FORMAT),
    fence: ID3D12Fence,
    /// The value last signalled behind a list of ours.
    sent: u64,
    lists: Vec<OwnList>,
    pictures: Option<Arc<Pictures>>,
    /// Copies of the title's planes no plane uses now, by width, height and
    /// format, kept for when one of that kind is laid over the picture again
    /// ([`Presenting::pictures_for`]; 2026-12-12 late evening).
    spare_over: Vec<((u64, u32, i32), ID3D12Resource)>,
    feature: Option<Arc<Feature>>,
    /// What a feature that could not be made was asked for: not asked again.
    refused: Option<Made>,
    /// Things lists of ours name, each until our fence passes its value.
    retiring: Vec<(u64, Box<dyn std::any::Any + Send>)>,
    /// The pictures still to show of the title's last frame, with their times.
    waiting: VecDeque<(Instant, Shown)>,
    /// The title's last present, and the time between its presents.
    last: Option<Instant>,
    interval: Duration,
    /// The last frame's camera, if the frame before this one was generated to.
    earlier: Option<View>,
    /// The next evaluation starts anew: the frame before it was not given
    /// to the feature.
    anew: bool,
    /// The usual time between two presents ([`history_gap`]).
    usual: Option<Duration>,
    /// The time between the title's last two presents.
    step: Duration,
    failures: u32,
    /// The first generated picture of the title's last frame, until the card
    /// has made it: our fence's value behind it, and the title's present.
    /// The pictures that wait are shown at their steps from when it is made
    /// ([`pacer`]), not from the present: it is shown the moment it is made,
    /// a generation's time after the present, and the title's own picture,
    /// ready long before its time, would otherwise follow it by that much
    /// less than a step (short and long steps in turn).
    anchor: Option<(u64, Instant)>,
    /// Closed-loop GPU-work-midpoint pacer for single-queue 2x FG (`CMAC_FG_MIDFRAME`).
    mid: Midframe,
    /// 2x pacing, and whether a generated picture was presented since the title's own
    /// last was.
    cadence: Cadence,
    pair_open: bool,
    /// GDFG's side ([`gdfg_side`]): untouched with any other generator.
    gdfg: gdfg_side::Side,
    /// Mud-Vision's side (`mudvision::present`) and what it keeps of the title's last frame: inert
    /// while Mud-Vision is off.
    mv: mudvision::present::Side,
    mv_n: MvFrameN,
    /// The picture ring (`mudvision::present::ring_on`, empty otherwise): earlier frames' pictures, oldest first;
    /// `mv_cur` the frame [`Presenting::pictures`] are (0: none named, the ring off); `mv_show` the frame the pacer's
    /// next present is of; `mv_after` the value the present queue waits for before the list that shows it.
    mv_ring: VecDeque<MvSet>,
    mv_cur: u64,
    mv_show: Option<u64>,
    mv_after: Option<u64>,
    /// Mud-Vision was on at the last title present: when it turns off (memory, a failure, another
    /// generator) what it learned is let go once ([`Presenting::mv_follow`]).
    mv_was_on: bool,
    /// The picture ring asked for the split ([`MvSplit`]); it begins at the next list on the graphics queue and
    /// stays for this side's life.
    mv_split_wanted: bool,
    mv_split: Option<MvSplit>,
}

static MIDFRAME_LISTS: AtomicUsize = AtomicUsize::new(0);
static MIDFRAME_TARGET: AtomicUsize = AtomicUsize::new(0);

/// Whether single-queue GPU-work-midpoint pacing is enabled for 2x FG
/// (`CMAC_FG_MIDFRAME`: `1` enables anywhere, `0` disables anywhere;
/// unset defaults to on under Wine/Proton where drivers such as RADV expose a
/// single graphics queue, and off on native Windows).
fn midframe_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| match std::env::var("CMAC_FG_MIDFRAME").ok().as_deref().map(str::trim) {
        Some("1") => true,
        Some("0") => false,
        _ => crate::host::on_wine(),
    });
    midframe_beside_mudvision(on, mudvision::on())
}

/// Never under Mud-Vision: its graphics-queue mid-frame path is its own mode
/// (`CMAC_AMD_MUDVISION_QUEUE=graphics`).
fn midframe_beside_mudvision(on: bool, mudvision: bool) -> bool {
    on && !mudvision
}

/// [`Presenting::midframe`]'s rule: the pacing for one queue only where the
/// swap chain is on the graphics queue (2026-12-22).
fn midframe_single_queue(on: bool, own_queue: bool) -> bool {
    on && !own_queue
}

#[test]
fn single_queue_pacing_is_not_armed_beside_a_present_queue() {
    assert!(midframe_single_queue(true, false), "as before on the graphics queue");
    assert!(!midframe_single_queue(true, true));
    assert!(!midframe_single_queue(false, false));
    assert!(!midframe_single_queue(false, true));
}

struct Midframe {
    prev_lists: f64,
    split_frac: f64,
    /// Pending GPU fence observations: `(fence_value, is_generated, was_injected)`.
    observe: VecDeque<(u64, bool, bool)>,
    last_gpu_gen: Option<Instant>,
    last_gpu_kept: Option<Instant>,
    last_dt_gen_to_kept: Option<(f64, bool)>,
}

impl Midframe {
    fn new() -> Self {
        Self {
            prev_lists: 0.0,
            split_frac: 0.50,
            observe: VecDeque::new(),
            last_gpu_gen: None,
            last_gpu_kept: None,
            last_dt_gen_to_kept: None,
        }
    }

    /// Updates smoothed command-list count from the completed frame and returns
    /// the next frame's injection threshold (0 when midframe pacing should not arm).
    fn arm_for_next_frame(&mut self, prev: usize, each: u32) -> usize {
        if prev > 0 {
            self.prev_lists = if self.prev_lists == 0.0 {
                prev as f64
            } else {
                self.prev_lists * 0.85 + prev as f64 * 0.15
            };
        }
        if each == 1 && self.prev_lists >= 4.0 {
            (self.prev_lists * self.split_frac).round().clamp(1.0, self.prev_lists) as usize
        } else {
            0
        }
    }

    fn push_observe(&mut self, fence: u64, is_gen: bool, injected: bool) {
        if self.observe.len() >= 12 {
            self.observe.pop_front();
        }
        self.observe.push_back((fence, is_gen, injected));
    }

    /// Records one completed GPU present timestamp and nudges `split_frac` so
    /// `Gen -> Kept` and `Kept -> Gen` converge to an equal 50/50 split.
    fn record_gpu_completion(&mut self, now: Instant, is_gen: bool, injected: bool) {
        if is_gen {
            if let Some(t_kept) = self.last_gpu_kept {
                let dt2 = now.saturating_duration_since(t_kept).as_secs_f64() * 1e3;
                if (0.1..=150.0).contains(&dt2)
                    && let Some((dt1, was_injected)) = self.last_dt_gen_to_kept.take()
                    && was_injected
                {
                    let total = dt1 + dt2;
                    if (4.0..=150.0).contains(&total) {
                        let ratio = dt1 / total;
                        let err = (ratio - 0.50).clamp(-0.20, 0.20);
                        self.split_frac = (self.split_frac - 0.10 * err).clamp(0.10, 0.90);
                    }
                }
            }
            self.last_gpu_gen = Some(now);
        } else {
            if let Some(t_gen) = self.last_gpu_gen {
                let dt1 = now.saturating_duration_since(t_gen).as_secs_f64() * 1e3;
                if (0.1..=150.0).contains(&dt1) {
                    self.last_dt_gen_to_kept = Some((dt1, injected));
                }
            }
            self.last_gpu_kept = Some(now);
        }
    }

    fn drain_completed(&mut self, fence: &ID3D12Fence) {
        // SAFETY: our fence.
        let done = unsafe { fence.GetCompletedValue() };
        let now = Instant::now();
        while let Some(&(val, is_gen, injected)) = self.observe.front() {
            if done < val {
                break;
            }
            self.observe.pop_front();
            self.record_gpu_completion(now, is_gen, injected);
        }
    }
}

impl Drop for Presenting {
    fn drop(&mut self) {
        MIDFRAME_TARGET.store(0, Release);
    }
}

/// Called on the graphics submission thread right after a batch of `n_lists`
/// command lists has been sent to `GRAPHICS` (with no `Host` lock held).
/// When `CMAC_FG_MIDFRAME` is active and `Kept(N)` is still waiting while Frame N+1
/// crosses the self-calibrated GPU-work midpoint, injects `Kept(N)` directly
/// onto `GRAPHICS` so `Gen(N) -> Kept(N)` and `Kept(N) -> Gen(N+1)` split the
/// GPU frame evenly on a single graphics queue.
pub(crate) fn graphics_submitted(host: &Host, n_lists: usize) {
    if !midframe_on() || n_lists == 0 {
        return;
    }
    let total = MIDFRAME_LISTS.fetch_add(n_lists, Relaxed) + n_lists;
    let target = MIDFRAME_TARGET.load(Acquire);
    if target == 0 || total < target {
        return;
    }
    let mut presenting = held(&PRESENTING);
    let Some(p) = presenting.as_mut() else {
        MIDFRAME_TARGET.store(0, Release);
        return;
    };
    let target = MIDFRAME_TARGET.load(Acquire);
    if target == 0 || total < target {
        return;
    }
    MIDFRAME_TARGET.store(0, Release);
    if let Some((_, shown)) = p.waiting.pop_front() {
        p.anchor = None;
        let before = p.sent;
        p.show(host, shown);
        if p.sent > before {
            p.mid.push_observe(p.sent, false, true);
        }
        drop(presenting);
        WAITING.notify_one();
    }
}

// SAFETY: host objects that are free-threaded (a swap chain, a fence, lists
// used by whoever holds the lock) and plain values.
unsafe impl Send for Presenting {}
// SAFETY: two integers that name NGX objects, used under `crate::dlss::lock`.
unsafe impl Send for NgxFeature {}
// SAFETY: as above.
unsafe impl Sync for NgxFeature {}

static PRESENTING: Mutex<Option<Presenting>> = Mutex::new(None);

/// Told when [`Presenting::waiting`] gains a picture.
static WAITING: Condvar = Condvar::new();

/// Mud-Vision's picture ring: a card grid gate went, so the pacer may send its next present now
/// (`mudvision::cardgrid`'s thread).
pub(crate) fn wake_pacer() {
    WAITING.notify_one();
}

impl Presenting {
    fn new(
        host: &Host,
        swap_chain: &IDXGISwapChain3,
        own: Option<&Arc<crate::present_queue::PresentQueue>>,
        window: ([u32; 2], DXGI_FORMAT),
    ) -> Option<Presenting> {
        // SAFETY: plain object creation.
        let fence = unsafe { host.device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
        Some(Presenting {
            swap_chain: swap_chain.clone(),
            own: own.cloned(),
            last_on: None,
            tearing: crate::host::chain_tearing(swap_chain),
            window,
            fence,
            sent: 0,
            lists: Vec::new(),
            pictures: None,
            spare_over: Vec::new(),
            feature: None,
            refused: None,
            retiring: Vec::new(),
            waiting: VecDeque::new(),
            last: None,
            interval: Duration::from_micros(33_333),
            earlier: None,
            anew: true,
            usual: None,
            step: Duration::from_micros(33_333),
            failures: 0,
            anchor: None,
            mid: Midframe::new(),
            cadence: Cadence::default(),
            pair_open: false,
            gdfg: gdfg_side::Side::default(),
            mv: Default::default(),
            mv_n: MvFrameN::default(),
            mv_ring: VecDeque::new(),
            mv_cur: 0,
            mv_show: None,
            mv_after: None,
            mv_was_on: false,
            mv_split_wanted: false,
            mv_split: None,
        })
    }

    /// Mud-Vision (on only): the frames it knows of start anew (a resize, a remade chain, a
    /// generator change); its slides not yet shown are let go.
    /// Runs whenever the master switch is set (AMD only), on or not now: what was learned while it was on
    /// (the title's motion and depth, our copies) is let go even after it turned off. With
    /// the master off, nothing.
    fn mv_reset(&mut self) {
        if !mudvision::config().master {
            return;
        }
        self.mv.reset();
        self.mv_n = MvFrameN::default();
        self.mv_ring_clear();
        let _ = take_slide_stage();
        mudvision::frame::ring().reset();
        // (What its parts hold per frame goes with the ring: N+1 copies, reflection layers, a capture.)
        mudvision::inputs::reset();
        mudvision::reflect::reset();
        mudvision::capture::reset();
        // (The copies just retired, and any before, are let go once our lists sent so far have run: they are
        // not dropped later while Mud-Vision stays off.)
        if let Some(retired) = mudvision::inputs::forget_retired() {
            self.retire(retired);
        }
    }

    /// At each title present: Mud-Vision on then off since the last lets go of what it learned and
    /// copied. Never true with the master off.
    fn mv_follow(&mut self) {
        let on = mudvision::on();
        if std::mem::replace(&mut self.mv_was_on, on) && !on {
            self.mv_reset();
        }
        // (While on: the retired copy sets whose copies in the title's lists have finished, behind our lists now.)
        if on && let Some(retired) = mudvision::inputs::forget_retired() {
            self.retire(retired);
        }
    }

    /// The picture ring let go: its sets once our lists sent so far have run; the current pictures stay the
    /// latest frame's, as without the ring.
    fn mv_ring_clear(&mut self) {
        self.mv_cur = 0;
        self.mv_show = None;
        self.mv_after = None;
        if !self.mv_ring.is_empty() {
            let sets = std::mem::take(&mut self.mv_ring);
            self.retire(Box::new(sets));
        }
    }

    /// The title presents frame `n` under Mud-Vision, before its pictures are made (`pictures_for`): with the ring on,
    /// the last frame's pictures go into the ring and the oldest set (frame n − 3) is made again for `n` (its
    /// slides not yet sent are let go first, `mudvision::present::ring_reused`); off, the ring is let go.
    fn mv_rotate(&mut self, n: u64) {
        if !mudvision::present::ring_on() {
            if self.mv_cur != 0 || !self.mv_ring.is_empty() {
                self.mv_ring_clear();
            }
            return;
        }
        // (Our graphics lists on a fence of their own from the next one on: [`MvSplit`].)
        self.mv_split_wanted = true;
        if n == 0 || n == self.mv_cur {
            return;
        }
        if self.mv_cur != 0
            && let Some(pictures) = self.pictures.take()
        {
            let hudless = self.gdfg.swap_hudless_copy(None);
            self.mv_ring.push_back(MvSet { n: self.mv_cur, pictures, mv_n: std::mem::take(&mut self.mv_n), hudless });
        }
        self.mv_cur = n;
        self.mv_n = MvFrameN::default();
        while self.mv_ring.len() >= mudvision::present::RING_DEPTH {
            let Some(old) = self.mv_ring.pop_front() else { break };
            mudvision::present::ring_reused(mudvision::frame::FrameId(old.n));
            // (Its lists sent so far are behind our fence's last value: the list that makes `n`'s pictures waits for
            // them, `present_queue::wait_before`.)
            if let Some(spare) = self.pictures.replace(old.pictures) {
                self.retire(Box::new(spare));
            }
            if let Some(spare) = self.gdfg.swap_hudless_copy(old.hudless) {
                self.retire(Box::new(spare));
            }
        }
    }

    /// The pictures and what Mud-Vision keeps of frame `of` (None: the latest, as without the ring); None when the
    /// ring no longer holds that frame.
    fn mv_set(&self, of: Option<u64>) -> Option<(&Arc<Pictures>, &MvFrameN)> {
        match of {
            Some(n) if self.mv_cur != 0 && n != self.mv_cur => {
                self.mv_ring.iter().find(|s| s.n == n).map(|s| (&s.pictures, &s.mv_n))
            }
            _ => Some((self.pictures.as_ref()?, &self.mv_n)),
        }
    }

    /// With the card's time summed (`crate::cardzones::times`): every list
    /// of ours that has run lands its marks, in the order the lists ran.
    /// (A list landed already lands nothing.)
    fn land(&mut self) {
        // (Or by pass, `CMAC_CARD_PASS_TIMES`: 2026-12-22.)
        if !crate::cardzones::summed() {
            return;
        }
        // (Our fence's completed value; with Mud-Vision's split, read from both fences.)
        let finished = self.observe();
        for place in ran_in_order(self.lists.iter().map(|l| l.sent), finished) {
            self.lists[place].zones.landed();
        }
    }

    /// Records with `record` into a list of ours whose last run has
    /// finished (a new one if none has), runs it on the graphics queue and
    /// signals our fence behind it. False if there was no list or it did
    /// not run. The card's time in the list goes under `name` up to where
    /// `record` marks another (`crate::cardzones::OwnerLanded::mark`).
    ///
    /// With `turn`: the list writes the swap chain's buffer, and the swap chain has a
    /// queue of its own (`crate::present_queue`), whose turn the caller holds; the list
    /// runs there. Either way the queue it runs on first waits for the list of ours sent
    /// before it, where that went to the other queue
    /// (`crate::present_queue::wait_before`): a list that makes pictures never runs while
    /// one that shows the last ones still reads them, nor a list that shows them before
    /// they are made. The card's time (`crate::cardzones`) is summed for the graphics
    /// queue's lists only.
    fn run(
        &mut self,
        host: &Host,
        name: &'static str,
        turn: Option<&crate::present_queue::Present<'_>>,
        record: impl FnOnce(&ID3D12GraphicsCommandList, &crate::cardzones::OwnerLanded),
    ) -> bool {
        use crate::present_queue::{On, Ran};
        let on = if turn.is_some() { On::Present } else { On::Graphics };
        // (Mud-Vision's picture ring: a present of an earlier frame's pictures waits for the list that made them
        // only; the next list that makes pictures still waits for every one of ours sent, as before. Else None.)
        let ring_made = self.mv_after.take();
        let after = match ring_made {
            Some(made) if turn.is_some() => (made != 0).then_some(made),
            _ => crate::present_queue::wait_before(self.own.is_some(), self.last_on, on, self.sent),
        };
        // Mud-Vision's split ([`MvSplit`]): it begins at the first list on the graphics queue after the ring asked
        // for it; that list waits for every one of ours before it. (No fence for it: the ring goes off.)
        if self.mv_split_wanted && self.mv_split.is_none() && turn.is_none() && self.own.is_some() {
            // SAFETY: plain object creation.
            match unsafe { host.device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) } {
                Ok(gfx) => {
                    let mut inflight = VecDeque::new();
                    if self.sent != 0 {
                        inflight.push_back((self.sent, false));
                    }
                    self.mv_split = Some(MvSplit { gfx, from: self.sent, first_gfx: 0, last_gfx: 0, last_main: self.sent, inflight });
                }
                Err(e) => {
                    tracing::warn!(error = %e, "mud-vision: no fence for the picture ring's graphics lists; the ring goes off");
                    self.mv_split_wanted = false;
                    mudvision::present::gate_broken();
                }
            }
        }
        // With the split: (what the queue waits for first, on which fence; the fence signalled behind the list).
        let split = self.mv_split.as_ref().map(|s| {
            if turn.is_none() {
                // (On the graphics queue: the presents sent before it, on the main fence, which only they signal;
                // the split's first graphics list waits for every list before it.)
                let wait = split_graphics_wait(s.first_gfx, self.last_on == Some(On::Graphics), s.last_main, self.sent);
                (wait.map(|v| (self.fence.clone(), v)), s.gfx.clone())
            } else if s.first_gfx == 0 {
                // (No graphics list of the split yet: what came before it is on the main fence, in order.)
                ((s.from != 0).then(|| (self.fence.clone(), s.from)), self.fence.clone())
            } else {
                let ring = ring_made.filter(|&m| m != 0);
                // (Or may have been: `Elsewhere`, the swap chain was made again since.)
                let last_was_graphics = self.last_on != Some(On::Present);
                let wait = split_present_wait(ring, last_was_graphics, s.from, s.first_gfx, s.last_gfx);
                (wait.map(|v| (s.gfx.clone(), v)), self.fence.clone())
            }
        });
        let finished = self.reap();
        // (Behind the fence's reading: the list taken below has landed.)
        self.land();
        let index = match self.lists.iter().position(|l| l.sent <= finished) {
            Some(i) => i,
            None => {
                // SAFETY: plain object creation.
                let made = unsafe {
                    (|| -> windows::core::Result<OwnList> {
                        let allocator: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                        let list: ID3D12GraphicsCommandList =
                            host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
                        list.Close()?;
                        Ok(OwnList {
                            allocator,
                            list,
                            sent: 0,
                            zones: Default::default(),
                        })
                    })()
                };
                match made {
                    Ok(list) => {
                        self.lists.push(list);
                        self.lists.len() - 1
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "frame generation: no host list");
                        return false;
                    }
                }
            }
        };
        let own = &mut self.lists[index];
        // GDFG's compute lane ([`gdfg_side`]): its last frame's pictures back
        // to their states of rest first, once the lane has made them.
        // (By the graphics queue's lists only: with a queue for the presents
        // there is no lane.)
        let back = if turn.is_none() { self.gdfg.lane_back.take() } else { None };
        // SAFETY: the list's last run has finished; `record` records into
        // an open list; the list is closed before it runs.
        let ran = unsafe {
            (|| -> windows::core::Result<Ran> {
                own.allocator.Reset()?;
                own.list.Reset(&own.allocator, None)?;
                if turn.is_none() {
                    own.zones.begin(&own.list, name);
                    if let Some(back) = &back {
                        back.record(&own.list);
                    }
                }
                record(&own.list, &own.zones);
                if turn.is_none() {
                    own.zones.close(host, &own.list);
                }
                own.list.Close()?;
                let Some(next) = next_signal(self.sent) else {
                    crate::host::fail(format_args!("frame generation: fence values exhausted at {}", self.sent));
                };
                if let Some((wait, signal)) = &split {
                    // Mud-Vision's split ([`MvSplit`]): each queue's lists on their own fence.
                    return match turn {
                        None => {
                            if let Some((fence, v)) = wait {
                                host.graphics_waits_for(fence, *v)?;
                            }
                            match &back {
                                Some(back) => host.run_own_after(&own.list, signal, next, back.after())?,
                                None => host.run_own(&own.list, signal, next)?,
                            }
                            Ok(Ran::Sent)
                        }
                        Some(turn) => Ok(turn.run_waiting(&own.list, wait.as_ref().map(|(f, v)| (f, *v)), signal, next)),
                    };
                }
                match turn {
                    None => {
                        if let Some(after) = after {
                            host.graphics_waits_for(&self.fence, after)?;
                        }
                        match &back {
                            Some(back) => host.run_own_after(&own.list, &self.fence, next, back.after())?,
                            None => host.run_own(&own.list, &self.fence, next)?,
                        }
                        Ok(Ran::Sent)
                    }
                    Some(turn) => Ok(turn.run(&own.list, &self.fence, after, next)),
                }
            })()
        };
        // (Mud-Vision's GLASS: the copies of N's own depth a slide recorded in this list binds, held until the list
        // has run, behind its own signal; never waited for. None with the master off or GLASS off.)
        let leases = mudvision::inputs::take_leases();
        match ran.unwrap_or_else(Ran::Unsent) {
            Ran::Sent => {
                self.sent += 1;
                own.sent = self.sent;
                if let Some(leases) = leases {
                    self.retire(leases);
                }
                self.last_on = Some(on);
                if let Some(s) = self.mv_split.as_mut() {
                    let on_gfx = turn.is_none();
                    s.inflight.push_back((self.sent, on_gfx));
                    if on_gfx {
                        if s.first_gfx == 0 {
                            s.first_gfx = self.sent;
                        }
                        s.last_gfx = self.sent;
                    } else {
                        s.last_main = self.sent;
                    }
                }
                if let Some(back) = back {
                    self.retire(back.into_held());
                }
                true
            }
            Ran::Unsent(e) => {
                // (Not run: the pictures are put back by the next list.)
                if back.is_some() {
                    self.gdfg.lane_back = back;
                }
                own.zones.not_sent();
                tracing::warn!(error = %e, "frame generation: a list of ours did not run");
                false
            }
            Ran::Unsignalled(e) => {
                // The list runs on the present queue and no value of our
                // fence says when it has: the queue is waited for (at most
                // 2 s). Known to have run everything, the list is as one that
                // was never sent. Otherwise it is never used again, and the
                // queue keeps it, and the pictures it reads, until it is known
                // to have run everything (`PresentQueue::keeps`): this side
                // may be let go before.
                let drained = self.own.as_deref().map(crate::present_queue::PresentQueue::idle)
                    == Some(crate::present_queue::DrainOutcome::Drained);
                tracing::warn!(error = %e, drained, "frame generation: a list of ours ran on the present queue with no signal behind it");
                if !drained {
                    let OwnList { allocator, list, .. } = self.lists.swap_remove(index);
                    if let Some(queue) = self.own.as_deref() {
                        queue.keeps(allocator, list);
                        if let Some(leases) = leases {
                            queue.keeps_read(leases);
                        }
                        if let Some(pictures) = self.pictures.clone() {
                            queue.keeps_read(Box::new(pictures));
                        }
                    }
                }
                false
            }
        }
    }

    fn observe(&self) -> u64 {
        // SAFETY: a live fence of this owner.
        let main = unsafe { self.fence.GetCompletedValue() };
        match &self.mv_split {
            // (Mud-Vision's split: up to where every list of ours has run, on either fence.)
            // SAFETY: the split's live fence.
            Some(s) => split_done(main, unsafe { s.gfx.GetCompletedValue() }, &s.inflight, self.sent),
            None => main,
        }
    }

    /// The fence and the value behind our last list on the graphics queue (with the split, that queue's own fence,
    /// once a list of it signalled that one).
    fn behind_graphics(&self) -> (ID3D12Fence, u64) {
        match &self.mv_split {
            Some(s) if s.last_gfx != 0 => (s.gfx.clone(), s.last_gfx),
            _ => (self.fence.clone(), self.sent),
        }
    }

    /// Mud-Vision's split: the lists seen run are let go of (the split's own book, [`MvSplit::inflight`]).
    fn split_prune(&mut self) {
        let Some(s) = self.mv_split.as_mut() else { return };
        // SAFETY: live fences of this owner.
        let (main, gfx) = unsafe { (self.fence.GetCompletedValue(), s.gfx.GetCompletedValue()) };
        if main == u64::MAX || gfx == u64::MAX {
            return;
        }
        s.inflight.retain(|&(v, on_gfx)| (if on_gfx { gfx } else { main }) < v);
    }

    /// Whether this side paces its presents for a single queue
    /// ([`midframe_on`], `CMAC_FG_MIDFRAME`): not where its swap chain has a
    /// queue of its own (`crate::present_queue`, 2026-12-22), whose presents
    /// do not wait behind the next frame's draws, so there is no place in
    /// those draws to put one at. (By itself no such queue is made where
    /// `CMAC_FG_MIDFRAME` is on; this is for one asked for outright.)
    fn midframe(&self) -> bool {
        midframe_single_queue(midframe_on(), self.own.is_some())
    }

    /// What has run of ours: things held for finished lists are let go. A removed device
    /// ends the run, as anything let go now could still be named by a list the card never
    /// finished.
    fn reap(&mut self) -> u64 {
        let value = self.observe();
        self.split_prune();
        let Some(done) = completion(value) else {
            crate::host::fail_hr(windows::Win32::Graphics::Dxgi::DXGI_ERROR_DEVICE_REMOVED, format_args!("frame generation: device removed, sent {}, observed {value}", self.sent));
        };
        retire_completed(&mut self.retiring, done);
        done.0
    }

    /// Keeps `thing` until the list of ours run last has finished.
    fn retire(&mut self, thing: Box<dyn std::any::Any + Send>) {
        self.retiring.push((self.sent, thing));
    }

    /// Shows one of our pictures: put into the swap chain's buffer on a
    /// list of ours, with the planes over it, then presented.
    fn show(&mut self, host: &Host, shown: Shown) -> Option<(Instant, i32)> {
        self.show_of(host, shown, None)
    }

    /// [`Presenting::show`] of frame `of`'s pictures (Mud-Vision's picture ring, [`Presenting::mv_set`]; None: the
    /// latest, as always without the ring); nothing shown when the ring no longer holds that frame.
    fn show_of(&mut self, host: &Host, shown: Shown, of: Option<u64>) -> Option<(Instant, i32)> {
        // (Mud-Vision's slide: what was staged for it, taken whether or not it is shown.)
        let slide = match shown {
            Shown::Slide(k) => Some((k, take_slide_stage().unwrap_or_default())),
            _ => None,
        };
        let Some((pictures, mv_n)) = self.mv_set(of) else { return None };
        let pictures = pictures.clone();
        let (mv_hudless, mv_stash, mv_made) = (mv_n.hudless.clone(), mv_n.stash_game, mv_n.made);
        // (The ring's present waits for the list that made these pictures only: [`Presenting::run`].)
        let ring_after = (of.is_some() && self.mv_cur != 0).then_some(mv_made);
        let gap = match shown {
            Shown::Gap => Some(self.gdfg.gap_texture()?),
            _ => None,
        };
        let source = match source_of(shown, pictures.generated.len())? {
            Source::Kept => &pictures.kept,
            Source::Generated(i) => &pictures.generated[i],
            Source::Gap => gap.as_ref()?,
        };
        // On a queue of its own (`crate::present_queue`, 2026-12-22): one
        // present at a time there, from before the buffer is chosen until the
        // signal behind the `Present` ([`Presenting::present`]). Held by
        // nothing else of ours; the title's plain present takes it the same
        // way (`Host::present`). None on the graphics queue, as before.
        let own = self.own.clone();
        let turn = own.as_deref().map(crate::present_queue::PresentQueue::present);
        // A slide made on another queue: waited for on the card first (on the present queue by
        // `PresentQueue::wait_other`'s order rule).
        let mut slide_record = None;
        let mut slide_sources = None;
        // (A slide another queue was asked to make and said not made: N's own picture in its place.)
        let mut slide_not_made = false;
        if let Some((k, stage)) = slide {
            if let Some((fence, value)) = &stage.after {
                let waited = match turn.as_ref() {
                    Some(t) => t.wait_other(fence, *value),
                    None => host.graphics_waits_for(fence, *value),
                };
                if waited.is_err() {
                    return None;
                }
            }
            slide_record = stage.record;
            slide_sources = Some((k, mv_hudless.clone(), mv_stash));
            // Mud-Vision QUEUE=graphics (under the master; `queue::slide_queue`): the slide is made on our own
            // graphics-queue ring, behind the present queue's last show (it may still read `generated[k]`), and
            // the present queue waits for it inside this turn. QUEUE=present (the default), or no present queue:
            // recorded in the show list below as before. (QUEUE=compute falls back inline: `compute_ok` false.)
            use crate::gdfg::mudvision::{queue as mvq, switches::SlideQueue};
            if let Some(t) = turn.as_ref()
                && slide_record.is_some()
                && mvq::slide_queue(mudvision::config()) != SlideQueue::Present
            {
                let out = &pictures.generated[usize::from(k)];
                let sources = SlideSources {
                    kept: &pictures.kept,
                    hudless: mv_hudless.as_ref(),
                    out,
                    size: [pictures.made_for.0, pictures.made_for.1],
                    stash_game: mv_stash,
                };
                let last_show = mudvision::frame::Sent { queue: usize::MAX, value: self.sent };
                let after_last = [(&self.fence, last_show)];
                let after: &[_] = if self.sent == 0 { &[] } else { &after_last };
                let mut pending = slide_record.take();
                let ran = mvq::run_slide(host, after, false, |list, _queue| {
                    let Some(record) = pending.take() else { return false };
                    // SAFETY: an open DIRECT list of ours; the slide's picture of ours, at rest.
                    unsafe { list.ResourceBarrier(&[transition(out, PICTURE_REST, SLIDE_OUT_STATE)]) };
                    let made = record(list, &sources);
                    // SAFETY: as above.
                    unsafe { list.ResourceBarrier(&[transition(out, SLIDE_OUT_STATE, PICTURE_REST)]) };
                    made
                });
                match ran {
                    mvq::SlideRun::Sent { fence, value } => {
                        if t.wait_other(&fence, value.value).is_err() {
                            return None;
                        }
                    }
                    mvq::SlideRun::NotMade => slide_not_made = true,
                    // (Not taken by the other queue: recorded in the show list as before.)
                    mvq::SlideRun::Inline => slide_record = pending,
                }
            }
        }
        let source = if slide_not_made { &pictures.kept } else { source };
        // SAFETY: our swap chain.
        let back = unsafe {
            let index = self.swap_chain.GetCurrentBackBufferIndex();
            self.swap_chain.GetBuffer::<ID3D12Resource>(index)
        };
        let Ok(back) = back else { return None };
        let (size, format) = self.window;
        // Copied where it has the window's size, drawn stretched where not.
        let whole = [pictures.made_for.0, pictures.made_for.1] == size
            && !crate::planes::exposure_active()
            && crate::planes::aspect_viewport(size).is_none();
        // The layer's panel over the picture, if one shows: its buffer.
        let mut panel = None;
        // (Mud-Vision's slide: whether it was made; one not made shows N's own picture and is neither
        // counted nor marked as generated.)
        let mut slide_made = !slide_not_made;
        self.mv_after = ring_after;
        let ran = self.run(host, CARD_SHOWN, turn.as_ref(), |list, _| {
            // Mud-Vision's slide: recorded into its picture first, in this list; where it is not
            // made, N's own picture is shown in its place.
            let mut source = source;
            if let (Some(record), Some((k, hudless, stash_game))) = (slide_record, &slide_sources) {
                let out = &pictures.generated[usize::from(*k)];
                let made = [pictures.made_for.0, pictures.made_for.1];
                let sources = SlideSources {
                    kept: &pictures.kept,
                    hudless: hudless.as_ref(),
                    out,
                    size: made,
                    stash_game: *stash_game,
                };
                // SAFETY: an open list of ours; the slide's picture of ours, at rest.
                unsafe { list.ResourceBarrier(&[transition(out, PICTURE_REST, SLIDE_OUT_STATE)]) };
                let made = record(list, &sources);
                // SAFETY: as above; the slide leaves its picture open to unordered access.
                unsafe { list.ResourceBarrier(&[transition(out, SLIDE_OUT_STATE, PICTURE_REST)]) };
                if !made {
                    source = &pictures.kept;
                    slide_made = false;
                }
            }
            let mut state = D3D12_RESOURCE_STATE_PRESENT;
            let to = |state: &mut D3D12_RESOURCE_STATES, next: D3D12_RESOURCE_STATES| {
                if *state != next {
                    // SAFETY: an open list of ours and the swap chain's
                    // current buffer, in the state the list left it in.
                    unsafe { list.ResourceBarrier(&[transition(&back, *state, next)]) };
                    *state = next;
                }
            };
            // SAFETY: an open list of ours, the swap chain's current buffer
            // and textures of ours in their states of rest.
            unsafe {
                if whole {
                    to(&mut state, D3D12_RESOURCE_STATE_COPY_DEST);
                    list.CopyResource(&back, source);
                }
                if !whole || !pictures.over.is_empty() {
                    to(&mut state, D3D12_RESOURCE_STATE_RENDER_TARGET);
                    if !whole {
                        crate::planes::record(host, list, &back, size, format, source, DXGI_FORMAT(pictures.made_for.2), false);
                    }
                    for (plane, viewed) in &pictures.over {
                        crate::planes::record(host, list, &back, size, format, plane, *viewed, true);
                    }
                }
                if crate::overlay::shown() {
                    to(&mut state, D3D12_RESOURCE_STATE_COPY_DEST);
                    panel = crate::overlay::record(host, list, &back, format, size[0], size[1]);
                }
                to(&mut state, D3D12_RESOURCE_STATE_PRESENT);
            }
            mudvision::slidecap::record(&host.device, list, &back, shown == Shown::Kept, matches!(shown, Shown::Slide(_)), slide_made);
        });
        if let Some(panel) = panel {
            // Until that list has run (or at once, if it did not). Where it may
            // still run with no signal behind it, the present queue keeps the
            // panel with the list (`Presenting::run`).
            match own.as_deref() {
                Some(queue) if !ran && queue.keeps_any() => queue.keeps_read(Box::new(panel)),
                _ => self.retire(Box::new(panel)),
            }
        }
        let kept = matches!(shown, Shown::Kept);
        if !ran {
            // (Mud-Vision's slide recorder, AMD only: a copy recorded in this list is kept as the panel is, never
            // dropped while the list may still run. None unless it holds one: one atomic load.)
            if let Some(copy) = mudvision::slidecap::unsent() {
                match own.as_deref() {
                    Some(queue) if queue.keeps_any() => queue.keeps_read(copy),
                    _ => self.retire(copy),
                }
            }
            if kept {
                UNDELIVERED.fetch_add(1, Relaxed);
                self.pair_open = false;
            }
            return None;
        }
        // (A gap frame is neither the title's nor generated: never counted
        // as frame generation, `gdfg_side`.)
        // (Mud-Vision's slide is a generated picture in the counts.)
        let slide = matches!(shown, Shown::Slide(_)) && slide_made;
        let generated = matches!(shown, Shown::Generated(_)) || slide;
        // (Under Mud-Vision, GDFG's own Anti-Lag 2 frame types and pacing lines are not its:
        // Anti-Lag 2's side of it is `antilag`'s.)
        let gdfg = running() == Some(Generator::Gdfg) && !mudvision::on();
        if gdfg && shown != Shown::Gap {
            crate::antilag::gdfg_frame_type(generated);
        } else if mudvision::on() && matches!(shown, Shown::Kept | Shown::Slide(_)) {
            // (Its marks variant only; plain sends nothing.)
            crate::antilag::mudvision_frame_type(slide);
        }
        let entered = Instant::now();
        let hr = self.present(host, generated, turn);
        mudvision::slidecap::presented(&self.fence, self.sent, entered, hr);
        if kept {
            if hr != 0 {
                UNDELIVERED.fetch_add(1, Relaxed);
            }
            self.cadence.kept = Some(entered);
            self.cadence.paired = std::mem::take(&mut self.pair_open) && hr == 0;
        } else if generated && hr == 0 {
            self.pair_open = true;
        }
        if gdfg && hr == 0 {
            self.gdfg.shown(entered, kept, shown == Shown::Gap);
        }
        Some((entered, hr))
    }

    fn reset_cadence(&mut self) {
        self.cadence = Cadence::default();
        self.pair_open = false;
    }

    /// The title's own picture alone, no sooner than a quarter interval after the last;
    /// history starts anew.
    fn real_only(&mut self, host: &Host) {
        self.anew = true;
        self.earlier = None;
        if let Some(at) = self.cadence.earliest_real() {
            wait_for_picture(at);
        }
        self.pair_open = false;
        let _ = self.show(host, Shown::Kept);
    }

    /// Presents our swap chain's current buffer; the call's result. With
    /// `turn`, the present queue's that [`Presenting::show`] took: the swap
    /// chain is on that queue, the call is made there, and the signal the
    /// title's plain present waits for goes behind it
    /// (`crate::present_queue::Present::presented`, 2026-12-22).
    fn present(&self, host: &Host, generated: bool, turn: Option<crate::present_queue::Present<'_>>) -> i32 {
        let _zone = cmac_tracy::zone!("frame generation: swap chain Present");
        let hr = match turn {
            Some(turn) => {
                let hr = host.present_on_its_queue(&self.swap_chain, self.tearing);
                turn.presented();
                hr
            }
            // Serialize Present against concurrent GRAPHICS queue submissions
            // (`Host::graphics_queue_lock`) to avoid driver-internal queue races
            // (`nvwgf2umx.dll` crash #4785 / #2568).
            None => host.present_swap_chain(&self.swap_chain, self.tearing),
        };
        ATTEMPTS.fetch_add(1, Relaxed);
        match hr.0 {
            0 if generated => {
                GENERATED_PRESENTED.fetch_add(1, Relaxed);
            }
            n if n > 0 => {
                STATUS.fetch_add(1, Relaxed);
            }
            n if n < 0 => {
                ERRORS.fetch_add(1, Relaxed);
            }
            _ => {}
        }
        if crate::host::presented(hr) {
            PRESENTED.fetch_add(1, Relaxed);
        }
        hr.0
    }

    /// The title's next frame is here: of what still waits, the generated pictures are
    /// let go and the title's own picture is shown now. At 2x the kept picture is shown
    /// at its time, waited for: the next present would reuse its textures. True if the
    /// title's own picture was shown here.
    fn catch_up(&mut self, host: &Host) -> bool {
        MIDFRAME_TARGET.store(0, Release);
        self.anchor = None;
        // (GDFG's own pacing: a frame's pictures not yet timed are let go
        // with it; the title's present never waits for its picture's time,
        // as in the AMD engine, `gdfg_side`.)
        self.gdfg.gate = None;
        // (Mud-Vision: the last frame's slides not yet shown are let go; those sent stay.)
        if mudvision::on() {
            self.mv.catch_up();
            let _ = take_slide_stage();
        }
        let paced = generated_each() == 1 && self.cadence.interval.is_some() && !gdfg_side::Side::paces();
        let waiting = std::mem::take(&mut self.waiting);
        let mut caught_up = false;
        for (due, shown) in waiting {
            match shown {
                Shown::Generated(_) => {
                    DROPPED.fetch_add(1, Relaxed);
                    // (GDFG: let go unshown, for its `gdfg_shown` line.)
                    self.gdfg.let_go(1);
                }
                Shown::Kept => {
                    LATE.fetch_add(1, Relaxed);
                    if paced {
                        wait_for_picture(due);
                    }
                    let _ = self.show(host, Shown::Kept);
                    caught_up = true;
                }
                // (Mud-Vision's slides are shown by its own pacing, never queued here.)
                Shown::Gap | Shown::Slide(_) => {}
            }
        }
        caught_up
    }

    /// Waits until every list of ours has run, for at most 2 s ([`preflight`]).
    /// A removed device ends the run; a timeout is the caller's to handle.
    /// Things held for lists that ran are let go.
    fn settle(&mut self) -> Result<Finished, ResizeError> {
        // (GDFG's compute lane first, and its frame's untimed pictures let
        // go: `gdfg_side`.)
        self.gdfg.gate = None;
        if !gdfg_side::settle_lane(self, Duration::from_secs(2)) {
            tracing::warn!("frame generation: GDFG's compute lane still ran after 2 s");
        }
        let start = Instant::now();
        let deadline = start.checked_add(Duration::from_secs(2)).unwrap_or(start);
        let sent = self.sent;
        match preflight([sent, 0], deadline, Instant::now, || [self.observe(), 0], std::thread::sleep) {
            Ok([done, _]) => {
                retire_completed(&mut self.retiring, done);
                Ok(done)
            }
            Err(ResizeError::Removed(_)) => {
                crate::host::fail_hr(windows::Win32::Graphics::Dxgi::DXGI_ERROR_DEVICE_REMOVED, format_args!("frame generation: device removed, sent {sent}, observed {}", u64::MAX))
            }
            Err(e) => Err(e),
        }
    }

    /// Our pictures for a frame of this size and format, with `count`
    /// generated ones, and our copies for the planes `over` it.
    fn pictures_for(&mut self, size: [u32; 2], format: DXGI_FORMAT, count: usize, over: &[Over]) -> Option<Arc<Pictures>> {
        let key = (size[0], size[1], format.0);
        let (over_descs, over_for): (Vec<_>, Vec<_>) = over.iter().map(|plane| describe(&plane.0.texture)).unzip();
        let same_frame = self.pictures.as_ref().filter(|p| p.made_for == key && p.generated.len() == count);
        if let Some(p) = same_frame.filter(|p| p.over_for == over_for) {
            return Some(p.clone());
        }
        // Only the planes over the picture changed (the title's interface
        // shown or gone: a vehicle spawned, the mod menu used): the frame's
        // own pictures are kept, and a plane's copy is one made before for a
        // plane of its width, height and format where there is one
        // (2026-12-12 late evening, from a run's log. Every
        // change of the planes made all of them again before: the kept
        // frame and each generated one at the window's size, 2560x1440 HDR
        // there, a 40-57 ms frame (the hitch line's `dlssfg_ms`) at each
        // spawn and each turn of the menu's switches in that run.) Each
        // picture is used by one frame after another on our queue, as it is
        // while nothing changes, so one kept on is used as before.
        let (kept, generated) = match same_frame {
            Some(p) => (p.kept.clone(), p.generated.clone()),
            None => {
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: u64::from(size[0]),
                    Height: size[1],
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                    ..Default::default()
                };
                (texture(&desc, PICTURE_REST)?, (0..count).map(|_| texture(&desc, PICTURE_REST)).collect::<Option<Vec<_>>>()?)
            }
        };
        // The planes' copies there are: the ones laid over until now, and the
        // spare ones.
        let mut spare = std::mem::take(&mut self.spare_over);
        if let Some(p) = &self.pictures {
            spare.extend(p.over_for.iter().zip(&p.over).map(|(kind, (copy, _))| (*kind, copy.clone())));
        }
        // As the title's, less what only its own use needs: a copy is
        // written by copies and read by the draw.
        let over = over_descs
            .into_iter()
            .zip(over)
            .zip(&over_for)
            .map(|((mut desc, plane), kind)| {
                if let Some(at) = spare.iter().position(|(was, _)| was == kind) {
                    return Some((spare.swap_remove(at).1, plane.1));
                }
                desc.Alignment = 0;
                desc.Flags = D3D12_RESOURCE_FLAG_NONE;
                Some((texture(&desc, OVER_REST)?, plane.1))
            })
            .collect::<Option<Vec<_>>>()?;
        // A few kept for when their planes come back; the rest let go with
        // the pictures they were in (`retire`).
        spare.truncate(4);
        self.spare_over = spare;
        let made = Arc::new(Pictures { kept, generated, over, made_for: key, over_for });
        if let Some(old) = self.pictures.replace(made.clone()) {
            self.retire(Box::new(old));
        }
        Some(made)
    }
}

/// Mud-Vision's view of the presenting side (`mudvision::present`).
impl PresentingMv for Presenting {
    fn presentation_mode(&self) -> u8 {
        use windows::Win32::Graphics::Dxgi::{DXGI_FRAME_STATISTICS_MEDIA, IDXGISwapChainMedia};
        let Ok(media) = self.swap_chain.cast::<IDXGISwapChainMedia>() else { return 0 };
        let mut stats = DXGI_FRAME_STATISTICS_MEDIA::default();
        // SAFETY: our swap chain's media interface and a stats struct of ours.
        match unsafe { media.GetFrameStatisticsMedia(&mut stats) } {
            Ok(()) => u8::try_from(stats.CompositionMode.0 + 1).unwrap_or(0),
            Err(_) => 0,
        }
    }


    /// N's pictures; `out` is the first slide's (`show_slide` hands each slide its own).
    fn sources(&self) -> Option<SlideSources<'_>> {
        let (pictures, mv_n) = self.mv_set(self.mv_show)?;
        Some(SlideSources {
            kept: &pictures.kept,
            hudless: mv_n.hudless.as_ref(),
            out: pictures.generated.first()?,
            size: [pictures.made_for.0, pictures.made_for.1],
            stash_game: mv_n.stash_game,
        })
    }

    fn use_frame(&mut self, n: Option<mudvision::frame::FrameId>) {
        self.mv_show = n.map(|n| n.0);
    }

    fn show_slide(&mut self, host: &Host, k: u8) -> Option<(Instant, i32)> {
        self.show_of(host, Shown::Slide(k), self.mv_show)
    }

    fn show_kept(&mut self, host: &Host) -> Option<(Instant, i32)> {
        self.show_of(host, Shown::Kept, self.mv_show)
    }

    fn our_fence(&self) -> (&ID3D12Fence, u64) {
        (&self.fence, self.sent)
    }

    fn present_queue(&self) -> Option<&crate::present_queue::PresentQueue> {
        self.own.as_deref()
    }

    fn focused(&self) -> bool {
        focused_window(&self.swap_chain)
    }
}

/// Makes the feature `made` names (NGX's on `list`).
fn make_feature(list: &ID3D12GraphicsCommandList, made: Made) -> Option<Feature> {
    let _zone = cmac_tracy::zone!("frame generation: make the feature");
    let (picture, render) = (made.picture, made.render);
    // (What the feature takes of the card is in no pool of the account:
    // the system's figures around its making say it.)
    let memory = |when| {
        if let Some(host) = crate::host::host() {
            host.log_video_memory(when);
        }
    };
    memory("right before the frame generation feature is made");
    let of = match made.generator {
        Generator::Dlss => make_ngx(list, picture, render).map(Of::Ngx),
        generator @ (Generator::Fsr | Generator::Ditto) => match crate::fsrfg::Context::make(
            generator.library(),
            [picture.0, picture.1],
            DXGI_FORMAT(picture.2),
            render,
            made.flags,
        ) {
            Ok(context) => Some(Of::Fsr(context)),
            Err(why) => {
                tracing::error!(
                    picture = format_args!("{}x{} format {}", picture.0, picture.1, picture.2),
                    render = format_args!("{}x{}", render[0], render[1]),
                    flags = format_args!("{:#x}", made.flags),
                    "{} frame generation: {why}; the title's frames are presented as they are",
                    generator.name()
                );
                None
            }
        },
        Generator::Mvfg => match crate::mvfg::Context::make([picture.0, picture.1], DXGI_FORMAT(picture.2), render) {
            Ok(context) => Some(Of::Mvfg(context)),
            Err(why) => {
                tracing::error!(
                    picture = format_args!("{}x{} format {}", picture.0, picture.1, picture.2),
                    render = format_args!("{}x{}", render[0], render[1]),
                    "MVFG frame generation: {why}; the title's frames are presented as they are"
                );
                None
            }
        },
        Generator::Gdfg => match crate::gdfg::Context::make([picture.0, picture.1], DXGI_FORMAT(picture.2), render) {
            Ok(context) => Some(Of::Gdfg(context)),
            Err(why) => {
                tracing::error!(
                    picture = format_args!("{}x{} format {}", picture.0, picture.1, picture.2),
                    render = format_args!("{}x{}", render[0], render[1]),
                    "GDFG frame generation: {why}; the title's frames are presented as they are"
                );
                if mudskipper_blackbox::running() {
                    mudskipper_blackbox::setting("gdfg.failed", &why);
                }
                None
            }
        },
    };
    memory("right after the frame generation feature is made");
    let of = of?;
    FEATURES[made.generator.index()].fetch_add(1, Relaxed);
    match &of {
        Of::Ngx(_) => tracing::info!(
            picture = format_args!("{}x{} format {}", picture.0, picture.1, picture.2),
            render = format_args!("{}x{}", render[0], render[1]),
            generated_each = generated_each(),
            "DLSS frame generation: feature made"
        ),
        Of::Fsr(context) => {
            if made.generator == Generator::Fsr {
                *held(&FSR_RUNS) = Some(context.provider.clone());
            }
            tracing::info!(
                picture = format_args!("{}x{} format {}", picture.0, picture.1, picture.2),
                render = format_args!("{}x{}", render[0], render[1]),
                flags = format_args!("{:#x}", made.flags),
                version = %context.provider,
                card_memory_mb = context.memory / (1 << 20),
                "{} frame generation: context made",
                made.generator.name()
            );
        }
        Of::Mvfg(context) => tracing::info!(
            picture = format_args!("{}x{} format {}", picture.0, picture.1, picture.2),
            render = format_args!("{}x{}", render[0], render[1]),
            card_memory_mb = context.memory / (1 << 20),
            generated_each = generated_each(),
            "MVFG frame generation: context made"
        ),
        Of::Gdfg(context) => tracing::info!(
            picture = format_args!("{}x{} format {}", context.size[0], context.size[1], picture.2),
            render = format_args!("{}x{}", render[0], render[1]),
            generated_each = generated_each(),
            "GDFG frame generation: context made"
        ),
    }
    Some(Feature { of, made_for: made })
}

/// Makes NGX's feature on `list` for pictures of `picture` and inputs of
/// `render`.
fn make_ngx(list: &ID3D12GraphicsCommandList, picture: (u32, u32, i32), render: [u32; 2]) -> Option<NgxFeature> {
    let ngx = crate::dlss::ngx()?;
    let _held = crate::dlss::lock();
    let mut params = std::ptr::null_mut();
    // SAFETY: the export; it writes the map's pointer.
    let result = unsafe { (ngx.allocate)(&mut params) };
    if !succeeded(result) || params.is_null() {
        tracing::error!(result = %result_text(result), "DLSS frame generation: no parameter map");
        return None;
    }
    let map = Map { params, layout: ngx.layout };
    map.set_u32(c"CreationNodeMask", 1);
    map.set_u32(c"VisibilityNodeMask", 1);
    map.set_u32(c"Width", picture.0);
    map.set_u32(c"Height", picture.1);
    map.set_u32(c"DLSSG.BackbufferFormat", picture.2 as u32);
    map.set_u32(c"DLSSG.InternalWidth", render[0]);
    map.set_u32(c"DLSSG.InternalHeight", render[1]);
    map.set_u32(c"DLSSG.DynamicResolution", 0);
    let mut handle = std::ptr::null_mut();
    // SAFETY: an open list of ours, a map of the core's and its out pointer.
    let result = unsafe { (ngx.create)(list.as_raw(), NGX_FEATURE_FRAME_GENERATION, params, &mut handle) };
    if !succeeded(result) || handle.is_null() {
        // SAFETY: a map from `allocate`.
        unsafe { (ngx.destroy)(params) };
        tracing::error!(
            result = %result_text(result),
            picture = format_args!("{}x{} format {}", picture.0, picture.1, picture.2),
            render = format_args!("{}x{}", render[0], render[1]),
            "DLSS frame generation: the feature could not be made; the title's frames are presented as they are"
        );
        if refused_at_any_size(result) {
            give_up(
                Generator::Dlss,
                format_args!("NGX would not make the feature ({})", result_text(result)),
                || {
                    to_try(
                        Generator::Dlss,
                        crate::dlss::model_folder().is_some(),
                        dlssg_version,
                    )
                },
            );
        } else if result == NGX_OUT_OF_CARD_MEMORY {
            // (Else it would not be asked for again until the picture's size changes.)
            rest(Generator::Dlss, "NGX had no card memory for the feature");
        }
        return None;
    }
    Some(NgxFeature { handle: handle as usize, params: params as usize })
}

/// Whether NGX's `result` for making the frame generation feature says this
/// system cannot run it at any size or format (`FeatureNotSupported`,
/// `FeatureNotFound`): then it is given up for the run, where other refusals
/// are kept for the pictures they were for, as other ones may be made.
fn refused_at_any_size(result: u32) -> bool {
    matches!(result, 0xBAD0_0001 | 0xBAD0_0004)
}

/// What one of NGX's evaluations is told, besides its index.
struct Evaluation<'a> {
    feature: &'a NgxFeature,
    pictures: &'a Pictures,
    inputs: &'a Inputs,
    view: &'a View,
    clip_to_earlier: [[f32; 4]; 4],
    earlier_to_clip: [[f32; 4]; 4],
    reset: bool,
    count: u32,
    /// The colour without the interface (`crate::hudless`), read as
    /// `DLSSG.HUDLess`; none: the input stays empty.
    hudless: Option<&'a ID3D12Resource>,
}

/// The DLSS-G scalars that follow from the upscaler's dispatch: what goes in
/// `DLSSG.JitterOffsetX/Y` and `DLSSG.MvecScaleX/Y`.
#[derive(Debug, PartialEq)]
struct DlssgScalars {
    jitter: [f32; 2],
    vectors_scale: [f32; 2],
}

/// The DLSS-G scalars for a dispatch at `render` pixels with the upscaler's
/// `jitter` (render pixels) and motion vector scale `vectors_scale` (0: 1).
///
/// The jitter is the upscaler's, unchanged: in render pixels, with the same
/// signs. It used to be converted to clip space (`2 * jitter / render`, y
/// negated), about a thousandth of the pixel value, so DLSS-G took the
/// jittered frames as still and thin, bright edges (road markings, cloud
/// edges) shimmered in generated frames. Why pixels, and why y keeps its sign:
/// - Streamline's `sl::Constants::jitterOffset` is documented as "pixel space
///   jitter offset" (`include/sl_consts.h`). Its common constants are set once a
///   frame and read by both its DLSS and its DLSS-G features, so DLSS-G reads
///   the same value, signs included, that DLSS is given. cmac's Streamline path
///   passes the raw jitter (`ForStreamline::constants`).
/// - cmac's NGX upscaler gets the same raw jitter in `Jitter.Offset.X/Y`
///   (`crate::dlss`), y unchanged, and its picture is right. So the y sign is
///   the title's pixel convention (y down, as its motion vectors), the one DLSS
///   reads. The old negation came only from going to clip space, where y is up;
///   it has no place in pixels.
/// - An open reimplementation of that library over FidelityFX hands
///   `DLSSG.JitterOffsetX/Y` on to FidelityFX's
///   `jitterOffset`, which is in pixels, and `DLSSG.MvecScaleX/Y` to its
///   `motionVectorScale`, a scale to pixels. So the vector scale stays as the
///   upscaler has it, not normalized over the vector size as Streamline's
///   `mvecScale` is (normalizing it broke the background up on camera turns).
///
/// `pixels` false gives the clip-space value this layer gave before.
fn dlssg_scalars(render: [u32; 2], jitter: [f32; 2], vectors_scale: [f32; 2], pixels: bool) -> DlssgScalars {
    let scale = |v: f32| if v == 0.0 { 1.0 } else { v };
    let jitter = if pixels {
        // In render pixels: it does not depend on the render size.
        jitter
    } else {
        // As before the port: in clip space as the title gives it to its
        // shaders, twice it, with y down, over the size.
        let (width, height) = (render[0].max(1) as f32, render[1].max(1) as f32);
        [2.0 * jitter[0] / width, -2.0 * jitter[1] / height]
    };
    DlssgScalars { jitter, vectors_scale: vectors_scale.map(scale) }
}

/// `CMAC_DLSSG_JITTER_PIXELS` (off; `1` or `on`: NGX's DLSS frame generation
/// is given the upscaler's jitter in render pixels, [`dlssg_scalars`]). Off
/// by default here although the source has it always: the units NVIDIA's own
/// `nvngx_dlssg.dll` reads could not be checked without a run of the game
/// (the pull request reasons from Streamline's constants and from an open
/// reimplementation of that library). Worth an A/B where generated frames shimmer on thin,
/// bright edges (road markings, cloud edges). NVIDIA cards only, as DLSS
/// frame generation itself; Streamline's backend already passes pixels.
fn jitter_in_pixels() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("CMAC_DLSSG_JITTER_PIXELS")
            .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"));
        if on {
            tracing::info!("DLSS frame generation: the jitter is given in render pixels (CMAC_DLSSG_JITTER_PIXELS)");
        }
        on
    })
}

#[cfg(test)]
#[test]
fn dlssg_jitter_is_the_upscalers_in_render_pixels() {
    // A dispatch at 2000x832 with a jitter of (0.5, -0.25) pixels and vectors in
    // pixels. The clip-space conversion gave (0.0005, 0.0006): a thousandth, and
    // y turned. DLSS-G gets what the upscaler gets, as Streamline does.
    let s = dlssg_scalars([2000, 832], [0.5, -0.25], [0.0, 0.0], true);
    assert_eq!(s.jitter, [0.5, -0.25]);
    assert_eq!(s.vectors_scale, [1.0, 1.0]);
    // A title's own scale passes through, not over the render or vector size.
    let s = dlssg_scalars([1280, 720], [-0.125, 0.375], [-1280.0, 720.0], true);
    assert_eq!(s, DlssgScalars { jitter: [-0.125, 0.375], vectors_scale: [-1280.0, 720.0] });
    // With the switch off (ours, 2026-12-10; the default): the clip-space value
    // as before the port, and the same vector scale.
    let s = dlssg_scalars([2000, 832], [0.5, -0.25], [0.0, 0.0], false);
    assert_eq!(s.jitter, [2.0 * 0.5 / 2000.0, -2.0 * -0.25 / 832.0]);
    assert_eq!(s.vectors_scale, [1.0, 1.0]);
    let s = dlssg_scalars([0, 0], [0.5, 0.5], [2.0, 0.0], false);
    assert_eq!(s, DlssgScalars { jitter: [1.0, -1.0], vectors_scale: [2.0, 1.0] });
}

/// When the jitter and sizes given to NGX's DLSS-G are logged: the first
/// evaluation, each change of the render or output size (dynamic resolution),
/// and the first [`ScalarsLog::DETAILED`] evaluations after each, so a capture
/// can be matched with the exact values NGX read.
#[derive(Default)]
struct ScalarsLog {
    /// Render and output size last logged.
    sizes: Option<([u32; 2], [u32; 2])>,
    /// Evaluations since `sizes` changed.
    since: u32,
}

impl ScalarsLog {
    const DETAILED: u32 = 16;

    /// Whether the evaluation at `render` into `output` changes the sizes
    /// (logged at info), is one of the first after a change (debug), or neither
    /// (trace).
    fn note(&mut self, render: [u32; 2], output: [u32; 2]) -> tracing::Level {
        if self.sizes != Some((render, output)) {
            self.sizes = Some((render, output));
            self.since = 0;
            return tracing::Level::INFO;
        }
        self.since = self.since.saturating_add(1);
        if self.since < Self::DETAILED { tracing::Level::DEBUG } else { tracing::Level::TRACE }
    }
}

static SCALARS_LOG: Mutex<ScalarsLog> = Mutex::new(ScalarsLog { sizes: None, since: 0 });

/// Logs what NGX's DLSS-G is given for generated frame `index`: the render and
/// output size, the upscaler's jitter and vector scale as they came, and the
/// exact `DLSSG.JitterOffsetX/Y` and `DLSSG.MvecScaleX/Y` values set.
fn log_scalars(inputs: &Inputs, output: [u32; 2], scalars: &DlssgScalars, index: u32) {
    let level = held(&SCALARS_LOG).note(inputs.render, output);
    macro_rules! say {
        ($lvl:ident, $msg:literal) => {
            tracing::$lvl!(
                render = format_args!("{}x{}", inputs.render[0], inputs.render[1]),
                output = format_args!("{}x{}", output[0], output[1]),
                motion_vectors = format_args!("{}x{}", inputs.vectors_size[0], inputs.vectors_size[1]),
                upscaler_jitter = format_args!("{:?} {:?}", inputs.jitter[0], inputs.jitter[1]),
                upscaler_vectors_scale = format_args!("{:?} {:?}", inputs.vectors_scale[0], inputs.vectors_scale[1]),
                jitter_offset = format_args!("{:?} {:?}", scalars.jitter[0], scalars.jitter[1]),
                mvec_scale = format_args!("{:?} {:?}", scalars.vectors_scale[0], scalars.vectors_scale[1]),
                index,
                $msg
            )
        };
    }
    match level {
        tracing::Level::INFO => say!(
            info,
            "DLSS frame generation: render or output size changed; the jitter and vector scale given to NGX"
        ),
        tracing::Level::DEBUG => {
            say!(debug, "DLSS frame generation: the jitter and vector scale given to NGX")
        }
        _ => say!(trace, "DLSS frame generation: the jitter and vector scale given to NGX"),
    }
}

#[cfg(test)]
#[test]
fn dlssg_scalars_logged_on_size_change() {
    use tracing::Level;
    let mut log = ScalarsLog::default();
    assert_eq!(log.note([1280, 720], [2560, 1440]), Level::INFO);
    for _ in 1..ScalarsLog::DETAILED {
        assert_eq!(log.note([1280, 720], [2560, 1440]), Level::DEBUG);
    }
    assert_eq!(log.note([1280, 720], [2560, 1440]), Level::TRACE);
    // Dynamic resolution: a new render size is logged again, then detailed again.
    assert_eq!(log.note([1152, 648], [2560, 1440]), Level::INFO);
    assert_eq!(log.note([1152, 648], [2560, 1440]), Level::DEBUG);
    // So is a new output size at the same render size.
    assert_eq!(log.note([1152, 648], [3440, 1440]), Level::INFO);
}

/// Evaluates NGX's generated frame `index` (from 1) on `list`; the result
/// code.
fn evaluate(list: &ID3D12GraphicsCommandList, e: &Evaluation, index: u32) -> u32 {
    let Some(ngx) = crate::dlss::ngx() else { return 0xBAD0_0000 };
    let map = Map { params: e.feature.params as *mut Params, layout: ngx.layout };
    let (inputs, view) = (e.inputs, e.view);
    let to_clip = single(&view.to_clip);
    let from_clip = single(&view.from_clip);
    let identity = single(&[[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]);
    let [right, up, forward, at] = view.axes();
    let _held = crate::dlss::lock();
    map.set_resource(c"DLSSG.Backbuffer", e.pictures.kept.as_raw());
    map.set_resource(c"DLSSG.MVecs", inputs.copies.vectors.as_raw());
    map.set_resource(c"DLSSG.Depth", inputs.copies.depth.as_raw());
    map.set_resource(
        c"DLSSG.HUDLess",
        // (The cast was to the type it had: tidied for the code checker, 2026-12-07.)
        e.hudless.map_or(std::ptr::null_mut(), |t| t.as_raw()),
    );
    map.set_resource(c"DLSSG.UI", std::ptr::null_mut());
    map.set_resource(c"DLSSG.UIAlpha", std::ptr::null_mut());
    map.set_resource(c"DLSSG.BidirectionalDistortionField", std::ptr::null_mut());
    map.set_resource(c"DLSSG.OutputInterpolated", e.pictures.generated[index as usize - 1].as_raw());
    map.set_resource(c"DLSSG.OutputReal", std::ptr::null_mut());
    map.set_resource(c"DLSSG.OutputDisableInterpolation", std::ptr::null_mut());
    map.set_u32(c"DLSSG.MultiFrameCount", e.count);
    map.set_u32(c"DLSSG.MultiFrameIndex", index);
    map.set_pointer(c"DLSSG.CameraViewToClip", to_clip.as_ptr().cast());
    map.set_pointer(c"DLSSG.ClipToCameraView", from_clip.as_ptr().cast());
    map.set_pointer(c"DLSSG.ClipToLensClip", identity.as_ptr().cast());
    map.set_pointer(c"DLSSG.ClipToPrevClip", e.clip_to_earlier.as_ptr().cast());
    map.set_pointer(c"DLSSG.PrevClipToClip", e.earlier_to_clip.as_ptr().cast());
    // In render pixels, as the upscaler is given them, with
    // `CMAC_DLSSG_JITTER_PIXELS`; else in clip space as before. See
    // [`dlssg_scalars`] for the units and the y sign.
    let scalars = dlssg_scalars(inputs.render, inputs.jitter, inputs.vectors_scale, jitter_in_pixels());
    map.set_f32(c"DLSSG.JitterOffsetX", scalars.jitter[0]);
    map.set_f32(c"DLSSG.JitterOffsetY", scalars.jitter[1]);
    map.set_f32(c"DLSSG.MvecScaleX", scalars.vectors_scale[0]);
    map.set_f32(c"DLSSG.MvecScaleY", scalars.vectors_scale[1]);
    log_scalars(inputs, [e.pictures.made_for.0, e.pictures.made_for.1], &scalars, index);
    map.set_f32(c"DLSSG.CameraPinholeOffsetX", 0.0);
    map.set_f32(c"DLSSG.CameraPinholeOffsetY", 0.0);
    for (names, v) in [
        ([c"DLSSG.CameraPosX", c"DLSSG.CameraPosY", c"DLSSG.CameraPosZ"], at),
        ([c"DLSSG.CameraUpX", c"DLSSG.CameraUpY", c"DLSSG.CameraUpZ"], up),
        ([c"DLSSG.CameraRightX", c"DLSSG.CameraRightY", c"DLSSG.CameraRightZ"], right),
        ([c"DLSSG.CameraFwdX", c"DLSSG.CameraFwdY", c"DLSSG.CameraFwdZ"], forward),
    ] {
        for (name, value) in names.into_iter().zip(v) {
            map.set_f32(name, value);
        }
    }
    map.set_f32(c"DLSSG.CameraNear", view.near);
    map.set_f32(c"DLSSG.CameraFar", view.far);
    map.set_f32(c"DLSSG.CameraFOV", view.fov);
    map.set_f32(c"DLSSG.CameraAspectRatio", view.aspect);
    map.set_u32(c"DLSSG.ColorBuffersHDR", u32::from(e.pictures.made_for.2 == DXGI_FORMAT_R16G16B16A16_FLOAT.0));
    map.set_u32(c"DLSSG.DepthInverted", u32::from(inputs.depth_inverted));
    map.set_u32(c"DLSSG.CameraMotionIncluded", 1);
    map.set_u32(c"DLSSG.Reset", u32::from(e.reset && index == 1));
    map.set_u32(c"DLSSG.NotRenderingGameFrames", 0);
    map.set_u32(c"DLSSG.OrthoProjection", 0);
    map.set_u32(c"DLSSG.MvecDilated", 0);
    map.set_u32(c"DLSSG.MvecJittered", u32::from(inputs.vectors_jittered));
    map.set_u32(c"DLSSG.MenuDetectionEnabled", 0);
    // The title's textures may be larger than the part a frame uses.
    for (base, size, used) in [
        ([c"DLSSG.MVecsSubrectBaseX", c"DLSSG.MVecsSubrectBaseY"], [c"DLSSG.MVecsSubrectWidth", c"DLSSG.MVecsSubrectHeight"], inputs.vectors_size),
        ([c"DLSSG.DepthSubrectBaseX", c"DLSSG.DepthSubrectBaseY"], [c"DLSSG.DepthSubrectWidth", c"DLSSG.DepthSubrectHeight"], inputs.render),
    ] {
        map.set_u32(base[0], 0);
        map.set_u32(base[1], 0);
        map.set_u32(size[0], used[0]);
        map.set_u32(size[1], used[1]);
    }
    // SAFETY: an open list of ours, a live feature and its map; the
    // matrices the map points to live until the call returns.
    unsafe { (ngx.evaluate)(list.as_raw(), e.feature.handle as *const c_void, map.params, std::ptr::null()) }
}

/// Why a generation failed where NGX's evaluation returned the failure
/// `result`.
fn evaluation_failure(result: u32) -> String {
    format!("an evaluation returned {}", result_text(result))
}

#[cfg(test)]
#[test]
fn a_failed_evaluation_names_its_result() {
    assert!(
        evaluation_failure(0xBAD0_0005)
            .starts_with("an evaluation returned 0xbad00005 (InvalidParameter: ")
    );
}

/// A plane the title lays over its picture (a title texture's host copy)
/// and the format it is read in.
pub(crate) type Over<'a> = (&'a crate::resource::HostTexture, DXGI_FORMAT);

/// `generator` goes off at the title's next present ([`switch`]) and stays
/// off: what failed would fail again.
///
/// `to_try` gives what the player can do about it, if anything; it is asked
/// only where this is the call that gives the generator up.
fn give_up(
    generator: Generator,
    why: std::fmt::Arguments,
    to_try: impl FnOnce() -> Option<String>,
) {
    let why = why.to_string();
    if GAVE_UP[generator.index()].set(why.clone()).is_ok() {
        let named = ASKED_GENERATOR.load(Relaxed) != 0;
        tracing::error!(
            "{}",
            give_up_line(generator, &why, named, to_try().as_deref())
        );
    }
}

/// The line that says `generator` is given up for the run: why, what
/// follows (`named`: a generator was asked for by name, so no other takes
/// over) and, on a line of its own, what to try.
fn give_up_line(generator: Generator, why: &str, named: bool, to_try: Option<&str>) -> String {
    let after = if named {
        "the title's frames are presented as they are"
    } else {
        "the other generator takes over where it can"
    };
    let to_try = to_try.map_or(String::new(), |what| format!("\n  to try: {what}"));
    format!(
        "{} frame generation is off for the rest of the run: {why}; {after}{to_try}",
        generator.name()
    )
}

/// Whether a generator is given up for the run, now that `failures` of its
/// generations failed in a row.
fn gives_up(failures: u32) -> bool {
    failures >= FAILURES_TO_GIVE_UP
}

/// Why a generator is given up after failures in a row, the last of them
/// for `why`.
fn failures_in_a_row(why: &str) -> String {
    format!("{FAILURES_TO_GIVE_UP} generations failed in a row, the last: {why}")
}

/// What a player can try once `generator` is given up after failed
/// generations: for DLSS, whose failures are NGX's refusals, another model
/// or another generator. `folder_named` is as for [`models_place`];
/// `dlssg_version` gives what is said of the model's version
/// ([`dlssg_version`]), and is asked only for DLSS.
fn to_try(
    generator: Generator,
    folder_named: bool,
    dlssg_version: impl FnOnce() -> String,
) -> Option<String> {
    (generator == Generator::Dlss).then(|| {
        format!(
            "another version of nvngx_dlssg.dll in {} ({}), or another generator: \
             CMAC_FRAME_GENERATOR=gdfg, mvfg or ditto, or the layer's menu (with none named, GDFG takes over where it \
             can)",
            models_place(folder_named),
            dlssg_version()
        )
    })
}

#[cfg(test)]
mod give_up_tests {
    use super::{
        Duration, FAILURES_TO_GIVE_UP, FIRST_REST, Generator, Instant, REST_FORGOTTEN, Rest, failures_in_a_row, give_up_line,
        gives_up, refused_at_any_size, result_text, to_try,
    };

    #[test]
    fn dlss_is_given_up_only_where_ngx_refuses_the_feature_at_any_size() {
        for (result, name) in [
            (0xBAD0_0001, "FeatureNotSupported"),
            (0xBAD0_0004, "FeatureNotFound"),
        ] {
            assert!(refused_at_any_size(result), "{name}");
            assert!(
                result_text(result).contains(&format!("({name}: ")),
                "{name}"
            );
        }
        // A success, and refusals of a picture's size, format or memory.
        for result in [0x1, 0xBAD0_0000, 0xBAD0_0005, 0xBAD0_000D, 0xBAD0_000E] {
            assert!(!refused_at_any_size(result), "{}", result_text(result));
        }
    }

    /// One refusal is a pause, not the end: it grows, and only the seventh in a row is one.
    #[test]
    fn a_generator_that_had_no_memory_rests_longer_each_time_and_is_then_given_up() {
        let mut rest = Rest { times: 0, until: None };
        let mut now = Instant::now();
        assert_eq!(rest.left(now), None);
        for seconds in [5, 10, 20, 40, 80, 160] {
            let pause = Duration::from_secs(seconds);
            assert_eq!(rest.refused(now), Some(pause));
            // Not tried again before it is over, and then at once.
            assert_eq!(rest.left(now), Some(pause));
            assert_eq!(rest.left(now + pause - Duration::from_millis(1)), Some(Duration::from_millis(1)));
            assert_eq!(rest.left(now + pause), None);
            // It takes a while until the next frame with inputs.
            now += pause + Duration::from_secs(3);
        }
        assert_eq!(rest.refused(now), None);
    }

    #[test]
    fn a_refusal_long_after_the_last_pause_begins_anew() {
        let mut rest = Rest { times: 0, until: None };
        let mut now = Instant::now();
        for _ in 0..20 {
            assert_eq!(rest.refused(now), Some(FIRST_REST));
            now += FIRST_REST + REST_FORGOTTEN;
        }
        assert_eq!(rest.refused(now - Duration::from_millis(1)), Some(FIRST_REST * 2));
    }

    #[test]
    fn a_generator_that_rests_is_not_given_up() {
        // (No other test asks for this one, and it is offered in none.)
        assert_eq!(super::rests(Generator::Fsr), None);
        super::rest(Generator::Fsr, "no textures, says a test");
        assert!(super::rests(Generator::Fsr).is_some_and(|left| left <= FIRST_REST));
        assert!(super::GAVE_UP[Generator::Fsr.index()].get().is_none());
        assert_eq!(super::rests(Generator::Mvfg), None, "each by itself");
    }

    /// One list that did not run is a pause; one that never runs is the end after the last pause.
    #[test]
    fn a_list_that_did_not_run_is_a_pause_and_not_tried_for_ever() {
        // (No other test asks for this one, and it is offered in none.)
        let given_up = || super::GAVE_UP[Generator::Ditto.index()].get();
        for _ in 0..super::MOST_RESTS {
            super::list_did_not_run(Generator::Ditto);
            assert!(super::rests(Generator::Ditto).is_some());
            assert_eq!(given_up(), None);
        }
        super::list_did_not_run(Generator::Ditto);
        assert!(given_up().is_some_and(|why| why.starts_with("a list of ours did not run")));
    }

    #[test]
    fn a_generator_is_given_up_at_the_eighth_failure_in_a_row() {
        assert_eq!(FAILURES_TO_GIVE_UP, 8);
        assert!((0..8).all(|failures| !gives_up(failures)));
        assert!(gives_up(8) && gives_up(9));
    }

    #[test]
    fn the_reason_names_the_count_and_the_last_failure() {
        let why =
            failures_in_a_row("an evaluation returned 0xbad00005 (InvalidParameter: a parameter)");
        assert_eq!(
            why,
            "8 generations failed in a row, the last: an evaluation returned 0xbad00005 (InvalidParameter: a parameter)"
        );
    }

    #[test]
    fn what_to_try_is_said_for_dlss_with_the_models_version_and_the_other_generators() {
        let said = to_try(Generator::Dlss, true, || {
            "the nvngx_dlssg.dll loaded is version 310.2.1.0".to_owned()
        })
        .expect("advice");
        assert!(
            said.starts_with(
                "another version of nvngx_dlssg.dll in the model folder CMAC_DLSS_PATH (the nvngx_dlssg.dll loaded \
                 is version 310.2.1.0), or another generator"
            ),
            "{said}"
        );
        assert!(
            said.contains("with none named, GDFG takes over where it can"),
            "{said}"
        );
        assert!(
            said.contains("CMAC_FRAME_GENERATOR=gdfg, mvfg or ditto"),
            "{said}"
        );
    }

    #[test]
    fn without_a_model_folder_what_to_try_names_the_programs_own() {
        let said = to_try(Generator::Dlss, false, || {
            "its version is not known".to_owned()
        })
        .expect("advice");
        assert!(
            said.starts_with(
                "another version of nvngx_dlssg.dll in cmac.exe's folder, as CMAC_DLSS_PATH names no model folder (its \
                 version is not known), or another generator"
            ),
            "{said}"
        );
    }

    #[test]
    fn nothing_to_try_is_said_for_the_other_generators_and_no_file_is_read() {
        for generator in [Generator::Fsr, Generator::Mvfg, Generator::Ditto, Generator::Gdfg] {
            assert_eq!(
                to_try(generator, true, || panic!("the version was asked for")),
                None,
                "{generator:?}"
            );
        }
    }

    #[test]
    fn the_line_says_the_generator_why_and_what_follows() {
        assert_eq!(
            give_up_line(Generator::Fsr, "no fence", false, None),
            "FSR frame generation is off for the rest of the run: no fence; the other generator takes over where it can"
        );
        assert_eq!(
            give_up_line(Generator::Dlss, "no fence", true, None),
            "DLSS frame generation is off for the rest of the run: no fence; the title's frames are presented as they are"
        );
    }

    #[test]
    fn what_to_try_is_on_a_second_indented_line() {
        let line = give_up_line(
            Generator::Dlss,
            "8 failed, the last: 0xbad00005",
            true,
            Some("another model"),
        );
        let lines: Vec<&str> = line.lines().collect();
        assert_eq!(lines.len(), 2, "{line}");
        assert!(
            lines[0].contains("0xbad00005") && lines[0].ends_with("presented as they are"),
            "{line}"
        );
        assert_eq!(lines[1], "  to try: another model");
    }
}

/// Inputs gathered so far are let go: no present takes them.
fn forget_inputs() {
    {
        let mut pending = held(&PENDING);
        // Recordings still open publish nothing of before.
        INPUT_EPOCH.fetch_add(1, Release);
        pending.clear();
        PENDING_ANY.store(false, Relaxed);
    }
    *held(&SUBMITTED) = None;
    held(&COPIES).clear();
}

/// Takes up `wanted`, the generator and count asked for, at this present
/// of the title's where they are not the ones in use (the module's comment
/// says what each change does); the count in use after.
fn switch(
    presenting: &mut Option<Presenting>,
    host: &Host,
    (swap_chain, present_queue): (&IDXGISwapChain3, Option<&Arc<crate::present_queue::PresentQueue>>),
    window: ([u32; 2], DXGI_FORMAT),
    (generator, wanted): (Generator, u32),
) -> u32 {
    let current = generated_each();
    if wanted == current && (wanted == 0 || running() == Some(generator)) {
        return current;
    }
    if wanted == 0 {
        if let Some(p) = presenting.as_mut() {
            // The last frame's own picture before the caller presents this one. The side
            // is let go once its lists have run, not waited for here.
            p.catch_up(host);
            STOPPED.store(true, Relaxed);
        }
        drop_finished(presenting);
        forget_inputs();
        GENERATED_EACH.store(0, Relaxed);
        RUNNING.store(0, Relaxed);
        tracing::info!("frame generation: off; the title's frames are presented as they are");
        return 0;
    }
    match presenting {
        Some(p) => {
            p.anew = true;
            p.earlier = None;
            p.failures = 0;
            p.reset_cadence();
            p.mv_reset();
            STOPPED.store(false, Relaxed);
        }
        None => {
            // Of frames before it was on, and maybe of one long before.
            forget_inputs();
            let Some(made) = Presenting::new(host, swap_chain, present_queue, window) else {
                give_up(generator, format_args!("no fence"), || None);
                return 0;
            };
            // The pacer's start is kept, failure included: without it nothing would show
            // what waits.
            static PACER: OnceLock<Result<(), String>> = OnceLock::new();
            if let Err(why) = start_worker(&PACER, || {
                std::thread::Builder::new().name("cmac-frame-pacer".into()).spawn(pacer).map(|_| ()).map_err(|e| e.to_string())
            }) {
                give_up(generator, format_args!("pacer startup failed: {why}"), || None);
                return 0;
            }
            *presenting = Some(made);
        }
    }
    GENERATED_EACH.store(wanted, Relaxed);
    RUNNING.store(generator.index() as u32 + 1, Relaxed);
    tracing::info!(
        generated_each = wanted,
        "{} frame generation: on, {wanted} generated to each frame of the title ({}x)",
        generator.name(),
        wanted + 1
    );
    // GDFG's passes built now on a thread of their own, not at its first
    // context (that stalled the title's present 12 s; lane gdfgfix).
    if generator == Generator::Gdfg {
        crate::gdfg::prepare();
    }
    wanted
}

/// The title presents `shown` (a title texture's host copy of `size`)
/// with the planes `over` it, in a window of `window`; `format` is the
/// swap chain's, which fits `shown`. True: its picture is shown by us,
/// after the frames generated before it. False: the caller presents it as
/// it always did (`plain`: it has to, the frame is read back at once), and
/// nothing of ours waits to be shown. `present_queue` is the queue
/// `swap_chain` was made on where that is not the graphics queue
/// (`crate::present_queue`, 2026-12-22): our pictures are then put into its
/// buffers and presented there.
// Eight parts, each its own thing (2026-12-07, for the code checker).
#[allow(clippy::too_many_arguments)]
pub(crate) fn present(
    host: &Host,
    swap_chain: &IDXGISwapChain3,
    present_queue: Option<&Arc<crate::present_queue::PresentQueue>>,
    shown: &crate::resource::HostTexture,
    over: &[Over],
    size: [u32; 2],
    window: [u32; 2],
    format: DXGI_FORMAT,
    plain: bool,
) -> bool {
    // The frame's colour without the interface: this present's texture joins the
    // ring of textures the title presents, and the first copy submitted for it
    // since its last present, if any, is it (`crate::hudless`). Consumed
    // here whether or not this frame is generated: a copy of an earlier
    // frame's composite is never taken for a later one's.
    let hudless = crate::hudless::presented(&shown.texture);
    if crate::xefg::presents() {
        // Intel's swap chain generates (`crate::xefg`): one generator at a time.
        return false;
    }
    let target = wanted();
    if target.1 == 0 && generated_each() == 0 {
        // Off: a stopped presenting side goes once its lists have run, and
        // input copies nothing takes any more are let go.
        if STOPPED.load(Relaxed) {
            drop_finished(&mut held(&PRESENTING));
        }
        clean_idle_inputs();
        return false;
    }
    // (Mud-Vision: how long the title waits here behind the pacer's Present calls, 1023 aux 1. Off: as before.)
    let lock_asked = mudvision::on().then(Instant::now);
    let mut presenting = held(&PRESENTING);
    if let Some(lock_asked) = lock_asked {
        mudvision::present::title_waited(lock_asked.elapsed());
    }
    let _zone = cmac_tracy::zone!("frame generation: present");
    let each = switch(&mut presenting, host, (swap_chain, present_queue), (window, format), target);
    if each == 0 {
        return false;
    }
    let generator = target.0;
    let Some(p) = presenting.as_mut() else { return false };
    p.mv_follow();
    if p.swap_chain != *swap_chain {
        p.swap_chain = swap_chain.clone();
        // Its queue goes with the swap chain (`crate::present_queue`,
        // 2026-12-22). The one before was let go only once its queue had run
        // everything (`Host::present`); the next list of ours waits for the
        // last one all the same, whichever queue either is on.
        p.own = present_queue.cloned();
        if p.last_on.is_some() {
            p.last_on = Some(crate::present_queue::On::Elsewhere);
        }
        p.reset_cadence();
        p.mv_reset();
    }
    // (A frame that steps aside below records no list of ours.)
    p.land();
    // What still waits is shown in the window as it was when it was made.
    let caught_up = p.catch_up(host);
    // GDFG's side (`gdfg_side`): Anti-Lag 2's end-of-frame mark, the shot
    // key, the pacing's lines, and how far a gap frame shown since the last
    // picture carried it on.
    let gdfg = generator == Generator::Gdfg;
    // Mud-Vision, a mode of GDFG (`crate::gdfg::mudvision`): N is not interpolated; its picture is
    // kept and shown as soon as it is copied, and the slides after it are its pacing's.
    let mv = gdfg && mudvision::on();
    let gap_ahead = if gdfg {
        crate::antilag::gdfg_end_of_rendering();
        gdfg_side::poll_shot_key();
        p.gdfg.say(gdfg_side::lane_ready(host));
        p.gdfg.newer()
    } else {
        None
    };
    p.window = (window, format);
    TITLE_FRAMES.fetch_add(1, Relaxed);
    let now = Instant::now();
    // 2x: the cadence; none for 3x and 4x.
    // (Not under Mud-Vision: its own pacing.)
    let cadence = (each == 1 && !mv).then(|| p.cadence.arrive(now, focused_window(swap_chain)));
    if let Some(last) = p.last.replace(now) {
        p.step = now.duration_since(last);
        // After a hitch the earlier frame is no neighbour of this one (2026-12-21; the
        // Streamline side does the same, [`streamline_frame`]).
        if history_gap(&mut p.usual, p.step) {
            p.anew = true;
            p.earlier = None;
        }
        // Half the last step and half the one before: one long frame does
        // not double the next frame's steps.
        let step = clamp_step(p.step);
        p.interval = (p.interval + step) / 2;
        if gdfg {
            p.gdfg.frame_time(p.step);
        }
    }
    let inputs = held(&SUBMITTED).take();
    // Why this frame is presented as it is, if it is.
    let aside = |p: &mut Presenting, counter: &AtomicU64| {
        counter.fetch_add(1, Relaxed);
        // Nothing generated for it: counted for the frame cap (2026-12-09).
        passed_over();
        p.anew = true;
        p.earlier = None;
        // 2x: no sooner than a quarter interval after the last real picture.
        if each == 1 && let Some(at) = p.cadence.earliest_real() {
            wait_for_picture(at);
        }
        p.cadence.paired = false;
        false
    };
    if plain {
        return aside(p, &STEPPED_ASIDE);
    }
    if cadence == Some(None) {
        // Warm-up, focus or a discontinuity: the real frame alone.
        passed_over();
        p.anew = true;
        p.earlier = None;
        return false;
    }
    let Some(inputs) = inputs else { return aside(p, &NO_INPUTS) };
    // (`CMAC_FG_CAMERA`: the title's camera, or the dispatch's projection alone; 2026-12-22.)
    let view = match fg_camera() {
        FgCamera::Real => inputs.camera.as_ref().and_then(|camera| View::of(camera, &inputs)),
        FgCamera::Projection => View::projection_only(inputs.planes, inputs.fov, inputs.render, inputs.depth_inverted),
    };
    let Some(view) = view else {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(
                camera = ?inputs.camera,
                planes = ?inputs.planes,
                fov = inputs.fov,
                "frame generation: the title's viewport record is not the camera of its upscaler dispatch (no \
                 record, axes not of length one and at right angles, or other planes or field of view); such frames \
                 are presented as they are (said once; counted)"
            );
        }
        return aside(p, &NO_CAMERA);
    };
    {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::debug!(
                camera = ?inputs.camera,
                render = format_args!("{}x{}", inputs.render[0], inputs.render[1]),
                motion_vectors = format_args!("{}x{} scale {} {}", inputs.vectors_size[0], inputs.vectors_size[1], inputs.vectors_scale[0], inputs.vectors_scale[1]),
                jitter = format_args!("{} {}", inputs.jitter[0], inputs.jitter[1]),
                depth_inverted = inputs.depth_inverted,
                picture = format_args!("{}x{} format {}", size[0], size[1], format.0),
                window = format_args!("{}x{}", window[0], window[1]),
                planes_over = over.len(),
                "frame generation: the first frame with inputs"
            );
        }
    }
    let failed = &FAILED[generator.index()];
    let picture = (size[0], size[1], format.0);
    let wanted = Made {
        generator,
        picture,
        render: inputs.render,
        flags: match generator {
            Generator::Dlss | Generator::Mvfg | Generator::Gdfg => 0,
            Generator::Fsr | Generator::Ditto => {
                crate::fsrfg::flags(inputs.depth_inverted, inputs.vectors_jittered, inputs.vectors_at_output, format)
            }
        },
    };
    if p.refused == Some(wanted) {
        return aside(p, failed);
    }
    let count = picture_count(mv, each, if mv { mudvision::switches::slide_cap(asked()) } else { 0 });
    // (Mud-Vision's picture ring: N's pictures are the oldest set's, made again; off, as before.)
    if mv {
        p.mv_rotate(mudvision::frame::ring().last().0);
    }
    let Some(pictures) = p.pictures_for(size, format, count, over) else {
        rest(generator, "no textures for the generated frames");
        return aside(p, failed);
    };
    let reset = p.anew || inputs.reset || p.earlier.is_none();
    let earlier = p.earlier.unwrap_or(view);
    let mut feature = p.feature.clone().filter(|f| f.made_for == wanted);
    let mut made = None;
    // Why the generation failed, if it did.
    let mut failure: Option<String> = None;
    let mut eval_invalid_param = false;
    let swap_chain = p.swap_chain.as_raw();
    let frame_ms = p.step.as_secs_f32() * 1000.0;
    // The colour without the interface is only wanted where the interface is no
    // plane of the present ([`crate::hudless`]).
    let hudless = if over.is_empty() { hudless } else { None };
    // GDFG on its compute lane, and our copy of the picture without the
    // interface for the lane and the gap frames (`gdfg_side`). Deferred: the
    // in-between frames are made on the lane after this list. (Not where the
    // presents have a queue of their own: the lane's pictures are put back by
    // a list of the graphics queue, and the next one may be the presents'.)
    // (Mud-Vision: no lane, nothing interpolated; the copy is its slides' N.)
    let lane = gdfg && !mv && p.own.is_none() && gdfg_side::lane_ready(host);
    let hudless_copy = if gdfg && (lane || gdfg_side::gaps_on() || mv) {
        hudless.as_ref().and_then(|h| p.gdfg.hudless_copy(h, size))
    } else {
        None
    };
    let mut deferred = false;
    // (Mud-Vision: N's stash of the game's motion, for slide 1; 0: none.)
    let mut mv_stash = 0;
    // The pictures are made on the graphics queue, with or without a queue for the presents.
    let ran = p.run(host, CARD_KEPT, None, |list, zones| {
        if feature.is_none() {
            made = Some(make_feature(list, wanted).map(Arc::new));
            feature = made.clone().flatten();
        }
        // SAFETY: an open list of ours; the title's textures, read where
        // the layouts they have hold a copy's read or bracketed to where
        // one does (`crate::barriers::bracket`); our pictures and copies in
        // their states of rest, which they are left in.
        unsafe {
            let (mut read, mut unread) = crate::barriers::bracket(shown, crate::barriers::ACCESS_COPY_SOURCE);
            for plane in over {
                let (there, from) = crate::barriers::bracket(plane.0, crate::barriers::ACCESS_COPY_SOURCE);
                read.extend(there);
                unread.extend(from);
            }
            crate::barriers::record_textures(list, &read);
            list.ResourceBarrier(&[transition(&pictures.kept, PICTURE_REST, D3D12_RESOURCE_STATE_COPY_DEST)]);
            list.CopyResource(&pictures.kept, &shown.texture);
            for ((ours, _), plane) in pictures.over.iter().zip(over) {
                list.ResourceBarrier(&[transition(ours, OVER_REST, D3D12_RESOURCE_STATE_COPY_DEST)]);
                list.CopyResource(ours, &plane.0.texture);
                list.ResourceBarrier(&[transition(ours, D3D12_RESOURCE_STATE_COPY_DEST, OVER_REST)]);
            }
            crate::barriers::record_textures(list, &unread);
            list.ResourceBarrier(&[transition(
                &pictures.kept,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )]);
            if let Some(feature) = &feature {
                let to_write: Vec<_> = pictures
                    .generated
                    .iter()
                    .map(|g| transition(g, PICTURE_REST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS))
                    .collect();
                // (None under Mud-Vision with no slide asked for.)
                if !to_write.is_empty() {
                    list.ResourceBarrier(&to_write);
                }
                // The colour without the interface, read by the evaluation
                // (ours, a copy's destination at rest).
                if let Some(hudless) = &hudless {
                    list.ResourceBarrier(&[transition(
                        hudless,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                    )]);
                }
                // (GDFG: our copy of it, read by the lane or a gap frame
                // after this one's picture; at rest as a shader's read.)
                if let (Some(hudless), Some(copy)) = (&hudless, &hudless_copy) {
                    let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
                    list.ResourceBarrier(&[
                        transition(hudless, read, D3D12_RESOURCE_STATE_COPY_SOURCE),
                        transition(copy, read, D3D12_RESOURCE_STATE_COPY_DEST),
                    ]);
                    list.CopyResource(copy, hudless);
                    list.ResourceBarrier(&[
                        transition(hudless, D3D12_RESOURCE_STATE_COPY_SOURCE, read),
                        transition(copy, D3D12_RESOURCE_STATE_COPY_DEST, read),
                    ]);
                }
                let to_lane = lane && matches!(feature.of, Of::Gdfg(_));
                deferred = to_lane;
                zones.mark(list, feature.made_for.generator.card_name());
                match &feature.of {
                    Of::Ngx(ngx) => {
                        let evaluation = Evaluation {
                            feature: ngx,
                            pictures: &pictures,
                            inputs: &inputs,
                            view: &view,
                            clip_to_earlier: single(&view.clip_to_clip_of(&earlier)),
                            earlier_to_clip: single(&earlier.clip_to_clip_of(&view)),
                            reset,
                            count: each,
                            hudless: hudless.as_ref(),
                        };
                        for index in 1..=each {
                            let result = evaluate(list, &evaluation, index);
                            if !succeeded(result) {
                                eval_invalid_param = result == NGX_INVALID_PARAMETER;
                                failure = Some(evaluation_failure(result));
                                break;
                            }
                        }
                    }
                    Of::Fsr(context) => {
                        // DittoSR's generation ignores the picture without the
                        // interface its configuration names, and moves all it is
                        // given: it is given that picture, and the interface is
                        // put back over its frame, unmoved ([`crate::mvfg::interface`]).
                        let bare = hudless.as_ref().filter(|h| {
                            context.library() == crate::ffx::Library::Ditto && crate::mvfg::interface_ready() && {
                                let (a, b) = (h.GetDesc(), pictures.kept.GetDesc());
                                (a.Width, a.Height, a.Format) == (b.Width, b.Height, b.Format)
                            }
                        });
                        let [right, up, forward, position] = view.axes();
                        let frame = crate::fsrfg::Frame {
                            swap_chain,
                            depth: &inputs.copies.depth,
                            vectors: &inputs.copies.vectors,
                            picture: bare.unwrap_or(&pictures.kept),
                            output: &pictures.generated[0],
                            size,
                            format,
                            render: inputs.render,
                            jitter: inputs.jitter,
                            vectors_scale: inputs.vectors_scale,
                            planes: inputs.planes,
                            fov: inputs.fov,
                            frame_ms,
                            reset,
                            position,
                            up,
                            right,
                            forward,
                            hudless: hudless.as_ref(),
                        };
                        failure = context.generate(list, &frame).err();
                        if let (None, Some(bare)) = (&failure, bare) {
                            let generated = &pictures.generated[..1];
                            if let Err(why) = crate::mvfg::interface(list, &pictures.kept, bare, generated, size, format) {
                                static SAID: AtomicBool = AtomicBool::new(false);
                                if !SAID.swap(true, Relaxed) {
                                    tracing::warn!("DittoSR frame generation: the interface not put back ({why})");
                                }
                            }
                        }
                    }
                    Of::Mvfg(context) => {
                        let frame = crate::mvfg::Frame {
                            depth: &inputs.copies.depth,
                            vectors: &inputs.copies.vectors,
                            picture: &pictures.kept,
                            outputs: &pictures.generated,
                            size,
                            format,
                            render: inputs.vectors_size,
                            vectors_scale: inputs.vectors_scale,
                            planes: inputs.planes,
                            depth_inverted: inputs.depth_inverted,
                            reset,
                        };
                        failure = context.generate(list, &frame).err();
                    }
                    // Mud-Vision: nothing interpolated; N's motion is stashed for its slide 1
                    // (`crate::gdfg::with_stash`), numbered apart from GDFG's own.
                    Of::Gdfg(_) if mv => {
                        const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
                        let game = next_mv_stash();
                        let stashed = crate::gdfg::stash(&crate::gdfg::GameMotion {
                            list,
                            frame: game,
                            motion: (&inputs.copies.vectors, READ),
                            depth: (&inputs.copies.depth, READ),
                            render: inputs.render,
                            grid: inputs.vectors_size,
                            scale: inputs.vectors_scale,
                            inverted: inputs.depth_inverted,
                            reactive: inputs.masks.as_ref().and_then(|m| m.reactive.as_ref()).map(|r| (r, mudvision::masks::REST)),
                            transparency: inputs.masks.as_ref().and_then(|m| m.transparency.as_ref()).map(|t| (t, mudvision::masks::REST)),
                            camera: inputs.gdfg_camera,
                        });
                        mv_stash = if stashed { game } else { 0 };
                    }
                    // (On the lane: made there after this list.)
                    Of::Gdfg(_) if to_lane => {}
                    Of::Gdfg(context) => {
                        // (The picture without the interface, where taken,
                        // is in the state of a shader's read here.)
                        let frame = crate::gdfg::Frame {
                            depth: &inputs.copies.depth,
                            vectors: &inputs.copies.vectors,
                            picture: &pictures.kept,
                            outputs: &pictures.generated,
                            hudless: hudless.as_ref(),
                            render: inputs.render,
                            grid: inputs.vectors_size,
                            vectors_scale: inputs.vectors_scale,
                            camera: inputs.gdfg_camera,
                            depth_inverted: inputs.depth_inverted,
                            reset,
                        };
                        failure = context.generate(list, &frame).err();
                    }
                }
                let to_show: Vec<_> = pictures
                    .generated
                    .iter()
                    .map(|g| transition(g, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, PICTURE_REST))
                    .collect();
                // (On the lane: the lane's pictures stay as it takes them,
                // put back by our next list, `gdfg_side::LaneBack`.)
                if !to_lane && !to_show.is_empty() {
                    list.ResourceBarrier(&to_show);
                }
                if let Some(hudless) = &hudless {
                    list.ResourceBarrier(&[transition(
                        hudless,
                        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                    )]);
                }
            }
            if !deferred {
                list.ResourceBarrier(&[transition(&pictures.kept, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, PICTURE_REST)]);
            }
        }
    });
    // What the list names, until it has run. (Mud-Vision's mask copies too: its stash reads them in this list,
    // and `mudvision::masks` reuses a set only once nobody else holds it.)
    p.retire(Box::new((pictures.clone(), inputs.copies.clone(), feature.clone(), hudless.clone(), hudless_copy.clone(), inputs.masks.clone())));
    // GDFG on its compute lane (`gdfg_side`): the in-between frames made
    // there, behind this list's copy, while the title's next frame is drawn;
    // where the lane takes nothing, on the graphics queue after all.
    let mut lane_gate = None;
    if deferred
        && ran
        && let Some(feature) = &feature
        && let Of::Gdfg(context) = &feature.of
    {
        let frame = crate::gdfg::Frame {
            depth: &inputs.copies.depth,
            vectors: &inputs.copies.vectors,
            picture: &pictures.kept,
            outputs: &pictures.generated,
            hudless: hudless_copy.as_ref(),
            render: inputs.render,
            grid: inputs.vectors_size,
            vectors_scale: inputs.vectors_scale,
            camera: inputs.gdfg_camera,
            depth_inverted: inputs.depth_inverted,
            reset,
        };
        let keep = Box::new((pictures.clone(), inputs.copies.clone(), feature.clone(), hudless_copy.clone(), inputs.masks.clone()));
        match gdfg_side::to_lane(p, host, context, &frame, keep) {
            Some((result, fence, value)) => {
                failure = result.err();
                lane_gate = Some((fence, value));
            }
            None => {
                let mut made_here = Err("a list of ours did not run".to_owned());
                let ran_here = p.run(host, CARD_KEPT, None, |list, _| {
                    made_here = context.generate(list, &frame);
                    let mut back: Vec<_> = pictures
                        .generated
                        .iter()
                        .map(|g| transition(g, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, PICTURE_REST))
                        .collect();
                    back.push(transition(&pictures.kept, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, PICTURE_REST));
                    // SAFETY: an open list of ours; our pictures as the list before left them.
                    unsafe { list.ResourceBarrier(&back) };
                });
                if !ran_here {
                    made_here = Err("a list of ours did not run".to_owned());
                }
                failure = made_here.err();
                p.retire(Box::new((pictures.clone(), inputs.copies.clone(), feature.clone(), hudless_copy.clone(), inputs.masks.clone())));
            }
        }
    }
    match made {
        Some(Some(new)) => {
            if let Some(old) = p.feature.replace(new) {
                p.retire(Box::new(old));
            }
        }
        Some(None) => p.refused = Some(wanted),
        None => {}
    }
    if !ran {
        // Nothing of ours ran: the caller's copy shows the frame. (A feature may have been
        // made in that list: it is made anew after the pause.)
        p.feature = None;
        list_did_not_run(generator);
        return aside(p, failed);
    }
    if feature.is_none() || failure.is_some() {
        failed.fetch_add(1, Relaxed);
        if let Some(why) = failure {
            if eval_invalid_param {
                warn_if_dlss_version_mismatch();
            }
            static SAID: [AtomicBool; 5] = [const { AtomicBool::new(false) }; 5];
            if !SAID[generator.index()].swap(true, Relaxed) {
                tracing::error!(
                    "{} frame generation: {why}; the frame is presented as it is (said once; counted)",
                    generator.name()
                );
            }
            p.failures += 1;
            if gives_up(p.failures) {
                give_up(
                    generator,
                    format_args!("{}", failures_in_a_row(&why)),
                    || {
                        to_try(
                            generator,
                            crate::dlss::model_folder().is_some(),
                            dlssg_version,
                        )
                    },
                );
            }
        }
        // The title's picture is in ours: shown from there, once.
        if each == 1 {
            p.real_only(host);
        } else {
            p.anew = true;
            p.earlier = None;
            let _ = p.show(host, Shown::Kept);
        }
        // Nothing generated for it: counted for the frame cap (2026-12-09).
        passed_over();
        return true;
    }
    // Generated: the frame cap counts the generated frames again (2026-12-09).
    PASSED_OVER.store(0, Relaxed);
    p.failures = 0;
    p.anew = false;
    p.earlier = Some(view);
    RESETS.fetch_add(u64::from(reset), Relaxed);
    // Mud-Vision: N's own picture shown by its side's pacer turn (`mudvision::present::tick`, which
    // shows it at once, after the waitable wait), never held back and never queued here as well; its
    // slides are planned from there. (N was counted in its frame ring at the title's present,
    // `mudvision::present::title_presented`.)
    if mv {
        // (With the split, the last list on the graphics queue, on its own fence: [`MvSplit`].)
        let made = p.mv_split.as_ref().map_or(p.sent, |s| s.last_gfx);
        p.mv_n = MvFrameN { hudless: hudless_copy.clone(), stash_game: mv_stash, made };
        p.anchor = None;
        // (Anti-Lag 2's end of N's rendering, its marks variant only.)
        crate::antilag::mudvision_end_of_rendering();
        let mut side = std::mem::take(&mut p.mv);
        side.at_title_present(host, p);
        p.mv = side;
        drop(presenting);
        WAITING.notify_one();
        return true;
    }
    GENERATED[generator.index()].fetch_add(u64::from(each), Relaxed);
    if gdfg {
        p.gdfg.generated_for();
    }
    crate::host::frames_generated();
    // GDFG with the AMD engine's pacing (`gdfg_side`): the frame's pictures
    // shown once the card has made them, a step apart, none sooner than a
    // step after the last; a gap frame may follow the title's own.
    if gdfg && gdfg_side::pace_on() {
        p.gdfg.gap_source(crate::gdfg::last_stashed(), hudless_copy.clone(), reset);
        let on_lane = lane_gate.is_some();
        // (Once Mud-Vision's picture ring has run, our lists on the graphics queue signal their own fence: [`MvSplit`].)
        let gate = lane_gate.unwrap_or_else(|| p.behind_graphics());
        gdfg_side::queue(p, each, now, gate, on_lane, gap_ahead);
        drop(presenting);
        WAITING.notify_one();
        return true;
    }
    // 2x: the generated picture only where it keeps the pair evenly spaced, and the
    // title's own half an interval after it.
    if each == 1 && let Some(interval) = p.cadence.interval {
        if !p.cadence.permit(Instant::now(), caught_up) {
            DROPPED.fetch_add(1, Relaxed);
            if gdfg {
                p.gdfg.let_go(1);
            }
            p.real_only(host);
            return true;
        }
        let before = p.sent;
        let first = p.show(host, Shown::Generated(0));
        let due = match first {
            Some((entered, 0)) => entered.checked_add(interval / 2),
            _ => None,
        };
        let Some(due) = due else {
            DROPPED.fetch_add(1, Relaxed);
            if let Some((_, hr)) = first
                && hr > 0
            {
                // Occlusion and other statuses are ambiguous: not replayed.
                UNDELIVERED.fetch_add(1, Relaxed);
                p.anew = true;
                p.earlier = None;
            } else {
                p.real_only(host);
            }
            return true;
        };
        if p.midframe() {
            let prev = MIDFRAME_LISTS.swap(0, Relaxed);
            let target = p.mid.arm_for_next_frame(prev, each);
            if p.sent > before {
                p.mid.push_observe(p.sent, true, false);
                MIDFRAME_TARGET.store(target, Release);
            } else {
                MIDFRAME_TARGET.store(0, Release);
            }
        }
        p.anchor = None;
        p.waiting.push_back((due, Shown::Kept));
        drop(presenting);
        WAITING.notify_one();
        return true;
    }
    // The first generated frame now; the others and the title's own at
    // even steps of its frame time.
    let before = p.sent;
    let _ = p.show(host, Shown::Generated(0));
    if p.midframe() {
        let prev = MIDFRAME_LISTS.swap(0, Relaxed);
        let target = p.mid.arm_for_next_frame(prev, each);
        if p.sent > before {
            p.mid.push_observe(p.sent, true, false);
            MIDFRAME_TARGET.store(target, Release);
        } else {
            MIDFRAME_TARGET.store(0, Release);
        }
    }
    // The steps start when the card has made that picture (`pacer`).
    p.anchor = pace_from_made().then_some((p.sent, now));
    let step = p.interval / (each + 1);
    for k in 1..each {
        p.waiting.push_back((now + step * k, Shown::Generated(k as usize)));
    }
    p.waiting.push_back((now + step * each, Shown::Kept));
    drop(presenting);
    WAITING.notify_one();
    true
}

/// How often in a row a change of the swap chain was put off: lists of ours that name its
/// buffers still ran after the 2 s they are waited for.
static PUT_OFF: AtomicU32 = AtomicU32::new(0);

/// The most in a row, about 20 s in which the window keeps its last picture: past that the
/// card does not come back, and the run ends with a report.
const PUT_OFF_MOST: u32 = 10;

#[derive(Debug, PartialEq, Eq)]
enum Change {
    Now,
    /// At a later present: the buffers are still the card's.
    PutOff,
    Never,
}

/// What becomes of a change of the swap chain, by whether all lists of ours `ran`.
fn change(ran: bool, put_off: &AtomicU32) -> Change {
    if ran {
        put_off.store(0, Relaxed);
        Change::Now
    } else if put_off.fetch_add(1, Relaxed) + 1 < PUT_OFF_MOST {
        Change::PutOff
    } else {
        Change::Never
    }
}

/// Waits for `p`'s lists; whether the swap chain may be changed now. If not, it stays as it
/// is until the next present.
fn may_change(p: &mut Presenting) -> bool {
    let settled = p.settle();
    match change(settled.is_ok(), &PUT_OFF) {
        Change::Now => true,
        Change::PutOff => {
            tracing::warn!(?settled, "frame generation: lists of ours still ran after 2 s, so the swap chain is not changed yet; tried again at the next present");
            false
        }
        Change::Never => crate::host::fail(format_args!(
            "frame generation: lists of ours still ran after {PUT_OFF_MOST} waits of 2 s ({settled:?}); the swap chain cannot be changed"
        )),
    }
}

// Take the pacer's state out while waiting. A timed-out queue still owns its buffers, so
// keep the old presenter intact and retry on the next picture.
pub(crate) fn prepare_change(recreate: bool) -> Option<()> {
    if !crate::rev5::chain() {
        if !before_resize() {
            let _ = for_streamline(false);
            return None;
        }
        crate::slfg::resizing();
        return Some(());
    }
    MIDFRAME_TARGET.store(0, Release);
    let mut old = held(&PRESENTING).take();
    if let Some(p) = &mut old {
        p.mid.observe.clear();
        DROPPED.fetch_add(p.waiting.len() as u64, Relaxed);
        CANCELED.fetch_add(p.waiting.len() as u64, Relaxed);
        p.waiting.clear();
        p.reset_cadence();
        p.anchor = None;
        p.anew = true;
        p.earlier = None;
        p.mv_reset();
        if !may_change(p) {
            *held(&PRESENTING) = old;
            let _ = for_streamline(false);
            return None;
        }
        p.land();
    }
    if recreate {
        GENERATED_EACH.store(0, Relaxed);
        RUNNING.store(0, Relaxed);
        crate::slfg::resizing();
        if old.is_some() {
            forget_inputs();
        }
        drop(old);
    } else {
        *held(&PRESENTING) = old;
        crate::slfg::resizing();
    }
    Some(())
}

/// [`prepare_change`] where the swap chain is made again for the same window while this side generates on
/// (Mud-Vision turned on or off, `Host::present`): this side goes too, once every list of ours has run, the lane's
/// among them. It holds the old swap chain, and Windows makes no second one for a window while anything
/// holds the first ("Access is denied": every present after it showed nothing). The next present makes it anew.
pub(crate) fn prepare_remake() -> Option<()> {
    MIDFRAME_TARGET.store(0, Release);
    let mut presenting = held(&PRESENTING);
    if let Some(p) = presenting.as_mut() {
        if !quiet(p) || !p.gdfg.reap_lane() {
            drop(presenting);
            let _ = for_streamline(false);
            return None;
        }
        p.land();
        GENERATED_EACH.store(0, Relaxed);
        RUNNING.store(0, Relaxed);
        STOPPED.store(false, Relaxed);
        *presenting = None;
        forget_inputs();
    }
    drop(presenting);
    crate::slfg::resizing();
    Some(())
}

/// The swap chain's buffers are about to be made again: nothing of ours
/// waits to be shown, and, if true, no list of ours that names a buffer still
/// runs. False: they must not be made again yet.
#[must_use]
fn before_resize() -> bool {
    MIDFRAME_TARGET.store(0, Release);
    held(&PRESENTING).as_mut().is_none_or(quiet)
}

/// [`before_resize`] of the side there is.
fn quiet(p: &mut Presenting) -> bool {
    p.mid.observe.clear();
    DROPPED.fetch_add(p.waiting.len() as u64, Relaxed);
    CANCELED.fetch_add(p.waiting.len() as u64, Relaxed);
    p.waiting.clear();
    p.reset_cadence();
    p.anchor = None;
    p.anew = true;
    p.earlier = None;
    p.mv_reset();
    may_change(p)
}

/// Whether the steps between shown pictures start when the card has made
/// the first generated one (`CMAC_FG_PACE_MADE`, on unless `0`) or at the
/// title's present, as before.
fn pace_from_made() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("CMAC_FG_PACE_MADE").map_or(true, |v| v.trim() != "0"))
}

/// Clamps a measured title frame step before smoothing into `Presenting::interval`.
fn clamp_step(step: Duration) -> Duration {
    step.clamp(Duration::from_millis(4), Duration::from_millis(160))
}

/// Maximum fence-wait / schedule-shift budget for `pacer()`'s anchor.
///
/// `present()` queues `Shown::Kept` at `interval * each / (each + 1)` after the
/// title's present, and `pacer()` adds the anchor shift to every waiting entry.
/// Capping the shift at `interval / (each + 1)` minus a small margin keeps
/// `Kept` strictly ahead of the next title present at every rate, 2x to 6x.
fn anchor_wait_cap(interval: Duration, each: u32) -> Duration {
    let slot = interval / (each.max(1) + 1);
    let margin = Duration::from_millis(1).min(slot / 4);
    slot.saturating_sub(margin)
}

/// Safety fallback deadline for midframe-paced `Kept(N)` once `Gen(N)` completes
/// on the GPU at `since + took` (`took >= step / 2`).
///
/// While GPU-bound, `graphics_submitted()` normally injects `Kept(N)` earlier at
/// the 50% command-list mark of frame N+1. If the CPU stalls before reaching that
/// mark, holding `Kept(N)` past `Gen_completed + step` (`since + took + step`)
/// cannot improve pacing and only leaves the GPU idle until the stall clears.
fn midframe_safety_deadline(since: Instant, took: Duration, step: Duration) -> Instant {
    since + took + step
}

/// The pacer's sleep under Mud-Vision: `wait` (its side's), cut short to when the next picture that
/// waits (`next`) is due.
fn sooner(wait: Duration, next: Option<Instant>, now: Instant) -> Duration {
    next.map_or(wait, |at| wait.min(at.saturating_duration_since(now)))
}

/// The thread that shows the pictures that wait, each at its time.
fn pacer() {
    crate::host::frame_thread();
    let Some(host) = crate::host::host() else { return };
    let mut presenting = held(&PRESENTING);
    loop {
        if let Some(p) = presenting.as_mut() {
            p.land();
            if p.midframe() {
                p.mid.drain_completed(&p.fence);
            }
        }
        // Mud-Vision's side (`mudvision::present`): the title's own picture as soon as it is due,
        // then the slides, each recorded and shown at its time; the pacer sleeps until the sooner
        // of the two.
        let mv = mudvision::on();
        if mv && let Some(p) = presenting.as_mut() {
            if let Some((shown, skipped)) = take_due(&mut p.waiting, Instant::now()) {
                if skipped != 0 { DROPPED.fetch_add(skipped, Relaxed); }
                let _zone = cmac_tracy::zone!("frame generation: show a waiting picture");
                p.show(host, shown);
            }
            if let Some(wait) = mudvision::present::tick(p, host) {
                // (Its spin to a record point and the frame-latency wait are made without this lock, so
                // the title's present never waits behind them.)
                if mudvision::present::wants_outside() {
                    drop(presenting);
                    mudvision::present::wait_outside();
                    presenting = held(&PRESENTING);
                    continue;
                }
                let wait = sooner(wait, p.waiting.front().map(|&(at, _)| at), Instant::now());
                presenting = WAITING.wait_timeout(presenting, wait).unwrap_or_else(|e| e.into_inner()).0;
                continue;
            }
        }
        // GDFG's side (`gdfg_side`): a frame's pictures timed once the card
        // has made them, and a gap frame where the title's next is late.
        // (Not under Mud-Vision, which paces on its own.)
        if let Some(wait) = presenting.as_mut().filter(|_| !mv).and_then(|p| gdfg_side::tick(p, host)) {
            presenting = WAITING.wait_timeout(presenting, wait).unwrap_or_else(|e| e.into_inner()).0;
            continue;
        }
        // The first generated picture not yet made: once the card has made
        // it, the pictures that wait move by the time that took, so that
        // each follows the one before by a whole step. Looked at every half
        // millisecond; waited for and shifted by at most `anchor_wait_cap`
        // (`interval / (each + 1) - margin`), so the title's own picture
        // (`Kept`, queued at `interval * each / (each + 1)`) always stays
        // strictly ahead of its next present across 2x to 6x.
        // From 4x up, `anchor_deadlines` keeps `Kept` at its own time
        // and fits the generated pictures before it.
        if let Some(p) = presenting.as_mut()
            && let Some((value, since)) = p.anchor
        {
            // SAFETY: our fence.
            let made = unsafe { p.fence.GetCompletedValue() } >= value;
            let took = since.elapsed();
            let each = (p.waiting.len() as u32).max(generated_each()).max(1);
            let most = anchor_wait_cap(p.interval, each);
            let mid_armed = midframe_on() && MIDFRAME_TARGET.load(Acquire) != 0;
            if made || (!mid_armed && took >= most) {
                p.anchor = None;
                if mid_armed {
                    let step = p.interval / (each + 1);
                    if took < step / 2 {
                        // Shallow GPU queue (CPU-bound / capped / menu): let the CPU timer pace it.
                        MIDFRAME_TARGET.store(0, Release);
                        for (at, _) in p.waiting.iter_mut() {
                            *at += took;
                        }
                    } else {
                        // Deep GPU queue (GPU-bound): keep midframe injection armed so
                        // `graphics_submitted` inserts `Kept` at the 50% GPU-work mark;
                        // bound the fallback timer to `Gen_completed + step` so a CPU
                        // hitch before the 50% mark never leaves the GPU sitting idle.
                        let safety = midframe_safety_deadline(since, took, step);
                        for (at, _) in p.waiting.iter_mut() {
                            *at = safety;
                        }
                    }
                } else {
                    // From 4x up the title's own picture keeps its deadline
                    // (upstream #2577, taken 2026-12-10); 2x and 3x shift as before.
                    anchor_deadlines(&mut p.waiting, since, took.min(most));
                }
            } else {
                presenting = WAITING
                    .wait_timeout(presenting, Duration::from_micros(500))
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
                continue;
            }
        }
        let due = presenting.as_ref().and_then(|p| p.waiting.front().map(|(at, _)| *at));
        let observing = midframe_on() && presenting.as_ref().is_some_and(|p| !p.mid.observe.is_empty());
        presenting = match due {
            None if observing => WAITING
                .wait_timeout(presenting, Duration::from_micros(500))
                .unwrap_or_else(|e| e.into_inner())
                .0,
            None => WAITING.wait(presenting).unwrap_or_else(|e| e.into_inner()),
            Some(at) => {
                let now = Instant::now();
                if at > now {
                    let wait = if observing {
                        (at - now).min(Duration::from_micros(500))
                    } else {
                        at - now
                    };
                    WAITING.wait_timeout(presenting, wait).unwrap_or_else(|e| e.into_inner()).0
                } else {
                    if let Some(p) = presenting.as_mut()
                        && let Some((shown, skipped)) = take_due(&mut p.waiting, now)
                    {
                        if skipped != 0 { DROPPED.fetch_add(skipped, Relaxed); }
                        let _zone = cmac_tracy::zone!("frame generation: show a waiting picture");
                        let before = p.sent;
                        p.show(host, shown);
                        if p.midframe() {
                            MIDFRAME_TARGET.store(0, Release);
                            if p.sent > before {
                                p.mid.push_observe(p.sent, false, false);
                            }
                        }
                    }
                    presenting
                }
            }
        };
    }
}

/// The report's line (diagnostics builds): what was counted since the last;
/// none for a stretch it was off all through.
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let seconds = held(&LAST).replace(Instant::now()).map_or(0.0, |last| last.elapsed().as_secs_f64());
    // Telemetry observes only: never polls a fence or waits behind a presenter. A stopped
    // side stays visible until its work drains.
    let holds = PRESENTING.try_lock().ok().map(|p| p.as_ref().map_or(0, |p| p.retiring.len()));
    if generated_each() == 0
        && TITLE_FRAMES.load(Relaxed) == 0
        && holds == Some(0)
        && [&ATTEMPTS, &CANCELED, &UNDELIVERED].iter().all(|n| n.load(Relaxed) == 0)
    {
        return;
    }
    let take = |v: &AtomicU64| v.swap(0, Relaxed) as f64;
    tracing::debug!(
        ?holds,
        attempts = take(&ATTEMPTS),
        generated_successes = take(&GENERATED_PRESENTED),
        statuses = take(&STATUS),
        errors = take(&ERRORS),
        resize_canceled = take(&CANCELED),
        undelivered = take(&UNDELIVERED),
        stale_dispatches = STALE.swap(0, Relaxed),
        "frame generation: presentation outcomes"
    );
    let per_second = |v: f64| if seconds > 0.0 { v / seconds } else { 0.0 };
    let [dlss, fsr, mvfg, ditto, gdfg] = Generator::ALL.map(|g| g.index());
    for (name, index) in [("MVFG", mvfg), ("DittoSR", ditto), ("GDFG", gdfg)] {
        tracing::debug!(
            "  frame generation by {name}: per second {:.1} frames generated; per frame of the title {:.2} failed; \
             since the start {} contexts made",
            per_second(take(&GENERATED[index])),
            take(&FAILED[index]) / frames,
            FEATURES[index].load(Relaxed),
        );
    }
    if FEATURES[gdfg].load(Relaxed) > 0 {
        let [by_vectors, as_they_are] = crate::gdfg::counts();
        tracing::debug!(
            "  GDFG since the start: {by_vectors} frames made from the game's motion, {as_they_are} shown as they are \
             for want of it (menus, paused, resets)"
        );
    }
    let (presented, title) = (take(&PRESENTED), take(&TITLE_FRAMES));
    tracing::debug!(
        "  frame generation {}: per second {:.1} frames generated by DLSS and {:.1} by FSR, {:.1} presented by \
         it, {:.1} of the title's frames; per frame of the title {:.2} input copies, {:.2} presented as they are \
         for no submitted dispatch, {:.2} for no camera, {:.2} read back at once, {:.2} failed with DLSS and \
         {:.2} with FSR (generation, feature or list), {:.2} resets, {:.2} of its own pictures shown late (the \
         next frame was there), {:.2} generated pictures let go; {} inputs of lists never submitted; since the \
         start {} DLSS features and {} FSR contexts made, {} input copy pairs",
        match (running(), generated_each()) {
            (Some(generator), n) if n != 0 => format!("{} {}x", generator.name(), n + 1),
            _ => "off".to_owned(),
        },
        per_second(take(&GENERATED[dlss])),
        per_second(take(&GENERATED[fsr])),
        per_second(presented),
        per_second(title),
        take(&COPIED) / frames,
        take(&NO_INPUTS) / frames,
        take(&NO_CAMERA) / frames,
        take(&STEPPED_ASIDE) / frames,
        take(&FAILED[dlss]) / frames,
        take(&FAILED[fsr]) / frames,
        take(&RESETS) / frames,
        take(&LATE) / frames,
        take(&DROPPED) / frames,
        UNSUBMITTED.swap(0, Relaxed),
        FEATURES[dlss].load(Relaxed),
        FEATURES[fsr].load(Relaxed),
        COPIES_MADE.load(Relaxed),
    );
}


/// The frames asked to be generated to each of the title's (0 off, up to
/// five), for Streamline's frame generation (`crate::slfg`), which says
/// itself what the card gives.
pub(crate) fn asked_count() -> u32 {
    asked()
}

/// Whether the title's upscaler gave inputs for the frame about to be
/// presented, which [`for_streamline`] then takes (2026-12-22, for the
/// picture without the interface: `crate::slfg::interface`).
pub(crate) fn has_inputs() -> bool {
    held(&SUBMITTED).is_some()
}

/// A frame's inputs for Streamline's frame generation: the copies of its
/// depth and motion vectors and what its constants are made of.
pub(crate) struct ForStreamline {
    pub depth: ID3D12Resource,
    pub vectors: ID3D12Resource,
    pub render: [u32; 2],
    pub vectors_size: [u32; 2],
    /// The formats of the two copies, depth then motion vectors (what DLSS-G
    /// is told of them, `crate::slfg`; 2026-12-22).
    pub formats: [DXGI_FORMAT; 2],
    projection: StreamlineProjection,
    /// The title's camera of the frame and of the frame before it, when the
    /// viewport record is the camera of the dispatch (#3838).
    camera: Option<StreamlineCamera>,
    jitter: [f32; 2],
    vectors_scale: [f32; 2],
    reset: bool,
    depth_inverted: bool,
    vectors_jittered: bool,
    /// Held until a later present (the copies the tags name).
    pub keep: Box<dyn std::any::Any + Send>,
}

/// The title's camera of a frame given to Streamline, and of the frame given
/// before it (`None`: none was, or that one had no camera).
#[derive(Clone, Copy)]
struct StreamlineCamera {
    view: View,
    earlier: Option<View>,
}

/// The camera of the last frame given to Streamline: `None` when the present
/// before had no usable frame, `Some(None)` when its frame had no camera.
static SL_EARLIER: Mutex<Option<Option<View>>> = Mutex::new(None);

/// When the last frame was given to Streamline, and the usual time between two.
static SL_PACE: Mutex<(Option<Instant>, Option<Duration>)> = Mutex::new((None, None));

/// Whether `interval` since the last frame breaks the history frame generation works from:
/// over 100 ms, or over three usual ones. The usual one starts anew after a break, so a frame
/// rate that changed for good does not keep breaking it. Without this the picture made after
/// a hitch mixed two far apart.
fn history_gap(usual: &mut Option<Duration>, interval: Duration) -> bool {
    if interval > Duration::from_millis(100) || usual.is_some_and(|step| interval > step * 3) {
        *usual = None;
        return true;
    }
    if !interval.is_zero() {
        *usual = Some(usual.map_or(interval, |step| (step * 7 + interval) / 8));
    }
    false
}

#[test]
fn a_gap_breaks_the_history_past_either_limit_and_the_usual_step_starts_anew() {
    let ms = Duration::from_millis;
    let mut usual = None;
    assert!(!history_gap(&mut usual, ms(0)) && usual.is_none());
    assert!(!history_gap(&mut usual, ms(16)) && !history_gap(&mut usual, ms(48)));
    assert_eq!(usual, Some(ms(20)));
    assert!(history_gap(&mut usual, ms(61)) && usual.is_none());
    assert!(!history_gap(&mut usual, ms(40)) && !history_gap(&mut usual, ms(100)));
    assert!(history_gap(&mut usual, ms(101)) && history_gap(&mut usual, ms(200)));
    assert!(!history_gap(&mut usual, ms(16)) && usual == Some(ms(16)));
}

/// `CMAC_SLFG_NO_CAMERA=1`: Streamline's frame generation is given identity
/// clip-to-clip transforms and a camera at the origin, as from #590 to
/// v1.3.0-rc.1, whatever the title's camera is.
fn streamline_without_camera() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = cmac_core::switch::on("CMAC_SLFG_NO_CAMERA");
        if on {
            tracing::info!("Streamline: the title's camera is not given to frame generation (CMAC_SLFG_NO_CAMERA)");
        }
        on
    })
}

/// The camera frame generation is told of (`CMAC_FG_CAMERA`, the "Frame generation camera" row of
/// F1 and the launcher; read once). Its default is `projection`; ours stays `real`, which is what
/// this layer always did: with no camera, what stands still on screen while the world moves (a
/// driven car) flickered in the generated frames (#3838). Its third word, `synced` (the camera read
/// back with the frame's own ray tracing constants), needs the ray capture of its Beer RR; until
/// this tree has one, `synced` is `projection`, which is also what the source does for a frame it
/// has no such camera for. Frame Warp and XeSS are given the title's camera either way, as there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FgCamera {
    /// The title's own camera, with its motion between two frames.
    Real,
    /// The dispatch's projection, with no camera motion.
    Projection,
}

fn parse_fg_camera(word: Option<&str>) -> FgCamera {
    match word.map(|w| w.trim().to_ascii_lowercase()).as_deref() {
        Some("projection" | "synced" | "gpu" | "0" | "off") => FgCamera::Projection,
        _ => FgCamera::Real,
    }
}

fn fg_camera() -> FgCamera {
    static MODE: OnceLock<FgCamera> = OnceLock::new();
    *MODE.get_or_init(|| {
        let word = std::env::var("CMAC_FG_CAMERA").ok();
        let mode = parse_fg_camera(word.as_deref());
        if mode == FgCamera::Projection {
            tracing::info!(
                "frame generation: given the upscaler dispatch's projection and no camera motion (CMAC_FG_CAMERA={})",
                word.as_deref().unwrap_or_default().trim()
            );
        }
        mode
    })
}

#[cfg(test)]
#[test]
fn the_frame_generation_camera_is_the_titles_unless_projection_is_asked_for() {
    for word in [None, Some(""), Some("real"), Some(" Camera "), Some("1"), Some("on"), Some("something")] {
        assert_eq!(parse_fg_camera(word), FgCamera::Real, "{word:?}");
    }
    for word in ["projection", " Projection ", "synced", "0", "off"] {
        assert_eq!(parse_fg_camera(Some(word)), FgCamera::Projection, "{word}");
    }
}

/// Two frames told by their projection alone name no camera motion, and the projection is the one the
/// title's own camera gives for the same dispatch.
#[cfg(test)]
#[test]
fn a_projection_alone_moves_nothing_between_two_frames() {
    let (planes, fov, render) = ([900.0f32, 0.2], 60f32.to_radians(), [2560, 1440]);
    let (a, b) = (
        View::projection_only(planes, fov, render, true).expect("a projection"),
        View::projection_only(planes, fov, render, true).expect("a projection"),
    );
    for (i, row) in a.clip_to_clip_of(&b).iter().enumerate() {
        for (j, v) in row.iter().enumerate() {
            assert!((v - f64::from(i == j)).abs() < 1e-6, "[{i}][{j}] = {v}");
        }
    }
    let camera = Camera {
        matrix: [[0.0, 0.0, -1.0, 0.0], [0.0, 1.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0], [10.0, 2.0, 5.0, 1.0]],
        near: 0.2,
        far: 900.0,
        fov_degrees: 60.0,
        aspect: 16.0 / 9.0,
    };
    let real = View::of_dispatch(&camera, planes, fov, true).expect("a camera");
    for (got, want) in a.to_clip.iter().flatten().zip(real.to_clip.iter().flatten()) {
        assert!((got - want).abs() < 1e-5, "{got} for {want}");
    }
    assert!(View::projection_only(planes, fov, [0, 1440], true).is_none());
    assert!(View::projection_only([f32::NAN, 0.2], fov, render, true).is_none());
    assert!(View::projection_only([0.2, 0.2], fov, render, true).is_none());
}

/// The camera to give Streamline for a frame whose view is `now`, after a
/// frame whose camera was `previous` (see [`SL_EARLIER`]); and whether the
/// history must start anew: the first frame, or a change between the title's
/// camera and none.
fn streamline_camera(previous: Option<Option<View>>, now: Option<View>) -> (Option<StreamlineCamera>, bool) {
    let anew = previous.map(|earlier| earlier.is_some()) != Some(now.is_some());
    (now.map(|view| StreamlineCamera { view, earlier: previous.flatten() }), anew)
}

/// The camera part of Streamline's constants: the projection and its
/// inverse, the two clip-to-clip transforms, the camera in the world, and
/// near, far, field of view and aspect.
struct StreamlineCameraConstants {
    to_clip: [[f32; 4]; 4],
    from_clip: [[f32; 4]; 4],
    clip_to_prev_clip: [[f32; 4]; 4],
    prev_clip_to_clip: [[f32; 4]; 4],
    /// Right, up, forward and position.
    axes: [[f32; 3]; 4],
    near: f32,
    far: f32,
    fov: f32,
    aspect: f32,
}

const IDENTITY: [[f32; 4]; 4] = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

impl StreamlineCameraConstants {
    /// With the title's camera: its projection and place in the world, and
    /// the transforms between its clip space and the earlier frame's, as
    /// cmac's own DLSS frame generation gives NGX (`evaluate`). The title's
    /// vectors include the camera's motion; DLSS-G still reprojects depth
    /// with these, and with identities here every moving camera made what
    /// stands still on screen (a driven car) flicker (#3838). Without a
    /// camera, or without an earlier one: the dispatch's projection and
    /// identities.
    fn of(camera: Option<&StreamlineCamera>, projection: &StreamlineProjection) -> Self {
        let fallback = Self {
            to_clip: projection.to_clip,
            from_clip: projection.from_clip,
            clip_to_prev_clip: IDENTITY,
            prev_clip_to_clip: IDENTITY,
            axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, 0.0]],
            near: projection.near,
            far: projection.far,
            fov: projection.fov,
            aspect: projection.aspect,
        };
        let Some(camera) = camera else { return fallback };
        let view = &camera.view;
        let earlier = camera.earlier.as_ref().unwrap_or(view);
        let with_camera = Self {
            to_clip: single(&view.to_clip),
            from_clip: single(&view.from_clip),
            clip_to_prev_clip: single(&view.clip_to_clip_of(earlier)),
            prev_clip_to_clip: single(&earlier.clip_to_clip_of(view)),
            axes: view.axes(),
            near: view.near,
            far: view.far,
            fov: view.fov,
            aspect: view.aspect,
        };
        let finite = [with_camera.to_clip, with_camera.from_clip, with_camera.clip_to_prev_clip, with_camera.prev_clip_to_clip]
            .iter()
            .flatten()
            .flatten()
            .chain(with_camera.axes.iter().flatten())
            .all(|v| v.is_finite());
        if finite { with_camera } else { fallback }
    }
}

struct StreamlineProjection {
    to_clip: [[f32; 4]; 4],
    from_clip: [[f32; 4]; 4],
    near: f32,
    far: f32,
    fov: f32,
    aspect: f32,
}

impl StreamlineProjection {
    fn new(planes: [f32; 2], fov: f32, render: [u32; 2], depth_inverted: bool) -> Option<Self> {
        const FAR_LIMIT: f32 = 1e30;
        // The title can list the two planes in reverse order. Keep the
        // far-plane constant finite when the projection extends to infinity.
        let near = planes[0].min(planes[1]);
        let far = planes[0].max(planes[1]);
        if planes.iter().any(|plane| plane.is_nan())
            || !(0.0 < near && near < far.min(FAR_LIMIT) && 0.01 < fov && fov < 3.1)
            || render.contains(&0)
        {
            return None;
        }
        // Left-handed perspective in Streamline's row-vector layout.
        // Keep intermediate calculations in f64 for close or large planes.
        let aspect = f64::from(render[0]) / f64::from(render[1]);
        let y = 1.0 / (f64::from(fov) * 0.5).tan();
        let x = y / aspect;
        let (n, f) = (f64::from(near), f64::from(far));
        let (a, b) = match (far >= FAR_LIMIT, depth_inverted) {
            (false, false) => (f / (f - n), -n * f / (f - n)),
            (false, true) => (-n / (f - n), n * f / (f - n)),
            (true, false) => (1.0, -n),
            (true, true) => (0.0, n),
        };
        let to_clip = single(&[[x, 0.0, 0.0, 0.0], [0.0, y, 0.0, 0.0], [0.0, 0.0, a, 1.0], [0.0, 0.0, b, 0.0]]);
        let from_clip = single(&[[1.0 / x, 0.0, 0.0, 0.0], [0.0, 1.0 / y, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0 / b], [0.0, 0.0, 1.0, -a / b]]);
        if !to_clip.iter().chain(&from_clip).flatten().all(|v| v.is_finite()) {
            return None;
        }
        Some(Self { to_clip, from_clip, near, far: far.min(FAR_LIMIT), fov, aspect: aspect as f32 })
    }
}

#[cfg(test)]
#[test]
fn streamline_projection_maps_depth_and_inverts_clip_space() {
    let near = 0.2;
    for far in [900.0, f32::INFINITY, f32::MAX] {
        for inverted in [false, true] {
            let planes = if inverted { [far, near] } else { [near, far] };
            let projection = StreamlineProjection::new(planes, 1.0, [2560, 1080], inverted).unwrap();
            let m = projection.to_clip;
            let depth = |z: f32| m[2][2] + m[3][2] / z;
            let near_depth = if inverted { 1.0 } else { 0.0 };
            assert!((depth(near) - near_depth).abs() < 1e-6);
            assert!((depth(far) - (1.0 - near_depth)).abs() < 1e-6);
            assert!((m[1][1] / m[0][0] - 2560.0 / 1080.0).abs() < 1e-6);
            assert!(projection.far.is_finite());

            let to_double = |m: [[f32; 4]; 4]| m.map(|row| row.map(f64::from));
            let round_trip = mul(&to_double(m), &to_double(projection.from_clip));
            for (i, row) in round_trip.iter().enumerate() {
                for (j, value) in row.iter().enumerate() {
                    assert!((value - f64::from(i == j)).abs() < 1e-6);
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn streamline_projection_rejects_invalid_inputs() {
    for planes in [[f32::NAN, 20.0], [1.0, f32::NAN], [1.0, 1.0], [0.0, 20.0], [f32::INFINITY; 2]] {
        assert!(StreamlineProjection::new(planes, 1.0, [1280, 720], true).is_none());
    }
    assert!(StreamlineProjection::new([1.0, 20.0], f32::INFINITY, [1280, 720], true).is_none());
    assert!(StreamlineProjection::new([1.0, 20.0], 1.0, [0, 720], true).is_none());
}

/// Why a submitted frame is not given to Streamline ([`for_streamline`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StreamlineRejected {
    /// The render or motion-vector size is 0 or beyond our copy of the texture.
    Size = 0,
    /// A jitter or motion-vector scale that is not finite.
    NotFinite = 1,
    /// Planes or a field of view no projection is made of.
    Projection = 2,
}

impl StreamlineRejected {
    fn name(self) -> &'static str {
        match self {
            Self::Size => "the render or motion-vector size is 0 or beyond the depth or motion-vector copy",
            Self::NotFinite => "a jitter or motion-vector scale is not finite",
            Self::Projection => "no projection from the dispatch's planes and field of view",
        }
    }
}

/// The checks of [`for_streamline`], in their original order.
fn streamline_rejection(
    render: [u32; 2],
    vectors_size: [u32; 2],
    made_for: [(u64, u32, i32); 2],
    mut scales: impl Iterator<Item = f32>,
    planes: [f32; 2],
    fov: f32,
    depth_inverted: bool,
) -> Result<StreamlineProjection, StreamlineRejected> {
    for (size, (width, height, _)) in [render, vectors_size].into_iter().zip(made_for) {
        if size.contains(&0) || u64::from(size[0]) > width || size[1] > height {
            return Err(StreamlineRejected::Size);
        }
    }
    if !scales.all(f32::is_finite) {
        return Err(StreamlineRejected::NotFinite);
    }
    StreamlineProjection::new(planes, fov, render, depth_inverted)
        .ok_or(StreamlineRejected::Projection)
}

#[cfg(test)]
#[test]
fn streamline_rejections_are_named_in_check_order() {
    let copies = [(1920, 1080, 0), (1920, 1080, 0)];
    let ok = |s: [f32; 4]| s.into_iter();
    let rejection = |render, vectors, scales: [f32; 4], planes| {
        streamline_rejection(render, vectors, copies, ok(scales), planes, 1.0, true).err()
    };
    let fine = [0.25, -0.25, 1.0, 1.0];
    assert_eq!(rejection([1920, 1080], [1920, 1080], fine, [0.1, 1000.0]), None);
    assert_eq!(
        rejection([0, 1080], [1920, 1080], fine, [0.1, 1000.0]),
        Some(StreamlineRejected::Size)
    );
    assert_eq!(
        rejection([1920, 1080], [1920, 1200], fine, [0.1, 1000.0]),
        Some(StreamlineRejected::Size)
    );
    assert_eq!(
        rejection([2560, 1440], [1920, 1080], fine, [0.1, 1000.0]),
        Some(StreamlineRejected::Size)
    );
    assert_eq!(
        rejection([1920, 1080], [1920, 1080], [f32::NAN, 0.0, 1.0, 1.0], [0.1, 1000.0]),
        Some(StreamlineRejected::NotFinite)
    );
    assert_eq!(
        rejection([1920, 1080], [1920, 1080], fine, [0.0, 1000.0]),
        Some(StreamlineRejected::Projection)
    );
    // A size problem is named before a non-finite scale, as in the original checks.
    assert_eq!(
        rejection([0, 0], [1920, 1080], [f32::NAN; 4], [0.1, 1000.0]),
        Some(StreamlineRejected::Size)
    );
}

/// The inputs of the frame last submitted, taken (each frame's once), for
/// Streamline's frame generation. Consume the frame even with generation off.
pub(crate) fn for_streamline(enabled: bool) -> Option<ForStreamline> {
    let frame = streamline_frame(enabled);
    if frame.is_none() {
        // No frame given: the next one has no earlier camera.
        *held(&SL_EARLIER) = None;
    }
    frame
}

fn streamline_frame(enabled: bool) -> Option<ForStreamline> {
    let inputs = held(&SUBMITTED).take()?;
    if !enabled {
        return None;
    }
    let projection = match streamline_rejection(
        inputs.render,
        inputs.vectors_size,
        inputs.copies.made_for,
        inputs.jitter.iter().chain(&inputs.vectors_scale).copied(),
        inputs.planes,
        inputs.fov,
        inputs.depth_inverted,
    ) {
        Ok(projection) => projection,
        Err(why) => {
            // A frame not given to Streamline leaves frame generation off, and nothing
            // else in play.log says why (#3280).
            // Each reason is counted; log the first and every 1000th occurrence.
            static REJECTED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
            let count = REJECTED[why as usize].fetch_add(1, Relaxed) + 1;
            if count % 1000 == 1 {
                tracing::warn!(
                    count,
                    render = ?inputs.render,
                    motion_vectors = ?inputs.vectors_size,
                    copies = ?inputs.copies.made_for.map(|(w, h, _)| [w, u64::from(h)]),
                    jitter = ?inputs.jitter,
                    vectors_scale = ?inputs.vectors_scale,
                    planes = ?inputs.planes,
                    fov = inputs.fov,
                    "Streamline: a frame not given to frame generation: {}",
                    why.name()
                );
            }
            if why == StreamlineRejected::Projection {
                NO_CAMERA.fetch_add(1, Relaxed);
            }
            return None;
        }
    };
    let view = if streamline_without_camera() || fg_camera() == FgCamera::Projection { None } else { inputs.camera.as_ref().and_then(|camera| View::of(camera, &inputs)) };
    let gap = {
        let mut pace = held(&SL_PACE);
        let now = Instant::now();
        let last = pace.0.replace(now);
        last.is_some_and(|last| history_gap(&mut pace.1, now.saturating_duration_since(last)))
    };
    // After a hitch the earlier frame is no neighbour of this one.
    let earlier = held(&SL_EARLIER).replace(view).filter(|_| !gap);
    let (camera, anew) = streamline_camera(earlier, view);
    TITLE_FRAMES.fetch_add(1, Relaxed);
    Some(ForStreamline {
        depth: inputs.copies.depth.clone(),
        vectors: inputs.copies.vectors.clone(),
        render: inputs.render,
        vectors_size: inputs.vectors_size,
        formats: inputs.copies.made_for.map(|(_, _, format)| DXGI_FORMAT(format)),
        projection,
        camera,
        jitter: inputs.jitter,
        vectors_scale: inputs.vectors_scale,
        reset: inputs.reset || anew,
        depth_inverted: inputs.depth_inverted,
        vectors_jittered: inputs.vectors_jittered,
        keep: Box::new(inputs.copies.clone()),
    })
}

impl ForStreamline {
    /// Whether the frame's constants are of the title's camera (else of the
    /// dispatch's projection alone, with identity clip-to-clip transforms).
    pub(crate) fn has_camera(&self) -> bool {
        self.camera.is_some()
    }

    /// Streamline's common constants of the frame. The title's vectors
    /// include the camera's motion (`camera_motion_included`); the camera
    /// itself is the title's when there is one ([`StreamlineCameraConstants::of`]).
    pub(crate) fn constants(&self, reset_history: bool) -> crate::slfg::abi::Constants {
        use crate::slfg::abi;
        let scale = |v: f32| if v == 0.0 { 1.0 } else { v };
        let camera = StreamlineCameraConstants::of(self.camera.as_ref(), &self.projection);
        let [right, up, forward, at] = camera.axes;
        abi::Constants {
            base: abi::BaseStructure::new(abi::CONSTANTS, 2),
            camera_view_to_clip: camera.to_clip,
            clip_to_camera_view: camera.from_clip,
            clip_to_lens_clip: IDENTITY,
            clip_to_prev_clip: camera.clip_to_prev_clip,
            prev_clip_to_clip: camera.prev_clip_to_clip,
            jitter_offset: self.jitter,
            mvec_scale: [0, 1].map(|i| scale(self.vectors_scale[i]) / self.vectors_size[i] as f32),
            camera_pinhole_offset: [0.0, 0.0],
            camera_pos: at,
            camera_up: up,
            camera_right: right,
            camera_fwd: forward,
            camera_near: camera.near,
            camera_far: camera.far,
            camera_fov: camera.fov,
            camera_aspect_ratio: camera.aspect,
            motion_vectors_invalid_value: 0.0,
            depth_inverted: abi::boolean(self.depth_inverted),
            camera_motion_included: abi::TRUE,
            motion_vectors_3d: abi::FALSE,
            reset: abi::boolean(self.reset || reset_history),
            orthographic_projection: abi::FALSE,
            motion_vectors_dilated: abi::FALSE,
            motion_vectors_jittered: abi::boolean(self.vectors_jittered),
            min_relative_linear_depth_object_separation: 40.0,
        }
    }
}

#[cfg(test)]
mod streamline_camera_tests {
    use super::{Camera, IDENTITY, StreamlineCameraConstants, StreamlineProjection, View, streamline_camera};

    const NEAR: f32 = 0.2;
    const FAR: f32 = 900.0;
    const FOV_DEGREES: f32 = 60.0;

    /// A camera at `at`, turned by `yaw` radians about its up axis; the
    /// dispatch's depth inverted (its two planes swapped), as the title's.
    fn view(at: [f32; 3], yaw: f32) -> View {
        let (s, c) = yaw.sin_cos();
        let camera = Camera {
            matrix: [[c, 0.0, -s, 0.0], [0.0, 1.0, 0.0, 0.0], [s, 0.0, c, 0.0], [at[0], at[1], at[2], 1.0]],
            near: NEAR,
            far: FAR,
            fov_degrees: FOV_DEGREES,
            aspect: 16.0 / 9.0,
        };
        View::of_dispatch(&camera, [FAR, NEAR], FOV_DEGREES.to_radians(), true).expect("a camera")
    }

    fn projection() -> StreamlineProjection {
        StreamlineProjection::new([FAR, NEAR], FOV_DEGREES.to_radians(), [1280, 720], true).unwrap()
    }

    /// A point of the world in a view's clip space, divided.
    fn seen(view: &View, point: [f64; 3]) -> [f64; 3] {
        let p = [point[0], point[1], point[2], 1.0];
        let through = |m: &[[f64; 4]; 4], v: [f64; 4]| [0, 1, 2, 3].map(|j| (0..4).map(|k| v[k] * m[k][j]).sum::<f64>());
        let clip = through(&view.to_clip, through(&view.from_world, p));
        [clip[0] / clip[3], clip[1] / clip[3], clip[2] / clip[3]]
    }

    fn through(m: &[[f32; 4]; 4], v: [f64; 3]) -> [f64; 3] {
        let p = [v[0], v[1], v[2], 1.0];
        let out = [0, 1, 2, 3].map(|j| (0..4).map(|k| p[k] * f64::from(m[k][j])).sum::<f64>());
        [out[0] / out[3], out[1] / out[3], out[2] / out[3]]
    }

    #[test]
    fn a_moving_camera_gives_streamline_the_transform_between_its_two_frames() {
        // #3838: a point at rest in the world, seen by a camera that moved
        // and turned between two frames.
        let (earlier, now) = (view([10.0, 2.0, 5.0], 0.10), view([10.6, 2.0, 4.1], 0.14));
        let (camera, anew) = streamline_camera(Some(Some(earlier)), Some(now));
        assert!(!anew);
        let constants = StreamlineCameraConstants::of(camera.as_ref(), &projection());
        assert_ne!(constants.clip_to_prev_clip, IDENTITY);
        let point = [12.0, 3.0, -20.0];
        let (was, is) = (seen(&earlier, point), seen(&now, point));
        assert!(is[0].abs() < 1.0 && is[1].abs() < 1.0 && (0.0..1.0).contains(&is[2]), "the point is in view: {is:?}");
        assert!((was[0] - is[0]).abs() > 0.01, "the point moved on screen");
        for (got, want) in through(&constants.clip_to_prev_clip, is).into_iter().zip(was) {
            assert!((got - want).abs() < 1e-3, "clip to earlier clip: {got} for {want}");
        }
        for (got, want) in through(&constants.prev_clip_to_clip, was).into_iter().zip(is) {
            assert!((got - want).abs() < 1e-3, "earlier clip to clip: {got} for {want}");
        }
        // The camera in the world, looking down its negative third axis.
        let [right, up, forward, at] = constants.axes;
        assert_eq!(at, [10.6, 2.0, 4.1]);
        assert_eq!(up, [0.0, 1.0, 0.0]);
        assert!((right[0] - 0.14f32.cos()).abs() < 1e-6 && (forward[2] + 0.14f32.cos()).abs() < 1e-6);
        assert_eq!(constants.to_clip[2][3], -1.0);
        assert_eq!((constants.near, constants.far), (NEAR, FAR));
    }

    #[test]
    fn a_camera_at_rest_gives_streamline_identities() {
        let now = view([1.0, 2.0, 3.0], 0.5);
        let (camera, anew) = streamline_camera(Some(Some(now)), Some(now));
        assert!(!anew);
        let constants = StreamlineCameraConstants::of(camera.as_ref(), &projection());
        for (row, identity) in constants.clip_to_prev_clip.iter().zip(IDENTITY) {
            for (got, want) in row.iter().zip(identity) {
                assert!((got - want).abs() < 1e-4, "{:?}", constants.clip_to_prev_clip);
            }
        }
    }

    #[test]
    fn streamline_history_starts_anew_when_the_camera_comes_or_goes() {
        let now = view([0.0, 0.0, 0.0], 0.0);
        // The first frame after none: no earlier camera, identities, anew.
        let (camera, anew) = streamline_camera(None, Some(now));
        assert!(anew && camera.is_some_and(|c| c.earlier.is_none()));
        let constants = StreamlineCameraConstants::of(camera.as_ref(), &projection());
        assert_eq!(constants.clip_to_prev_clip, IDENTITY);
        assert_eq!(constants.prev_clip_to_clip, IDENTITY);
        // The camera comes, and goes.
        let (camera, anew) = streamline_camera(Some(None), Some(now));
        assert!(anew && camera.is_some_and(|c| c.earlier.is_none()));
        let (camera, anew) = streamline_camera(Some(Some(now)), None);
        assert!(anew && camera.is_none());
        // No camera on either frame: as before, nothing anew.
        let (camera, anew) = streamline_camera(Some(None), None);
        assert!(!anew && camera.is_none());
    }

    #[test]
    fn streamline_without_a_camera_gets_the_dispatch_projection_and_identities() {
        let projection = projection();
        let constants = StreamlineCameraConstants::of(None, &projection);
        assert_eq!(constants.clip_to_prev_clip, IDENTITY);
        assert_eq!(constants.prev_clip_to_clip, IDENTITY);
        assert_eq!(constants.to_clip, projection.to_clip);
        assert_eq!(constants.from_clip, projection.from_clip);
        assert_eq!(constants.axes, [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, 0.0]]);
    }
}

/// The frame cap counts generated frames only while frames are generated
/// (2026-12-09: the map renders at the cap, as the game shows it).
#[cfg(test)]
mod left_handed_tests {
    use super::{Camera, M4, TitleFrameInputs, camera_matrices, mul, perspective_lh};

    fn mul_vec(v: [f64; 4], m: &M4) -> [f64; 4] {
        [0, 1, 2, 3].map(|j| (0..4).map(|k| v[k] * m[k][j]).sum())
    }

    #[test]
    fn perspective_lh_maps_positive_z_depth_and_inverts_cleanly() {
        let near = 0.2;
        let aspect = 2560.0 / 1440.0;
        for far in [900.0, f64::INFINITY, f64::from(f32::MAX)] {
            for inverted in [false, true] {
                let (to_clip, from_clip, far_clamped) =
                    perspective_lh(near, far, 1.0, aspect, inverted).expect("valid lh projection");
                assert!(far_clamped.is_finite());
                assert_eq!(to_clip[2][3], 1.0, "LH row-vector projection must set w = +z");
                assert_eq!(from_clip[3][2], 1.0, "LH inverse projection must reconstruct +z");
                let depth = |z: f64| to_clip[2][2] + to_clip[3][2] / z;
                let near_ndc = if inverted { 1.0 } else { 0.0 };
                assert!((depth(near) - near_ndc).abs() < 1e-9);
                assert!((depth(far) - (1.0 - near_ndc)).abs() < 1e-9);
                // Unproject a mid-depth point and verify +Z forward sign.
                let z_mid = 10.0;
                let clip = mul_vec([0.0, 0.0, z_mid, 1.0], &to_clip);
                let ndc = [clip[0] / clip[3], clip[1] / clip[3], clip[2] / clip[3], 1.0];
                let unproj = mul_vec(ndc, &from_clip);
                let view_z = unproj[2] / unproj[3];
                assert!((view_z - z_mid).abs() < 1e-6, "expected +10.0, got {view_z}");
                // Exact matrix inverse.
                let id = mul(&to_clip, &from_clip);
                for (i, row) in id.iter().enumerate() {
                    for (j, &v) in row.iter().enumerate() {
                        assert!((v - f64::from(i == j)).abs() < 1e-9);
                    }
                }
            }
        }
    }

    /// The pair of the title's camera, as a deferred evaluate reads it (`TitleFrameInputs`): the same point in the
    /// picture as the right-handed view gives, forward positive.
    #[test]
    fn camera_matrices_are_the_title_cameras_left_handed_pair() {
        let camera = Camera {
            // (Right, up, back, position: looking down the world's -z.)
            matrix: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [10.0, -20.0, 30.0, 1.0]],
            near: 0.1,
            far: 1000.0,
            fov_degrees: 60.0,
            aspect: 16.0 / 9.0,
        };
        let fov = 60f32.to_radians();
        assert!(camera_matrices([0.1, 1000.0], fov, true).is_none(), "no camera in a test process");
        let inputs = TitleFrameInputs { camera: Some(camera), consumed: crate::framewarp::snapshot_consumed() };
        let [view, clip] = inputs.replay(|| camera_matrices([0.1, 1000.0], fov, true)).expect("the title's camera");
        assert!(camera_matrices([0.1, 1000.0], fov, true).is_none(), "the kept camera goes with the replay");
        let double = |m: [[f32; 4]; 4]| m.map(|row| row.map(f64::from));
        // Five metres in front, one to the right, half up.
        let at = mul_vec([11.0, -19.5, 25.0, 1.0], &double(view));
        assert!((at[0] - 1.0).abs() < 1e-4 && (at[1] - 0.5).abs() < 1e-4 && (at[2] - 5.0).abs() < 1e-4, "{at:?}");
        let shown = mul_vec(at, &double(clip));
        assert!((shown[3] - 5.0).abs() < 1e-4 && shown[0] > 0.0 && shown[1] > 0.0, "{shown:?}");
        assert!((shown[2] / shown[3]) > 0.0 && (shown[2] / shown[3]) < 1.0);
        for planes in [[0.0, 1000.0], [f32::NAN, 1000.0]] {
            assert!(inputs.replay(|| camera_matrices(planes, fov, true)).is_none(), "{planes:?}");
        }
    }
}

#[cfg(test)]
mod cap_count_tests {
    use super::{PASSED_OVER_FOR_FULL_RATE, counted};

    #[test]
    fn a_few_frames_without_generation_leave_the_count_a_map_takes_it_away() {
        // Generating 2x: one or a few frames without a camera change nothing.
        for passed in 0..PASSED_OVER_FOR_FULL_RATE {
            assert_eq!(counted(1, passed), 1, "{passed}");
        }
        // The map (no upscaler inputs frame after frame): the cap's own rate.
        assert_eq!(counted(1, PASSED_OVER_FOR_FULL_RATE), 0);
        assert_eq!(counted(3, u32::MAX), 0);
        // Frame generation off: nothing counted, as before.
        assert_eq!(counted(0, 0), 0);
    }
}

#[cfg(test)]
mod pacing_tests {
    use super::{Duration, Instant, anchor_wait_cap, clamp_step, midframe_safety_deadline};

    #[test]
    fn clamp_step_bounds_low_fps_and_spikes() {
        assert_eq!(clamp_step(Duration::from_millis(1)), Duration::from_millis(4));
        assert_eq!(clamp_step(Duration::from_micros(33_333)), Duration::from_micros(33_333));
        assert_eq!(clamp_step(Duration::from_micros(66_667)), Duration::from_micros(66_667));
        assert_eq!(clamp_step(Duration::from_millis(120)), Duration::from_millis(120));
        assert_eq!(clamp_step(Duration::from_millis(250)), Duration::from_millis(160));
    }

    #[test]
    fn anchor_wait_cap_keeps_kept_before_next_present() {
        // 15 FPS (~66.7 ms), 30 FPS (~33.3 ms), 60 FPS (~16.7 ms), and clamped 160 ms.
        for interval in [
            Duration::from_micros(16_667),
            Duration::from_micros(33_333),
            Duration::from_micros(66_667),
            Duration::from_millis(160),
        ] {
            // (Up to five generated, 6x, since 2026-12-22.)
            for each in 1..=super::MOST_GENERATED {
                let step = interval / (each + 1);
                let cap = anchor_wait_cap(interval, each);
                let kept_at = step * each + cap;
                assert!(
                    kept_at < interval,
                    "each={each} interval={interval:?}: kept_at={kept_at:?} must stay < interval"
                );
                assert!(cap > Duration::ZERO, "each={each} interval={interval:?}: cap must be positive");
            }
        }
        // Verify concrete 2x caps at 15 FPS and 30 FPS (slot - 1 ms margin).
        assert_eq!(anchor_wait_cap(Duration::from_millis(66), 1), Duration::from_millis(32));
        assert_eq!(anchor_wait_cap(Duration::from_millis(34), 1), Duration::from_millis(16));
        // At 4x (each=3), cap stays below 1/4 interval so 4x never overflows the next present.
        assert_eq!(anchor_wait_cap(Duration::from_millis(64), 3), Duration::from_millis(15));
        // At 6x (each=5) likewise below a sixth: 60 ms / 6 = 10 ms, less the 1 ms margin.
        assert_eq!(anchor_wait_cap(Duration::from_millis(60), 5), Duration::from_millis(9));
    }

    #[test]
    fn midframe_safety_deadline_matches_gen_completed_plus_step() {
        let since = Instant::now();
        let interval = Duration::from_millis(30);
        let step = interval / 2; // 15 ms
        // Borderline CPU/GPU case: Gen(N) finishes after 10 ms (took >= step/2).
        // Safety deadline must be Gen_completed + step (25 ms), not 1.5 * interval (45 ms).
        let took = Duration::from_millis(10);
        let deadline = midframe_safety_deadline(since, took, step);
        assert_eq!(deadline.duration_since(since), Duration::from_millis(25));
        assert!(deadline < since + interval.mul_f32(1.5));
    }
}

#[cfg(test)]
mod card_time_tests {
    use super::{CARD_KEPT, CARD_SHOWN, Generator, ran_in_order};

    /// The card's time is summed by a mark's name: two kinds of work under
    /// one name are one row, and a name changed changes the rows a report
    /// is read by.
    #[test]
    fn each_generator_and_each_list_of_ours_has_a_card_name_of_its_own() {
        let mut names: Vec<&str> = Generator::ALL.iter().map(|g| g.card_name()).collect();
        names.extend([CARD_KEPT, CARD_SHOWN]);
        let wanted = [
            "layer: DLSS frame generation",
            "layer: FSR frame generation",
            "layer: MVFG frame generation",
            "layer: DittoSR frame generation",
            "layer: GDFG frame generation",
            "layer: frame generation's copies of the title's picture",
            "layer: frame generation's pictures into the window",
        ];
        assert_eq!(names, wanted);
    }

    /// The profiler's row takes zones in the order the card ran them.
    #[test]
    fn lists_that_have_run_land_in_the_order_they_ran() {
        // By place: run fifth, never run, run third, still to run, run fourth.
        let sent = [5, 0, 3, 7, 4];
        assert_eq!(ran_in_order(sent.into_iter(), 6), [2, 4, 0]);
        assert_eq!(ran_in_order(sent.into_iter(), 7), [2, 4, 0, 3]);
        assert_eq!(ran_in_order(sent.into_iter(), 2), [0usize; 0]);
    }
}

#[cfg(test)]
mod midframe_tests {
    use super::{Duration, Instant, Midframe};

    #[test]
    fn midframe_converges_when_kept_too_late_or_too_early() {
        let mut mid = Midframe::new();
        let mut t = Instant::now();
        mid.record_gpu_completion(t, true, false);
        // Simulate Kept consistently finishing too late (20 ms after Gen, 5 ms before next Gen).
        for _ in 0..10 {
            t += Duration::from_millis(20);
            mid.record_gpu_completion(t, false, true);
            t += Duration::from_millis(5);
            mid.record_gpu_completion(t, true, false);
        }
        assert!(mid.split_frac < 0.35, "split_frac should move earlier when Kept lands late: {}", mid.split_frac);
        assert!(mid.split_frac >= 0.10, "split_frac must stay clamped >= 0.10");

        // Now simulate Kept consistently finishing too early (4 ms after Gen, 21 ms before next Gen).
        let before = mid.split_frac;
        for _ in 0..40 {
            t += Duration::from_millis(4);
            mid.record_gpu_completion(t, false, true);
            t += Duration::from_millis(21);
            mid.record_gpu_completion(t, true, false);
        }
        assert!(mid.split_frac > before + 0.30, "split_frac should move later when Kept lands early: {}", mid.split_frac);
        assert!(mid.split_frac <= 0.90, "split_frac must stay clamped <= 0.90");
    }

    #[test]
    fn midframe_ignores_timer_frames_for_split_adjustment() {
        let mut mid = Midframe::new();
        let mut t = Instant::now();
        mid.record_gpu_completion(t, true, false);
        for _ in 0..10 {
            t += Duration::from_millis(22);
            mid.record_gpu_completion(t, false, false);
            t += Duration::from_millis(3);
            mid.record_gpu_completion(t, true, false);
        }
        assert_eq!(mid.split_frac, 0.50, "non-injected timer frames must not alter split_frac");
    }

    #[test]
    fn midframe_arms_only_for_2x_with_enough_lists() {
        let mut mid = Midframe::new();
        assert_eq!(mid.arm_for_next_frame(2, 1), 0, "tiny frames should not arm midframe");
        assert_eq!(mid.arm_for_next_frame(200, 2), 0, "3x+ should stay on the existing pacer");
        let target = mid.arm_for_next_frame(200, 1);
        assert!(target > 0 && target <= 200, "2x with enough lists should arm within frame bounds: {target}");
    }
}

#[cfg(test)]
mod fence_tests {
    use super::{
        AtomicU32, AtomicU64, Change, Finished, Mutex, PUT_OFF_MOST, Publication, Release, ResizeError, change, completion,
        current_inputs, next_signal, preflight, publish_current, retire_completed, start_worker,
    };
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn resize_requires_both_owners_before_any_commit() {
        let now = Instant::now();
        for (sent, seen, error) in [
            ([7, 7], [7, 6], ResizeError::TimedOut([7, 6])),
            ([7, 7], [6, 7], ResizeError::TimedOut([6, 7])),
            ([7, 7], [u64::MAX, 6], ResizeError::Removed(0)),
            ([7, 7], [7, u64::MAX], ResizeError::Removed(1)),
            ([0, 0], [u64::MAX, 0], ResizeError::Removed(0)),
            ([0, 7], [0, 6], ResizeError::TimedOut([0, 6])),
            ([7, 0], [6, 0], ResizeError::TimedOut([6, 0])),
        ] {
            let mut holds = vec![(7, Arc::new(7))];
            let weak = Arc::downgrade(&holds[0].1);
            let mut commit = |done: [Finished; 2]| retire_completed(&mut holds, done[0]);
            let first = preflight(sent, now, || now, || seen, |_| panic!()).map(&mut commit);
            assert_eq!(first, Err(error));
            assert!(weak.upgrade().is_some());
            preflight(sent, now, || now, || [7, 8], |_| panic!()).map(commit).unwrap();
            assert!(weak.upgrade().is_none());
        }
        for sent in [[0, 0], [0, 7], [7, 0], [7, 7]] {
            assert_eq!(preflight(sent, now, || now, || sent, |_| panic!()), Ok(sent.map(Finished)));
        }
        let t = std::cell::Cell::new(now);
        let deadline = now + Duration::from_micros(250);
        let mut sleeps = Vec::new();
        let done = preflight(
            [7, 7],
            deadline,
            || t.get(),
            || [7, if t.get() == deadline { 7 } else { 6 }],
            |d| {
                sleeps.push(d.as_micros());
                t.set(t.get() + d);
            },
        );
        assert_eq!(sleeps, [200, 50]);
        assert_eq!(done, Ok([Finished(7); 2]));
    }

    /// The buffers of a swap chain are the card's until our lists have run.
    #[test]
    fn a_change_of_the_swap_chain_waits_for_our_lists_and_never_for_good() {
        let put_off = AtomicU32::new(0);
        assert_eq!(change(true, &put_off), Change::Now);
        for _ in 0..3 {
            for _ in 1..PUT_OFF_MOST {
                assert_eq!(change(false, &put_off), Change::PutOff);
            }
            // The lists ran after all: the count begins anew.
            assert_eq!(change(true, &put_off), Change::Now);
        }
        for _ in 1..PUT_OFF_MOST {
            assert_eq!(change(false, &put_off), Change::PutOff);
        }
        assert_eq!(change(false, &put_off), Change::Never);
    }

    #[test]
    fn stopped_lists_drain_once_and_a_removed_device_retires_nothing() {
        let pair = Arc::new(7);
        let mut retiring = vec![(7, pair.clone())];
        let weak = Arc::downgrade(&pair);
        drop(pair);
        for value in [6, 6, u64::MAX, 7, 7, 8] {
            if let Some(done) = completion(value) {
                retire_completed(&mut retiring, done);
                assert_eq!(done.0 >= 7, retiring.is_empty());
            } else {
                assert_eq!(retiring.len(), 1);
            }
        }
        assert!(weak.upgrade().is_none());
        assert_eq!(next_signal(6), Some(7));
        assert_eq!(next_signal(u64::MAX - 1), None);
        assert_eq!(next_signal(u64::MAX), None);
    }

    #[test]
    fn stale_success_or_miss_cannot_overwrite_a_new_pose() {
        let epoch = AtomicU64::new(7);
        let pending = Mutex::new((None, None));
        let pool = Mutex::new(Vec::<u8>::new());
        let publish = |captured, key, pose| {
            publish_current(&pending, &epoch, captured, || true, |state| {
                if key != 0 {
                    state.0 = pose;
                }
                state.1 = pose;
                pose.is_none()
            })
        };
        assert_eq!(publish(7, 1, Some(1)), Publication::Accepted { cut: false });
        {
            let mut queue = pending.lock().unwrap();
            epoch.fetch_add(1, Release);
            *queue = (None, None);
        }
        assert_eq!(publish(8, 2, Some(2)), Publication::Accepted { cut: false });
        assert!(current_inputs(&pool, &epoch, 7).is_none());
        for (key, pose) in [(1, Some(1)), (1, None), (0, None)] {
            assert_eq!(publish(7, key, pose), Publication::Stale);
            assert_eq!(*pending.lock().unwrap(), (Some(2), Some(2)));
        }
        assert_eq!(publish(8, 0, None), Publication::Accepted { cut: true });
        assert_eq!(*pending.lock().unwrap(), (Some(2), None));
    }

    #[test]
    fn a_miss_replaces_only_its_list_and_cuts_what_follows() {
        use super::{record_pending, take_pending};
        let mut pending: Vec<(usize, Option<bool>)> = Vec::new();
        record_pending(&mut pending, 1, Some(false));
        record_pending(&mut pending, 2, Some(false));
        let _ = take_pending(&mut pending, 1);
        record_pending(&mut pending, 1, None);
        let prior = take_pending(&mut pending, 1);
        assert_eq!(prior, Some(None));
        // The dispatch that replaces a miss starts anew.
        assert!(prior.unwrap().is_none_or(|reset| reset));
        assert_eq!(take_pending(&mut pending, 2), Some(Some(false)));
        assert!(pending.is_empty());
    }

    #[test]
    fn idle_copies_are_trimmed_only_when_free_and_never_waited_for() {
        use super::{AtomicBool, Relaxed, trim_copies};
        let retry = AtomicBool::new(true);
        let pair = Arc::new(7);
        let weak = Arc::downgrade(&pair);
        let slot = Mutex::new(vec![pair.clone()]);
        trim_copies(&slot, &retry, || true);
        assert!(retry.load(Relaxed), "held by a list: kept, and tried again");
        drop(pair);
        let guard = slot.lock().unwrap();
        trim_copies(&slot, &retry, || panic!("a held slot is not waited for"));
        drop(guard);
        trim_copies(&slot, &retry, || false);
        assert!(weak.upgrade().is_some(), "wanted again: kept");
        trim_copies(&slot, &retry, || true);
        assert!(weak.upgrade().is_none());
        assert!(!retry.load(Relaxed));
    }

    // 2026-12-20. Another port's pool: only a slot nothing else holds is written again, a
    // fitting one first; a new one while there is room.
    #[test]
    fn input_copy_pool_uses_only_idle_slots() {
        use super::{COPY_SLOTS, CopySlot, copy_slot};
        let pool: Vec<_> = (0..COPY_SLOTS).map(Arc::new).collect();
        let mut in_flight = pool.clone();
        assert_eq!(copy_slot(&pool[..COPY_SLOTS - 1], |_| true), Some(CopySlot::New));
        assert_eq!(copy_slot(&pool, |_| true), None);
        let last = COPY_SLOTS - 1;
        in_flight.pop();
        assert_eq!(copy_slot(&pool, |&key| key == last), Some(CopySlot::Reuse(last)));
        assert_eq!(copy_slot(&pool, |&key| key == 0), Some(CopySlot::Replace(last)));
    }

    #[test]
    fn pause_focus_and_recovery_reseed_the_estimate() {
        use super::Cadence;
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut cadence = Cadence::default();
        assert_eq!(cadence.arrive(at(0), true), None, "warm-up");
        assert_eq!(cadence.arrive(at(20), true), Some(Duration::from_millis(20)));
        assert_eq!(cadence.interval, Some(Duration::from_millis(20)));
        assert_eq!(cadence.arrive(at(40), false), None, "out of focus");
        assert_eq!(cadence.interval, None);
        assert_eq!(cadence.arrive(at(60), true), None, "warm-up again");
        assert_eq!(cadence.arrive(at(200), true), None, "a step over 100 ms");
        assert_eq!(cadence.interval, None);
        assert_eq!(cadence.arrive(at(216), true), Some(Duration::from_millis(16)));
    }

    #[test]
    fn a_generated_picture_keeps_the_pair_evenly_spaced() {
        use super::Cadence;
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let interval = Duration::from_millis(20);
        let mut cadence = Cadence { interval: Some(interval), ..Cadence::default() };
        assert!(cadence.permit(at(0), false), "no real picture yet");
        assert!(!cadence.permit(at(0), true), "caught up: real only");
        cadence.kept = Some(at(0));
        cadence.paired = true;
        assert!(!cadence.permit(at(4), false), "under a quarter interval");
        assert!(cadence.permit(at(5), false));
        assert!(cadence.permit(at(15), false));
        assert!(!cadence.permit(at(16), false), "past three quarters of a paired interval");
        cadence.paired = false;
        assert!(cadence.permit(at(30), false), "after a real-only frame only the lower bound holds");
        assert_eq!(cadence.earliest_real(), Some(at(5)));
        assert!(!Cadence::default().permit(at(0), false), "no interval: real only");
    }

    #[test]
    fn pacer_startup_is_cached_including_failure() {
        for result in [Ok(()), Err("no gameplay host"), Err("OS spawn error")] {
            let slot = std::sync::OnceLock::new();
            assert_eq!(start_worker(&slot, || result.map_err(str::to_owned)), result);
            assert_eq!(start_worker(&slot, || panic!()), result);
        }
    }
}
/// Mud-Vision's hooks: with it off nothing differs; a slide is shown from its picture.
#[cfg(test)]
mod mudvision_hooks {
    use super::*;

    #[test]
    fn a_slide_is_shown_from_its_generated_picture() {
        assert_eq!(source_of(Shown::Slide(0), 3), Some(Source::Generated(0)));
        assert_eq!(source_of(Shown::Slide(2), 3), Some(Source::Generated(2)));
        // (Past the frame's count, or none made: nothing to show.)
        assert_eq!(source_of(Shown::Slide(3), 3), None);
        assert_eq!(source_of(Shown::Slide(0), 0), None);
    }

    #[test]
    fn the_other_pictures_are_shown_from_where_they_were() {
        assert_eq!(source_of(Shown::Kept, 0), Some(Source::Kept));
        assert_eq!(source_of(Shown::Generated(1), 2), Some(Source::Generated(1)));
        assert_eq!(source_of(Shown::Gap, 0), Some(Source::Gap));
    }

    #[test]
    fn the_picture_count_is_the_menus_unless_mud_vision_is_on() {
        for each in 1..=MOST_GENERATED {
            assert_eq!(picture_count(false, each, 0), each as usize);
            assert_eq!(picture_count(false, each, 4), each as usize);
        }
        assert_eq!(picture_count(true, 3, 1), 1);
        assert_eq!(picture_count(true, 1, 3), 3);
        assert_eq!(picture_count(true, 2, 0), 0);
    }

    #[test]
    fn mid_frame_pacing_is_unchanged_off_and_never_under_mud_vision() {
        assert!(midframe_beside_mudvision(true, false));
        assert!(!midframe_beside_mudvision(false, false));
        assert!(!midframe_beside_mudvision(true, true));
        assert!(!midframe_beside_mudvision(false, true));
    }

    #[test]
    fn a_late_pacer_may_skip_a_slide_but_never_the_titles_picture() {
        let now = Instant::now();
        let early = now - Duration::from_millis(2);
        let mut waiting: VecDeque<_> = [(early, Shown::Slide(0)), (early, Shown::Kept)].into();
        assert_eq!(take_due(&mut waiting, now).map(|(s, n)| (s == Shown::Kept, n)), Some((true, 1)));
        let mut waiting: VecDeque<_> = [(early, Shown::Kept), (early, Shown::Slide(1))].into();
        assert_eq!(take_due(&mut waiting, now).map(|(s, n)| (s == Shown::Kept, n)), Some((true, 0)));
    }

    #[test]
    fn the_pacer_wakes_for_the_sooner_of_its_side_and_the_next_picture() {
        let now = Instant::now();
        let wait = Duration::from_millis(5);
        assert_eq!(sooner(wait, None, now), wait);
        assert_eq!(sooner(wait, Some(now + Duration::from_millis(2)), now), Duration::from_millis(2));
        assert_eq!(sooner(wait, Some(now + Duration::from_millis(9)), now), wait);
        assert_eq!(sooner(wait, Some(now - Duration::from_millis(1)), now), Duration::ZERO);
    }

    #[test]
    fn mud_visions_stashes_are_numbered_apart_from_gdfgs() {
        let a = next_mv_stash();
        let b = next_mv_stash();
        assert!(a > MV_STASH_BASE && b > a);
    }

    #[test]
    fn a_staged_slide_is_taken_once_on_its_own_thread() {
        let _ = take_slide_stage();
        stage_slide(SlideStage { record: Some(Box::new(|_, _| true)), after: None });
        // (Another thread sees nothing staged.)
        assert!(std::thread::spawn(|| take_slide_stage().is_none()).join().unwrap());
        let stage = take_slide_stage().expect("staged");
        assert!(stage.record.is_some() && stage.after.is_none());
        assert!(take_slide_stage().is_none());
    }

    #[test]
    fn with_mud_vision_off_mid_frame_pacing_keeps_its_own_rule() {
        // (Every AMD-less run, and the master switch off: the switches read off.)
        if !mudvision::on() {
            assert!(midframe_beside_mudvision(true, mudvision::on()));
        }
    }
}

/// Mud-Vision's picture ring on two queues and our fence(s).
#[cfg(test)]
mod mv_split_tests {
    use super::{split_done, split_graphics_wait, split_present_wait};
    use crate::present_queue::{On, wait_before};
    use std::collections::VecDeque;

    /// One of our lists as the model sends it: its queue, when sent, its card time, the frame whose pictures a
    /// present of the ring shows (`made`: the value behind the list that made them), and whether the swap chain was
    /// made again before it (`On::Elsewhere`).
    struct Sent {
        on: On,
        at: f64,
        cost: f64,
        ring_made: Option<u64>,
        chain_anew: bool,
    }

    /// What the card did with each list: (its wait's fence (0 main, 1 graphics), value), the fence it signals, when
    /// it ran (none: never).
    struct Ran {
        wait: Option<(usize, u64)>,
        signal: usize,
        done: Option<f64>,
        /// It started before the list that made its pictures had run (it read them half made).
        early: bool,
    }

    /// Flies `lists` (values 1, 2, … in order) on two in-order queues, with one fence (`split` false: as before the
    /// split) or the split. A fence's value is the last signal it got (D3D12: a lower signal takes it down); a
    /// wait goes once the fence reads at least its value.
    fn fly(lists: &[Sent], split: bool) -> Vec<Ran> {
        let (mut last_on, mut first_gfx, mut last_gfx, mut last_main) = (None, 0u64, 0u64, 0u64);
        let mut ran: Vec<Ran> = Vec::new();
        for (i, l) in lists.iter().enumerate() {
            let sent = i as u64;
            if l.chain_anew {
                last_on = Some(On::Elsewhere);
            }
            let (wait, signal) = if !split {
                let after = match l.ring_made {
                    Some(m) if l.on == On::Present => (m != 0).then_some(m),
                    _ => wait_before(true, last_on, l.on, sent),
                };
                (after.map(|v| (0, v)), 0)
            } else if l.on == On::Graphics {
                let w = split_graphics_wait(first_gfx, last_on == Some(On::Graphics), last_main, sent);
                (w.map(|v| (0, v)), 1)
            } else {
                let w = split_present_wait(l.ring_made.filter(|&m| m != 0), last_on != Some(On::Present), 0, first_gfx, last_gfx);
                (w.map(|v| (1, v)), 0)
            };
            if split && l.on == On::Graphics {
                if first_gfx == 0 {
                    first_gfx = sent + 1;
                }
                last_gfx = sent + 1;
            } else {
                last_main = sent + 1;
            }
            // Only a value sent to that fence already is waited for.
            if split && let Some((fence, v)) = wait {
                assert!(ran.get(v as usize - 1).is_some_and(|r: &Ran| r.signal == fence), "list {} waits for {v} of fence {fence}", sent + 1);
            }
            last_on = Some(l.on);
            ran.push(Ran { wait, signal, done: None, early: false });
        }
        let mut fence = [0u64; 2];
        let mut busy = [0.0f64; 2];
        let mut next = [0usize; 2];
        let queue_of = |on: On| usize::from(on == On::Graphics);
        let order: [Vec<usize>; 2] = [0, 1].map(|q| (0..lists.len()).filter(|&i| queue_of(lists[i].on) == q).collect());
        let (mut now, dt) = (0.0f64, 0.25);
        let mut started: Vec<Option<f64>> = vec![None; lists.len()];
        while now < 500.0 {
            for q in 0..2 {
                let Some(&i) = order[q].get(next[q]) else { continue };
                if let Some(s) = started[i] {
                    if now >= s + lists[i].cost {
                        ran[i].done = Some(now);
                        fence[ran[i].signal] = i as u64 + 1;
                        next[q] += 1;
                        busy[q] = now;
                    }
                    continue;
                }
                let waited = ran[i].wait.is_none_or(|(f, v)| fence[f] >= v);
                if now >= lists[i].at && now >= busy[q] && waited {
                    started[i] = Some(now);
                    if let Some(m) = lists[i].ring_made.filter(|&m| m != 0) {
                        ran[i].early = ran[(m - 1) as usize].done.is_none_or(|d| d > now);
                    }
                }
            }
            now += dt;
        }
        ran
    }

    /// Frame M's picture list on the graphics queue (behind the title's frame: slow), then the last slide of the frame
    /// before, M's own picture and a slide (the ring's: each waits only for M's picture list), then M+1's picture list
    /// and M+1's own picture.
    fn the_hang() -> Vec<Sent> {
        vec![g(0.0, 20.0), p(1.0, 0), p(2.0, 1), p(3.0, 1), g(5.0, 20.0), p(6.0, 5)]
    }

    fn g(at: f64, cost: f64) -> Sent {
        Sent { on: On::Graphics, at, cost, ring_made: None, chain_anew: false }
    }

    fn p(at: f64, made: u64) -> Sent {
        Sent { on: On::Present, at, cost: 0.5, ring_made: Some(made), chain_anew: false }
    }

    /// The title's window is replaced while N's pictures are made and not shown yet: the last list is the graphics
    /// queue's, whose value the presents' fence never gets, and the swap chain is made again.
    #[test]
    fn a_chain_made_again_before_n_is_shown_stops_nothing() {
        // (Waiting for our last list's value, 3, on the presents' fence: the next graphics list never ran.)
        let anew = |mut l: Sent| {
            l.chain_anew = true;
            l
        };
        let lists = [g(0.0, 5.0), p(1.0, 1), g(10.0, 5.0), anew(g(40.0, 5.0)), p(41.0, 4), g(50.0, 5.0), p(51.0, 6)];
        let ran = fly(&lists, true);
        assert_eq!(ran[3].wait, Some((0, 2)), "the last present's value, not the last list's");
        assert!(ran.iter().all(|r| r.done.is_some() && !r.early), "every list runs, no picture read before it is made");
        // Before any present of the split: nothing to wait for on their fence.
        let ran = fly(&[g(0.0, 5.0), anew(g(40.0, 5.0)), p(41.0, 2)], true);
        assert_eq!(ran[1].wait, None);
        assert!(ran.iter().all(|r| r.done.is_some() && !r.early));
        // A present first (N shown again): behind the last graphics list.
        let again = Sent { ring_made: None, ..anew(p(40.0, 0)) };
        let ran = fly(&[g(0.0, 5.0), p(1.0, 1), again, g(50.0, 5.0)], true);
        assert_eq!(ran[2].wait, Some((1, 1)));
        assert!(ran.iter().all(|r| r.done.is_some()));
    }

    #[test]
    fn one_fence_hangs_the_card_and_the_split_does_not() {
        // One fence: the slides ran before M's picture list (they read its pictures half made) and took the fence
        // to 4; M's picture list then took it back to 1, so M+1's picture list waits for 4 for good and M+1's own
        // picture waits for that list: the card stops.
        let one = fly(&the_hang(), false);
        assert!(one[2].early && one[3].early, "the ring's presents ran before their pictures were made");
        assert!(one[4].done.is_none() && one[5].done.is_none(), "one fence: the card should stop");
        // Split: everything runs, nothing reads pictures before they are made.
        let two = fly(&the_hang(), true);
        assert!(two.iter().all(|r| r.done.is_some()), "split: every list runs");
        assert!(two.iter().all(|r| !r.early), "split: no picture read before it is made");
        // (The graphics queue's lists signal the second fence, the presents the first.)
        assert_eq!(two.iter().map(|r| r.signal).collect::<Vec<_>>(), vec![1, 0, 0, 0, 1, 0]);
    }

    #[test]
    fn split_done_is_where_every_list_has_run() {
        let inflight: VecDeque<(u64, bool)> = [(10, false), (11, true), (12, false), (13, false), (14, true)].into();
        // Presents up to 13 ran, the graphics list 11 not yet: done up to 10.
        assert_eq!(split_done(13, 0, &inflight, 14), 10);
        // 11 ran too: up to 13 (14 on the graphics queue still to run).
        assert_eq!(split_done(13, 11, &inflight, 14), 13);
        assert_eq!(split_done(13, 14, &inflight, 14), 14);
        // A removed device reads as such on either fence.
        assert_eq!(split_done(u64::MAX, 14, &inflight, 14), u64::MAX);
        assert_eq!(split_done(13, u64::MAX, &inflight, 14), u64::MAX);
        assert_eq!(split_done(3, 3, &VecDeque::new(), 9), 9);
    }

    #[test]
    fn split_present_waits() {
        // The ring's present: the list that made its pictures; one made before the split: the split's first list.
        assert_eq!(split_present_wait(Some(12), false, 10, 11, 14), Some(12));
        assert_eq!(split_present_wait(Some(8), false, 10, 11, 14), Some(11));
        // Another present: the last graphics list when the list before was one, else nothing.
        assert_eq!(split_present_wait(None, true, 10, 11, 14), Some(14));
        assert_eq!(split_present_wait(None, false, 10, 11, 14), None);
    }

    #[test]
    fn split_graphics_waits() {
        // The split's first: every list before it (all on the one fence).
        assert_eq!(split_graphics_wait(0, false, 10, 10), Some(10));
        assert_eq!(split_graphics_wait(0, false, 0, 0), None);
        // A later one: the last present, never a graphics list's value (14 here).
        assert_eq!(split_graphics_wait(11, false, 13, 14), Some(13));
        assert_eq!(split_graphics_wait(11, true, 13, 14), None);
    }
}
