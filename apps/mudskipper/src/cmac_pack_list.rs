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

/// The debug layer's SHA-256 (lowercase hex): cmac's pin of it (`nvidia/cmac/apps/cmac/
/// build_support/runtimes.rs` `DEBUG_LAYER`, the same package as the pinned `D3D12Core.dll`; a
/// test keeps the two the same). np-narrow review, 2026-12-27.
const CMAC_DEBUG_LAYER_SHA256: &str = "3140822f550003d322b0a0681e0c40af7364c561296a1d7eeb96b3258c9cd32d";

/// Whether the layer's hash as read (`None`: it could not be read) is the pinned one (trimmed, any
/// case): only then is it packed, wherever it came from.
fn cmac_debug_layer_hash_ok(got: Option<&str>) -> bool {
    got.is_some_and(|h| h.trim().eq_ignore_ascii_case(CMAC_DEBUG_LAYER_SHA256))
}
