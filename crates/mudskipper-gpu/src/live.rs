//! Switches that can change while the title runs: each starts from its
//! `MUD_*` variable (read on first use, as before) and is then an
//! atomic the code reads where it acts, which the overlay's menu sets
//! ([`entries`]; each change logs "menu: NAME = VALUE"). The other switches
//! are read once at the start and the menu only shows them.

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

/// An on/off switch.
pub(crate) struct LiveBool {
    pub(crate) name: &'static str,
    init: fn() -> bool,
    /// 0: not read yet; 1: off; 2: on.
    state: AtomicU8,
    /// 0: not read yet; 1: off; 2: on.
    start: AtomicU8,
    /// Its number among `MUD_AB`'s switches, which then set it phase by phase
    /// (2 + the number; 1: not named there; 0: not looked yet). Any live
    /// switch can so be measured on and off in one run (2026-12-09: the
    /// card's gaps between lists; in release builds too since 2026-12-10).
    #[cfg(windows)]
    ab: AtomicU8,
}

impl LiveBool {
    pub(crate) const fn new(name: &'static str, init: fn() -> bool) -> LiveBool {
        LiveBool {
            name,
            init,
            state: AtomicU8::new(0),
            start: AtomicU8::new(0),
            #[cfg(windows)]
            ab: AtomicU8::new(0),
        }
    }

    /// What `MUD_AB` says of it in this phase, if it names it.
    #[cfg(windows)]
    #[inline]
    fn ab_phase(&self) -> Option<bool> {
        let at = match self.ab.load(Relaxed) {
            0 => {
                let at = crate::ab::bit(self.name).map_or(1, |b| 2 + b.min(250) as u8);
                self.ab.store(at, Relaxed);
                at
            }
            at => at,
        };
        (at >= 2).then(|| crate::ab::on(u32::from(at - 2)))
    }

    fn begin(&self) -> u8 {
        let at_start = 1 + u8::from(kept(self.name).map_or_else(|| (self.init)(), |v| v == "1"));
        let _ = self.start.compare_exchange(0, at_start, Relaxed, Relaxed);
        let _ = self.state.compare_exchange(0, at_start, Relaxed, Relaxed);
        self.state.load(Relaxed)
    }

    #[inline]
    pub(crate) fn get(&self) -> bool {
        #[cfg(windows)]
        if let Some(on) = self.ab_phase() {
            return on;
        }
        match self.state.load(Relaxed) {
            0 => self.begin() == 2,
            s => s == 2,
        }
    }

    /// What the run started with.
    pub(crate) fn start(&self) -> bool {
        self.get();
        self.start.load(Relaxed) == 2
    }

    /// Sets it without a line (a hotkey that says its own).
    pub(crate) fn store(&self, on: bool) {
        self.get();
        self.state.store(1 + u8::from(on), Relaxed);
        keep(self.name, if on { "1" } else { "0" });
    }

    /// Sets it from the menu.
    pub(crate) fn set(&self, on: bool) {
        if self.get() != on {
            self.store(on);
            tracing::info!("menu: {} = {}", self.name, u8::from(on));
        }
    }
}

/// A number.
pub(crate) struct LiveF32 {
    pub(crate) name: &'static str,
    init: fn() -> f32,
    /// The f32's bits; above `u32::MAX`: not read yet.
    bits: AtomicU64,
    start: AtomicU64,
    /// What a kept value is held to.
    range: (f32, f32),
}

const UNREAD: u64 = u64::MAX;

impl LiveF32 {
    pub(crate) const fn new(name: &'static str, init: fn() -> f32) -> LiveF32 {
        LiveF32::ranged(name, init, -2.0, 2.0)
    }

    /// [`LiveF32::new`], a kept value held to `min..=max`.
    pub(crate) const fn ranged(name: &'static str, init: fn() -> f32, min: f32, max: f32) -> LiveF32 {
        LiveF32 { name, init, bits: AtomicU64::new(UNREAD), start: AtomicU64::new(UNREAD), range: (min, max) }
    }

    fn begin(&self) -> u64 {
        let kept = kept(self.name).and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite());
        let at_start = u64::from(kept.map_or_else(|| (self.init)(), |v| v.clamp(self.range.0, self.range.1)).to_bits());
        let _ = self.start.compare_exchange(UNREAD, at_start, Relaxed, Relaxed);
        let _ = self.bits.compare_exchange(UNREAD, at_start, Relaxed, Relaxed);
        self.bits.load(Relaxed)
    }

    #[inline]
    pub(crate) fn get(&self) -> f32 {
        let bits = match self.bits.load(Relaxed) {
            UNREAD => self.begin(),
            bits => bits,
        };
        f32::from_bits(bits as u32)
    }

    pub(crate) fn start(&self) -> f32 {
        self.get();
        f32::from_bits(self.start.load(Relaxed) as u32)
    }

    /// As [`Self::store`], without keeping it: a slider's drag sets the
    /// value each frame and keeps it once, at the drag's end (master plan
    /// UI-0, 2026-12-07; every dragged frame wrote the settings file).
    pub(crate) fn store_unkept(&self, v: f32) {
        self.get();
        self.bits.store(u64::from(v.to_bits()), Relaxed);
    }

    pub(crate) fn store(&self, v: f32) {
        self.get();
        self.bits.store(u64::from(v.to_bits()), Relaxed);
        keep(self.name, &v.to_string());
    }

    pub(crate) fn set(&self, v: f32) {
        if self.get() != v {
            self.store(v);
            tracing::info!("menu: {} = {}", self.name, v);
        }
    }
}

/// The display language of the F1 menu and the launcher
/// (`MUD_LANGUAGE`: `auto`, Windows' display language, or a tag of
/// `mudskipper_core::i18n`, `de` or `zh-CN`), kept in `overlay.txt` like
/// the Display rows. Not a row of [`entries`]: the menu draws it on its own
/// (Game Settings, Display), and recordings list the rows as before.
pub(crate) struct LiveLanguage {
    /// 0: not read yet; 1: auto; 2 + n: catalog n of `i18n::languages`.
    state: AtomicU8,
}

pub(crate) static LANGUAGE: LiveLanguage = LiveLanguage { state: AtomicU8::new(0) };

impl LiveLanguage {
    fn code(value: &str) -> u8 {
        use mudskipper_core::i18n;
        if i18n::is_auto(value) {
            return 1;
        }
        let tag = i18n::language_tag(value).unwrap_or("en");
        2 + i18n::languages().position(|(t, _)| t == tag).unwrap_or(0) as u8
    }

    fn begin(&self) -> u8 {
        use mudskipper_core::i18n;
        // (Tests stay in English: no user's `overlay.txt`, no Windows language.)
        let value = if cfg!(test) {
            String::new()
        } else {
            kept(i18n::LANGUAGE).or_else(|| std::env::var(i18n::LANGUAGE).ok()).unwrap_or_default()
        };
        if self.state.compare_exchange(0, Self::code(&value), Relaxed, Relaxed).is_ok() && !cfg!(test) {
            i18n::set_language(&value);
        }
        self.state.load(Relaxed)
    }

    /// The choice: `None` for auto, else the index in `i18n::languages`.
    /// The first call chooses the language from `MUD_LANGUAGE`.
    pub(crate) fn get(&self) -> Option<usize> {
        let state = match self.state.load(Relaxed) {
            0 => self.begin(),
            v => v,
        };
        (state >= 2).then(|| usize::from(state - 2))
    }

    /// Chooses `choice` (as [`LiveLanguage::get`] gives it): the text is in
    /// it from the next frame, and it is kept for the next start.
    pub(crate) fn set(&self, choice: Option<usize>) {
        use mudskipper_core::i18n;
        if self.get() == choice {
            return;
        }
        let value = choice.and_then(|n| i18n::languages().nth(n)).map_or(i18n::AUTO, |(tag, _)| tag);
        self.state.store(Self::code(value), Relaxed);
        if !cfg!(test) {
            i18n::set_language(value);
        }
        keep(i18n::LANGUAGE, value);
        tracing::info!("menu: {} = {}", i18n::LANGUAGE, value);
    }
}

/// The F1 rows kept from run to run (in the overlay's `overlay.txt`, as
/// `MUD_NAME=value`): the game settings' Display and Upscaling rows. The
/// test and lighting switches are not, so a switch turned on for an A/B
/// test never stays on by itself. A variable set at the start wins over
/// the kept value. (Numbers kept lie within their range: -2 and 2 unless
/// [`LiveF32::ranged`] says other; Sharpening 0 to 1, Exposure -2 to 2.)
/// Also the display language ([`LANGUAGE`]). `MUD_HDR` and
/// `MUD_HDR_PAPER_WHITE` are no longer kept, so a run is SDR whatever an
/// earlier menu left (Round 5 R5-5, 2026-12-07).
const KEPT: [&str; 6] = ["MUD_BORDERLESS", "MUD_FIRST_PERSON", "MUD_NO_AUTO_CENTER", "MUD_SHARPEN", "MUD_EXPOSURE", "MUD_LANGUAGE"];

/// The value kept for `name`, if it is one of [`KEPT`] and its variable is
/// not set.
fn kept(name: &str) -> Option<String> {
    if !KEPT.contains(&name) || std::env::var_os(name).is_some() {
        return None;
    }
    let value = crate::overlay::saved(name)?;
    tracing::info!("menu: {name} = {value}, as the menu left it last run");
    Some(value)
}

/// Keeps `value` for `name` if it is one of [`KEPT`].
fn keep(name: &str, value: &str) {
    if KEPT.contains(&name) && !cfg!(test) {
        crate::overlay::save(name, value);
    }
}

fn env_f32(name: &str) -> Option<f32> {
    std::env::var(name).ok()?.trim().parse::<f32>().ok().filter(|v| v.is_finite())
}

/// The stand-in's level for the indirect light (`crate::ambient`): the
/// estimate's share or the constant, whichever `MUD_AMBIENT` set.
pub(crate) static AMBIENT_LEVEL: LiveF32 = LiveF32::new("MUD_AMBIENT", ambient_at_start);

#[cfg(windows)]
fn ambient_at_start() -> f32 {
    crate::ambient::level_at_start()
}

#[cfg(not(windows))]
fn ambient_at_start() -> f32 {
    0.0
}

/// The least indirect light the estimate leaves anywhere
/// (`MUD_AMBIENT_FLOOR`; 0, unset: none): where direct light alone
/// leaves black indoors, the light of a constant at that level, while out
/// of doors the title's own light, above it, stays. With the estimate only
/// (`MUD_AMBIENT=<share>`; `crate::ambient`).
pub(crate) static AMBIENT_FLOOR: LiveF32 =
    LiveF32::new("MUD_AMBIENT_FLOOR", || env_f32("MUD_AMBIENT_FLOOR").unwrap_or(0.0).max(0.0));
/// The floor is bounded by the screen's bright light rather than its mean
/// light (`crate::ambient`, `MUD_AMBIENT_FLOOR_BRIGHT`; on, `0` or `off`:
/// by its mean, as before). Indoors by day the mean is the dark room around
/// the windows, and the floor stayed at a fraction of its setting.
pub(crate) static AMBIENT_FLOOR_BRIGHT: LiveBool = LiveBool::new("MUD_AMBIENT_FLOOR_BRIGHT", || {
    std::env::var("MUD_AMBIENT_FLOOR_BRIGHT").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});

/// The stand-in reads the camera's near plane and vertical field of view from
/// each view's constants (`crate::ambient`, `MUD_AMBIENT_CAMERA`; on, `0`
/// or `off`: the fixed 0.1 m and 0.45 as before).
pub(crate) static AMBIENT_CAMERA: LiveBool = LiveBool::new("MUD_AMBIENT_CAMERA", || {
    std::env::var("MUD_AMBIENT_CAMERA").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});

/// The creases' shade is on.
pub(crate) static AMBIENT_SHADED: LiveBool = LiveBool::new("MUD_AMBIENT_SHADE on", || true);
/// The creases' shade: strength and radius in metres (`MUD_AMBIENT_SHADE`).
pub(crate) static AMBIENT_STRENGTH: LiveF32 = LiveF32::new("MUD_AMBIENT_SHADE strength", || shade_set()[0]);
pub(crate) static AMBIENT_RADIUS: LiveF32 = LiveF32::new("MUD_AMBIENT_SHADE radius", || shade_set()[1]);
/// The most the air scatters, as a multiple of the light around (0: what the
/// title has; `MUD_AMBIENT_AIR`).
pub(crate) static AMBIENT_AIR: LiveF32 =
    LiveF32::new("MUD_AMBIENT_AIR", || env_f32("MUD_AMBIENT_AIR").filter(|v| *v > 0.0).unwrap_or(0.0));
/// The most the alpha light froxels hold indoors (glass, smoke, particles and
/// haze), as a multiple of the light around (`MUD_AMBIENT_ALPHA`, default 2;
/// `0` or `off`: what the title has).
pub(crate) static AMBIENT_ALPHA: LiveF32 = LiveF32::new("MUD_AMBIENT_ALPHA", alpha_at_start);

#[cfg(windows)]
fn alpha_at_start() -> f32 {
    crate::ambient::alpha_at_start()
}

#[cfg(not(windows))]
fn alpha_at_start() -> f32 {
    0.0
}
/// How fast the slow mean of the light around follows (time constant in ms;
/// 0: 0.04 of the way a frame) and the factor of a change taken at once
/// (`MUD_AMBIENT_SETTLE=<ms>,<jump>`).
pub(crate) static AMBIENT_SETTLE_MS: LiveF32 = LiveF32::new("MUD_AMBIENT_SETTLE ms", || settle_set()[0]);
pub(crate) static AMBIENT_JUMP: LiveF32 = LiveF32::new("MUD_AMBIENT_SETTLE jump", || settle_set()[1]);

/// The reflections' stand-in (`crate::ambient`, `MUD_REFLECT_STANDIN`):
/// the estimate's share (0: the title's reflections), the most a pixel
/// reflects as a multiple of it (`MUD_REFLECT_STANDIN_MOST`, 2) and the
/// least (`MUD_REFLECT_STANDIN_LEAST`, 0).
pub(crate) static REFLECT_LEVEL: LiveF32 = LiveF32::new("MUD_REFLECT_STANDIN", reflect_at_start);
/// The glass reflections' stand-in (`crate::ambient`, `MUD_REFLECT_GLASS`,
/// on by default at 1; `0` or `off`: off; shares limit/floor/sky-lit test with
/// opaque).
pub(crate) static REFLECT_GLASS: LiveF32 = LiveF32::new("MUD_REFLECT_GLASS", glass_reflect_at_start);
/// The water reflections' stand-in (`crate::ambient`, `MUD_REFLECT_WATER`,
/// on by default at 1; `0` or `off`: off; shares limit/floor/sky-lit test with
/// opaque).
pub(crate) static REFLECT_WATER: LiveF32 = LiveF32::new("MUD_REFLECT_WATER", water_reflect_at_start);
/// Post-`CS_RayMiss` reflection bound (`crate::ambient`, `MUD_REFLECT_RAYMISS`,
/// on by default at 1; `0` or `off`: off; bounds missed rays at half-res before
/// spatial/temporal denoising using the ray's own packed direction).
pub(crate) static REFLECT_RAYMISS: LiveF32 = LiveF32::new("MUD_REFLECT_RAYMISS", raymiss_reflect_at_start);
/// Secondary views' ambient stand-in (`crate::ambient`, `MUD_AMBIENT_SECONDARY`,
/// on by default at 1; `0` or `off`: off; pause menu, wardrobe, and mirrors via
/// `CS_ApplyProbeIrradiance`).
pub(crate) static AMBIENT_SECONDARY: LiveF32 = LiveF32::new("MUD_AMBIENT_SECONDARY", secondary_at_start);
/// Off-screen local light gathering (`crate::ambient`, `MUD_AMBIENT_LIGHTS`,
/// on by default at 1; `0` or `off`: off; injects nearby behind-camera lamps and
/// signs from the title's uploaded light list into the ambient estimate).
pub(crate) static AMBIENT_LIGHTS: LiveF32 = LiveF32::new("MUD_AMBIENT_LIGHTS", lights_at_start);
/// Depth-buffer ray march for laser sights (`crate::ambient`, `MUD_LASER_DEPTH`,
/// on by default; `0` or `off`: off).
pub(crate) static LASER_DEPTH: LiveBool = LiveBool::new("MUD_LASER_DEPTH", || {
    std::env::var("MUD_LASER_DEPTH").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});
/// Depth-buffer collision stand-in for GPU particles (`crate::ambient`,
/// `MUD_PARTICLE_DEPTH`, on by default; `0` or `off`: off).
pub(crate) static PARTICLE_DEPTH: LiveBool = LiveBool::new("MUD_PARTICLE_DEPTH", || {
    std::env::var("MUD_PARTICLE_DEPTH").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});
pub(crate) static REFLECT_MOST: LiveF32 = LiveF32::new("MUD_REFLECT_STANDIN_MOST", || {
    env_f32("MUD_REFLECT_STANDIN_MOST").filter(|v| *v >= 0.0).unwrap_or(2.0)
});
pub(crate) static REFLECT_LEAST: LiveF32 = LiveF32::new("MUD_REFLECT_STANDIN_LEAST", || {
    env_f32("MUD_REFLECT_STANDIN_LEAST").filter(|v| *v >= 0.0).unwrap_or(0.0)
});
/// The reflections' stand-in counts a view as out of doors (where the
/// title's reflections stay) only where the title's own diffuse light is
/// the sky's, a fair part of what its sky probe gives (`crate::ambient`,
/// `MUD_REFLECT_SKYLIT`; on, `0` or `off`: by sky in the view or the
/// title's light against the screen's alone, as before).
pub(crate) static REFLECT_SKYLIT: LiveBool = LiveBool::new("MUD_REFLECT_SKYLIT", || {
    std::env::var("MUD_REFLECT_SKYLIT").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});
/// Reflections and alpha froxels evaluate the outdoors/sky-lit gate per place
/// from the smoothed local title diffuse light (`crate::ambient`,
/// `MUD_AMBIENT_LOCAL_GATE`; on, `0` or `off`: whole-view median as before).
pub(crate) static AMBIENT_LOCAL_GATE: LiveBool = LiveBool::new("MUD_AMBIENT_LOCAL_GATE", || {
    std::env::var("MUD_AMBIENT_LOCAL_GATE").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});
/// Indoors the reflections' bound is lifted only where the reflected
/// direction meets the sky on screen, not by sky around the place in any
/// direction or by the bands of height, and the bound is the room's light
/// alone, not the game's own there (its missed rays' sky) (`crate::ambient`,
/// `MUD_REFLECT_ROOM`; on, `0` or `off`: as before). Beds and floors
/// beside windows showed the sky's speckled blue-white.
/// The room rule (a view with no sky in it for a while) for the light the
/// game's missed rays return as well (`crate::ambient`'s `bound_raymiss`,
/// `MUD_REFLECT_RAYMISS_ROOM=1`; off). A test for a bed's sky-coloured
/// sheen, which the reflections' bound did not touch.
pub(crate) static REFLECT_RAYMISS_ROOM: LiveBool = LiveBool::new("MUD_REFLECT_RAYMISS_ROOM", || {
    crate::switch::on("MUD_REFLECT_RAYMISS_ROOM")
});
/// Out of doors, the opaque reflections the way below the horizon go toward
/// the light around them, by this share (`MUD_REFLECT_BELOW`, 0 to 1;
/// 0: off, as before). Without traced rays the game's reflections show the
/// sky whichever way they point; on the console one pointing down meets the
/// ground, the road or a bridge's underside (a painted girder showed blue).
pub(crate) static REFLECT_BELOW: LiveF32 = LiveF32::new("MUD_REFLECT_BELOW", || {
    env_f32("MUD_REFLECT_BELOW").map_or(0.0, |v| v.clamp(0.0, 1.0))
});
pub(crate) static REFLECT_ROOM: LiveBool = LiveBool::new("MUD_REFLECT_ROOM", || {
    std::env::var("MUD_REFLECT_ROOM").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});
/// A view with no sky in it for a few seconds counts as a room, whatever
/// the game's own light says (`crate::ambient`'s `shut`,
/// `MUD_AMBIENT_SKY_MEMORY`; on, `0` or `off`: as before). A bedroom at
/// sunset counted as out of doors by both of the light's tests (the sky
/// probe not read; the game's light most of the dim screen's), so its floor
/// was never raised and its floor reflected the sky toward the windows.
pub(crate) static AMBIENT_SKY_MEMORY: LiveBool = LiveBool::new("MUD_AMBIENT_SKY_MEMORY", || {
    std::env::var("MUD_AMBIENT_SKY_MEMORY").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});
/// In a room, the light floor is bounded by the brightest light of the last
/// seconds rather than of this frame (`crate::ambient`'s `mean`,
/// `MUD_AMBIENT_FLOOR_KEEP`; on, `0` or `off`: as before). Facing a bare
/// wall the screen showed almost no light, the floor fell with it, and the
/// view went nearly black.
pub(crate) static AMBIENT_FLOOR_KEEP: LiveBool = LiveBool::new("MUD_AMBIENT_FLOOR_KEEP", || {
    std::env::var("MUD_AMBIENT_FLOOR_KEEP").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});
/// Indoors, the most of the game's own indirect light, as a multiple of the
/// stand-in's estimate of the room's (`crate::ambient`'s `raise`,
/// `MUD_AMBIENT_INDOOR_MOST`; 1.5; 0: as before, up to 4 times the
/// view's typical light). Beside a window its light, the sky's through its
/// missed rays, was 4 to 6 times the room's: a red bed showed white.
pub(crate) static AMBIENT_INDOOR_MOST: LiveF32 = LiveF32::new("MUD_AMBIENT_INDOOR_MOST", || {
    env_f32("MUD_AMBIENT_INDOOR_MOST").map_or(1.5, |v| v.clamp(0.0, 7.9))
});
/// Indoors, how much the game's own indirect light is shaded as the
/// estimate's: darker in creases and facing away from the light, brighter
/// facing it (`crate::ambient`'s `raise`, `MUD_AMBIENT_SHADE_INDOORS`,
/// 0 to 3, above 1 with more contrast; 1; 0: as before). With ray tracing off its rays all miss, the
/// same sky light on every surface: walls, doors and characters were flat.
pub(crate) static AMBIENT_SHADE_INDOORS: LiveF32 = LiveF32::new("MUD_AMBIENT_SHADE_INDOORS", || {
    env_f32("MUD_AMBIENT_SHADE_INDOORS").map_or(1.0, |v| v.clamp(0.0, 3.0))
});
/// Out of doors, how much the game's own indirect light is shaded by the
/// creases (`crate::ambient`'s `raise`, `MUD_AMBIENT_SHADE_OUTDOORS`, 0 to
/// 3, above 1 with more contrast; 0.5, as the user found best; 0: as
/// before). With ray tracing off its rays all miss, the sky's light on every
/// surface in the shade: corners, wall feet and the undersides of things no
/// darker than open ground.
pub(crate) static AMBIENT_SHADE_OUTDOORS: LiveF32 = LiveF32::new("MUD_AMBIENT_SHADE_OUTDOORS", || {
    env_f32("MUD_AMBIENT_SHADE_OUTDOORS").map_or(0.5, |v| v.clamp(0.0, 3.0))
});
/// The overlay's readout of what the indirect light's and reflections'
/// passes decided at the centre of the picture (`crate::ambient::readout`,
/// `MUD_AMBIENT_READOUT=1`; off).
pub(crate) static AMBIENT_READOUT: LiveBool =
    LiveBool::new("MUD_AMBIENT_READOUT", || crate::switch::on("MUD_AMBIENT_READOUT"));
/// Our own indirect light (docs/render-cost-plan.md 3.5, steps R3a and
/// R3b; `crate::ambient::gi`, `MUD_OUR_LIGHT`): 0 off (the default), 1
/// in the left half of the picture beside the light as it is, 2 in all of
/// it, 3 in all of it in place of the title's (`crate::ambient::front`).
pub(crate) static OUR_LIGHT: LiveF32 = LiveF32::new("MUD_OUR_LIGHT", crate::ambient::gi::view_at_start);
/// With [`OUR_LIGHT`] in place: the title's screen probes' front end and
/// final gathers run at one resolve in this many (`crate::ambient::front`,
/// `MUD_OUR_LIGHT_EVERY`, 1 to 15, odd; 5).
pub(crate) static OUR_LIGHT_EVERY: LiveF32 =
    LiveF32::new("MUD_OUR_LIGHT_EVERY", crate::ambient::front::every_at_start);
/// With [`REFLECT_ROOM`]: how much of the sky the reflected direction meets
/// on screen indoors keeps (`MUD_REFLECT_INDOOR_SKY`, 0.25; 0: none, the
/// room's light; 1: all, as the rule first had it). A wooden floor facing
/// the windows showed the sky's speckled white with all of it.
pub(crate) static REFLECT_INDOOR_SKY: LiveF32 = LiveF32::new("MUD_REFLECT_INDOOR_SKY", || {
    env_f32("MUD_REFLECT_INDOOR_SKY").map_or(0.25, |v| v.clamp(0.0, 1.0))
});

/// What the reflections' passes are told of [`REFLECT_ROOM`]: off, or on
/// with [`REFLECT_INDOOR_SKY`].
#[cfg(windows)]
pub(crate) fn reflect_room() -> Option<f32> {
    REFLECT_ROOM.get().then(|| REFLECT_INDOOR_SKY.get())
}

#[cfg(windows)]
fn reflect_at_start() -> f32 {
    crate::ambient::reflect_at_start()
}

#[cfg(not(windows))]
fn reflect_at_start() -> f32 {
    0.0
}

#[cfg(windows)]
fn glass_reflect_at_start() -> f32 {
    crate::ambient::glass_reflect_at_start()
}

#[cfg(not(windows))]
fn glass_reflect_at_start() -> f32 {
    0.0
}

#[cfg(windows)]
fn water_reflect_at_start() -> f32 {
    crate::ambient::water_reflect_at_start()
}

#[cfg(not(windows))]
fn water_reflect_at_start() -> f32 {
    0.0
}

#[cfg(windows)]
fn raymiss_reflect_at_start() -> f32 {
    crate::ambient::raymiss_reflect_at_start()
}

#[cfg(not(windows))]
fn raymiss_reflect_at_start() -> f32 {
    0.0
}

#[cfg(windows)]
fn secondary_at_start() -> f32 {
    crate::ambient::secondary_at_start()
}

#[cfg(not(windows))]
fn secondary_at_start() -> f32 {
    0.0
}

#[cfg(windows)]
fn lights_at_start() -> f32 {
    crate::ambient::lights_at_start()
}

#[cfg(not(windows))]
fn lights_at_start() -> f32 {
    0.0
}

fn shade_set() -> [f32; 2] {
    // With real camera distances (near 0.05 m in play instead of the old fixed
    // 0.1 m), 0.3 m in real metres matches the reach 0.6 m had before.
    let default_radius = if AMBIENT_CAMERA.start() { 0.3 } else { 0.6 };
    let mut shade = [1.0, default_radius];
    let set = std::env::var("MUD_AMBIENT_SHADE").unwrap_or_default();
    for (to, v) in shade.iter_mut().zip(set.split(',')) {
        if let Ok(v) = v.trim().parse() {
            *to = v;
        }
    }
    shade
}

fn settle_set() -> [f32; 2] {
    let set = std::env::var("MUD_AMBIENT_SETTLE").unwrap_or_else(|_| "250,3".to_owned());
    let mut parts = set.split(',').map(|p| p.trim().parse::<f32>().ok());
    let ms = parts.next().flatten().filter(|v| v.is_finite() && *v > 0.0).unwrap_or(0.0);
    let jump = parts.next().flatten().filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(3.0);
    [ms, jump]
}

/// Our frame clock's interval in place of the title's (`crate::frame`,
/// `MUD_FRAME_INTERVAL_MS`): whether it is used, and the milliseconds.
pub(crate) static FRAME_INTERVAL_SET: LiveBool =
    LiveBool::new("MUD_FRAME_INTERVAL_MS set", || crate::frame::asked().is_some());
pub(crate) static FRAME_INTERVAL_MS: LiveF32 = LiveF32::new("MUD_FRAME_INTERVAL_MS", || {
    crate::frame::asked().map_or(33.333, |d| d.as_secs_f32() * 1000.0)
});
/// The waiting for host pipelines allowed per title frame
/// (`crate::pipeline` make, `MUD_PIPELINE_WAIT_MS`).
pub(crate) static PIPELINE_WAIT_MS: LiveF32 = LiveF32::new("MUD_PIPELINE_WAIT_MS", || {
    let millis = std::env::var("MUD_PIPELINE_WAIT_MS").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(500);
    tracing::info!(millis, "host pipeline wait budget per frame");
    millis as f32
});
/// Sharpening of the upscaled picture, 0 (none, as the game) to 1
/// (`MUD_SHARPEN`): FSR's own sharpening (RCAS), asked for in the
/// upscaling the game dispatches (`mudskipper_hle` fidelityfx). The game
/// asks for none; with DLSS, NVIDIA Image Scaling's sharpening behind it
/// (`crate::nis`). Ported from larp's `sharpen.rs`.
pub(crate) static SHARPEN: LiveF32 = LiveF32::new("MUD_SHARPEN", || {
    let strength = env_f32("MUD_SHARPEN").filter(|v| v.is_finite()).unwrap_or(0.0).clamp(0.0, 1.0);
    if strength > 0.0 {
        tracing::info!(strength, "the upscaled picture is sharpened (MUD_SHARPEN)");
    }
    strength
});
/// The title's window borderless over its screen (`MUD_BORDERLESS=1` from
/// the start; the menu or Alt+Enter while it runs: `crate::window_mode`);
/// the present reads it at every frame.
pub(crate) static BORDERLESS: LiveBool = LiveBool::new("MUD_BORDERLESS", || crate::switch::on("MUD_BORDERLESS"));
/// The title's first-person view (`MUD_FIRST_PERSON=1` from the start;
/// the menu or F7 while it runs: `crate::firstperson`); the title's camera
/// selector reads it.
pub(crate) static FIRST_PERSON: LiveBool = LiveBool::new("MUD_FIRST_PERSON", || crate::switch::on("MUD_FIRST_PERSON"));
/// The vehicle camera held where the player left it, no auto-centre
/// (`MUD_NO_AUTO_CENTER=1` from the start; the menu while it runs:
/// `mudskipper_hle::vehicle`, whose hook reads it).
pub(crate) static NO_AUTO_CENTER: LiveBool =
    LiveBool::new("MUD_NO_AUTO_CENTER", || crate::switch::on("MUD_NO_AUTO_CENTER"));
/// The shown picture's light in EV, -2 to +2 (`MUD_EXPOSURE`, 0: none, the
/// picture as it is; `crate::exposure`).
pub(crate) static EXPOSURE: LiveF32 = LiveF32::new("MUD_EXPOSURE", || {
    let ev = env_f32("MUD_EXPOSURE").unwrap_or(0.0).clamp(-2.0, 2.0);
    if ev != 0.0 {
        tracing::info!(ev, "the shown picture's light is changed (MUD_EXPOSURE)");
    }
    ev
});
/// SDR white on an HDR screen in nits (`MUD_HDR_PAPER_WHITE`, 80 to 500,
/// 200; `crate::hdr`, only while HDR10 is shown).
pub(crate) static HDR_PAPER_WHITE: LiveF32 =
    LiveF32::ranged("MUD_HDR_PAPER_WHITE", || env_f32("MUD_HDR_PAPER_WHITE").unwrap_or(200.0).clamp(80.0, 500.0), 80.0, 500.0);
/// HDR10 on a display in HDR mode (`MUD_HDR=1`; `crate::hdr`). The game
/// picks HDR or SDR as it starts: the menu's choice is for the next start.
/// Mudskipper(1) had it on unless `0`; off unless set since the 2026-12-06
/// evening merge (plan rule 1: on by default only after an A/B on an AMD
/// and an NVIDIA card; the launcher's HDR row and F1 still turn it on).
// HDR removed as an option (Round 5 R5-5, 2026-12-07): off, and no menu row,
// launcher choice or kept value reaches it; `MUD_HDR=1` is read only in
// diagnostics builds, so the code stays compiled but no player reaches it
// until the user decides on deleting it (UI-12). (Before: on by default again
// at the user's word of the same morning, as in Mudskipper(1).)
pub(crate) static HDR: LiveBool = LiveBool::new("MUD_HDR", || hdr_asked(cfg!(feature = "diagnostics"), std::env::var("MUD_HDR").ok().as_deref()));

/// Whether HDR10 is asked for: only in a diagnostics build, and only by
/// `MUD_HDR=1` (R5-5, 2026-12-07).
fn hdr_asked(diagnostics: bool, said: Option<&str>) -> bool {
    diagnostics && said.is_some_and(|v| v.trim() == "1")
}
/// The card's time by shader for the overlay (`crate::host::costs`,
/// `MUD_SHADER_COSTS=1`; off; the panel's button turns it on and off).
pub(crate) static SHADER_COSTS: LiveBool =
    LiveBool::new("MUD_SHADER_COSTS", || crate::switch::on("MUD_SHADER_COSTS"));
/// Constant fills from the transient pool done at the list's close
/// (`crate::host::fillclose`, `MUD_FILL_CLOSE=1`; off).
pub(crate) static FILL_CLOSE: LiveBool = LiveBool::new("MUD_FILL_CLOSE", || crate::switch::on("MUD_FILL_CLOSE"));
/// The empty list before the compare of the card copies, while the card is
/// measured (`crate::host` `probes`, `MUD_GAP_PROBE=1`; off).
pub(crate) static GAP_PROBE: LiveBool = LiveBool::new("MUD_GAP_PROBE", || crate::switch::on("MUD_GAP_PROBE"));
/// Texture refreshes (`crate::texture`): not waiting for the runtime's
/// remapping, and hot textures.
pub(crate) static TEXTURE_NO_WAIT: LiveBool =
    LiveBool::new("MUD_TEXTURE_NO_WAIT", || std::env::var_os("MUD_TEXTURE_NO_WAIT").is_some_and(|v| v == "1"));
pub(crate) static TEXTURE_HOT: LiveBool =
    LiveBool::new("MUD_TEXTURE_HOT", || std::env::var_os("MUD_TEXTURE_HOT").is_none_or(|v| v != "0"));
/// What textures never filled may wait a frame for the runtime's remapping
/// (`crate::texture`, `MUD_TEXTURE_FILL_WAIT` ms; 0, not at all, as before:
/// with it on the user saw gray roads with black spots and ghosting
/// shadows, 2026-12-03).
pub(crate) static TEXTURE_FILL_WAIT: LiveF32 = LiveF32::new("MUD_TEXTURE_FILL_WAIT", || {
    env_f32("MUD_TEXTURE_FILL_WAIT").filter(|v| *v >= 0.0).unwrap_or(0.0)
});
/// A slot waiting for its new texture keeps showing one of the same
/// description elsewhere only if its bytes are the same
/// (`crate::descriptor::host`, `MUD_KEEP_MOVED_CHECKED`, on by default since
/// 2026-12-10; `0`: unchecked with room, as before).
pub(crate) static KEEP_MOVED_CHECKED: LiveBool = LiveBool::new("MUD_KEEP_MOVED_CHECKED", || {
    std::env::var_os("MUD_KEEP_MOVED_CHECKED").is_none_or(|v| v != "0")
});
/// A slot waiting for its new texture keeps showing one of the same format
/// and shape in another size only if the levels both have hold the same
/// bytes, where they can be told (`crate::descriptor::host`,
/// `MUD_KEEP_SIZED_CHECKED=1`; off: unchecked with room, as before).
pub(crate) static KEEP_SIZED_CHECKED: LiveBool = LiveBool::new("MUD_KEEP_SIZED_CHECKED", || {
    std::env::var_os("MUD_KEEP_SIZED_CHECKED").is_some_and(|v| v == "1")
});
/// The overlay's size (`MUD_OVERLAY_SCALE`).
pub(crate) static OVERLAY_SCALE: LiveF32 = LiveF32::new("MUD_OVERLAY_SCALE", || {
    env_f32("MUD_OVERLAY_SCALE").filter(|v| (0.25..=4.0).contains(v)).unwrap_or(1.0)
});

/// The startup card (`MUD_STARTUP_CARD` if set; else what the menu
/// saved last; off by default: the user found it in the way). Saved when
/// changed in the menu.
pub(crate) static STARTUP_CARD: LiveBool = LiveBool::new("MUD_STARTUP_CARD", || {
    match std::env::var_os("MUD_STARTUP_CARD") {
        Some(v) => v != "0",
        None => crate::overlay::saved("startup_card").is_some_and(|v| v == "1"),
    }
});

fn startup_card_changed() {
    crate::overlay::save("startup_card", if STARTUP_CARD.get() { "1" } else { "0" });
}

/// How often, at most, the memory sweep makes a moment with nothing on the
/// card by waiting for everything sent (ms; `MUD_SWEEP_SETTLE_MS`, 1500
/// as before; 0: never, the sweep only when such a moment comes by itself).
/// With presents sent ahead nothing else brings one, and the wait drains
/// the card's queue: a measurable hitch each time
/// (`crate::host::sweep_waits`).
pub(crate) static SWEEP_SETTLE_MS: LiveF32 = LiveF32::new("MUD_SWEEP_SETTLE_MS", || {
    env_f32("MUD_SWEEP_SETTLE_MS").map_or(1500.0, |v| v.clamp(0.0, 60_000.0))
});
/// The memory sweep runs behind work still on the card, without making a
/// moment with nothing on it (`MUD_SWEEP_BEHIND`, on; `0`: as before,
/// such a moment made for it at most every [`SWEEP_SETTLE_MS`]). What it
/// lets go of is held by no list (a list keeps what it used until its work
/// has run) or goes by `crate::host::retire`.
pub(crate) static SWEEP_BEHIND: LiveBool = LiveBool::new("MUD_SWEEP_BEHIND", || {
    std::env::var("MUD_SWEEP_BEHIND").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});
/// A batch of argument clamps stays open past the title's waits when the
/// dispatches before them can only have written host copies other than the
/// batch's argument copies (`crate::draw`, `MUD_BATCH_PAST_WAITS=1`;
/// off: as before, every dispatch that can store to buffers ends it at the
/// next wait). Half the clamp passes of a frame, each a full wait on the
/// card, opened after such waits (recording of 2026-12-01 23:44).
pub(crate) static BATCH_PAST_WAITS: LiveBool = LiveBool::new("MUD_BATCH_PAST_WAITS", || {
    std::env::var("MUD_BATCH_PAST_WAITS").is_ok_and(|v| matches!(v.trim(), "1" | "on"))
});
/// The list that brings the copies in the card's memory up to date goes
/// in its submission's own call, first, and ends with their buffers back in
/// the common state (`crate::host`, `MUD_SYNC_IN_JOB`, on; `0`: as
/// before, in a call of its own once every submission handed to the send
/// stage is on the queue). On, the card waited 0.3-0.45 ms a frame less
/// between lists, each of the three times it was turned on (recording of
/// 2026-12-02 10:51, docs/gpu-plan.md A1).
pub(crate) static SYNC_IN_JOB: LiveBool = LiveBool::new("MUD_SYNC_IN_JOB", || {
    std::env::var("MUD_SYNC_IN_JOB").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});
/// A draw whose pipeline writes neither depth nor stencil takes its depth
/// target in the depth read state, with the shader read states, as a draw
/// with a read-only view does, and shaders read depth textures in both
/// read states (`crate::draw`, `MUD_DEPTH_READ_BOTH=1`; off: as before,
/// such a draw's target goes to the write state and back). The recording of
/// 2026-12-02 10:51 had ~110 moves a frame from depth write to shader read
/// and ~106 back (docs/gpu-plan.md A4).
pub(crate) static DEPTH_READ_BOTH: LiveBool = LiveBool::new("MUD_DEPTH_READ_BOTH", || {
    std::env::var("MUD_DEPTH_READ_BOTH").is_ok_and(|v| matches!(v.trim(), "1" | "on"))
});
/// The card is kept awake between submissions: a small job on a compute
/// queue of its own keeps its clocks up (`crate::host::awake`,
/// `MUD_CARD_AWAKE=1`, which the launcher gives; off otherwise). Task
/// Manager shows the card 100 % busy while it runs, and so does the
/// recording's card line: off, the card's own idle time shows.
pub(crate) static CARD_AWAKE: LiveBool = LiveBool::new("MUD_CARD_AWAKE", || {
    std::env::var("MUD_CARD_AWAKE").is_ok_and(|v| matches!(v.trim(), "1" | "on"))
});
/// Lists that draw the title's decoration bake (skin, tattoos, decals on
/// clothes) are translated at the title's calls, after what every list
/// handed over before them (`crate::list::thin`, from foxhound;
/// `MUD_THIN_BAKE`: `0` off, `1` after its own list only, `2` or unset
/// after all; on). Only with lists written down (`MUD_THIN=1`).
pub(crate) static THIN_BAKE: LiveBool = LiveBool::new("MUD_THIN_BAKE", || {
    std::env::var("MUD_THIN_BAKE").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});
/// Draws of foxhound's further bake programs
/// (`crate::draw::BAKE_MORE_SHADERS`) are bakes: the whole pass of textures
/// picked by index ahead of each, and in order (`MUD_BAKE_MORE=1`; off).
pub(crate) static BAKE_MORE: LiveBool = LiveBool::new("MUD_BAKE_MORE", || {
    std::env::var("MUD_BAKE_MORE").is_ok_and(|v| matches!(v.trim(), "1" | "on"))
});
/// Shaders read the table of view strides, sizes and addresses
/// (`mudskipper_shader::emit::SLOT_STRIDES`), which every buffer they pick from
/// the heap by an index goes through, from its twin in the card's memory
/// instead of the upload buffer in the PC's over PCIe
/// (`crate::descriptor::host::HostHeap::strides_read_gpu`,
/// `MUD_STRIDES_ON_CARD=1`; off; `0`: no twin made). Where the card has
/// no memory the CPU writes directly, nothing changes.
pub(crate) static STRIDES_ON_CARD: LiveBool = LiveBool::new("MUD_STRIDES_ON_CARD", || {
    std::env::var("MUD_STRIDES_ON_CARD").is_ok_and(|v| matches!(v.trim(), "1" | "on"))
});
/// The argument clamp passes read their tables of jobs from memory of the
/// card's own that the CPU writes directly (`crate::host::HostList::
/// card_scratch`, `MUD_CLAMP_TABLES_ON_CARD`, on; `0`: from the list's
/// upload memory in the PC's, across the bus, as before). A pass's first
/// read is its table's count and job, and the pass waits for it between two
/// full waits, ~200 times a frame. On, the passes took 0.80 ms a frame in
/// place of 1.12 (docs/render-cost-plan.md 7.4). Where the card has no such
/// memory, nothing changes.
pub(crate) static CLAMP_TABLES_ON_CARD: LiveBool = LiveBool::new("MUD_CLAMP_TABLES_ON_CARD", || {
    std::env::var("MUD_CLAMP_TABLES_ON_CARD").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});
/// Host lists of the game's into which nothing but state was recorded are
/// left out of their submission (`crate::host::lean`,
/// `MUD_SKIP_EMPTY_LISTS`, on; `0`: sent as before).
pub(crate) static SKIP_EMPTY_LISTS: LiveBool = LiveBool::new("MUD_SKIP_EMPTY_LISTS", || {
    std::env::var("MUD_SKIP_EMPTY_LISTS").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});
/// A host list's textures end in the state the list after them asked for
/// last, so that list's state list ahead of it often has nothing to do
/// (`crate::host::lean`, `MUD_PRELUDE_FOLD=1`; off: as before).
pub(crate) static PRELUDE_FOLD: LiveBool = LiveBool::new("MUD_PRELUDE_FOLD", || {
    std::env::var("MUD_PRELUDE_FOLD").is_ok_and(|v| matches!(v.trim(), "1" | "on"))
});
/// How many parts of the title's submissions the line's thread takes
/// together (`crate::host::joins`, `MUD_JOIN_PARTS`, 1: none).
pub(crate) static JOIN_PARTS: LiveF32 =
    LiveF32::new("MUD_JOIN_PARTS", || env_f32("MUD_JOIN_PARTS").map_or(1.0, |v| v.round().clamp(1.0, 64.0)));
/// At most how many lists the parts taken together hold
/// (`crate::host::joins`, `MUD_JOIN_LISTS`, 48).
pub(crate) static JOIN_LISTS: LiveF32 =
    LiveF32::new("MUD_JOIN_LISTS", || env_f32("MUD_JOIN_LISTS").map_or(48.0, |v| v.round().clamp(1.0, 1024.0)));
/// A wait for a memory value that another queue's part already in the line
/// writes takes that part along first (`crate::queue::behind`,
/// `MUD_JOIN_BORROW=1`; off).
pub(crate) static JOIN_BORROW: LiveBool =
    LiveBool::new("MUD_JOIN_BORROW", || std::env::var_os("MUD_JOIN_BORROW").is_some_and(|v| v == "1"));
/// Reads through another host copy of what a flight's copy put are done on
/// the card instead of waited for (`crate::host::card_steps::moves_on`,
/// `MUD_CARD_REFRESH=1`; off: the wait, as before). It acts only with
/// `MUD_CARD_STEPS` and the exact relay. Off by default as in the first
/// commit: Mudskipper(1) had made it on unless `0`, and since the 2026-12-06
/// evening merge it waits for its A/B on an AMD and an NVIDIA card (plan
/// rule 1).
pub(crate) static CARD_REFRESH: LiveBool = LiveBool::new("MUD_CARD_REFRESH", || {
    // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
    std::env::var("MUD_CARD_REFRESH").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});
/// What the title's indirect commands ran, read back for the recording's
/// GROUPS line (`crate::flash`, `MUD_READ_BACK_WORK=1`; off).
pub(crate) static READ_BACK_WORK: LiveBool =
    LiveBool::new("MUD_READ_BACK_WORK", || crate::switch::on("MUD_READ_BACK_WORK"));
/// F2's pictures: what the upscaler is given, kept while F2 records and
/// saved when it stops (`crate::overlay::pictures`, `MUD_REC_PICTURES=1`;
/// off).
pub(crate) static REC_PICTURES: LiveBool =
    LiveBool::new("MUD_REC_PICTURES", || crate::switch::on("MUD_REC_PICTURES"));
/// Which programs read and write the views the title's lighting passes use,
/// for the recording's READS lines (`crate::reads`, `MUD_READS_WATCH=1`;
/// off).
pub(crate) static READS_WATCH: LiveBool =
    LiveBool::new("MUD_READS_WATCH", || crate::switch::on("MUD_READS_WATCH"));
/// A small counter at the top left while playing: the frames shown, the
/// game's own with frame generation, and which makes the in-between ones
/// (`MUD_FPS_COUNTER` if set; else what the menu saved last; off).
/// Saved when changed in the menu. Not drawn while the full HUD (F3) is.
pub(crate) static FPS_COUNTER: LiveBool = LiveBool::new("MUD_FPS_COUNTER", || {
    match std::env::var_os("MUD_FPS_COUNTER") {
        Some(v) => v != "0",
        None => crate::overlay::saved("fps_counter").is_some_and(|v| v == "1"),
    }
});

/// Larp's start rows on Mudskipper (2026-12-07, plan UI-7): the mouse's
/// sensitivity and inversions and the HUD at start. Their code reads the
/// switches once at the start, so a change in the menu is kept (the overlay
/// settings) and set as the switch at the next start, unless the switch is
/// set ([`crate::overlay::export_start_rows`]).
pub(crate) static MOUSE_SENS: LiveF32 =
    LiveF32::new("MUD_MOUSE_SENS", || env_f32("MUD_MOUSE_SENS").filter(|v| v.is_finite() && *v > 0.0).unwrap_or(1.0));
pub(crate) static MOUSE_INVERT_Y: LiveBool = LiveBool::new("MUD_MOUSE_INVERT_Y", || crate::switch::on("MUD_MOUSE_INVERT_Y"));
pub(crate) static WHEEL_INVERT: LiveBool = LiveBool::new("MUD_MAP_WHEEL_INVERT", || crate::switch::on("MUD_MAP_WHEEL_INVERT"));
pub(crate) static PANEL_AT_START: LiveBool = LiveBool::new("MUD_PANEL", || crate::switch::on("MUD_PANEL"));

/// Larp's button-icon and DualSense-trigger start rows on Mudskipper
/// (2026-12-07, plan UI-7): a step each, named in the row's text, kept as
/// the switch's value (`MUD_PROMPTS`, `MUD_DS_TRIGGERS`) for the next start.
pub(crate) const PROMPTS: [&str; 4] = ["auto", "xbox", "playstation", "keys"];
pub(crate) const DS_TRIGGERS: [&str; 3] = ["auto", "1", "0"];

fn step_of(var: &str, steps: &[&str]) -> f32 {
    let value = std::env::var(var).ok().map(|v| v.trim().to_ascii_lowercase());
    value.and_then(|v| steps.iter().position(|s| *s == v)).unwrap_or(0) as f32
}

fn step_value(steps: &[&'static str], at: f32) -> &'static str {
    steps[(at.max(0.0).round() as usize).min(steps.len() - 1)]
}

pub(crate) static PROMPTS_STEP: LiveF32 = LiveF32::new("MUD_PROMPTS", || step_of("MUD_PROMPTS", &PROMPTS));
pub(crate) static DS_TRIGGERS_STEP: LiveF32 = LiveF32::new("MUD_DS_TRIGGERS", || step_of("MUD_DS_TRIGGERS", &DS_TRIGGERS));

fn prompts_changed() {
    crate::overlay::save("prompts", step_value(&PROMPTS, PROMPTS_STEP.get()));
}

fn ds_triggers_changed() {
    crate::overlay::save("ds_triggers", step_value(&DS_TRIGGERS, DS_TRIGGERS_STEP.get()));
}

fn mouse_sens_changed() {
    crate::overlay::save("mouse_sens", &format!("{}", MOUSE_SENS.get()));
}

fn mouse_invert_y_changed() {
    crate::overlay::save("mouse_invert_y", if MOUSE_INVERT_Y.get() { "1" } else { "0" });
}

fn wheel_invert_changed() {
    crate::overlay::save("wheel_invert", if WHEEL_INVERT.get() { "1" } else { "0" });
}

fn panel_at_start_changed() {
    crate::overlay::save("panel_at_start", if PANEL_AT_START.get() { "1" } else { "0" });
}

fn fps_counter_changed() {
    crate::overlay::save("fps_counter", if FPS_COUNTER.get() { "1" } else { "0" });
}

/// FSR frame generation (`crate::framegen`): `MUD_FSR_FRAMEGEN` if set;
/// else what the menu saved last; off by default. It switches live once the
/// swap chain is FFX's (made at the start when asked for and the DLL is
/// there); otherwise a change applies at the next start. Saved when changed
/// in the menu.
pub(crate) static FRAMEGEN: LiveBool = LiveBool::new("MUD_FSR_FRAMEGEN", crate::framegen::asked);
/// Frame generation's in-between frames made by motion search of our own
/// (`crate::interp`, the user's "Playstation Window"), in place of FSR's
/// interpolation, inside the same swap chain (`MUD_FRAMEGEN_MOTION=1`;
/// off). No longer offered in the launcher or the menu (the user,
/// 2026-12-04: the game's motion vectors are better); with
/// [`FRAMEGEN_VECTORS`] on, that is used first.
pub(crate) static FRAMEGEN_MOTION: LiveBool =
    LiveBool::new("MUD_FRAMEGEN_MOTION", || crate::switch::on("MUD_FRAMEGEN_MOTION"));
/// With [`FRAMEGEN_MOTION`]: the motion is the game's own (its motion vectors
/// and depth as the upscaler had them), not searched for in the pictures
/// (`MUD_FRAMEGEN_GAME_MOTION`; on, `0` or `off`: the search). Searched,
/// the in-between frames looked bad in the game.
pub(crate) static FRAMEGEN_GAME_MOTION: LiveBool = LiveBool::new("MUD_FRAMEGEN_GAME_MOTION", || {
    std::env::var("MUD_FRAMEGEN_GAME_MOTION").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});

/// Frame generation's in-between frames by the new method (`crate::interp`,
/// `docs/framegen-plan.md`): moved along the game's own motion vectors to
/// the in-between time, blended by time, the HUD kept still; FSR's
/// interpolation for frames without the game's motion (menus). The only
/// way offered in the launcher and the menu since 2026-12-04, so on by
/// default (`MUD_FRAMEGEN_VECTORS`; `0` or `off`: FSR's interpolation, or
/// [`FRAMEGEN_MOTION`] when that is set).
pub(crate) static FRAMEGEN_VECTORS: LiveBool = LiveBool::new("MUD_FRAMEGEN_VECTORS", || {
    std::env::var("MUD_FRAMEGEN_VECTORS").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});

/// How many frames are shown for each of the game's with frame generation
/// on (`MUD_FRAMEGEN_TIMES`, 2 to 4; 2). 2: one in-between frame, which
/// FFX's swap chain paces. 3: two in-between frames of ours, made together
/// at the game's present and shown by a thread of ours a third of the
/// game's frame time apart (`crate::host::multi`); 4: three, a quarter
/// apart (as larp's `mvfg.rs`). 3 and 4 need our in-between frames
/// ([`FRAMEGEN_VECTORS`]), else 2.
pub(crate) static FRAMEGEN_TIMES: LiveF32 = LiveF32::new("MUD_FRAMEGEN_TIMES", || {
    env_f32("MUD_FRAMEGEN_TIMES").map_or(2.0, |v| v.clamp(2.0, 4.0).round())
});

/// With [`FRAMEGEN_VECTORS`]: depth checks (`docs/framegen-plan.md`, FG3):
/// where the last frame saw another surface, this frame alone; where this
/// frame hides what the last one saw, the last one alone; else both blended
/// (`MUD_FRAMEGEN_DEPTH`; on, `0` or `off`: both blended everywhere, as
/// FG2 made them, with ghosts around moving things).
pub(crate) static FRAMEGEN_DEPTH: LiveBool = LiveBool::new("MUD_FRAMEGEN_DEPTH", || {
    std::env::var("MUD_FRAMEGEN_DEPTH").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});
/// With [`FRAMEGEN_DEPTH`]: motion checks too (`docs/framegen-plan.md`,
/// FG3c): the last frame's surface counts as this frame's only if its motion
/// agrees as well as its depth, as the car the camera follows and the road
/// just behind it are as near as each other but never move alike
/// (`MUD_FRAMEGEN_SAME_MOTION`; on, `0` or `off`: depth alone, as FG3).
pub(crate) static FRAMEGEN_SAME_MOTION: LiveBool = LiveBool::new("MUD_FRAMEGEN_SAME_MOTION", || {
    std::env::var("MUD_FRAMEGEN_SAME_MOTION").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});
/// With [`FRAMEGEN_VECTORS`]: the edge light correction
/// (`docs/framegen-plan.md`, FG3d): the picture's own darkening fixed to the
/// screen (a vignette) fitted from the surfaces both frames see, and each
/// moved pixel made as bright as at its new place, so the in-between frames'
/// edges don't flash (`MUD_FRAMEGEN_EDGE_LIGHT`; on, `0` or `off`: moved
/// as they are, as FG3c). The fit needs the depth checks.
pub(crate) static FRAMEGEN_EDGE_LIGHT: LiveBool = LiveBool::new("MUD_FRAMEGEN_EDGE_LIGHT", || {
    std::env::var("MUD_FRAMEGEN_EDGE_LIGHT").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});
/// With [`FRAMEGEN_DEPTH`]: picture checks (`docs/framegen-plan.md`, FG3e):
/// where both frames are blended but what they show along the game's motion
/// differs (a shadow moving with its car over a road that does not, a car's
/// lights and their glow), the motion among its own, none and the largest
/// around whose two pictures agree best, or this frame alone, instead of two
/// half-bright copies (`MUD_FRAMEGEN_PICTURE`; on, `0` or `off`: blended
/// along the game's motion as FG3d).
pub(crate) static FRAMEGEN_PICTURE: LiveBool = LiveBool::new("MUD_FRAMEGEN_PICTURE", || {
    std::env::var("MUD_FRAMEGEN_PICTURE").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});
/// With [`FRAMEGEN_DEPTH`]: where what this frame shows has left the picture
/// (the bands at the bottom and sides while driving), the last frame moved by
/// this frame's motion at the picture's edge, not by its own, so the band
/// meets the rest without a seam when the motion speeds up
/// (`docs/framegen-plan.md`, FG3e; `MUD_FRAMEGEN_EDGE_MOTION`; on, `0` or
/// `off`: by the last frame's own motion, as FG3d).
pub(crate) static FRAMEGEN_EDGE_MOTION: LiveBool = LiveBool::new("MUD_FRAMEGEN_EDGE_MOTION", || {
    std::env::var("MUD_FRAMEGEN_EDGE_MOTION").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});
/// With [`FRAMEGEN_DEPTH`]: the motion path
/// (`docs/framegen-edges-wheels.md`, step 1): where both frames are blended,
/// and in the edge band, the samples moved along the curve this frame's motion
/// and the last frame's make (a surface speeding up as it nears the camera, or
/// turning), at most 3 pixels, instead of a straight line
/// (`MUD_FRAMEGEN_PATH`; on by default since the user's drive of 2026-12-10 (it doubles, smooth, no ghosting); `0` or `off` turns it off, as the
/// MVFG plan of 2026-12-09 says for every new rule: set and not `0` or `off`, on).
pub(crate) static FRAMEGEN_PATH: LiveBool = LiveBool::new("MUD_FRAMEGEN_PATH", || {
    std::env::var("MUD_FRAMEGEN_PATH").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});
/// With [`FRAMEGEN_DEPTH`]: stencil classes (`docs/framegen-edges-wheels.md`,
/// step 2): the depth buffer's stencil bits [`FRAMEGEN_STENCIL_MASK`] make a
/// class (as the game's cars); a class's surface is blended only with the same
/// class in the last frame and only where its pictures agree closely, else the
/// nearer real frame whole (a wheel's spokes in one place, not two)
/// (`MUD_FRAMEGEN_STENCIL`; on by default since the user's drive of 2026-12-10 (it doubles, smooth, no ghosting); `0` or `off` turns it off: set and not
/// `0` or `off`, on; nothing without a mask).
pub(crate) static FRAMEGEN_STENCIL: LiveBool = LiveBool::new("MUD_FRAMEGEN_STENCIL", || {
    std::env::var("MUD_FRAMEGEN_STENCIL").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});
/// The stencil bits that make a class for [`FRAMEGEN_STENCIL`], as read off
/// debug view 6 (`MUD_FRAMEGEN_STENCIL_MASK`, 0 to 255, decimal or `0x`
/// hex; 0 none). 255 by default, every bit, until the game's car bits are
/// known (2026-12-07, unrecorded).
pub(crate) static FRAMEGEN_STENCIL_MASK: LiveF32 = LiveF32::ranged(
    "MUD_FRAMEGEN_STENCIL_MASK",
    || std::env::var("MUD_FRAMEGEN_STENCIL_MASK").ok().and_then(|v| parse_mask(&v)).map_or(255.0, f32::from),
    0.0,
    255.0,
);

/// A stencil mask: decimal or `0x` hex, 0 to 255.
fn parse_mask(v: &str) -> Option<u8> {
    let v = v.trim();
    match v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
        Some(hex) => u8::from_str_radix(hex, 16).ok(),
        None => v.parse().ok(),
    }
}

/// With [`FRAMEGEN_VECTORS`]: the reactive and transparency masks the game
/// gives the upscaler (`docs/framegen-edges-wheels.md`, step 3): a reactive
/// point's blend (sparks, light flares, glass) pulled toward the nearer real
/// frame by how reactive it is, instead of two half-bright copies along the
/// motion of what is behind it (`MUD_FRAMEGEN_REACTIVE`; on by default since
/// the user's drive of 2026-12-10; `0` or `off` turns it off: set and not `0` or `off`, on).
pub(crate) static FRAMEGEN_REACTIVE: LiveBool = LiveBool::new("MUD_FRAMEGEN_REACTIVE", || {
    std::env::var("MUD_FRAMEGEN_REACTIVE").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});

/// With [`FRAMEGEN_VECTORS`] and the picture checks: stricter blending with
/// speed (the MVFG plan of 2026-12-09, G4 and G8,
/// `docs/framegen-edges-wheels.md`). The picture checks' bar for blending
/// falls from 0.35 at 16 render pixels a frame to 0.12 at 96 and over, and
/// is 0.12 where the depth steps within a pixel (a pole, a sign); above it
/// one real frame is shown whole, so a fast surface shows sharp, never as
/// two half-bright copies (`MUD_FRAMEGEN_SPEED_STRICT`; on by default since
/// the user's drive of 2026-12-10; `0` or `off` turns it off: set and not `0` or `off`, on).
pub(crate) static FRAMEGEN_SPEED_STRICT: LiveBool = LiveBool::new("MUD_FRAMEGEN_SPEED_STRICT", || {
    std::env::var("MUD_FRAMEGEN_SPEED_STRICT").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});

/// With [`FRAMEGEN_VECTORS`]'s depth checks: where neither real frame lands
/// (the area opening behind a fast car), the frame that sees the background
/// there moved by the tile's farthest surface's motion, not the nearer one
/// unmoved (a strip out of place, seen as a ghost trail) (the MVFG plan of
/// 2026-12-09, G5; `MUD_FRAMEGEN_BACKFILL`; off by default until the user's
/// drive: set and not `0` or `off`, on).
pub(crate) static FRAMEGEN_BACKFILL: LiveBool = LiveBool::new("MUD_FRAMEGEN_BACKFILL", || {
    std::env::var("MUD_FRAMEGEN_BACKFILL").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});

/// With [`FRAMEGEN_VECTORS`]: where a tile around moves more than a tile a
/// frame, the next ring of 16 tiles' motions tried too and up to 6 steps,
/// not 3, so fast things land (the MVFG plan of 2026-12-09, G3;
/// `MUD_FRAMEGEN_WIDE_SEARCH`; on by default since the user's drive of 2026-12-10 (it doubles, smooth, no ghosting); `0` or `off` turns it off: set
/// and not `0` or `off`, on).
pub(crate) static FRAMEGEN_WIDE_SEARCH: LiveBool = LiveBool::new("MUD_FRAMEGEN_WIDE_SEARCH", || {
    std::env::var("MUD_FRAMEGEN_WIDE_SEARCH").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});

/// Even pacing of our presenting thread (`host::multi`; 3x, 4x, and 2x with
/// `MUD_FG_OWN_PACER`): in-between frames at exact even steps of the game's
/// frame time (a steady timeline, a high-resolution timer), late ones
/// dropped (the MVFG plan of 2026-12-09, G7; `MUD_FRAMEGEN_EVEN_PACE`; off
/// by default: on the lane, `MUD_FRAMEGEN_ASYNC`, the ready-first pacing the
/// user drove with on 2026-12-10 applies anyway).
pub(crate) static FRAMEGEN_EVEN_PACE: LiveBool = LiveBool::new("MUD_FRAMEGEN_EVEN_PACE", || crate::switch::on("MUD_FRAMEGEN_EVEN_PACE"));

/// With [`FRAMEGEN_VECTORS`]: the stash's depth as log2 of nearness, not the
/// depth itself, in its half float: precise far away, where the depth's own
/// half float runs out and the same-surface check fails or passes wrongly
/// on the background seen at speed (the MVFG plan of 2026-12-09, G2, done
/// without the extra R32F texture; `MUD_FRAMEGEN_DEPTH_LOG`; on by default
/// since the user's drive of 2026-12-10; `0` or `off` turns it off: set and not `0` or `off`, on).
pub(crate) static FRAMEGEN_DEPTH_LOG: LiveBool = LiveBool::new("MUD_FRAMEGEN_DEPTH_LOG", || {
    std::env::var("MUD_FRAMEGEN_DEPTH_LOG").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});

/// With [`FRAMEGEN_VECTORS`]'s depth checks: the perspective-correct place
/// at time t. A surface nearing the camera speeds up on the screen, so it is
/// not t of the way along a straight line; with view depth ~ 1 / nearness
/// at both ends, the blend ((1 - t) z_B x_B + t z_C x_C) / ((1 - t) z_B +
/// t z_C), as an offset of both samples (with the path's at most 8 pixels)
/// (the MVFG plan of 2026-12-09, G1; `MUD_FRAMEGEN_PERSPECTIVE`; on by
/// default since the user's drive of 2026-12-10; `0` or `off` turns it off: set and not `0` or `off`, on).
pub(crate) static FRAMEGEN_PERSPECTIVE: LiveBool = LiveBool::new("MUD_FRAMEGEN_PERSPECTIVE", || {
    std::env::var("MUD_FRAMEGEN_PERSPECTIVE").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});

/// With [`FRAMEGEN_VECTORS`]'s picture checks: three real frames. The frame
/// before the last one (A) is kept as the last one (B) is (one more picture
/// at the frame's size, made when this is on at the start), and where B and
/// this frame (C) disagree along a surface's motion and one real frame is
/// shown whole, it is the one A agrees with, not simply the nearer: the other
/// saw something else there, a ghost's source (the MVFG plan of 2026-12-09,
/// section 3; its curve through A, B and C is `MUD_FRAMEGEN_PATH`'s;
/// `MUD_FRAMEGEN_THREE`; on by default since the user's drive of 2026-12-10 (it doubles, smooth, no ghosting); `0` or `off` turns it off: set and not
/// `0` or `off`, on).
pub(crate) static FRAMEGEN_THREE: LiveBool = LiveBool::new("MUD_FRAMEGEN_THREE", || {
    std::env::var("MUD_FRAMEGEN_THREE").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});

/// With [`FRAMEGEN_VECTORS`]'s depth checks: camera cuts the game does not
/// flag (replays, camera switches). Once per in-between frame a small pass
/// over a 32 x 18 grid judges a cut when most points are not the surface
/// their motion says they were, or the mean motion passes a quarter of the
/// picture or jumps past four times the last frame's; the in-between frame
/// is then the nearer real frame whole, not a blend of two shots (the MVFG
/// plan of 2026-12-09, G6; `MUD_FRAMEGEN_CUT_DETECT`; on by default since
/// the user's drive of 2026-12-10; `0` or `off` turns it off: set and not `0` or `off`, on).
pub(crate) static FRAMEGEN_CUT_DETECT: LiveBool = LiveBool::new("MUD_FRAMEGEN_CUT_DETECT", || {
    std::env::var("MUD_FRAMEGEN_CUT_DETECT").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
});

/// A debug view in place of our in-between frames (`crate::interp`), and
/// only the generated frames shown while it is on (`MUD_FRAMEGEN_VIEW`;
/// 0 off): 1 the game's motion as colour (its direction the hue, its length
/// the brightness, 32 pixels white), 2 its depth (near bright), 3 the HUD
/// (where this frame and its HUD-less picture differ, red), 4 this frame
/// against the last one moved by the motion (dark where they match: the
/// motion is read right), 5 with the new method ([`FRAMEGEN_VECTORS`]) how
/// each point of its in-between frames was made (green both frames, blue this
/// one alone, red the last one alone, yellow neither, cyan blended along the
/// motion path), 6 the stencil bits (each its own hue, a legend of the 8 bits
/// at the top left) and reactive level (white) the stash keeps, with what the
/// game hands over on the fps counter's line.
pub(crate) static FRAMEGEN_VIEW: LiveF32 = LiveF32::new("MUD_FRAMEGEN_VIEW", || {
    env_f32("MUD_FRAMEGEN_VIEW").map_or(0.0, |v| v.clamp(0.0, 7.0).round())
});

fn framegen_changed() {
    crate::overlay::save("fsr_framegen", if FRAMEGEN.get() { "1" } else { "0" });
}

/// The window is made as the switch says, on its thread.
fn borderless_changed() {
    #[cfg(windows)]
    crate::window_mode::borderless_changed();
}

/// The menu's Cheats tab (`MUD_CHEATS` if set; else what the menu saved
/// last; off by default). Saved when changed in the menu.
pub(crate) static CHEATS: LiveBool = LiveBool::new("MUD_CHEATS", || match std::env::var_os("MUD_CHEATS") {
    Some(v) => v != "0",
    None => crate::overlay::saved("cheats").is_some_and(|v| v == "1"),
});

fn cheats_changed() {
    crate::overlay::save("cheats", if CHEATS.get() { "1" } else { "0" });
}

/// What kind of value an entry has.
pub(crate) enum Kind {
    Bool(&'static LiveBool),
    /// With its range, the decimals shown and its unit ("ms", "×", "m"; ""
    /// for none).
    Number { value: &'static LiveF32, min: f32, max: f32, decimals: usize, unit: &'static str },
}

/// A switch the menu can change.
pub(crate) struct Entry {
    pub(crate) group: &'static str,
    /// What the menu calls it.
    pub(crate) label: &'static str,
    /// One or two sentences, shown when the pointer rests on it.
    pub(crate) description: &'static str,
    pub(crate) kind: Kind,
    /// Run after a change (makes it take effect where a read alone does not).
    pub(crate) apply: Option<fn()>,
}

impl Entry {
    pub(crate) fn name(&self) -> &'static str {
        match self.kind {
            Kind::Bool(b) => b.name,
            Kind::Number { value, .. } => value.name,
        }
    }

    /// Back to what the run started with.
    pub(crate) fn reset(&self) {
        match self.kind {
            Kind::Bool(b) => b.set(b.start()),
            Kind::Number { value, .. } => value.set(value.start()),
        }
        if let Some(apply) = self.apply {
            apply();
        }
    }

    /// Whether it differs from what the run started with.
    pub(crate) fn changed(&self) -> bool {
        match self.kind {
            Kind::Bool(b) => b.get() != b.start(),
            Kind::Number { value, .. } => value.get() != value.start(),
        }
    }
}

fn frame_interval_changed() {
    crate::frame::interval_changed();
}

const fn number(value: &'static LiveF32, min: f32, max: f32, decimals: usize, unit: &'static str) -> Kind {
    Kind::Number { value, min, max, decimals, unit }
}

/// The switches the menu can change, in the order shown.
pub(crate) fn entries() -> &'static [Entry] {
    // (82: HDR's two rows removed, Round 5 R5-5, 2026-12-07.)
    static ENTRIES: [Entry; 82] = [
        // Larp's start rows (2026-12-07, plan UI-7): taken at the next start.
        Entry {
            group: "Controls",
            label: "Mouse sensitivity",
            description: "How far the camera turns for the mouse's movement (1 as before). Taken at the next start.",
            kind: number(&MOUSE_SENS, 0.25, 3.0, 2, "×"),
            apply: Some(mouse_sens_changed),
        },
        Entry {
            group: "Controls",
            label: "Invert mouse Y axis",
            description: "Moving the mouse forward looks down. Taken at the next start.",
            kind: Kind::Bool(&MOUSE_INVERT_Y),
            apply: Some(mouse_invert_y_changed),
        },
        Entry {
            group: "Controls",
            label: "Invert mouse wheel",
            description: "The wheel zooms the map the other way. Taken at the next start.",
            kind: Kind::Bool(&WHEEL_INVERT),
            apply: Some(wheel_invert_changed),
        },
        Entry {
            group: "Controls",
            label: "Button icons",
            description: "Which button pictures the game shows: 0 by the pad connected (auto), 1 Xbox, 2 PlayStation, 3 keyboard keys. Taken at the next start.",
            kind: number(&PROMPTS_STEP, 0.0, 3.0, 0, ""),
            apply: Some(prompts_changed),
        },
        Entry {
            group: "Controls",
            label: "DualSense adaptive triggers",
            description: "Sends the game's trigger effects and trigger rumble to a DualSense: 0 when one is connected (auto), 1 on, 2 off. Taken at the next start.",
            kind: number(&DS_TRIGGERS_STEP, 0.0, 2.0, 0, ""),
            apply: Some(ds_triggers_changed),
        },
        Entry {
            group: "Overlay",
            label: "Performance panel at start (F3)",
            description: "Shows the HUD from the start; F3 still shows or hides it. Taken at the next start.",
            kind: Kind::Bool(&PANEL_AT_START),
            apply: Some(panel_at_start_changed),
        },
        Entry {
            group: "Lighting",
            label: "Indirect light",
            description: "The stand-in for the traced indirect light: the estimate's share, or the constant. 0 leaves the title's own output. F6 / Shift+F6 step it.",
            // F6 / Shift+F6 since 2026-12-07 (F7 is first person, decision UI-D4).
            kind: number(&AMBIENT_LEVEL, 0.0, 3.0, 2, "×"),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Our indirect light",
            description: "Our own indirect light (steps R3a to R3c): 1 puts it in the left half of the picture, left of a bright line, with the light as it is now in the right half; 2 puts it everywhere, the game's own lighting passes still running (the frame costs ours on top); 3 puts it everywhere in place of the game's: the game's screen probes and final gathers run only one frame in a few (Light probe update interval, below), which saves their time. 0 off. It bounces the light of what is on screen off nearby surfaces (with their shadowing) and takes the stand-in's estimate for what is further away, so it needs the stand-in (Indirect light above 0); without it, 3 leaves nothing out. Off by default (on by default for a while, taken back: dark areas looked worse). Live.",
            kind: number(&OUR_LIGHT, 0.0, 3.0, 0, ""),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Light probe update interval",
            description: "With Our indirect light at 3: the game's screen probes (all their passes before the resolve) and its final gathers run one frame in this many and are left out in the others; ours is the indirect light every frame. Odd: an even number counts as the odd one above. 1 runs them every frame (nothing saved). The game's resolve and everything else still run every frame; what only the probes keep up (the probe light skin and leaves let through, the resolve's inputs, the reflections' hints from it) is up to this many frames old, twice that for what the game alternates frame by frame. 5 by default. Live.",
            kind: number(&OUR_LIGHT_EVERY, 1.0, 15.0, 0, ""),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Indirect light floor",
            description: "The least indirect light the estimate leaves anywhere: lifts what direct light alone leaves black indoors; out of doors the game's own light, above it, stays. 0: off. Needs the estimate (MUD_AMBIENT=<share>).",
            kind: number(&AMBIENT_FLOOR, 0.0, 1.0, 2, ""),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Floor by bright light",
            description: "The indirect light floor is bounded by the screen's bright light (its brightest few cells) instead of its mean. Indoors by day the mean is the dark room around the windows, which kept the floor far below its setting. Off: by the mean, as before.",
            kind: Kind::Bool(&AMBIENT_FLOOR_BRIGHT),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Real camera",
            description: "Read each view's near plane and vertical field of view from the game's view constants. Off: fixed 0.1 m and 0.45 as before.",
            kind: Kind::Bool(&AMBIENT_CAMERA),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Crease shading",
            description: "Darken the stand-in's light in corners and creases, from the scene's depth (F8).",
            kind: Kind::Bool(&AMBIENT_SHADED),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Crease strength",
            description: "How dark creases get.",
            kind: number(&AMBIENT_STRENGTH, 0.0, 3.0, 2, "×"),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Crease radius",
            description: "How far around a point creases are looked for.",
            kind: number(&AMBIENT_RADIUS, 0.05, 3.0, 2, "m"),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Air glow limit",
            description: "The most the air scatters, as a multiple of the light around (the brown veil at sunset). 0 keeps the title's.",
            kind: number(&AMBIENT_AIR, 0.0, 8.0, 2, "×"),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Glass and smoke limit",
            description: "Bounds the alpha light froxels indoors (glass, smoke, particles, haze) to this multiple of the light around, leaving outdoors, windows and zeros alone. 0 keeps the title's.",
            kind: number(&AMBIENT_ALPHA, 0.0, 8.0, 2, "×"),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Light settle time",
            description: "How fast the light around follows when you walk in or out. 0: a fixed share a frame, as before.",
            kind: number(&AMBIENT_SETTLE_MS, 0.0, 5000.0, 0, "ms"),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Instant change above",
            description: "A change of the light around by more than this factor is taken at once, as a new room is. 0: never.",
            kind: number(&AMBIENT_JUMP, 0.0, 20.0, 1, "×"),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Reflection stand-in",
            description: "Without traced rays reflections show the sky, indoors too. Above 0, what a surface reflects is held near the light the estimate has for the reflected direction (where that way is sky, the title's stays). 0 leaves the title's reflections. Needs the indirect light's estimate.",
            kind: number(&REFLECT_LEVEL, 0.0, 3.0, 2, "×"),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Glass reflections",
            description: "Bounds reflections in glass indoors (windows, windscreens, bottles) using the same estimate and sky-lit test as opaque reflections. 0 keeps the title's.",
            kind: number(&REFLECT_GLASS, 0.0, 3.0, 2, "×"),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Water reflections",
            description: "Bounds sky reflections in covered water (under bridges, piers, indoor pools) using the same estimate and sky-lit test as opaque reflections. 0 keeps the title's.",
            kind: number(&REFLECT_WATER, 0.0, 3.0, 2, "×"),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Pre-denoise ray misses",
            description: "Bounds missed reflection rays right after CS_RayMiss (1280x720) before spatial and temporal denoising using each ray's own packed direction. Better normals on curved glass and water. 0 disables.",
            kind: number(&REFLECT_RAYMISS, 0.0, 3.0, 2, "×"),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Off-screen local lights",
            description: "Adds nearby behind-camera lamps and signs from the title's uploaded light list into the ambient estimate so rooms stay warm when lamps leave the screen. 0 disables.",
            kind: number(&AMBIENT_LIGHTS, 0.0, 3.0, 2, "×"),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Secondary views",
            description: "Fills black probe misses and bounds indoor sky spikes in views where screen probes do not run (pause menu, wardrobe, mirrors). 0 leaves the title's.",
            kind: number(&AMBIENT_SECONDARY, 0.0, 3.0, 2, "×"),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Laser depth collisions",
            description: "Marches weapon laser sights against cached scene depth so beams stop at walls and obstacles instead of passing through geometry.",
            kind: Kind::Bool(&LASER_DEPTH),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Particle depth collisions",
            description: "Bounces ray-traced GPU particles (sparks, debris) off cached scene depth instead of passing through floors and walls.",
            kind: Kind::Bool(&PARTICLE_DEPTH),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Reflection limit",
            description: "The most a surface reflects, as a multiple of the light from the reflected direction. Lower: duller floors indoors.",
            kind: number(&REFLECT_MOST, 0.0, 10.0, 2, "×"),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Reflection floor",
            description: "What is darker than this share of the light from the reflected direction is raised to it (reflections left black). 0: none.",
            kind: number(&REFLECT_LEAST, 0.0, 2.0, 2, "×"),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Reflections: sky-lit test",
            description: "A view keeps the title's sky in its reflections (as out of doors) only where the game's own diffuse light is the sky's. Off: a room whose lamps light the screen, or with a window, may count as out of doors, and smooth surfaces there (eyes, glossy floors) reflect the sky.",
            kind: Kind::Bool(&REFLECT_SKYLIT),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Local outdoors gate",
            description: "Evaluate the outdoors and sky-lit gate per place from local diffuse light instead of a single whole-view median, so tunnel mouths, open garages and under-bridge water stay bounded while daylight outside stays untouched.",
            kind: Kind::Bool(&AMBIENT_LOCAL_GATE),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Reflections below the horizon",
            description: "Out of doors, without ray tracing the game's reflections show the sky whichever way they point, so a shiny surface facing down (a painted girder under a bridge, a car's lower side) takes the sky's blue. On the console such a reflection meets the ground or the road. Above 0 it goes toward the light around it instead (1: all the way), never brighter than the game's. 0, off, as before. Costs a little: every pixel's reflection is looked at, out of doors too. Live.",
            kind: number(&REFLECT_BELOW, 0.0, 1.0, 2, ""),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Missed rays indoors: room light",
            description: "In a room with no sky in view for a while, the light the game's rays bring back when they find nothing (with ray tracing off, all of them: the sky's) is bounded by the room's light too, as the reflections are. A test for the sky-coloured sheen on beds and floors at low angles. If a view of a bare wall goes dark with it on, turn it off.",
            kind: Kind::Bool(&REFLECT_RAYMISS_ROOM),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Indoor light limit",
            description: "Indoors, the game's own indirect light is at most this many times the stand-in's estimate of the room's light. Beside windows the game lets in the sky's light, 4 to 6 times the room's, and a red bed showed white. Lower: darker, calmer surfaces by windows; 0: as before (up to 4 times the view's typical light).",
            kind: number(&AMBIENT_INDOOR_MOST, 0.0, 4.0, 2, "×"),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Floor keeps the room's light",
            description: "In a room, the indirect light floor remembers the brightest light of the last seconds, so turning to a bare wall does not let the room fall to black. Off: the floor follows what is on screen now, as before.",
            kind: Kind::Bool(&AMBIENT_FLOOR_KEEP),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Indoor shading",
            description: "Indoors, the game's own light (the same sky light on every surface while ray tracing is off) and the light floor shaded: darker in creases, corners and under things, on surfaces facing away from the windows' light and away from the windows, brighter facing them and near them. 0: flat, as before; 1: fully; above 1 (up to 3) with more contrast still. Works with Crease strength and Crease radius.",
            kind: number(&AMBIENT_SHADE_INDOORS, 0.0, 3.0, 2, ""),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Outdoor shading",
            description: "Out of doors, the game's own light in the shade (the same sky light on every surface while ray tracing is off) darker in creases, corners, at the feet of walls and under cars and overhangs. Sunlight is left alone. 0: flat, as before; 0.5 (the default): half; 1: fully; above 1 (up to 3) with more contrast still. Works with Crease strength and Crease radius.",
            kind: number(&AMBIENT_SHADE_OUTDOORS, 0.0, 3.0, 2, ""),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Indoors when no sky is seen",
            description: "A view with no sky in it for a few seconds counts as a room: its dark corners get the indirect light floor and its floors stop reflecting the sky. Rooms lit by a sunset through their windows counted as out of doors. A moment of sky in view counts as out of doors again. Off: as before.",
            kind: Kind::Bool(&AMBIENT_SKY_MEMORY),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Reflections: room only indoors",
            description: "Indoors, the reflection limit is lifted only where the reflected direction meets the sky on screen, not by sky near the place in any direction or by windows high in the view, and the limit is set by the room's own light, not by the sky light the game's missed rays bring in. Beds and floors beside windows showed the sky's speckled blue-white. Off: as before.",
            kind: Kind::Bool(&REFLECT_ROOM),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Readout at the center",
            description: "Shows what the indirect light and the reflections decided for the pixel at the center of the screen: whether the view or the place counted as out of doors, the sky the reflection kept, the bound, the floor. Aim the centre at a surface that looks wrong.",
            kind: Kind::Bool(&AMBIENT_READOUT),
            apply: None,
        },
        Entry {
            group: "Lighting",
            label: "Indoor sky in reflections",
            description: "With \"Reflections: room only indoors\": how much of the sky a reflection pointing at a window keeps. 0: none (the room's light); 1: all of it. Rough floors and furniture facing windows showed a speckled white sky with all of it.",
            kind: number(&REFLECT_INDOOR_SKY, 0.0, 1.0, 2, ""),
            apply: None,
        },
        Entry {
            group: "Frame pacing",
            label: "Free memory without waiting",
            description: "Unused memory is freed once a second while the graphics card is still busy, without waiting for everything sent to it: what is freed is held by nothing the card still runs. Off: as before, a full wait at most as often as the setting below, each a hitch. On by default. Live.",
            kind: Kind::Bool(&SWEEP_BEHIND),
            apply: None,
        },
        Entry {
            group: "Frame pacing",
            label: "Keep the card awake",
            description: "Between the game's submissions the card would stand idle for a millisecond or two, many times a frame, and the driver lowers its clocks for that: a small job on a queue of its own keeps them up. While it runs, Task Manager and the recording show the card 100 % busy even on a menu. Turn off mid-recording to compare the frame rate, and to see how long the card really stands idle. On when the launcher gives it. Live.",
            kind: Kind::Bool(&CARD_AWAKE),
            apply: None,
        },
        Entry {
            group: "Frame pacing",
            label: "Fewer argument clamp passes",
            description: "A batch of the game's draw arguments, checked on the graphics card before draws read them, stays open past the game's waits when the dispatches before can only have written other buffers than the ones it reads its arguments from (each new batch is a pass and a full wait on the card; half of them came after such waits). Unsure, it ends as before. In a busy street it found only about 4 such waits a frame to pass and saved no measurable time. Off by default: turn on mid-recording and compare; flicker or missing objects would mean it is wrong. Live.",
            kind: Kind::Bool(&BATCH_PAST_WAITS),
            apply: None,
        },
        Entry {
            group: "Frame pacing",
            label: "Memory copies in the game's call",
            description: "What the game changed in its buffers since the last submission goes up to the graphics card in the same call as the submission's own lists, first, instead of in a call of its own that waited until the earlier submissions were sent. On, the card waited 0.3-0.45 ms a frame less between lists. On by default. Off: as before; turn it off if flicker, missing objects or wrong colours appear and go away with it. Live.",
            kind: Kind::Bool(&SYNC_IN_JOB),
            apply: None,
        },
        Entry {
            group: "Frame pacing",
            label: "Depth kept readable",
            description: "A draw that only tests depth (it writes neither depth nor stencil) keeps the depth buffer in a state that shaders can also read, instead of moving it to the write state and back; shaders read depth buffers in that state too. The last recording had about 110 such moves a frame each way. Off by default: turn on mid-recording and compare the frame rate and the STATES line; wrong soft particles, water edges, decals or shadows would mean it is wrong. Live.",
            kind: Kind::Bool(&DEPTH_READ_BOTH),
            apply: None,
        },
        Entry {
            group: "Frame pacing",
            label: "Lookup table in the card's memory",
            description: "The table the game's shaders look up every buffer they pick by an index in (its stride, size and address) is read from a copy in the graphics card's own memory instead of over PCIe from the PC's. Needs resizable BAR (the recording's head says whether it is there; without it this does nothing). Off by default: turn on mid-recording and compare the card's time; anything that looks wrong would mean it is. Live.",
            kind: Kind::Bool(&STRIDES_ON_CARD),
            apply: None,
        },
        Entry {
            group: "Frame pacing",
            label: "Clamp tables in the card's memory",
            description: "The passes that check the game's draw arguments on the graphics card (about 200 a frame, each between two full waits) read their lists of jobs from the card's own memory instead of over PCIe from the PC's. On, those passes took 0.80 ms a frame in place of 1.12. Needs resizable BAR (the recording's head says whether it is there; without it this does nothing). On by default. Off: as before; turn it off if objects flicker or go missing and come back with it. Live.",
            kind: Kind::Bool(&CLAMP_TABLES_ON_CARD),
            apply: None,
        },
        Entry {
            group: "Frame pacing",
            label: "Leave out empty lists",
            description: "Lists of the game's into which nothing but settings were recorded (no draw, dispatch, copy, clear or barrier) are not sent to the graphics card: such a list does nothing there, and changing into a list takes the card about 7 µs. A frame had some 225 of the game's lists, about 138 of them without a draw. On by default; off: sent as before. The recording's second lines count the lists and those left out. Live.",
            kind: Kind::Bool(&SKIP_EMPTY_LISTS),
            apply: None,
        },
        Entry {
            group: "Frame pacing",
            label: "Constant fills at a list's close",
            description: "The bytes of the game's constant views that come from its short-lived memory (memory the card never writes, reused only once the card is done with it) are copied when the game closes the list, on its own recording threads, instead of by our submitting thread when the list is sent. Fills from other memory are copied when the list is sent, as before. Off by default: turn on mid-recording and compare the preparing time; the recording's line \"constant fills at the list's close\" counts them. MUD_FILL_CLOSE. Live.",
            kind: Kind::Bool(&FILL_CLOSE),
            apply: None,
        },
        Entry {
            group: "Frame pacing",
            label: "Fold state lists",
            description: "A list of the game's ends with its textures in the states the list after it asked for the last time, so that our state list ahead of that one (about 70 a frame, 4 µs each on the card) usually has nothing to do and is not made. A wrong guess costs a state change, never a wrong picture. Off by default: turn on mid-recording and compare the frame rate and the second lines' state lists. Live.",
            kind: Kind::Bool(&PRELUDE_FOLD),
            apply: None,
        },
        Entry {
            group: "Frame pacing",
            label: "Submissions joined",
            description: "How many parts of the game's submissions (it cuts them at its waits for memory values) are prepared together and sent as one: each join saves a signal, a call and a sync and compare list. 1: each on its own. Set at launch by MUD_JOIN_PARTS. Live: try 16 against 8.",
            kind: number(&JOIN_PARTS, 1.0, 32.0, 0, ""),
            apply: None,
        },
        Entry {
            group: "Frame pacing",
            label: "Most lists per join",
            description: "At most how many of the game's lists the parts prepared together may hold (48 by default; MUD_JOIN_LISTS). Live: try 96.",
            kind: number(&JOIN_LISTS, 1.0, 256.0, 0, ""),
            apply: None,
        },
        Entry {
            group: "Frame pacing",
            label: "Join past other queues' writes",
            description: "A wait for a memory value that another queue's part, already waiting to be sent, will write takes that part along first instead of ending the parts prepared together (MUD_JOIN_BORROW). Off by default: turn on mid-recording and compare. Live.",
            kind: Kind::Bool(&JOIN_BORROW),
            apply: None,
        },
        Entry {
            group: "Frame pacing",
            label: "Reads elsewhere on the card",
            description: "When a batch of the game's reads, through another buffer over the same memory, constants that a batch still on the graphics card copied, our submitting thread waited for the card to finish everything it had (about 22 ms every other frame in a busy street): the card then ran dry and the frames came in pairs, 48 ms then 21 ms. On: the card copies those bytes itself, in order, ahead of the batch, and nothing waits. On by default: turn off mid-recording to compare; the recording's second lines count them. Needs MUD_CARD_STEPS and MUD_RELAY=2. Live.",
            kind: Kind::Bool(&CARD_REFRESH),
            apply: None,
        },
        Entry {
            group: "Textures",
            label: "Bakes in order (faces, clothes)",
            description: "The game bakes skin, tattoos and decals on clothes into textures of its own. A list that bakes is translated as the game records it, after everything recorded before it, so no later list can take the textures it needs before their upload has run: baked wrong, they show coloured noise for the whole scene. The game waits for that: the recording counts the bake draws and the wait. On by default (from foxhound). Live.",
            kind: Kind::Bool(&THIN_BAKE),
            apply: None,
        },
        Entry {
            group: "Textures",
            label: "More bake shaders",
            description: "Five more of the game's bake shaders (from foxhound: ped texture compositing and decoration bakes) are handled as bakes: every texture they might sample is uploaded before they draw, and their lists go in order. Which textures they sample cannot be told from their code, so each such draw may wait for a whole texture pass, as all bakes did before (10-150 ms stalls while driving). Off by default: the recording counts their draws either way, and with it on what the passes take. Turn on if faces, skin or clothes show specks or grey patches. Live.",
            kind: Kind::Bool(&BAKE_MORE),
            apply: None,
        },
        Entry {
            group: "Frame pacing",
            label: "Memory sweep's full wait",
            description: "With \"Free memory without waiting\" off: how often, at most, freeing unused memory waits for everything sent to the graphics card (ms). Each wait empties the card's queue and can show as a hitch: Performance shows how many and how long. Longer: fewer hitches, memory freed later; 0: only when the card is idle anyway. 1500 as before. Live.",
            kind: number(&SWEEP_SETTLE_MS, 0.0, 20_000.0, 0, "ms"),
            apply: None,
        },
        Entry {
            group: "Frame pacing",
            label: "Frame rate cap",
            description: "Our frame clock and the game's own limiter go at the interval below, at once, and it is kept for later runs. Without MUD_FRAME_INTERVAL_MS at launch the game's own limiter stays at its rate, so only slowing down works.",
            kind: Kind::Bool(&FRAME_INTERVAL_SET),
            apply: Some(frame_interval_changed),
        },
        Entry {
            group: "Frame pacing",
            label: "Frame interval",
            description: "Our frame clock's interval: 16.667 ms is 60 fps, 33.333 is 30, 0 does not wait.",
            kind: number(&FRAME_INTERVAL_MS, 0.0, 100.0, 2, "ms"),
            apply: Some(frame_interval_changed),
        },
        Entry {
            group: "Pipelines",
            label: "Pipeline wait",
            description: "How long a title frame may wait for host pipelines being made (all threads together); past it the draw is skipped this frame.",
            kind: number(&PIPELINE_WAIT_MS, 0.0, 10000.0, 0, "ms"),
            apply: None,
        },
        Entry {
            group: "Textures",
            label: "Don't wait for remaps",
            description: "A texture refresh that finds the runtime remapping memory reads through the kernel instead of waiting; such a texture may show a frame later.",
            kind: Kind::Bool(&TEXTURE_NO_WAIT),
            apply: None,
        },
        Entry {
            group: "Textures",
            label: "New textures wait for remaps",
            description: "With Don't wait for remaps: a texture never filled before that meets the runtime remapping memory waits for it, up to this long a frame for all, instead of showing zeros where pages were away (black or missing decals for a frame). 0 (the default): no wait, as before; waits were seen to cost picture quality.",
            kind: number(&TEXTURE_FILL_WAIT, 0.0, 50.0, 0, "ms"),
            apply: None,
        },
        Entry {
            group: "Textures",
            label: "Check kept textures",
            description: "While a slot waits a frame for its new texture it keeps showing the old one only if that is the same texture (its bytes), else the neutral stand-in. On (the default since 2026-12-10: no cost, and no car paint changes in the user's drive). Off: kept unchecked, as before; a road or a car can show another texture's surface for a frame.",
            kind: Kind::Bool(&KEEP_MOVED_CHECKED),
            apply: None,
        },
        Entry {
            group: "Textures",
            label: "Check kept textures of another size",
            description: "While a slot waits a frame for its new texture in another size (sharper or blurrier) it keeps showing the old one only if the levels both have hold the same bytes, else the neutral stand-in; kept as before where they cannot be compared. Off (the default): kept unchecked, as before; on was seen to leave gray and black road patches and invisible objects.",
            kind: Kind::Bool(&KEEP_SIZED_CHECKED),
            apply: None,
        },
        Entry {
            group: "Textures",
            label: "Hot textures",
            description: "Textures written through other views (videos, loading screens) are checked every frame for a while, not every eighth.",
            kind: Kind::Bool(&TEXTURE_HOT),
            apply: None,
        },
        Entry {
            group: "Overlay",
            label: "Overlay size",
            description: "The HUD's and the menu's size (it also follows the picture's height).",
            kind: number(&OVERLAY_SCALE, 0.5, 3.0, 2, "×"),
            apply: None,
        },
        Entry {
            group: "Overlay",
            label: "FPS counter (top left)",
            description: "A small counter at the top left while playing: the frames shown a second and, with frame generation, the game's own and what makes the in-between ones (FSR or the motion interpolation). The full HUD (F3) shows more and takes its place while on. Remembered for the next runs.",
            kind: Kind::Bool(&FPS_COUNTER),
            apply: Some(fps_counter_changed),
        },
        Entry {
            group: "Overlay",
            label: "Startup card",
            description: "The small card at the top right that says what the start is doing (shaders, pipelines, the game loading). Remembered for the next runs.",
            kind: Kind::Bool(&STARTUP_CARD),
            apply: Some(startup_card_changed),
        },
        Entry {
            group: "Overlay",
            label: "Cheats tab",
            description: "Shows a Cheats tab in this menu (story mode: heal, wanted level, vehicle repair, weather), made by the game's own functions on its update when you click. Off by default. Remembered for the next runs.",
            kind: Kind::Bool(&CHEATS),
            apply: Some(cheats_changed),
        },
        Entry {
            group: "Overlay",
            label: "Indirect command read-back",
            description: "For the recording: what each of the game's indirect commands ran (groups, or a draw's vertices) is copied back from the graphics card once its list has run, and each program's commands, those that ran empty and the work of one are written every two seconds while the card is measured (GROUPS). Costs a little card time while on. Off by default; the timed test (]) turns it on in its last stretch. MUD_READ_BACK_WORK. Live.",
            kind: Kind::Bool(&READ_BACK_WORK),
            apply: None,
        },
        Entry {
            group: "Overlay",
            label: "Gap probe before the compare",
            description: "For the recording, while the card is measured: an empty list of ours holding only a pair of timestamps goes between the game's last list and our compare of the card copies, so the BETWEEN line shows the card's idle time before the compare in two parts: \"before the empty list before the compare (probe)\" is the time to leave the game's last list, \"before our compare after the lists\" the time to enter the compare. Costs one empty list per submission while on and measured; nothing while the card is not measured. Off by default. MUD_GAP_PROBE. Live.",
            kind: Kind::Bool(&GAP_PROBE),
            apply: None,
        },
        Entry {
            group: "Overlay",
            label: "Pictures with F2",
            description: "For finding what looks wrong: while F2 records, the picture the upscaler is given (at the render size, before the upscaling and the game's UI) is kept for every frame, and when F2 stops it is saved beside the recording, in a folder of its name ending -pictures: a PNG each named by its frame's line in the recording (clock and frame number), pictures.csv, and flipbook.html, which steps through them with the recording's lines beside them. Light is made 8-bit with one exposure for the whole recording; texels that are no number or infinite show magenta. Kept in memory until F2 stops: the last 4 GB (about 11 s at 60 frames a second; MUD_REC_PICTURES_GB, MUD_REC_PICTURES_EVERY keeps one in so many). While frame generation makes frames, the frames shown are kept instead, in the order shown: each in-between frame (a cyan square edged black in its bottom-right corner, its name ending _between) and the real frame after it (_real), as presented with the game's UI, at half the size each way (MUD_REC_PICTURES_BETWEEN=0: the upscaler's pictures). Costs a copy on the card and some CPU a frame while recording. Off by default. MUD_REC_PICTURES. Live.",
            kind: Kind::Bool(&REC_PICTURES),
            apply: None,
        },
        Entry {
            group: "Overlay",
            label: "Resource read tracking",
            description: "For the recording: over two frames every two seconds, the views each draw and dispatch reads and writes are noted, and for the game's lighting passes the recording writes their views (format, size) and which other programs write them, read them in the same frame and read them the next (READS). Costs some time on the game's threads in those two frames. Off by default; the timed test (]) turns it on in its last stretch. MUD_READS_WATCH. Live.",
            kind: Kind::Bool(&READS_WATCH),
            apply: None,
        },
        Entry {
            // Shown under UPSCALING & FRAME GENERATION, before frame generation.
            group: "Upscaling",
            label: "Sharpening",
            description: "Sharpens the upscaled picture with FSR's own sharpening (RCAS): 0 off (the game asks for none) to 1 the strongest; about 0.2 to 0.5 brings back detail at Performance and Balanced. FSR on any card; with DLSS, NVIDIA Image Scaling sharpens its picture. Live.",
            kind: number(&SHARPEN, 0.0, 1.0, 2, ""),
            apply: None,
        },
        Entry {
            group: "Display",
            label: "Borderless window",
            description: "The game's window covers its screen without a frame, the picture at its own size in the middle with black around it where it fits (a 4K picture on a 5120×2160 screen), else stretched to the screen; off puts the frame back as it was. With MUD_ALT_ENTER=1, Alt+Enter does the same. MUD_BORDERLESS sets it from the start. Live.",
            kind: Kind::Bool(&BORDERLESS),
            apply: Some(borderless_changed),
        },
        Entry {
            group: "Display",
            label: "First-person view",
            description: "The view from the character's eyes, on foot and driving (the game has it, but no control of its reaches it). F7 switches it too, except while the indirect-light stand-in's keys are on. A short black cut when it changes. MUD_FIRST_PERSON=1 places its hook and starts with it; without it the game's camera is left alone and this switch does nothing (until it has been tried on AMD and NVIDIA cards alike). Game build 1.0.2.1 only. Live.",
            kind: Kind::Bool(&FIRST_PERSON),
            apply: None,
        },
        Entry {
            group: "Display",
            label: "Vehicle camera stays put",
            description: "In a vehicle the camera stays where you turned it, instead of swinging back behind the vehicle. Off: the game's own auto-centre, as before. MUD_NO_AUTO_CENTER=1 places its hook and starts with it; without it the game's camera is left alone and this switch does nothing (until it has been tried on AMD and NVIDIA cards alike). Game build 1.0.2.1 only. Live.",
            kind: Kind::Bool(&NO_AUTO_CENTER),
            apply: None,
        },
        Entry {
            group: "Display",
            label: "Exposure",
            description: "The shown picture's light, in stops: +1 twice as bright, -1 half as bright; 0 leaves the picture exactly as the game made it. Applied after the game's interface is drawn, before this menu; bright parts can turn white above 0. Not while frame generation shows the frames. MUD_EXPOSURE. Live.",
            kind: number(&EXPOSURE, -2.0, 2.0, 1, "EV"),
            apply: None,
        },
        // (The HDR and HDR paper white rows, here until 2026-12-07, removed
        // by Round 5's R5-5: both engines show SDR.)
        Entry {
            group: "Frame generation",
            label: "Frame generation",
            description: "In-between frames made from the game's own motion vectors: each pixel moved along the game's motion to the in-between time, both frames blended by time, the HUD kept still, with depth, motion, edge light, picture and edge motion checks against ghosts and seams (each can be turned off for a test: MUD_FRAMEGEN_DEPTH, _SAME_MOTION, _EDGE_LIGHT, _PICTURE, _EDGE_MOTION = 0). FSR's swap chain paces them; frames without the game's motion (menus) get FSR's. Live once the run started with it; otherwise from the next start. Remembered for the next runs.",
            kind: Kind::Bool(&FRAMEGEN),
            apply: Some(framegen_changed),
        },
        Entry {
            group: "Frame generation",
            label: "Frames per game frame",
            description: "With frame generation on: 2 shows one in-between frame for each of the game's (10 fps become 20); 3 shows two (10 fps become 30), made together from the game's motion vectors and shown evenly, a third of the game's frame time apart; 4 shows three (10 fps become 40), a quarter apart. The game's own frame rate stays as it is. 3 and 4 need our in-between frames from the game's motion; frames without it (menus) are shown as they are. Live.",
            kind: number(&FRAMEGEN_TIMES, 2.0, 4.0, 0, "×"),
            apply: None,
        },
        Entry {
            group: "Frame generation",
            label: "Frame generation debug view",
            description: "With frame generation on: a view of what the in-between frames are made from, in place of them, and only those frames shown. 0 off; 1 the game's motion (direction as colour, speed as brightness: 32 pixels a frame is full); 2 its depth (near is bright); 3 the HUD in red (where the frame and its HUD-less picture differ); 4 this frame against the last one moved by the game's motion (dark where they match: the motion is read right; bright only where something comes into view); 5 how each pixel was made (green both frames, blue this frame alone, red the last frame alone, yellow neither, cyan both along the motion path); 6 the game's stencil bits (each its own colour, a legend of the 8 bits, 1 to 128, at the top left) and how reactive each pixel is (white), with what the game hands over (depth format, stencil, reactive and transparency masks) on the fps counter's line. Live.",
            kind: number(&FRAMEGEN_VIEW, 0.0, 6.0, 0, ""),
            apply: None,
        },
    ];
    &ENTRIES
}

/// The `MUD_*` variables of the environment, which the menu shows as
/// they were at the start (the ones read once).
pub(crate) fn environment() -> &'static [(String, String)] {
    static ENV: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
    ENV.get_or_init(|| {
        let mut all: Vec<(String, String)> = std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.to_string_lossy().into_owned())))
            .filter(|(k, _)| k.starts_with("MUD_"))
            // Not the start rows' switches set from the menu's values
            // (2026-12-07, plan UI-7): the menu changes those.
            .filter(|(k, _)| !crate::overlay::exported(k))
            .collect();
        all.sort();
        all
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// HDR is no option (Round 5 R5-5, 2026-12-07): off, never kept from an
    /// earlier run, no F1 row; only a diagnostics build with `MUD_HDR=1` asks.
    #[test]
    fn hdr_is_no_option() {
        assert!(!hdr_asked(false, None));
        assert!(!hdr_asked(false, Some("1")), "a player's build never shows HDR");
        assert!(!hdr_asked(true, Some("0")));
        assert!(hdr_asked(true, Some("1")));
        assert!(!KEPT.iter().any(|k| k.starts_with("MUD_HDR")));
        assert!(!entries().iter().any(|e| e.label.contains("HDR")), "no F1 row");
    }

    /// The rows kept between runs are the game settings' Display and
    /// Upscaling rows, and only those.
    #[test]
    fn only_display_and_upscaling_rows_are_kept() {
        // (The display language is kept too; it is no row: [`super::LANGUAGE`].)
        for name in super::KEPT.into_iter().filter(|n| *n != mudskipper_core::i18n::LANGUAGE) {
            let e = super::entries().iter().find(|e| e.name() == name).unwrap_or_else(|| panic!("{name} is no row"));
            assert!(matches!(e.group, "Display" | "Upscaling"), "{name} is in {:?}", e.group);
        }
        for e in super::entries().iter().filter(|e| matches!(e.group, "Display" | "Upscaling")) {
            assert!(super::KEPT.contains(&e.name()), "{} is not kept", e.name());
        }
    }

    #[test]
    fn a_switch_starts_from_its_variable_and_changes() {
        static B: LiveBool = LiveBool::new("TEST_B", || true);
        static F: LiveF32 = LiveF32::new("TEST_F", || 1.5);
        assert!(B.get());
        B.set(false);
        assert!(!B.get());
        assert!(B.start());
        assert_eq!(F.get(), 1.5);
        F.set(0.25);
        assert_eq!((F.get(), F.start()), (0.25, 1.5));
        F.set(F.start());
        assert_eq!(F.get(), 1.5);
    }

    /// Frame generation in the menu: on or off, two or three frames for one,
    /// the debug view; no choice of who makes the in-between frames (the
    /// game's motion vectors alone since 2026-12-04).
    #[test]
    fn the_menu_offers_our_frame_generation_alone() {
        let frame_gen = entries().iter().filter(|e| e.group == "Frame generation").map(Entry::name).collect::<Vec<_>>();
        assert_eq!(frame_gen, ["MUD_FSR_FRAMEGEN", "MUD_FRAMEGEN_TIMES", "MUD_FRAMEGEN_VIEW"]);
    }

    #[test]
    fn entries_have_names() {
        for e in entries() {
            assert!(e.name().starts_with("MUD_"), "{}", e.name());
            assert!(!e.description.is_empty());
        }
    }
}
