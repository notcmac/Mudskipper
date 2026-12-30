//! The code the kept translations follow from (`build_support/translator_code.rs`).
#[path = "../build_support/translator_code.rs"]
mod translator_code;

use std::path::Path;
use translator_code::{digest, files};

#[test]
fn the_translators_and_what_the_pass_calls_are_among_the_files() {
    let cmac = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let files = files(&cmac).unwrap();
    let has = |name: &str| files.contains(&cmac.join(name));
    for name in [
        // Rules by hash, which no key of the whole run holds.
        "crates/cmac-shader/src/emit/by_hash.rs",
        "crates/larp-shader/Cargo.toml",
        "crates/lmb-shader/build.rs",
        "crates/lmb-shader/shader_tune_table_w4.json",
        "crates/cmac-pipeline/src/cache.rs",
        "crates/cmac-gpu/src/lmb081.rs",
        "crates/cmac-gpu/src/shader_cache.rs",
        "crates/cmac-gpu/src/shader_replace.rs",
        "crates/cmac-gpu/src/vodka077.rs",
        "crates/cmac-gpu/src/pipeline/nvidia_turns.rs",
        "apps/cmac/src/run/prepare.rs",
    ] {
        assert!(has(name), "{name}");
    }
    let ends = |end: &str| files.iter().any(|f| f.to_string_lossy().replace('\\', "/").ends_with(end));
    for end in ["lmb081/faster-tunes.json", "vodka077/shortened.rs", "prepare/discovery.rs", "prepare/kept.rs"] {
        assert!(ends(end), "{end}");
    }
    // What changes with nearly every update and makes no translation.
    for name in ["crates/cmac-gpu/src/pipeline.rs", "crates/cmac-gpu/src/pipeline/make.rs", "crates/cmac-gpu/src/host.rs"] {
        assert!(!has(name), "{name}");
    }
    let code = digest(&cmac, &files).unwrap();
    assert_eq!(code.len(), 32);
    assert_eq!(code, env!("CMAC_TRANSLATOR_CODE"), "the build's own");
}

#[test]
fn a_file_changed_added_or_moved_is_another_number_and_line_ends_are_not() {
    let dir = std::env::temp_dir().join(format!("cmac-translator-code-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b) = (dir.join("a.rs"), dir.join("b.rs"));
    std::fs::write(&a, "one\ntwo\n").unwrap();
    std::fs::write(&b, "").unwrap();
    let (first, both) = ([a.clone()], [a.clone(), b.clone()]);
    let base = digest(&dir, &first).unwrap();
    assert_eq!(digest(&dir, &first).unwrap(), base);
    assert_ne!(digest(&dir, &both).unwrap(), base);
    std::fs::write(&a, "one\r\ntwo\r\n").unwrap();
    assert_eq!(digest(&dir, &first).unwrap(), base);
    std::fs::write(&b, "one\ntwo\n").unwrap();
    assert_ne!(digest(&dir, &[b]).unwrap(), base);
    std::fs::write(&a, "one\ntwO\n").unwrap();
    assert_ne!(digest(&dir, &first).unwrap(), base);
    std::fs::remove_file(&a).unwrap();
    assert!(digest(&dir, &first).is_err(), "one that is gone is an error");
    std::fs::remove_dir_all(dir).unwrap();
}
