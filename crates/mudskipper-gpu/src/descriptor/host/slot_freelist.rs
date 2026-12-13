//! `MUD_SLOT_FREELIST=1` (off unless set; A/B-able with `MUD_AB` naming
//! it): the decompile plan's R3.2 (chapter 10 P2). Free-list links are not
//! views.
//!
//! The title frees a view's slot at once (`FUN_144fafef0`) and links it into
//! its free list by writing the next free index into the slot's first word
//! (`FUN_140108670`), the rest of the record as it was. Here that record is
//! no view of ours any more, and the host slot was made null: black, and
//! draws still read such slots (`MUD_SLOT_CAUSES`, the walk of 2026-12-11
//! 23:39: 500 to 1,100 freed a second, 200 to 400 of them read by a draw
//! every 5 s, as null views).
//!
//! With the switch, a slot whose record is the one it was made from but for
//! a first word that is a link (an index under the free list's count, image
//! +0xa94393c plus +0xa943940, or 0xFFFFFFFF for none:
//! `slot_causes::freed_link`) keeps the view it shows, and the host resource
//! it keeps (no page fault: the host copy is ours); the title's next real
//! write of the slot replaces it as any write does. Kept apart from `super`
//! (its file stays under the size the asset policy allows).

use super::*;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Whether it is on (`MUD_SLOT_FREELIST`; with `MUD_AB` naming it, on and
/// off phase by phase).
fn on() -> bool {
    if let Some(on) = crate::ab::pick("MUD_SLOT_FREELIST") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_SLOT_FREELIST"))
}

/// Since the start: freed slots that kept what they showed, of them read
/// by a draw.
static KEPT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

impl HostHeap {
    /// In [`HostHeap::mirror`], under slot `index`'s lock: the slot, made from
    /// the record `shown`, now holds `words`, no view of ours (`drawn`: a
    /// draw reads it). Whether it keeps what it shows, as a freed slot's
    /// free-list link.
    pub(super) fn freelist_keeps(&self, index: u32, words: [u32; 3], shown: u64, drawn: bool) -> bool {
        if self.sampler || !on() || !super::slot_causes::freed_link(words, shown, super::slot_causes::free_count()) {
            return false;
        }
        let n = KEPT[0].fetch_add(1, Relaxed);
        KEPT[1].fetch_add(u64::from(drawn), Relaxed);
        if n < 8 {
            tracing::info!(
                slot = index,
                link = words[0],
                read_by_a_draw = drawn,
                title_default = super::default_slots::name(index).unwrap_or("-"),
                "a freed slot's free-list link: the slot keeps what it shows (MUD_SLOT_FREELIST)"
            );
        }
        true
    }
}

/// Once a frame: every 5 s, with the switch on, what it did since the
/// start.
pub(crate) fn tick() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    if !on() {
        return;
    }
    let now = crate::host::now_ms();
    if now.saturating_sub(LAST.load(Relaxed)) < 5_000 {
        return;
    }
    LAST.store(now, Relaxed);
    tracing::info!(
        "freed slots' free-list links are not views (MUD_SLOT_FREELIST), since the start: {} freed slots kept what they showed, {} of them \
         read by a draw meanwhile; the free list's count {:?}",
        KEPT[0].load(Relaxed),
        KEPT[1].load(Relaxed),
        super::slot_causes::free_count()
    );
}
