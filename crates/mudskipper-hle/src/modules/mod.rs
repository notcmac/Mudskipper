//! Implementations, one module per area of the console API.
//!
//! Adding an API: write an `extern "system"` function named exactly like
//! the import, then list it with `hle_export!` in the module's `module()`.
//! Run `mudskipper census` over your titles to see what is still missing.
//!
//! Planned areas (driven by census results, not by completeness):
//! `file` (package paths), `thread` (TLS callbacks for title threads),
//! `xaudio2`, `xstore` stubs.

#[cfg(windows)]
pub mod apu;
pub mod audio;
pub mod d3d12x;
pub mod display;
pub mod dsp;
#[cfg(windows)]
pub mod dstorage;
#[cfg(windows)]
pub mod dlss;
#[cfg(windows)]
pub mod fidelityfx;
#[cfg(windows)]
pub mod files;
// 2026-12-19: add-on data packs over the package drive, and the file trace
// (the CMAC Engine's twins).
#[cfg(windows)]
pub mod addon_data;
#[cfg(windows)]
pub mod filetrace;
pub mod gameinput;
pub mod kernel;
#[cfg(windows)]
pub mod lifecycle;
#[cfg(windows)]
pub mod media;
#[cfg(windows)]
pub mod net;
pub mod rpcrt4;
pub mod speech;
// The title bar's dark or light theme (MUD_DARK_TITLE).
mod theme;
pub mod storage;
pub mod xasync;
pub mod xg;
pub mod xgame;
pub mod xgameruntime;
pub mod xgamesave;
pub mod xgameui;
#[cfg(windows)]
pub mod xmem;
pub mod xnetworking;
pub mod xpackage;
pub mod xstore;
pub mod xsystem;
pub mod xuser;
// The title's Sleep by its place (MUD_FRAME_WAITS; R2-B1, 2026-12-06).
#[cfg(windows)]
mod waits;
// The title's CreateThread, its threads' denormals flushed (MUD_DENORMALS;
// 2026-12-13).
#[cfg(windows)]
mod title_threads;
// The title's waits timed while F2 records (MUD_REC_TITLE_WAITS; on unless 0
// or off; 2026-12-14).
#[cfg(windows)]
mod title_waits;

use crate::HleModule;

pub(crate) fn all() -> Vec<HleModule> {
    let mut all = vec![
        kernel::module(),
        xgameruntime::module(),
        gameinput::module(),
        d3d12x::module(),
        audio::module(),
        dsp::module(),
        xg::module(),
    ];
    #[cfg(windows)]
    all.push(apu::module());
    #[cfg(windows)]
    all.push(media::module());
    #[cfg(windows)]
    all.push(dstorage::module());
    #[cfg(windows)]
    all.push(files::module());
    #[cfg(windows)]
    all.push(lifecycle::module());
    #[cfg(windows)]
    all.push(net::module());
    all.push(rpcrt4::module());
    #[cfg(windows)]
    all.push(xmem::module());
    #[cfg(windows)]
    all.push(xsystem::module());
    #[cfg(windows)]
    if fidelityfx::serving() {
        all.push(fidelityfx::module());
    }
    // The title's waits timed while F2 records (`MUD_REC_TITLE_WAITS`, on
    // unless `0` or `off`; 2026-12-14): ahead of `waits`, so its `Sleep`
    // serves (and makes `MUD_FRAME_WAITS`' count of the sleeps too).
    #[cfg(windows)]
    if mudskipper_gpu::titlewaits::hooked() {
        all.push(title_waits::module());
    }
    // Only when the frame's waits are measured (`MUD_FRAME_WAITS=1`, off by
    // default; R2-B1, 2026-12-06): otherwise the title's `Sleep` goes to
    // the host as before.
    #[cfg(windows)]
    if mudskipper_gpu::framewaits::on() {
        all.push(waits::module());
    }
    // Only with `MUD_DENORMALS` on (2026-12-13; on by default since
    // 2026-12-13 (the user's stutter drive: 'yea i tested and its really
    // good'; the user: make them default), so registered unless it is `0` or
    // `off`): otherwise the title's `CreateThread` goes to the host as before.
    #[cfg(windows)]
    if mudskipper_core::float_mode::on() {
        all.push(title_threads::module());
    }
    all
}
