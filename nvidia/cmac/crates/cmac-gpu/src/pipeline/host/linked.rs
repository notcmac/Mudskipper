//! 2026-12-16. Adapted from skuza-oss/vodka v0.7.5 pipeline/host.rs
//! (GPL-3.0-or-later). A mesh above the hardware output limit needs the
//! specific pixel consumer. Keep both variants private to this creation.
use super::{Arc, D3D12_SHADER_VISIBILITY, Shader, Translated};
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
    // (Each stage's translation as the pipeline is laid out for it, its form taken once: the
    // next plan's scale-7 review fix, 2026-12-27; was each read again with `fallback`.)
    chosen: &[&Translated],
) -> Option<Pair> {
    let &(mesh, _, false) = stages.first()? else { return None };
    // 2026-12-16. Check the already resident output layout *before* opening
    // any shed source. Normal-sized meshes never need a second translation.
    if !matches!(emit::mesh_within_limit(cached), Ok(false)) {
        return None;
    }
    let ms = *chosen.first()?;
    if ms.replaced || stages.len() != 1 + usize::from(pixel.is_some()) {
        return None;
    }
    let result = super::super::catch_translation("mesh", &mesh.hash, false, || {
        let source = mesh.load_container_vec().ok_or("missing mesh source")?;
        let linked = emit::link_mesh(&source, cached, pixel).map_err(|e| e.to_string())?
            .ok_or("mesh did not link")?;
        let mesh = compatible(linked, ms)?;
        let pixel = if let Some(&(shader, _, quad)) = stages.get(1) {
            let ps = *chosen.get(1).ok_or("missing pixel translation")?;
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

/// 2026-12-18. The same for a pair whose mesh stage vodka 0.7.7's translator made
/// (`CMAC_SHADER_TRANSLATOR=vodka077`) as the reduced form it keeps of a mesh program above the
/// hardware output limit (`crate::vodka077::More::mesh_reduced`): the stage translated anew
/// for its pixel stage, and the pixel stage with it where that translator made it too
/// (`crate::vodka077::link_mesh`, `link_pixel`; vodka's `pipeline/host.rs` at v0.7.7,
/// skuza-oss/vodka, GPL-3.0-or-later, 6a4f304). `chosen`: each stage's translation as the
/// pipeline is laid out for it, `lean` whether that is its form without promoted bindings.
/// A pixel stage with a replacement, or one of this tree's translator, stays the code it is.
///
/// None for a pipeline of any other shape than the mesh stage and one pixel stage, which
/// is made from the stages as they are (vodka links none either). An error where the pair
/// does not link or a linked stage's bindings are not those laid out: the pipeline is
/// refused, as vodka refuses it (the reduced form feeds no pixel stage).
pub(super) fn vodka_pair(
    stages: &[(&Arc<Shader>, D3D12_SHADER_VISIBILITY, bool)],
    chosen: &[&Translated],
    lean: &[bool],
    cached: &[u8],
    pixel: &[u8],
) -> Result<Option<Pair>, String> {
    let (&[(mesh, _, false), (shader, _, quad)], &[ms, ps], &[lean_ms, lean_ps]) = (stages, chosen, lean) else {
        return Ok(None);
    };
    if ms.replaced || pixel.is_empty() {
        return Ok(None);
    }
    super::super::catch_translation("mesh", &mesh.hash, false, || {
        let source = mesh.load_container_vec().ok_or("missing mesh source")?;
        let Some(linked) = crate::vodka077::link_mesh(&source, cached, pixel, lean_ms)? else {
            return Ok(None);
        };
        // (What the record has no place for is compared too, as vodka compares its whole record.)
        if !crate::vodka077::same_more(&linked.dxil, ms) {
            return Err("mesh link changed what the stage binds beyond its record".into());
        }
        let mesh = compatible(linked, ms)?;
        let pixel = if ps.replaced || ps.vodka.is_none() {
            pixel.to_vec()
        } else {
            let source = shader.load_container_vec().ok_or("missing pixel source")?;
            let strips = crate::shader_cache::vodka_strips(&source);
            let linked = crate::vodka077::link_pixel(&source, quad, lean_ps, strips)?;
            if !crate::vodka077::same_more(&linked.dxil, ps) {
                return Err("pixel link changed what the stage binds beyond its record".into());
            }
            compatible(linked, ps)?
        };
        Ok(Some(Pair { mesh, pixel: Some(pixel) }))
    })
}