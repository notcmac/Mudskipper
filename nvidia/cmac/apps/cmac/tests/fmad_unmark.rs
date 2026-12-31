//! The build step that takes dxc's precise mark off the AMD 39f0 hand program's FMads
//! (`build_support/fmad_unmark.rs`): its own tests run here, on the checked-in fixture
//! (`tests/data/fmad-fixture.compute.hlsl`, compiled by dxc with the build's flags).
// (Its `unmark_file` is for `build.rs` alone.)
#[allow(dead_code)]
#[path = "../build_support/fmad_unmark.rs"]
mod fmad_unmark;
