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

// 2026-12-23. The LDS-trimmed AMD builds (`build.rs`, `shader_sources::AMD_LDS_TRIM`): each source
// reads and writes its groupshared array only through its `LDS<array>(i)` macro, and every index
// it can take lies in the dwords the trimmed array keeps. The proof is read from the source: each
// index is evaluated, through the `uint _n = ...;` lines that define it, for every lane value of
// `_113` (the lane's index in the group), the one value the indices depend on.
#[test]
fn lds_trimmed_builds_keep_every_index_the_sources_touch() {
    let sources = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    for (name, array, full, keep, first) in shader_sources::AMD_LDS_TRIM {
        let text = std::fs::read_to_string(sources.join(format!("{name}.hlsl"))).unwrap();
        let mac = format!("LDS{array}(");
        // The two declarations and the two macros, and no other use of the array.
        assert!(text.contains(&format!("#ifdef {}", shader_sources::LDS_TRIM_DEFINE)), "{name}");
        assert!(text.contains(&format!("groupshared uint {array}s[{keep}];")), "{name}");
        assert!(text.contains(&format!("#define LDS{array}(i) {array}s[(i) - {first}u]")), "{name}");
        assert!(text.contains(&format!("groupshared uint {array}[{full}];")), "{name}");
        assert!(text.contains(&format!("#define LDS{array}(i) {array}[i]")), "{name}");
        let bare = text.match_indices(array).filter(|(at, _)| {
            let before = text[..*at].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            let after = text[at + array.len()..].chars().next().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            !before && !after
        });
        assert_eq!(bare.count(), 2, "{name}: {array} outside its declaration and macro");
        // Every index, for every lane.
        let defs = definitions(&text);
        let mut args = 0;
        for (at, _) in text.match_indices(&mac).filter(|(at, _)| !text[..*at].ends_with("#define ")) {
            let arg = balanced(&text[at + mac.len()..]);
            args += 1;
            for lane in 0..1024u32 {
                let i = eval(arg, &defs, lane, 0);
                assert!((first..first + keep).contains(&i), "{name}: {mac}{arg}) = {i} for _113 = {lane}");
            }
        }
        assert!(args > 0, "{name}");
    }
}

/// The text up to the `)` that closes the one already opened.
fn balanced(text: &str) -> &str {
    let mut depth = 0;
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' if depth == 0 => return &text[..i],
            ')' => depth -= 1,
            _ => {}
        }
    }
    panic!("unclosed: {}", &text[..text.len().min(80)]);
}

/// Each `uint _n = <expression>;` of the source, by name; a name defined twice is left out (it
/// cannot be followed, so an index through it fails the test).
fn definitions(text: &str) -> std::collections::HashMap<&str, Option<&str>> {
    let mut defs = std::collections::HashMap::new();
    for line in text.lines() {
        let Some(rest) = line.trim_start().strip_prefix("uint _") else { continue };
        let Some((name, expr)) = rest.split_once(" = ") else { continue };
        let Some(expr) = expr.strip_suffix(';') else { continue };
        let name = &line.trim_start()[5..6 + name.len()];
        defs.entry(name).and_modify(|d| *d = None).or_insert(Some(expr));
    }
    defs
}

/// `expr` (unsigned literals, `_n` names, `+ - * / % << >> & |`, parentheses) with `_113` as
/// `lane`, the names through their [`definitions`]; anything else fails the test.
fn eval(expr: &str, defs: &std::collections::HashMap<&str, Option<&str>>, lane: u32, depth: u32) -> u32 {
    assert!(depth < 64, "too deep: {expr}");
    let tokens = tokens(expr);
    let mut at = 0;
    let v = binary(&tokens, &mut at, 0, defs, lane, depth);
    assert_eq!(at, tokens.len(), "not all read: {expr}");
    v
}

fn tokens(expr: &str) -> Vec<String> {
    let mut out = Vec::new();
    let b = expr.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i] as char;
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_alphanumeric() || c == '_' {
            let s = i;
            while i < b.len() && ((b[i] as char).is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push(expr[s..i].to_owned());
        } else if expr[i..].starts_with("<<") || expr[i..].starts_with(">>") {
            out.push(expr[i..i + 2].to_owned());
            i += 2;
        } else {
            assert!("+-*/%&|()".contains(c), "unsupported {c:?} in {expr}");
            out.push(c.to_string());
            i += 1;
        }
    }
    out
}

/// Precedence climbing over C's levels: `* / %`, `+ -`, `<< >>`, `&`, `|`.
fn binary(
    t: &[String],
    at: &mut usize,
    min: u8,
    defs: &std::collections::HashMap<&str, Option<&str>>,
    lane: u32,
    depth: u32,
) -> u32 {
    let level = |op: &str| match op {
        "|" => Some(1),
        "&" => Some(2),
        "<<" | ">>" => Some(3),
        "+" | "-" => Some(4),
        "*" | "/" | "%" => Some(5),
        _ => None,
    };
    let mut lhs = primary(t, at, defs, lane, depth);
    while let Some(op) = t.get(*at).map(String::as_str) {
        let Some(p) = level(op).filter(|p| *p >= min) else { break };
        *at += 1;
        let rhs = binary(t, at, p + 1, defs, lane, depth);
        lhs = match op {
            "|" => lhs | rhs,
            "&" => lhs & rhs,
            "<<" => lhs.wrapping_shl(rhs),
            ">>" => lhs.wrapping_shr(rhs),
            "+" => lhs.wrapping_add(rhs),
            "-" => lhs.wrapping_sub(rhs),
            "*" => lhs.wrapping_mul(rhs),
            "/" => lhs / rhs,
            _ => lhs % rhs,
        };
    }
    lhs
}

fn primary(
    t: &[String],
    at: &mut usize,
    defs: &std::collections::HashMap<&str, Option<&str>>,
    lane: u32,
    depth: u32,
) -> u32 {
    let tok = t.get(*at).unwrap_or_else(|| panic!("ends early: {t:?}")).clone();
    *at += 1;
    if tok == "(" {
        let v = binary(t, at, 0, defs, lane, depth);
        assert_eq!(t.get(*at).map(String::as_str), Some(")"), "{t:?}");
        *at += 1;
        return v;
    }
    if let Some(digits) = tok.strip_suffix('u').filter(|d| d.bytes().all(|b| b.is_ascii_digit())) {
        return digits.parse().unwrap();
    }
    if tok == "_113" {
        return lane;
    }
    match defs.get(tok.as_str()) {
        Some(Some(expr)) => eval(expr, defs, lane, depth + 1),
        Some(None) => panic!("{tok} is defined more than once"),
        None => panic!("{tok} has no `uint {tok} = ...;` (or is not an index this test follows)"),
    }
}

// 2026-12-23. The build wrote the trimmed builds, both heaps, other bytes than the packed ones.
#[test]
fn the_build_writes_the_lds_trimmed_builds_beside_the_packed_ones() {
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace");
    for (name, ..) in shader_sources::AMD_LDS_TRIM {
        for heap in ["", "heap-2097152"] {
            let packed = std::fs::read(out.join("shadow-atlas-packed").join(heap).join(format!("{name}.dxil"))).unwrap();
            let trim = std::fs::read(out.join(shader_sources::AMD_LDS_DIR).join(heap).join(format!("{name}.dxil"))).unwrap();
            assert!(trim.starts_with(b"DXBC"), "{name} {heap}");
            assert_ne!(trim, packed, "{name} {heap}");
        }
    }
}

// 2026-12-25. The build wrote 6d7f's register-step builds (`shader_sources::AMD_REGS_6D7F_DIR`),
// both heaps, other bytes than the program's own; the source has the step only behind its define.
#[test]
fn the_build_writes_6d7f_s_register_step_builds_beside_its_own() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let name = shader_sources::AMD_REGS_6D7F;
    let text = std::fs::read_to_string(root.join("shaders/replace").join(format!("{name}.hlsl"))).unwrap();
    assert!(text.contains(&format!("#ifdef {}", shader_sources::AMD_REGS_6D7F_DEFINE)));
    let out = root.join("target/shader-replace");
    for heap in ["", "heap-2097152"] {
        let own = std::fs::read(out.join(heap).join(format!("{name}.dxil"))).unwrap();
        let regs = std::fs::read(out.join(shader_sources::AMD_REGS_6D7F_DIR).join(heap).join(format!("{name}.dxil"))).unwrap();
        assert!(regs.starts_with(b"DXBC"), "{heap}");
        assert_ne!(regs, own, "{heap}");
    }
}

// 2026-12-26 (speed plan sc-gpu-21). The build wrote 6d7f's heap-merge builds
// (`shader_sources::AMD_HEAP_6D7F_DIR`), both heaps, other bytes than the program's own and than
// its register-step build; the source has the merge only behind its define, each region with its
// old lines as the `#else` part.
#[test]
fn the_build_writes_6d7f_s_heap_merge_builds_beside_its_own() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let name = shader_sources::AMD_REGS_6D7F;
    let text = std::fs::read_to_string(root.join("shaders/replace").join(format!("{name}.hlsl"))).unwrap();
    let opens = format!("#ifdef {}", shader_sources::AMD_HEAP_6D7F_DEFINE);
    assert_eq!(text.lines().filter(|l| *l == opens).count(), 21);
    let out = root.join("target/shader-replace");
    for heap in ["", "heap-2097152"] {
        let own = std::fs::read(out.join(heap).join(format!("{name}.dxil"))).unwrap();
        let regs = std::fs::read(out.join(shader_sources::AMD_REGS_6D7F_DIR).join(heap).join(format!("{name}.dxil"))).unwrap();
        let merged = std::fs::read(out.join(shader_sources::AMD_HEAP_6D7F_DIR).join(heap).join(format!("{name}.dxil"))).unwrap();
        assert!(merged.starts_with(b"DXBC"), "{heap}");
        assert_ne!(merged, own, "{heap}");
        assert_ne!(merged, regs, "{heap}");
    }
}

// 2026-12-26 (speed plan p09-g1-a). The build wrote 2809's AMD ray-bin builds
// (`shader_sources::AMD_RAYBIN_DIR`) for both heaps, and the folder's own set has no 2809 at all:
// its source is not in `shaders/replace`, so every card without `CMAC_AMD_RAYBIN_SCAN` runs the
// translation as before.
// (2026-12-27, onewave-4: and 9d1d's light one-wave builds beside them, likewise.)
#[test]
fn the_build_writes_2809_s_ray_bin_builds_outside_the_own_set() {
    for name in [shader_sources::AMD_RAYBIN, shader_sources::AMD_RAYBIN_9D1D] {
        ray_bin_builds_outside_the_own_set(name);
    }
}

fn ray_bin_builds_outside_the_own_set(name: &str) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert!(!root.join("shaders/replace").join(format!("{name}.hlsl")).exists());
    assert!(root.join("shaders").join(shader_sources::AMD_RAYBIN_DIR).join(format!("{name}.hlsl")).is_file());
    let out = root.join("target/shader-replace");
    let mut builds = Vec::new();
    for heap in ["", "heap-2097152"] {
        assert!(!out.join(heap).join(format!("{name}.dxil")).exists(), "{heap}");
        let build = std::fs::read(out.join(shader_sources::AMD_RAYBIN_DIR).join(heap).join(format!("{name}.dxil"))).unwrap();
        assert!(build.starts_with(b"DXBC"), "{heap}");
        builds.push(build);
    }
    assert_ne!(builds[0], builds[1]);
}

// 2026-12-26 (speed plan p05-s3). The build wrote 39f0's AMD hand builds
// (`shader_sources::AMD_39F0_DIR`) for both heaps, and the folder's own set has no 39f0 at all:
// its source is not in `shaders/replace`, so every card without `CMAC_AMD_39F0_HAND` runs the
// translation as before.
#[test]
fn the_build_writes_39f0_s_builds_outside_the_own_set() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let name = shader_sources::AMD_39F0;
    assert!(!root.join("shaders/replace").join(format!("{name}.hlsl")).exists());
    assert!(root.join("shaders").join(shader_sources::AMD_39F0_DIR).join(format!("{name}.hlsl")).is_file());
    let out = root.join("target/shader-replace");
    let mut builds = Vec::new();
    for heap in ["", "heap-2097152"] {
        assert!(!out.join(heap).join(format!("{name}.dxil")).exists(), "{heap}");
        let build = std::fs::read(out.join(shader_sources::AMD_39F0_DIR).join(heap).join(format!("{name}.dxil"))).unwrap();
        assert!(build.starts_with(b"DXBC"), "{heap}");
        builds.push(build);
    }
    assert_ne!(builds[0], builds[1]);
}

// 2026-12-27 (p05-s3 bit 29 fix). The cell search reads its three start words by role (bx, by, bz:
// x, y, z), so each attempt must store them by role. The retry route stored them in the translation's
// text order (z, x, y): on the card one rec0 word differed by bit 29 in 1 of 60 twin compares. Both
// attempts are checked here: all three operands (scale, position, offset) of the mad behind each
// step_w slot, so a store with the right position but another axis's scale or offset also fails.
fn start_word_axes(place: &str, function: &str, out: &str) -> Vec<[String; 3]> {
    let start = place.find(function).expect("function in p05s3_place.hlsli");
    let body = &place[start..];
    let body = &body[..body.find("\n}").expect("function end")];
    let mut mads = std::collections::HashMap::new();
    for line in body.lines().map(str::trim) {
        let Some(rest) = line.strip_prefix("precise float ") else { continue };
        let Some((name, expr)) = rest.split_once(" = mad(") else { continue };
        let args: Vec<&str> = expr.trim_end_matches(");").split(',').map(str::trim).collect();
        assert_eq!(args.len(), 3, "{line}");
        mads.insert(name.to_string(), [args[0].to_string(), args[1].to_string(), args[2].to_string()]);
    }
    (0..3)
        .map(|slot| {
            let store = format!("{out}.step_w{slot} = asuint(");
            let line = body.lines().map(str::trim).find(|l| l.starts_with(&store)).expect("step_w store");
            let word = line[store.len()..].trim_end_matches(");");
            mads.get(word).cloned().unwrap_or_else(|| panic!("{word} is not a mad in {function}"))
        })
        .collect()
}

#[test]
fn both_39f0_attempts_store_the_cell_search_start_by_role() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let place = std::fs::read_to_string(root.join("shaders").join(shader_sources::AMD_39F0_DIR).join("p05s3_place.hlsli"))
        .unwrap();
    let want = |slots: [[&str; 3]; 3]| slots.map(|s| s.map(String::from)).to_vec();
    assert_eq!(
        start_word_axes(&place, "First PlaceFirst(", "a"),
        want([["sScale", "posX", "sOffX"], ["sScale", "posY", "sOffY"], ["sScaleZ", "posZ", "sOffZ"]])
    );
    assert_eq!(
        start_word_axes(&place, "Retry PlaceRetry(", "m"),
        want([["a.a42", "px", "a.a43"], ["a.a42", "py", "a.a45"], ["a.a47", "pz", "a.a48"]])
    );
}

// 2026-12-28 (translator plan phase 3). The hand programs' folder: programs and sidecars by name,
// a sidecar without its source and a misnamed file refused, includes and notes left alone, and an
// output whose source is gone found stale.
#[test]
fn hand_sources_take_programs_and_sidecars_by_name() {
    let names: Vec<String> = [
        "0873f80dd84a3c5c.compute.hlsl",
        "0873f80dd84a3c5c.compute.views",
        "1111111111111111.pixel.hlsl",
        "1111111111111111.pixel.interface",
        "2222222222222222.mesh.views",
        "common.hlsli",
        "README.md",
        ".gitkeep",
        "XYZ.compute.hlsl",
    ]
    .map(str::to_owned)
    .to_vec();
    let got = shader_sources::hand_sources_of(&names);
    assert_eq!(
        got.programs,
        [("0873f80dd84a3c5c.compute".to_owned(), "cs_6_6"), ("1111111111111111.pixel".to_owned(), "ps_6_6")]
    );
    assert_eq!(got.sidecars, ["0873f80dd84a3c5c.compute.views", "1111111111111111.pixel.interface"]);
    assert_eq!(got.bad.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["2222222222222222.mesh.views", "XYZ.compute.hlsl"]);
    assert_eq!(shader_sources::hand_profile("0873f80dd84a3c5c.vertex"), Some("vs_6_6"));
    assert_eq!(shader_sources::hand_profile("0873F80DD84A3C5C.vertex"), None);
    // An empty or missing folder: nothing.
    assert_eq!(shader_sources::hand_sources_of(&[]), shader_sources::HandSources::default());
    let dir = std::env::temp_dir().join(format!("cmac-hand-sources-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(shader_sources::hand_sources(&dir), shader_sources::HandSources::default());
    std::fs::create_dir_all(dir.join("heap-2097152")).unwrap();
    std::fs::write(dir.join("0873f80dd84a3c5c.compute.dxil"), b"x").unwrap();
    std::fs::write(dir.join("9999999999999999.compute.dxil"), b"x").unwrap();
    assert_eq!(shader_sources::hand_stale(&dir, &got.outputs), ["9999999999999999.compute.dxil"]);
    let _ = std::fs::remove_dir_all(&dir);
}

// The repository's own folder builds: its names are all right (it may hold no program at all).
#[test]
fn the_repository_s_hand_folder_reads_clean() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders").join(shader_sources::AMD_HAND_DIR);
    assert!(dir.is_dir(), "shaders/amd-hand is kept (README.md)");
    assert!(shader_sources::hand_sources(&dir).bad.is_empty());
}
