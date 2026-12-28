//! What the layer makes ahead of need: the one place the host's sweep and the session
//! watch call for it.
//!
//! Here those calls are gathered, so that the files other work changes (`host.rs`,
//! `sessionwatch.rs`) each get one line.

/// The worker fills the first stock by itself; nothing is made on the calling thread.
/// (Another port's `card_pool::trim(2)` beside it has nothing to do here:
/// `crate::card_pool`.)
pub(crate) fn second() {
    crate::copyslab::warm();
    // (This tree's: the worker that makes the next heap of placed buffers ahead, started
    // once the host is there. `crate::nextheap`.)
    crate::nextheap::start();
}

/// With the session watch's minute line: one line for each of the four with
/// what it holds (in use, free, the largest free piece or run, what was
/// refused). None for one that has made nothing.
pub(crate) fn minute() {
    let lines = [crate::copyslab::minute(), crate::bufahead::minute(), crate::card_pool::minute(), crate::nextheap::minute()];
    for line in lines.into_iter().flatten() {
        tracing::info!("{line}");
    }
}
