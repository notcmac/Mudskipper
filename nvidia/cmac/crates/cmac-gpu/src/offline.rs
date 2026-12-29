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
//!
//! 2026-12-27 (the next plan's scale-3): `cmac translate --host nvidia` ([`OfflineHost::Nvidia`])
//! tells it what an NVIDIA card's host device tells it ([`nvidia_facts`]), with
//! [`crate::hwinfo::amd_card`] false on any PC, so `--save` writes NVIDIA's form and a save with an
//! AMD switch set can be compared byte for byte with one without.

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

/// 2026-12-27 (the next plan's scale-3). The host an offline translation is made for: an AMD
/// family's card, or an NVIDIA card (`cmac translate --host nvidia`), so a save of NVIDIA's form
/// can be compared byte for byte with an AMD switch set and unset on every container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfflineHost {
    Amd(AmdForm),
    Nvidia,
}

impl OfflineHost {
    /// The command's word for it.
    pub fn words(self) -> &'static str {
        match self {
            OfflineHost::Amd(form) => form.words(),
            OfflineHost::Nvidia => "nvidia",
        }
    }
}

/// What the translator is told for an [`OfflineHost`] (pure: [`amd_facts`], [`nvidia_facts`]).
pub type AmdFacts = HostFacts;

/// What the translator is told for an [`OfflineHost`] (pure: [`host_facts`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostFacts {
    /// NVIDIA's form (`--host nvidia`): not AMD's, and NVIDIA's own translation rules.
    pub nvidia: bool,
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
        nvidia: false,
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
    translate_as(OfflineHost::Amd(form), view_limit)
}

/// 2026-12-27 (the next plan's scale-3). [`HostFacts`] of an NVIDIA card with `CMAC_VIEW_HEAP` as
/// `view_heap`, as `host.rs` and `descriptor/host.rs` decide them for a current NVIDIA card (RTX
/// 20 or newer): 32-lane waves (`WaveLaneCountMax` of every NVIDIA card), not AMD's (no AMD
/// passes, workarounds or `CMAC_AMD_*` switch), NVIDIA's own rules on, no pixel waterfall loops
/// kept (that default is for AMD cards alone), and the portable view heap whatever `view_heap`
/// says (2026-12-27 review: the play probe asks for the larger heap, NVIDIA's driver refuses it,
/// so NVIDIA play holds null slot 999,999; `descriptor::host::offline_nvidia_views`).
pub fn nvidia_facts(view_heap: Option<&str>) -> HostFacts {
    let _ = view_heap;
    HostFacts {
        nvidia: true,
        max_wave: 32,
        pre_rdna4: crate::amdgen::host_pre_rdna4(Some((0x10de, 0))),
        rdna3: crate::amdgen::host_rdna3(Some((0x10de, 0))),
        rdna2: false,
        keep_waterfall: crate::host::ps_keep_waterfall_default_for(false, false, false),
        view_null_slot: crate::descriptor::host::offline_nvidia_views() - 1,
        passes_read_early: false,
    }
}

/// [`amd_facts`] or [`nvidia_facts`] for `host`. Pure.
pub fn host_facts(host: OfflineHost, view_heap: Option<&str>) -> HostFacts {
    match host {
        OfflineHost::Amd(form) => amd_facts(form, view_heap),
        OfflineHost::Nvidia => nvidia_facts(view_heap),
    }
}

/// Tells the translator `host`'s facts, in the host device's order (`host.rs`). Call it first,
/// before anything translates or reads the passes; `view_limit` (`CMAC_VIEW_LIMIT`) takes the null
/// slot's place where given. With [`OfflineHost::Nvidia`] (2026-12-27, scale-3) every AMD-only
/// fact is off and [`crate::hwinfo::amd_card`] is false, so a `CMAC_AMD_*` switch set changes
/// nothing, as on an NVIDIA card.
pub fn translate_as(host: OfflineHost, view_limit: Option<u32>) -> HostFacts {
    let mut f = host_facts(host, std::env::var("CMAC_VIEW_HEAP").ok().as_deref());
    if let Some(n) = view_limit {
        f.view_null_slot = n;
    }
    let amd = !f.nvidia;
    cmac_shader::emit::set_host_max_wave(f.max_wave);
    f.passes_read_early = cmac_shader::emit::shader_opt_read();
    cmac_shader::emit::set_host_amd(amd);
    // (2026-12-25: every RDNA 2, 3 and 4 card reports native 16-bit shader operations, so
    // `CMAC_AMD_HALF_ALU` is translated as on such a card; so does every RTX card [estimate: the
    // D3D12 caps of Turing and newer], where nothing AMD's reads it)
    cmac_shader::emit::set_host_native_16bit(Some(true));
    if amd {
        crate::hwinfo::set_offline_amd();
    } else {
        crate::hwinfo::set_offline_nvidia();
    }
    crate::new_work::resolve_at_host(amd);
    cmac_shader::emit::set_new_work(crate::new_work::bits());
    cmac_shader::emit::set_host_amd_pre_rdna4(f.pre_rdna4);
    // (2026-12-27, the next plan's risk-1: the area-2 defaults on RDNA 3 alone)
    cmac_shader::emit::amd_speed::set_host_rdna3(f.rdna3);
    cmac_shader::emit::set_host_rdna2(f.rdna2);
    cmac_shader::emit::set_host_nvidia(f.nvidia);
    cmac_shader::emit::set_ps_keep_waterfall_default(f.keep_waterfall);
    crate::descriptor::translate_as_host(f.view_null_slot);
    // (2026-12-27, the next plan's dk-2: the root views planned and spilled per program in the
    // offline log too, as in play; nothing unless `CMAC_AMD_ROOT_VIEWS` is set on an AMD form.)
    crate::blackbox::root_views_start(amd);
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

/// 2026-12-27 (the next plan's scale-3 review). The kind of a file `--save` writes for a program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavedKind {
    /// `<hash>.<stage>.dxil`, the translation.
    Translation,
    /// `<hash>.<stage>.replaced.dxil`, the replacement a run uses.
    Replaced,
    /// `<hash>.pixel.quad.dxil`, a pixel program's quad mask variant.
    Quad,
    /// `<hash>.<stage>.tuned-*.dxil`, a forced tuned sibling (AMD's card alone).
    Tuned,
}

/// What `cmac translate --host ... --save` writes for one container ([`program_save`]): the files
/// (their names after `<hash>.<stage>.`), what was not made, and the tuned siblings' notes.
pub struct ProgramSave {
    pub stage: &'static str,
    pub translation: cmac_shader::emit::HostShader,
    pub files: Vec<(String, SavedKind, Vec<u8>)>,
    pub failures: Vec<String>,
    pub notes: Vec<String>,
}

/// The card maker the offline form is for, as `tune::forced::for_vendor` takes it: AMD's
/// (0x1002) when [`crate::hwinfo::amd_card`], else NVIDIA's. Pure.
pub const fn save_vendor(amd_card: bool) -> u32 {
    if amd_card { 0x1002 } else { 0x10de }
}

/// 2026-12-27 (the next plan's scale-3 review). Everything `--save` writes for `container` (hash
/// `hash`), shared by `cmac translate` and this module's corpus test so the test checks the
/// command's own output: the translation, the replacement, a pixel program's quad variant, and a
/// forced tuned sibling where the form's card takes one (an AMD card's alone, as in play:
/// `tune::forced::for_vendor`; NVIDIA's form writes none).
pub fn program_save(container: &[u8], hash: &str) -> Result<ProgramSave, String> {
    use cmac_shader::emit;
    let made = translation(container, hash)?;
    let stage = made.stage;
    let mut files = vec![("dxil".to_owned(), SavedKind::Translation, made.shader.dxil.clone())];
    let mut failures = Vec::new();
    let mut notes = Vec::new();
    if let Some(own) = &made.replaced {
        files.push(("replaced.dxil".to_owned(), SavedKind::Replaced, own.dxil.clone()));
    }
    // (2026-12-25: a pixel program's quad mask variant too, the form every pixel draw runs in play)
    if stage == "pixel" {
        match quad_translation(container) {
            Ok(quad) => files.push(("quad.dxil".to_owned(), SavedKind::Quad, quad.dxil)),
            Err(e) => failures.push(format!("quad variant: {e}")),
        }
    }
    let entries = crate::tune::forced::for_vendor(save_vendor(crate::hwinfo::amd_card()), &crate::tune::forced::entries().0);
    let forced = u64::from_str_radix(hash, 16).ok().and_then(|p| crate::tune::forced::of(p, entries));
    if let Some(f) = forced {
        // (2026-12-25, the cut plan's PO-K7: an entry's rewrite chain, `<hash>.<stage>.tuned-<knobs>-r<chain>.dxil`.)
        let chain = f.rewrite_chain();
        let tuned = emit::AmdKnobs::from_word(f.knobs).map_err(|r| r.words().to_owned()).and_then(|knobs| {
            emit::with_new_work(emit::new_work_bits() | emit::NEW_WORK_TUNE, || match chain {
                Some(c) => emit::translate_amd_searched(container, knobs, c).map(|r| (r.shader, Some(r.outcome))).map_err(|e| e.refusal.words().to_owned()),
                None => emit::translate_amd_tuned(container, knobs).map(|t| (t.shader, None)).map_err(|e| e.refusal.words().to_owned()),
            })
        });
        let name = match chain {
            Some(c) => format!("tuned-{:08x}-r{:x}.dxil", f.knobs, c.word()),
            None => format!("tuned-{:08x}.dxil", f.knobs),
        };
        match tuned {
            Ok((shader, outcome)) => {
                files.push((name, SavedKind::Tuned, shader.dxil));
                if let Some(o) = outcome {
                    notes.push(format!(
                        "rewrite      {hash}: chain r{:x}: {} (cost {} -> {})",
                        f.chain,
                        crate::tune::forced::chain_sites_words(&o),
                        o.score_before,
                        o.score_after
                    ));
                }
                // (2026-12-25, the cut plan's X5: place's first-lane form, what it did to the reads.)
                if let Some(n) = emit::tune_first_lane_note(f.program) {
                    notes.push(format!("first lane   {hash}: {} first-lane reads placed, {} merged into them, {} left", n.placed, n.merged, n.left));
                }
                // (2026-12-25, the cut plan's PO-K1 step 3: hoist's view-read form, the texel reads it moved.)
                if let Some(n) = emit::tune_view_read_note(f.program) {
                    notes.push(format!("view reads   {hash}: {} shader-resource texel reads moved out of loops ({} moves)", n.reads, n.moves));
                }
                // (2026-12-25, the cut plan's PO-K8: place's atomic merge, the splat atomics it pairs.)
                if let Some(n) = emit::tune_atomic_merge_note(f.program) {
                    notes.push(format!("atomic merge {hash}: {} pairs of atomic sites merge across lanes ({} sites, {} cross-lane reads)", n.pairs, n.sites, n.reads));
                }
            }
            Err(why) => failures.push(format!("forced tuned sibling not made: {why}")),
        }
    }
    Ok(ProgramSave { stage, translation: made.shader, files, failures, notes })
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

    // 2026-12-27 (the next plan's scale-3): NVIDIA's form.

    #[test]
    fn the_nvidia_form_is_told_what_an_nvidia_card_tells() {
        let nv = nvidia_facts(None);
        assert!(nv.nvidia);
        assert_eq!(nv.max_wave, 32);
        assert!(!nv.pre_rdna4 && !nv.rdna2 && !nv.keep_waterfall && !nv.passes_read_early);
        assert_eq!(nv.view_null_slot, 999_999, "NVIDIA's driver refuses the larger heap, so play holds the portable one");
        for asked in ["portable", "uncapped", "other"] {
            assert_eq!(nvidia_facts(Some(asked)).view_null_slot, 999_999, "{asked}");
        }
        assert_eq!(host_facts(OfflineHost::Nvidia, None), nv);
        for form in [AmdForm::Rdna2, AmdForm::Rdna3, AmdForm::Rdna4] {
            let amd = host_facts(OfflineHost::Amd(form), None);
            assert_eq!(amd, amd_facts(form, None));
            assert!(!amd.nvidia, "{form:?}");
            assert_eq!(OfflineHost::Amd(form).words(), form.words());
        }
        assert_eq!(OfflineHost::Nvidia.words(), "nvidia");
    }

    /// The `CMAC_AMD_*` switches the NVIDIA-form children set, with a value each turns on with on
    /// an AMD card (`all` for those that take a program list): the translator's own and the
    /// speed plan's AMD defaults (`amd_speed::AMD_DEFAULT_ON`).
    const AMD_SWITCHES: &[(&str, &str)] = &[
        ("CMAC_AMD_39F0_HAND", "1"),
        // (2026-12-28, translator plan phase 3: the hand programs and the replacements left out by name.)
        ("CMAC_AMD_HAND", "all"),
        ("CMAC_AMD_REPLACE_SKIP", "7c1419b5888b6d38"),
        ("CMAC_AMD_39F0_HOIST_BOUND", "1"),
        ("CMAC_AMD_39F0_NO_COPY", "1"),
        ("CMAC_AMD_6D7F_HEAP_MERGE", "1"),
        ("CMAC_AMD_DEAD_LDS", "all"),
        ("CMAC_AMD_GATHER_HOIST", "all"),
        ("CMAC_AMD_GUARD_SELECTS", "all"),
        ("CMAC_AMD_HALF_ALU", "all"),
        ("CMAC_AMD_HALF_ALU_FMA", "1"),
        ("CMAC_AMD_HALF_VALUE", "all"),
        ("CMAC_AMD_XR1_F16_VALUE", "all"),
        ("CMAC_AMD_XR1_F16_RTZ", "all"),
        ("CMAC_AMD_INLINED", "1"),
        ("CMAC_AMD_LDS_TRIM", "1"),
        ("CMAC_AMD_LEAN_REPLACE", "1"),
        ("CMAC_AMD_MESH_ONE_SITE", "all"),
        ("CMAC_AMD_ONE_EXIT", "all"),
        ("CMAC_AMD_XR3B_WAVE", "all"),
        ("CMAC_AMD_PROMOTE_CBVS", "all"),
        ("CMAC_AMD_ROOT_VIEWS", "auto"),
        ("CMAC_AMD_RAYBIN_SCAN", "1"),
        ("CMAC_AMD_RAYBIN_9D1D", "1"),
        ("CMAC_AMD_SERIAL_PLACE", "1"),
        ("CMAC_AMD_REGS_6D7F", "1"),
        ("CMAC_AMD_RT_REPLACE", "1"),
        ("CMAC_AMD_RULES_MEMO", "1"),
        ("CMAC_AMD_SCALAR_READS", "all"),
        // (2026-12-28, translator round 1 lane guard: the X7 widening, which stands aside while
        // `CMAC_AMD_GUARD_SELECTS` is set as here, and the med3 NaN-select trim.)
        ("CMAC_AMD_XR1_GUARD_WIDE", "1"),
        ("CMAC_AMD_XR1_MED3_TRIM", "1"),
        // (2026-12-29, translator round 2 items 2 and 3: every program past the default lists.)
        ("CMAC_AMD_XR2_SCALAR", "all"),
        ("CMAC_AMD_XR2_GUARD", "all"),
        // (Not `CMAC_AMD_SPLIT_JOINS`: by its own rule, larp-amd's, `1` turns the split joins on
        // for any host, NVIDIA's too (`cmac_shader::emit::amd_split_joins_enabled`); this test's
        // first corpus run found it changing 12 of 180 sampled compute programs in NVIDIA's form.
        // Kept out until that is decided, so the rest stay checked.)
        ("CMAC_AMD_ZERO_SIGN", "all"),
        // (2026-12-28, translator plan round 1, lane szero)
        ("CMAC_AMD_XR1_ZERO_SIGN", "all"),
        ("CMAC_AMD_XR1_ZERO_FORM", "all"),
        // (2026-12-29, translator plan round 2 items 4 and 6b)
        ("CMAC_AMD_XR2_ZERO_SIGN", "all"),
        ("CMAC_AMD_XR2_LIST_FOLD", "1"),
        // (2026-12-29, waste hunt defaults on for amd: the two translator defaults this list lacked)
        ("CMAC_AMD_XR3_60AA", "all"),
        ("CMAC_AMD_XR2_FWD_MORE", "1"),
        ("CMAC_AMD_INDIRECT_SIBLINGS", "1"),
    ];

    /// The arms the children run in: the environment clean (twice), every switch above set on, and
    /// every AMD default set off.
    #[derive(Clone, Copy, Debug)]
    enum Arm {
        Clean,
        AmdSet,
        AmdSetSplitJoins,
        AmdDefaultsOff,
    }

    /// This test binary again, on `test` alone, with no `CMAC_` or `LARP_` value but the corpus's,
    /// in `arm`, told `child` (its own work) and `out`. The replacement folder is
    /// `CMAC_CORPUS_SHADER_REPLACE` where given (as `--save` reads one), else off: a test binary's
    /// folder holds none.
    fn child(test: &str, arm: Arm, out: &std::path::Path) -> std::process::Output {
        let mut c = std::process::Command::new(std::env::current_exe().unwrap());
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy();
            if (name.starts_with("CMAC_") || name.starts_with("LARP_")) && !name.starts_with("CMAC_CORPUS_") {
                c.env_remove(&*name);
            }
        }
        let replace = std::env::var_os("CMAC_CORPUS_SHADER_REPLACE").unwrap_or_else(|| "0".into());
        c.env(CHILD, out).env("CMAC_SHADER_REPLACE", replace);
        match arm {
            Arm::Clean => {}
            Arm::AmdSet | Arm::AmdSetSplitJoins => {
                for (name, value) in AMD_SWITCHES {
                    c.env(name, value);
                }
                // (A forced tuned sibling for the fixture: an AMD card's form alone takes one.)
                c.env(crate::tune::forced::SWITCH, format!("{}=0xc00000", hash_of(&fixture())));
                if matches!(arm, Arm::AmdSetSplitJoins) {
                    c.env("CMAC_AMD_SPLIT_JOINS", "1");
                }
            }
            Arm::AmdDefaultsOff => {
                for name in crate::amd_speed::AMD_DEFAULT_ON {
                    c.env(name, "0");
                }
                // (2026-12-29, waste hunt defaults on for amd: the translator's tables too)
                use cmac_shader::emit::amd_speed as tr;
                let valued = tr::AMD_DEFAULT_VALUES_RDNA3.iter().map(|(n, _)| n);
                for name in tr::AMD_DEFAULT_ON.iter().chain(tr::AMD_DEFAULT_ON_RDNA3).chain(valued) {
                    c.env(name, "0");
                }
            }
        }
        c.args(["--exact", test, "--nocapture"]).output().unwrap()
    }

    const CHILD: &str = "CMAC_OFFLINE_FORM_TEST_OUT";

    /// The 16 hex digits a run names a container by.
    fn hash_of(bytes: &[u8]) -> String {
        blake3::hash(bytes).to_hex()[..16].to_owned()
    }

    #[path = "../../../../cmac-shader/tests/page_boundaries/page_boundary_input.rs"]
    mod page_boundary_input;

    /// A compute program that stores v2 at the address in v[0:1] (`scalar_scc.rs`'s form): the
    /// in-repo program every byte-stability run checks, with or without a corpus.
    fn fixture() -> Vec<u8> {
        const NULL: u32 = 125;
        let v_mov = |dst: u32, src: u32| 0x7E00_0200 | dst << 17 | src;
        let mut code = vec![v_mov(0, 2), v_mov(1, 3), v_mov(2, 4)];
        code.extend([0xDC00_8000 | 0x1C << 18, NULL << 16 | 2 << 8]);
        code.push(0xBF81_0000); // s_endpgm
        page_boundary_input::boundary_container(&code, 3, 4 << 1, [1, 1, 1])
    }

    #[test]
    fn a_save_takes_forced_siblings_on_an_amd_card_alone() {
        assert_eq!(save_vendor(true), 0x1002);
        assert_eq!(save_vendor(false), 0x10de);
        let entries = [crate::tune::forced::Forced { program: 1, knobs: 0xc0_0000, chain: 0 }];
        assert_eq!(crate::tune::forced::for_vendor(save_vendor(true), &entries), &entries[..]);
        assert!(crate::tune::forced::for_vendor(save_vendor(false), &entries).is_empty());
    }

    /// NVIDIA's form: every AMD-only state the translator reads is off whatever `CMAC_AMD_*` says,
    /// on the card side (`amd_speed::switch`) and the translator's (`host_amd` and each lane's
    /// `armed`). The one known exception, `CMAC_AMD_SPLIT_JOINS=1` (larp-amd's rule: any host),
    /// is asserted as it is, so a later gate flips this test on purpose.
    #[test]
    fn the_nvidia_form_keeps_every_amd_switch_off() {
        use cmac_shader::emit;
        if let Some(out) = std::env::var_os(CHILD) {
            let f = translate_as(OfflineHost::Nvidia, None);
            assert!(f.nvidia);
            assert!(!crate::hwinfo::amd_card());
            assert_eq!(crate::hwinfo::amd_card_if_known(), Some(false));
            assert!(!crate::amd_speed::amd());
            assert!(emit::host_nvidia());
            let on: Vec<&str> =
                AMD_SWITCHES.iter().map(|(n, _)| *n).chain(crate::amd_speed::AMD_DEFAULT_ON.iter().copied()).filter(|n| crate::amd_speed::switch(n)).collect();
            assert!(on.is_empty(), "on in NVIDIA's form: {on:?}");
            assert!(!emit::amd_speed::host_amd());
            let armed = [
                ("dead lds", emit::dead_lds_armed()),
                ("zero sign", emit::zero_sign_armed()),
                ("zero form", emit::zero_form_armed()),
                ("scalar reads", emit::scalar_reads_armed()),
                ("one exit", emit::one_exit_armed()),
                ("helper own", emit::helper_own_armed()),
                ("guard selects", emit::guard_sel_armed()),
                ("xr1 guard wide", emit::xr1_guard_wide_armed()),
                ("xr1 med3 trim", emit::xr1_med3_trim_armed()),
                ("xr2 guard", emit::xr2_guard_armed()),
                ("xr2 scalar", *emit::amd_speed::overhaul::xr2_scalar() != emit::amd_speed::overhaul::Xr2Scalar::Off),
                ("gather hoist", emit::gather_hoist_armed()),
                ("half value", emit::half_value_armed()),
                ("xr1 f16 value", emit::f16_xr1_armed(emit::F16Xr1Form::Value)),
                ("xr1 f16 rtz", emit::f16_xr1_armed(emit::F16Xr1Form::Rtz)),
                ("half alu", matches!(emit::half_alu_state(), Ok(true))),
                ("mesh one site", emit::mesh_one_site_armed()),
                ("promote cbvs", emit::amd_promote_armed()),
                ("root views", emit::amd_speed::root_views::armed()),
                // (2026-12-29, waste hunt defaults on for amd)
                ("xr3 60aa", emit::amd_speed::translator_tune::xr3_60aa::armed()),
                ("xr2 fwd more", emit::amd_speed::xr2_more::on(emit::amd_speed::xr2_more::FWD_MORE)),
                ("overhaul hand transforms", !emit::amd_speed::overhaul::hand_on().is_empty()),
            ];
            let armed: Vec<&str> = armed.iter().filter(|(_, on)| *on).map(|(n, _)| *n).collect();
            assert!(armed.is_empty(), "armed in NVIDIA's form: {armed:?}");
            // (The known exception: on when asked, whatever the host; off otherwise.)
            let split_asked = std::env::var("CMAC_AMD_SPLIT_JOINS").is_ok_and(|v| v.trim() == "1");
            assert_eq!(emit::amd_split_joins_enabled(), split_asked, "CMAC_AMD_SPLIT_JOINS in NVIDIA's form");
            std::fs::write(out, b"ran").unwrap();
            return;
        }
        let dir = std::env::temp_dir().join(format!("cmac-offline-nv-switches-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for arm in [Arm::Clean, Arm::AmdSet, Arm::AmdSetSplitJoins, Arm::AmdDefaultsOff] {
            let mark = dir.join(format!("{arm:?}"));
            let o = child("offline::tests::the_nvidia_form_keeps_every_amd_switch_off", arm, &mark);
            assert!(o.status.success(), "{arm:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            assert_eq!(std::fs::read(&mark).ok().as_deref(), Some(&b"ran"[..]), "{arm:?}: the child did not run");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The programs a save run checks: the in-repo [`fixture`] always, then the corpus's
    /// (`CMAC_CORPUS_DXBC_DIR`: `.dxbc` files, or a save's `.cdxil`), by name, at most [`MOST`].
    fn programs() -> Vec<Vec<u8>> {
        let mut files: Vec<std::path::PathBuf> = std::env::var_os("CMAC_CORPUS_DXBC_DIR")
            .and_then(|dir| std::fs::read_dir(dir).ok())
            .map(|read| {
                read.filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|x| x == "dxbc" || x == "cdxil"))
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        files.truncate(MOST);
        std::iter::once(fixture()).chain(files.iter().map(|p| std::fs::read(p).unwrap())).collect()
    }

    const MOST: usize = 256;

    /// A folder's files, by name, with their bytes.
    fn files_of(dir: &std::path::Path) -> std::collections::BTreeMap<String, Vec<u8>> {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap()))
            .collect()
    }

    /// Two NVIDIA-form saves are the same bytes, and the same again with every AMD switch set (a
    /// forced tuned entry too) and with the AMD defaults set off: what `cmac translate --host
    /// nvidia --save` writes, through the command's own [`program_save`], set up as the command
    /// sets it up. Each save is a process of its own (the host's facts are the process's). The
    /// in-repo fixture always; a corpus with `CMAC_CORPUS_DXBC_DIR`.
    #[test]
    fn nvidia_form_saves_are_byte_stable_and_blind_to_amd_switches() {
        if let Some(out) = std::env::var_os(CHILD) {
            let out = std::path::PathBuf::from(out);
            translate_as(OfflineHost::Nvidia, None);
            crate::shader_replace::open().unwrap();
            std::fs::create_dir_all(&out).unwrap();
            // (as `cmac translate` does before a save: a forced sibling only once a key read the parts)
            let _ = cmac_shader::emit::amd_code_key();
            crate::lmb081::offline_host();
            for bytes in programs() {
                let hash = hash_of(&bytes);
                match program_save(&bytes, &hash) {
                    Ok(save) => {
                        for (suffix, _, dxil) in &save.files {
                            std::fs::write(out.join(format!("{hash}.{}.{suffix}", save.stage)), dxil).unwrap();
                        }
                        if !save.failures.is_empty() {
                            std::fs::write(out.join(format!("{hash}.failures")), save.failures.join("\n")).unwrap();
                        }
                    }
                    Err(e) => std::fs::write(out.join(format!("{hash}.refused")), e).unwrap(),
                }
            }
            return;
        }
        let fixture_hash = hash_of(&fixture());
        let dir = std::env::temp_dir().join(format!("cmac-offline-nv-saves-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let test = "offline::tests::nvidia_form_saves_are_byte_stable_and_blind_to_amd_switches";
        let mut saves = Vec::new();
        for (i, arm) in [Arm::Clean, Arm::Clean, Arm::AmdSet, Arm::AmdDefaultsOff].into_iter().enumerate() {
            let out = dir.join(format!("{i}-{arm:?}"));
            let o = child(test, arm, &out);
            assert!(o.status.success(), "{arm:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            saves.push((arm, files_of(&out)));
        }
        let (_, first) = &saves[0];
        assert!(first.contains_key(&format!("{fixture_hash}.compute.dxil")), "the fixture did not translate: {:?}", first.keys());
        let translated = first.keys().filter(|n| n.ends_with(".dxil")).count();
        for (arm, save) in &saves[1..] {
            let names: Vec<_> = first.keys().filter(|n| save.get(*n) != first.get(*n)).chain(save.keys().filter(|n| !first.contains_key(*n))).collect();
            assert!(names.is_empty(), "{arm:?}: {} files differ from the first save: {names:?}", names.len());
        }
        assert!(saves.iter().all(|(_, s)| !s.keys().any(|n| n.contains(".tuned-"))), "a tuned sibling in NVIDIA's form");
        println!("nvidia form: {translated} translations, 4 saves byte-identical");
        let _ = std::fs::remove_dir_all(dir);
    }
}
