//! The runtime files cmac loads from beside `cmac.exe`, and where a build takes them from
//! (`build.rs` `runtime_files`; its own tests in `tests/runtimes.rs`).

/// A runtime file cmac loads from beside `cmac.exe`, and where a build takes
/// it from.
pub(crate) struct Runtime {
    /// Its path beside the program, with `/`.
    pub(crate) name: &'static str,
    /// The archive it comes in.
    pub(crate) url: &'static str,
    /// Its path in that archive.
    pub(crate) entry: &'static str,
    /// Its SHA-256, lowercase hex.
    pub(crate) sha256: &'static str,
}

/// Microsoft's Agility SDK package 1.620.2 on nuget.org (`Microsoft.Direct3D.D3D12`).
pub(crate) const AGILITY_NUPKG: &str =
    "https://api.nuget.org/v3-flatcontainer/microsoft.direct3d.d3d12/1.620.2/microsoft.direct3d.d3d12.1.620.2.nupkg";

/// 2026-12-20. Microsoft's Agility SDK runtime (`D3D12\D3D12Core.dll`, which
/// `src/agility.rs` asks for at the version it exports, 620) and SDL3
/// (`SDL3.dll`, `cmac-hle` `gameinput/sdl.rs`). The launcher packs both with
/// `cmac.exe` from `target/release` (`apps/mudskipper/build.rs` `cmac_pack`),
/// and packs none of cmac's files where one is missing. They were only ever
/// copied there by hand (`nvidia/cmac-port-notes.md`), so a fresh checkout's
/// release build had `cmac.exe` alone and its launcher was built without
/// cmac: NVIDIA cards played Mudskipper's engine. The same releases and
/// hashes as the launcher's Ready Check components (vodka 0.7.7's catalogue).
pub(crate) const RUNTIMES: [Runtime; 2] = [
    Runtime {
        name: "D3D12/D3D12Core.dll",
        url: AGILITY_NUPKG,
        entry: "build/native/bin/x64/D3D12Core.dll",
        sha256: "70a6d47d335b4a15180544c01a35b84474522a369dc582d85fe057313a3aeaa0",
    },
    Runtime {
        name: "SDL3.dll",
        url: "https://github.com/libsdl-org/SDL/releases/download/release-3.4.20/SDL3-3.4.20-win32-x64.zip",
        entry: "SDL3.dll",
        sha256: "66844f10251cc1c10619ed5d8e4e3224f564900ee6d69ba87d63de782addae40",
    },
];

/// 2026-12-27 (np-narrow). The Agility SDK's debug layer of the same package
/// (`D3D12\d3d12SDKLayers.dll`): without it beside `D3D12Core.dll`,
/// `D3D12GetDebugInterface` fails (0x887A002D) and `CMAC_D3D12_DEBUG` gets
/// no layer (nor without `DXGIDebug.dll`, which only Windows' optional feature "Graphics
/// Tools" installs: np-r3fix, 2026-12-27). Placed only for a test build (`CMAC_RUNTIME_DEBUG_LAYER=1`) and
/// packed only with `MUD_CMAC_PACK_DEBUG_LAYER=1`: releases carry it not. Its
/// hash was taken once from the package whose `D3D12Core.dll` matches the
/// pinned hash above (2026-12-27).
pub(crate) const DEBUG_LAYER: Runtime = Runtime {
    name: "D3D12/d3d12SDKLayers.dll",
    url: AGILITY_NUPKG,
    entry: "build/native/bin/x64/d3d12SDKLayers.dll",
    sha256: "3140822f550003d322b0a0681e0c40af7364c561296a1d7eeb96b3258c9cd32d",
};

/// Whether the build's `CMAC_RUNTIME_DEBUG_LAYER` value asks for [`DEBUG_LAYER`]: `1`, `on`,
/// `true` or `yes` (trimmed, any case); unset or anything else, no.
pub(crate) fn debug_layer_asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
}

/// The files a release build places beside `cmac.exe`, each with whether one it cannot get
/// stops the build: [`RUNTIMES`] (they do), then [`DEBUG_LAYER`] where asked (it never does).
pub(crate) fn placed(debug_layer: bool) -> Vec<(&'static Runtime, bool)> {
    let mut out: Vec<(&'static Runtime, bool)> = RUNTIMES.iter().map(|r| (r, true)).collect();
    if debug_layer {
        out.push((&DEBUG_LAYER, false));
    }
    out
}

/// Whether a file's SHA-256 as read (`None`: it could not be read) is `runtime`'s pin (trimmed,
/// any case). The build checks [`DEBUG_LAYER`] by it wherever it came from (`CMAC_RUNTIME_DIR`,
/// or already beside `cmac.exe`), not only a download: a layer of another SDK version beside the
/// pinned `D3D12Core.dll` fails the debug interface or validates against the wrong version
/// (np-narrow review, 2026-12-27).
pub(crate) fn sha256_matches(runtime: &Runtime, got: Option<&str>) -> bool {
    got.is_some_and(|h| h.trim().eq_ignore_ascii_case(runtime.sha256))
}
