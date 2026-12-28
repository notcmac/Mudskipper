use std::path::{Path, PathBuf};

/// Lists replacement sources, returning an error instead of silently treating
/// a missing or unreadable source directory as an empty replacement set.
pub(crate) fn source_files(sources: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(sources).map_err(|e| {
        format!(
            "{}: cannot read replacement shader sources: {e}",
            sources.display()
        )
    })?;
    collect_paths(sources, entries.map(|entry| entry.map(|e| e.path())))
}

/// Collects the listed paths, failing on the first entry the directory
/// could not be read past, so a listing cut short is not taken for a
/// smaller replacement set.
pub(crate) fn collect_paths(
    sources: &Path,
    entries: impl Iterator<Item = std::io::Result<PathBuf>>,
) -> Result<Vec<PathBuf>, String> {
    entries.collect::<std::io::Result<Vec<_>>>().map_err(|e| {
        format!(
            "{}: cannot enumerate replacement shader sources: {e}",
            sources.display()
        )
    })
}

/// Whether `source` (the text of a file in `dir`), or a file it includes by
/// a quoted name (`#include "view_heap_layout.hlsli"`, looked for beside the
/// file that includes it, as dxc does) and the files those include, holds
/// `needle`. `read` gives a file's text; one it cannot read is taken as not
/// holding it (dxc then fails on the include itself). Each file is read once.
pub(crate) fn mentions(
    source: &str,
    dir: &Path,
    needle: &str,
    read: &mut dyn FnMut(&Path) -> Option<String>,
) -> bool {
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut pending: Vec<(String, PathBuf)> = vec![(source.to_owned(), dir.to_owned())];
    while let Some((text, at)) = pending.pop() {
        if text.contains(needle) {
            return true;
        }
        for line in text.lines() {
            let Some(rest) = line.trim_start().strip_prefix("#include") else {
                continue;
            };
            let Some(name) = rest.trim().strip_prefix('"').and_then(|r| r.split('"').next()) else {
                continue;
            };
            let path = at.join(name);
            if seen.contains(&path) {
                continue;
            }
            seen.push(path.clone());
            if let Some(included) = read(&path) {
                let parent = path.parent().map_or_else(|| at.clone(), Path::to_path_buf);
                pending.push((included, parent));
            }
        }
    }
    false
}

/// The attribute that keeps a function out of line in the DXIL.
pub(crate) const NOINLINE: &str = "[noinline]";

/// The folder (under `target/shader-replace`) of the AMD builds of the
/// replacements whose source has [`NOINLINE`]: each compiled from [`inlined`]
/// (with its own `heap-2097152/`), read only on an AMD card (`cmac-gpu`
/// `shader_replace`, `CMAC_AMD_INLINED`).
pub(crate) const AMD_INLINED_DIR: &str = "amd-inlined";

/// The folder (under `target/shader-replace`) of the AMD builds of the five
/// local shadow traces with their dead groupshared dwords left out (2026-12-23,
/// `CMAC_LDS_TRIM`), with its own `heap-2097152/`: read only on an AMD card, in
/// place of their `shadow-atlas-packed/` builds (`cmac-gpu` `shader_replace`,
/// `CMAC_AMD_LDS_TRIM`). The define implies `CMAC_SHADOW_ATLAS_PACKED`.
pub(crate) const AMD_LDS_DIR: &str = "amd-lds";

/// The define of the LDS-trimmed builds ([`AMD_LDS_DIR`]).
pub(crate) const LDS_TRIM_DEFINE: &str = "CMAC_LDS_TRIM";

/// The replacements built into [`AMD_LDS_DIR`], with the groupshared array each
/// trims: (name, array, the console's dwords, the dwords kept, the first index
/// kept). Each source reads and writes the array only through `LDS<array>(i)`,
/// which is `<array>s[(i) - first]` with [`LDS_TRIM_DEFINE`] and `<array>[i]`
/// without; a test proves every index from the source (2026-12-23).
pub(crate) const AMD_LDS_TRIM: [(&str, &str, u32, u32, u32); 5] = [
    ("002e93a6cc2aa355.compute", "_79", 640, 32, 512),
    ("07c93bfb77fecebb.compute", "_79", 1155, 132, 1024),
    ("0e64f14fae060d04.compute", "_91", 640, 32, 512),
    ("96ccb14ef981fd85.compute", "_92", 640, 32, 512),
    ("dbdbf36298727135.compute", "_77", 640, 32, 512),
];

/// The folder (under `target/shader-replace`) of the AMD register-lean builds
/// (2026-12-25, the cut plan's X8 / P11-K10, [`LEAN_DEFINE`]): read only on an
/// AMD card, for the programs `CMAC_AMD_LEAN_REPLACE` names, in place of the
/// program's own build (`cmac-gpu` `shader_replace`). Every other output stays
/// byte for byte what it was.
pub(crate) const AMD_LEAN_DIR: &str = "amd-lean";

/// The define of the register-lean builds ([`AMD_LEAN_DIR`]).
pub(crate) const LEAN_DEFINE: &str = "CMAC_AMD_LEAN";

/// The replacements built into [`AMD_LEAN_DIR`]. Each has the same operations in
/// the same order as its own build, only the loop that walks the local lights
/// runs over the wave's lights (the console's walk), so the light's record sits
/// in scalar registers: 6f225b641c5b0708 210 -> 192 VGPRs, 3 -> 4 waves a SIMD
/// (RGA gfx1100). Its own build has no other form (no wide heap, `-Od`, atlas).
pub(crate) const AMD_LEAN: [&str; 1] = ["6f225b641c5b0708.compute"];
/// The folder (under `target/shader-replace`) of the AMD register-step build of
/// `6d7fe7745ab9c6d8` (2026-12-25, cut plan X8 / L-K9: `CMAC_AMD_REGS_6D7F`),
/// with its own `heap-2097152/`: read only on an AMD card with the switch on,
/// in place of the program's own build (`cmac-gpu` `shader_replace`). The source
/// gives two sites' shared hit fields their miss values after the query, not
/// before it: the same values, 123 -> 113 VGPRs on gfx1100.
pub(crate) const AMD_REGS_6D7F_DIR: &str = "amd-regs-6d7f";

/// The define of that build ([`AMD_REGS_6D7F_DIR`]).
pub(crate) const AMD_REGS_6D7F_DEFINE: &str = "CMAC_AMD_REGS_6D7F";

/// The replacement built into [`AMD_REGS_6D7F_DIR`].
pub(crate) const AMD_REGS_6D7F: &str = "6d7fe7745ab9c6d8.compute";

/// The folder (under `target/shader-replace`) of the AMD heap-merge build of
/// `6d7fe7745ab9c6d8` (2026-12-26, speed plan sc-gpu-21: `CMAC_AMD_6D7F_HEAP_MERGE`),
/// with its own `heap-2097152/`: read only on an AMD card with the switch on, in
/// place of the program's own build (`cmac-gpu` `shader_replace`). The source reads
/// each view a lane indexes by its own heap index in one waterfall (one loop over
/// the wave's first pending index) where AMD's compiler made one for each read:
/// the same reads and values, 101 -> 21 waterfall loops on gfx1100 (123 VGPRs both).
/// Independent of [`AMD_REGS_6D7F_DIR`]: built without that define.
pub(crate) const AMD_HEAP_6D7F_DIR: &str = "amd-heap-6d7f";

/// The define of that build ([`AMD_HEAP_6D7F_DIR`]).
pub(crate) const AMD_HEAP_6D7F_DEFINE: &str = "CMAC_AMD_6D7F_HEAP_MERGE";

/// `text` with every [`NOINLINE`] left out (a comment in its place, so the
/// lines stay where they were), and how many there were. Ported from
/// Mudskipper's AMD engine (`crates/mudskipper-gpu/build.rs`, `inlined`),
/// 2026-12-22. LarpCity #6234 keeps the shadow queries' walks as `[noinline]`
/// functions with `out` arguments, so the DXIL keeps them as calls that pass
/// pointers. NVIDIA's compiler takes that; AMD's does not ("Unknown pointer
/// operation encountered during ParseAddress") and the driver removes the
/// device (0x887A0020) as it makes the pipeline. Without the attribute dxc
/// inlines them: the same results, a larger program.
pub(crate) fn inlined(text: &str) -> (String, usize) {
    let n = text.matches(NOINLINE).count();
    if n == 0 {
        return (text.to_owned(), 0);
    }
    (
        text.replace(NOINLINE, "/* noinline attribute left out: AMD's compiler takes no out-of-line calls (build.rs) */"),
        n,
    )
}

/// The folder of the AMD-only ray-bin replacement (2026-12-26, speed plan p09-g1-a:
/// `CMAC_AMD_RAYBIN_SCAN`): its source in `shaders/amd-raybin/` (not `shaders/replace/`, so the
/// folder's own set never has it), built for both heaps into `target/shader-replace/amd-raybin/`
/// and its `heap-2097152/`, read only on an AMD card with the switch on (`cmac-gpu`
/// `shader_replace`). 2809db6c31de483d (CS_GenerateRayBinOffsets) with its 8 types' counts loaded
/// at once, one atomic and the list stores over 256 threads: the same values at the same indices.
pub(crate) const AMD_RAYBIN_DIR: &str = "amd-raybin";

/// The program built into [`AMD_RAYBIN_DIR`].
pub(crate) const AMD_RAYBIN: &str = "2809db6c31de483d.compute";

/// 2026-12-27 (the next plan's onewave-4, `CMAC_AMD_RAYBIN_9D1D` under `CMAC_AMD_RAYBIN_SCAN`): the
/// second program built into [`AMD_RAYBIN_DIR`], 9d1d228b02e56a96 (the second
/// CS_GenerateRayBinOffsets) in the light one-wave form: the same values at the same indices.
pub(crate) const AMD_RAYBIN_9D1D: &str = "9d1d228b02e56a96.compute";

/// The folder of the AMD-only hand program for 39f0e9aeb156a61c (2026-12-26, speed plan p05-s3:
/// `CMAC_AMD_39F0_HAND`): its source and its includes in `shaders/amd-39f0/` (not
/// `shaders/replace/`, so the folder's own set never has it), built for both heaps into
/// `target/shader-replace/amd-39f0/` and its `heap-2097152/`, read only on an AMD card with the
/// switch on (`cmac-gpu` `shader_replace`). The big ray program, hand-written to keep every float,
/// DXIL and wave operation of its translation in the same data order, with the occupancy tests
/// folded into one, the lane-clear loop as three stores and views made at their use.
pub(crate) const AMD_39F0_DIR: &str = "amd-39f0";

/// The program built into [`AMD_39F0_DIR`].
pub(crate) const AMD_39F0: &str = "39f0e9aeb156a61c.compute";

/// The folder of the composite's AMD fused build (2026-12-28, the to-do list's X16:
/// `CMAC_AMD_COMPOSITE_FMA`): [`AMD_FMA_7C64`]'s own two builds (both heaps), copied after dxc with
/// dxc's precise mark taken off their FMads and off nothing else (`build_support/fmad_unmark.rs`),
/// into `target/shader-replace/amd-fma-7c64/` and its `heap-2097152/`, never into the folder
/// itself; read only on an AMD card with the switch on (`cmac-gpu` `shader_replace`).
pub(crate) const AMD_FMA_7C64_DIR: &str = "amd-fma-7c64";

/// The program built into [`AMD_FMA_7C64_DIR`]: the final picture's full-screen composite.
pub(crate) const AMD_FMA_7C64: &str = "7c649c422f6208e4.pixel";

/// The folder of the AMD-only hand programs (2026-12-28, translator plan phase 3: `CMAC_AMD_HAND`):
/// sources `shaders/amd-hand/<16 hex>.<compute|pixel|vertex|mesh>.hlsl`, optional `.views` and
/// `.interface` sidecars of the same name (the `shaders/replace` formats), `.hlsli` parts; built for
/// both heaps into `target/shader-replace/amd-hand/` and its `heap-2097152/` with the sidecars beside
/// each build, read only on an AMD card with the switch (`cmac-gpu` `shader_replace`).
pub(crate) const AMD_HAND_DIR: &str = "amd-hand";

/// What `shaders/amd-hand/` holds, for the build ([`hand_sources`]).
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct HandSources {
    /// Each program's stem (`<hash>.<stage>`) and dxc's profile, sorted.
    pub(crate) programs: Vec<(String, &'static str)>,
    /// The sidecars' names (`<hash>.<stage>.views` / `.interface`), each with its program, sorted.
    pub(crate) sidecars: Vec<String>,
    /// Every name the build writes in each output folder (the builds and the sidecars), sorted.
    pub(crate) outputs: Vec<String>,
    /// Files the build refuses: (name, why). Other files (`.hlsli`, `.h`, `README.md`, `.gitkeep`)
    /// are left alone.
    pub(crate) bad: Vec<(String, String)>,
}

/// dxc's profile of a hand program's stem `<16 lower-case hex>.<stage>`; `None` for any other.
pub(crate) fn hand_profile(stem: &str) -> Option<&'static str> {
    let (hash, stage) = stem.split_once('.')?;
    if hash.len() != 16 || !hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    [("compute", "cs_6_6"), ("pixel", "ps_6_6"), ("vertex", "vs_6_6"), ("mesh", "ms_6_6")]
        .into_iter()
        .find(|(s, _)| *s == stage)
        .map(|(_, p)| p)
}

/// [`HandSources`] of the file names `names` (pure).
pub(crate) fn hand_sources_of(names: &[String]) -> HandSources {
    let mut out = HandSources::default();
    for name in names {
        let Some((stem, kind)) = name.rsplit_once('.') else { continue };
        if !matches!(kind, "hlsl" | "views" | "interface") {
            continue;
        }
        let Some(profile) = hand_profile(stem) else {
            out.bad.push((name.clone(), format!("not named <16 lower-case hex digits>.<compute|pixel|vertex|mesh>.{kind}")));
            continue;
        };
        if kind == "hlsl" {
            out.programs.push((stem.to_owned(), profile));
            out.outputs.push(format!("{stem}.dxil"));
        } else if names.iter().any(|n| *n == format!("{stem}.hlsl")) {
            out.sidecars.push(name.clone());
            out.outputs.push(name.clone());
        } else {
            out.bad.push((name.clone(), format!("a sidecar with no {stem}.hlsl beside it")));
        }
    }
    out.programs.sort();
    out.sidecars.sort();
    out.outputs.sort();
    out
}

/// [`hand_sources_of`] of folder `dir`'s files (none for a folder that is missing).
pub(crate) fn hand_sources(dir: &Path) -> HandSources {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .collect();
    names.sort();
    hand_sources_of(&names)
}

/// The files in output folder `dir` the build no longer writes (`outputs`): a build or a sidecar
/// whose source is gone (and a `.dxil.part` left over). Never the `heap-2097152/` folder.
pub(crate) fn hand_stale(dir: &Path, outputs: &[String]) -> Vec<String> {
    let mut stale: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .filter(|n| !outputs.contains(n))
        .collect();
    stale.sort();
    stale
}
