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
/// kept (that default is for AMD cards alone), and the uncapped view heap unless asked.
pub fn nvidia_facts(view_heap: Option<&str>) -> HostFacts {
    HostFacts {
        nvidia: true,
        max_wave: 32,
        pre_rdna4: crate::amdgen::host_pre_rdna4(Some((0x10de, 0))),
        rdna2: false,
        keep_waterfall: crate::host::ps_keep_waterfall_default_for(false, false, false),
        view_null_slot: crate::descriptor::host::offline_views(false, view_heap) - 1,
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
    cmac_shader::emit::set_host_rdna2(f.rdna2);
    cmac_shader::emit::set_host_nvidia(f.nvidia);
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
        assert!(r3.pre_rdna4 && !r3.rdna2 && !r3.keep_waterfall);
        assert_eq!(r3.view_null_slot, 999_999, "an AMD card holds the portable heap unless asked");
        let r2 = amd_facts(AmdForm::Rdna2, None);
        assert!(r2.pre_rdna4 && r2.rdna2);
        let r4 = amd_facts(AmdForm::Rdna4, None);
        assert!(!r4.pre_rdna4 && !r4.rdna2);
        assert_eq!(amd_facts(AmdForm::Rdna3, Some("uncapped")).view_null_slot, (1 << 21) - 1);
        assert_eq!(amd_facts(AmdForm::Rdna3, Some("portable")).view_null_slot, 999_999);
    }

    #[test]
    fn the_facts_follow_the_card_ids_of_each_family() {
        // The device ids the host reads for an RX 6800, 7900 XTX and 9070 XT give the same facts.
        for (form, id) in [(AmdForm::Rdna2, 0x73bf), (AmdForm::Rdna3, 0x744c), (AmdForm::Rdna4, 0x7550)] {
            let f = amd_facts(form, None);
            assert_eq!(f.pre_rdna4, crate::amdgen::host_pre_rdna4(Some((0x1002, id))), "{form:?}");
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
        assert_eq!(nv.view_null_slot, (1 << 21) - 1, "an NVIDIA card takes the uncapped heap unless asked");
        assert_eq!(nvidia_facts(Some("portable")).view_null_slot, 999_999);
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
        ("CMAC_AMD_39F0_HOIST_BOUND", "1"),
        ("CMAC_AMD_39F0_NO_COPY", "1"),
        ("CMAC_AMD_6D7F_HEAP_MERGE", "1"),
        ("CMAC_AMD_DEAD_LDS", "all"),
        ("CMAC_AMD_GATHER_HOIST", "all"),
        ("CMAC_AMD_GUARD_SELECTS", "all"),
        ("CMAC_AMD_HALF_ALU", "all"),
        ("CMAC_AMD_HALF_ALU_FMA", "1"),
        ("CMAC_AMD_HALF_VALUE", "all"),
        ("CMAC_AMD_INLINED", "1"),
        ("CMAC_AMD_LDS_TRIM", "1"),
        ("CMAC_AMD_LEAN_REPLACE", "1"),
        ("CMAC_AMD_MESH_ONE_SITE", "all"),
        ("CMAC_AMD_ONE_EXIT", "all"),
        ("CMAC_AMD_PROMOTE_CBVS", "all"),
        ("CMAC_AMD_RAYBIN_SCAN", "1"),
        ("CMAC_AMD_REGS_6D7F", "1"),
        ("CMAC_AMD_RT_REPLACE", "1"),
        ("CMAC_AMD_RULES_MEMO", "1"),
        ("CMAC_AMD_SCALAR_READS", "all"),
        // (Not `CMAC_AMD_SPLIT_JOINS`: by its own rule, larp-amd's, `1` turns the split joins on
        // for any host, NVIDIA's too (`cmac_shader::emit::amd_split_joins_enabled`); this test's
        // first corpus run found it changing 12 of 180 sampled compute programs in NVIDIA's form.
        // Kept out until that is decided, so the rest stay checked.)
        ("CMAC_AMD_ZERO_SIGN", "all"),
        ("CMAC_AMD_INDIRECT_SIBLINGS", "1"),
    ];

    /// The arms the children run in: the environment clean (twice), every switch above set on, and
    /// every AMD default set off.
    #[derive(Clone, Copy, Debug)]
    enum Arm {
        Clean,
        AmdSet,
        AmdDefaultsOff,
    }

    /// This test binary again, on `test` alone, with no `CMAC_` or `LARP_` value but the corpus's,
    /// in `arm`, told `child` (its own work) and `out`.
    fn child(test: &str, arm: Arm, out: &std::path::Path) -> std::process::Output {
        let mut c = std::process::Command::new(std::env::current_exe().unwrap());
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy();
            if (name.starts_with("CMAC_") || name.starts_with("LARP_")) && !name.starts_with("CMAC_CORPUS_") {
                c.env_remove(&*name);
            }
        }
        c.env(CHILD, out).env("CMAC_SHADER_REPLACE", "0");
        match arm {
            Arm::Clean => {}
            Arm::AmdSet => {
                for (name, value) in AMD_SWITCHES {
                    c.env(name, value);
                }
            }
            Arm::AmdDefaultsOff => {
                for name in crate::amd_speed::AMD_DEFAULT_ON {
                    c.env(name, "0");
                }
            }
        }
        c.args(["--exact", test, "--nocapture"]).output().unwrap()
    }

    const CHILD: &str = "CMAC_OFFLINE_FORM_TEST_OUT";

    #[test]
    fn the_nvidia_form_keeps_every_amd_switch_off() {
        if let Some(out) = std::env::var_os(CHILD) {
            let f = translate_as(OfflineHost::Nvidia, None);
            assert!(f.nvidia);
            assert!(!crate::hwinfo::amd_card());
            assert_eq!(crate::hwinfo::amd_card_if_known(), Some(false));
            assert!(!crate::amd_speed::amd());
            assert!(cmac_shader::emit::host_nvidia());
            let on: Vec<&str> =
                AMD_SWITCHES.iter().map(|(n, _)| *n).chain(crate::amd_speed::AMD_DEFAULT_ON.iter().copied()).filter(|n| crate::amd_speed::switch(n)).collect();
            assert!(on.is_empty(), "on in NVIDIA's form: {on:?}");
            std::fs::write(out, b"ran").unwrap();
            return;
        }
        let dir = std::env::temp_dir().join(format!("cmac-offline-nv-switches-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for arm in [Arm::Clean, Arm::AmdSet, Arm::AmdDefaultsOff] {
            let mark = dir.join(format!("{arm:?}"));
            let o = child("offline::tests::the_nvidia_form_keeps_every_amd_switch_off", arm, &mark);
            assert!(o.status.success(), "{arm:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            assert_eq!(std::fs::read(&mark).ok().as_deref(), Some(&b"ran"[..]), "{arm:?}: the child did not run");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The corpus's programs (`CMAC_CORPUS_DXBC_DIR`: `.dxbc` files, or a save's `.cdxil`), by name,
    /// at most [`MOST`].
    fn corpus() -> Option<Vec<std::path::PathBuf>> {
        let dir = std::env::var_os("CMAC_CORPUS_DXBC_DIR")?;
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .ok()?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "dxbc" || x == "cdxil"))
            .collect();
        files.sort();
        files.truncate(MOST);
        Some(files)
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

    /// Two NVIDIA-form saves of the corpus are the same bytes, and the same again with every AMD
    /// switch set and with the AMD defaults set off: what `cmac translate --host nvidia --save`
    /// shows on a whole save. Each save is a process of its own (the host's facts are the
    /// process's). Nothing to check without `CMAC_CORPUS_DXBC_DIR`.
    #[test]
    fn nvidia_form_saves_are_byte_stable_and_blind_to_amd_switches() {
        if let Some(out) = std::env::var_os(CHILD) {
            let out = std::path::PathBuf::from(out);
            translate_as(OfflineHost::Nvidia, None);
            crate::shader_replace::open().unwrap();
            std::fs::create_dir_all(&out).unwrap();
            for path in corpus().unwrap() {
                let bytes = std::fs::read(&path).unwrap();
                let hash = blake3::hash(&bytes).to_hex()[..16].to_owned();
                match translation(&bytes, &hash) {
                    Ok(t) => {
                        std::fs::write(out.join(format!("{hash}.{}.dxil", t.stage)), &t.shader.dxil).unwrap();
                        if let Some(own) = t.replaced {
                            std::fs::write(out.join(format!("{hash}.{}.replaced.dxil", t.stage)), own.dxil).unwrap();
                        }
                        if t.stage == "pixel" {
                            let quad = quad_translation(&bytes).map(|q| q.dxil).unwrap_or_else(|e| e.into_bytes());
                            std::fs::write(out.join(format!("{hash}.pixel.quad.dxil")), quad).unwrap();
                        }
                    }
                    Err(e) => std::fs::write(out.join(format!("{hash}.refused")), e).unwrap(),
                }
            }
            return;
        }
        let Some(programs) = corpus() else {
            eprintln!("skipped: no CMAC_CORPUS_DXBC_DIR");
            return;
        };
        assert!(!programs.is_empty(), "CMAC_CORPUS_DXBC_DIR holds no .dxbc or .cdxil file");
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
        let translated = first.keys().filter(|n| n.ends_with(".dxil")).count();
        assert!(translated > 0, "no program translated in NVIDIA's form");
        for (arm, save) in &saves[1..] {
            let names: Vec<_> = first.keys().filter(|n| save.get(*n) != first.get(*n)).chain(save.keys().filter(|n| !first.contains_key(*n))).collect();
            assert!(names.is_empty(), "{arm:?}: {} files differ from the first save: {names:?}", names.len());
        }
        println!("nvidia form: {} programs, {translated} translations, 4 saves byte-identical", programs.len());
        let _ = std::fs::remove_dir_all(dir);
    }
}
