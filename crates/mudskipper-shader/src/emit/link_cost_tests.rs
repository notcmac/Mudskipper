//! A measurement, not a check (ignored; `cargo test -p mudskipper-shader link_cost --
//! --ignored --nocapture`): whether the host's driver drops a mesh program's outputs that
//! the pixel program does not read when it links the pipeline. Synthetic programs from
//! HLSL (the Windows SDK's `dxc.exe`, or `MUD_DXC`): a mesh program writing one float4
//! attribute, or eight, and a pixel program reading the first, or all eight; each pair is
//! timed on the hardware device over many mesh groups. If the unread outputs are dropped,
//! eight written and one read take what one written and one read take. (2026-12-10,
//! docs/render-cost-plan.md's mesh output question.)
//!
//! And which wave size the host's driver gives programs that do not ask for one
//! (`wave_sizes_the_driver_picks`). RX 7900 XTX, 2026-12-10: compute groups of 32
//! threads waves of 32, of 64 and more waves of 64; a mesh program of 128 threads and
//! a pixel program waves of 64.

use super::HostShader;
use super::host::{DRAW_MS, DRAW_REPEAT, Draw, Host};
use crate::native::HwStage;

const MESH: &str = r#"
struct V {
    float4 pos : SV_Position;
    float4 a0 : TEXCOORD0;
#if EXTRA
    float4 a1 : TEXCOORD1; float4 a2 : TEXCOORD2; float4 a3 : TEXCOORD3;
    float4 a4 : TEXCOORD4; float4 a5 : TEXCOORD5; float4 a6 : TEXCOORD6; float4 a7 : TEXCOORD7;
#endif
};
[outputtopology("triangle")]
[numthreads(128, 1, 1)]
void main(uint t : SV_GroupThreadID, uint g : SV_GroupID, out vertices V verts[128], out indices uint3 tris[42]) {
    SetMeshOutputCounts(128, 42);
    float f = (float)(t + g * 128u);
    V v;
    float x = frac(f * 0.01371) * 1.9 - 0.95;
    float y = frac(f * 0.00713 + g * 0.137) * 1.9 - 0.95;
    uint c = t % 3u;
    v.pos = float4(x + (c == 1u ? 0.02 : 0.0), y + (c == 2u ? 0.02 : 0.0), 0.5, 1.0);
    v.a0 = float4(f, f + 1, f + 2, f + 3);
#if EXTRA
    v.a1 = v.a0 * 2; v.a2 = v.a0 * 3; v.a3 = v.a0 * 4; v.a4 = v.a0 * 5;
    v.a5 = v.a0 * 6; v.a6 = v.a0 * 7; v.a7 = v.a0 * 8;
#endif
    verts[t] = v;
    if (t < 42u) tris[t] = uint3(3u * t, 3u * t + 1u, 3u * t + 2u);
}
"#;

const PIXEL: &str = r#"
struct V {
    float4 pos : SV_Position;
    float4 a0 : TEXCOORD0;
#if ALL
    float4 a1 : TEXCOORD1; float4 a2 : TEXCOORD2; float4 a3 : TEXCOORD3;
    float4 a4 : TEXCOORD4; float4 a5 : TEXCOORD5; float4 a6 : TEXCOORD6; float4 a7 : TEXCOORD7;
#endif
};
float4 main(V i) : SV_Target {
#if ALL
    return i.a0 + i.a1 + i.a2 + i.a3 + i.a4 + i.a5 + i.a6 + i.a7;
#else
    return i.a0;
#endif
}
"#;

/// `source` compiled by `dxc` for `target` with `define`, as a host shader of `stage`.
fn compile(source: &str, target: &str, define: &str, stage: HwStage) -> Option<HostShader> {
    let dxc = std::env::var_os("MUD_DXC").map(std::path::PathBuf::from).or_else(|| {
        let kits = std::path::PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
        let mut found: Vec<_> = std::fs::read_dir(kits)
            .ok()?
            .filter_map(Result::ok)
            .map(|e| e.path().join(r"x64\dxc.exe"))
            .filter(|p| p.exists())
            .collect();
        found.sort();
        found.pop()
    })?;
    let dir = std::env::temp_dir().join(format!("mud-link-cost-{}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    let name = format!("{target}-{}", define.replace('=', "_"));
    let (src, out) = (dir.join(format!("{name}.hlsl")), dir.join(format!("{name}.cso")));
    std::fs::write(&src, source).ok()?;
    let ok = std::process::Command::new(dxc)
        .args(["-T", target, "-E", "main", "-D", define, "-Fo"])
        .arg(&out)
        .arg(&src)
        .status()
        .ok()?
        .success();
    let dxil = ok.then(|| std::fs::read(&out).ok()).flatten()?;
    Some(HostShader {
        stage,
        dxil,
        user_data: Vec::new(),
        samplers: Vec::new(),
        static_samplers: Vec::new(),
        root_cbvs: Vec::new(),
        root_srvs: Vec::new(),
        root_uavs: Vec::new(),
        root_indexed_views: Vec::new(),
    })
}

#[test]
#[ignore = "measurement: cargo test -p mudskipper-shader link_cost -- --ignored --nocapture"]
fn unread_mesh_outputs_cost_what_the_driver_makes_of_them() {
    let (Some(ms1), Some(ms8), Some(ps1), Some(ps8)) = (
        compile(MESH, "ms_6_5", "EXTRA=0", HwStage::Ms),
        compile(MESH, "ms_6_5", "EXTRA=1", HwStage::Ms),
        compile(PIXEL, "ps_6_5", "ALL=0", HwStage::Ps),
        compile(PIXEL, "ps_6_5", "ALL=1", HwStage::Ps),
    ) else {
        eprintln!("no dxc.exe; not run");
        return;
    };
    let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(host) = Host::new(false) else {
        eprintln!("no SM 6.6 hardware device; not run");
        return;
    };
    let pairs = [
        ("1 written, 1 read", &ms1, &ps1),
        ("8 written, 1 read", &ms8, &ps1),
        ("8 written, 8 read", &ms8, &ps8),
    ];
    let groups = 8192;
    let repeat = 20;
    for round in 0..3 {
        for &(what, ms, ps) in &pairs {
            let (root, pso) = host.mesh_pipeline(ms, ps).unwrap_or_else(|e| panic!("{what}: {e}"));
            DRAW_REPEAT.set(Some(repeat));
            let draw = Draw {
                roots: Vec::new(),
                textures: &[],
                samplers: &[],
                vertices: &[],
                stride: 0,
                size: (256, 256),
                mesh_groups: groups,
            };
            let r = host.draw(&root, &pso, &draw);
            DRAW_REPEAT.set(None);
            r.unwrap_or_else(|e| panic!("{what}: {e}"));
            let ms = DRAW_MS.get();
            let vertices = f64::from(groups) * 128.0 * f64::from(repeat);
            eprintln!("round {round}: {what}: {ms:.3} ms for {vertices:.0} vertices, {:.3} ns a vertex", ms * 1e6 / vertices);
        }
    }
}

const LANES_CS: &str = r#"
RWByteAddressBuffer o : register(u0, space1);
#if SIZE
[WaveSize(SIZE)]
#endif
[numthreads(GROUP, 1, 1)]
void main(uint t : SV_DispatchThreadID) {
    o.Store(t * 4, WaveGetLaneCount());
}
"#;

const LANES_MS: &str = r#"
struct V { float4 pos : SV_Position; nointerpolation float lanes : TEXCOORD0; };
[outputtopology("triangle")]
[numthreads(128, 1, 1)]
void main(uint t : SV_GroupThreadID, out vertices V verts[128], out indices uint3 tris[42]) {
    SetMeshOutputCounts(128, 42);
    uint c = t % 3u;
    V v;
    v.pos = float4(c == 1u ? 3.0 : -1.0, c == 2u ? 3.0 : -1.0, 0.5, 1.0);
    v.lanes = (float)WaveGetLaneCount();
    verts[t] = v;
    if (t < 42u) tris[t] = uint3(3u * t, 3u * t + 1u, 3u * t + 2u);
}
"#;

const LANES_PS: &str = r#"
float4 main(float4 pos : SV_Position, nointerpolation float lanes : TEXCOORD0) : SV_Target {
    return float4(lanes, (float)WaveGetLaneCount(), 0, 1);
}
"#;

/// Which wave size the host's driver gives a compute program of each group
/// size when the program does not say ([`super::lower`] declares one only for
/// programs whose lanes talk to each other), and a mesh and pixel program's.
#[test]
#[ignore = "measurement: cargo test -p mudskipper-shader wave_sizes -- --ignored --nocapture"]
fn wave_sizes_the_driver_picks() {
    let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(host) = Host::new(false) else {
        eprintln!("no SM 6.6 hardware device; not run");
        return;
    };
    for group in [32u32, 64, 128, 256] {
        for size in [0u32, 32, 64] {
            let define = format!("GROUP={group}");
            let source = LANES_CS.replace("#if SIZE", if size == 0 { "#if 0" } else { "#if 1" }).replace("(SIZE)", &format!("({size})"));
            let Some(mut cs) = compile(&source, "cs_6_6", &define, HwStage::Cs) else {
                eprintln!("no dxc.exe (or it refused {define}); not run");
                return;
            };
            cs.root_uavs = vec![0];
            let (root, pso) = host.compute_pipeline(&cs).unwrap_or_else(|e| panic!("{define}: {e}"));
            let d = super::host::Dispatch { roots: vec![(1, super::host::Root::Uav(group * 4))], views: &[], samplers: &[], groups: [4, 1, 1] };
            let out = host.dispatch(&root, &pso, &d).unwrap_or_else(|e| panic!("{define}: {e}"));
            let lanes: std::collections::BTreeSet<u32> = out.last().map(|o| o.iter().copied().collect()).unwrap_or_default();
            eprintln!("compute, {group} threads a group, WaveSize {}: waves of {lanes:?}", if size == 0 { "not given".to_owned() } else { size.to_string() });
        }
    }
    let (Some(ms), Some(ps)) = (compile(LANES_MS, "ms_6_5", "X=0", HwStage::Ms), compile(LANES_PS, "ps_6_5", "X=0", HwStage::Ps)) else {
        return;
    };
    let (root, pso) = host.mesh_pipeline(&ms, &ps).unwrap_or_else(|e| panic!("mesh: {e}"));
    let draw = Draw { roots: Vec::new(), textures: &[], samplers: &[], vertices: &[], stride: 0, size: (64, 64), mesh_groups: 1 };
    let texels = host.draw(&root, &pso, &draw).unwrap_or_else(|e| panic!("mesh: {e}"));
    let mesh: std::collections::BTreeSet<u32> = texels.iter().map(|t| t[0] as u32).collect();
    let pixel: std::collections::BTreeSet<u32> = texels.iter().map(|t| t[1] as u32).collect();
    eprintln!("mesh program, 128 threads: waves of {mesh:?}; pixel program: waves of {pixel:?}");
}
