//! 2026-12-22. The six replacements that read our copy of the hit triangle's positions, rewritten to
//! ask the NVIDIA driver for them (`shaders/replace/rt_native_triangles.hlsli`; the idea and the
//! protocol are LARP More Better's, v0.8.1, commit 82a3657, GPL-3.0-or-later). Their sources stay as
//! they are: the second form is made from the first at build time, so a change to one of them is in
//! both. Only the few lines about the copy change; anything else about it is an error.

/// The replacements with a native form (`cmac-gpu` `shader_replace` has the same list).
pub(crate) const PROGRAMS: [&str; 6] = [
    "08e50a381bf0a55d.compute",
    "0fa0a1fcb90a8d21.compute",
    "381ef16494cc782d.compute",
    "41d9434155880e8a.compute",
    "6d7fe7745ab9c6d8.compute",
    "8e5d070d8d4793ea.compute",
];

/// A query's triangle: `rq<digits>_tri`.
fn is_triangle(name: &str) -> bool {
    name.strip_prefix("rq")
        .and_then(|rest| rest.strip_suffix("_tri"))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// A read of the copy, `<triangle> + 12u + 4u`: the triangle and the dword.
fn place(args: &str) -> Option<(&str, u32)> {
    let mut terms = args.split(" + ");
    let name = terms.next().filter(|name| is_triangle(name))?;
    let mut bytes = 0u32;
    let mut any = false;
    for term in terms {
        bytes += term.strip_suffix('u')?.parse::<u32>().ok()?;
        any = true;
    }
    (any && bytes % 4 == 0 && bytes < 36).then_some((name, bytes / 4))
}

/// The line that opens a block of the AMD register step (`6d7fe7745ab9c6d8`, 2026-12-25).
const AMD_REGS_IFDEF: &str = "#ifdef CMAC_AMD_REGS_6D7F";

/// Where [`rewrite`] is about an [`AMD_REGS_IFDEF`] block: outside one, in its left-out part, or in
/// its `#else` part (kept).
#[derive(Clone, Copy)]
enum AmdRegs {
    Outside,
    Skipped,
    Kept,
}

/// `source` with the driver's triangles in place of the copy's; why not, with the line.
pub(crate) fn rewrite(source: &str) -> Result<String, String> {
    let mut out = String::with_capacity(source.len());
    let mut in_lookup = false;
    // 2026-12-25. The AMD register step's blocks (`#ifdef CMAC_AMD_REGS_6D7F`, an AMD build only)
    // are left out of the native form, which is NVIDIA's; their `#else` parts stay, as the native
    // form had them before. Blank lines in their place keep the line numbers.
    let mut amd_regs = AmdRegs::Outside;
    let (mut pools, mut lookups, mut triangles, mut asks, mut tests, mut reads) = (0, 0, 0, 0, 0, 0);
    for (n, line) in source.lines().enumerate() {
        let bad = |what: &str| format!("line {}: {what}: {}", n + 1, line.trim());
        let directive = line.trim();
        let (next, skip) = match (amd_regs, directive) {
            (AmdRegs::Outside, AMD_REGS_IFDEF) => (AmdRegs::Skipped, true),
            (AmdRegs::Skipped, "#else") => (AmdRegs::Kept, true),
            (AmdRegs::Skipped | AmdRegs::Kept, "#endif") => (AmdRegs::Outside, true),
            (AmdRegs::Skipped, _) => (AmdRegs::Skipped, true),
            (state, _) => (state, false),
        };
        amd_regs = next;
        if skip {
            out.push('\n');
            continue;
        }
        if in_lookup {
            in_lookup = line != "}";
            out.push('\n');
            continue;
        }
        let (code, comment) = line.split_at(line.find("//").unwrap_or(line.len()));
        if code.starts_with("RWByteAddressBuffer rt_pool ") {
            pools += 1;
            out.push_str("#include \"rt_native_triangles.hlsli\"\n");
            continue;
        }
        if code.starts_with("RWByteAddressBuffer rt_instances") || code.starts_with("#define RT_NONE ") {
            out.push('\n');
            continue;
        }
        if code.starts_with("uint rt_triangle(") {
            lookups += 1;
            in_lookup = true;
            out.push('\n');
            continue;
        }
        let bare = code.trim();
        let indent = &code[..code.len() - code.trim_start().len()];
        let mut code = code.to_owned();
        if let Some(name) = bare.strip_prefix("uint ").and_then(|rest| rest.strip_suffix(" = RT_NONE;"))
            && is_triangle(name)
        {
            triangles += 1;
            code = format!("{indent}NativeTriangle {name} = native_none();");
        } else if let Some((name, rest)) = bare.split_once(" = rt_triangle(")
            && is_triangle(name)
            && rest.starts_with("rt_instances")
            && rest.ends_with(".Load(4u * rq.CommittedInstanceIndex()), rq.CommittedGeometryIndex(), rq.CommittedPrimitiveIndex());")
        {
            asks += 1;
            code = format!("{indent}{name} = native_committed(rq.RayFlags());");
        }
        while let Some(at) = code.find("_tri != RT_NONE") {
            tests += 1;
            code.replace_range(at..at + "_tri != RT_NONE".len(), "_tri.hit");
        }
        while let Some(at) = code.find("rt_pool.Load") {
            let rest = &code[at + "rt_pool.Load".len()..];
            let (three, args) = match (rest.strip_prefix('('), rest.strip_prefix("3(")) {
                (Some(args), _) => (false, args),
                (_, Some(args)) => (true, args),
                _ => return Err(bad("a read of the copy of another kind")),
            };
            let end = args.find(')').ok_or_else(|| bad("a read of the copy that does not end"))?;
            let (name, dword) = place(&args[..end]).ok_or_else(|| bad("a read of the copy at a place not known"))?;
            let with = if !three {
                format!("{name}.v{dword}")
            } else if dword <= 6 {
                format!("uint3({name}.v{dword}, {name}.v{}, {name}.v{})", dword + 1, dword + 2)
            } else {
                return Err(bad("a read past the triangle"));
            };
            let len = code.len() - args.len() + end + 1 - at;
            reads += 1;
            code.replace_range(at..at + len, &with);
        }
        if ["rt_pool", "rt_instances", "rt_triangle", "RT_NONE"].iter().any(|word| code.contains(word)) {
            return Err(bad("the copy used in a way not known"));
        }
        out.push_str(&code);
        out.push_str(comment);
        out.push('\n');
    }
    if in_lookup || pools != 1 || lookups != 1 || triangles == 0 || asks < triangles || tests < triangles || reads == 0 {
        return Err(format!(
            "not the shape known: {pools} pools, {lookups} look-ups, {triangles} triangles, {asks} asked for, {tests} tests, \
             {reads} reads"
        ));
    }
    Ok(out)
}
