//! For tests only: the title's own pipelines that use the programs that have
//! replacements, so that tests can translate them and make their host
//! pipelines as a run would. They come from the book of the pipelines the
//! title has created (`crate::pipeline::known`, kept by runs with
//! `MUD_PIPELINE_BOOK=1`): its folder is `MUD_RT_KNOWN_DIR`, else the
//! configured cache's `pipelines`. Each container is made a shader of its
//! own (`crate::pipeline::unshared`), so its translation is the test's.

use std::path::PathBuf;
use std::sync::Arc;

use crate::pipeline::Shader;
use crate::pipeline::host::GraphicsState;

/// The folder of the book of known pipelines, if it has one.
pub(crate) fn book() -> Option<PathBuf> {
    let dir = match std::env::var_os("MUD_RT_KNOWN_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => mudskipper_core::Config::load().ok()?.cache_subdir("pipelines").ok()?,
    };
    dir.join("known-pipelines.bin").is_file().then_some(dir)
}

/// A pipeline of the title's: the program it was chosen for, its shaders
/// and its graphics state (`None`: compute).
pub(crate) type Pipeline = ((String, &'static str), Vec<Arc<Shader>>, Option<Box<GraphicsState>>);

/// One test of the book's pipelines at a time, held by each such test for
/// its whole run. Each translates and makes host pipelines for every
/// pipeline it is given. Three at once (the two of `rt::contract` and the one
/// of `rt::lift`) ran a 32 GB PC with an RTX 5070 Ti out of memory twice in
/// `cargo test --workspace` on 2026-12-06 evening (a failed allocation the
/// first time; the second time the run was stopped for the PC's sake). Added
/// at the merge of Mudskipper(1), whose tests these are.
pub(crate) fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static BOOK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    BOOK.lock().unwrap_or_else(|e| e.into_inner())
}

/// For each program `wanted` names (name and stage) that the book has, the
/// first pipeline that uses it.
///
/// None unless `MUD_RT_BOOK_TESTS=1` (2026-12-06 evening, at the merge of
/// Mudskipper(1)): with the whole book, one of these tests alone took the
/// test process to 120 GB of commit and left a 32 GB PC with an RTX 5070 Ti
/// 1.8 GB of RAM, so `cargo test --workspace` runs them only when asked, on
/// a PC that can hold them. Without a book (CI) they were skipped already.
pub(crate) fn pipelines(wanted: &[(String, &'static str)]) -> Vec<Pipeline> {
    if !std::env::var("MUD_RT_BOOK_TESTS").is_ok_and(|v| v.trim() == "1") {
        eprintln!("the book's pipelines are left out: MUD_RT_BOOK_TESTS=1 asks for them (they need a lot of memory)");
        return Vec::new();
    }
    let Some(dir) = book() else { return Vec::new() };
    crate::pipeline::known::using(&dir, wanted, crate::pipeline::unshared)
}
