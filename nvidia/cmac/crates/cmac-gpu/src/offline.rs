//! 2026-12-25 (the cut plan's X4a, lighting K2's enabler). Offline translation as an AMD card's
//! run makes it: `cmac translate --host amd-rdna3` (or `amd-rdna2`, `amd-rdna4`) tells the
//! translator what the host device tells it at its start on such a card (`host.rs`, the AMD block
//! after the adapter is read), with no device made:
//!
//! - the widest wave, 64 lanes (`WaveLaneCountMax` of every AMD card);
//! - the vendor (`set_host_amd`), before the passes are first read, so they default to the AMD
//!   set (`AMD_SHADER_OPT`, `0x7f`) unless `CMAC_SHADER_OPT` names one;
//! - the learning parts resolved for an AMD card (`new_work::resolve_at_host(true)`) and said;
//! - the family's facts: a known family before RDNA 4 (split joins default off), and the RX 6000
//!   workarounds (by the family, as `amdgen::rdna2_workarounds` decides for a known id);
//! - not NVIDIA's; the pixel waterfall loops not kept (every family here has barycentrics);
//! - the view heap's null slot of a portable heap (1,000,000 views; `CMAC_VIEW_HEAP=uncapped`:
//!   2^21, as the game takes when that heap fits), unless `CMAC_VIEW_LIMIT` names one;
//! - `hwinfo::amd_card` true, so the AMD-only replacement folders are chosen as in play.
//!
//! Then [`translation`] gives what a run's pipeline worker gives for a container: the same entry
//! (`lmb081::host_shader`, the shader cache's `host_shader` with no cache open), the replacement
//! applied after it as `pipeline.rs` applies it. Nothing here runs in a game run: it is called
//! only by the `cmac translate` command, so no card, no NVIDIA run and no cache key is touched.

/// The AMD card family an offline translation is made for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AmdForm {
    /// RX 6000.
    Rdna2,
    /// RX 7000.
    Rdna3,
    /// RX 9000.
    Rdna4,
}

impl AmdForm {
    fn generation(self) -> crate::amdgen::AmdGen {
        use crate::amdgen::AmdGen;
        match self {
            AmdForm::Rdna2 => AmdGen::Rdna2,
            AmdForm::Rdna3 => AmdGen::Rdna3,
            AmdForm::Rdna4 => AmdGen::Rdna4,
        }
    }

    /// The command's word for it.
    pub fn words(self) -> &'static str {
        match self {
            AmdForm::Rdna2 => "amd-rdna2",
            AmdForm::Rdna3 => "amd-rdna3",
            AmdForm::Rdna4 => "amd-rdna4",
        }
    }
}

/// What the translator is told for an [`AmdForm`] (pure: [`amd_facts`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AmdFacts {
    pub max_wave: u32,
    pub pre_rdna4: bool,
    /// An RDNA 3 card: the area-2 translator defaults go on (the next plan's risk-1).
    pub rdna3: bool,
    pub rdna2: bool,
    pub keep_waterfall: bool,
    /// The view heap's null slot (its views less one).
    pub view_null_slot: u32,
    /// The passes had been read before the vendor was said: they are not the AMD default.
    pub passes_read_early: bool,
}

/// [`AmdFacts`] of `form` with `CMAC_VIEW_HEAP` as `view_heap`, as `host.rs` and
/// `descriptor/host.rs` decide them for a card of that family with a current driver (byte offset
/// views offered).
pub fn amd_facts(form: AmdForm, view_heap: Option<&str>) -> AmdFacts {
    let generation = Some(form.generation());
    AmdFacts {
        max_wave: 64,
        pre_rdna4: crate::amdgen::pre_rdna4(generation),
        rdna3: crate::amdgen::rdna3(generation),
        rdna2: crate::amdgen::rdna2_workarounds(generation, true),
        keep_waterfall: crate::host::ps_keep_waterfall_default_for(true, false, false),
        view_null_slot: crate::descriptor::host::offline_views(true, view_heap) - 1,
        passes_read_early: false,
    }
}

/// Tells the translator `form`'s facts, in the host device's order. Call it first, before
/// anything translates or reads the passes; `view_limit` (`CMAC_VIEW_LIMIT`) takes the null
/// slot's place where given.
pub fn translate_as_amd(form: AmdForm, view_limit: Option<u32>) -> AmdFacts {
    let mut f = amd_facts(form, std::env::var("CMAC_VIEW_HEAP").ok().as_deref());
    if let Some(n) = view_limit {
        f.view_null_slot = n;
    }
    cmac_shader::emit::set_host_max_wave(f.max_wave);
    f.passes_read_early = cmac_shader::emit::shader_opt_read();
    cmac_shader::emit::set_host_amd(true);
    // (2026-12-25: every RDNA 2, 3 and 4 card reports native 16-bit shader operations, so
    // `CMAC_AMD_HALF_ALU` is translated as on such a card)
    cmac_shader::emit::set_host_native_16bit(Some(true));
    crate::hwinfo::set_offline_amd();
    crate::new_work::resolve_at_host(true);
    cmac_shader::emit::set_new_work(crate::new_work::bits());
    cmac_shader::emit::set_host_amd_pre_rdna4(f.pre_rdna4);
    // (2026-12-27, the next plan's risk-1: the area-2 defaults on RDNA 3 alone)
    cmac_shader::emit::amd_speed::set_host_rdna3(f.rdna3);
    cmac_shader::emit::set_host_rdna2(f.rdna2);
    cmac_shader::emit::set_host_nvidia(false);
    cmac_shader::emit::set_ps_keep_waterfall_default(f.keep_waterfall);
    crate::descriptor::translate_as_host(f.view_null_slot);
    f
}

/// One container's translation as a run's pipeline worker makes it ([`translation`]).
pub struct Translation {
    pub shader: cmac_shader::emit::HostShader,
    /// The stage's name as the run's files have it (`compute`, `mesh`, ...).
    pub stage: &'static str,
    /// Our own code in place of the translation's, where the run would use it.
    pub replaced: Option<cmac_shader::emit::HostShader>,
}

/// The translation of `container` (hash `hash`, the run's 16 hex digits) as `pipeline.rs`'s
/// worker makes it, with the replacement it would use after it (none where screen effects are
/// left out of a program whose replacement has them, as there).
pub fn translation(container: &[u8], hash: &str) -> Result<Translation, String> {
    let shader = crate::lmb081::host_shader(container)?;
    let stage = crate::shader_replace::stage_name(shader.stage).ok_or("a stage the run keeps no files of")?;
    let stripped = crate::shader_cache::postfx_strips(container).any() && crate::shader_replace::has(hash, stage);
    let mut own = shader.clone();
    let replaced = (!stripped && crate::shader_replace::apply(hash, stage, &mut own).is_some()).then_some(own);
    Ok(Translation { shader, stage, replaced })
}

/// 2026-12-25. The quad mask variant of a pixel program's translation, as a run's pipeline
/// worker makes it for a draw (`lmb081::host_shader_quad_masked`; in play every pixel draw runs
/// this form, the cut diagnostics found): what a run's `CMAC_SHADER_SAVE` writes as
/// `<hash>.pixel.quad.dxil`.
pub fn quad_translation(container: &[u8]) -> Result<cmac_shader::emit::HostShader, String> {
    crate::lmb081::host_shader_quad_masked(container)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_family_is_told_what_its_card_tells() {
        let r3 = amd_facts(AmdForm::Rdna3, None);
        assert_eq!(r3.max_wave, 64);
        assert!(r3.pre_rdna4 && r3.rdna3 && !r3.rdna2 && !r3.keep_waterfall);
        assert_eq!(r3.view_null_slot, 999_999, "an AMD card holds the portable heap unless asked");
        let r2 = amd_facts(AmdForm::Rdna2, None);
        assert!(r2.pre_rdna4 && r2.rdna2 && !r2.rdna3);
        let r4 = amd_facts(AmdForm::Rdna4, None);
        assert!(!r4.pre_rdna4 && !r4.rdna2 && !r4.rdna3);
        assert_eq!(amd_facts(AmdForm::Rdna3, Some("uncapped")).view_null_slot, (1 << 21) - 1);
        assert_eq!(amd_facts(AmdForm::Rdna3, Some("portable")).view_null_slot, 999_999);
    }

    #[test]
    fn the_facts_follow_the_card_ids_of_each_family() {
        // The device ids the host reads for an RX 6800, 7900 XTX and 9070 XT give the same facts.
        for (form, id) in [(AmdForm::Rdna2, 0x73bf), (AmdForm::Rdna3, 0x744c), (AmdForm::Rdna4, 0x7550)] {
            let f = amd_facts(form, None);
            assert_eq!(f.pre_rdna4, crate::amdgen::host_pre_rdna4(Some((0x1002, id))), "{form:?}");
            assert_eq!(f.rdna3, crate::amdgen::host_rdna3(Some((0x1002, id))), "{form:?}");
            assert_eq!(f.rdna2, crate::amdgen::rdna2_workarounds(crate::amdgen::generation(id), true), "{form:?}");
        }
    }
}
