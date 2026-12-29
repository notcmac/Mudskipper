//! Phase edges: number parse, cut points, the submit-time "end of G-buffer" choice (interfaces §1.4, L28).
//! Skeleton: no phase is known, no cut, no end found.

use super::Config;

/// The title's phase number from the phase word's name ("phase 82: g-buffer, last" → 82). Cached per pointer.
pub(crate) fn number_of(name: &'static str) -> Option<u8> {
    None
}

pub(crate) const GBUFFER_LAST: u8 = 82;
pub(crate) const CASCADES: [u8; 4] = [23, 24, 25, 26];
pub(crate) const LIGHTING: u8 = 1;
pub(crate) const SCENE_WATER: u8 = 11;
pub(crate) const HUD: u8 = 30;

/// A host list's phase span, kept by the list lane (L07) on each host list as it is translated.
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Span {
    pub bits: [u64; 4],
    pub first: Option<u8>,
    pub last: Option<u8>,
}

impl Span {
    /// Skeleton: false.
    pub fn has(&self, p: u8) -> bool {
        false
    }
    /// Skeleton: nothing.
    pub fn add(&mut self, p: u8) {}
}

/// At a translated phase word: whether the list is cut here (CUT on, `from` is a cut point and `to` is not).
/// Cut points: 82 always (under the master); 26 with SHADOW on. Pure, tested.
pub(crate) fn cut_here(from: Option<u8>, to: Option<u8>, cfg: &Config) -> bool {
    false
}

/// At a translated phase word, on the translating thread: the stamps lane's timestamp (stamps.rs) is
/// written into `list` here when `from`/`to` is one of its marks. Called by L07 for every edge while
/// `wants_phases()`.
pub(crate) fn edge(list: &crate::host::HostList, from: Option<u8>, to: Option<u8>) {}

/// Submit time (host.rs, graphics queue): given the spans of the lists in submission order, the index
/// AFTER which N+1's G-buffer is complete: the last list holding 82, if a later list (or nothing more of
/// this frame) follows. None: not in this submission. Pure, tested.
pub(crate) fn gbuffer_end(spans: &[Span]) -> Option<usize> {
    None
}

/// The same for the end of the cascades (M3).
pub(crate) fn cascades_end(spans: &[Span]) -> Option<usize> {
    None
}
