//! CMAC, 2026-12-22. LMB's small compiled test programs (`w6-f16-pack`, `mesh-fp16-io`,
//! `rayquery-dead-lds` under its `crates/larp-shader/tests`): not here, for this repository holds
//! no binaries. The tests that read them take them from a checkout of LARP More Better v0.8.1:
//!
//! ```text
//! set CMAC_LMB_FIXTURES=<lmb checkout>\crates\larp-shader\tests
//! ```
//!
//! Unset, those tests say so and pass without having checked anything.

/// Whether the folder is named; says what is not checked if it is not.
pub fn given(test: &str) -> bool {
    let given = std::env::var_os("CMAC_LMB_FIXTURES").is_some();
    if !given {
        eprintln!("NOTICE: skipping {test} (no fixtures; set CMAC_LMB_FIXTURES to enforce)");
    }
    given
}

/// The program `name` (its path in that folder), for the rest of the test's run.
pub fn read(name: &str) -> &'static [u8] {
    let path = std::path::PathBuf::from(std::env::var_os("CMAC_LMB_FIXTURES").expect("CMAC_LMB_FIXTURES")).join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).leak()
}
