//! The build's runtime list (`build_support/runtimes.rs`): the debug layer joins only when asked,
//! never stops a build, and comes from the same pinned package as `D3D12Core.dll`.
#[path = "../build_support/runtimes.rs"]
mod runtimes;

use runtimes::{AGILITY_NUPKG, DEBUG_LAYER, RUNTIMES, debug_layer_asked, placed, sha256_matches};

#[test]
fn a_release_places_todays_two_and_the_layer_only_when_asked() {
    let off: Vec<(&str, bool)> = placed(false).into_iter().map(|(r, needed)| (r.name, needed)).collect();
    assert_eq!(off, vec![("D3D12/D3D12Core.dll", true), ("SDL3.dll", true)]);
    let on: Vec<(&str, bool)> = placed(true).into_iter().map(|(r, needed)| (r.name, needed)).collect();
    assert_eq!(on, vec![("D3D12/D3D12Core.dll", true), ("SDL3.dll", true), ("D3D12/d3d12SDKLayers.dll", false)]);
}

#[test]
fn the_layer_comes_from_the_core_runtimes_package() {
    let core = &RUNTIMES[0];
    assert_eq!(core.url, AGILITY_NUPKG);
    assert_eq!(DEBUG_LAYER.url, core.url);
    assert!(AGILITY_NUPKG.starts_with("https://api.nuget.org/"));
    let folder = |entry: &str| entry.rsplit_once('/').map(|(dir, _)| dir.to_owned());
    assert_eq!(folder(DEBUG_LAYER.entry), folder(core.entry));
    assert_eq!(folder(DEBUG_LAYER.name), folder(core.name));
    for r in RUNTIMES.iter().chain([&DEBUG_LAYER]) {
        assert_eq!(r.sha256.len(), 64, "{}", r.name);
        assert!(r.sha256.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)), "{}", r.name);
    }
    assert_ne!(DEBUG_LAYER.sha256, core.sha256);
}

#[test]
fn only_an_on_word_asks_for_the_layer() {
    for on in ["1", "on", "ON", " true ", "yes"] {
        assert!(debug_layer_asked(Some(on)), "{on}");
    }
    for off in [None, Some(""), Some("0"), Some("off"), Some("2")] {
        assert!(!debug_layer_asked(off), "{off:?}");
    }
}

#[test]
fn only_the_pinned_hash_matches() {
    assert!(sha256_matches(&DEBUG_LAYER, Some(DEBUG_LAYER.sha256)));
    assert!(sha256_matches(&DEBUG_LAYER, Some(&format!("{}\r\n", DEBUG_LAYER.sha256.to_ascii_uppercase()))));
    assert!(!sha256_matches(&DEBUG_LAYER, Some(RUNTIMES[0].sha256)));
    assert!(!sha256_matches(&DEBUG_LAYER, Some("")));
    assert!(!sha256_matches(&DEBUG_LAYER, None));
}
