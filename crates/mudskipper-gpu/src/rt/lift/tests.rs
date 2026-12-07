//! Tests of the lifting fallback (`super`): the switch, its gates, the
//! lifted stage's root views, the shader cache's keys, and on the card the
//! table's programs from the book of the title's pipelines lifted and made
//! into host pipelines.

use std::collections::BTreeMap;

use mudskipper_shader::emit::{HostShader, UserData};
use mudskipper_shader::{HwStage, RootType};

use super::*;

/// A translation with user data `user_data` and nothing else.
fn translation(user_data: Vec<UserData>) -> HostShader {
    HostShader {
        stage: HwStage::Cs,
        dxil: Vec::new(),
        user_data,
        samplers: Vec::new(),
        static_samplers: Vec::new(),
        root_cbvs: Vec::new(),
        root_srvs: vec![3],
        root_uavs: Vec::new(),
        root_indexed_views: Vec::new(),
    }
}

/// For a test's thread: the lifting's mode and host ray tracing (an empty
/// set of replacements in use), until dropped.
struct Here;

impl Here {
    fn new(m: Mode, host: bool) -> Here {
        TEST_MODE.set(Some(m));
        let set: Option<&'static super::super::replace::Set> =
            host.then(|| &*Box::leak(Box::new(super::super::replace::Set::default())));
        contract::use_here(set);
        Here
    }
}

impl Drop for Here {
    fn drop(&mut self) {
        TEST_MODE.set(None);
        contract::use_here(None);
    }
}

#[test]
fn the_switch_reads_one_and_force() {
    assert_eq!(parse(None), Mode::Off);
    assert_eq!(parse(Some("0")), Mode::Off);
    assert_eq!(parse(Some("yes")), Mode::Off);
    assert_eq!(parse(Some("1")), Mode::Refused);
    assert_eq!(parse(Some(" 1 ")), Mode::Refused);
    assert_eq!(parse(Some("force")), Mode::Force);
    assert_eq!(parse(Some("FORCE")), Mode::Force);
}

/// Nothing is lifted with the switch off, without host ray tracing, or for
/// a program not in the table, even with `force`.
#[test]
fn the_lifting_acts_only_where_it_may() {
    let listed_hash = format!("{:016x}", mudskipper_shader::emit::lift::hashes()[0]);
    assert!(listed(&listed_hash));
    assert!(!listed("0123456789abcdef") && !listed("not a hash") && !listed(""));
    let shader = crate::pipeline::unshared("compute", b"a program of no table");
    {
        let _here = Here::new(Mode::Off, true);
        assert!(!on() && !for_stage(&shader));
    }
    {
        let _here = Here::new(Mode::Force, false);
        assert!(!on() && !for_stage(&shader));
    }
    {
        let _here = Here::new(Mode::Force, true);
        assert!(on());
        assert!(!for_stage(&shader), "a program not in the table");
    }
    {
        let _here = Here::new(Mode::Refused, true);
        assert!(!contract::was_refused(&listed_hash, "compute"));
    }
}

/// A lifted stage binds a root SRV `t<248 + k> space1` for each structure
/// view its translation names, and reads the title's view from that dword's
/// table and dword; nothing else of ours.
#[test]
fn a_lifted_stage_binds_its_structures() {
    let t = translation(vec![
        UserData { index: 0, slot: 1, root: RootType::Table, dword: 0 },
        UserData { index: 1, slot: 1, root: RootType::Other(USER_RT_STRUCTURE + 2), dword: 4 },
        UserData { index: 2, slot: 2, root: RootType::Other(USER_RT_STRUCTURE), dword: 8 },
    ]);
    let mut params = vec![D3D12_ROOT_PARAMETER1::default(); 3];
    let plan = root_parameters(&t, D3D12_SHADER_VISIBILITY_ALL, &mut params);
    assert!(plan.replaced && plan.lifted && !plan.walks_unreplaced && !plan.heap_structures);
    assert_eq!(plan.structure_user, [Some((2, 8)), None, Some((1, 4)), None]);
    assert_eq!(plan.structures, vec![(0, 3), (2, 4)]);
    assert!(plan.instances.is_empty());
    assert_eq!((plan.pool, plan.counts, plan.lists, plan.shifts), (None, None, None, None));
    assert_eq!(params.len(), 5);
    for (p, register) in [(&params[3], 248), (&params[4], 250)] {
        assert_eq!(p.ParameterType, D3D12_ROOT_PARAMETER_TYPE_SRV);
        // SAFETY: the member its type says.
        let d = unsafe { p.Anonymous.Descriptor };
        assert_eq!((d.ShaderRegister, d.RegisterSpace), (register, mudskipper_shader::emit::ROOT_CBV_SPACE));
    }
    // (none named: no structure, nothing added)
    let mut none = Vec::new();
    let plan = root_parameters(&translation(Vec::new()), D3D12_SHADER_VISIBILITY_ALL, &mut none);
    assert!(none.is_empty() && plan.structures.is_empty());
}

/// The translator's codes and slots for the lifting are the replacements'.
#[test]
fn the_codes_are_the_replacements() {
    assert_eq!(USER_RT_STRUCTURE, contract::USER_RT_STRUCTURE);
    assert_eq!(SLOT_RTAS, super::super::replace::SLOT_RTAS);
    assert_eq!(RTAS_VIEWS, super::super::replace::RTAS_VIEWS);
}

/// Lifted translations have a key of their own; every other translation's
/// key is the one it had.
#[test]
fn lifted_translations_have_a_key_of_their_own() {
    let plain = crate::shader_cache::translation();
    let lifted = crate::shader_cache::lifted_translation();
    assert_ne!(plain, lifted);
    assert_eq!(lifted, crate::shader_cache::lifted_translation());
    {
        // (the lifting on changes no other translation's key)
        let _here = Here::new(Mode::Force, true);
        assert_eq!(plain, crate::shader_cache::translation());
    }
    assert_eq!(plain, crate::shader_cache::translation());
}

/// On the card (skipped without DXR tier 1.1 or the book of the title's
/// pipelines): each program of the table the book has is lifted (with
/// `force`), makes a host pipeline from its lifted translation, and binds
/// its structures, unless one of the lifting's checks of its sites refuses
/// it (then it stays skipped, as before; said here). A lifted translation
/// that makes no pipeline, or a lifted form that does not translate after
/// the checks passed, fails.
#[test]
fn lifted_programs_make_host_pipelines() {
    if crate::host::host().is_none() {
        eprintln!("skipped: no host device");
        return;
    }
    if !super::super::hardware() {
        eprintln!("skipped: the card has no DXR tier 1.1");
        return;
    }
    let mut wanted = Vec::new();
    for h in mudskipper_shader::emit::lift::hashes() {
        for stage in ["compute", "pixel", "vertex", "mesh"] {
            wanted.push((format!("{h:016x}"), stage));
        }
    }
    // One whole-book test at a time (2026-12-06 evening: `titles::one_at_a_time`).
    let _book = super::super::titles::one_at_a_time();
    let pipelines = super::super::titles::pipelines(&wanted);
    if pipelines.is_empty() {
        // (`MUD_RT_BOOK_TESTS=1` named since the 2026-12-06 evening merge.)
        eprintln!(
            "skipped: no book of the title's pipelines (MUD_RT_BOOK_TESTS=1 asks for it), or none of the table's programs in it"
        );
        return;
    }
    let _here = Here::new(Mode::Force, true);
    let mut made = 0;
    let mut refused: BTreeMap<(String, &str), String> = BTreeMap::new();
    let mut failed: BTreeMap<(String, &str), String> = BTreeMap::new();
    for ((hash, stage), shaders, g) in &pipelines {
        let Some(shader) = shaders.iter().find(|s| &s.hash == hash && s.stage == *stage) else { continue };
        if shader.lifted().is_none() {
            let h = u64::from_str_radix(hash, 16).expect("a hash");
            match mudskipper_shader::emit::lift::translate_lifted(shader.container(), h) {
                // (a check of the sites: the program stays skipped, as before)
                Err(why) if why.starts_with(mudskipper_shader::emit::lift::CHECKS) => {
                    refused.insert((hash.clone(), stage), why)
                }
                Err(why) => failed.insert((hash.clone(), stage), why),
                Ok(_) => failed.insert((hash.clone(), stage), "its lifted translation was not made".to_owned()),
            };
            continue;
        }
        let Some(p) = crate::pipeline::host::HostPipeline::new(shaders, g.as_deref()) else {
            failed.insert((hash.clone(), stage), "no host pipeline (see the log)".to_owned());
            continue;
        };
        let st = p.stages.iter().find(|s| &s.shader.hash == hash && s.shader.stage == *stage).expect("its stage");
        assert!(st.lifted, "{hash}.{stage}: the lifted translation");
        let plan = st.rt.as_ref().expect("a lifted stage's plan");
        assert!(plan.replaced && plan.lifted && !plan.structures.is_empty(), "{hash}.{stage}: {plan:?}");
        assert!(!p.rt_skips, "{hash}.{stage}: a lifted stage is not skipped");
        assert!(st.translated().rt.is_none(), "{hash}.{stage}: not a replacement's code");
        made += 1;
    }
    eprintln!(
        "lifted programs: {} in the book, made {made}, refused by the checks {}, failed {}",
        pipelines.len(),
        refused.len(),
        failed.len()
    );
    for ((hash, stage), why) in &refused {
        eprintln!("  refused {hash}.{stage}: {why}");
    }
    for ((hash, stage), why) in &failed {
        eprintln!("  FAILED {hash}.{stage}: {why}");
    }
    assert!(failed.is_empty(), "{} failed", failed.len());
    assert!(made > 0, "no program of the table lifted");
}
