//! What the layer's heavy background workers call first as each starts, so
//! that `cmac-hle`'s thread placement (`modules::placement`) can move them
//! off the cores the title's threads are bound to.
//!
//! From MiniXS (Androtim/MiniXS, GPL-3.0-or-later) c057e8c (v2.1.3-rc.1, its
//! #608; its issue #607), ported 2026-12-11. MiniXS keeps it
//! in a module of its own beside `host.rs`'s frame-thread hook
//! (`on_frame_thread`), which is the same pattern. Nothing is called unless
//! `cmac-hle` registers a start, which it does only with `CMAC_CORES_BG=1`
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

// 2026-12-19. The processors the frame threads may use, as `cmac-hle`'s
// placement finds them before the title runs: the bound mask, else all of
// the process's own (its affinity, which `available_parallelism` ignores on
// Windows), and the physical cores among them. The pools sized by them
// follow vodka 0.7.7 (skuza-oss/vodka, GPL-3.0-or-later; `host.rs`
// `effective_frame_threads`, `list/thin.rs` `set_stream_topology`), which
// keeps the translators and recording threads off a small processor's cores
// that the title's own threads need.
static FRAME_LOGICAL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static FRAME_PHYSICAL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
// 2026-12-22 (vodka v0.9.0, `set_stream_topology`'s second count).
static BACKGROUND_LOGICAL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Sets the frame threads' logical processors and the physical cores among
/// them (0: not known). Called once by thread placement.
pub fn set_frame_topology(logical: usize, physical: usize) {
    use std::sync::atomic::Ordering::Relaxed;
    FRAME_LOGICAL.store(logical, Relaxed);
    FRAME_PHYSICAL.store(physical, Relaxed);
}

/// Sets how many logical processors of the slower cores are left beside the
/// frame threads' (0: none, or the frame threads are not bound to the faster
/// ones). Called once by thread placement, before the title runs.
pub fn set_background_logical(logical: usize) {
    BACKGROUND_LOGICAL.store(logical, std::sync::atomic::Ordering::Relaxed);
}

// 2026-12-26. The processors the title's threads are bound to, for `crate::aside`.
static FRAME_MASK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Sets the processors the title's threads are bound to (0: to none). Called
/// once by thread placement, before the title runs.
pub fn set_frame_mask(mask: u64) {
    FRAME_MASK.store(mask, std::sync::atomic::Ordering::Relaxed);
}

/// [`set_frame_mask`]'s processors.
pub(crate) fn frame_mask() -> u64 {
    FRAME_MASK.load(std::sync::atomic::Ordering::Relaxed)
}

/// [`set_background_logical`]'s count.
pub fn background_logical() -> usize {
    BACKGROUND_LOGICAL.load(std::sync::atomic::Ordering::Relaxed)
}

/// The logical processors the frame threads may use: placement's count,
/// else the logical processors.
pub fn frame_logical() -> usize {
    match FRAME_LOGICAL.load(std::sync::atomic::Ordering::Relaxed) {
        0 => std::thread::available_parallelism().map_or(8, |n| n.get()),
        n => n,
    }
}

/// The physical cores among [`frame_logical`]'s processors (0: not known).
pub fn frame_physical() -> usize {
    FRAME_PHYSICAL.load(std::sync::atomic::Ordering::Relaxed)
}
