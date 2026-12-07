//! The translator's ray-query lifting (`plan-dxr-port.md`, Stage 3
//! phase 7, decision D2): a program of [`super::sites`]' table translated
//! with its structure walks replaced by inline ray queries on the host's
//! structures. A fallback of host ray tracing (`mudskipper-gpu` `rt::lift`,
//! its switch `MUD_RT_LIFT`, AMD cards with `MUD_RT_HOST=1`): the host asks
//! for it only for a program whose replacement shader was refused.
//!
//! Nothing here reads a switch, and [`super::translate`] never reaches it: an
//! ordinary translation, and the translation cache's key, are as they were.
//! [`translate_lifted`] is an entry point of its own, and the host keeps its
//! translations under a key of its own ([`LIFT_FORM`]).
//!
//! What the host binds for a lifted program, beside its translation's own
//! bindings: for each structure view `k` it traces, a user-data dword of
//! [`USER_RT_STRUCTURE`]` + k` (after the layout's), which names the
//! descriptor table and dword of the title's structure view and which the
//! shader does not read, and the host structure that view names as the root
//! SRV `t<SLOT_RTAS + k>` in `ROOT_CBV_SPACE` (a ray-tracing structure, not
//! one of [`HostShader::root_srvs`]).

use super::HostShader;
use crate::dxbc::{Container, FourCC};
use crate::native::HwStage;

pub use super::sites::{RTAS_VIEWS, SLOT_RTAS, USER_RT_STRUCTURE};

/// The form of lifted translations: part of the host's key for them, bumped
/// whenever the lifting or its table changes (translations are keyed by the
/// translator's version, not by its source).
pub const LIFT_FORM: u32 = 1;

/// How [`translate_lifted`]'s refusal by a check of the sites (larp's checks
/// that the program's walks may be replaced) begins; any other refusal is of
/// the lifted form after the checks passed.
pub const CHECKS: &str = "a check of the sites: ";

/// Whether the program whose container's BLAKE3 begins with `hash` (its
/// first 8 bytes, big-endian: the 16 hex digits logs name it by) is in the
/// table.
pub fn listed(hash: u64) -> bool {
    super::sites::listed(hash)
}

/// The hashes of the programs in the table (as [`listed`] takes them), in
/// table order.
pub fn hashes() -> Vec<u64> {
    (0..super::sites::PROGRAMS).filter_map(super::sites::program_hash).collect()
}

/// The program in `container` (whose hash is `hash`, as [`listed`] takes it)
/// with every site of the table as a host ray query, and what was done (for
/// the log); why not, where the program is not listed, a check fails, or
/// the substituted program does not translate.
pub fn translate_lifted(container: &[u8], hash: u64) -> Result<(HostShader, String), String> {
    if !listed(hash) {
        return Err("not in the table".to_owned());
    }
    let c = Container::parse(container).map_err(|e| e.to_string())?;
    let dxil = c
        .part(FourCC::DXIL)
        .or(c.part(FourCC::ACCC))
        .ok_or("no DXIL part")?;
    let native = crate::native_programs(dxil.data)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|p| matches!(p.stage, HwStage::Vs | HwStage::Ps | HwStage::Cs | HwStage::Ms | HwStage::Gs))
        .ok_or("no vertex, pixel, compute, mesh or geometry program")?;
    if native.wave64 {
        return Err("a wave64 program (the sites are read for wave32)".to_owned());
    }
    let p = crate::spill::build(&native).map_err(|e| e.to_string())?;
    let (q, done) = super::sites::substituted(hash, &native, &p).map_err(|why| format!("{CHECKS}{why}"))?;
    // No walk of the console's structures is left: nothing builds them.
    let walks = q.blocks.iter().flat_map(|b| &b.insts).any(|i| {
        let name = i.name();
        name.contains("_bvh") && name.contains("intersect_ray")
    });
    if walks {
        return Err("a node test is left after the substitution".to_owned());
    }
    let st = crate::structure::structure(&q).map_err(|e| format!("structurisation: {e}"))?;
    let res = crate::resource::track(&q, &native.layout, native.stage, Some(&st)).map_err(|e| format!("resources: {e}"))?;
    let io = crate::io::raise(&q, &native).map_err(|e| format!("inputs and outputs: {e}"))?;
    let shader = super::emit_with_retries(&c, &native, &q, &st, &io, &res).map_err(|e| e.to_string())?;
    let clash = shader
        .root_cbvs
        .iter()
        .chain(&shader.root_srvs)
        .chain(&shader.root_uavs)
        .any(|&s| (SLOT_RTAS..SLOT_RTAS + RTAS_VIEWS).contains(&s));
    if clash {
        return Err(format!("the translation binds a root view at t{SLOT_RTAS}..t{}", SLOT_RTAS + RTAS_VIEWS - 1));
    }
    let traced = shader
        .user_data
        .iter()
        .any(|u| matches!(u.root, crate::native::RootType::Other(k) if (USER_RT_STRUCTURE..USER_RT_STRUCTURE + u32::from(RTAS_VIEWS)).contains(&k)));
    if !traced {
        return Err("the translation names no structure view".to_owned());
    }
    Ok((shader, done))
}
