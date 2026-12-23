//! What the layer makes ahead of need: the one place the host's sweep and the
//! session watch call for it (this tree's own file, 2026-12-22; the three
//! things themselves are ported from LARP More Better v0.8.1,
//! GPL-3.0-or-later, commit 82a3657: `crate::copyslab`, `crate::bufahead`,
//! `crate::card_pool`; a fourth is this tree's, after vodka 0.7.7:
//! `crate::nextheap`).
//!
//! More Better calls each of them from its own places (`host.rs` `sweep`,
//! its card memory's pressure paths). Here those calls are gathered, so that
//! the files other work changes (`host.rs`, `sessionwatch.rs`) each get one
//! line.

/// Once a second, from the host's sweep before a submission starts: starts
/// the slabs' worker the first time (More Better's `copyslab::warm()` in its
/// `sweep`). The worker fills the first stock by itself; nothing is made on
/// the calling thread. (More Better's `card_pool::trim(2)` beside it has
/// nothing to do here: `crate::card_pool`.)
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
