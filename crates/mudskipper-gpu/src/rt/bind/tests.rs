use std::path::PathBuf;

use super::*;
use crate::rt::builds::Builder;
use crate::rt::builds::tests::one_triangle;
use crate::rt::contract::{Applied, root_fits, root_parameters};
use crate::rt::replace::{Binding, Replacement, View};
use crate::rt::testing::{Card, readback_at, readback_bytes};

/// A small program of the test's own that reads what a replacement of the
/// title's reads, through the root layout a replaced stage's pipeline gets:
/// two structure views (`t248`, `t249`), the lists and shifts, the instance
/// array of view 0, the counters and the pool; and a structure view picked
/// from the view heap. What it found goes to `u0`.
const PROGRAM: &str = r#"
RaytracingAccelerationStructure scene : register(t248, space1);
RaytracingAccelerationStructure nothing : register(t249, space1);
ByteAddressBuffer lists : register(t252, space1);
ByteAddressBuffer shifts : register(t253, space1);
RWByteAddressBuffer instances : register(u248, space1);
RWByteAddressBuffer counts : register(u252, space1);
RWByteAddressBuffer pool : register(u254, space1);
RWByteAddressBuffer result : register(u0);

uint trace(RaytracingAccelerationStructure s, float2 at) {
    RayQuery<RAY_FLAG_NONE> q;
    RayDesc r;
    r.Origin = float3(at, -1.0);
    r.Direction = float3(0.0, 0.0, 1.0);
    r.TMin = 0.0;
    r.TMax = 100.0;
    q.TraceRayInline(s, RAY_FLAG_NONE, 0xFF, r);
    while (q.Proceed()) {
        if (q.CandidateType() == CANDIDATE_NON_OPAQUE_TRIANGLE) {
            q.CommitNonOpaqueTriangleHit();
        }
    }
    return q.CommittedStatus() == COMMITTED_TRIANGLE_HIT ? 1u : 2u;
}

[numthreads(1, 1, 1)]
void main() {
    result.Store(0, trace(scene, float2(0.25, 0.25)));
    result.Store(4, trace(scene, float2(5.0, 5.0)));
    result.Store(8, trace(nothing, float2(0.25, 0.25)));
    RaytracingAccelerationStructure shown = ResourceDescriptorHeap[0];
    result.Store(12, trace(shown, float2(0.25, 0.25)));
    result.Store(16, lists.Load(4 * 7));
    result.Store(20, shifts.Load(4 * 7));
    uint copy = instances.Load(0);
    result.Store(24, copy);
    uint at = copy == 0xFFFFFFFFu ? 0u : copy;
    result.Store(28, pool.Load(at));
    result.Store(32, pool.Load(at + 8));
    for (uint i = 0; i < 9; i++) {
        result.Store(36 + 4 * i, pool.Load(at + 12 + 4 * i));
    }
    counts.InterlockedAdd(34000, 1);
}
"#;

/// The DirectX shader compiler, found as the build finds it (`DXC`, else
/// the newest Windows Kits one, else `dxc` on the path).
fn dxc() -> PathBuf {
    if let Some(named) = std::env::var_os("DXC").filter(|d| !d.is_empty()) {
        return named.into();
    }
    let kits = std::env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"))
        .join(r"Windows Kits\10\bin");
    let mut found: Vec<PathBuf> = std::fs::read_dir(kits)
        .into_iter()
        .flatten()
        .flatten()
        .map(|version| version.path().join(r"x64\dxc.exe"))
        .filter(|exe| exe.is_file())
        .collect();
    found.sort();
    found.pop().unwrap_or_else(|| "dxc".into())
}

/// [`PROGRAM`] compiled for shader model 6.6, or why not.
fn compiled() -> Result<Vec<u8>, String> {
    let dir = std::env::temp_dir().join(format!("mudskipper-bind-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let (source, out) = (dir.join("trace.hlsl"), dir.join("trace.dxil"));
    std::fs::write(&source, PROGRAM).map_err(|e| e.to_string())?;
    let ran = std::process::Command::new(dxc())
        .args(["-T", "cs_6_6", "-E", "main", "-HV", "2021", "-O3", "-Fo"])
        .arg(&out)
        .arg(&source)
        .output()
        .map_err(|e| format!("the shader compiler did not start: {e}"))?;
    let code = std::fs::read(&out);
    let _ = std::fs::remove_dir_all(&dir);
    if !ran.status.success() {
        return Err(format!("the shader compiler refused the test's program: {}", String::from_utf8_lossy(&ran.stderr)));
    }
    code.map_err(|e| e.to_string())
}

/// A binding of PSV type `kind` at `register` of space 1.
fn binding(kind: u32, register: u32, structure: bool) -> Binding {
    Binding { kind, space: 1, lower: register, upper: register, structure }
}

/// A replacement binding what [`PROGRAM`] reads, its structure views at
/// dwords 8 and 16 of the table in root slot 1.
fn replacement(dxil: Vec<u8>) -> Replacement {
    Replacement {
        hash: "bind-test".to_owned(),
        stage: "compute",
        path: PathBuf::new(),
        dxil,
        bindings: vec![
            binding(4, 248, true),
            binding(4, 249, true),
            binding(4, 252, false),
            binding(4, 253, false),
            binding(7, 248, false),
            binding(7, 252, false),
            binding(7, 254, false),
        ],
        views: vec![View { k: 0, slot: 1, dword: 8, positions: true }, View { k: 1, slot: 1, dword: 16, positions: false }],
        heap: true,
        interface: None,
    }
}

/// A root UAV of the test's own at `u0`.
fn result_param() -> D3D12_ROOT_PARAMETER1 {
    D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV,
        Anonymous: D3D12_ROOT_PARAMETER1_0 { Descriptor: D3D12_ROOT_DESCRIPTOR1 { ShaderRegister: 0, RegisterSpace: 0, Flags: D3D12_ROOT_DESCRIPTOR_FLAGS(0) } },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    }
}

/// The root signature of `params`, picking views from the heap directly.
fn root_signature(device: &ID3D12Device, params: &[D3D12_ROOT_PARAMETER1]) -> ID3D12RootSignature {
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: params.len() as u32,
                pParameters: params.as_ptr(),
                Flags: D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED,
                ..Default::default()
            },
        },
    };
    let mut blob = None;
    // SAFETY: a description of live parameters; the blob's own bytes.
    unsafe {
        D3D12SerializeVersionedRootSignature(&desc, &mut blob, None).unwrap();
        let blob = blob.unwrap();
        let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        device.CreateRootSignature(0, bytes).unwrap()
    }
}

fn words(bytes: &[u8]) -> Vec<u32> {
    bytes.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect()
}

/// On the real card: a top level built as the title's builds are, bound
/// as a replaced stage's bind binds it (its root views from the stage's
/// plan, `root_views`), traces that hit and miss through the same root
/// layout a replaced stage's pipeline gets; a structure view nothing is
/// built for bound to the empty top level (a miss); the slot of a view heap
/// showing the empty top level until the list that built it has run, and
/// the built one after (a hit, picked from the heap); the instance array
/// naming the bottom level's copy of positions in the pool, as written.
#[test]
fn a_replaced_layout_traces_the_built_top_level() {
    let Some(card) = Card::new() else { return };
    let dxil = match compiled() {
        Ok(d) => d,
        Err(why) => {
            eprintln!("{why}: not run");
            return;
        }
    };
    super::super::sparse::POOL_HERE.set(true);
    let Some((_, pool_gpu, _)) = super::super::sparse::positions() else {
        eprintln!("no positions' pool on this card: not run");
        super::super::sparse::POOL_HERE.set(false);
        return;
    };
    let builder = Builder::new(&card.device).expect("the builder is set up");
    let built = one_triangle(&card, &builder);

    // Before the list that built it has run, a heap slot shows the empty
    // top level; after, the built one.
    assert_eq!(builder.shown(built.top).0, builder.empty_gpu(), "not shown before its list ran");
    built.rec.land();
    let (shown, shown_held) = builder.shown(built.top);
    assert!(shown_held.is_some() && shown != builder.empty_gpu(), "shown once its list ran");

    // The stage's plan, from the root parameters a replaced stage gets after
    // the translation's (here the test's own result UAV).
    let r: &'static Replacement = Box::leak(Box::new(replacement(dxil)));
    let applied = Applied { replacement: r, without_translation: false };
    let mut params = vec![result_param()];
    let plan = root_parameters(&applied, D3D12_SHADER_VISIBILITY_ALL, &mut params);
    root_fits(&params).expect("the root signature fits");

    // The shared buffers: lists naming slot 7's raw twin, shifts of zeros,
    // the counters.
    let mut list_words: Vec<u32> = (0..64).collect();
    list_words[7] = (1 << 21) + 7;
    let lists = card.upload(&list_words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>());
    let shifts = card.upload(&[0u8; 256]);
    let counts = card.uav(COUNTS_BYTES);
    let result = card.uav(256);
    // SAFETY: live buffers.
    let gpu = |b: &ID3D12Resource| unsafe { b.GetGPUVirtualAddress() };
    let unknown = 0x1234_5600;
    let view = |slot: u8, dword: u32| match (slot, dword) {
        (1, 8) => built.top,
        (1, 16) => unknown,
        _ => 0,
    };
    let mut held = Vec::new();
    let mut bounds = Vec::new();
    let views = root_views(&plan, [Some(gpu(&lists)), Some(gpu(&shifts)), Some(gpu(&counts)), Some(pool_gpu)], &view, |_, name| {
        let b = builder.bound(name, 0, crate::rt::builds::BindRule::default(), |s| held.push(s));
        bounds.push(b);
        Some(b)
    })
    .expect("the root views");
    assert_eq!(bounds.len(), 2, "one look-up a structure view");
    let (top, empty) = (bounds[0], bounds[1]);
    assert!(top.host && top.gpu == shown && top.array != pool_gpu, "the built top level, with its own instance array");
    assert!(!empty.host && empty.gpu == builder.empty_gpu(), "a view nothing is built for binds the empty top level");
    assert_eq!(held.len(), 1, "the built top level is held");
    assert_eq!(
        views,
        vec![
            (1, false, top.gpu),
            (2, false, empty.gpu),
            (5, true, top.array),
            (3, false, gpu(&lists)),
            (4, false, gpu(&shifts)),
            (6, true, gpu(&counts)),
            (7, true, pool_gpu),
        ]
    );
    let none = root_views(&plan, [None; 4], &view, |_, _| None);
    assert!(none.is_none(), "no answer from the builds: no views");

    // The heap slot the title wrote a structure view to, made a real one.
    let heap: ID3D12DescriptorHeap = {
        let desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: 1,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        };
        // SAFETY: plain heap creation.
        unsafe { card.device.CreateDescriptorHeap(&desc) }.unwrap()
    };
    // SAFETY: a live heap.
    let slot = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    assert!(write_view(shown, slot));
    let mut desc = [0u32; 10];
    (desc[1], desc[4], desc[5]) = (STRUCTURE, built.top as u32, (built.top >> 32) as u32);
    assert_eq!(named(Some(&desc)), Some(built.top));

    // The trace, through a pipeline of that root signature.
    let root = root_signature(&card.device, &params);
    // SAFETY: the code and root signature outlive the creation.
    let pso: ID3D12PipelineState = unsafe {
        card.device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: r.dxil.as_ptr().cast(), BytecodeLength: r.dxil.len() },
            ..Default::default()
        })
    }
    .expect("the test's program has a pipeline");
    // SAFETY: an open list; everything bound lives until the run is waited for.
    assert!(card.run(|l| unsafe {
        l.SetDescriptorHeaps(&[Some(heap.clone())]);
        l.SetComputeRootSignature(&root);
        l.SetPipelineState(&pso);
        l.SetComputeRootUnorderedAccessView(0, gpu(&result));
        for &(param, uav, at) in &views {
            if uav {
                l.SetComputeRootUnorderedAccessView(param, at);
            } else {
                l.SetComputeRootShaderResourceView(param, at);
            }
        }
        l.Dispatch(1, 1, 1);
    }));
    let got = words(&readback_bytes(&card, &result, 72));
    assert_eq!(got[0], 1, "a ray at the triangle hits the bound top level");
    assert_eq!(got[1], 2, "a ray beside it misses");
    assert_eq!(got[2], 2, "the empty top level: a miss");
    assert_eq!(got[3], 1, "the view heap's slot shows the built top level");
    assert_eq!((got[4], got[5]), ((1 << 21) + 7, 0), "the lists and shifts as bound");
    assert_ne!(got[6], crate::rt::passes::NONE, "the instance names the bottom level's copy of positions");
    assert_eq!((got[7], got[8]), (1, 1), "one geometry, one triangle");
    let floats: Vec<f32> = got[9..18].iter().map(|&w| f32::from_bits(w)).collect();
    assert_eq!(floats, [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0], "the triangle's positions");
    let counted = words(&readback_at(&card, &counts, 34000, 4));
    assert_eq!(counted[0], 1, "the counters are written where the replacements write them");

    drop(held);
    drop(shown_held);
    built.end(&builder);
    super::super::sparse::POOL_HERE.set(false);
    eprintln!("bound: a hit and a miss on the built top level, a miss on the empty one, a hit from the view heap; positions read from the pool");
}

/// A program that walks structures with no replacement is skipped and
/// counted; one that does not is not.
#[test]
fn unreplaced_walks_are_skipped_and_counted() {
    let before = skipped_count(Skip::Unreplaced);
    assert!(skips(true, "a walking program"));
    assert!(!skips(false, "another program"));
    assert_eq!(skipped_count(Skip::Unreplaced), before + 1);
    assert!(line().contains("skipped"));
}

/// With `MUD_RT_HOST` unset: host ray tracing is off, a structure view of
/// the title's is made as before (not ours), a view heap has no table
/// lists, and the builds do not answer.
#[test]
fn with_the_switch_unset_nothing_binds() {
    if std::env::var_os("MUD_RT_HOST").is_some() {
        eprintln!("MUD_RT_HOST is set in this environment: not checked");
        return;
    }
    assert!(!crate::rt::host());
    let mut desc = [0u32; 10];
    (desc[1], desc[4]) = (STRUCTURE, 0x1234_5600);
    assert_eq!(structure_view(Some(&desc), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: 0 }), None);
    assert!(builds::empty_gpu().is_none());
    if let Some(heap) = crate::descriptor::host::HostHeap::new(false, 16) {
        assert!(heap.rt_lists_gpu().is_none());
    }
}

/// A slot showing a built structure gets the structure mark in the shifts
/// and every other slot 0 (larp-amd 67fafdb), and the mark is no shift a
/// raw read could take: it is above every bit a byte shift within a view's
/// first 16 bytes uses.
#[test]
fn only_a_built_structure_slot_is_marked() {
    assert_eq!(shift_of(true), 0x80);
    assert_eq!(shift_of(false), 0);
    assert_eq!(crate::rt::contract::SHIFT_STRUCTURE & 0x0f, 0);
}

/// The `wide` build of the replacements (`MUD_RT_REPLACE_WIDE`) reads only
/// view heaps with raw twins from 2^21 (its null slot is the last twin);
/// larp's build reads any (it clamps within 1,000,000 views). A program of
/// another heap is skipped and counted, not run past the heap's end.
#[test]
fn the_wide_build_runs_only_on_heaps_with_raw_twins() {
    assert!(layout_fits(false, 0) && layout_fits(false, WIDE_TWINS), "larp's build: any heap");
    assert!(layout_fits(true, WIDE_TWINS), "the wide build on the heap with raw twins");
    assert!(!layout_fits(true, 0), "the wide build on a heap without raw twins");
    assert!(!layout_fits(true, 1 << 20));
    assert_eq!(Skip::ALL.iter().filter(|s| **s == Skip::Layout).count(), 1);
    assert_eq!(Skip::Layout.name(), "built for another view heap");
}

/// The split tests' switches: `MUD_RT_SKIP_UNTIL_BUILT` skips a stage that
/// traces structure views only while none of them shows a structure the card
/// built; `MUD_RT_DISPATCH_SKIP` reads program names as `MUD_RT_REPLACE_SKIP`
/// does.
#[test]
fn the_split_switches_skip_what_they_say() {
    assert!(unbuilt(true, true, 0), "nothing built to trace: skipped");
    assert!(!unbuilt(true, true, 1), "a built structure bound: run");
    assert!(!unbuilt(true, false, 0), "no structure views of its own: run");
    assert!(!unbuilt(false, true, 0), "off: as before");
    assert_eq!(
        program_names("F22A76FCB967EE59, 3592426e3e9142d8;nope 0123"),
        vec!["f22a76fcb967ee59".to_owned(), "3592426e3e9142d8".to_owned()]
    );
    assert!(program_names("").is_empty());
    for why in [Skip::Unbuilt, Skip::Asked] {
        assert_eq!(Skip::ALL.iter().filter(|s| **s == why).count(), 1);
    }
}

#[test]
fn a_slot_is_looked_at_only_while_something_is_noted_there() {
    // (An index no other test notes; the counts are the run's.)
    let index = LIST_DWORDS - 3;
    assert!(!maybe_noted(index));
    note_slot(index);
    note_slot(index);
    assert!(maybe_noted(index));
    assert!(!forget_slot(index), "another heap's slot is still noted there");
    assert!(forget_slot(index), "the last");
    assert!(!maybe_noted(index));
    assert!(!forget_slot(index), "none left to let go of");
    assert!(maybe_noted(LIST_DWORDS), "past the counts: always looked at");
}

#[test]
fn the_views_to_miss_are_read_by_program() {
    let named = parse_miss_views("a1b20bc47e3c9597:1, 17829AC71AAB4E8D:01;bad:1,e8c962358d862e3f:");
    assert_eq!(named, vec![("a1b20bc47e3c9597".to_owned(), 0b10), ("17829ac71aab4e8d".to_owned(), 0b11)]);
}

/// `MUD_RT_MISS_VIEWS` and `MUD_RT_MISS_VIEWS_B`: each list counts in the
/// phases it is in force alone; both, their views together.
#[test]
fn the_views_to_miss_join_the_lists_in_force() {
    assert_eq!(views_missing(&[(false, 0b100), (false, 0b011)]), 0);
    assert_eq!(views_missing(&[(true, 0b100), (false, 0b011)]), 0b100);
    assert_eq!(views_missing(&[(false, 0b100), (true, 0b011)]), 0b011);
    assert_eq!(views_missing(&[(true, 0b100), (true, 0b011)]), 0b111);
    assert_eq!(views_missing(&[]), 0);
}

/// `MUD_RT_WALKER_ROOTS`: an address with no copy of its page reads zeros,
/// one with a copy of zeros too; only bytes not all zeros are a walk.
#[test]
fn walker_roots_count_copies_and_bytes_not_zero() {
    let mut c = RootCounts::default();
    let reads = vec![(0x10, None), (0x20, Some(vec![0u8; 128])), (0x30, Some(vec![0, 0, 7, 0]))];
    assert_eq!(RootCounts::count(&mut c.named, &reads), vec![0x30]);
    assert_eq!(c.named, [3, 2, 1]);
    assert!(RootCounts::count(&mut c.tops, &[]).is_empty());
    c.dispatches = 1;
    assert_eq!(
        c.text(),
        "1 dispatches; addresses in its constants and views 3 (a copy 2, not zeros 1); top levels' addresses 0 (a copy 0, not zeros 0)"
    );
}
