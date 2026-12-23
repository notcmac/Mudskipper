//! DLSS Ray Reconstruction (`NVSDK_NGX_Feature_SuperSamplingDenoising = 13`) in place of
//! DLSS Super Resolution when `CMAC_RR=1` or `settings.ini` enables `ray_reconstruction`.
//!
//! Ported from vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later, `crates/larp-gpu/src/rr.rs`
//! and `rr/`) on 2026-12-19, the owner: "Ray reconstruction should already be in there
//! because that was an optional add-on". Off by default, as there. It needs NVIDIA's
//! `nvngx_dlssd.dll` (Ready Check's "DLSS Ray Reconstruction" component, named to the
//! engine as `CMAC_RR_PATH`), DLSS as the upscaler and the title's ray tracing.
//!
//! The camera and the specular hit distance come from two of the title's compute passes
//! ([`Roles`], `draw.rs` `observe_rr_dispatch`), ported on 2026-12-22 from vodka `2c10381`
//! (skuza-oss/vodka, GPL-3.0-or-later, `crates/larp-gpu/src/draw.rs` and `indirect.rs`):
//! the constants of one hold the view, the table of the other names the hit distance
//! texture. On a frame they miss the specular albedo is integrated at a fixed N.V
//! ([`convert::NOV`]) and DLSS gets no hit distance, as in vodka. With them came vodka's
//! later Ray Reconstruction fixes: bindings kept across a present on a camera cut
//! (`5f2120c`, [`gbuffer::camera_cut`]), the title's transparency mask joined to the bias
//! mask (`2d46a58`, `72a165b`), the conversion thread's stack (`6e0cddb`) and preset E on
//! drivers before 580 (`07f9db8`, `fed3bf9`, [`preset`]).
//!
//! What the guides say of wet and reflecting surfaces was corrected on 2026-12-22, for the
//! shimmer there: the water's own surface ([`water`], from vodka v0.9.0), the reflections' hit
//! distance copied where it is whole and decoded ([`hit`] and `convert.rs`), and the bias mask's
//! guard (both from larp-more-better v0.8.1); each file names its source. [`report`] says once a
//! minute what the guides had, [`ReflectionTest`] gives one of them as it was before.
//!
//! Converts the title's G-buffer targets into linear diffuse albedo (`RGBA16F`),
//! integrated specular albedo (`RGBA16F`, `EnvBRDFApprox2`), and world-space normals + linear
//! roughness (`RGBA16F`, decoded from 24-bit octahedral normals and `1 - gloss`). Falls back to
//! DLSS Super Resolution transparently on any frame whose G-buffer or HDR input is absent.

mod convert;
pub(crate) mod gbuffer;
pub(crate) mod hit;
mod report;
pub(crate) mod water;
pub(crate) mod wet;

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering::*};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use crate::host::HostList;

pub const BUILT_IN: &str = "pass:29/28/28/28/34/28,albedo:0,specular:2f0sq,normals:1oct24,roughness:1gloss";

const FFX_HDR: u32 = 1 << 0;
const GIVE_UP_AFTER: u64 = 30;

// Tequila 94e3ef8 lets fades reuse guides for up to 600 frames. These
// caches hold title addresses, not resource identities. Allow a tighter
// window but never extend the existing four-frame lifetime.
const MAX_FRESH_FRAMES: u64 = 4;

fn guide_age_limit(value: &str) -> u64 {
    value.trim().parse::<u64>().unwrap_or(MAX_FRESH_FRAMES).clamp(1, MAX_FRESH_FRAMES)
}

fn fresh_frames() -> u64 {
    static LIMIT: OnceLock<u64> = OnceLock::new();
    *LIMIT.get_or_init(|| guide_age_limit(&std::env::var("CMAC_RR_FRESH_FRAMES").unwrap_or_default()))
}

/// Override from `settings.rs`: 0 = unset (use env), 1 = off, 2 = on.
static ASKED_OVERRIDE: AtomicU8 = AtomicU8::new(0);
static GIVEN_UP: AtomicBool = AtomicBool::new(false);
/// [`GIVEN_UP`] was set at some time in this run, which turning Ray Reconstruction off and on does not forget.
static GAVE_UP_ONCE: AtomicBool = AtomicBool::new(false);
static FAILED_IN_A_ROW: AtomicU64 = AtomicU64::new(0);
static USED: AtomicU64 = AtomicU64::new(0);
static FELL_BACK: AtomicU64 = AtomicU64::new(0);
static LAST_TAKEN: AtomicU8 = AtomicU8::new(0);
// Only the dispatch that saw a stale G-buffer may use the menu pass.
// A different recording thread may be gathering its own guides.
// (vodka v0.9.0, skuza-oss/vodka, commit e71f45a, `rr.rs` `STALE_GAP`, `plain_for`, `menu_frame`,
// GPL-3.0-or-later; there since 167cc7d. 2026-12-22.)
thread_local! {
    static STALE_GAP: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}
/// The oldest G-buffer, in frames, whose frame the plain pass still draws: a menu left open longer is Super
/// Resolution's.
const PLAIN_GAP_MOST: u64 = 3600;

fn plain_for(on: bool, last_taken: u8, stale_gap: Option<u64>) -> bool {
    on && last_taken == 2 && stale_gap.is_some_and(|gap| gap <= PLAIN_GAP_MOST)
}

/// `CMAC_RR_MENU_PLAIN` (on unless `0`): a frame without the world's G-buffer, while no Super Resolution feature
/// is held, is drawn by the plain upscale (`crate::sharpen::plain_upscale`) and no feature is made for it.
pub(crate) fn menu_plain_asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_RR_MENU_PLAIN", "bilinear upscale during short RR menu gaps")
}

/// Whether the dispatch this thread just gathered for is such a frame: its G-buffer was bound, but too long ago,
/// and Ray Reconstruction drew the last frame that was upscaled.
pub(crate) fn menu_frame() -> bool {
    let Some(gap) = STALE_GAP.get() else { return false };
    ready() && plain_for(menu_plain_asked(), LAST_TAKEN.load(Relaxed), Some(gap))
}
static SWITCHES: AtomicU64 = AtomicU64::new(0);
static HIT: Mutex<Option<(Noted, u64)>> = Mutex::new(None);
static VIEW: Mutex<Option<(View, u64)>> = Mutex::new(None);

/// A texture of the title's to be read later in the frame: its address, and the host copy it had
/// when noted, since the address of one released can be another's by then. From vodka v0.9.0
/// (skuza-oss/vodka, GPL-3.0-or-later, a7faaf5 `rr.rs` `Noted`), 2026-12-22.
#[derive(Clone)]
struct Noted {
    resource: usize,
    copy: std::sync::Weak<crate::resource::HostTexture>,
}

impl Noted {
    fn of(resource: usize) -> Option<Noted> {
        let held = crate::resource::held_texture(resource)?;
        let copy = std::sync::Arc::downgrade(&crate::resource::host_copy_made(held.get())?);
        Some(Noted { resource, copy })
    }

    /// Its host copy, held for `list`, if it is still the same texture and `list` has not left it
    /// in a layout no shader reads. What submitted lists say of the layout is no reason to do
    /// without it: those recorded but not submitted yet are not seen here.
    fn texture(&self, list: &HostList, name: &str, held: &mut Vec<crate::resource::Held>) -> Result<ID3D12Resource, String> {
        let texture = prepared_texture(list, self.resource, name, held, [1, 1])?;
        let copy = self.copy.upgrade().filter(|copy| copy.texture == texture).ok_or_else(|| format!("{name}: another texture now"))?;
        let layout = list.layout_of_now(&copy, 0);
        let readable = |layout| crate::barriers::holds(layout, crate::barriers::ACCESS_SHADER_RESOURCE);
        // One of the layer's own rests: its use above recorded what makes it readable.
        if copy.rest().is_some() || layout == copy.layout_of(0) || layout.is_some_and(readable) {
            Ok(texture)
        } else {
            Err(format!("{name}: in layout {layout:?}, not one to read"))
        }
    }
}

fn env_flag(name: &str) -> Option<bool> {
    let v = std::env::var(name).ok()?;
    let t = v.trim();
    if t.eq_ignore_ascii_case("1") || t.eq_ignore_ascii_case("on") || t.eq_ignore_ascii_case("true") {
        Some(true)
    } else if t.eq_ignore_ascii_case("0") || t.eq_ignore_ascii_case("off") || t.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

pub fn ask(on: Option<bool>) {
    // Nothing but Ray Reconstruction cleans the raw reflections of Beer RR, so with it off the title gets its own back
    // (larp-more-better v0.8.1 `dlss.rs` `ask_upscaler`, GPL-3.0-or-later, asks for a restart instead; 2026-12-22).
    if !on.unwrap_or_else(|| env_flag("CMAC_RR").unwrap_or(false)) {
        crate::dlss::raw_give_back("Ray Reconstruction was turned off");
    }
    let code = match on {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    };
    let was = asked();
    ASKED_OVERRIDE.store(code, Relaxed);
    // Said with its time, which the settings' own line has not: turned off,
    // the DLSS feature and the guide textures are let go at the next
    // upscaling, and turned on they are made again, a frame of some 80 ms
    // (2026-12-22, read in a log as a feature made again for no reason).
    if asked() != was {
        tracing::info!(on = asked(), "Ray Reconstruction: turned {} by the settings", if asked() { "on" } else { "off" });
    }
    // Turned on again (F1): try the driver afresh after an earlier give-up.
    if asked() && !was {
        FAILED_IN_A_ROW.store(0, Relaxed);
        GIVEN_UP.store(false, Relaxed);
    }
    if !asked() {
        release_guides();
    }
}

pub fn asked() -> bool {
    match ASKED_OVERRIDE.load(Relaxed) {
        1 => false,
        2 => true,
        _ => {
            static ENV: OnceLock<bool> = OnceLock::new();
            *ENV.get_or_init(|| env_flag("CMAC_RR").unwrap_or(false))
        }
    }
}

/// Whether the driver's refusals ended Ray Reconstruction at some time in this run (`dlss::rr_broken`).
pub(crate) fn gave_up_once() -> bool {
    GAVE_UP_ONCE.load(Relaxed)
}

pub(crate) fn ready() -> bool {
    asked() && crate::dlss::rr_available() && !GIVEN_UP.load(Relaxed)
}

pub fn status() -> String {
    if !crate::dlss::rr_available() {
        return "Unavailable: install DLSS Ray Reconstruction in Ready Check (nvngx_dlssd.dll), on a GeForce RTX card.".to_owned();
    }
    if GIVEN_UP.load(Relaxed) {
        return "Fell back to DLSS Super Resolution after driver refusals.".to_owned();
    }
    if !asked() {
        return "Off: DLSS Super Resolution.".to_owned();
    }
    if !crate::dlss::dlss_upscaling() {
        return "On, but unused: it needs DLSS as the upscaler.".to_owned();
    }
    let used = USED.load(Relaxed);
    let fell = FELL_BACK.load(Relaxed);
    if used > 0 {
        format!("Active ({used} upscalings, {fell} SR fallbacks).")
    } else {
        "On: waiting for ray-traced frames upscaled by DLSS.".to_owned()
    }
}

const PRESET_E: u32 = 5;
const PRESET_F: u32 = 6;
/// The first NVIDIA driver (580.00) whose Ray Reconstruction has preset F.
const PRESET_F_MIN_DRIVER: u32 = 58000;

/// The preset the feature is made with: `CMAC_RR_PRESET`, F unless it names
/// another. From vodka `07f9db8` (skuza-oss/vodka, GPL-3.0-or-later; adapted
/// there from larp-more-better v0.8.0 `b72e757d06`, GPL-3.0-or-later) and
/// `fed3bf9`: on Windows a known driver before 580.00 gets preset E in place
/// of F, which it does not have. Asked once, when the first feature is made.
pub(crate) fn preset() -> u32 {
    static PRESET: OnceLock<u32> = OnceLock::new();
    *PRESET.get_or_init(|| {
        let raw = std::env::var("CMAC_RR_PRESET").unwrap_or_default();
        // (vodka asks its vendor policy; here Wine alone has no NVAPI version to trust.)
        let (preset, fallback) = preset_for(&raw, crate::host::on_wine(), crate::dlss::driver_version);
        if let Some(version) = fallback {
            tracing::warn!(
                "DLSS RR: NVIDIA driver {}.{:02} is below 580.00, using preset E instead of F",
                version / 100,
                version % 100
            );
        }
        preset
    })
}

/// The preset for `raw`, and the driver version that made it E in place of F.
fn preset_for(raw: &str, wine: bool, driver: impl FnOnce() -> Option<u32>) -> (u32, Option<u32>) {
    let trimmed = raw.trim().to_ascii_lowercase();
    let requested = match trimmed.as_str() {
        "default" => return (0, None),
        "a" => 1,
        "b" => 2,
        "c" => 3,
        "d" => 4,
        "e" => PRESET_E,
        "f" | "" => PRESET_F,
        "g" => 7,
        "j" => 10,
        "k" => 11,
        "l" => 12,
        "m" => 13,
        _ => PRESET_F,
    };
    if requested != PRESET_F {
        return (requested, None);
    }
    match (!wine).then(driver).flatten() {
        None | Some(0) => (PRESET_F, None),
        Some(version) if version < PRESET_F_MIN_DRIVER => (PRESET_E, Some(version)),
        Some(_) => (PRESET_F, None),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Roughness {
    Packed,
    Slot(usize),
    Gloss(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Normals {
    Plain,
    Oct24,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Specular {
    Albedo,
    F0,
    F0Squared,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Map {
    pub pass: Vec<u32>,
    pub albedo: usize,
    pub specular: usize,
    pub specular_kind: Specular,
    pub normals: usize,
    pub normals_kind: Normals,
    pub roughness: Roughness,
    pub specular_motion: Option<usize>,
}

fn slot_and_suffix(key: &str, value: &str) -> Result<(usize, String), String> {
    let digits = value.chars().take_while(char::is_ascii_digit).count();
    let slot = value[..digits].parse::<usize>().map_err(|_| format!("{key}: `{value}` is not a slot number"))?;
    Ok((slot, value[digits..].trim().to_ascii_lowercase()))
}

impl Map {
    pub(crate) fn parse(spec: &str) -> Result<Map, String> {
        let mut pass = None;
        let (mut albedo, mut specular, mut normals, mut roughness, mut specular_motion) = (None, None, None, None, None);
        for part in spec.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let (key, value) = part.split_once(':').ok_or_else(|| format!("`{part}` is not key:value"))?;
            let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
            let plain = |v: &str| match slot_and_suffix(&key, v)? {
                (n, s) if s.is_empty() => Ok(n),
                (_, s) => Err(format!("{key}: `{s}` after the slot means nothing here")),
            };
            match key.as_str() {
                "pass" => {
                    let formats = value
                        .split('/')
                        .map(|f| match f.trim() {
                            "_" => Ok(0),
                            f => f.parse::<u32>().map_err(|_| format!("pass: `{f}` is not a format number")),
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    pass = Some(formats);
                }
                "albedo" => albedo = Some(plain(value)?),
                "specular" => {
                    let (n, s) = slot_and_suffix(&key, value)?;
                    let kind = match s.as_str() {
                        "" => Specular::Albedo,
                        "f0" => Specular::F0,
                        "f0sq" => Specular::F0Squared,
                        _ => return Err(format!("specular: `{s}` is not f0 or f0sq")),
                    };
                    specular = Some((n, kind));
                }
                "normals" => {
                    let (n, s) = slot_and_suffix(&key, value)?;
                    let kind = match s.as_str() {
                        "" => Normals::Plain,
                        "oct24" => Normals::Oct24,
                        _ => return Err(format!("normals: `{s}` is not oct24")),
                    };
                    normals = Some((n, kind));
                }
                "roughness" => {
                    let (n, s) = slot_and_suffix(&key, value)?;
                    if !matches!(s.as_str(), "" | "a" | "gloss") {
                        return Err(format!("roughness: `{s}` is not a or gloss"));
                    }
                    roughness = Some((n, s));
                }
                "specmv" => specular_motion = Some(plain(value)?),
                _ => return Err(format!("unknown key `{key}`")),
            }
        }
        let missing = |name: &str| format!("no {name}");
        let pass = pass.ok_or_else(|| missing("pass"))?;
        let albedo = albedo.ok_or_else(|| missing("albedo"))?;
        let (specular, specular_kind) = specular.ok_or_else(|| missing("specular"))?;
        let (normals, normals_kind) = normals.ok_or_else(|| missing("normals"))?;
        let (rough_slot, how) = roughness.ok_or_else(|| missing("roughness"))?;
        let red_free = normals_kind == Normals::Oct24;
        let roughness = match (how.as_str(), rough_slot == normals) {
            ("a", true) if red_free => return Err(format!("roughness:{rough_slot}a conflicts with oct24 normals")),
            ("a", true) => Roughness::Packed,
            ("a", false) => return Err(format!("roughness:{rough_slot}a must match normals slot ({normals})")),
            (_, true) if !red_free => return Err(format!("roughness:{rough_slot} collides with plain normals")),
            ("gloss", _) => Roughness::Gloss(rough_slot),
            _ => Roughness::Slot(rough_slot),
        };
        let map = Map { pass, albedo, specular, specular_kind, normals, normals_kind, roughness, specular_motion };
        for (name, slot) in map.slots() {
            match map.pass.get(slot) {
                None => return Err(format!("{name}:{slot}: slot past pass length {}", map.pass.len())),
                Some(0) => return Err(format!("{name}:{slot}: null slot")),
                Some(_) => {}
            }
        }
        Ok(map)
    }

    fn slots(&self) -> impl Iterator<Item = (&'static str, usize)> {
        let roughness = match self.roughness {
            Roughness::Packed => None,
            Roughness::Slot(s) | Roughness::Gloss(s) => Some(("roughness", s)),
        };
        [("albedo", self.albedo), ("specular", self.specular), ("normals", self.normals)]
            .into_iter()
            .chain(roughness)
            .chain(self.specular_motion.map(|s| ("specmv", s)))
    }

    fn roughness_slot(&self) -> usize {
        match self.roughness {
            Roughness::Packed => self.normals,
            Roughness::Slot(s) | Roughness::Gloss(s) => s,
        }
    }

    pub(crate) fn converts(&self) -> bool {
        self.normals_kind != Normals::Plain
            || self.specular_kind != Specular::Albedo
            || matches!(self.roughness, Roughness::Gloss(_))
            || self.roughness_slot() == self.normals && self.roughness != Roughness::Packed
            || self.pass.get(self.albedo).is_some_and(|&f| srgb(f))
    }

    fn plain_normals_refused(&self, format: u32) -> Option<String> {
        (self.normals_kind == Normals::Plain && !matches!(format, 2 | 6 | 10))
            .then(|| format!("format {format} is not RGB16F, RGBA16F or RGBA32F"))
    }
}

fn map() -> Option<Result<&'static Map, &'static str>> {
    static MAP: OnceLock<Option<Result<Map, String>>> = OnceLock::new();
    MAP.get_or_init(|| {
        let raw = std::env::var("CMAC_RR_GBUFFER").ok();
        let spec = raw.as_deref().unwrap_or(BUILT_IN).trim();
        if spec.eq_ignore_ascii_case("none") {
            None
        } else {
            Some(Map::parse(spec))
        }
    })
    .as_ref()
    .map(|r| r.as_ref().map_err(String::as_str))
}

fn srgb(format: u32) -> bool {
    matches!(format, 29 | 72 | 75 | 78 | 91 | 93 | 99)
}

pub(crate) fn typeless(format: u32) -> bool {
    matches!(format, 1 | 5 | 9 | 15 | 19 | 23 | 27 | 33 | 39 | 48 | 53 | 60 | 70 | 73 | 76 | 79 | 82 | 83 | 90 | 92 | 94 | 97)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct View {
    pub world_to_view: [[f32; 4]; 4],
    pub view_to_world: [[f32; 4]; 4],
    pub position: [f32; 3],
    pub scale: [f32; 2],
}

impl View {
    pub(crate) fn of_constants(words: &[u32]) -> Option<View> {
        if words.len() < 51 {
            return None;
        }
        let w = |i: usize| f32::from_bits(words[i]);
        let block = |at: usize| -> [[f32; 4]; 4] { std::array::from_fn(|r| std::array::from_fn(|c| w(at + r * 4 + c))) };
        let (rotation, inverse) = (block(0), block(32));
        let dot = |a: &[f32; 4], b: &[f32; 4]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let rotation_rows = (0..3).all(|i| {
            (0..3).all(|j| (dot(&rotation[i], &rotation[j]) - f32::from(u8::from(i == j))).abs() < 1e-3) && rotation[i][3] == 0.0
        });
        let no_translation = rotation[3] == [0.0, 0.0, 0.0, 1.0] && inverse[3] == [0.0, 0.0, 0.0, 1.0];
        let transposed = (0..3).all(|i| (0..3).all(|j| (rotation[i][j] - inverse[j][i]).abs() < 1e-4));
        let scale = [w(16), w(21)].map(|s| if s.is_finite() && s > 0.0 { s } else { 0.0 });
        if !(rotation_rows && no_translation && transposed) {
            return None;
        }
        let position = [w(48), w(49), w(50)];
        if !position.iter().all(|p| p.is_finite()) {
            return None;
        }
        let mut world_to_view = rotation;
        // Row-vector convention (`v_row * M`): row 3 holds `-pos * R` so `[pos, 1] * WTV == [0, 0, 0, 1]`.
        // Summed in doubles (2026-12-22): kilometres from the world's middle the three products
        // are each rounded to a millimetre or so, another one each frame as the camera turns.
        for j in 0..3 {
            let moved: f64 = (0..3).map(|i| f64::from(position[i]) * f64::from(rotation[i][j])).sum();
            world_to_view[3][j] = -moved as f32;
        }
        world_to_view[3][3] = 1.0;
        Some(View { world_to_view, view_to_world: inverse, position, scale })
    }

    /// The camera of a reflection trace (`crate::rrraw`; 2026-12-22), for
    /// [`gather_raw`]: its rotation is laid out as this pass's is, and its
    /// position is the eye already (`hit::Camera::of_bytes` turns the sign).
    #[allow(dead_code)]
    pub(crate) fn of_trace(camera: &crate::rrraw::hit::Camera) -> View {
        let (rotation, eye) = (camera.world_to_view, camera.position);
        let mut world_to_view = rotation;
        for j in 0..3 {
            world_to_view[3][j] = -(0..3).map(|i| eye[i] * rotation[i][j]).sum::<f32>();
        }
        let scale = [camera.projection[0][0], camera.projection[1][1]].map(|s| if s.is_finite() && s > 0.0 { s } else { 0.0 });
        View { world_to_view, view_to_world: camera.view_to_world, position: eye, scale }
    }
}

/// The title's compute pass whose constants hold the camera: the buffer at
/// its root table 1, 152 dwords in, [`VIEW_WORDS`] words of it.
pub(crate) const VIEW_PASS: &str = "71883e40620a567a";
/// The title's compute pass whose root table 1 names the specular hit
/// distance texture, 56 dwords in.
pub(crate) const HIT_PASS: &str = "63381c3250b287fa";
/// The words `draw.rs` reads of the camera's constants ([`View::of_constants`]
/// uses the first 51).
pub(crate) const VIEW_WORDS: usize = 120;
/// Where [`VIEW_PASS`] has the camera's buffer and [`HIT_PASS`] the hit
/// distance texture: the compute root slot of the table, and the record's
/// place in it in dwords (vodka's `probe_view_words(true, 1, 152, 0, 120)`
/// and `resolve_table_resource(true, 1, 56)`).
pub(crate) const VIEW_AT: (u8, u32) = (1, 152);
pub(crate) const HIT_AT: (u8, u32) = (1, 56);

/// The title's compute passes that prepare the water's reflection rays (without and with
/// screen-space reflections), and where their root table 1 has the water's surface and depth, in
/// dwords (vodka v0.9.0 `rr_water_bound`, GPL-3.0-or-later).
pub(crate) const WATER_PASSES: [&str; 2] = ["049459e0c78e0d50", "11276d0c8bbe180a"];
pub(crate) const WATER_SURFACE_AT: (u8, u32) = (1, 72);
pub(crate) const WATER_DEPTH_AT: (u8, u32) = (1, 24);

/// Which of these passes a compute pipeline is, found once when it is made
/// so a dispatch asks three flags and no hash. From vodka `2c10381`
/// (skuza-oss/vodka, GPL-3.0-or-later), `indirect.rs` `PipelineFlags`
/// (`rr_view`, `rr_hit_distance`; `rr_water` from its v0.9.0); 2026-12-22.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Roles {
    /// Its constants hold the camera ([`note_view`]), and its table names the
    /// filtered hit distance ([`hit::snapshot`]).
    pub view: bool,
    /// Its table names the hit distance texture ([`note_hit_distance`]).
    pub hit_distance: bool,
    /// It reads the water's surface and depth ([`water::keep`]).
    pub water: bool,
    /// It lays the film of water over wet surfaces ([`wet::snapshot`]).
    pub wet: bool,
}

impl Roles {
    /// The roles of a pipeline whose stages' shaders have these hashes.
    pub(crate) fn of<'a>(hashes: impl IntoIterator<Item = &'a str>) -> Roles {
        let mut roles = Roles::default();
        for hash in hashes {
            roles.view |= hash == VIEW_PASS;
            roles.hit_distance |= hash == HIT_PASS;
            roles.water |= WATER_PASSES.contains(&hash);
            roles.wet |= hash == wet::PASS;
        }
        roles
    }

    /// Whether a dispatch of the pipeline has anything for the hooks in front
    /// of it: false for every pipeline but the three, before anything else is
    /// asked. (The water's is behind the dispatch.)
    #[inline]
    pub(crate) fn any(self) -> bool {
        self.view || self.hit_distance || self.wet
    }
}

// `draw.rs` `observe_rr_dispatch` calls these two at a dispatch of their two
// passes ([`Roles`]), with Ray Reconstruction ready only.
pub(crate) fn note_view(words: &[u32]) {
    if let Some(view) = View::of_constants(words) {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::info!(forward = ?view.view_to_world[2], position = ?view.position, "Ray Reconstruction: captured camera view");
        }
        *VIEW.lock().unwrap_or_else(|e| e.into_inner()) = Some((view, crate::queue::presented() + 1));
    }
}

pub(crate) fn note_hit_distance(resource: usize) {
    let Some(noted) = Noted::of(resource) else { return };
    // (Said once, as the camera's line is: a tester sees that the hook ran.)
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Relaxed) {
        tracing::info!(resource = format_args!("{resource:#x}"), "Ray Reconstruction: captured specular hit distance texture");
    }
    *HIT.lock().unwrap_or_else(|e| e.into_inner()) = Some((noted, crate::queue::presented() + 1));
}

/// Whether `CMAC_RR_<name>` turns a part of the guides off: read once, as
/// the environment is the launch's.
fn turned_off(cell: &OnceLock<bool>, name: &str) -> bool {
    *cell.get_or_init(|| env_flag(name) == Some(false))
}

fn camera_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    turned_off(&OFF, "CMAC_RR_CAMERA")
}

fn translation_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    turned_off(&OFF, "CMAC_RR_TRANSLATION")
}

fn hit_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    turned_off(&OFF, "CMAC_RR_HIT")
}

/// Whether the guides are to have the title's water ([`water`], vodka v0.9.0). Not with the
/// reflection test's "old water" or "all old": nothing is then recorded at the water's pass
/// either, as before.
pub(crate) fn wants_water() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    ready() && !turned_off(&OFF, "CMAC_RR_WATER") && !ReflectionTest::now().old_water()
}

/// Tells the guides whether the title's reflections are of the render's whole size (`true`) or
/// of half, the build's own (`false`): for whoever turns the title's reflection upscale switch
/// off, as larp-more-better's ultra presets do (`rtultra.rs` `sync_upscale`, which calls its
/// `rrhit::set_full_res_reflections`). Until it is told, half. The copy of the hit distance
/// takes the size from the resolve's own constants and asks this only where they cannot be read.
pub fn reflections_full_size(full: bool) {
    hit::told_full_size(full);
}

/// Whether Ray Reconstruction's feature is made to find its own exposure. Never, as
/// larp-more-better v0.8.1 has it (`dlss.rs` `resolve_exposure_contract`); with
/// `CMAC_RR_AUTO_EXPOSURE=1` where the `title`'s upscaler does (its flag, or no exposure texture),
/// as this engine had it until 2026-12-22 and vodka v0.9.0 still has (`dlss.rs` `feature_request`).
/// The two sources differ and nobody has seen either here, so the way back is kept. Read once:
/// the feature is made with it, and a change in play would make the feature again.
pub(crate) fn finds_own_exposure(title: bool) -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    let asked = *ASKED.get_or_init(|| {
        let asked = env_flag("CMAC_RR_AUTO_EXPOSURE") == Some(true);
        tracing::info!(
            own_exposure_where_the_title_asks = asked,
            "Ray Reconstruction: its feature is made without an exposure of its own unless CMAC_RR_AUTO_EXPOSURE=1 \
             (said once, at its first use)"
        );
        asked
    });
    own_exposure(asked, title)
}

/// [`finds_own_exposure`] for what the switch asks.
fn own_exposure(asked: bool, title: bool) -> bool {
    asked && title
}

/// Whether they are to have the film on wet surfaces ([`wet`]).
pub(crate) fn wants_wet() -> bool {
    ready() && ReflectionTest::now().has_film(wet_roads_on(), false)
}

/// `CMAC_RR_WET_ROADS=1`: wet roads are told as the film of water on them, by every frame's
/// guides, those of raw reflections (`crate::rrraw`) too. Without it, the default since 2026-12-23
/// (the owner: "I'm open to reverting that back to ... whatever Larpmore better uses", and neither
/// it nor vodka has this): with the reflection test's pick "wet roads" alone, and never for a raw frame.
fn wet_roads_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_flag("CMAC_RR_WET_ROADS") == Some(true))
}

/// The F1 row "Reflection test": which of the corrections of 2026-12-22 to the guides are left
/// out, from the next frame on, to tell by eye which of them a shimmer hangs on; and one more to
/// try. The next frame is as shipped again with [`ReflectionTest::New`]. It makes no pipeline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReflectionTest {
    /// All of them.
    #[default]
    New,
    /// The water has no surface of its own in the guides, nor has a wet road ([`wet`]).
    OldWater,
    /// The hit distance as the title has it, of one ray a pixel, with its sign and its misses.
    OldDistance,
    /// The bias mask on every bright pixel.
    OldHighlights,
    /// All three as they were, and the sky told by the G-buffer alone: the guides, the bias mask
    /// and the colour DLSS gets are those of before 2026-12-22.
    Old,
    /// All of them, and wet surfaces told as the film of water on them ([`wet`]); with
    /// `CMAC_RR_WET_ROADS=1` that is what [`ReflectionTest::New`] has.
    WetRoads,
}

static REFLECTION_TEST: AtomicU8 = AtomicU8::new(0);

impl ReflectionTest {
    const ALL: [ReflectionTest; 6] = [
        ReflectionTest::New,
        ReflectionTest::OldWater,
        ReflectionTest::OldDistance,
        ReflectionTest::OldHighlights,
        ReflectionTest::Old,
        ReflectionTest::WetRoads,
    ];

    /// The one of the row's value `value`; any other: [`ReflectionTest::New`].
    pub fn of(value: u8) -> ReflectionTest {
        ReflectionTest::ALL.get(usize::from(value)).copied().unwrap_or_default()
    }

    fn now() -> ReflectionTest {
        ReflectionTest::of(REFLECTION_TEST.load(Relaxed))
    }

    fn old_water(self) -> bool {
        matches!(self, ReflectionTest::OldWater | ReflectionTest::Old)
    }

    fn old_distance(self) -> bool {
        matches!(self, ReflectionTest::OldDistance | ReflectionTest::Old)
    }

    fn old_highlights(self) -> bool {
        matches!(self, ReflectionTest::OldHighlights | ReflectionTest::Old)
    }

    fn wet_roads(self) -> bool {
        self == ReflectionTest::WetRoads
    }

    /// Whether a frame's guides have the film on wet surfaces, a `raw` one's (`crate::rrraw`) or
    /// not: `on` ([`wet_roads_on`]) with every pick but the two of the water as it was, so that
    /// "old water" shows the difference in play; else with the pick alone and never a raw one's.
    fn has_film(self, on: bool, raw: bool) -> bool {
        if on { !self.old_water() } else { self.wet_roads() && !raw }
    }

    /// Whether the conversion gets the scene's depth. With all three parts old nothing but the
    /// sky's test would read it, and that was the G-buffer's alone before.
    fn with_depth(self) -> bool {
        self != ReflectionTest::Old
    }
}

/// The F1 row's pick, live ([`ReflectionTest`]).
pub fn test_reflections(test: ReflectionTest) {
    if REFLECTION_TEST.swap(test as u8, Relaxed) != test as u8 {
        tracing::info!(?test, "Ray Reconstruction: the reflection test's pick, from the next frame on");
        if !test.has_film(wet_roads_on(), false) {
            wet::release();
        }
    }
}

/// Starts making what the guides need, on a thread of its own, if Ray Reconstruction can run at
/// all: also while it is off, so that turning it on in play makes no pipeline of ours. Whether
/// that is done (made, failed, or not needed).
///
/// The owner's rule, 2026-12-22: "No pipeline work of any kind while playing. Everything is
/// prepared before the world appears." Before, the first frame of the world asked for the pass
/// and went to DLSS SR meanwhile.
fn prepare() -> bool {
    if !crate::dlss::rr_available() {
        return true;
    }
    crate::host::host().is_none_or(|host| convert::prepare(&host.device))
}

/// As [`prepare`], when the title makes its upscaler's context: minutes before the world. Once
/// the world shows nothing is started ([`prepare_before_world`] was asked).
pub(crate) fn prepare_early() {
    if !crate::pipeline::entered_world() {
        prepare();
        // The plain upscale of menu frames ([`menu_frame`]), made now or never.
        if crate::dlss::rr_available() && menu_plain_asked() {
            crate::sharpen::prepare_plain();
        }
    }
}

/// Waits for what [`prepare`] makes, `limit` at most: called where the title is held before the
/// world shows. What is not done by then is used once it is; what failed leaves DLSS SR for the
/// run ([`fallback`] says it).
pub(crate) fn prepare_before_world(limit: std::time::Duration) {
    let began = std::time::Instant::now();
    let done = wait_until(limit, prepare);
    if crate::dlss::rr_available() {
        let waited_ms = began.elapsed().as_millis() as u64;
        tracing::info!(done, waited_ms, "Ray Reconstruction: the guides' pass is asked for before the world shows");
    }
}

/// Asks `done` until it is, `limit` at most, and once at least; the last answer.
fn wait_until(limit: std::time::Duration, mut done: impl FnMut() -> bool) -> bool {
    let began = std::time::Instant::now();
    loop {
        if done() {
            return true;
        }
        if began.elapsed() >= limit {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(5).min(limit));
    }
}

/// What a hook noted, where the frame it was noted in is one of the `fresh`
/// ones: a camera or a hit distance of an older frame is of another picture,
/// and the texture's address may be another texture's by now.
fn noted_fresh<T>(noted: Option<(T, u64)>, fresh: &std::ops::RangeInclusive<u64>) -> Option<T> {
    noted.filter(|(_, frame)| fresh.contains(frame)).map(|(what, _)| what)
}

/// Whether a texture of this DXGI format can be the specular hit distance:
/// R32F (41) or R16F (54), as vodka takes it.
fn hit_format(format: u32) -> bool {
    matches!(format, 41 | 54)
}

fn view(fresh: &std::ops::RangeInclusive<u64>) -> Option<View> {
    if camera_off() {
        return None;
    }
    let mut v = noted_fresh(*VIEW.lock().unwrap_or_else(|e| e.into_inner()), fresh)?;
    if translation_off() {
        v.world_to_view[3] = [0.0, 0.0, 0.0, 1.0];
    }
    Some(v)
}

// Both SR and RR call took() on success. This survives the periodic reset
// of the DLSS diagnostics counters, including during a G-buffer probe.
fn has_evaluated() -> bool {
    LAST_TAKEN.load(Relaxed) != 0
}

pub(crate) fn switching(by_rr: bool) -> bool {
    let want = if by_rr { 2 } else { 1 };
    let last = LAST_TAKEN.load(Relaxed);
    last != 0 && last != want
}

/// Whether the `switches`th change of denoiser gets its line: the first ten,
/// then every hundredth.
fn switch_said(switches: u64) -> bool {
    switches <= 10 || switches.is_multiple_of(100)
}

/// Why Ray Reconstruction is not [`ready`], for the line that says its
/// feature was let go; none while it is.
pub(crate) fn why_not_ready() -> Option<&'static str> {
    not_ready(asked(), crate::dlss::rr_available(), GIVEN_UP.load(Relaxed))
}

/// [`why_not_ready`] of [`ready`]'s three terms. These alone let the DLSS
/// feature and the guide textures go (`dlss.rs` `dispatch`): the setting
/// turned off, or [`GIVE_UP_AFTER`] refusals by NGX in a row. A frame
/// without guides ([`fallback`]: a menu, a camera cut, a G-buffer not bound)
/// changes none of them, so it costs a frame of DLSS SR and no making.
fn not_ready(asked: bool, available: bool, given_up: bool) -> Option<&'static str> {
    if !available {
        Some("Ray Reconstruction is not available")
    } else if given_up {
        Some("Ray Reconstruction was given up after NGX refusals")
    } else if !asked {
        Some("Ray Reconstruction was turned off")
    } else {
        None
    }
}

pub(crate) fn took(by_rr: bool) {
    let want = if by_rr { 2 } else { 1 };
    let before = LAST_TAKEN.swap(want, Relaxed);
    if before != 0 && before != want {
        let switches = SWITCHES.fetch_add(1, Relaxed) + 1;
        if switch_said(switches) {
            // The line is capped, and says so: the first ten were once read
            // as all there were (2026-12-22). `switches` is the running
            // total; the two counts beside it are every frame's.
            tracing::info!(
                switches,
                to = if by_rr { "Ray Reconstruction" } else { "DLSS SR" },
                rr_frames = USED.load(Relaxed),
                sr_fallbacks = FELL_BACK.load(Relaxed),
                "DLSS: switched denoiser (said for the first 10 switches, then for every 100th; `switches` counts them all)"
            );
        }
    }
}

/// What the evaluation just recorded had besides the guides, for [`report`].
pub(crate) fn note_evaluation(reset: bool, exposure: bool) {
    report::count_if(report::Count::Reset, reset);
    report::count_if(report::Count::Exposure, exposure);
}

pub(crate) fn eval_succeeded() {
    FAILED_IN_A_ROW.store(0, Relaxed);
    USED.fetch_add(1, Relaxed);
    LAST_EVALUATED.store(crate::queue::presented() + 1, Relaxed);
}

/// The frame of the last dispatch Ray Reconstruction evaluated, stamped as
/// the guides are (`queue::presented() + 1`); 0 before the first.
static LAST_EVALUATED: AtomicU64 = AtomicU64::new(0);

/// Whether DLSS Ray Reconstruction, and not DLSS Super Resolution, upscaled
/// the last frame: the last upscaling was its own and no older than the frame
/// before the one being made. False in a menu that upscales nothing, on a
/// frame DLSS SR drew in its place, and with Ray Reconstruction off. Three
/// atomic loads, for a status line (the F3 screen) to ask every frame
/// (2026-12-22).
pub fn evaluated_last_frame() -> bool {
    evaluated_lately(LAST_TAKEN.load(Relaxed), LAST_EVALUATED.load(Relaxed), crate::queue::presented() + 1)
}

/// [`evaluated_last_frame`] of what was last `taken` (2 by Ray
/// Reconstruction), the frame it last evaluated and the frame being made. A
/// present can fall between a dispatch and the question, and between the
/// dispatch and its own frame's present: two frames' allowance.
fn evaluated_lately(taken: u8, evaluated: u64, now: u64) -> bool {
    taken == 2 && evaluated != 0 && now.saturating_sub(evaluated) <= 2
}

pub(crate) fn creation_failed() {
    let _ = fallback("NGX could not create the Ray Reconstruction feature");
}

// The dispatch reset arrives after this frame's bindings. Keep them on
// a camera cut ([`gbuffer::camera_cut`], which keeps the newest fresh frame's
// since vodka 5f2120c), but discard every address before a target rebuild
// (this, with `None`).
pub(crate) fn reset_guides(keep_frame: Option<u64>) {
    gbuffer::reset(keep_frame);
    let _ = HIT.lock().unwrap_or_else(|e| e.into_inner()).take_if(|(_, frame)| Some(*frame) != keep_frame);
    let _ = VIEW.lock().unwrap_or_else(|e| e.into_inner()).take_if(|(_, frame)| Some(*frame) != keep_frame);
    water::forget(|frame| Some(frame) != keep_frame);
    hit::forget(|frame| Some(frame) != keep_frame);
    wet::forget(|frame| Some(frame) != keep_frame);
}

pub(crate) fn release_guides() {
    reset_guides(None);
    convert::release_targets();
    water::release();
    hit::release();
    wet::release();
}

pub(crate) fn eval_failed(code: u32) {
    let _ = fallback(&format!("NGX EvaluateFeature refused Ray Reconstruction ({code:#x})"));
    if FAILED_IN_A_ROW.fetch_add(1, Relaxed) + 1 >= GIVE_UP_AFTER && !GIVEN_UP.swap(true, Relaxed) {
        GAVE_UP_ONCE.store(true, Relaxed);
        tracing::warn!("Ray Reconstruction: {GIVE_UP_AFTER} consecutive NGX refusals; falling back to DLSS SR for this run");
    }
}

pub(crate) struct Guides {
    pub albedo: ID3D12Resource,
    pub specular: ID3D12Resource,
    pub normals: ID3D12Resource,
    pub roughness: Option<ID3D12Resource>,
    pub hit: Option<ID3D12Resource>,
    pub reactive: Option<ID3D12Resource>,
    /// The title's colour without values that are none ([`convert`]); `None`: the title's own.
    pub color: Option<ID3D12Resource>,
    pub specular_mv: Option<ID3D12Resource>,
    pub packed: bool,
    pub converted: bool,
    pub view: Option<View>,
    _held: Vec<crate::resource::Held>,
}

impl Guides {
    /// The targets Beer RR's layers write in the frame's list and, beside
    /// them, the diffuse albedo the glass layer darkens (`crate::rrraw`;
    /// 2026-12-22). Only a conversion's own textures: without one the guides
    /// are the title's G-buffer itself, which nothing of ours may write.
    #[allow(dead_code)]
    pub(crate) fn raw_targets(&self) -> Result<(crate::rrraw::guides::Targets<'_>, &ID3D12Resource), &'static str> {
        if !(self.converted && self.packed) {
            return Err("raw reflections need the converted guides");
        }
        let hit = self.hit.as_ref().ok_or("raw reflections have no hit distance target")?;
        let targets = crate::rrraw::guides::Targets { specular: &self.specular, normals: &self.normals, hit };
        Ok((targets, &self.albedo))
    }
}

fn fallback(why: &str) -> Option<Guides> {
    FELL_BACK.fetch_add(1, Relaxed);
    static LAST: Mutex<String> = Mutex::new(String::new());
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if *last != why {
        tracing::warn!(
            used = USED.load(Relaxed),
            fell_back = FELL_BACK.load(Relaxed),
            "Ray Reconstruction: {why}; DLSS SR upscales this frame (said when the reason changes; `fell_back` counts every such frame)"
        );
        why.clone_into(&mut last);
    }
    None
}

fn prepared_texture(
    list: &HostList,
    resource: usize,
    name: &str,
    held: &mut Vec<crate::resource::Held>,
    least: [u32; 2],
) -> Result<ID3D12Resource, String> {
    let Some(pinned) = crate::resource::held_texture(resource) else {
        return Err(format!("{name}: texture released"));
    };
    let this = pinned.get();
    held.push(pinned);
    let Some(tex) = crate::dlss::input_resource(list, this) else {
        return Err(format!("{name}: no host copy"));
    };
    // SAFETY: live D3D12 resource.
    let desc = unsafe { tex.GetDesc() };
    if desc.Width < u64::from(least[0]) || desc.Height < least[1] {
        return Err(format!("{name} is {}x{}, smaller than render {}x{}", desc.Width, desc.Height, least[0], least[1]));
    }
    list.keep(tex);
    Ok(tex.clone())
}

/// The title's reactive mask and its transparency mask for the conversion to
/// join into the bias mask, each with the format its view is made with; none
/// for one the title gave none of (`dlss.rs` `rr_mask_pair`; vodka 2d46a58,
/// skuza-oss/vodka, GPL-3.0-or-later, which hands them on in a thread-local).
pub(crate) type Masks = [Option<(ID3D12Resource, windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT)>; 2];

/// The scene's depth for the conversion: where a shader can read it over the whole render size,
/// with the camera's `planes`, both real.
fn scene_depth(depth: Option<&ID3D12Resource>, render: [u32; 2], flags: u32, planes: [f32; 2]) -> Option<convert::Depth> {
    let depth = depth?;
    // SAFETY: live D3D12 resource.
    let desc = unsafe { depth.GetDesc() };
    let covers = desc.Width >= u64::from(render[0]) && desc.Height >= render[1];
    let view = water::depth_view(&desc).filter(|_| covers)?;
    let real = planes[0].min(planes[1]) > 0.0 && planes[0] != planes[1];
    real.then(|| convert::Depth { texture: depth.clone(), view, inverted: flags & crate::dlss::FFX_DEPTH_INVERTED != 0, planes })
}

/// The `taken` water for this upscaling's conversion; `None` leaves every
/// pixel as the G-buffer, bound in `frame`, has it (vodka v0.9.0
/// `water_inputs`, GPL-3.0-or-later).
fn water_inputs(list: &HostList, taken: Option<water::Taken>, frame: u64, depth: Option<&convert::Depth>) -> Option<convert::Water> {
    // The pass takes the larger depth for the nearer.
    if !wants_water() || list.on_compute() || !depth.is_some_and(|depth| depth.inverted) {
        return None;
    }
    // The title draws its G-buffer first: older water is of a frame before.
    let water::Taken { surface, depth, turn, .. } = taken.filter(|water| water.frame >= frame)?;
    Some(convert::Water { surface, depth, turn })
}

/// The hit distance as it went to DLSS before 2026-12-22, for [`ReflectionTest`] alone: the texture
/// [`note_hit_distance`] noted, read now.
fn old_hit_distance(list: &HostList, fresh: &std::ops::RangeInclusive<u64>, held: &mut Vec<crate::resource::Held>) -> Option<ID3D12Resource> {
    let noted = HIT.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let texture = noted_fresh(noted, fresh)?.texture(list, "specular hit distance", held).ok()?;
    // SAFETY: live D3D12 resource.
    hit_format(unsafe { texture.GetDesc() }.Format.0 as u32).then_some(texture)
}

/// `depth` and `planes`: the title's depth as its upscaler has it, and the
/// camera's near and far plane (2026-12-22; `None` and zeros: the guides do
/// without the water and the distances between surfaces).
pub(crate) fn gather(
    list: &HostList,
    render: [u32; 2],
    flags: u32,
    color: Option<&ID3D12Resource>,
    masks: &Masks,
    depth: Option<&ID3D12Resource>,
    planes: [f32; 2],
) -> Option<Guides> {
    gather_with(list, render, flags, color, masks, depth, planes, None)
}

/// [`gather`] for Beer RR's raw reflections (`crate::rrraw`; 2026-12-22): the
/// specular guide is made with `camera`, the one of the trace the frame's
/// reflections were made with, and not with a noted one, whose pass the raw
/// frame may not run. The title's own hit distance is of its denoised
/// reflections, so it is not read: `hit` is this conversion's own target of
/// the render size, for `rrraw::distance` to write in the same list.
///
/// `depth` and `planes` as [`gather`] has them (review, 2026-12-22; the merge had left them out
/// with the water). The conversion tells the sky by the depth: the title does not clear its
/// G-buffer there, so without it a pixel of sky keeps an earlier frame's surface in all three
/// guides, and `rrraw::distance`, which knows "no surface" by the normal alone, writes a
/// distance for it and not "no hit". larp-more-better v0.8.1 hands its decode the depth on a raw
/// frame too (`rrdecode.rs` `record`, GPL-3.0-or-later). The kept water stays out of
/// a raw frame, whatever depth there is; the film on wet roads is in it with `CMAC_RR_WET_ROADS=1` ([`gather_with`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn gather_raw(
    list: &HostList,
    render: [u32; 2],
    flags: u32,
    color: Option<&ID3D12Resource>,
    masks: &Masks,
    depth: Option<&ID3D12Resource>,
    planes: [f32; 2],
    camera: View,
) -> Option<Guides> {
    gather_with(list, render, flags, color, masks, depth, planes, Some(camera))
}

#[allow(clippy::too_many_arguments)]
fn gather_with(
    list: &HostList,
    render: [u32; 2],
    flags: u32,
    color: Option<&ID3D12Resource>,
    masks: &Masks,
    depth: Option<&ID3D12Resource>,
    planes: [f32; 2],
    raw: Option<View>,
) -> Option<Guides> {
    STALE_GAP.set(None);
    if !ready() {
        return None;
    }
    // Taken before anything can fail: water this frame leaves is not the next one's.
    let taken_water = water::take(render);
    let test = ReflectionTest::now();
    let map = match map() {
        None => return fallback("CMAC_RR_GBUFFER=none disables G-buffer detection"),
        Some(Err(why)) => return fallback(&format!("CMAC_RR_GBUFFER invalid: {why}")),
        Some(Ok(map)) => map,
    };
    if flags & FFX_HDR == 0 {
        return fallback("colour input is not HDR");
    }
    let now = crate::queue::presented() + 1;
    let bound = if let Some(bound) = gbuffer::latest_for(render) {
        bound
    } else if let Some(other) = gbuffer::latest() {
        return fallback(&format!(
            "G-buffer size {}x{} != render {}x{}",
            other.size[0], other.size[1], render[0], render[1]
        ));
    } else {
        return fallback(&format!("G-buffer {} not yet seen", gbuffer::pass_key(&map.pass)));
    };
    let limit = fresh_frames();
    let fresh = now.saturating_sub(limit)..=now;
    if !fresh.contains(&bound.frame) {
        STALE_GAP.set(now.checked_sub(bound.frame));
        return fallback(&format!("G-buffer {} not bound in the last {limit} frames", gbuffer::pass_key(&map.pass)));
    }
    let mut held = Vec::new();
    // BEER-RR SEAM: `hit::take` is the stock distance; raw reflections bring their own
    // (the title's is of its denoised reflections: a raw frame reads none, first arm).
    let hit_tex = match hit_off() {
        _ if raw.is_some() => None,
        true => None,
        false if test.old_distance() => old_hit_distance(list, &fresh, &mut held),
        false => hit::take(),
    };
    let mut slot_tex = |slot: usize, name: &str| -> Result<ID3D12Resource, String> {
        let &addr = bound.slots.get(slot).ok_or_else(|| format!("{name}: slot {slot} missing"))?;
        prepared_texture(list, addr, name, &mut held, render)
    };
    let view = raw.or_else(|| view(&fresh));
    if map.converts() {
        let mut cache: Vec<(usize, ID3D12Resource)> = Vec::new();
        let mut get_slot = |slot: usize, name: &str| -> Result<ID3D12Resource, String> {
            if let Some((_, t)) = cache.iter().find(|(s, _)| *s == slot) {
                return Ok(t.clone());
            }
            let t = slot_tex(slot, name)?;
            cache.push((slot, t.clone()));
            Ok(t)
        };
        let albedo_in = match get_slot(map.albedo, "albedo") {
            Ok(t) => t,
            Err(why) => return fallback(&why),
        };
        let normals_in = match get_slot(map.normals, "normals") {
            Ok(t) => t,
            Err(why) => return fallback(&why),
        };
        let rough_in = match get_slot(map.roughness_slot(), "roughness") {
            Ok(t) => t,
            Err(why) => return fallback(&why),
        };
        let specular_in = match get_slot(map.specular, "specular") {
            Ok(t) => t,
            Err(why) => return fallback(&why),
        };
        let inputs = [
            convert::Input { texture: &albedo_in, view_format: map.pass[map.albedo] },
            convert::Input { texture: &normals_in, view_format: map.pass[map.normals] },
            convert::Input { texture: &rough_in, view_format: map.pass[map.roughness_slot()] },
            convert::Input { texture: &specular_in, view_format: map.pass[map.specular] },
        ];
        if let Some(why) = map.plain_normals_refused(convert::view_format(&inputs[1]).0 as u32) {
            return fallback(&format!("normals: {why}"));
        }
        let specular_mv = map
            .specular_motion
            .and_then(|slot| slot_tex(slot, "specular motion vectors").ok())
            .filter(|t| matches!(unsafe { t.GetDesc() }.Format.0, 16 | 34));
        let depth = scene_depth(depth, render, flags, planes).filter(|_| test.with_depth());
        // (Merged 2026-12-22: a raw frame has no kept water here; Beer RR's own water layer writes that part of
        // the guides, after this conversion and over it. The film on wet roads is no part of that layer.)
        let water = water_inputs(list, taken_water, bound.frame, depth.as_ref()).filter(|_| !test.old_water() && raw.is_none());
        let asked = convert::Asked {
            hit: hit_tex.as_ref(),
            hit_as_it_is: test.old_distance(),
            color,
            no_guard: test.old_highlights(),
            view,
            masks: masks.clone(),
            water,
            depth,
            // Of this G-buffer's frame or later: the title lays the film after it.
            wet: test.has_film(wet_roads_on(), raw.is_some()).then(|| wet::take(render, bound.frame)).flatten(),
            // The raw reflections' own material program does not roll dice for it.
            wet_whole: raw.is_some(),
        };
        let made = match convert::record(list, render, convert::Kinds::of(map), &inputs, &asked) {
            Ok(m) => m,
            Err(why) => return fallback(&why),
        };
        // The hit distance, the reactive mask and the cleaned colour are made only where their input is.
        let convert::Outputs { albedo, specular, normals, mut hit, reactive, color: cleaned } = made;
        if raw.is_some() {
            hit = match convert::hit_target(render) {
                Ok(t) => {
                    list.keep(&t);
                    Some(t)
                }
                Err(why) => return fallback(&why),
            };
        }
        report::frame(&report::Frame {
            render,
            test,
            hit: hit.is_some(),
            water: asked.water.is_some(),
            wet: asked.wet.is_some(),
            camera: view.is_some(),
            depth: asked.depth.is_some(),
            planes,
            masks: asked.masks.each_ref().map(Option::is_some),
            cleaned: cleaned.is_some(),
            g_buffer_age: now - bound.frame,
        });
        return Some(Guides {
            albedo,
            specular,
            normals,
            roughness: None,
            hit,
            reactive,
            color: cleaned,
            specular_mv,
            packed: true,
            converted: true,
            view,
            _held: held,
        });
    }
    let albedo = match slot_tex(map.albedo, "albedo") {
        Ok(t) => t,
        Err(why) => return fallback(&why),
    };
    let specular = match slot_tex(map.specular, "specular") {
        Ok(t) => t,
        Err(why) => return fallback(&why),
    };
    let normals = match slot_tex(map.normals, "normals") {
        Ok(t) => t,
        Err(why) => return fallback(&why),
    };
    let roughness = match map.roughness {
        Roughness::Packed => None,
        Roughness::Slot(s) | Roughness::Gloss(s) => match slot_tex(s, "roughness") {
            Ok(t) => Some(t),
            Err(why) => return fallback(&why),
        },
    };
    let specular_mv = map.specular_motion.and_then(|s| slot_tex(s, "specular motion vectors").ok());
    let hit = hit_tex.filter(|t| {
        // SAFETY: live texture.
        let desc = unsafe { t.GetDesc() };
        desc.Width >= u64::from(render[0]) && desc.Height >= render[1]
    });
    Some(Guides {
        albedo,
        specular,
        normals,
        roughness,
        hit,
        reactive: None,
        color: None,
        specular_mv,
        packed: map.roughness == Roughness::Packed,
        converted: false,
        view,
        _held: held,
    })
}

/// [`gather_raw`]'s guides from a test's own G-buffer: albedo, normals with
/// gloss, and specular, as the built-in map has them.
#[cfg(test)]
pub(crate) fn raw_guides_for_test(
    list: &HostList,
    render: [u32; 2],
    textures: [&ID3D12Resource; 3],
    camera: &crate::rrraw::hit::Camera,
) -> Guides {
    raw_guides_with_depth_for_test(list, render, textures, camera, None)
}

/// [`raw_guides_for_test`] with the scene's `depth` (the larger the nearer) and the camera's
/// planes, read as [`gather_raw`] reads them ([`scene_depth`]).
#[cfg(test)]
pub(crate) fn raw_guides_with_depth_for_test(
    list: &HostList,
    render: [u32; 2],
    [albedo, normals, specular]: [&ID3D12Resource; 3],
    camera: &crate::rrraw::hit::Camera,
    depth: Option<(&ID3D12Resource, [f32; 2])>,
) -> Guides {
    let map = Map::parse(BUILT_IN).unwrap();
    let input = |texture, slot: usize| convert::Input { texture, view_format: map.pass[slot] };
    let inputs = [
        input(albedo, map.albedo),
        input(normals, map.normals),
        input(normals, map.roughness_slot()),
        input(specular, map.specular),
    ];
    let view = View::of_trace(camera);
    // (Merged 2026-12-22: the form `record` has since the reflection work; the camera alone, as before. And a pass
    // of the test program's own, `convert::record_for_test`: since that work no frame starts the run's pass, only the
    // preparation before the world does, and a test has no such preparation.)
    let depth = depth.map(|(depth, planes)| {
        scene_depth(Some(depth), render, crate::dlss::FFX_DEPTH_INVERTED, planes).expect("a depth the conversion can read")
    });
    let asked = convert::Asked { view: Some(view), depth, ..Default::default() };
    let made = convert::record_for_test(list, render, convert::Kinds::of(&map), &inputs, &asked).unwrap();
    let hit = convert::hit_target(render).unwrap();
    list.keep(&hit);
    let convert::Outputs { albedo, specular, normals, reactive, .. } = made;
    Guides {
        albedo,
        specular,
        normals,
        roughness: None,
        hit: Some(hit),
        reactive,
        color: None,
        specular_mv: None,
        packed: true,
        converted: true,
        view: Some(view),
        _held: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The guides of a raw frame are made with the trace's camera: the
    /// conversion must see it as the water and glass layers do
    /// (`rrraw::guides::view_words`), or the specular albedo of a pixel
    /// jumps where a layer begins.
    #[test]
    fn a_trace_camera_reads_the_same_in_the_conversion_and_in_the_raw_layers() {
        let (sin, cos) = 0.4f32.sin_cos();
        let view_to_world = [[cos, sin, 0.0, 0.0], [-sin, cos, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
        let world_to_view = std::array::from_fn(|r| std::array::from_fn(|c| view_to_world[c][r]));
        let camera = crate::rrraw::hit::Camera {
            world_to_view,
            view_to_world,
            position: [120.0, -45.0, 30.0],
            projection: [[1.1, 0.0, 0.0, 0.0], [0.0, 1.9, 0.0, 0.0], [0.0, 0.0, 0.0, -1.0], [0.0, 0.0, 0.1, 0.0]],
            jitter: [0.0; 2],
        };
        let view = View::of_trace(&camera);
        let ours = convert::constants([1707, 960], Some(view), convert::Has::default());
        assert_eq!(ours[3], 1, "a camera is there");
        assert_eq!(ours[4..15], crate::rrraw::guides::view_words(&camera)[..11]);
        // Row vectors: the eye goes to the origin of the view.
        let eye = [120.0f32, -45.0, 30.0, 1.0];
        for j in 0..3 {
            let at: f32 = (0..4).map(|i| eye[i] * view.world_to_view[i][j]).sum();
            assert!(at.abs() < 1e-4, "{at}");
        }
    }

    #[test]
    fn fade_override_can_only_shorten_the_guide_lifetime() {
        for value in ["", "invalid", "-1", "4", "30", "600"] {
            assert_eq!(guide_age_limit(value), 4);
        }
        assert_eq!(guide_age_limit(" 2 "), 2);
        assert_eq!(guide_age_limit("0"), 1);
    }

    #[test]
    fn built_in_map_matches_default_gbuffer() {
        let map = Map::parse(BUILT_IN).unwrap();
        assert_eq!(map.pass, vec![29, 28, 28, 28, 34, 28]);
        assert_eq!((map.albedo, map.specular, map.normals), (0, 2, 1));
        assert_eq!((map.normals_kind, map.specular_kind, map.roughness), (Normals::Oct24, Specular::F0Squared, Roughness::Gloss(1)));
        assert!(map.converts());
        assert_eq!(map.roughness_slot(), 1);
    }

    #[test]
    fn invalid_mapped_slots_are_rejected_including_optional_inputs() {
        for (suffix, expected) in [
            ("roughness:1", "roughness:1: null slot"),
            ("roughness:3gloss", "roughness:3: slot past pass length 3"),
            ("roughness:0a,specmv:1", "specmv:1: null slot"),
            ("roughness:0a,specmv:3", "specmv:3: slot past pass length 3"),
        ] {
            let spec = format!("pass:10/_/28,albedo:2,specular:2,normals:0,{suffix}");
            assert_eq!(Map::parse(&spec).unwrap_err(), expected);
        }
    }

    #[test]
    fn switching_triggers_reset_only_when_changing_mode() {
        LAST_TAKEN.store(0, Relaxed);
        assert!(!has_evaluated());
        assert!(!switching(true) && !switching(false));
        took(false);
        assert!(has_evaluated());
        assert!(!switching(false));
        assert!(switching(true));
        took(true);
        assert!(has_evaluated());
        assert!(!switching(true));
        assert!(switching(false));
        LAST_TAKEN.store(0, Relaxed);
    }

    // vodka 07f9db8 and fed3bf9's two tests (GPL-3.0-or-later), in place of
    // `default_rr_preset_is_f`, which asked the machine's own driver.
    #[test]
    fn rr_preset_f_requires_580_on_known_native_drivers() {
        for raw in ["", " F "] {
            for version in [57216, 57999] {
                assert_eq!(preset_for(raw, false, || Some(version)), (5, Some(version)));
            }
            for version in [58000, 58001, 61088] {
                assert_eq!(preset_for(raw, false, || Some(version)), (6, None));
            }
        }
        for (raw, hint) in [("default", 0), ("d", 4), ("E", 5), ("k", 11)] {
            assert_eq!(preset_for(raw, false, || panic!("no probe needed")), (hint, None));
        }
    }

    #[test]
    fn rr_unknown_driver_and_vkd3d_keep_preset_f_and_respect_explicit_default() {
        for (raw, hint) in [("", 6), ("default", 0), ("f", 6)] {
            assert_eq!(preset_for(raw, false, || None), (hint, None));
            assert_eq!(preset_for(raw, false, || Some(0)), (hint, None));
            assert_eq!(preset_for(raw, true, || panic!("emulated NVAPI")), (hint, None));
        }
    }

    /// Camera constants as the title's pass holds them: a rotation, its
    /// transpose 32 words on, the two scales and the position.
    fn camera_words(count: usize) -> Vec<u32> {
        let mut words = vec![0u32; count];
        for i in 0..4 {
            for at in [0, 32] {
                if let Some(word) = words.get_mut(at + i * 4 + i) {
                    *word = 1.0f32.to_bits();
                }
            }
        }
        for (at, value) in [(16, 1.5f32), (21, 2.5), (48, 10.0), (49, 20.0), (50, 30.0)] {
            if let Some(word) = words.get_mut(at) {
                *word = value.to_bits();
            }
        }
        words
    }

    // vodka 2c10381's `indirect.rs` test of its two flags, here of [`Roles`].
    #[test]
    fn a_pipeline_has_a_hook_only_by_its_shader_hash() {
        for hash in [VIEW_PASS, HIT_PASS, "0000000000000000", "71883e40620a567", "", "63381C3250B287FA"] {
            let roles = Roles::of([hash]);
            assert_eq!(roles.view, hash == "71883e40620a567a");
            assert_eq!(roles.hit_distance, hash == "63381c3250b287fa");
            assert_eq!(roles.any(), roles.view || roles.hit_distance);
        }
        assert_eq!(Roles::of(["f0c91b4d2578f5bf"]), Roles { wet: true, ..Roles::default() });
        assert!(Roles::of([wet::PASS]).any());
        // Any stage's hash counts, and an ordinary pipeline has neither.
        assert_eq!(Roles::of(["a", HIT_PASS, VIEW_PASS]), Roles { view: true, hit_distance: true, ..Roles::default() });
        // The water's passes have theirs behind the dispatch: nothing in front.
        for hash in ["049459e0c78e0d50", "11276d0c8bbe180a"] {
            let roles = Roles::of([hash]);
            assert_eq!((roles, roles.any()), (Roles { water: true, ..Roles::default() }, false));
        }
        assert_eq!(Roles::of(["a", "b"]), Roles::default());
        assert!(!Roles::of(std::iter::empty()).any());
        assert!(!Roles::default().any());
    }

    #[test]
    fn camera_constants_too_short_or_not_a_camera_note_nothing() {
        // What `draw.rs` hands on: all of them, or none where the read failed.
        assert!(View::of_constants(&camera_words(VIEW_WORDS)).is_some());
        assert!(View::of_constants(&camera_words(51)).is_some());
        for short in [0, 1, 16, 50] {
            assert!(View::of_constants(&camera_words(short)).is_none(), "{short} words");
        }
        // Zeros (a buffer not yet written) and a matrix that is no rotation.
        assert!(View::of_constants(&[0; VIEW_WORDS]).is_none());
        let mut skewed = camera_words(VIEW_WORDS);
        skewed[1] = 0.5f32.to_bits();
        assert!(View::of_constants(&skewed).is_none());
        let mut nowhere = camera_words(VIEW_WORDS);
        nowhere[49] = f32::NAN.to_bits();
        assert!(View::of_constants(&nowhere).is_none());
        let view = View::of_constants(&camera_words(VIEW_WORDS)).unwrap();
        assert_eq!((view.position, view.scale), ([10.0, 20.0, 30.0], [1.5, 2.5]));
    }

    // The two statics are this test's alone: no other test notes a camera or
    // a hit distance.
    #[test]
    fn the_hooks_note_a_frame_and_a_stale_one_is_not_used() {
        *VIEW.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *HIT.lock().unwrap_or_else(|e| e.into_inner()) = None;
        note_view(&camera_words(50));
        note_view(&[]);
        assert!(VIEW.lock().unwrap_or_else(|e| e.into_inner()).is_none(), "too short: nothing noted");
        note_view(&camera_words(VIEW_WORDS));
        // An address that is no texture's, as one released is: nothing noted (vodka v0.9.0 `Noted`).
        note_hit_distance(0x1234);
        let (view, seen) = VIEW.lock().unwrap_or_else(|e| e.into_inner()).expect("noted");
        assert_eq!(view.position, [10.0, 20.0, 30.0]);
        assert!(HIT.lock().unwrap_or_else(|e| e.into_inner()).is_none());
        // Fresh for the dispatch of its own frame and the four after it, as
        // `gather` asks (`now - limit ..= now`), and for none later or earlier.
        let limit = MAX_FRESH_FRAMES;
        for (now, fresh) in [(seen, true), (seen + limit, true), (seen + limit + 1, false), (seen + 600, false)] {
            let range = now.saturating_sub(limit)..=now;
            assert_eq!(noted_fresh(Some((view, seen)), &range).is_some(), fresh, "the camera at {now}");
            assert_eq!(noted_fresh(Some((0x1234usize, seen)), &range), fresh.then_some(0x1234), "the hit distance at {now}");
        }
        assert_eq!(noted_fresh(Some((1u8, seen + 1)), &(0..=seen)), None, "a frame after the dispatch's");
        assert_eq!(noted_fresh(None::<(u8, u64)>, &(0..=u64::MAX)), None);
        // A target rebuild forgets both.
        reset_guides(None);
        assert!(VIEW.lock().unwrap_or_else(|e| e.into_inner()).is_none());
        assert!(HIT.lock().unwrap_or_else(|e| e.into_inner()).is_none());
    }

    // What lets the DLSS feature go (`dlss.rs` `dispatch`), and what does not.
    #[test]
    fn only_the_setting_or_a_give_up_lets_the_feature_go_and_a_gap_in_the_guides_does_neither() {
        assert_eq!(not_ready(true, true, false), None, "asked, available, not given up: kept");
        assert_eq!(not_ready(false, true, false), Some("Ray Reconstruction was turned off"));
        assert_eq!(not_ready(true, true, true), Some("Ray Reconstruction was given up after NGX refusals"));
        assert_eq!(not_ready(true, false, false), Some("Ray Reconstruction is not available"));
        // As `ready` has it, term for term.
        for bits in 0..8u8 {
            let (asked, available, given_up) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0);
            assert_eq!(not_ready(asked, available, given_up).is_none(), asked && available && !given_up);
        }
        // A hundred frames without guides (a long menu, a run of camera cuts)
        // are counted and nothing more: no refusal is counted towards the
        // give-up, which only NGX's own refusals are (`eval_failed`).
        let (given_up, failed) = (GIVEN_UP.load(Relaxed), FAILED_IN_A_ROW.load(Relaxed));
        let fell = FELL_BACK.load(Relaxed);
        for _ in 0..100 {
            assert!(fallback("G-buffer pass:29/28/28/28/34/28 not bound in the last 4 frames").is_none());
        }
        assert!(FELL_BACK.load(Relaxed) >= fell + 100);
        assert_eq!((GIVEN_UP.load(Relaxed), FAILED_IN_A_ROW.load(Relaxed)), (given_up, failed));
        const { assert!(GIVE_UP_AFTER >= 30) };
    }

    #[test]
    fn the_switch_line_is_said_for_the_first_ten_and_every_hundredth() {
        let said: Vec<u64> = (1..=300).filter(|&n| switch_said(n)).collect();
        assert_eq!(said, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 100, 200, 300]);
    }

    #[test]
    fn the_hit_distance_is_one_float_channel() {
        assert!(hit_format(41) && hit_format(54));
        // RGBA16F (the pass's other output), R8, R16_UNORM, typeless, none.
        for format in [10, 61, 56, 39, 53, 0] {
            assert!(!hit_format(format), "format {format}");
        }
    }

    #[test]
    fn ray_reconstruction_evaluated_the_last_frame_only_if_it_was_the_last_and_lately() {
        // (what took the last upscaling, the frame it evaluated, the frame asked in)
        assert!(evaluated_lately(2, 100, 100));
        assert!(evaluated_lately(2, 100, 101));
        assert!(evaluated_lately(2, 100, 102), "a present between the dispatch and the question");
        assert!(!evaluated_lately(2, 100, 103), "a menu: nothing upscaled for frames");
        assert!(!evaluated_lately(1, 100, 100), "DLSS SR drew the last frame");
        assert!(!evaluated_lately(0, 0, 1), "nothing upscaled yet");
        assert!(!evaluated_lately(2, 0, 1));
    }

    #[test]
    fn the_wait_before_the_world_ends_when_it_is_done_or_at_its_limit() {
        use std::time::Duration;
        let mut asked = 0;
        let done = wait_until(Duration::from_secs(60), || {
            asked += 1;
            asked == 3
        });
        assert_eq!((done, asked), (true, 3), "asked again until it is done, and no longer");
        let began = std::time::Instant::now();
        assert!(!wait_until(Duration::from_millis(30), || false), "a start never hangs on it");
        assert!(began.elapsed() < Duration::from_secs(20));
        assert!(wait_until(Duration::ZERO, || true) && !wait_until(Duration::ZERO, || false), "asked once at least");
        // No NGX here: nothing to make, nothing to wait for, and nothing is started.
        assert!(prepare());
    }

    #[test]
    fn the_reflection_test_leaves_out_what_its_name_says() {
        let parts = |test: ReflectionTest| [test.old_water(), test.old_distance(), test.old_highlights()];
        assert_eq!(parts(ReflectionTest::of(0)), [false; 3]);
        assert_eq!(parts(ReflectionTest::of(1)), [true, false, false]);
        assert_eq!(parts(ReflectionTest::of(2)), [false, true, false]);
        assert_eq!(parts(ReflectionTest::of(3)), [false, false, true]);
        assert_eq!(parts(ReflectionTest::of(4)), [true; 3]);
        assert_eq!(parts(ReflectionTest::of(5)), [false; 3], "the wet roads come on top of the rest");
        assert_eq!(ReflectionTest::of(6), ReflectionTest::New, "no such pick: as shipped");
        assert_eq!(ReflectionTest::ALL.map(ReflectionTest::wet_roads), [false, false, false, false, false, true]);
        // With `CMAC_RR_WET_ROADS=1` every frame has it, a raw one too, but for the picks of the water as
        // it was; by itself a stock frame alone, and with the pick alone.
        let films = |on, raw| ReflectionTest::ALL.map(|pick| pick.has_film(on, raw));
        assert_eq!(films(true, false), [true, false, true, true, false, true]);
        assert_eq!(films(true, true), films(true, false));
        assert_eq!(films(false, false), ReflectionTest::ALL.map(ReflectionTest::wet_roads));
        assert_eq!(films(false, true), [false; 6]);
        for (value, test) in (0..).zip(ReflectionTest::ALL) {
            assert_eq!(test as u8, value);
        }
        // "All old" alone does without the depth: the sky is then told as before, by the G-buffer.
        assert_eq!(ReflectionTest::ALL.map(ReflectionTest::with_depth), [true, true, true, true, false, true]);
    }

    /// Ray Reconstruction's feature finds its own exposure only where the switch asks for the
    /// way of before and the title's upscaler does so too.
    #[test]
    fn the_feature_has_no_exposure_of_its_own_unless_asked_back() {
        assert!(!own_exposure(false, true) && !own_exposure(false, false), "unset: never, as larp-more-better");
        assert!(own_exposure(true, true), "asked back: as the title's upscaler, as before");
        assert!(!own_exposure(true, false), "and not where the title gives its exposure");
    }

    /// The title's camera in the log of 2026-12-22, some 5.6 km from the world's middle.
    #[test]
    fn the_camera_far_from_the_middle_stays_at_its_place() {
        let position = [1763.25f32, 5367.5, -113.3];
        let mut worst = 0.0f64;
        for step in 0..200 {
            let (sin, cos) = (step as f32 * 0.01).sin_cos();
            let rotation = [[cos, 0.0, sin], [sin * 0.6, 0.8, -cos * 0.6], [-sin * 0.8, 0.6, cos * 0.8]];
            let mut words = vec![0u32; 51];
            for row in 0..3 {
                for col in 0..3 {
                    words[row * 4 + col] = rotation[row][col].to_bits();
                    words[32 + col * 4 + row] = rotation[row][col].to_bits();
                }
                words[48 + row] = position[row].to_bits();
            }
            for at in [15, 16, 21, 47] {
                words[at] = 1f32.to_bits();
            }
            let view = View::of_constants(&words).expect("a camera");
            for j in 0..3 {
                let at: f64 = (0..3).map(|i| f64::from(position[i]) * f64::from(rotation[i][j])).sum();
                worst = worst.max((at + f64::from(view.world_to_view[3][j])).abs());
            }
        }
        // Half the step of a float at 5.6 km: nothing but the last rounding is left.
        assert!(worst <= 0.000_245, "{worst} m");
    }

    #[test]
    fn view_world_to_view_maps_camera_position_to_origin() {
        // 90-deg yaw rotation around Z: view_to_world rows, world_to_view = transpose.
        let r = [
            [0.0f32, -1.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let inv = [
            [0.0f32, 1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let pos = [12.5f32, -34.25, 7.75];
        let mut words = vec![0u32; 51];
        for row in 0..4 {
            for col in 0..4 {
                words[row * 4 + col] = r[row][col].to_bits();
                words[32 + row * 4 + col] = inv[row][col].to_bits();
            }
        }
        words[16] = 1.0f32.to_bits();
        words[21] = 1.0f32.to_bits();
        words[48] = pos[0].to_bits();
        words[49] = pos[1].to_bits();
        words[50] = pos[2].to_bits();

        let view = View::of_constants(&words).expect("valid camera constants");
        let p = [pos[0], pos[1], pos[2], 1.0f32];
        let mut transformed = [0.0f32; 4];
        for j in 0..4 {
            transformed[j] = (0..4).map(|i| p[i] * view.world_to_view[i][j]).sum();
        }
        for (actual, expected) in transformed.iter().zip([0.0f32, 0.0, 0.0, 1.0]) {
            assert!((actual - expected).abs() < 1e-5, "got {transformed:?}");
        }
    }
}
