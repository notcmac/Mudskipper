//! The title's settings fields both engines offer, in one table (plan UI-6,
//! made 2026-12-07): where each lies, its type, the values offered and what
//! it is. Offsets are Mudskipper's, of the settings object its patch and its
//! menu write (`mudskipper-loader` `title_quality`); cmac's block holds the
//! same object [`CMAC_BLOCK`] further on (`cmac-game` `settings`, whose test
//! checks its rows against this table). Values travel as the 32 bits the
//! title stores ([`Field::bits`]): a float's bits, a level's number, an
//! on/off byte's 0 or 1.
//!
//! The rows: cmac's 81 fields (63 new to Mudskipper) and Mudskipper's 8
//! levels cmac lacked (ambient lighting, hair, particle lighting, scattering
//! volumes, terrain, terrain shadows, water reflection and refraction).
//! Since 2026-12-18 also cmac's three motion blur rows, which its menu has on
//! its Picture page and not among the untested fields.

/// Where Mudskipper's settings object starts in cmac's settings block.
pub const CMAC_BLOCK: usize = 0x450;

/// How a field is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// One byte, 0 or 1.
    Bool,
    U32,
    I32,
    F32,
}

/// One field of the title's settings object.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Field {
    /// The settings file's key (cmac's `settings.ini`, the catalog's `setting.<key>`).
    pub key: &'static str,
    /// Its name in the title's settings (Mudskipper's `MUD_TITLE_QUALITY`).
    pub name: &'static str,
    /// Its offset in the settings object (Mudskipper's; cmac's plus [`CMAC_BLOCK`]).
    pub offset: usize,
    pub kind: Kind,
    /// The highest number a whole-number field takes (Mudskipper's check;
    /// a level of the title's enums goes to 7, the menus offer 0 to 3).
    pub max: u32,
    /// The values offered: their text and number.
    pub choices: &'static [(&'static str, f64)],
    pub label: &'static str,
    pub about: &'static str,
    /// The title keeps a change of it for its frame reset (cmac's `When::Reset`).
    pub reset: bool,
}

/// Off and on.
pub const SWITCH: &[(&str, f64)] = &[("off", 0.0), ("on", 1.0)];
/// The title's quality levels (its enum also has Custom 4 and Special 5).
pub const QUALITY: &[(&str, f64)] = &[("low", 0.0), ("medium", 1.0), ("high", 2.0), ("ultra", 3.0)];

impl Field {
    /// The bytes it takes: one for on/off, else four.
    pub const fn width(&self) -> usize {
        match self.kind {
            Kind::Bool => 1,
            _ => 4,
        }
    }

    /// A quality level of the title's (the menus' 0 to 3 of a wider enum).
    pub fn is_level(&self) -> bool {
        self.choices == QUALITY
    }

    /// The 32 bits stored for the value `v`.
    pub fn bits(&self, v: f64) -> u32 {
        match self.kind {
            Kind::F32 => (v as f32).to_bits(),
            Kind::Bool => u32::from(v != 0.0),
            Kind::U32 => v as u32,
            Kind::I32 => (v as i32) as u32,
        }
    }

    /// The value of the 32 bits `bits`.
    pub fn value(&self, bits: u32) -> f64 {
        match self.kind {
            Kind::F32 => f64::from(f32::from_bits(bits)),
            Kind::Bool => f64::from(bits & 0xff != 0),
            Kind::U32 => f64::from(bits),
            Kind::I32 => f64::from(bits as i32),
        }
    }

    /// Whether `bits` is a value it may be given: a whole number up to
    /// [`Self::max`], on/off 0 or 1, a float between its lowest and highest
    /// choice.
    pub fn accepts(&self, bits: u32) -> bool {
        match self.kind {
            Kind::Bool => bits <= 1,
            Kind::U32 | Kind::I32 => (bits as i32) >= 0 && bits <= self.max,
            Kind::F32 => {
                let v = f64::from(f32::from_bits(bits));
                let lo = self.choices.iter().map(|c| c.1).fold(f64::INFINITY, f64::min);
                let hi = self.choices.iter().map(|c| c.1).fold(f64::NEG_INFINITY, f64::max);
                v.is_finite() && (lo..=hi).contains(&v)
            }
        }
    }

    /// A value given as text (a choice's text, or a number): its bits, if
    /// it is one it may be given.
    pub fn parse(&self, text: &str) -> Option<u32> {
        let text = text.trim();
        let v = match self.choices.iter().find(|c| c.0.eq_ignore_ascii_case(text)) {
            Some(c) => c.1,
            None => text.parse::<f64>().ok()?,
        };
        if self.kind != Kind::F32 && v.fract() != 0.0 {
            return None;
        }
        let bits = self.bits(v);
        self.accepts(bits).then_some(bits)
    }

    /// The text of the value `bits`: its choice's, or the number.
    pub fn text(&self, bits: u32) -> String {
        let v = self.value(bits);
        match self.choices.iter().find(|c| c.1 == v) {
            Some(c) if !self.is_level() => c.0.to_owned(),
            _ => format!("{v}"),
        }
    }

    /// The bits of each value offered.
    pub fn choice_bits(&self) -> Vec<u32> {
        self.choices.iter().map(|c| self.bits(c.1)).collect()
    }
}

/// The field named `name` in the title's settings (case ignored).
pub fn by_name(name: &str) -> Option<&'static Field> {
    FIELDS.iter().find(|f| f.name.eq_ignore_ascii_case(name))
}

/// The field of the settings file's key `key`.
pub fn by_key(key: &str) -> Option<&'static Field> {
    FIELDS.iter().find(|f| f.key == key)
}

/// Every field, by offset.
pub const FIELDS: &[Field] = &[    Field { key: "ambient_lighting_quality", name: "ambientLightingQuality", offset: 0x44, kind: Kind::I32, max: 7, choices: QUALITY, label: "Ambient lighting quality", about: "Quality of the sky's and bounced light over the world.", reset: false },
    Field { key: "desired_fps", name: "desiredFps", offset: 0x4c, kind: Kind::U32, max: 60, choices: &[("30", 30.0), ("40", 40.0), ("60", 60.0)], label: "Title frame-rate field (unused)", about: "A frame rate the title keeps beside the cap; no reader of it was found.", reset: false },
    Field { key: "directional_shadow_quality", name: "directionalShadowQuality", offset: 0x50, kind: Kind::I32, max: 3, choices: QUALITY, label: "Sun shadow quality", about: "Quality of the sun's shadows.", reset: true },
    Field { key: "global_illumination_quality", name: "globalIlluminationQuality", offset: 0x58, kind: Kind::I32, max: 7, choices: QUALITY, label: "Global illumination quality", about: "Quality of the global illumination.", reset: true },
    Field { key: "graphics_quality_preset", name: "graphicsQualityPreset", offset: 0x5c, kind: Kind::F32, max: 0, choices: &[("0", 0.0), ("1", 1.0), ("2", 2.0), ("3", 3.0)], label: "Title preset field (unused)", about: "The title's graphics preset number; no reader of it was found.", reset: false },
    Field { key: "hair_quality", name: "hairQuality", offset: 0x60, kind: Kind::I32, max: 7, choices: QUALITY, label: "Hair quality", about: "Quality of hair.", reset: false },
    Field { key: "lighting_quality", name: "lightingQuality", offset: 0x64, kind: Kind::I32, max: 7, choices: QUALITY, label: "Lighting quality", about: "Quality of the lighting.", reset: false },
    Field { key: "local_shadow_quality", name: "localShadowQuality", offset: 0x68, kind: Kind::I32, max: 3, choices: QUALITY, label: "Local shadow quality", about: "Quality of the shadows of local lights.", reset: true },
    Field { key: "mirror_quality", name: "mirrorQuality", offset: 0x6c, kind: Kind::I32, max: 7, choices: QUALITY, label: "Mirror quality", about: "Quality of mirror reflections.", reset: true },
    Field { key: "particle_quality", name: "particleQuality", offset: 0x70, kind: Kind::I32, max: 7, choices: QUALITY, label: "Particle quality", about: "Quality of particles.", reset: false },
    Field { key: "reflection_quality", name: "reflectionQuality", offset: 0x74, kind: Kind::I32, max: 7, choices: QUALITY, label: "Reflection quality", about: "Quality of reflections.", reset: true },
    Field { key: "subsurface_scatter_quality", name: "subsurfaceScatterQuality", offset: 0x78, kind: Kind::I32, max: 3, choices: QUALITY, label: "Subsurface scattering", about: "Quality of subsurface scattering (skin and the like).", reset: true },
    Field { key: "tessellation", name: "tessellation", offset: 0x80, kind: Kind::I32, max: 7, choices: QUALITY, label: "Tessellation", about: "Tessellation level.", reset: false },
    Field { key: "texture_quality", name: "textureQuality", offset: 0x84, kind: Kind::I32, max: 7, choices: QUALITY, label: "Texture quality", about: "Texture quality; no reader of it was found.", reset: false },
    Field { key: "volumetrics_quality", name: "volumetricsQuality", offset: 0x88, kind: Kind::I32, max: 7, choices: QUALITY, label: "Volumetrics quality", about: "Quality of volumetric effects (fog, light shafts).", reset: false },
    Field { key: "water_quality", name: "waterQuality", offset: 0x8c, kind: Kind::I32, max: 7, choices: QUALITY, label: "Water quality", about: "Quality of water.", reset: false },
    Field { key: "async_compute_enabled", name: "asyncComputeEnabled", offset: 0xa0, kind: Kind::Bool, max: 1, choices: SWITCH, label: "Asynchronous compute", about: "Lets the title run work on its asynchronous compute queue.", reset: false },
    Field { key: "alpha_transmission", name: "alphaTransmission", offset: 0xa4, kind: Kind::I32, max: 3, choices: QUALITY, label: "Light through thin surfaces", about: "Quality of light through thin surfaces (leaves, cloth).", reset: false },
    Field { key: "bvh_quality", name: "bvhQuality", offset: 0xa8, kind: Kind::I32, max: 3, choices: QUALITY, label: "Ray-tracing structure quality", about: "Quality of the ray-tracing structures.", reset: false },
    Field { key: "damage_models_enabled", name: "damageModelsEnabled", offset: 0xac, kind: Kind::Bool, max: 1, choices: SWITCH, label: "Damage models", about: "Damage models of vehicles and objects.", reset: false },
    Field { key: "decal_quality", name: "decalQuality", offset: 0xb0, kind: Kind::I32, max: 7, choices: QUALITY, label: "Decal quality", about: "Quality of decals.", reset: false },
    Field { key: "decoration_resolution_shift", name: "decorationResolutionShift", offset: 0xb4, kind: Kind::I32, max: 3, choices: &[("0", 0.0), ("1", 1.0), ("2", 2.0), ("3", 3.0)], label: "Decoration texture shift", about: "Resolution of decoration textures, as a power-of-two shift down.", reset: true },
    Field { key: "deepsurface_quality", name: "deepsurfaceQuality", offset: 0xb8, kind: Kind::I32, max: 3, choices: QUALITY, label: "Deep surface quality", about: "Quality of deep surfaces (snow, mud, sand that deforms).", reset: true },
    Field { key: "directional_screen_space_shadow_quality", name: "directionalScreenSpaceShadowQuality", offset: 0xbc, kind: Kind::F32, max: 0, choices: &[("0", 0.0), ("1", 1.0), ("2", 2.0), ("3", 3.0)], label: "Sun screen-space shadows", about: "Quality of the sun's screen-space shadows.", reset: false },
    Field { key: "fur_display_quality", name: "furDisplayQuality", offset: 0xc4, kind: Kind::I32, max: 3, choices: QUALITY, label: "Fur display quality", about: "Quality of fur.", reset: false },
    Field { key: "grass_lod", name: "grassLod", offset: 0xc8, kind: Kind::F32, max: 0, choices: &[("0.25", 0.25), ("0.5", 0.5), ("0.75", 0.75), ("1", 1.0), ("1.5", 1.5), ("2", 2.0), ("4", 4.0)], label: "Grass detail distance", about: "Distance scale of grass detail.", reset: false },
    Field { key: "hair_gpu_memory_budget", name: "hairGpuMemoryBudget", offset: 0xcc, kind: Kind::I32, max: 3, choices: QUALITY, label: "Hair memory budget", about: "Memory budget of hair on the card.", reset: false },
    Field { key: "hair_simulation_quality", name: "hairSimulationQuality", offset: 0xd0, kind: Kind::I32, max: 3, choices: QUALITY, label: "Hair simulation quality", about: "Quality of the hair simulation.", reset: false },
    Field { key: "lod_scale", name: "lodScale", offset: 0xd4, kind: Kind::F32, max: 0, choices: &[("0.25", 0.25), ("0.5", 0.5), ("0.75", 0.75), ("1", 1.0), ("1.5", 1.5), ("2", 2.0), ("4", 4.0)], label: "Object detail distance", about: "Distance scale of object detail.", reset: false },
    Field { key: "tex_lod_scale_global", name: "texLodScaleGlobal", offset: 0xd8, kind: Kind::F32, max: 0, choices: &[("0.25", 0.25), ("0.5", 0.5), ("0.75", 0.75), ("1", 1.0), ("1.5", 1.5), ("2", 2.0), ("4", 4.0)], label: "Texture distance, all", about: "Texture detail distance scale, all textures.", reset: false },
    Field { key: "tex_lod_scale_mat_high", name: "texLodScaleMatHigh", offset: 0xdc, kind: Kind::F32, max: 0, choices: &[("0.0625", 0.0625), ("0.125", 0.125), ("0.1875", 0.1875), ("0.25", 0.25), ("0.375", 0.375), ("0.5", 0.5), ("1", 1.0)], label: "Texture distance, high mat.", about: "Texture detail distance scale, high-detail materials.", reset: false },
    Field { key: "tex_lod_scale_mat_med", name: "texLodScaleMatMed", offset: 0xe0, kind: Kind::F32, max: 0, choices: &[("0.125", 0.125), ("0.25", 0.25), ("0.375", 0.375), ("0.5", 0.5), ("0.75", 0.75), ("1", 1.0), ("2", 2.0)], label: "Texture distance, medium mat.", about: "Texture detail distance scale, medium-detail materials.", reset: false },
    Field { key: "tex_lod_scale_mat_low", name: "texLodScaleMatLow", offset: 0xe4, kind: Kind::F32, max: 0, choices: &[("0.25", 0.25), ("0.5", 0.5), ("0.75", 0.75), ("1", 1.0), ("1.5", 1.5), ("2", 2.0), ("4", 4.0)], label: "Texture distance, low mat.", about: "Texture detail distance scale, low-detail materials.", reset: false },
    Field { key: "tex_lod_scale_buildings", name: "texLodScaleBuildings", offset: 0xe8, kind: Kind::F32, max: 0, choices: &[("0.25", 0.25), ("0.5", 0.5), ("0.75", 0.75), ("1", 1.0), ("1.5", 1.5), ("2", 2.0), ("4", 4.0)], label: "Texture distance, buildings", about: "Texture detail distance scale, buildings.", reset: false },
    Field { key: "tex_lod_scale_objects", name: "texLodScaleObjects", offset: 0xec, kind: Kind::F32, max: 0, choices: &[("0.25", 0.25), ("0.5", 0.5), ("0.75", 0.75), ("1", 1.0), ("1.5", 1.5), ("2", 2.0), ("4", 4.0)], label: "Texture distance, objects", about: "Texture detail distance scale, objects.", reset: false },
    Field { key: "tex_lod_scale_hd", name: "texLodScaleHd", offset: 0xf0, kind: Kind::F32, max: 0, choices: &[("0.25", 0.25), ("0.5", 0.5), ("0.75", 0.75), ("1", 1.0), ("1.5", 1.5), ("2", 2.0), ("4", 4.0)], label: "Texture distance, HD models", about: "Texture detail distance scale, high-detail models.", reset: false },
    Field { key: "tex_lod_scale_orphan_hd", name: "texLodScaleOrphanHd", offset: 0xf4, kind: Kind::F32, max: 0, choices: &[("0.25", 0.25), ("0.5", 0.5), ("0.75", 0.75), ("1", 1.0), ("1.5", 1.5), ("2", 2.0), ("4", 4.0)], label: "Texture distance, lone HD", about: "Texture detail distance scale, high-detail models without a parent.", reset: false },
    Field { key: "tex_lod_scale_lod", name: "texLodScaleLod", offset: 0xf8, kind: Kind::F32, max: 0, choices: &[("0.5", 0.5), ("1", 1.0), ("1.5", 1.5), ("2", 2.0), ("3", 3.0), ("4", 4.0), ("8", 8.0)], label: "Texture distance, distant", about: "Texture detail distance scale, distant models.", reset: false },
    Field { key: "tex_lod_scale_slod1", name: "texLodScaleSlod1", offset: 0xfc, kind: Kind::F32, max: 0, choices: &[("1", 1.0), ("2", 2.0), ("3", 3.0), ("4", 4.0), ("6", 6.0), ("8", 8.0), ("16", 16.0)], label: "Texture distance, far 1", about: "Texture detail distance scale, far models, level 1.", reset: false },
    Field { key: "tex_lod_scale_slod2", name: "texLodScaleSlod2", offset: 0x100, kind: Kind::F32, max: 0, choices: &[("2", 2.0), ("4", 4.0), ("6", 6.0), ("8", 8.0), ("12", 12.0), ("16", 16.0), ("32", 32.0)], label: "Texture distance, far 2", about: "Texture detail distance scale, far models, level 2.", reset: false },
    Field { key: "tex_lod_scale_slod3", name: "texLodScaleSlod3", offset: 0x104, kind: Kind::F32, max: 0, choices: &[("4", 4.0), ("8", 8.0), ("12", 12.0), ("16", 16.0), ("24", 24.0), ("32", 32.0), ("64", 64.0)], label: "Texture distance, far 3", about: "Texture detail distance scale, far models, level 3.", reset: false },
    Field { key: "tex_lod_scale_slod4", name: "texLodScaleSlod4", offset: 0x108, kind: Kind::F32, max: 0, choices: &[("8", 8.0), ("16", 16.0), ("24", 24.0), ("32", 32.0), ("48", 48.0), ("64", 64.0), ("128", 128.0)], label: "Texture distance, far 4", about: "Texture detail distance scale, far models, level 4.", reset: false },
    Field { key: "small_cull_threshold", name: "smallCullThreshold", offset: 0x10c, kind: Kind::F32, max: 0, choices: &[("0", 0.0), ("0.5", 0.5), ("1", 1.0), ("2", 2.0), ("4", 4.0)], label: "Small object cull size", about: "Size under which small objects are not drawn.", reset: false },
    Field { key: "max_tex_upgrades_per_frame", name: "maxTexUpgradesPerFrame", offset: 0x110, kind: Kind::I32, max: 40, choices: &[("1", 1.0), ("2", 2.0), ("5", 5.0), ("10", 10.0), ("20", 20.0), ("40", 40.0)], label: "Texture upgrades a frame", about: "Texture detail upgrades the streamer makes a frame at most.", reset: false },
    Field { key: "texture_streaming_quality", name: "textureStreamingQuality", offset: 0x114, kind: Kind::I32, max: 3, choices: QUALITY, label: "Texture streaming quality", about: "Quality of texture streaming.", reset: false },
    Field { key: "lens_flares_screen_res_div_exponent", name: "lensFlaresScreenResDivExponent", offset: 0x118, kind: Kind::I32, max: 4, choices: &[("0", 0.0), ("1", 1.0), ("2", 2.0), ("3", 3.0), ("4", 4.0)], label: "Lens flare resolution shift", about: "Resolution of lens flares, as a power-of-two division of the screen.", reset: false },
    // The title's motion blur (2026-12-18: the NVIDIA engine's Picture rows,
    // `advancedGraphics.motionBlur*`, on both engines' F1).
    Field { key: "motion_blur", name: "motionBlur", offset: 0x11c, kind: Kind::Bool, max: 1, choices: SWITCH, label: "Motion blur", about: "The title's motion blur.", reset: true },
    Field { key: "motion_blur_limit", name: "motionBlurLimit", offset: 0x120, kind: Kind::F32, max: 0, choices: &[("4", 4.0), ("8", 8.0), ("12", 12.0), ("16", 16.0), ("24", 24.0), ("32", 32.0)], label: "Motion blur limit", about: "Longest blur, the limit of the motion blur's length (the title's default is 16).", reset: false },
    Field { key: "motion_blur_scale", name: "motionBlurScale", offset: 0x124, kind: Kind::F32, max: 0, choices: &[("0.25", 0.25), ("0.5", 0.5), ("0.75", 0.75), ("1", 1.0), ("1.5", 1.5), ("2", 2.0)], label: "Motion blur scale", about: "Strength of the motion blur, a factor on its length (the title's default is 1).", reset: false },
    Field { key: "particle_lighting_quality", name: "particleLightingQuality", offset: 0x128, kind: Kind::I32, max: 7, choices: QUALITY, label: "Particle lighting quality", about: "Quality of the lighting of particles.", reset: false },
    Field { key: "ped_max_texture_quality", name: "pedMaxTextureQuality", offset: 0x12c, kind: Kind::I32, max: 3, choices: QUALITY, label: "People texture limit", about: "Highest texture quality of people.", reset: false },
    Field { key: "ped_prop_max_texture_quality", name: "pedPropMaxTextureQuality", offset: 0x130, kind: Kind::I32, max: 3, choices: QUALITY, label: "People props texture limit", about: "Highest texture quality of people's props.", reset: false },
    Field { key: "pom_quality", name: "pomQuality", offset: 0x134, kind: Kind::I32, max: 3, choices: QUALITY, label: "Parallax occlusion quality", about: "Quality of parallax occlusion mapping.", reset: false },
    Field { key: "rt_directional_shadows", name: "rtDirectionalShadows", offset: 0x138, kind: Kind::I32, max: 3, choices: QUALITY, label: "Ray-traced sun shadows", about: "Ray-traced shadows of the sun.", reset: false },
    Field { key: "rt_local_shadows", name: "rtLocalShadows", offset: 0x13c, kind: Kind::I32, max: 3, choices: QUALITY, label: "Ray-traced local shadows", about: "Ray-traced shadows of local lights.", reset: false },
    Field { key: "rt_lod_light_shadows", name: "rtLodLightShadows", offset: 0x140, kind: Kind::Bool, max: 1, choices: SWITCH, label: "Ray-traced distant lights", about: "Ray-traced shadows of distant lights.", reset: false },
    Field { key: "rt_dynamic_shadows", name: "rtDynamicShadows", offset: 0x141, kind: Kind::Bool, max: 1, choices: SWITCH, label: "Ray-traced moving shadows", about: "Ray-traced shadows of moving objects.", reset: false },
    Field { key: "scattering_volume_quality", name: "scatteringVolumeQuality", offset: 0x148, kind: Kind::I32, max: 7, choices: QUALITY, label: "Scattering volume quality", about: "Quality of the volumes light scatters in.", reset: false },
    Field { key: "shadow_alpha_shadow_quality", name: "shadowAlphaShadowQuality", offset: 0x14c, kind: Kind::I32, max: 3, choices: QUALITY, label: "See-through shadow quality", about: "Quality of shadows of see-through surfaces.", reset: false },
    Field { key: "shadow_alpha_tinted_shadows", name: "shadowAlphaTintedShadows", offset: 0x150, kind: Kind::Bool, max: 1, choices: SWITCH, label: "Tinted see-through shadows", about: "Tinted shadows of see-through surfaces.", reset: false },
    Field { key: "shadow_grass_shadows", name: "shadowGrassShadows", offset: 0x154, kind: Kind::I32, max: 3, choices: QUALITY, label: "Grass shadows", about: "Quality of grass shadows.", reset: false },
    Field { key: "shadow_long_shadows", name: "shadowLongShadows", offset: 0x158, kind: Kind::Bool, max: 1, choices: SWITCH, label: "Long shadows", about: "Long shadows.", reset: false },
    Field { key: "shadow_particle_shadows", name: "shadowParticleShadows", offset: 0x159, kind: Kind::Bool, max: 1, choices: SWITCH, label: "Particle shadows", about: "Shadows of particles.", reset: false },
    Field { key: "shadow_soft_shadows", name: "shadowSoftShadows", offset: 0x15c, kind: Kind::I32, max: 3, choices: QUALITY, label: "Soft shadows", about: "Soft shadows.", reset: true },
    Field { key: "sharpen_intensity", name: "sharpenIntensity", offset: 0x164, kind: Kind::F32, max: 0, choices: &[("0", 0.0), ("0.25", 0.25), ("0.5", 0.5), ("0.75", 0.75), ("1", 1.0), ("1.25", 1.25), ("1.5", 1.5), ("2", 2.0)], label: "Title sharpening field (unused)", about: "A second sharpening strength, of the advanced part; no reader of it was found.", reset: false },
    Field { key: "ssro_sample_count", name: "ssroSampleCount", offset: 0x168, kind: Kind::I32, max: 8, choices: &[("1", 1.0), ("2", 2.0), ("4", 4.0), ("8", 8.0)], label: "Screen-space samples", about: "Samples of the screen-space reflection and occlusion.", reset: false },
    Field { key: "terrain_quality", name: "terrainQuality", offset: 0x16c, kind: Kind::I32, max: 7, choices: QUALITY, label: "Terrain quality", about: "Quality of the terrain.", reset: false },
    Field { key: "terrain_shadow_quality", name: "terrainShadowQuality", offset: 0x170, kind: Kind::I32, max: 7, choices: QUALITY, label: "Terrain shadow quality", about: "Quality of the terrain's shadows.", reset: false },
    Field { key: "transfer_queues_enabled", name: "transferQueuesEnabled", offset: 0x174, kind: Kind::Bool, max: 1, choices: SWITCH, label: "Transfer queues", about: "Lets the title use its transfer queues.", reset: false },
    Field { key: "tree_quality", name: "treeQuality", offset: 0x178, kind: Kind::I32, max: 7, choices: QUALITY, label: "Tree quality", about: "Quality of trees.", reset: false },
    Field { key: "tree_tessellation_enabled", name: "treeTessellationEnabled", offset: 0x17c, kind: Kind::Bool, max: 1, choices: SWITCH, label: "Tree tessellation", about: "Tessellation of trees.", reset: false },
    Field { key: "imposter_quality", name: "imposterQuality", offset: 0x180, kind: Kind::I32, max: 7, choices: QUALITY, label: "Imposter quality", about: "Quality of imposters (flat stand-ins for distant objects).", reset: false },
    Field { key: "vehicle_lod_bias", name: "vehicleLodBias", offset: 0x184, kind: Kind::F32, max: 0, choices: &[("-1", -1.0), ("-0.5", -0.5), ("0", 0.0), ("0.5", 0.5), ("1", 1.0)], label: "Vehicle detail bias", about: "Detail bias of vehicles.", reset: false },
    Field { key: "vehicle_max_texture_quality", name: "vehicleMaxTextureQuality", offset: 0x188, kind: Kind::I32, max: 3, choices: QUALITY, label: "Vehicle texture limit", about: "Highest texture quality of vehicles.", reset: false },
    Field { key: "vehicle_hd_count", name: "vehicleHdCount", offset: 0x18c, kind: Kind::I32, max: 8, choices: &[("0", 0.0), ("1", 1.0), ("2", 2.0), ("3", 3.0), ("4", 4.0), ("6", 6.0), ("8", 8.0)], label: "High-detail vehicles", about: "Vehicles in high detail at once.", reset: false },
    Field { key: "volumetrics_lighting_quality", name: "volumetricsLightingQuality", offset: 0x190, kind: Kind::I32, max: 7, choices: QUALITY, label: "Volumetric lighting quality", about: "Quality of the lighting of volumetric effects.", reset: true },
    Field { key: "volumetrics_raymarch_resolution_unclamped", name: "volumetricsRaymarchResolutionUnclamped", offset: 0x198, kind: Kind::Bool, max: 1, choices: SWITCH, label: "Volumetric full resolution", about: "Ray marching of volumetric effects at an unclamped resolution.", reset: true },
    Field { key: "water_lighting_quality", name: "waterLightingQuality", offset: 0x19c, kind: Kind::I32, max: 7, choices: QUALITY, label: "Water lighting quality", about: "Quality of the lighting of water.", reset: true },
    Field { key: "water_reflection_res_x", name: "waterReflectionResX", offset: 0x1a0, kind: Kind::I32, max: 2048, choices: &[("256", 256.0), ("512", 512.0), ("1024", 1024.0), ("2048", 2048.0)], label: "Water reflection width", about: "Width of the water reflection.", reset: false },
    Field { key: "water_reflection_res_y", name: "waterReflectionResY", offset: 0x1a4, kind: Kind::I32, max: 1024, choices: &[("128", 128.0), ("256", 256.0), ("512", 512.0), ("1024", 1024.0)], label: "Water reflection height", about: "Height of the water reflection.", reset: false },
    Field { key: "water_reflection_ssr", name: "waterReflectionSsr", offset: 0x1a8, kind: Kind::Bool, max: 1, choices: SWITCH, label: "Water screen-space reflection", about: "Screen-space reflections on water.", reset: false },
    Field { key: "water_reflection_quality", name: "waterReflectionQuality", offset: 0x1ac, kind: Kind::I32, max: 7, choices: QUALITY, label: "Water reflection quality", about: "Quality of reflections on water.", reset: false },
    Field { key: "water_refraction_quality", name: "waterRefractionQuality", offset: 0x1b0, kind: Kind::I32, max: 7, choices: QUALITY, label: "Water refraction quality", about: "Quality of what is seen through water.", reset: false },
    Field { key: "water_simulation_quality", name: "waterSimulationQuality", offset: 0x1b4, kind: Kind::I32, max: 7, choices: QUALITY, label: "Water simulation quality", about: "Quality of the water simulation.", reset: true },
    Field { key: "water_surface_wave_sim_quality", name: "waterSurfaceWaveSimQuality", offset: 0x1b8, kind: Kind::I32, max: 3, choices: QUALITY, label: "Water wave simulation", about: "Quality of the water surface wave simulation.", reset: false },
    Field { key: "water_tessellation_quality", name: "waterTessellationQuality", offset: 0x1bc, kind: Kind::I32, max: 7, choices: QUALITY, label: "Water tessellation", about: "Tessellation of water.", reset: false },
    Field { key: "weapon_max_texture_quality", name: "weaponMaxTextureQuality", offset: 0x1c0, kind: Kind::I32, max: 3, choices: QUALITY, label: "Weapon texture limit", about: "Highest texture quality of weapons.", reset: false },
    Field { key: "world_height_shadow_quality", name: "worldHeightShadowQuality", offset: 0x1c4, kind: Kind::F32, max: 0, choices: &[("0", 0.0), ("1", 1.0), ("2", 2.0), ("3", 3.0)], label: "Height-map shadow quality", about: "Quality of the world height-map shadows.", reset: false },
    Field { key: "map_msaa", name: "mapMsaa", offset: 0x1c8, kind: Kind::Bool, max: 1, choices: SWITCH, label: "Map multisampling", about: "Multisampling of the map.", reset: false },
    Field { key: "vrs_enabled", name: "vrsEnabled", offset: 0x1c9, kind: Kind::Bool, max: 1, choices: SWITCH, label: "Variable-rate shading", about: "Variable-rate shading.", reset: false },
    Field { key: "timecycle_quality", name: "timecycleQuality", offset: 0x1cc, kind: Kind::I32, max: 3, choices: QUALITY, label: "Time-of-day quality", about: "Quality of the time-of-day effects.", reset: false },
    Field { key: "manual_mip_bias", name: "manualMipBias", offset: 0x1d0, kind: Kind::F32, max: 0, choices: &[("-2", -2.0), ("-1", -1.0), ("-0.5", -0.5), ("0", 0.0), ("0.5", 0.5), ("1", 1.0)], label: "Texture level bias", about: "Texture level bias added by hand (below 0 sharper, above 0 blurrier).", reset: false },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_do_not_overlap_and_are_in_order() {
        for w in FIELDS.windows(2) {
            assert!(w[0].offset + w[0].width() <= w[1].offset, "{} and {}", w[0].key, w[1].key);
        }
        assert_eq!(FIELDS.len(), 92);
        for f in FIELDS {
            assert!(by_name(f.name).is_some_and(|g| g.key == f.key), "{}", f.name);
            for c in f.choices {
                assert!(f.accepts(f.bits(c.1)), "{} {}", f.key, c.0);
            }
        }
    }

    #[test]
    fn values_go_to_bits_and_back() {
        let lod = by_key("lod_scale").unwrap();
        assert_eq!(lod.parse("1.5"), Some(1.5f32.to_bits()));
        assert_eq!(lod.parse("9"), None);
        assert_eq!(lod.text(0.5f32.to_bits()), "0.5");
        let vrs = by_key("vrs_enabled").unwrap();
        assert_eq!((vrs.width(), vrs.parse("on"), vrs.text(0)), (1, Some(1), "off".to_owned()));
        let shadows = by_name("directionalShadowQuality").unwrap();
        assert_eq!((shadows.parse("3"), shadows.parse("4"), shadows.text(2)), (Some(3), None, "2".to_owned()));
    }
}