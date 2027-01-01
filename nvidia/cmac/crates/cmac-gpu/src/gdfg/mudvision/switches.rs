//! Every `CMAC_AMD_MUDVISION_*` read, [`on`], [`Config`].
//!
//! All switches are read once ([`config`]) and only on an AMD card (vendor 0x1002, `crate::amd_speed::amd`): on
//! any other card every reader returns the off value, so NVIDIA's and Intel's paths are as they were. The master
//! is off by default. The sub-switches that default to on ("1 under the master": WAITABLE, CUT, LATE, RING (the card
//! grid's only), SHADOW_FOLLOW (with an EDGES part on), BACK, CATCHUP, TILES, CUTS, EDGEMOTION, BACKFILL, SHADOWHOLD, SHADOWFLOW, SHADOWGROUND, RINGBACK, UNDERPART, BUMPER; EDGES `all`) are on only
//! while the master is asked, and the feature switches (SHADOW, SHADOW_MASK, REFLECT, FILL, INPUT_CAM, CAPTURE)
//! read off without the master. The measuring switches (STAMPS, PROBE, CAMLEAD) also run beside plain GDFG;
//! each alone brings the phase words and the stamps it needs ([`wants_phases`]).
//! Every switch that is set says so once in the log and as the black box's meta `speed.<NAME>`.

use super::OffReason;
use std::sync::OnceLock;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16};

pub(crate) const MASTER: &str = "CMAC_AMD_MUDVISION";
pub(crate) const STAMPS: &str = "CMAC_AMD_MUDVISION_STAMPS";
pub(crate) const PROBE: &str = "CMAC_AMD_MUDVISION_PROBE";
pub(crate) const CAMLEAD: &str = "CMAC_AMD_MUDVISION_CAMLEAD";
pub(crate) const QUEUE: &str = "CMAC_AMD_MUDVISION_QUEUE";
pub(crate) const LATENCY: &str = "CMAC_AMD_MUDVISION_LATENCY";
pub(crate) const BUFFERS: &str = "CMAC_AMD_MUDVISION_BUFFERS";
pub(crate) const WAITABLE: &str = "CMAC_AMD_MUDVISION_WAITABLE";
pub(crate) const CUT: &str = "CMAC_AMD_MUDVISION_CUT";
pub(crate) const FRAC: &str = "CMAC_AMD_MUDVISION_FRAC";
pub(crate) const ANTILAG: &str = "CMAC_AMD_MUDVISION_ANTILAG";
pub(crate) const SLIDES: &str = "CMAC_AMD_MUDVISION_SLIDES";
pub(crate) const SLIDE1: &str = "CMAC_AMD_MUDVISION_SLIDE1";
pub(crate) const SIMSTEP: &str = "CMAC_AMD_MUDVISION_SIMSTEP";
pub(crate) const LATE: &str = "CMAC_AMD_MUDVISION_LATE";
pub(crate) const JUMP: &str = "CMAC_AMD_MUDVISION_JUMP";
pub(crate) const SHADOW: &str = "CMAC_AMD_MUDVISION_SHADOW";
pub(crate) const SHADOW_MASK: &str = "CMAC_AMD_MUDVISION_SHADOW_MASK";
pub(crate) const REFLECT: &str = "CMAC_AMD_MUDVISION_REFLECT";
pub(crate) const FILL: &str = "CMAC_AMD_MUDVISION_FILL";
pub(crate) const INPUT_CAM: &str = "CMAC_AMD_MUDVISION_INPUT_CAM";
pub(crate) const LOWMEM: &str = "CMAC_AMD_MUDVISION_LOWMEM";
pub(crate) const CAPTURE: &str = "CMAC_AMD_MUDVISION_CAPTURE";
pub(crate) const GRID: &str = "CMAC_AMD_MUDVISION_GRID";
pub(crate) const RING: &str = "CMAC_AMD_MUDVISION_RING";
pub(crate) const EDGES: &str = "CMAC_AMD_MUDVISION_EDGES";
pub(crate) const SHADOW_FOLLOW: &str = "CMAC_AMD_MUDVISION_SHADOW_FOLLOW";
pub(crate) const BACK: &str = "CMAC_AMD_MUDVISION_BACK";
pub(crate) const CATCHUP: &str = "CMAC_AMD_MUDVISION_CATCHUP";
pub(crate) const TILES: &str = "CMAC_AMD_MUDVISION_TILES";
/// GDFG's cut verdict for N -> N+1 judged on the card (`cuts.hlsl`), before N+1's colour: slide 2 shows N on a cut.
pub(crate) const CUTS: &str = "CMAC_AMD_MUDVISION_CUTS";
/// GDFG's FG3e edge motion (`edgemotion.hlsl`; `gapframe.rs` ext.w bit 2048): what comes in at the picture's edge, or
/// from under the held subject, never takes the subject's colour.
pub(crate) const EDGEMOTION: &str = "CMAC_AMD_MUDVISION_EDGEMOTION";
/// The gap slides' BACKFILL (`gapframe.rs` ext.w bit 4096): a revealed point takes the background past the occluder's
/// edge that moves as the background (GDFG's BACKFILL and same_motion), mirrored, never one texel stretched.
pub(crate) const BACKFILL: &str = "CMAC_AMD_MUDVISION_BACKFILL";
/// The follow field's hold (`gapframe.rs`' `follow_field`, ext.w 1): a moving shadow the last frame's field marked
/// stays marked through one edge's noisy vote; only both edges voting still let it go.
pub(crate) const SHADOWHOLD: &str = "CMAC_AMD_MUDVISION_SHADOWHOLD";
/// The follow field's flow (`gapframe.rs`' `follow_field`, ext.w 2; the ahead pass's ext.w bit 16384): where one ground
/// motion marks no moving shadow, the ground is told by a flow (a chased car's road streams down and out at speed).
pub(crate) const SHADOWFLOW: &str = "CMAC_AMD_MUDVISION_SHADOWFLOW";
/// The follow field's fill (`gapframe.rs`' `follow_fill`): a dark texel joined to a moving shadow by dark ground is that
/// shadow, so it moves as one piece with its caster.
/// Off by default since 2027-01-01: on real frames it marked car bodies, glass, walls and trees, and on the ground alone
/// (SHADOWGROUND) it still made the slides worse than without it.
pub(crate) const SHADOWFILL: &str = "CMAC_AMD_MUDVISION_SHADOWFILL";
/// The follow field's ground (`gapframe.rs`' `follow_plane`; ext.w 8 of the field's passes): only a texel on the ground's
/// plane in N's stash can be a moving shadow, cast only by what stands in front of it; and a texel among marked ones is
/// marked too. Never a car's body, glass, a wall or a tree.
pub(crate) const SHADOWGROUND: &str = "CMAC_AMD_MUDVISION_SHADOWGROUND";
/// The gap slides' ring rule (`gapframe.rs` ext.w bit 8192): a point on the ring the stash's dilations gave a mover,
/// whose colour in N is the background's, moves as the background: the road behind a passing car is never dragged along.
/// (Not `RING`, the card grid's picture ring.)
pub(crate) const RINGBACK: &str = "CMAC_AMD_MUDVISION_RINGBACK";
/// The gap slides' low parts rule (`gapframe.rs` ext.w bit 32768, with STEADY's GROUND): where the revealed point's
/// source is a part that does not move the background's way (a hitch, an exhaust, a bumper's underside), x itself is the
/// ground behind it when it moves the background's way and is farther at all (not 5 %), and no shadow step on it: the part
/// is never pulled down over the road it uncovers.
pub(crate) const UNDERPART: &str = "CMAC_AMD_MUDVISION_UNDERPART";
/// The gap slides' road beside a chase camera's own car (`gapframe.rs` ext.w bit 65536, with BACKFILL and the follow
/// field): road the car uncovers is read beside the car as the point lies beside it in the slide, in the car's shadow,
/// never walked or mirrored from the car's outline. That strip of road stands still beside the car until the next frame.
pub(crate) const BUMPER: &str = "CMAC_AMD_MUDVISION_BUMPER";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SlideQueue {
    Present,
    Compute,
    Graphics,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProbeOn {
    Off,
    Present,
    Compute,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Frac {
    Record,
    Fence,
}
/// Which clock the slides' grid is on (`CMAC_AMD_MUDVISION_GRID`, under the master; `cardgrid`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Grid {
    /// The processor's: each slide presented at its record point after N's Present call.
    Cpu,
    /// The card's (default under the master): N's slides are sent with N, each behind a GPU wait that the grid
    /// thread lets go at N's run on the card plus the slide's step (`cardgrid`).
    Card,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AntiLag {
    Plain,
    Marks,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slides {
    Auto,
    /// 1..=4.
    Fixed(u8),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slide1 {
    /// N carried on along N's own motion (N-1 -> N): GDFG's gap frame. The default.
    Gap,
    /// Always N+1's camera where it is known (`super::slide1`).
    Camera,
    /// `even` (opt-in): the gap frame on steady frames, N+1's camera where the camera's step
    /// is uneven (one step over 1.5x the other: the title's camera stood still for a frame, or caught up two) and
    /// N+1's camera is known, so slides 0-1 move along the same span slide 2 does (`super::slide1::pick`).
    Even,
}
/// What the slide along N's own motion does about moving things' edges (`CMAC_AMD_MUDVISION_EDGES`, under the master;
/// `super::edges`): `all` (the default), `off` (GDFG's gap passes as they are), or one part alone (`holes`,
/// `dilate`, `reveal`) to compare. With `off`, `CMAC_AMD_MUDVISION_STEADY`'s `sharp` is off on every slide too
/// (`steady::with_edges`): the plain gap frame has none, and the slides must agree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Edges {
    /// A part of a moving thing drawn without its own motion (glass) takes the motion around it.
    pub holes: bool,
    /// A mover's motion reaches one stash texel further past its edge (where it is clearly nearer): its soft
    /// visible edge moves with it, not left behind.
    pub dilate: bool,
    /// What a mover reveals is taken from the surface behind it, never from the mover.
    pub reveal: bool,
}

impl Edges {
    pub const ALL: Edges = Edges { holes: true, dilate: true, reveal: true };
    pub const NONE: Edges = Edges { holes: false, dilate: false, reveal: false };
    /// Any part on: the slide records through `gapframe::record_edges`.
    pub fn any(self) -> bool {
        self.holes || self.dilate || self.reveal
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SimSource {
    Tick,
    Hook,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LowMem {
    Auto,
    Off,
    On,
}

/// Everything read once (the first call after the host device exists; before it, `hwinfo::amd_card`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Config {
    pub master: bool,
    pub stamps: bool,
    pub probe: ProbeOn,
    pub camlead: bool,
    pub queue: SlideQueue,
    pub latency: u32,
    pub buffers: u32,
    pub waitable: bool,
    pub cut: bool,
    pub frac: Frac,
    pub grid: Grid,
    pub antilag: AntiLag,
    pub slides: Slides,
    pub slide1: Slide1,
    pub sim: SimSource,
    pub late: bool,
    pub jump_m: f32,
    pub shadow: bool,
    pub shadow_mask: bool,
    /// (No effect on the picture yet: nothing names the title's reflection layer, `reflect::at_combine`.)
    pub reflect: bool,
    pub fill: bool,
    pub input_cam: bool,
    pub lowmem: LowMem,
    pub capture: u32,
    /// The card grid's picture ring (`CMAC_AMD_MUDVISION_RING`, 1 under the master; `present::ring_on`): N's
    /// slides sent one at a time, each once the gates before it have gone, from a ring of 3 frames' pictures.
    pub ring: bool,
    pub edges: Edges,
    /// Shadows follow their caster in the slides (`CMAC_AMD_MUDVISION_SHADOW_FOLLOW`, 1 under the master, and
    /// only with an edge part on: `EDGES=off` is the plain gap frame and N+1's slides as before; `super::edges`):
    /// N's follow field (`gapframe`'s follow passes, once per real frame) moves a moving shadow over its ground
    /// in both slide paths. 0: as before.
    pub shadow_follow: bool,
    /// Backward picture checks (`CMAC_AMD_MUDVISION_BACK`, 1 under the master; `super::back`): N kept for N+1, and
    /// GDFG's STATIC, `unlike` and fgshadow v4's change detector run N-1 against N into a mask both slide paths and
    /// the follow field read. 0: as before (nothing built, made or bound).
    pub back: bool,
    /// GDFG's ready-first catch-up in Mud-Vision's pacer (`CMAC_AMD_MUDVISION_CATCHUP`, 1 under the master;
    /// `present::catchup_at`, `Sched::drop_late`): on a display that shows a picture when it is presented, N's own
    /// picture goes no sooner than a step after the last slide let go, that step shortened by an eighth at most
    /// (no snap onto N); on the processor's grid a slide that would reach the screen over half a step late, or past
    /// two of the title's intervals after N, is let go. 0: as before.
    pub catchup: bool,
    /// N+1's tiles for slide 2 (`CMAC_AMD_MUDVISION_TILES`, 1 under the master; `slide.rs`, `tiles.hlsl`): GDFG's
    /// `tiles` over N+1's motion and depth, mode 0's tile-maximum starts and wide search, and the background carried
    /// on by x's tile's farthest surface. 0: as before (nothing made or bound; mode 0 as it was).
    pub tiles: bool,
    /// The slides' own cut verdict (`CMAC_AMD_MUDVISION_CUTS`, 1 under the master; `cuts.hlsl`): a copy of GDFG's
    /// `cuts` over N's own depth and N+1's early motion and depth, judged and applied on the card (slide 2 shows N on
    /// a cut, no readback waited for). 0: as before.
    pub cuts: bool,
    /// GDFG's FG3e edge motion (`CMAC_AMD_MUDVISION_EDGEMOTION`, 1 under the master): where every start of slide 2
    /// leaves the picture, or the gap slides' source falls on what does not move the ground's way, only a point moving
    /// the ground's way (GDFG's 0.35 rule) or the ground walked to, never the chased car's colour. 0: as before.
    pub edge_motion: bool,
    /// The gap slides' BACKFILL (`CMAC_AMD_MUDVISION_BACKFILL`, 1 under the master; with the edges' passes): a revealed
    /// point whose background source lies on the occluder takes the background past the occluder's edge that moves as
    /// the background, mirrored at that edge. 0: as before.
    pub backfill: bool,
    /// The follow field's hold (`CMAC_AMD_MUDVISION_SHADOWHOLD`, 1 under the master; with SHADOW_FOLLOW): a moving
    /// shadow the last frame's field marked (where it was a frame ago) stays marked unless both its edges vote still.
    /// 0: as before.
    pub shadow_hold: bool,
    /// The follow field's flow (`CMAC_AMD_MUDVISION_SHADOWFLOW`, 1 under the master; with SHADOW_FOLLOW): where the
    /// ground's one motion marks no moving shadow, the ground is told by a flow (a chased car's shadow at speed), and
    /// the shadows' step lands on what is no mover against the ground. 0: as before.
    pub shadow_flow: bool,
    /// The follow field's fill (`CMAC_AMD_MUDVISION_SHADOWFILL`, 0 by default; with SHADOW_FOLLOW): a dark texel
    /// joined to a moving shadow by dark ground moves as that shadow. 0: as before.
    pub shadow_fill: bool,
    /// The follow field's ground (`CMAC_AMD_MUDVISION_SHADOWGROUND`, 1 under the master; with SHADOW_FOLLOW): moving
    /// shadows on the ground's plane only, never on a body, glass, a wall or a tree. 0: as before.
    pub shadow_ground: bool,
    /// The gap slides' ring rule (`CMAC_AMD_MUDVISION_RINGBACK`, 1 under the master; with the edges' passes): a point no
    /// surface lands on, on the ring the stash's dilations gave a mover, whose colour in N is the background's, takes the
    /// background's own motion, never the mover's. 0: as before.
    pub ring_back: bool,
    /// The gap slides' low parts rule (`CMAC_AMD_MUDVISION_UNDERPART`, 1 under the master; with the edges' passes and
    /// STEADY's GROUND): x itself behind a low part that does not move the background's way, unstepped. 0: as before.
    pub under_part: bool,
    /// The gap slides' road beside a chase camera's own car (`CMAC_AMD_MUDVISION_BUMPER`, 1 under the master; with
    /// BACKFILL and SHADOW_FOLLOW). 0: BACKFILL's walk and mirror there, as before.
    pub bumper: bool,
}


/// Every switch off (the master off, so the "1 under the master" ones off too): what any card but an AMD one
/// reads, and what an AMD card reads with nothing set.
const OFF: Config = Config {
    master: false,
    stamps: false,
    probe: ProbeOn::Off,
    camlead: false,
    queue: SlideQueue::Present,
    latency: 8,
    buffers: 6,
    waitable: false,
    cut: false,
    frac: Frac::Record,
    grid: Grid::Cpu,
    antilag: AntiLag::Plain,
    slides: Slides::Auto,
    slide1: Slide1::Gap,
    sim: SimSource::Tick,
    late: false,
    jump_m: 8.0,
    shadow: false,
    shadow_mask: false,
    reflect: false,
    fill: false,
    input_cam: false,
    lowmem: LowMem::Auto,
    capture: 0,
    ring: false,
    edges: Edges::NONE,
    shadow_follow: false,
    back: false,
    catchup: false,
    tiles: false,
    cuts: false,
    edge_motion: false,
    backfill: false,
    shadow_hold: false,
    shadow_flow: false,
    shadow_fill: false,
    shadow_ground: false,
    ring_back: false,
    under_part: false,
    bumper: false,
};

/// Every switch's name, for the once-only log and meta of the ones set.
const ALL: [&str; 40] = [
    MASTER, STAMPS, PROBE, CAMLEAD, QUEUE, LATENCY, BUFFERS, WAITABLE, CUT, FRAC, ANTILAG, SLIDES, SLIDE1, SIMSTEP,
    LATE, JUMP, SHADOW, SHADOW_MASK, REFLECT, FILL, INPUT_CAM, LOWMEM, CAPTURE, GRID, RING, EDGES,
    SHADOW_FOLLOW, BACK, CATCHUP, TILES, CUTS, EDGEMOTION, BACKFILL, SHADOWHOLD, SHADOWFLOW, SHADOWFILL, SHADOWGROUND, RINGBACK, UNDERPART,
    BUMPER,
];

/// The card grid's back buffers and frame latency when they are not set: N's slides are presented with N and
/// wait on the card, so up to about 2.5 real frames of presents are queued (3 slides: ~10). With 6 buffers DXGI
/// held the Present call once 4 were queued (N's Present 9 ms p50 with 4 queued).
pub(crate) const CARD_BUFFERS: u32 = 12;
pub(crate) const CARD_LATENCY: u32 = 16;

/// The switch words (`cmac_core::switch`'s): on words first.
const ON_WORDS: [&str; 4] = ["1", "on", "true", "yes"];
const FLAG_WORDS: [&str; 8] = ["1", "on", "true", "yes", "0", "off", "false", "no"];

/// The word of `words` a raw value is (case and surrounding whitespace ignored, through the shared
/// `cmac_core::switch::word_in`, which warns on any other word); `None`: unset, empty or not one of them.
fn word_of<'a>(name: &str, raw: Option<&str>, words: &[&'a str]) -> Option<&'a str> {
    let raw = raw.map(|r| {
        let t = r.trim();
        t.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(t)
    });
    cmac_core::switch::word_in(name, raw.map(std::ffi::OsStr::new), words)
}

/// An on/off switch: an on word on, an off word off, unset or empty `default`; any other word warns and keeps
/// `default` (never on by a typo).
fn flag(name: &str, raw: Option<&str>, default: bool) -> bool {
    word_of(name, raw, &FLAG_WORDS).map_or(default, |w| ON_WORDS.iter().any(|o| o.eq_ignore_ascii_case(w)))
}

/// A word switch: `values[i]` for `words[i]`; unset, empty or unknown `default`.
fn pick<T: Copy>(name: &str, raw: Option<&str>, words: &[&str], values: &[T], default: T) -> T {
    match word_of(name, raw, words) {
        Some(w) => words.iter().position(|x| *x == w).map_or(default, |i| values[i]),
        None => default,
    }
}

/// The trimmed text of a set value (`None`: unset or empty).
fn text(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).map(|t| t.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(t).trim()).filter(|t| !t.is_empty())
}

/// A whole number in `range`; unset `default`; out of range or not a number warns and keeps `default`.
fn number(name: &str, raw: Option<&str>, default: u32, range: std::ops::RangeInclusive<u32>) -> u32 {
    match text(raw) {
        None => default,
        Some(t) => match t.parse::<u32>() {
            Ok(n) if range.contains(&n) => n,
            _ => {
                tracing::warn!("{name}: {t:?} is not a number in {range:?}; the default ({default}) is kept");
                default
            }
        },
    }
}

/// Pure parse (tests): each value from its raw text, and the AMD gate. Not an AMD card: every switch off,
/// whatever is set.
pub(crate) fn config_for(get: impl Fn(&str) -> Option<String>, amd: bool) -> Config {
    if !amd {
        return OFF;
    }
    let get = |name: &str| get(name);
    let master = flag(MASTER, get(MASTER).as_deref(), false);
    // A sub-switch that counts only under the master (its consumers also ask `on()`).
    let under = |name: &str, default: bool| master && flag(name, get(name).as_deref(), default);
    let jump = get(JUMP);
    let jump_m = match text(jump.as_deref()) {
        None => OFF.jump_m,
        Some(t) => match t.parse::<f32>() {
            Ok(m) if m.is_finite() && m > 0.0 => m,
            _ => {
                tracing::warn!("{JUMP}: {t:?} is not a distance in metres above 0; the default ({}) is kept", OFF.jump_m);
                OFF.jump_m
            }
        },
    };
    let slides_raw = get(SLIDES);
    let slides = match text(slides_raw.as_deref()) {
        None => Slides::Auto,
        Some(t) if t.eq_ignore_ascii_case("auto") => Slides::Auto,
        Some(t) => match t.parse::<u8>() {
            Ok(n @ 1..=4) => Slides::Fixed(n),
            _ => {
                tracing::warn!("{SLIDES}: {t:?} is none of auto, 1, 2, 3, 4; auto is kept");
                Slides::Auto
            }
        },
    };
    // (Under the master only: the card's grid is the default there; without it the processor's, as before.)
    let grid = if master {
        pick(GRID, get(GRID).as_deref(), &["card", "cpu"], &[Grid::Card, Grid::Cpu], Grid::Card)
    } else {
        Grid::Cpu
    };
    let card = grid == Grid::Card;
    let edges = if master {
        pick(
            EDGES,
            get(EDGES).as_deref(),
            &["all", "on", "1", "off", "0", "holes", "dilate", "reveal"],
            &[
                Edges::ALL,
                Edges::ALL,
                Edges::ALL,
                Edges::NONE,
                Edges::NONE,
                Edges { holes: true, ..Edges::NONE },
                Edges { dilate: true, ..Edges::NONE },
                Edges { reveal: true, ..Edges::NONE },
            ],
            Edges::ALL,
        )
    } else {
        Edges::NONE
    };
    Config {
        master,
        stamps: flag(STAMPS, get(STAMPS).as_deref(), false),
        probe: pick(
            PROBE,
            get(PROBE).as_deref(),
            &["off", "0", "present", "compute"],
            &[ProbeOn::Off, ProbeOn::Off, ProbeOn::Present, ProbeOn::Compute],
            ProbeOn::Off,
        ),
        camlead: flag(CAMLEAD, get(CAMLEAD).as_deref(), false),
        queue: pick(
            QUEUE,
            get(QUEUE).as_deref(),
            &["present", "compute", "graphics"],
            &[SlideQueue::Present, SlideQueue::Compute, SlideQueue::Graphics],
            SlideQueue::Present,
        ),
        latency: number(LATENCY, get(LATENCY).as_deref(), if card { CARD_LATENCY } else { OFF.latency }, 1..=16),
        buffers: number(BUFFERS, get(BUFFERS).as_deref(), if card { CARD_BUFFERS } else { OFF.buffers }, 2..=16),
        waitable: under(WAITABLE, true),
        cut: under(CUT, true),
        frac: pick(FRAC, get(FRAC).as_deref(), &["record", "fence"], &[Frac::Record, Frac::Fence], Frac::Record),
        grid,
        antilag: pick(
            ANTILAG,
            get(ANTILAG).as_deref(),
            &["plain", "marks"],
            &[AntiLag::Plain, AntiLag::Marks],
            AntiLag::Plain,
        ),
        slides,
        slide1: pick(SLIDE1, get(SLIDE1).as_deref(), &["gap", "camera", "even"], &[Slide1::Gap, Slide1::Camera, Slide1::Even], Slide1::Gap),
        sim: pick(
            SIMSTEP,
            get(SIMSTEP).as_deref(),
            &["tick", "hook"],
            &[SimSource::Tick, SimSource::Hook],
            SimSource::Tick,
        ),
        late: under(LATE, true),
        jump_m,
        shadow: under(SHADOW, false),
        shadow_mask: under(SHADOW_MASK, false),
        reflect: under(REFLECT, false),
        fill: under(FILL, false),
        input_cam: under(INPUT_CAM, false),
        lowmem: pick(
            LOWMEM,
            get(LOWMEM).as_deref(),
            &["auto", "0", "off", "false", "no", "1", "on", "true", "yes"],
            &[
                LowMem::Auto,
                LowMem::Off,
                LowMem::Off,
                LowMem::Off,
                LowMem::Off,
                LowMem::On,
                LowMem::On,
                LowMem::On,
                LowMem::On,
            ],
            LowMem::Auto,
        ),
        capture: if master { number(CAPTURE, get(CAPTURE).as_deref(), 0, 0..=u32::MAX) } else { 0 },
        // (The card grid's only: without it there is nothing for the ring to pace.)
        ring: card && under(RING, true),
        edges,
        // (Only with an edge part on: EDGES=off is the plain gap frame and N+1's slides as they were.)
        shadow_follow: master && edges.any() && under(SHADOW_FOLLOW, true),
        back: under(BACK, true),
        catchup: under(CATCHUP, true),
        // (Slide 2's own: with the edges off too, as STEADY.)
        tiles: under(TILES, true),
        cuts: under(CUTS, true),
        edge_motion: under(EDGEMOTION, true),
        backfill: under(BACKFILL, true),
        // (The follow field's own: only where it is made.)
        shadow_hold: master && edges.any() && under(SHADOW_FOLLOW, true) && under(SHADOWHOLD, true),
        shadow_flow: master && edges.any() && under(SHADOW_FOLLOW, true) && under(SHADOWFLOW, true),
        shadow_fill: master && edges.any() && under(SHADOW_FOLLOW, true) && under(SHADOWFILL, false),
        shadow_ground: master && edges.any() && under(SHADOW_FOLLOW, true) && under(SHADOWGROUND, true),
        ring_back: under(RINGBACK, true),
        under_part: under(UNDERPART, true),
        bumper: edges.any() && under(SHADOW_FOLLOW, true) && under(BACKFILL, true) && under(BUMPER, true),
    }
}

/// Whether a set value turns something on (for its meta): anything but empty or an off word.
fn value_on(raw: &str) -> bool {
    text(Some(raw)).is_some_and(|t| !["0", "off", "false", "no"].iter().any(|o| o.eq_ignore_ascii_case(t)))
}

static CONFIG: OnceLock<Config> = OnceLock::new();

/// `config_for(env, amd_speed::amd())`, once (before the host device exists, the card is `hwinfo::amd_card`'s
/// first card, the order the host device takes them in). Each switch that is set says so once in the log and as
/// the meta `speed.<NAME>` (on only on an AMD card); an unset one says nothing, so the off path's log is as it
/// was.
pub(crate) fn config() -> &'static Config {
    CONFIG.get_or_init(|| {
        let amd = crate::amd_speed::amd();
        let cfg = config_for(|name| std::env::var(name).ok(), amd);
        for name in ALL {
            if let Ok(raw) = std::env::var(name) {
                let on = amd && value_on(&raw);
                tracing::info!(amd, on, value = %raw, "{name}: Mud-Vision's switch (AMD cards only)");
                crate::blackbox::note_speed_switch(name, on);
            }
        }
        if cfg.master {
            tracing::info!("Mud-Vision: on for this AMD card");
            tracing::debug!(?cfg, "Mud-Vision's switches");
        }
        cfg
    })
}

/// What [`on`]'s first call decided: not yet, asked and allowed, or off (why in [`OFF_REASON`]).
const UNDECIDED: u8 = 0;
const ON: u8 = 1;
const OFF_STATE: u8 = 2;
static STATE: AtomicU8 = AtomicU8::new(UNDECIDED);
/// Why it is off although asked (an [`OffReason`] as `u16`), once [`STATE`] is off.
static OFF_REASON: AtomicU16 = AtomicU16::new(OffReason::None as u16);
/// The menu chose another generator after the switches were read ([`ask`]`(false)`).
static MENU_OFF: AtomicBool = AtomicBool::new(false);

/// The once-only decision (pure): on, or why not. `asked`: the master set to an on word on any card (the parsed
/// `cfg` is all off on another card). Not asked: `Err(None)`.
fn decide(cfg: &Config, asked: bool, amd: bool, xess_fg: bool) -> Result<(), OffReason> {
    if !amd {
        return Err(if asked { OffReason::NotAmd } else { OffReason::None });
    }
    if !cfg.master {
        return Err(OffReason::None);
    }
    if xess_fg {
        return Err(OffReason::XessFg);
    }
    Ok(())
}

/// The reason on any frame after the decision (pure): the decision's, else the run's gates.
fn live_reason(decided: Result<(), OffReason>, menu_off: bool, other_generator: bool, memory_ok: bool) -> OffReason {
    match decided {
        Err(r) => r,
        Ok(()) if menu_off || other_generator => OffReason::NotGdfg,
        Ok(()) if !memory_ok => OffReason::Memory,
        Ok(()) => OffReason::None,
    }
}

fn reason_from(v: u16) -> OffReason {
    match v {
        1 => OffReason::NotAmd,
        2 => OffReason::NotGdfg,
        3 => OffReason::NotThin,
        4 => OffReason::Memory,
        5 => OffReason::NoPresentQueue,
        6 => OffReason::PassesFailed,
        7 => OffReason::ChainRefused,
        8 => OffReason::XessFg,
        _ => OffReason::None,
    }
}

/// [`STATE`], decided at the first call: asked for, an AMD card, and XeSS FG not asked. One atomic load after.
fn state() -> u8 {
    let s = STATE.load(Relaxed);
    if s != UNDECIDED {
        return s;
    }
    let cfg = config();
    let asked = std::env::var(MASTER).is_ok_and(|v| value_on(&v));
    let decided = decide(cfg, asked, crate::amd_speed::amd(), crate::xefg::on());
    let s = match decided {
        Ok(()) => ON,
        Err(r) => {
            OFF_REASON.store(r as u16, Relaxed);
            if asked {
                tracing::info!(reason = ?r, "Mud-Vision asked for but off");
            }
            OFF_STATE
        }
    };
    // A racing first call decides the same; a `turn_off` in between is kept.
    match STATE.compare_exchange(UNDECIDED, s, Relaxed, Relaxed) {
        Ok(_) => s,
        Err(now) => now,
    }
}

/// The last generator seen running ([`generator_ok`]): none yet, GDFG, or another one.
const SEEN_NONE: u8 = 0;
const SEEN_GDFG: u8 = 1;
const SEEN_OTHER: u8 = 2;
static SEEN: AtomicU8 = AtomicU8::new(SEEN_NONE);

/// Whether frame generation is GDFG's now (pure; tested). `running`: `Some(true)` GDFG runs, `Some(false)`
/// another generator runs, `None` none runs. With none running (before the first generator decision, a swap
/// chain being made again, frame generation turned off in the menu) it counts only while frame generation is
/// still asked for and can run (`effective`, `dlssfg::generator_effective`) and the last generator seen was not
/// another one: frame generation turned off in F1 turns Mud-Vision off with it.
fn generator_ok_of(running: Option<bool>, seen: u8, effective: bool) -> bool {
    match running {
        Some(gdfg) => gdfg,
        None => seen != SEEN_OTHER && effective,
    }
}

/// Mud-Vision rides on GDFG only: GDFG generates, or (none running yet) frame generation is asked for and the
/// last generator seen was GDFG ([`generator_ok_of`]).
fn generator_ok() -> bool {
    let running = crate::dlssfg::running().map(|g| g == crate::dlssfg::Generator::Gdfg);
    if let Some(gdfg) = running {
        let seen = if gdfg { SEEN_GDFG } else { SEEN_OTHER };
        if SEEN.load(Relaxed) != seen {
            SEEN.store(seen, Relaxed);
        }
        return gdfg;
    }
    generator_ok_of(None, SEEN.load(Relaxed), crate::dlssfg::generator_effective())
}

/// The master: asked for, an AMD card, GDFG's frame generation ([`generator_ok`]), not turned off in the menu
/// and not by the memory guard. One atomic load while it is off (every switch off: the first one).
/// `memory::allowed()` can turn it off later (auto-off): `on()` then returns false from the next frame.
pub(crate) fn on() -> bool {
    state() == ON && !MENU_OFF.load(Relaxed) && generator_ok() && super::memory::allowed()
}

/// Before a swap chain is made (`Host::presenter`): what decides Mud-Vision's chain shape is decided first, so
/// the chain is made as it will run. The memory level (Reduced: 4 back buffers; Off: no waitable chain at all)
/// and the thin-list check (`OffReason::NotThin`). Nothing unless the master was asked for on an AMD card.
pub(crate) fn before_chain() {
    if state() != ON {
        return;
    }
    super::memory::decide_at_first_frame();
    if !crate::list::thin_on() {
        turn_off(OffReason::NotThin);
    }
}

/// Why Mud-Vision is off although asked ([`OffReason::None`]: on, or not asked). For 1002 `mudvision_state`.
pub(crate) fn off_reason() -> OffReason {
    let decided = match state() {
        ON => Ok(()),
        _ => Err(reason_from(OFF_REASON.load(Relaxed))),
    };
    live_reason(decided, MENU_OFF.load(Relaxed), !generator_ok(), super::memory::allowed())
}

/// Turns Mud-Vision off for the rest of the run, with the reason: a part that finds it cannot run (no thin
/// lists, no present queue, the passes failed to build, the swap chain refused). The first reason is kept;
/// `on()` is false from the next call.
pub(crate) fn turn_off(reason: OffReason) {
    if state() != ON {
        return;
    }
    if STATE.compare_exchange(ON, OFF_STATE, Relaxed, Relaxed).is_ok() {
        OFF_REASON.store(reason as u16, Relaxed);
        tracing::warn!(?reason, "Mud-Vision turned off for the rest of the run");
    }
}

/// Mud-Vision asked for (the master set on an AMD card, XeSS FG not asked, not turned off), whatever the run's
/// gates say now (generator, memory, menu). For what is decided once at start-up.
pub(crate) fn asked() -> bool {
    state() == ON
}

/// Any measuring switch is on (STAMPS, PROBE, CAMLEAD), with or without the master.
pub(crate) fn measuring() -> bool {
    let c = config();
    c.stamps || super::probe::effective(c) != ProbeOn::Off || c.camlead
}

/// What the phase words need: `asked()` or any measuring switch ([`measuring`]: STAMPS, PROBE, CAMLEAD).
/// Called by `cardzones::phased()` / `phases_named()`, and the stamps' own gate (`stamps::active`).
/// (Not `on()`: the render-phase detour is installed at start-up, before any generator runs or the memory level
/// is decided. With every switch off this is false, so the off path is unchanged.)
pub(crate) fn wants_phases() -> bool {
    // (CAMLEAD's lead needs the stamps' End mark, so it takes the phase words too. PROBE needs the
    // phase spans for its G-buffer end (`host::mudvision_gbuffer_end`) and the stamps' GbufEnd marks for its
    // pairing (`stamps::take_gbuf_ends`), so PROBE alone brings both.)
    measuring() || asked()
}

/// Slides for a menu count (pure): SLIDES fixed, else the count less one (2x → 1 ... 5x → 4), else 1.
fn cap_for(slides: Slides, menu_count: u32) -> u8 {
    match slides {
        Slides::Fixed(n) => n.clamp(1, 4),
        Slides::Auto if menu_count >= 2 => (menu_count - 1).min(4) as u8,
        Slides::Auto => 1,
    }
}

/// Slide cap from the menu's count (`dlssfg::asked()`; 2x → 1 ... 5x → 4), overridden by SLIDES.
/// The memory guard's level then limits it (`memory::slides_for`: Reduced ≤ 2, Off 0).
pub(crate) fn slide_cap(menu_count: u32) -> u8 {
    super::memory::slides_for(super::memory::current(), cap_for(config().slides, menu_count))
}

/// The menu's "Mud-Vision" choice. Before the switches are read: sets
/// `CMAC_AMD_MUDVISION=1` in the process environment (`false` removes it). After: `false` turns Mud-Vision off
/// for now (GDFG runs as without it); `true` turns it back on only if it was asked at the start (the swap chain
/// was made for it then), else it starts with the next run.
// (cmac-hle's F1 row reaches it through `crate::ask_mud_vision`.)
pub(crate) fn ask(on: bool) {
    if CONFIG.get().is_none() {
        // SAFETY: the menu's choice is applied while the settings are read, before the switches are and before
        // the render threads start; nothing else reads this variable.
        unsafe {
            if on {
                std::env::set_var(MASTER, "1");
            } else {
                std::env::remove_var(MASTER);
            }
        }
        return;
    }
    MENU_OFF.store(!on, Relaxed);
    if on && !asked() {
        tracing::info!("Mud-Vision chosen in the menu: it starts with the next run");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn cfg(pairs: &[(&str, &str)], amd: bool) -> Config {
        let map: HashMap<String, String> = pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        config_for(|n| map.get(n).cloned(), amd)
    }

    fn same(a: &Config, b: &Config) -> bool {
        format!("{a:?}") == format!("{b:?}")
    }

    #[test]
    fn nothing_set_is_all_off() {
        assert!(same(&cfg(&[], true), &OFF));
        assert!(same(&cfg(&[], false), &OFF));
    }

    #[test]
    fn defaults_under_the_master() {
        let c = cfg(&[(MASTER, "1")], true);
        assert!(c.master && c.waitable && c.cut && c.late);
        assert!(!c.stamps && !c.camlead && c.probe == ProbeOn::Off);
        assert_eq!((c.queue, c.latency, c.buffers, c.grid), (SlideQueue::Present, 16, 12, Grid::Card));
        assert_eq!((c.frac, c.antilag, c.slides, c.slide1, c.sim), (Frac::Record, AntiLag::Plain, Slides::Auto, Slide1::Gap, SimSource::Tick));
        assert_eq!(c.jump_m, 8.0);
        assert!(!c.shadow && !c.shadow_mask && !c.reflect && !c.fill && !c.input_cam);
        assert_eq!((c.lowmem, c.capture), (LowMem::Auto, 0));
        assert!(c.ring);
    }

    #[test]
    fn off_on_another_card_whatever_is_set() {
        let all: Vec<(&str, &str)> = vec![
            (MASTER, "1"),
            (STAMPS, "1"),
            (PROBE, "compute"),
            (CAMLEAD, "1"),
            (QUEUE, "compute"),
            (LATENCY, "3"),
            (SHADOW, "1"),
            (FILL, "1"),
            (CAPTURE, "5"),
        ];
        assert!(same(&cfg(&all, false), &OFF));
        assert_eq!(decide(&cfg(&all, false), true, false, false), Err(OffReason::NotAmd));
        assert_eq!(decide(&cfg(&[], false), false, false, false), Err(OffReason::None));
    }

    #[test]
    fn edges_words_and_their_defaults() {
        assert_eq!(cfg(&[(MASTER, "1")], true).edges, Edges::ALL, "all under the master");
        assert_eq!(cfg(&[(EDGES, "all")], true).edges, Edges::NONE, "nothing without the master");
        assert_eq!(cfg(&[(MASTER, "1"), (EDGES, "all")], false).edges, Edges::NONE, "nothing on another card");
        assert_eq!(cfg(&[(MASTER, "1"), (EDGES, "off")], true).edges, Edges::NONE);
        assert!(!Edges::NONE.any() && Edges::ALL.any());
        assert_eq!(cfg(&[(MASTER, "1"), (EDGES, "holes")], true).edges, Edges { holes: true, ..Edges::NONE });
        assert_eq!(cfg(&[(MASTER, "1"), (EDGES, "dilate")], true).edges, Edges { dilate: true, ..Edges::NONE });
        assert_eq!(cfg(&[(MASTER, "1"), (EDGES, "reveal")], true).edges, Edges { reveal: true, ..Edges::NONE });
        assert_eq!(cfg(&[(MASTER, "1"), (EDGES, "typo")], true).edges, Edges::ALL, "a typo keeps the default");
    }

    #[test]
    fn shadow_follow_is_on_under_the_master_only() {
        assert!(cfg(&[(MASTER, "1")], true).shadow_follow, "on under the master");
        assert!(!cfg(&[(MASTER, "1"), (SHADOW_FOLLOW, "0")], true).shadow_follow);
        assert!(!cfg(&[(SHADOW_FOLLOW, "1")], true).shadow_follow, "nothing without the master");
        assert!(!cfg(&[(MASTER, "1"), (SHADOW_FOLLOW, "1")], false).shadow_follow, "nothing on another card");
        assert!(!cfg(&[(MASTER, "1"), (EDGES, "off")], true).shadow_follow, "EDGES=off: the plain gap frame");
        assert!(cfg(&[(MASTER, "1"), (EDGES, "reveal")], true).shadow_follow, "with an edge part");
    }

    #[test]
    fn back_is_on_under_the_master_only() {
        assert!(cfg(&[(MASTER, "1")], true).back, "on under the master");
        assert!(cfg(&[(MASTER, "1"), (EDGES, "off")], true).back, "slide 2 reads it with the edges off too");
        assert!(!cfg(&[(MASTER, "1"), (BACK, "0")], true).back);
        assert!(!cfg(&[(BACK, "1")], true).back, "nothing without the master");
        assert!(!cfg(&[(MASTER, "1"), (BACK, "1")], false).back, "nothing on another card");
    }

    #[test]
    fn catchup_is_on_under_the_master_only() {
        assert!(cfg(&[(MASTER, "1")], true).catchup, "on under the master");
        assert!(cfg(&[(MASTER, "1"), (GRID, "cpu")], true).catchup, "either grid");
        assert!(!cfg(&[(MASTER, "1"), (CATCHUP, "0")], true).catchup);
        assert!(!cfg(&[(CATCHUP, "1")], true).catchup, "nothing without the master");
        assert!(!cfg(&[(MASTER, "1"), (CATCHUP, "1")], false).catchup, "nothing on another card");
    }

    #[test]
    fn tiles_is_on_under_the_master_only() {
        assert!(cfg(&[(MASTER, "1")], true).tiles, "on under the master");
        assert!(cfg(&[(MASTER, "1"), (EDGES, "off")], true).tiles, "slide 2's own: with the edges off too");
        assert!(!cfg(&[(MASTER, "1"), (TILES, "0")], true).tiles);
        assert!(!cfg(&[(MASTER, "1"), (TILES, "off")], true).tiles);
        assert!(cfg(&[(MASTER, "1"), (TILES, "typo")], true).tiles, "a typo keeps the default");
        assert!(!cfg(&[(TILES, "1")], true).tiles, "nothing without the master");
        assert!(!cfg(&[(MASTER, "1"), (TILES, "1")], false).tiles, "nothing on another card");
    }

    #[test]
    fn cuts_and_edge_motion_are_on_under_the_master_only() {
        let c = cfg(&[(MASTER, "1")], true);
        assert!(c.cuts && c.edge_motion, "on under the master");
        let c = cfg(&[(MASTER, "1"), (CUTS, "0"), (EDGEMOTION, "off")], true);
        assert!(!c.cuts && !c.edge_motion);
        let c = cfg(&[(CUTS, "1"), (EDGEMOTION, "1")], true);
        assert!(!c.cuts && !c.edge_motion, "nothing without the master");
        let c = cfg(&[(MASTER, "1"), (CUTS, "1"), (EDGEMOTION, "1")], false);
        assert!(!c.cuts && !c.edge_motion, "nothing on another card");
        assert!(cfg(&[(MASTER, "1"), (CUTS, "typo")], true).cuts, "a typo keeps the default");
    }

    #[test]
    fn backfill_and_shadow_hold_are_on_under_the_master_only() {
        let c = cfg(&[(MASTER, "1")], true);
        assert!(c.backfill && c.shadow_hold, "on under the master");
        let c = cfg(&[(MASTER, "1"), (BACKFILL, "0"), (SHADOWHOLD, "off")], true);
        assert!(!c.backfill && !c.shadow_hold);
        assert!(!cfg(&[(MASTER, "1"), (SHADOW_FOLLOW, "0")], true).shadow_hold, "only with the follow field");
        let c = cfg(&[(BACKFILL, "1"), (SHADOWHOLD, "1")], true);
        assert!(!c.backfill && !c.shadow_hold, "nothing without the master");
        let c = cfg(&[(MASTER, "1"), (BACKFILL, "1"), (SHADOWHOLD, "1")], false);
        assert!(!c.backfill && !c.shadow_hold, "nothing on another card");
    }

    #[test]
    fn shadow_flow_and_ground_are_on_under_the_master_only_and_fill_by_name() {
        let c = cfg(&[(MASTER, "1")], true);
        assert!(c.shadow_flow && c.shadow_ground, "on under the master");
        assert!(!c.shadow_fill, "the fill only by name");
        let all = [(SHADOWFLOW, "1"), (SHADOWFILL, "1"), (SHADOWGROUND, "1")];
        let on = |c: Config| [c.shadow_flow, c.shadow_fill, c.shadow_ground];
        let with = |first: &[(&'static str, &'static str)], amd: bool| on(cfg(&[first, &all[..]].concat(), amd));
        assert_eq!(with(&[(MASTER, "1")], true), [true; 3]);
        assert_eq!(on(cfg(&[(MASTER, "1"), (SHADOWFLOW, "0"), (SHADOWGROUND, "off")], true)), [false; 3]);
        assert_eq!(with(&[(MASTER, "1"), (SHADOW_FOLLOW, "0")], true), [false; 3], "only with the follow field");
        assert_eq!(with(&[], true), [false; 3], "nothing without the master");
        assert_eq!(with(&[(MASTER, "1")], false), [false; 3], "nothing on another card");
    }

    #[test]
    fn ringback_is_on_under_the_master_only_and_apart_from_the_picture_ring() {
        let c = cfg(&[(MASTER, "1")], true);
        assert!(c.ring_back, "on under the master");
        assert!(!cfg(&[(MASTER, "1"), (RINGBACK, "0")], true).ring_back);
        assert!(cfg(&[(MASTER, "1"), (RING, "0")], true).ring_back, "the card grid's ring is another switch");
        assert!(!cfg(&[(RINGBACK, "1")], true).ring_back, "nothing without the master");
        assert!(!cfg(&[(MASTER, "1"), (RINGBACK, "1")], false).ring_back, "nothing on another card");
        assert_ne!(RINGBACK, RING);
    }

    #[test]
    fn underpart_is_on_under_the_master_only() {
        assert!(cfg(&[(MASTER, "1")], true).under_part, "on under the master");
        assert!(!cfg(&[(MASTER, "1"), (UNDERPART, "0")], true).under_part);
        assert!(!cfg(&[(UNDERPART, "1")], true).under_part, "nothing without the master");
        assert!(!cfg(&[(MASTER, "1"), (UNDERPART, "1")], false).under_part, "nothing on another card");
    }

    #[test]
    fn bumper_is_on_under_the_master_only() {
        assert!(cfg(&[(MASTER, "1")], true).bumper, "on under the master");
        assert!(!cfg(&[(MASTER, "1"), (BUMPER, "0")], true).bumper);
        assert!(!cfg(&[(MASTER, "1"), (BACKFILL, "0")], true).bumper, "nothing without BACKFILL");
        assert!(!cfg(&[(MASTER, "1"), (SHADOW_FOLLOW, "0")], true).bumper, "nothing without the follow field");
        assert!(!cfg(&[(BUMPER, "1")], true).bumper, "nothing without the master");
        assert!(!cfg(&[(MASTER, "1"), (BUMPER, "1")], false).bumper, "nothing on another card");
    }

    #[test]
    fn grid_words_and_its_defaults() {
        let cpu = cfg(&[(MASTER, "1"), (GRID, "cpu")], true);
        assert_eq!((cpu.grid, cpu.latency, cpu.buffers), (Grid::Cpu, 8, 6));
        let set = cfg(&[(MASTER, "1"), (GRID, "card"), (BUFFERS, "8"), (LATENCY, "10")], true);
        assert_eq!((set.grid, set.latency, set.buffers), (Grid::Card, 10, 8));
        assert_eq!(cfg(&[(MASTER, "1"), (GRID, "x")], true).grid, Grid::Card);
        // (Without the master: the processor's grid and the plain defaults, whatever is set.)
        let off = cfg(&[(GRID, "card")], true);
        assert_eq!((off.grid, off.latency, off.buffers), (Grid::Cpu, 8, 6));
        // The ring: on with the card grid, off with RING=0, never on the processor's grid or without the master.
        assert!(!cfg(&[(MASTER, "1"), (RING, "0")], true).ring);
        assert!(!cpu.ring && !off.ring && !cfg(&[(RING, "1")], true).ring);
        assert!(cfg(&[(MASTER, "1"), (RING, "1")], true).ring);
    }

    #[test]
    fn master_words() {
        for w in ["1", "on", "TRUE", " yes ", "\"1\""] {
            assert!(cfg(&[(MASTER, w)], true).master, "{w}");
        }
        for w in ["0", "off", "false", "no", "", "  ", "maybe"] {
            assert!(!cfg(&[(MASTER, w)], true).master, "{w}");
        }
    }

    #[test]
    fn under_the_master_only() {
        let set = [(WAITABLE, "1"), (CUT, "1"), (LATE, "1"), (SHADOW, "1"), (SHADOW_MASK, "1"), (REFLECT, "1"), (FILL, "1"), (INPUT_CAM, "1"), (CAPTURE, "9")];
        let c = cfg(&set, true);
        assert!(!c.waitable && !c.cut && !c.late && !c.shadow && !c.shadow_mask && !c.reflect && !c.fill && !c.input_cam);
        assert_eq!(c.capture, 0);
        let mut with = set.to_vec();
        with.push((MASTER, "1"));
        let c = cfg(&with, true);
        assert!(c.waitable && c.cut && c.late && c.shadow && c.shadow_mask && c.reflect && c.fill && c.input_cam);
        assert_eq!(c.capture, 9);
        let c = cfg(&[(MASTER, "1"), (WAITABLE, "0"), (CUT, "off"), (LATE, "no")], true);
        assert!(!c.waitable && !c.cut && !c.late);
        // A typo keeps the default.
        assert!(cfg(&[(MASTER, "1"), (WAITABLE, "yep")], true).waitable);
        assert!(!cfg(&[(MASTER, "1"), (SHADOW, "yep")], true).shadow);
    }

    #[test]
    fn measuring_switches_without_the_master() {
        let c = cfg(&[(STAMPS, "1"), (PROBE, "present"), (CAMLEAD, "on")], true);
        assert!(!c.master && c.stamps && c.camlead);
        assert_eq!(c.probe, ProbeOn::Present);
        assert_eq!(cfg(&[(PROBE, "Compute")], true).probe, ProbeOn::Compute);
        assert_eq!(cfg(&[(PROBE, "off")], true).probe, ProbeOn::Off);
        assert_eq!(cfg(&[(PROBE, "bogus")], true).probe, ProbeOn::Off);
    }

    #[test]
    fn word_values() {
        assert_eq!(cfg(&[(QUEUE, "compute")], true).queue, SlideQueue::Compute);
        assert_eq!(cfg(&[(QUEUE, "GRAPHICS")], true).queue, SlideQueue::Graphics);
        assert_eq!(cfg(&[(QUEUE, "x")], true).queue, SlideQueue::Present);
        assert_eq!(cfg(&[(FRAC, "fence")], true).frac, Frac::Fence);
        assert_eq!(cfg(&[(FRAC, "x")], true).frac, Frac::Record);
        assert_eq!(cfg(&[(ANTILAG, "marks")], true).antilag, AntiLag::Marks);
        assert_eq!(cfg(&[(SLIDE1, "camera")], true).slide1, Slide1::Camera);
        assert_eq!(cfg(&[(SLIDE1, "even")], true).slide1, Slide1::Even);
        assert_eq!(cfg(&[(SLIDE1, "x")], true).slide1, Slide1::Gap);
        assert_eq!(cfg(&[(SIMSTEP, "hook")], true).sim, SimSource::Hook);
        assert_eq!(cfg(&[(LOWMEM, "1")], true).lowmem, LowMem::On);
        assert_eq!(cfg(&[(LOWMEM, "0")], true).lowmem, LowMem::Off);
        assert_eq!(cfg(&[(LOWMEM, "auto")], true).lowmem, LowMem::Auto);
        assert_eq!(cfg(&[(LOWMEM, "x")], true).lowmem, LowMem::Auto);
    }

    #[test]
    fn number_values() {
        assert_eq!(cfg(&[(LATENCY, "1")], true).latency, 1);
        assert_eq!(cfg(&[(LATENCY, "16")], true).latency, 16);
        assert_eq!(cfg(&[(LATENCY, "0")], true).latency, 8);
        assert_eq!(cfg(&[(LATENCY, "17")], true).latency, 8);
        assert_eq!(cfg(&[(BUFFERS, "2")], true).buffers, 2);
        assert_eq!(cfg(&[(BUFFERS, "1")], true).buffers, 6);
        assert_eq!(cfg(&[(BUFFERS, "abc")], true).buffers, 6);
        assert_eq!(cfg(&[(JUMP, "12.5")], true).jump_m, 12.5);
        assert_eq!(cfg(&[(JUMP, "-1")], true).jump_m, 8.0);
        assert_eq!(cfg(&[(JUMP, "nan")], true).jump_m, 8.0);
        assert_eq!(cfg(&[(MASTER, "1"), (CAPTURE, "120")], true).capture, 120);
        assert_eq!(cfg(&[(MASTER, "1"), (CAPTURE, "x")], true).capture, 0);
    }

    #[test]
    fn slides_and_cap() {
        assert_eq!(cfg(&[(SLIDES, "auto")], true).slides, Slides::Auto);
        assert_eq!(cfg(&[(SLIDES, "3")], true).slides, Slides::Fixed(3));
        assert_eq!(cfg(&[(SLIDES, "0")], true).slides, Slides::Auto);
        assert_eq!(cfg(&[(SLIDES, "5")], true).slides, Slides::Auto);
        assert_eq!([0, 1, 2, 3, 4, 5, 9].map(|n| cap_for(Slides::Auto, n)), [1, 1, 1, 2, 3, 4, 4]);
        assert_eq!(cap_for(Slides::Fixed(2), 5), 2);
        assert_eq!(cap_for(Slides::Fixed(4), 2), 4);
    }

    #[test]
    fn decision_and_reasons() {
        let on = cfg(&[(MASTER, "1")], true);
        assert_eq!(decide(&on, true, true, false), Ok(()));
        assert_eq!(decide(&on, true, true, true), Err(OffReason::XessFg));
        assert_eq!(decide(&OFF, false, true, false), Err(OffReason::None));
        assert_eq!(live_reason(Ok(()), false, false, true), OffReason::None);
        assert_eq!(live_reason(Ok(()), true, false, true), OffReason::NotGdfg);
        assert_eq!(live_reason(Ok(()), false, true, true), OffReason::NotGdfg);
        assert_eq!(live_reason(Ok(()), false, false, false), OffReason::Memory);
        assert_eq!(live_reason(Err(OffReason::NotThin), false, false, true), OffReason::NotThin);
        for r in 0..=8u16 {
            assert_eq!(reason_from(r) as u16, r);
        }
        assert_eq!(reason_from(99), OffReason::None);
    }

    /// on() needs GDFG's frame generation. Running GDFG on; another generator off; none running:
    /// only while frame generation is asked and can run, and never after another generator was seen.
    #[test]
    fn the_generator_gate() {
        assert!(generator_ok_of(Some(true), SEEN_NONE, false));
        assert!(generator_ok_of(Some(true), SEEN_OTHER, false));
        assert!(!generator_ok_of(Some(false), SEEN_GDFG, true));
        // Before the first decision: as frame generation is asked.
        assert!(generator_ok_of(None, SEEN_NONE, true));
        assert!(!generator_ok_of(None, SEEN_NONE, false), "frame generation off");
        // GDFG ran, then frame generation was turned off in F1: off.
        assert!(!generator_ok_of(None, SEEN_GDFG, false));
        // GDFG ran, its chain being made again (still asked): kept on, the chain keeps its shape.
        assert!(generator_ok_of(None, SEEN_GDFG, true));
        // Another generator ran last: off until GDFG runs again.
        assert!(!generator_ok_of(None, SEEN_OTHER, true));
    }

    /// PROBE alone (no master, no STAMPS) brings the phase words and the stamps.
    #[test]
    fn probe_alone_is_measuring() {
        let c = cfg(&[(PROBE, "compute")], true);
        assert!(!c.master && !c.stamps && c.probe == ProbeOn::Compute);
        assert!(c.stamps || c.probe != ProbeOn::Off || c.camlead, "what `measuring` and `wants_phases` read");
        // (The process's own switches: nothing set, nothing wanted.)
        if !config().master && config().probe == ProbeOn::Off && !config().stamps && !config().camlead {
            assert!(!wants_phases() && !measuring());
        }
    }

    #[test]
    fn meta_value_words() {
        assert!(value_on("1") && value_on("compute") && value_on("12.5"));
        assert!(!value_on("0") && !value_on(" OFF ") && !value_on("") && !value_on("no"));
    }
}
