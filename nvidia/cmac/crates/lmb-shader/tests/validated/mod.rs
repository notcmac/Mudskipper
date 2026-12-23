//! CMAC, 2026-12-22. LMB's tests run Microsoft's `dxv` from the PATH. The Windows SDK has no
//! `dxv.exe`, but the validator itself, `dxil.dll`, which this crate loads for its other tests.

use lmb_shader::emit::validator::Validator;

/// Fails unless Microsoft's validator takes `dxil`.
pub fn validated(dxil: &[u8], what: &str) {
    let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap_or_else(|e| panic!("{what}: {e}"));
    validator.validate(&mut dxil.to_vec()).unwrap_or_else(|e| panic!("{what}: {e}"));
}
