// cmac's files from its release folder that `build.rs` `cmac_pack` packs (included there and in
// `launcher/cmac/pack.rs`'s tests; 2026-12-27, np-narrow).

/// The files the pack needs, by their path beside `cmac.exe`: without one of them no cmac file is
/// packed (a release build stops).
const CMAC_NEEDED: [&str; 3] = ["cmac.exe", "SDL3.dll", "D3D12/D3D12Core.dll"];

/// The Agility SDK's debug layer, which cmac's build places only with
/// `CMAC_RUNTIME_DEBUG_LAYER=1`: packed only for a test build that asks
/// (`MUD_CMAC_PACK_DEBUG_LAYER=1`) and has it, and never needed, so a stale
/// one left in the release folder stays out of a release.
const CMAC_DEBUG_LAYER: &str = "D3D12/d3d12SDKLayers.dll";

/// Whether the build's `MUD_CMAC_PACK_DEBUG_LAYER` value asks for [`CMAC_DEBUG_LAYER`]: `1`, `on`,
/// `true` or `yes` (trimmed, any case).
fn cmac_pack_debug_layer_asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
}

/// The release folder's files the pack carries: [`CMAC_NEEDED`], then the debug layer where asked
/// and there.
fn cmac_release_files(debug_layer_asked: bool, debug_layer_there: bool) -> Vec<&'static str> {
    let mut files = CMAC_NEEDED.to_vec();
    if debug_layer_asked && debug_layer_there {
        files.push(CMAC_DEBUG_LAYER);
    }
    files
}
