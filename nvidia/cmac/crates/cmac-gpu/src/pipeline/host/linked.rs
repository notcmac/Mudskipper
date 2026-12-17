//! 2026-12-16. Adapted from skuza-oss/vodka v0.7.5 pipeline/host.rs
//! (GPL-3.0-or-later). A mesh above the hardware output limit needs the
//! specific pixel consumer. Keep both variants private to this creation.
use super::{Arc, D3D12_SHADER_VISIBILITY, Shader, Translated, stage_translation};
use cmac_shader::emit;

pub(super) struct Pair {
    pub mesh: Vec<u8>,
    pub pixel: Option<Vec<u8>>,
}

// 2026-12-16. The pipeline already owns its root layout and draw bindings.
// A change to anything but bytecode means both stages must stay original.
fn compatible(mut next: emit::HostShader, current: &Translated) -> Result<Vec<u8>, String> {
    let code = std::mem::take(&mut next.dxil);
    if code.is_empty() || next != current.host {
        return Err("mesh link changed shader bindings or returned empty code".into());
    }
    Ok(code)
}

pub(super) fn pair(
    stages: &[(&Arc<Shader>, D3D12_SHADER_VISIBILITY, bool)],
    cached: &[u8],
    pixel: Option<&[u8]>,
    fallback: bool,
) -> Option<Pair> {
    let &(mesh, _, false) = stages.first()? else { return None };
    // 2026-12-16. Check the already resident output layout *before* opening
    // any shed source. Normal-sized meshes never need a second translation.
    if !matches!(emit::mesh_within_limit(cached), Ok(false)) {
        return None;
    }
    let ms = stage_translation(mesh, false, fallback)?;
    if ms.replaced || stages.len() != 1 + usize::from(pixel.is_some()) {
        return None;
    }
    let result = super::super::catch_translation("mesh", &mesh.hash, false, || {
        let source = mesh.load_container_vec().ok_or("missing mesh source")?;
        let linked = emit::link_mesh(&source, cached, pixel).map_err(|e| e.to_string())?
            .ok_or("mesh did not link")?;
        let mesh = compatible(linked, ms)?;
        let pixel = if let Some(&(shader, _, quad)) = stages.get(1) {
            let ps = stage_translation(shader, quad, fallback).ok_or("missing pixel translation")?;
            if ps.replaced {
                return Err("keeping replacement pixel shader".into());
            }
            // 2026-12-16. Match the cache's post-processing and quad settings,
            // without holding the source lock while running the compiler.
            let source = shader.load_container_vec().ok_or("missing pixel source")?;
            let strips = crate::shader_cache::postfx_strips(&source);
            let linked = emit::with_postfx_strips(strips, || emit::link_pixel(&source, quad))
                .map_err(|e| e.to_string())?;
            Some(compatible(linked, ps)?)
        } else {
            None
        };
        Ok(Pair { mesh, pixel })
    });
    match result {
        Ok(pair) => Some(pair),
        Err(error) => {
            tracing::warn!(hash = %mesh.hash, %error, "rev9 mesh link kept original stages");
            None
        }
    }
}
