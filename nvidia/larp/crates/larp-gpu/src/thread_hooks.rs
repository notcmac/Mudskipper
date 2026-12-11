//! What the layer's heavy background workers call first as each starts, so
//! that `larp-hle`'s thread placement (`modules::placement`) can move them
//! off the cores the title's threads are bound to.
//!
//! From MiniXS (Androtim/MiniXS, GPL-3.0-or-later) c057e8c (v2.1.3-rc.1, its
//! #608; its issue #607), ported 2026-12-11. MiniXS keeps it
//! in a module of its own beside `host.rs`'s frame-thread hook
//! (`on_frame_thread`), which is the same pattern. Nothing is called unless
//! `larp-hle` registers a start, which it does only with `LARP_CORES_BG=1`
//! (off by default here; on in MiniXS) and a host with spare cores.

use std::sync::OnceLock;

static ON_BACKGROUND_THREAD: OnceLock<fn()> = OnceLock::new();

/// Sets what each of the layer's heavy background workers calls first: the
/// pipeline workers kept for play once the bulk is made, and the pipeline
/// blob writer (MiniXS c057e8c, 2026-12-11).
pub fn on_background_thread(start: fn()) {
    let _ = ON_BACKGROUND_THREAD.set(start);
}

/// Called by a heavy background worker on its own thread (MiniXS c057e8c,
/// 2026-12-11); nothing when no start was set.
pub(crate) fn background_thread() {
    if let Some(start) = ON_BACKGROUND_THREAD.get() {
        start();
    }
}
