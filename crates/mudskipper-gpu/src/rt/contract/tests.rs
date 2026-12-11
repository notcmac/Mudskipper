use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use mudskipper_shader::emit::{
    HostShader, SLOT_STRIDES, StaticSampler, USER_DISPATCH_THREADS_X, USER_MESH_SPLIT, USER_ROOT_ADDRESS, UserData,
};
use mudskipper_shader::native::StageIo;
use mudskipper_shader::{HwStage, NativeProgram, ResourceType, RootParam, RootType, UsedResource};
use windows::core::Interface as _;

use super::super::replace::{Binding, Interface, Replacement, View};
use super::*;

/// A binding of PSV type `kind` at `register` of `space`.
fn binding(kind: u32, space: u32, register: u32, structure: bool) -> Binding {
    Binding { kind, space, lower: register, upper: register, structure }
}

/// A replacement with user data, a raw SRV t3, two structure views (the
/// first with positions), the lists, the shifts, the strides, the instance
/// array, counters and pool of view 0, and a sampler.
fn replacement() -> Replacement {
    Replacement {
        hash: "0123456789abcdef".to_owned(),
        stage: "compute",
        path: PathBuf::new(),
        dxil: b"the replacement's code".to_vec(),
        bindings: vec![
            binding(2, 0, 0, false),
            binding(4, 1, 3, false),
            binding(4, 1, 248, true),
            binding(4, 1, 249, true),
            binding(4, 1, 252, false),
            binding(4, 1, 253, false),
            binding(4, 1, 255, false),
            binding(7, 1, 248, false),
            binding(7, 1, 252, false),
            binding(7, 1, 254, false),
            binding(1, 0, 0, false),
        ],
        views: vec![
            View { k: 0, slot: 1, dword: 8, positions: true },
            View { k: 1, slot: 1, dword: 16, positions: false },
        ],
        heap: true,
        interface: None,
    }
}

/// A translation: constants at dwords 0 and 1, a table at 2, the memory
/// base the host computes at 5, a root SRV t3 and an immediate sampler.
fn translation() -> HostShader {
    let user = |index, slot, root, dword| UserData { index, slot, root, dword };
    HostShader {
        stage: HwStage::Cs,
        dxil: b"the translation's code".to_vec(),
        user_data: vec![
            user(0, 0, RootType::Constants, 0),
            user(1, 0, RootType::Constants, 1),
            user(2, 1, RootType::Table, 0),
            user(5, 0, RootType::Other(mudskipper_shader::emit::USER_MEMORY_BASE), 0),
        ],
        samplers: vec![[0; 4]],
        static_samplers: vec![StaticSampler::from_words([0; 4])],
        root_cbvs: Vec::new(),
        root_srvs: vec![3],
        root_uavs: Vec::new(),
        root_indexed_views: Vec::new(),
    }
}

#[test]
fn larp_codes_map_to_codes_of_our_own() {
    use mudskipper_shader::emit::{USER_MEMORY_BASE, USER_VIEW_ADDRESS, USER_VIEW_BIAS};
    assert_eq!(from_larp(larp::MEMORY_BASE), Ok(USER_MEMORY_BASE));
    assert_eq!(from_larp(larp::VIEW_ADDRESS), Ok(USER_VIEW_ADDRESS));
    assert_eq!(from_larp(larp::VIEW_ADDRESS + 1), Ok(USER_VIEW_ADDRESS + 1));
    assert_eq!(from_larp(larp::VIEW_BIAS), Ok(USER_VIEW_BIAS));
    assert_eq!(from_larp(larp::GROUP_BASE), Ok(USER_RT_GROUP_BASE));
    for k in 0..u32::from(RTAS_VIEWS) {
        assert_eq!(from_larp(larp::RTAS + k), Ok(USER_RT_STRUCTURE + k));
    }
    assert!(from_larp(larp::QUAD_MASK).is_err());
    assert!(from_larp(0x200).is_err());
    // larp's 0x104 to 0x108 mean other things in Mudskipper: none maps onto
    // a code of Mudskipper's own, and every one maps onto one of ours.
    let taken = [USER_ROOT_ADDRESS, USER_ROOT_ADDRESS + 1, USER_DISPATCH_THREADS_X, USER_MESH_SPLIT];
    for kind in larp::GROUP_BASE..larp::RTAS + u32::from(RTAS_VIEWS) {
        let ours = from_larp(kind).unwrap();
        assert!(!taken.contains(&ours) && (0x100..=0x107).all(|old| old != ours), "{kind:#x} -> {ours:#x}");
        assert!(is_ours(ours));
    }
    assert!(!(0x100..=0x107).any(is_ours));
}

#[test]
fn the_adapter_adds_dwords_and_views_of_its_own() {
    let r = replacement();
    let host = translation();
    let adapted = adapt(&r, &host).unwrap();
    assert_eq!(adapted.dxil, r.dxil);
    // The translation's dwords where they were, the structure views' after its last.
    assert_eq!(adapted.user_data[..4], host.user_data[..]);
    assert_eq!(
        adapted.user_data[4..],
        [
            UserData { index: 6, slot: 1, root: RootType::Other(USER_RT_STRUCTURE), dword: 8 },
            UserData { index: 7, slot: 1, root: RootType::Other(USER_RT_STRUCTURE + 1), dword: 16 },
        ]
    );
    assert_eq!(adapted.user_data_dwords(), 8);
    // The strides join the translation's root views; ours do not.
    assert_eq!(adapted.root_srvs, [3, SLOT_STRIDES]);
    assert!(adapted.root_uavs.is_empty());

    // What the translation does not offer is refused.
    let mut other = replacement();
    other.bindings.push(binding(4, 1, 7, false));
    let why = adapt(&other, &host).unwrap_err();
    assert!(why.contains("t7 space1"), "{why}");
    let mut two = replacement();
    two.bindings.push(binding(1, 0, 1, false));
    assert!(adapt(&two, &host).is_err());
    // A translation that binds one of our registers.
    let mut clash = translation();
    clash.root_srvs.push(SLOT_LISTS);
    assert!(adapt(&r, &clash).is_err());
    // A structure the replacement binds without declaring its view.
    let mut undeclared = replacement();
    undeclared.views.pop();
    assert!(adapt(&undeclared, &host).is_err());
}

#[test]
fn a_replaced_stage_gets_root_views_of_its_own() {
    let r: &'static Replacement = Box::leak(Box::new(replacement()));
    let applied = Applied { replacement: r, without_translation: false };
    let mut params = vec![root_view(D3D12_ROOT_PARAMETER_TYPE_SRV, 3, D3D12_SHADER_VISIBILITY_ALL)];
    let plan = root_parameters(&applied, D3D12_SHADER_VISIBILITY_ALL, &mut params);
    assert_eq!(
        plan,
        StagePlan {
            replaced: true,
            structure_user: [Some((1, 8)), Some((1, 16)), None, None],
            structures: vec![(0, 1), (1, 2)],
            lists: Some(3),
            shifts: Some(4),
            instances: vec![(0, 5)],
            counts: Some(6),
            pool: Some(7),
            heap_structures: true,
            walks_unreplaced: false,
            lifted: false,
        }
    );
    let registers: Vec<(i32, u32)> = params
        .iter()
        .map(|p| {
            // SAFETY: every parameter here is a root descriptor.
            (p.ParameterType.0, unsafe { p.Anonymous.Descriptor.ShaderRegister })
        })
        .collect();
    let (srv, uav) = (D3D12_ROOT_PARAMETER_TYPE_SRV.0, D3D12_ROOT_PARAMETER_TYPE_UAV.0);
    assert_eq!(registers, [(srv, 3), (srv, 248), (srv, 249), (srv, 252), (srv, 253), (uav, 248), (uav, 252), (uav, 254)]);
    // A root signature of them serializes.
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: params.len() as u32,
                pParameters: params.as_ptr(),
                ..Default::default()
            },
        },
    };
    let mut blob = None;
    // SAFETY: a description of live parameters.
    unsafe { D3D12SerializeVersionedRootSignature(&desc, &mut blob, None) }.unwrap();
}

/// A console compute program of `layout` reading `used`.
fn native(layout: Vec<RootParam>, used: Vec<UsedResource>) -> NativeProgram {
    NativeProgram { stage: HwStage::Cs, wave64: false, vgprs: 0, layout, used, io: StageIo::None, code: Vec::new() }
}

fn param(root: RootType, slot: u8, user_data: u8, sgprs: u32) -> RootParam {
    RootParam { root, table_offset_dwords: 0, sgprs, base_register: 0, user_data, slot }
}

#[test]
fn interfaces_are_made_from_the_console_layout() {
    let used = UsedResource {
        kind: ResourceType::Srv,
        root: RootType::Descriptor,
        table_offset_dwords: 0,
        lower_bound: 0,
        stride: 0,
        dwords: 4,
        user_data: 3,
        slot: 2,
    };
    let program = native(
        vec![
            param(RootType::Constants, 0, 0, 2),
            param(RootType::Table, 1, 2, 1),
            param(RootType::Descriptor, 2, 3, 2),
            param(RootType::ImmediateSampler, 3, 0, 0),
        ],
        vec![used],
    );
    let f = Interface { group_base: Some(8), strides: true, samplers: vec![([1, 2, 3, 4], true)] };
    let host = without_translation(&f, &program).unwrap();
    let user = |index, slot, root, dword| UserData { index, slot, root, dword };
    assert_eq!(
        host.user_data,
        [
            user(0, 0, RootType::Constants, 0),
            user(1, 0, RootType::Constants, 1),
            user(2, 1, RootType::Table, 0),
            user(8, 0, RootType::Other(USER_RT_GROUP_BASE), 0),
        ]
    );
    assert_eq!(host.root_srvs, [2, SLOT_STRIDES]);
    assert_eq!(host.samplers, [[1, 2, 3, 4]]);
    assert_ne!(host.static_samplers[0].filter & 0x80, 0, "a comparison sampler");
    // The group base on a dword of the layout's, a root descriptor read as nothing.
    let clash = Interface { group_base: Some(1), ..Interface::default() };
    assert!(without_translation(&clash, &program).is_err());
    let unread = native(vec![param(RootType::Descriptor, 2, 3, 2)], Vec::new());
    assert!(without_translation(&Interface::default(), &unread).is_err());
}

/// The parameters of a serialized root signature: (type, register, space,
/// 32-bit values or descriptor ranges).
fn parameters(blob: &[u8]) -> Vec<(i32, u32, u32, u32)> {
    let mut raw = std::ptr::null_mut();
    // SAFETY: the blob of a root signature, read whole; the deserializer
    // holds the description it hands out while it lives.
    unsafe {
        D3D12CreateVersionedRootSignatureDeserializer(
            blob.as_ptr().cast(),
            blob.len(),
            &ID3D12VersionedRootSignatureDeserializer::IID,
            &mut raw,
        )
        .unwrap();
        let d = ID3D12VersionedRootSignatureDeserializer::from_raw(raw);
        let desc = &*d.GetUnconvertedRootSignatureDesc();
        let d1 = &desc.Anonymous.Desc_1_1;
        std::slice::from_raw_parts(d1.pParameters, d1.NumParameters as usize)
            .iter()
            .map(|p| match p.ParameterType {
                D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS => {
                    let c = p.Anonymous.Constants;
                    (p.ParameterType.0, c.ShaderRegister, c.RegisterSpace, c.Num32BitValues)
                }
                D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE => {
                    let t = p.Anonymous.DescriptorTable;
                    let r = *t.pDescriptorRanges;
                    (p.ParameterType.0 * 100 + r.RangeType.0, r.BaseShaderRegister, r.RegisterSpace, t.NumDescriptorRanges)
                }
                _ => {
                    let v = p.Anonymous.Descriptor;
                    (p.ParameterType.0, v.ShaderRegister, v.RegisterSpace, 0)
                }
            })
            .collect()
    }
}

/// The compiled set of this build, the host device with DXR tier 1.1, and
/// the title's pipelines of the set's programs from the book; or why a test
/// is skipped.
fn setting() -> Result<(&'static replace::Set, Vec<super::super::titles::Pipeline>), String> {
    let dir = option_env!("MUD_RT_REPLACE_BUILT").ok_or("the build made no replacement folder")?;
    let set: &'static replace::Set = Box::leak(Box::new(replace::read(std::path::Path::new(dir))));
    if set.census().shaders == 0 {
        return Err(format!("no compiled replacement shaders in {dir}"));
    }
    crate::host::host().ok_or("no host device")?;
    if !super::super::hardware() {
        return Err("the card has no DXR tier 1.1".to_owned());
    }
    let wanted: Vec<(String, &'static str)> = set.replacements().map(|r| (r.hash.clone(), r.stage)).collect();
    let pipelines = super::super::titles::pipelines(&wanted);
    if pipelines.is_empty() {
        // (`MUD_RT_BOOK_TESTS=1` named since the 2026-12-06 evening merge:
        // `titles::pipelines`.)
        return Err(
            "no book of the title's pipelines (MUD_RT_BOOK_TESTS=1 asks for it; MUD_PIPELINE_BOOK=1 runs; MUD_RT_KNOWN_DIR)"
                .to_owned(),
        );
    }
    Ok((set, pipelines))
}

/// With host ray tracing on, every replaced program the book has a pipeline
/// of makes a host pipeline whose bindings were checked, which runs;
/// its root signature is its translation's with our root views after it.
/// Reports the census: made, refused and why.
#[test]
fn replaced_programs_make_host_pipelines() {
    // One whole-book test at a time (2026-12-06 evening: `titles::one_at_a_time`).
    let _book = super::super::titles::one_at_a_time();
    let (set, pipelines) = match setting() {
        Ok(s) => s,
        Err(why) => {
            eprintln!("skipped: {why}");
            return;
        }
    };
    let mut made: BTreeSet<(String, &str)> = BTreeSet::new();
    let mut views: BTreeSet<(String, &str)> = BTreeSet::new();
    let mut refused: BTreeMap<(String, &str), String> = BTreeMap::new();
    for (key, shaders, g) in &pipelines {
        let r = set.get(&key.0, key.1).expect("a program of the set");
        // Off first, from containers of their own: the translation's root signature.
        use_here(None);
        let off_shaders: Vec<_> = shaders.iter().map(|s| crate::pipeline::unshared(s.stage, s.container())).collect();
        let off = crate::pipeline::host::HostPipeline::new(&off_shaders, g.as_deref());
        use_here(Some(set));
        let Some(p) = crate::pipeline::host::HostPipeline::new(shaders, g.as_deref()) else {
            let why = CENSUS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .refused
                .get(key)
                .cloned()
                .unwrap_or_else(|| "no host pipeline (see the log)".to_owned());
            refused.insert(key.clone(), why);
            continue;
        };
        let stage = p.stages.iter().find(|s| s.shader.hash == key.0 && s.shader.stage == key.1).expect("its stage");
        let Some(applied) = &stage.translated().rt else {
            let why = CENSUS.lock().unwrap_or_else(|e| e.into_inner()).refused.get(key).cloned().unwrap_or_default();
            refused.insert(key.clone(), why);
            continue;
        };
        assert!(std::ptr::eq(applied.replacement, r));
        assert_eq!(stage.translated().host.dxil, r.dxil, "the replacement's code");
        let plan = stage.rt.as_ref().expect("a replaced stage's plan");
        assert!(plan.replaced && !p.rt_skips && !super::super::bind::skipped(&p));
        for v in &r.views {
            assert_eq!(plan.structure_user[usize::from(v.k)], Some((v.slot, v.dword)));
            assert!(plan.structures.iter().any(|&(k, _)| k == v.k), "structure view {}", v.k);
        }
        // The translation's root signature, then ours after it; the user data
        // grown by the structure views' dwords alone.
        if let Some(off) = &off {
            let (before, after) = (parameters(&off.root_blob), parameters(&p.root_blob));
            let ours = plan.structures.len()
                + plan.instances.len()
                + [plan.pool, plan.counts, plan.lists, plan.shifts].iter().flatten().count();
            let strides = usize::from(
                applied.replacement.bindings.iter().any(|b| b.kind == 4 && b.lower == u32::from(SLOT_STRIDES))
                    && !off.stages.iter().any(|s| s.translated().host.root_srvs.contains(&SLOT_STRIDES)),
            );
            assert_eq!(after.len(), before.len() + ours + strides, "{key:?}");
            if !applied.without_translation {
                for (a, b) in before.iter().zip(&after) {
                    if a.0 == D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS.0 {
                        assert!(b.0 == a.0 && b.1 == a.1 && b.2 == a.2 && b.3 >= a.3, "{key:?}: {a:?} {b:?}");
                    } else if strides == 0 {
                        assert_eq!(a, b, "{key:?}");
                    }
                }
            }
        }
        made.insert(key.clone());
        if !r.views.is_empty() {
            views.insert(key.clone());
        }
    }
    use_here(None);
    let found: BTreeSet<_> = pipelines.iter().map(|(k, _, _)| k.clone()).collect();
    let programs = set.replacements().filter(|r| !r.views.is_empty()).count();
    eprintln!(
        "host ray tracing census: {} replaced programs, {} with structure views, {} in the book; made {} ({} with \
         structure views), refused {}",
        set.census().shaders,
        programs,
        found.len(),
        made.len(),
        views.len(),
        refused.len()
    );
    for ((hash, stage), why) in &refused {
        eprintln!("  refused {hash}.{stage}: {why}");
    }
    eprintln!("{}", census_text());
    assert_eq!(made.len() + refused.len(), found.len());
    assert!(refused.is_empty(), "{} refused", refused.len());
}

/// With host ray tracing off, nothing of a replaced program differs from
/// its translation: no replacement, no plan, the translation's root
/// signature (its user data, then each root view of its own, nothing of
/// ours) and code, and the shader cache's key as it was.
#[test]
fn nothing_differs_with_host_ray_tracing_off() {
    // One whole-book test at a time (2026-12-06 evening: `titles::one_at_a_time`).
    let _book = super::super::titles::one_at_a_time();
    use_here(None);
    if on() {
        eprintln!("skipped: host ray tracing is on in the test's environment");
        return;
    }
    assert!(replace::key().is_none(), "the shader cache's key is as it was");
    let (_, pipelines) = match setting() {
        Ok(s) => s,
        Err(why) => {
            eprintln!("skipped: {why}");
            return;
        }
    };
    let ours_srv = [248, 249, 250, 251, SLOT_LISTS, SLOT_SHIFTS];
    let ours_uav = [248, 249, 250, 251, SLOT_RT_COUNTS, SLOT_POOL];
    let mut checked = 0;
    for (key, shaders, g) in &pipelines {
        let Some(p) = crate::pipeline::host::HostPipeline::new(shaders, g.as_deref()) else { continue };
        assert!(!p.rt_skips && !super::super::bind::skipped(&p), "{key:?}");
        let mut expected = Vec::new();
        for s in &p.stages {
            let t = s.translated();
            assert!(t.rt.is_none() && s.rt.is_none(), "{key:?}");
            let plain = crate::shader_cache::host_shader(s.shader.container()).expect("it translated before");
            assert_eq!(t.host.dxil, plain.dxil, "{key:?}: the translation's code");
            assert_eq!(t.host.user_data, plain.user_data, "{key:?}");
            assert_eq!((&t.host.root_cbvs, &t.host.root_srvs, &t.host.root_uavs), (&plain.root_cbvs, &plain.root_srvs, &plain.root_uavs));
            if plain.user_data_dwords() > 0 {
                expected.push((D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS.0, 0, 0, plain.user_data_dwords()));
            }
            expected.extend(plain.root_cbvs.iter().map(|&c| (D3D12_ROOT_PARAMETER_TYPE_CBV.0, u32::from(c), 1, 0)));
            let roots: Vec<(bool, u8)> =
                plain.root_srvs.iter().map(|&r| (false, r)).chain(plain.root_uavs.iter().map(|&r| (true, r))).collect();
            for (uav, slot) in roots {
                let own = if uav {
                    slot == mudskipper_shader::emit::SLOT_FAULTS
                } else {
                    slot == SLOT_STRIDES || slot == mudskipper_shader::emit::SLOT_MEMORY
                };
                let kind = if uav { D3D12_ROOT_PARAMETER_TYPE_UAV } else { D3D12_ROOT_PARAMETER_TYPE_SRV };
                expected.push(if own || !crate::pipeline::host::bounded_root_srvs() {
                    (kind.0, u32::from(slot), 1, 0)
                } else {
                    let range = if uav { D3D12_DESCRIPTOR_RANGE_TYPE_UAV } else { D3D12_DESCRIPTOR_RANGE_TYPE_SRV };
                    (D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE.0 * 100 + range.0, u32::from(slot), 1, 1)
                });
            }
        }
        let got = parameters(&p.root_blob);
        assert_eq!(got, expected, "{key:?}: the root signature the translation defines");
        for &(kind, register, space, _) in &got {
            let ours = space == 1
                && ((kind == D3D12_ROOT_PARAMETER_TYPE_SRV.0 && ours_srv.contains(&(register as u8)))
                    || (kind == D3D12_ROOT_PARAMETER_TYPE_UAV.0 && ours_uav.contains(&(register as u8))));
            assert!(!ours || register == u32::from(mudskipper_shader::emit::SLOT_FAULTS), "{key:?}: {kind} {register}");
        }
        checked += 1;
    }
    eprintln!("{checked} pipelines of replaced programs checked with host ray tracing off");
    assert!(checked > 0);
}

/// The group base larp's translation has and ours has not
/// (`MUD_RT_GROUP_BASE`): at the first dword after the layout's, for a
/// compute program told the x number alone in at most 20 dwords; ours from
/// there on one later.
#[test]
fn the_group_base_goes_where_larps_translation_has_it() {
    use mudskipper_shader::native::ComputeIo;
    let program = |rsrc2: u32, layout_end: u8| NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 8,
        layout: vec![RootParam {
            root: RootType::Table,
            table_offset_dwords: 0,
            sgprs: 1,
            base_register: 0,
            user_data: layout_end - 1,
            slot: 1,
        }],
        used: Vec::new(),
        io: StageIo::Cs(ComputeIo { rsrc2, threads: [32, 1, 1] }),
        code: Vec::new(),
    };
    let user_sgprs = |n: u32| n << 1;
    let x_only = 1 << 7 | user_sgprs(12);
    let x = [true, false, false];
    assert_eq!(group_base_at(&program(x_only, 12), x), Some(12));
    assert_eq!(group_base_at(&program(x_only | 1 << 8 | 1 << 9, 12), x), Some(12), "y and z enabled, not read: larp reads what is read");
    assert_eq!(group_base_at(&program(x_only, 12), [true, true, false]), None, "the group id in y read too");
    assert_eq!(group_base_at(&program(user_sgprs(12), 12), [false; 3]), None, "no group id read");
    assert_eq!(group_base_at(&program(1 << 7 | user_sgprs(21), 21), x), None, "a layout past 20 dwords");

    let at = |h: &HostShader| h.user_data.iter().map(|u| (u.index, u.root)).collect::<Vec<_>>();
    let moved = insert_group_base(translation(), Some(5));
    assert_eq!(
        at(&moved),
        vec![
            (0, RootType::Constants),
            (1, RootType::Constants),
            (2, RootType::Table),
            (5, RootType::Other(USER_RT_GROUP_BASE)),
            (6, RootType::Other(mudskipper_shader::emit::USER_MEMORY_BASE)),
        ],
        "the layout's dwords stay; ours from the group base's on move one later"
    );
    assert_eq!(at(&insert_group_base(moved.clone(), Some(5))), at(&moved), "put in once");
    assert_eq!(at(&insert_group_base(translation(), None)), at(&translation()));
}
