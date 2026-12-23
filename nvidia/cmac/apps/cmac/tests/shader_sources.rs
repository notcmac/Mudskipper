#[path = "../build_support/shader_sources.rs"]
mod shader_sources;

#[test]
fn missing_replacement_sources_are_an_error() {
    let root = std::env::temp_dir().join(format!(
        "cmac-build-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock after Unix epoch")
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).expect("temporary test directory");
    let missing = root.join("missing-replacement-sources");
    let error = shader_sources::source_files(&missing).unwrap_err();
    let _ = std::fs::remove_dir_all(&root);
    assert!(error.contains("cannot read replacement shader sources"));
    assert!(error.contains(&*missing.to_string_lossy()));
}

#[test]
fn an_error_while_listing_is_an_error() {
    let sources = std::path::Path::new("shaders/replace");
    let entries = vec![
        Ok(sources.join("0123456789abcdef.compute.views")),
        Err(std::io::Error::other("injected read error")),
        Ok(sources.join("fedcba9876543210.pixel.hlsl")),
    ];
    let error = shader_sources::collect_paths(sources, entries.into_iter()).unwrap_err();
    assert!(error.contains("cannot enumerate replacement shader sources"));
    assert!(error.contains("injected read error"));
}

#[test]
fn a_full_listing_keeps_every_path() {
    let sources = std::path::Path::new("shaders/replace");
    let paths = vec![
        sources.join("0123456789abcdef.compute.views"),
        sources.join("fedcba9876543210.pixel.hlsl"),
    ];
    let listed = shader_sources::collect_paths(sources, paths.clone().into_iter().map(Ok)).unwrap();
    assert_eq!(listed, paths);
}

#[test]
fn a_define_is_found_through_quoted_includes_and_nowhere_else() {
    use std::path::{Path, PathBuf};
    let dir = Path::new("shaders/replace");
    let files = [
        (dir.join("counts.hlsli"), "#ifdef CMAC_RT_COUNTS\nRWByteAddressBuffer c : register(u252, space1);\n#endif\n"),
        (dir.join("outer.hlsli"), "  #include \"counts.hlsli\"\n"),
        (dir.join("loop.hlsli"), "#include \"loop.hlsli\"\n"),
        (dir.join("plain.hlsli"), "float f;\n"),
    ];
    let reads: std::cell::RefCell<Vec<PathBuf>> = std::cell::RefCell::default();
    let mut read = |path: &Path| {
        reads.borrow_mut().push(path.to_owned());
        files.iter().find(|(p, _)| p == path).map(|(_, text)| (*text).to_owned())
    };
    let needle = "CMAC_RT_COUNTS";
    assert!(shader_sources::mentions("#ifdef CMAC_RT_COUNTS\n#endif\n", dir, needle, &mut read));
    assert!(shader_sources::mentions("#include \"counts.hlsli\"\nvoid main() {}\n", dir, needle, &mut read));
    // Two levels down.
    assert!(shader_sources::mentions("#include \"outer.hlsli\"\n", dir, needle, &mut read));
    // An include of itself is read once, and a file that does not read holds nothing.
    reads.borrow_mut().clear();
    assert!(!shader_sources::mentions(
        "#include \"loop.hlsli\"\n#include \"missing.hlsli\"\n#include \"plain.hlsli\"\n",
        dir,
        needle,
        &mut read
    ));
    assert_eq!(*reads.borrow(), vec![dir.join("loop.hlsli"), dir.join("missing.hlsli"), dir.join("plain.hlsli")]);
    // A system include (<...>) is not one of ours.
    assert!(!shader_sources::mentions("#include <counts.hlsli>\n", dir, needle, &mut read));
}

const SHADOWS: [(&str, &str, &str); 3] = [
    (
        "1250dc0656b3c091",
        include_str!("../../../shaders/replace/1250dc0656b3c091.compute.hlsl"),
        include_str!("shadow_queries/1250dc0656b3c091.txt"),
    ),
    (
        "fb515ca95d694c18",
        include_str!("../../../shaders/replace/fb515ca95d694c18.compute.hlsl"),
        include_str!("shadow_queries/fb515ca95d694c18.txt"),
    ),
    (
        "ffd9788ba9fec033",
        include_str!("../../../shaders/replace/ffd9788ba9fec033.compute.hlsl"),
        include_str!("shadow_queries/ffd9788ba9fec033.txt"),
    ),
];

fn normalized(source: &str) -> String {
    source
        .lines()
        .flat_map(|line| line.split("//").next().unwrap().split_whitespace())
        .collect::<Vec<_>>()
        .join(" ")
}

// Fixtures are from the inline walks at b20145818, in comp_main order. Use the first N with an
// identical siteN_commits signature + body, then prefix near/far from scene0/scene1.
// The first section records helper, typed payload and BLAKE3 of the normalized candidate
// from its opening parenthesis through the closing brace, excluding the function name.
fn check_walk(hash: &str, helpers: &str, row: &str) {
    let [name, params, digest]: [&str; 3] = row.split('|').collect::<Vec<_>>().try_into().unwrap();
    let (scene, candidate) = name.split_once('_').unwrap();
    let candidate = format!("site{candidate}_commits");
    let body = helpers.split_once(&format!("bool {candidate}")).unwrap().1;
    // These predicates have one final return after all nested branches.
    let end = body.find(" return ").unwrap();
    let body = &body[..end + body[end..].find(" }").unwrap() + 2];
    assert_eq!(
        blake3::hash(body.as_bytes()).to_hex().as_str(),
        digest,
        "{hash} {candidate}"
    );

    let (flags, trace) = match scene {
        "near" => (
            "",
            "scene0, RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH | RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES, 0xE5u",
        ),
        "far" => ("uint flags, ", "scene1, flags, 0xA0u"),
        _ => panic!("unknown scene {scene}"),
    };
    let args = params
        .split(", ")
        .map(|p| p.split_once(' ').unwrap().1)
        .collect::<Vec<_>>()
        .join(", ");
    let expected = format!(
        r#"
[noinline]
bool trace_{name}(float ox, float oy, float oz, float tmin, float dx, float dy, float dz, float tmax,
    out float t, out float u, out float v, out bool front, out uint count,
    out uint contribution, out uint geometry, out uint primitive,
    {flags}{params})
{{
    RayDesc rq_ray = {{ float3(ox, oy, oz), tmin, float3(dx, dy, dz), tmax }};
    t = u = v = 0.0f;
    front = false;
    count = contribution = geometry = primitive = 0u;
    RayQuery<RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH | RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES> rq;
    rq.TraceRayInline({trace}, rq_ray);
    while (rq.Proceed())
    {{
        if (!(65535u > count))
        {{
            rq.Abort();
            break;
        }}
        count = count + 1u;
        if ((rq.CandidateType() == CANDIDATE_NON_OPAQUE_TRIANGLE) && {candidate}(rq.CandidateTriangleRayT(),
            rq.CandidateInstanceID(), rq.CandidateInstanceContributionToHitGroupIndex(), rq.CandidateGeometryIndex(), {args}, _68))
        {{
            rq.CommitNonOpaqueTriangleHit();
            break;
        }}
    }}
    if (rq.CommittedStatus() == COMMITTED_TRIANGLE_HIT)
    {{
        t = rq.CommittedRayT();
        float2 bary = rq.CommittedTriangleBarycentrics();
        u = bary.x;
        v = bary.y;
        front = rq.CommittedTriangleFrontFace();
        contribution = rq.CommittedInstanceContributionToHitGroupIndex();
        geometry = rq.CommittedGeometryIndex();
        primitive = rq.CommittedPrimitiveIndex();
        return true;
    }}
    return false;
}}
"#
    );
    assert!(
        helpers.contains(&normalized(&expected)),
        "{hash} trace_{name} walk changed"
    );
}

#[test]
fn shadow_queries_preserve_inline_walks_and_site_arguments() {
    for (hash, source, fixture) in SHADOWS {
        let source = normalized(source);
        let (helpers, main) = source.split_once("void comp_main()").unwrap();
        let fixture = fixture.replace("\r\n", "\n");
        let (walks, rows) = fixture.split_once("\n\n").unwrap();
        assert_eq!(helpers.matches("[noinline]").count(), walks.lines().count());
        assert_eq!(
            source.matches(".TraceRayInline(").count(),
            walks.lines().count()
        );
        for walk in walks.lines() {
            check_walk(hash, helpers, walk);
        }

        // Per site: helper, origin, direction, unclamped minimum, payload (far flags first),
        // then the original hit/miss register assignments including the continuation values.
        let sites = main.split("float3 rq_origin = ").skip(1);
        assert_eq!(sites.clone().count(), 36);
        assert_eq!(rows.lines().count(), 36);
        assert_eq!(main.matches("trace_").count(), 36);
        for (i, (site, row)) in sites.zip(rows.lines()).enumerate() {
            let [name, origin, direction, min, args, outputs]: [&str; 6] =
                row.split('|').collect::<Vec<_>>().try_into().unwrap();
            let expected = format!(
                r#"
{origin};
float3 rq_direction = {direction};
float rq_tmin = max({min}, 0.0f);
float rq_tmax = asfloat(1166016512u);
bool rq_hit = false;
float rq_t = 0.0f;
float2 rq_bary = 0.0f.xx;
bool rq_front = false;
uint rq_count = 0u;
if ((rq_tmin < rq_tmax) && !isnan({min}) && !any(isnan(rq_origin)) && !any(isnan(rq_direction)))
{{
    uint contribution, geometry, primitive;
    rq_hit = trace_{name}(rq_origin.x, rq_origin.y, rq_origin.z, rq_tmin,
        rq_direction.x, rq_direction.y, rq_direction.z, rq_tmax,
        rq_t, rq_bary.x, rq_bary.y, rq_front, rq_count, contribution, geometry, primitive,
        {args});
    if (rq_hit)
    {{
        rt_contribution = contribution;
        rt_geometry = geometry;
        rt_primitive = primitive;
    }}
}}
{outputs}
"#
            );
            let expected = normalized(&expected);
            assert_eq!(
                site.get(..expected.len()),
                Some(expected.as_str()),
                "{hash} site {i}"
            );
        }
    }
}

// 2026-12-22. The light volume seen from under water (926c46bab3b86bd6): a group stores to every
// cell it covers, the range rounded the same way from both sides of a boundary, not to its
// chosen lane's one cell (vodka (skuza-oss/vodka, GPL-3.0-or-later) 599d6c4, there adapted from
// larp-more-better #90).
#[test]
fn the_submerged_volume_stores_to_every_cell_of_a_group() {
    let source = normalized(include_str!("../../../shaders/replace/926c46bab3b86bd6.compute.hlsl"));
    for part in [
        "precise float2 begin = saturate(float2(gid.xy) * groupUV) * c1d0 + 0.5f; \
         precise float2 end = saturate(float2(gid.xy + 1u) * groupUV) * c1d0 + 0.5f; \
         k.cellBegin = uint2(floor(begin)); k.cellEnd = uint2(floor(end));",
        "for (uint y = K.cellBegin.y; y < K.cellEnd.y; ++y) { \
         for (uint x = K.cellBegin.x; x < K.cellEnd.x; ++x) { \
         for (int z = lo; z <= top; ++z) { \
         v120[uint3(x, y, uint(z))] = float4(aS, 0.0f); v140[uint3(x, y, uint(z))] = float4(aT, 0.0f); } } }",
    ] {
        assert!(source.contains(part), "{part}");
    }
}

// (LarpCity #6234 e180dc90c's third test, `shadow_replacements_keep_wave32_on_both_host_profiles`, is left out:
// it reads a list of replacements and heap-limit folders LarpCity's build script makes and this tree's does not.
// The build compiles the three replacements with dxc and fails on an error, which covers what it checked first;
// 2026-12-12, round 8.)

// 2026-12-22 (one engine for both makers). The AMD builds' sources (`build.rs`
// `amd_inlined_copy`): every `[noinline]` left out, nothing else changed, line for line; and the
// build wrote them, for both heap sizes, beside the builds with the calls.
#[test]
fn amd_builds_compile_the_shadow_queries_without_out_of_line_calls() {
    for (hash, source, fixture) in SHADOWS {
        let walks = fixture.replace("\r\n", "\n").split_once("\n\n").unwrap().0.lines().count();
        let (text, n) = shader_sources::inlined(source);
        assert_eq!(n, walks, "{hash}");
        assert_eq!(text.matches(shader_sources::NOINLINE).count(), 0, "{hash}");
        assert_eq!(text.lines().count(), source.lines().count(), "{hash}");
        for (a, b) in text.lines().zip(source.lines()) {
            if !b.contains(shader_sources::NOINLINE) {
                assert_eq!(a, b, "{hash}");
            }
        }
        assert_eq!(text.matches(".TraceRayInline(").count(), source.matches(".TraceRayInline(").count());
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace");
        let name = format!("{hash}.compute.dxil");
        for heap in ["", "heap-2097152"] {
            let with_calls = std::fs::read(out.join(heap).join(&name)).unwrap();
            let amd = std::fs::read(out.join(shader_sources::AMD_INLINED_DIR).join(heap).join(&name)).unwrap();
            assert!(amd.starts_with(b"DXBC"), "{hash} {heap}");
            assert_ne!(amd, with_calls, "{hash} {heap}");
        }
    }
    // A source without the attribute is its own copy (no AMD build).
    assert_eq!(shader_sources::inlined("void main() {}\n"), ("void main() {}\n".to_owned(), 0));
}
