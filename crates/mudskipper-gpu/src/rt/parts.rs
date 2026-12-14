//! Which of the title's ray-tracing families host ray tracing traces
//! (`MUD_RT_PARTS`; the user's word of 2026-12-11: "use ray traced
//! reflections ... with our stand-in light ... ray traced light is bad, we
//! will fix that at a later date"; the shadows kept, the coordinator's
//! word the same day).
//!
//! The title runs every program that traces whether its rays find anything
//! or not; it has no other light path to switch to. With ray tracing off
//! each runs its translation, whose walk of a structure nothing built reads
//! a root of zeros and skips: every ray a miss (probes see the sky, a shadow
//! pass comes out lit), and the stand-in (`crate::ambient`; on an AMD card
//! larp's light with it) writes the diffuse light after the title's
//! resolve. A program of a part not traced here is made to run exactly so
//! with host ray tracing on: its replacement is not put in
//! (`super::contract::apply`; the translations are the same either way, so
//! the shader cache's key stays as it is and nothing is translated again),
//! and it is not skipped as a walker with no replacement
//! (`super::contract::walking`): its own walk reads the title's structure
//! memory, our host buffers there, of which the title has no copy, so it
//! reads zeros and every ray misses, as with ray tracing off. The stand-in
//! runs whenever the light is not traced ([`light`]), and leaves the
//! reflections to the title while they are ([`reflections`]).
//!
//! Skipping the light's dispatches instead leaves its probes stale or
//! black; binding the empty top level to the light's replacements
//! (`MUD_RT_MISS_ONLY`) lost the card in the standing A/B of 2026-12-10.
//!
//! The families, by the program's name in its container (the 64 of larp's
//! replacements that trace, 2026-12-11):
//! - reflections: `RaytraceVBuffer_*` (6), `PPR_Raytrace`;
//! - light: `IrradianceCache_*` (its gathers and its shadow rays),
//!   `Primary_GatherVBuffer*`, `ScreenProbes_TraceRays_*` (8),
//!   `GatherAlphaVBuffer*` (the see-through volume's light),
//!   `DeferredGather_*` (4), `ComputeClosestDepth`;
//! - shadows: `RTShadowTrace32*` (20), `RTDistantShadowTrace*` (4),
//!   `RTDistantLODLightShadow`, `TraceShadowRays_*` (7),
//!   `RaytraceShadows_*`;
//! - other: `LaserLightShadowRaytracing`, `CollisionRaytraced` (particles)
//!   and any name not known.

/// A family of the title's ray-tracing programs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Reflect,
    Light,
    Shadow,
    Other,
}

impl Part {
    const fn bit(self) -> u8 {
        match self {
            Part::Reflect => 1,
            Part::Light => 2,
            Part::Shadow => 4,
            Part::Other => 8,
        }
    }
}

/// Every part: `MUD_RT_PARTS=all`, host ray tracing as before 2026-12-11.
const ALL: u8 = 15;
/// Unset: the reflections and the shadows (the user's and the
/// coordinator's word, 2026-12-11).
const DEFAULT: u8 = Part::Reflect.bit() | Part::Shadow.bit();

/// The part of the program named `name` ([`crate::pipeline::program_name`]).
pub(crate) fn of(name: &str) -> Part {
    let has = |s: &str| name.contains(s);
    if has("RaytraceVBuffer") || has("PPR_Raytrace") {
        Part::Reflect
    } else if has("LaserLight") || has("CollisionRaytraced") {
        Part::Other
    } else if has("IrradianceCache")
        || has("ScreenProbes")
        || has("GatherVBuffer")
        || has("GatherAlphaVBuffer")
        || has("DeferredGather")
        || has("ComputeClosestDepth")
    {
        Part::Light
    } else if has("Shadow") {
        Part::Shadow
    } else {
        Part::Other
    }
}

/// The part of the program in `container`.
pub(crate) fn of_container(container: &[u8]) -> Part {
    of(&crate::pipeline::program_name(container))
}

/// The parts `text` names: unset or empty, [`DEFAULT`]; `all`; `none`; or
/// words (`reflect`, `light`, `shadow`, `other`) parted by commas, spaces,
/// semicolons or `+`. A word not known is said once and left out.
fn parse(text: Option<&str>) -> u8 {
    let Some(text) = text.map(str::trim).filter(|t| !t.is_empty()) else {
        return DEFAULT;
    };
    let mut bits = 0;
    for word in text.split([',', ' ', ';', '+']).map(str::trim).filter(|w| !w.is_empty()) {
        bits |= match word.to_ascii_lowercase().as_str() {
            "all" | "1" | "on" => ALL,
            "none" | "0" | "off" => 0,
            "reflect" | "reflections" | "reflection" => Part::Reflect.bit(),
            "light" | "gi" => Part::Light.bit(),
            "shadow" | "shadows" => Part::Shadow.bit(),
            "other" | "others" => Part::Other.bit(),
            _ => {
                tracing::warn!(word, "MUD_RT_PARTS: not a part (reflect, light, shadow, other, all, none); left out");
                0
            }
        };
    }
    bits
}

/// Whether `MUD_RT_PARTS` names the shadows (unset: yes), read at the
/// start, before [`bits`] is (no line said), for the title's patch made at
/// load (`mudskipper_loader::untraced_shadows`, `MUD_RT_UNTRACED_SHADOWS`,
/// 2026-12-14). With `MUD_RT_HOST=1` asked: [`host_asked`].
pub fn shadows_traced_asked() -> bool {
    names_shadow(std::env::var("MUD_RT_PARTS").ok().as_deref())
}

/// Whether the parts `text` names ([`parse`]) have the shadows.
fn names_shadow(text: Option<&str>) -> bool {
    parse(text) & Part::Shadow.bit() != 0
}

/// Whether host ray tracing is asked (`MUD_RT_HOST=1`; whether the card
/// runs it is known only once the device is made, after the load).
pub fn host_asked() -> bool {
    std::env::var_os("MUD_RT_HOST").is_some_and(|v| v == "1")
}

/// The words of `bits`, for the log.
fn text(bits: u8) -> String {
    if bits == ALL {
        return "all".to_owned();
    }
    let words: Vec<&str> = [(Part::Reflect, "reflect"), (Part::Light, "light"), (Part::Shadow, "shadow"), (Part::Other, "other")]
        .into_iter()
        .filter(|(p, _)| bits & p.bit() != 0)
        .map(|(_, w)| w)
        .collect();
    if words.is_empty() { "none".to_owned() } else { words.join(",") }
}

#[cfg(test)]
std::thread_local! {
    /// For a test's thread alone: the parts in place of the run's (every
    /// part unless a test sets them, so the other tests see host ray
    /// tracing as it was).
    static HERE: std::cell::Cell<Option<u8>> = const { std::cell::Cell::new(None) };
}

/// For a test's thread alone: the parts `text` names, or with `None` every
/// part again.
#[cfg(test)]
pub(crate) fn use_here(text: Option<&str>) {
    HERE.set(text.map(|t| parse(Some(t))));
}

/// The parts traced, read once (said once).
#[cfg(not(test))]
fn bits() -> u8 {
    static BITS: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *BITS.get_or_init(|| {
        let bits = parse(std::env::var("MUD_RT_PARTS").ok().as_deref());
        tracing::warn!(
            parts = %text(bits),
            "host ray tracing: the parts traced (MUD_RT_PARTS; unset: reflect,shadow; all: every part); the \
             programs of the others keep their translation and run as with ray tracing off, and the stand-in \
             lights while the light is not traced"
        );
        bits
    })
}

/// For a test: the thread's own parts, every part unless it set them.
#[cfg(test)]
fn bits() -> u8 {
    HERE.get().unwrap_or(ALL)
}

/// Whether host ray tracing traces `part`'s programs (asked where a
/// replacement or a walk is at stake, with host ray tracing on).
pub(crate) fn traces(part: Part) -> bool {
    bits() & part.bit() != 0
}

/// [`traces`] for the program in `container`.
pub(crate) fn traces_program(container: &[u8]) -> bool {
    traces(of_container(container))
}

/// Whether host ray tracing runs and traces the light: the stand-in stays
/// off then (`crate::ambient::on`), as before 2026-12-11.
pub(crate) fn light() -> bool {
    super::host() && traces(Part::Light)
}

/// Whether host ray tracing runs and traces the reflections: the
/// stand-in's reflections stay out (`crate::ambient`).
pub(crate) fn reflections() -> bool {
    super::host() && traces(Part::Reflect)
}

/// Whether host ray tracing runs and traces the other part (lasers,
/// particles' collisions): the stand-in's depth marches for those stay
/// out (`crate::ambient`).
pub(crate) fn others() -> bool {
    super::host() && traces(Part::Other)
}

/// Says once for each program that it keeps its translation
/// ([`super::contract::apply`]) or its walk ([`super::contract::walking`]).
pub(crate) fn said(hash: &str, container: &[u8], why: &'static str) {
    static SAID: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.get_or_insert_with(Default::default).insert(hash.to_owned()) {
        let name = crate::pipeline::program_name(container);
        tracing::info!(hash, %name, part = ?of(&name), "host ray tracing: {why}, as with ray tracing off (MUD_RT_PARTS)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_families_come_from_the_names() {
        for name in [
            "CS_RaytraceVBuffer_RayBinning_ShaderBinning_Mixed_WithFar",
            "CS_RaytraceVBuffer_ShaderBinning",
            "CS_PPR_Raytrace",
        ] {
            assert_eq!(of(name), Part::Reflect, "{name}");
        }
        for name in [
            "CS_IrradianceCache_GatherVBuffer_WithFar",
            "CS_IrradianceCache_ShadowTrace_WithFar",
            "CS_Primary_GatherVBuffer_WithFar",
            "CS_ScreenProbes_TraceRays_RayBinning_BVH_Mixed_ShaderBinning_WithFar",
            "CS_GatherAlphaVBuffer_WithFar",
            "CS_DeferredGather_Mixed_Wave32",
            "CS_ComputeClosestDepth",
        ] {
            assert_eq!(of(name), Part::Light, "{name}");
        }
        for name in [
            "CS_RTShadowTrace32TemporalHQ_OneOver4RPP_Tiled",
            "CS_RTDistantShadowTrace32_Tiled",
            "CS_RTDistantShadowTraceLeakPlugTemporalUpsample4X32_Tiled",
            "CS_RTDistantLODLightShadow",
            "CS_TraceShadowRays_Checkerboard",
            "CS_RaytraceShadows_Mixed",
        ] {
            assert_eq!(of(name), Part::Shadow, "{name}");
        }
        for name in ["CS_LaserLightShadowRaytracing", "CS_CollisionRaytraced", "unnamed"] {
            assert_eq!(of(name), Part::Other, "{name}");
        }
    }

    #[test]
    fn the_parts_are_read() {
        assert_eq!(parse(None), DEFAULT);
        assert_eq!(parse(Some("  ")), DEFAULT);
        assert_eq!(text(DEFAULT), "reflect,shadow");
        assert_eq!(parse(Some("all")), ALL);
        assert_eq!(parse(Some("none")), 0);
        assert_eq!(parse(Some("reflect")), Part::Reflect.bit());
        assert_eq!(parse(Some("Reflect, light;shadow+other")), ALL);
        assert_eq!(parse(Some("reflect,bogus")), Part::Reflect.bit());
        assert_eq!(text(ALL), "all");
        assert_eq!(text(0), "none");
        assert_eq!(text(Part::Reflect.bit()), "reflect");
    }

    #[test]
    fn the_shadows_named_for_the_load_patch() {
        // `MUD_RT_UNTRACED_SHADOWS` (2026-12-14) acts only where this is
        // false: the reflections alone, the light, none.
        for text in [None, Some(""), Some("reflect,shadow"), Some("all"), Some("shadow"), Some("1"), Some("reflect+shadows")] {
            assert!(names_shadow(text), "{text:?}");
        }
        for text in ["reflect", "none", "0", "light", "reflect,light,other"] {
            assert!(!names_shadow(Some(text)), "{text}");
        }
    }

    #[test]
    fn a_test_sees_every_part_unless_it_asks() {
        assert!(traces(Part::Light) && traces(Part::Other));
        use_here(Some("reflect"));
        assert!(traces(Part::Reflect) && !traces(Part::Light) && !traces(Part::Shadow));
        use_here(None);
        assert!(traces(Part::Light));
    }
}
