//! A table's constant view filled from title memory once a list, however often the list's
//! draws ask for the same bytes.
//!
//! Ported 2026-12-22 from LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit
//! 82a3657, GPL-3.0-or-later), `crates/larp-gpu/src/host.rs`: `HostList::table_constants_once`
//! and the `table_constants` map of its `Deferred` (`LARP_CONSTANTS_ONCE`, on there), with its
//! call in `crates/larp-gpu/src/draw.rs` `table_constants`. `CMAC_CONSTANTS_ONCE` here,
//! on unless `0`; off, nothing is kept and every ask makes its own scratch memory and its
//! own fill, as before.
//!
//! Where `super::table_constants` finds no place on the card to read a constant view from, it
//! cuts scratch memory of the list, records a fill of it from title memory (done when the
//! list closes or is submitted, `HostList::defer_fill`), and answers with the scratch memory.
//! A list's draws ask for the same `(address, size)` again and again (constants of a pass or
//! a material, bound by every draw's table): each ask cut new scratch memory and recorded
//! one more fill of the same bytes.
//!
//! **What ends a kept answer.** In More Better the map is emptied where the list records a
//! write of title memory (`defer_title_write`: `defer_copy` and `defer`) and at the list's
//! reset. Here the answers are stamped with `HostList::refresh_key`, the list's number and
//! its count of exactly those events, and all of them go when the stamp differs:
//!
//! | Event | In More Better | Here |
//! |---|---|---|
//! | the list records a copy into title memory | `defer_copy` empties the map | `defer_copy` moves the count (`Step::Copy` is pushed nowhere else) |
//! | the list records work that may write title memory | `defer` empties the map | `defer` moves the count (`Step::Run` is pushed nowhere else) |
//! | the list copies into a buffer on the card | (no such event) | `copied_on_card` moves the count |
//! | the list is reset, or the title's list goes on in another host list (a cut) | `Deferred::clear`; another list's map | a reset gives the list a new number (`fresh_id`, never used twice); another host list has another |
//! | the list's submission has run (`State::tables_done`), the state is cleared | (the map is the host list's) | `Memo::clear` empties it |
//!
//! **Why the kept answer holds the same bytes a new fill would.** Two fills of one
//! `(address, size)` recorded under one stamp are done at the same moment (both at the list's
//! close, `crate::fillclose`) or in the same run of the list's steps at its submission with
//! no step between them that writes title memory (such a step moves the stamp; the other
//! kinds write host memory only). Whether a fill is taken at the close is decided by its
//! source and by the copies recorded so far (`AtClose::hold`), which under one stamp are the
//! same for both. The scratch memory itself is the list's until its reset
//! (`HostList::scratch_view`), and the tail of its 256 bytes was zeroed when it was cut
//! (`super::constants_scratch`).
//!
//! **Stricter than More Better** in one place: an address inside a piece is never kept or
//! answered from here. `HostList::defer_fill` resolves a piece's address to its system copy
//! when the fill is recorded (`crate::pieces::readable`), and a later ask could resolve to
//! another copy.
//!
//! Only the last answer of `table_constants` is kept. The asks before it (the fed heap's
//! heap view, the copy on the card, memory the card owns) are made every time, as before, so
//! an address that gets one of those places meanwhile is answered with it.

use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::Memo;
use crate::host::HostList;

/// Answers kept, each at the one place its address and size fall on (a later one takes the
/// place).
const SLOTS: usize = 256;
/// The most scratch buffers whose answers are kept: a list's scratch memory is a few chunks.
const BUFFERS: usize = 8;

#[derive(Clone, Copy, Default)]
struct Slot {
    address: u64,
    size: u32,
    /// The buffer in [`KeptOf::buffers`], plus one; 0: nothing kept here.
    buffer: u32,
    offset: u64,
    gpu: u64,
}

/// What a list's draws were answered with for constant views filled from title memory.
pub(super) struct KeptOf<B> {
    /// `HostList::refresh_key` of the answers.
    stamp: (u64, u64),
    /// Empty until the first answer is kept.
    slots: Vec<Slot>,
    filled: usize,
    /// The scratch buffers the answers lie in: which (the object's address) and a count of
    /// our own on it.
    buffers: Vec<(usize, B)>,
}

pub(super) type Kept = KeptOf<ID3D12Resource>;

impl<B> Default for KeptOf<B> {
    fn default() -> Self {
        Self { stamp: (0, 0), slots: Vec::new(), filled: 0, buffers: Vec::new() }
    }
}

impl<B: Clone> KeptOf<B> {
    pub(super) fn clear(&mut self) {
        if self.filled > 0 {
            self.slots.iter_mut().for_each(|s| s.buffer = 0);
            self.filled = 0;
        }
        self.buffers.clear();
    }

    /// Whatever was kept under another stamp goes.
    fn at(&mut self, stamp: (u64, u64)) {
        if self.stamp != stamp {
            self.clear();
            self.stamp = stamp;
        }
    }

    fn slot(address: u64, size: u32) -> usize {
        let h = (address ^ address >> 17 ^ u64::from(size).rotate_left(29)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        (h >> 56) as usize % SLOTS
    }

    /// The answer kept under `stamp` for `size` bytes at `address`: the buffer (a count of
    /// the caller's own), the offset in it and the GPU address.
    fn find(&mut self, stamp: (u64, u64), address: u64, size: u32) -> Option<(B, u64, u64)> {
        self.at(stamp);
        let s = self.slots.get(Self::slot(address, size))?;
        if s.buffer == 0 || s.address != address || s.size != size {
            return None;
        }
        Some((self.buffers[s.buffer as usize - 1].1.clone(), s.offset, s.gpu))
    }

    /// Keeps the answer for `size` bytes at `address` under `stamp`: `offset` in the buffer
    /// whose object is at `raw` (`buffer` gives a count on it), GPU address `gpu`.
    fn keep(&mut self, stamp: (u64, u64), address: u64, size: u32, raw: usize, buffer: impl FnOnce() -> B, offset: u64, gpu: u64) {
        self.at(stamp);
        let index = match self.buffers.iter().position(|b| b.0 == raw) {
            Some(i) => i,
            None if self.buffers.len() < BUFFERS => {
                self.buffers.push((raw, buffer()));
                self.buffers.len() - 1
            }
            // (More buffers than a list's chunks: not kept, filled again at the next ask.)
            None => return,
        };
        if self.slots.is_empty() {
            self.slots.resize(SLOTS, Slot::default());
        }
        let s = &mut self.slots[Self::slot(address, size)];
        if s.buffer == 0 {
            self.filled += 1;
        }
        *s = Slot { address, size, buffer: index as u32 + 1, offset, gpu };
    }
}

/// `CMAC_CONSTANTS_ONCE`: read once, said once.
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::lmbsmall::on(&ON, "CMAC_CONSTANTS_ONCE", "a table's constant view is filled from title memory once a list")
}

/// Whether an ask for `size` bytes at `address` is one this file answers or keeps.
#[inline]
fn ours(address: u64, size: u32) -> bool {
    on() && !crate::pieces::holds(address, u64::from(size))
}

/// The scratch memory `list` already filled (will fill, at its close or submission) from
/// `size` bytes of title memory at `address`: buffer, offset, GPU address. None: the caller
/// cuts scratch memory and records the fill, then tells [`keep`].
#[inline]
pub(super) fn kept(memo: &mut Memo, list: &HostList, address: u64, size: u32) -> Option<(ID3D12Resource, u64, u64)> {
    if !ours(address, size) {
        return None;
    }
    memo.once.find(list.refresh_key(), address, size)
}

/// `list` recorded a fill of `size` bytes at `address` into its scratch memory at `offset` of
/// `buffer` (GPU address `gpu`): the answer for its next ask of the same bytes.
#[inline]
pub(super) fn keep(memo: &mut Memo, list: &HostList, address: u64, size: u32, buffer: &ID3D12Resource, offset: u64, gpu: u64) {
    if !ours(address, size) {
        return;
    }
    memo.once.keep(list.refresh_key(), address, size, buffer.as_raw() as usize, || buffer.clone(), offset, gpu);
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: u64 = 0x7ff6_0001_2340;

    fn kept() -> KeptOf<u32> {
        KeptOf::default()
    }

    #[test]
    fn the_same_bytes_under_the_same_stamp_get_the_first_answer() {
        let mut k = kept();
        let stamp = (5, 0);
        assert_eq!(k.find(stamp, A, 340), None, "nothing before the first fill");
        k.keep(stamp, A, 340, 0x1000, || 11, 0x200, 0x9000_0200);
        assert_eq!(k.find(stamp, A, 340), Some((11, 0x200, 0x9000_0200)));
        assert_eq!(k.find(stamp, A, 340), Some((11, 0x200, 0x9000_0200)), "and again");
        // Another address, or the same address with another size, is another fill.
        assert_eq!(k.find(stamp, A + 0x100, 340), None);
        assert_eq!(k.find(stamp, A, 336), None);
    }

    #[test]
    fn a_write_of_title_memory_or_another_list_ends_every_answer() {
        let mut k = kept();
        k.keep((5, 0), A, 340, 0x1000, || 11, 0x200, 0x9000_0200);
        k.keep((5, 0), A + 0x400, 64, 0x1000, || 11, 0x400, 0x9000_0400);
        // The list recorded a write of title memory: its count moved.
        assert_eq!(k.find((5, 1), A, 340), None);
        assert_eq!(k.find((5, 1), A + 0x400, 64), None);
        // And nothing comes back when the old stamp is asked again (it never is: the count only grows).
        assert_eq!(k.find((5, 0), A, 340), None);
        // Another list (a reset gives a new number).
        k.keep((5, 1), A, 340, 0x1000, || 11, 0x600, 0x9000_0600);
        assert_eq!(k.find((6, 1), A, 340), None);
        assert!(k.buffers.is_empty() && k.filled == 0);
    }

    #[test]
    fn clear_ends_every_answer_and_lets_the_buffers_go() {
        let mut k = kept();
        k.keep((5, 0), A, 340, 0x1000, || 11, 0x200, 0x9000_0200);
        k.clear();
        assert_eq!(k.find((5, 0), A, 340), None);
        assert!(k.buffers.is_empty());
        // Kept again afterwards.
        k.keep((5, 0), A, 340, 0x2000, || 12, 0, 0x9100_0000);
        assert_eq!(k.find((5, 0), A, 340), Some((12, 0, 0x9100_0000)));
    }

    #[test]
    fn a_count_is_taken_once_a_buffer_and_answers_name_their_own_buffer() {
        let mut k = kept();
        let mut counts = 0;
        for i in 0..40u64 {
            let (raw, buffer) = if i % 2 == 0 { (0x1000, 11) } else { (0x2000, 12) };
            k.keep((5, 0), A + i * 0x1000, 256, raw, || { counts += 1; buffer }, i * 256, 0x9000_0000 + i * 256);
        }
        assert_eq!(counts, 2, "one count a scratch buffer, not one an answer");
        for i in 0..40u64 {
            if let Some((buffer, offset, gpu)) = k.find((5, 0), A + i * 0x1000, 256) {
                assert_eq!(buffer, if i % 2 == 0 { 11 } else { 12 });
                assert_eq!((offset, gpu), (i * 256, 0x9000_0000 + i * 256));
            }
        }
    }

    #[test]
    fn a_later_answer_takes_the_place_and_never_answers_for_other_bytes() {
        let mut k = kept();
        // More answers than places: every one found is its own, the rest are simply not kept.
        let n = 4 * SLOTS as u64;
        for i in 0..n {
            k.keep((5, 0), A + i * 0x140, 320, 0x1000, || 11, i * 512, i);
        }
        let mut found = 0;
        for i in 0..n {
            if let Some((_, offset, gpu)) = k.find((5, 0), A + i * 0x140, 320) {
                assert_eq!((offset, gpu), (i * 512, i));
                found += 1;
            }
        }
        assert!(found > 0 && found <= SLOTS, "{found}");
        assert_eq!(k.filled, found);
    }

    #[test]
    fn past_the_buffers_kept_an_answer_is_not_kept() {
        let mut k = kept();
        for i in 0..BUFFERS as u64 + 3 {
            k.keep((5, 0), A + i * 0x1000, 256, 0x1000 + i as usize, || i as u32, 0, i);
        }
        assert_eq!(k.buffers.len(), BUFFERS);
        assert_eq!(k.find((5, 0), A + (BUFFERS as u64 + 1) * 0x1000, 256), None);
        assert_eq!(k.find((5, 0), A, 256), Some((0, 0, 0)));
    }

    /// The stamp moves at each event that ends an answer in More Better, and at ours.
    #[test]
    fn the_lists_stamp_moves_at_a_copy_at_work_that_may_write_and_at_a_copy_on_the_card() {
        let (list, _log) = crate::host::pix_test_support::mock_host_list();
        let start = list.refresh_key();
        assert_eq!(list.refresh_key(), start, "asking moves nothing");
        // A fill of the list's own scratch memory writes no title memory: the stamp stays, so
        // the second ask of the same bytes is answered from the first.
        let mut scratch = [0u8; 256];
        let source = [7u8; 256];
        list.defer_fill(scratch.as_mut_ptr(), source.as_ptr(), 256, crate::host::StepFrom::FillTable);
        assert_eq!(list.refresh_key(), start);
        // More Better's two events.
        let mut title = [0u8; 16];
        list.defer_copy(title.as_mut_ptr(), source.as_ptr(), 16, crate::host::StepFrom::CopyRegion);
        let after_copy = list.refresh_key();
        assert_ne!(after_copy, start);
        list.defer(|| {});
        let after_work = list.refresh_key();
        assert_ne!(after_work, after_copy);
        // Ours.
        list.copied_on_card();
        assert_ne!(list.refresh_key(), after_work);
        // Another list has another number.
        let (other, _log) = crate::host::pix_test_support::mock_host_list();
        assert_ne!(other.refresh_key().0, list.refresh_key().0);
    }
}
