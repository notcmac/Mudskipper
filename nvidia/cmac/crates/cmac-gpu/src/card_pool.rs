//! Small buffers in the card's memory that are written before they are read,
//! placed together in 4 MiB heaps (`CMAC_CARD_POOL`, on by default; `0`
//! disables).
//!
//! Ported from LARP More Better v0.8.1 (GPL-3.0-or-later), commit 82a3657,
//! `crates/larp-gpu/src/card_pool.rs`; 2026-12-22. The name `LARP_CARD_POOL`
//! is `CMAC_CARD_POOL` here, the default is More Better's.
//!
//! More Better's reason: every committed resource in the card's memory is a
//! kernel paging call on all GPUs (and 256 KiB of the card on AMD) even for
//! a 256-byte indirect budget or a piece-hash buffer of a few dozen bytes.
//! Buffers of at most 256 KiB whose every byte is written before it is read
//! go into 4 MiB heaps instead. The two it places so are the two this tree
//! committed: a command list's indirect budget (`Host` `make_card_budget`),
//! made when a list is, and the hashes of a card copy's pieces
//! (`Host::card_before`), made on the submitting thread the first time a
//! shader write of the copy is declared.
//!
//! **What differs from More Better: no second allocator.** More Better keeps
//! heaps and a bitmap of 64 KiB slots of its own here, and finds a slot free
//! by asking once a second whether anything still holds its buffer. This
//! tree already has that allocator and a better give-back: `crate::heaps`
//! places buffers in heaps of ours and gets a piece back the moment the host
//! destroys the buffer, and its [`Kind::CardTilesFixed`] is heaps of 4 MiB in
//! the card's memory for small pieces that live long and go in no order (ray
//! tracing's fixed tiles, vodka ec760fe). So this file is More Better's
//! interface ([`on`], [`MOST`], [`buffer`]) on those heaps:
//! - counted where placed buffers are (`crate::hostmem`: the heap at
//!   `Place::Card`, the piece into the asker's pool), released when empty but
//!   for one 4 MiB spare (`crate::heaps`, "Heaps go back"), released through
//!   whatever `crate::heaps` releases heaps through;
//! - More Better's `trim(keep_empty)` and its calls (its sweep keeps two
//!   empty heaps, its card-pressure paths none) have nothing to do here: an
//!   empty heap beyond the one spare is released at once;
//! - its bitmap tests (`masks_cover_the_slots_asked`,
//!   `room_finds_runs_of_free_slots`,
//!   `reserved_slot_survives_trim_empty_and_can_be_rolled_back`) have no
//!   object here; what they guard is `crate::heaps`' `Free`, tested there
//!   (with a long random pattern of take and give added for this), and
//!   `a_slot_is_taken_again_only_when_nothing_holds_its_buffer` is what the
//!   buffer's private data does (`crate::heaps` `Piece`).
//!
//! Buffers that rely on the system's zeros (copies of title buffers, which
//! may be read where nothing was written) do NOT come from here.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;

use crate::heaps::Kind;

/// Largest buffer placed here (four slots = 256 KiB).
pub(crate) const MOST: u64 = 256 << 10;

/// Whether small overwrite-before-read buffers in the card's memory are
/// placed in the 4 MiB heaps (`CMAC_CARD_POOL=0`: committed, as before).
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_CARD_POOL", "small written-before-read card buffers placed in 4 MiB heaps")
}

/// Buffers asked for, placed, and not placed (the caller committed one).
static COUNT: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Whether a buffer of `size` bytes is one for the pool.
fn fits(size: u64) -> bool {
    size != 0 && size <= MOST
}

/// A UAV buffer of `size` bytes in the card's memory for `pool`, placed in a
/// shared 4 MiB heap, starting in `D3D12_RESOURCE_STATE_COMMON` (contents
/// undefined/recycled); returns `None` if disabled, > [`MOST`], or creation
/// fails: the caller then makes a committed one, as before.
#[track_caller]
pub(crate) fn buffer(device: &ID3D12Device, pool: crate::hostmem::Pool, size: u64) -> Option<ID3D12Resource> {
    if !fits(size) || !on() {
        return None;
    }
    COUNT[0].fetch_add(1, Relaxed);
    let placed = crate::heaps::buffer(
        device,
        Kind::CardTilesFixed,
        pool,
        size,
        D3D12_RESOURCE_STATE_COMMON,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    );
    COUNT[if placed.is_some() { 1 } else { 2 }].fetch_add(1, Relaxed);
    placed
}

/// For the session watch's minute line (`crate::madeahead::minute`). The
/// heaps are shared with ray tracing's fixed tiles, so "in use" and "free"
/// are the heaps' as a whole. `None` while nothing was asked for.
pub(crate) fn minute() -> Option<String> {
    let [asked, placed, refused] = [0, 1, 2].map(|i| COUNT[i].load(Relaxed));
    if asked == 0 {
        return None;
    }
    let [heaps, bytes, free, largest] = crate::heaps::kind_figures(Kind::CardTilesFixed);
    Some(format!(
        "card pool (CMAC_CARD_POOL, card memory, the 4 MiB heaps shared with ray tracing's fixed tiles): {heaps} heaps {} MB; in \
         use {:.1} MB, free {:.1} MB, largest free run {} KiB; since the start: {asked} buffers asked for, {placed} placed, \
         {refused} refused (committed instead)",
        bytes >> 20,
        (bytes - free) as f64 / 1048576.0,
        free as f64 / 1048576.0,
        largest >> 10,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_buffers_of_one_byte_to_256_kib_are_for_the_pool() {
        assert!(!fits(0));
        assert!(fits(1));
        assert!(fits(256));
        assert!(fits(MOST));
        assert!(!fits(MOST + 1));
        // A heap holds sixteen of the largest.
        assert_eq!(crate::heaps::FIXED_TILE_HEAP / MOST, 16);
    }
}
