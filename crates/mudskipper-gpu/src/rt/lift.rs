//! The translator's ray-query lifting as a fallback of host ray tracing
//! (`plan-dxr-port.md`, phase 7, decision D2): a program of the
//! lifting's table (`mudskipper_shader::emit::lift`, larp's 7 programs)
//! whose replacement was refused, by its contract or by the driver, runs
//! its own translation with its structure walks replaced by inline ray
//! queries on the card's structures, instead of being skipped.
//!
//! `MUD_RT_LIFT`, off by default, acts only while host ray tracing is on
//! (`MUD_RT_HOST=1` on an AMD card with DXR tier 1.1; NVIDIA cards run
//! larp's own):
//! - `1`: for a program whose replacement was refused
//!   (`super::contract::was_refused`);
//! - `force`: for the table's programs whatever their replacements do, the
//!   replacements counted as refused (for a picture comparison against the
//!   replacements; a test setting).
//!
//! A lifted stage of a host pipeline (`crate::pipeline::host`) is made from
//! the lifted translation and bound as a replaced one with its structures
//! only ([`root_parameters`]; `super::bind`). The translator reads no
//! switch for it, so with it off, or on for every other program, every
//! translation and the shader cache's key are as they were; lifted
//! translations have a key of their own
//! (`crate::shader_cache::lifted_translation`).

use std::sync::OnceLock;

use mudskipper_shader::RootType;
use mudskipper_shader::emit::lift::{RTAS_VIEWS, SLOT_RTAS, USER_RT_STRUCTURE};
use mudskipper_shader::emit::HostShader;
use windows::Win32::Graphics::Direct3D12::*;

use super::contract::{self, StagePlan};

/// What `MUD_RT_LIFT` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Unset (or any other value): nothing is lifted.
    Off,
    /// `1`: a program of the table whose replacement was refused.
    Refused,
    /// `force`: every program of the table, its replacement counted as
    /// refused.
    Force,
}

/// The switch's word. Pure, for testing.
pub(crate) fn parse(value: Option<&str>) -> Mode {
    match value.map(str::trim) {
        Some("1") => Mode::Refused,
        Some(v) if v.eq_ignore_ascii_case("force") => Mode::Force,
        _ => Mode::Off,
    }
}

#[cfg(test)]
thread_local! {
    /// A test's choice for [`mode`], for its thread only.
    pub(crate) static TEST_MODE: std::cell::Cell<Option<Mode>> = const { std::cell::Cell::new(None) };
}

/// `MUD_RT_LIFT`, read once.
pub(crate) fn mode() -> Mode {
    #[cfg(test)]
    if let Some(m) = TEST_MODE.get() {
        return m;
    }
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let m = parse(std::env::var("MUD_RT_LIFT").ok().as_deref());
        if m != Mode::Off {
            tracing::info!(?m, host_ray_tracing = contract::on(), "MUD_RT_LIFT: the ray-query lifting of refused replacements");
        }
        m
    })
}

/// Whether the lifting can act: the switch is on and host ray tracing runs.
pub(crate) fn on() -> bool {
    mode() != Mode::Off && contract::on()
}

/// The hash of a program as the table takes it, from its 16 hex digits.
fn hash_of(hash: &str) -> Option<u64> {
    (hash.len() == 16).then(|| u64::from_str_radix(hash, 16).ok()).flatten()
}

/// Whether program `hash` (16 hex digits) is in the lifting's table.
pub(crate) fn listed(hash: &str) -> bool {
    hash_of(hash).is_some_and(mudskipper_shader::emit::lift::listed)
}

/// Whether a stage of `shader` takes its lifted translation: the lifting is
/// on, the program is in the table, its replacement was refused (or
/// `force`), and the lifted translation is made. False at once with the
/// switch off.
pub(crate) fn for_stage(shader: &crate::pipeline::Shader) -> bool {
    // (Not a program of a part host ray tracing leaves alone,
    // `MUD_RT_PARTS`: it runs as with ray tracing off.)
    if !on() || !listed(&shader.hash) || !super::parts::traces_program(shader.container()) {
        return false;
    }
    let refused = match mode() {
        Mode::Force => {
            contract::forced_out(&shader.hash, shader.stage);
            true
        }
        _ => contract::was_refused(&shader.hash, shader.stage),
    };
    refused && shader.lifted().is_some()
}

/// The lifted translation of program `hash` of `stage` from `container`
/// (`crate::pipeline::Shader::lifted`); `None` (said once, with why) where
/// it cannot be made: the program is not listed, a check of the lifting
/// fails, or the lifted form does not translate.
pub(crate) fn translate(hash: &str, stage: &'static str, container: &[u8]) -> Option<crate::pipeline::Translated> {
    let h = hash_of(hash)?;
    // The translation depends on it, as every other (a view index past a
    // capped heap).
    crate::descriptor::host::probe_view_limit();
    let programs = {
        use mudskipper_shader::{Container, FourCC};
        let c = Container::parse(container).ok()?;
        let part = c.part(FourCC::DXIL).or(c.part(FourCC::ACCC))?;
        mudskipper_shader::native_programs(part.data).ok()?
    };
    let said = |done: &str| tracing::info!(hash, stage, "host ray tracing: lifted: {done}");
    match crate::shader_cache::lifted_shader(container, h, said) {
        Ok(host) => {
            tracing::info!(hash, stage, "host ray tracing: the program runs lifted to ray queries in place of its refused replacement");
            Some(crate::pipeline::translated_from(programs, host))
        }
        Err(why) => {
            tracing::warn!(hash, stage, "host ray tracing: the program cannot be lifted ({why}); its dispatches stay skipped");
            None
        }
    }
}

/// The structures a lifted stage traces: for each user-data dword of
/// [`USER_RT_STRUCTURE`]` + k` of its translation `host`, the root SRV
/// `t<SLOT_RTAS + k> space1` added to `params` (a host pipeline's root
/// parameters) visible to the stage, and the table and dword of the title's
/// view that names the structure, for `super::bind` (as a replaced stage's,
/// `super::contract::root_parameters`).
pub(crate) fn root_parameters(
    host: &HostShader,
    visibility: D3D12_SHADER_VISIBILITY,
    params: &mut Vec<D3D12_ROOT_PARAMETER1>,
) -> StagePlan {
    let mut plan = StagePlan { replaced: true, lifted: true, ..StagePlan::default() };
    for u in &host.user_data {
        if let RootType::Other(code) = u.root
            && (USER_RT_STRUCTURE..USER_RT_STRUCTURE + u32::from(RTAS_VIEWS)).contains(&code)
        {
            plan.structure_user[(code - USER_RT_STRUCTURE) as usize] = Some((u.slot, u.dword));
        }
    }
    for k in 0..RTAS_VIEWS {
        if plan.structure_user[usize::from(k)].is_some() {
            params.push(contract::root_view(D3D12_ROOT_PARAMETER_TYPE_SRV, SLOT_RTAS + k, visibility));
            plan.structures.push((k, params.len() as u32 - 1));
        }
    }
    plan
}

#[cfg(test)]
mod tests;
