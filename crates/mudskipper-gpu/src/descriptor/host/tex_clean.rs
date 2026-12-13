//! The texture cleaner's marks in the queue of textures picked by index
//! (`MUD_TEX_CLEANER`, `crate::texclean`; 2026-12-13): a slot whose memory a
//! write or the cleaner found changed has its look made due now, the look
//! the byte schedule makes (its bytes against the fingerprint of the
//! upload; uploaded again if they differ).

use super::{HostHeap, TextureQueue, Waiting, record_key};
use crate::texclean::Applied;

impl HostHeap {
    /// The record title slot `index` of `heap` holds now (0: none), as the
    /// cleaner keeps it with the slot's upload.
    pub(crate) fn texture_slot_record(heap: &crate::descriptor::Heap, index: u32) -> u64 {
        heap.handle(index).map_or(0, record_key)
    }

    /// Serves this heap's marks in `frame` (`crate::texclean::serve_marks`:
    /// at most so many a frame, the rest in the frames after): a slot that
    /// holds the record it was uploaded from has its look made due from
    /// `frame` (or the few frames a mark asks for); one out of the queue is
    /// put back as one waiting for its look at the step `last_look` (the byte
    /// schedule's last: found the same, it leaves the queue again as before).
    /// A slot that holds another record is forgotten. Returns how many looks
    /// were made due.
    pub(crate) fn texture_slots_cleaned(&self, heap: &crate::descriptor::Heap, frame: u64, last_look: u8) -> usize {
        crate::texclean::serve_marks(std::ptr::from_ref(self) as usize, frame, |m| {
            let index = m.key.1;
            let record = Self::texture_slot_record(heap, index);
            if record == 0 || record != m.record {
                crate::texclean::forget(m.key);
                return Applied::Stale;
            }
            let checked = (m.at, m.len, m.print, last_look, m.uploaded);
            self.textures.of(index).look_now(index, frame, frame + m.after, checked)
        })
    }
}

impl TextureQueue {
    /// Slot `index`'s memory was found changed (`crate::texclean`): in the
    /// queue, it is due by `due` (sooner, never later); out of it, it is put
    /// back as one uploaded whole that waits for a look at `due`, with what
    /// its upload noted (`checked`, as [`TextureQueue::recheck`] keeps it).
    fn look_now(&mut self, index: u32, frame: u64, due: u64, checked: (u64, u64, u64, u8, u64)) -> Applied {
        if let Some(w) = self.slots.get_mut(&index) {
            if w.due <= due {
                return Applied::Due;
            }
            w.due = due;
            return Applied::Sooner;
        }
        let write = self.next_write();
        let waiting = Waiting {
            due,
            written: frame,
            write,
            looks: 1,
            mapped: 0,
            checked,
            since: crate::host::now_ms(),
            waited: false,
            away: 0,
        };
        self.insert(index, waiting);
        Applied::PutBack
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A slot in the queue is made due sooner, never later; one out of it
    /// comes back as one waiting for its look, with what its upload noted.
    #[test]
    fn a_mark_makes_the_look_due_now() {
        let mut q = TextureQueue::default();
        q.written(7, 100, 100, false);
        let write = q.slots[&7].write;
        q.recheck(7, write, 140, (0x1000, 0x2000), 0xAB, 2, 90);
        assert_eq!(q.look_now(7, 120, 120, (0x1000, 0x2000, 0xAB, 4, 90)), Applied::Sooner);
        assert_eq!(q.slots[&7].due, 120);
        assert_eq!(q.checked(7), Some((0x1000, 0x2000, 0xAB, 2, 90)), "what the queue knew stays");
        assert_eq!(q.look_now(7, 121, 125, (0x1000, 0x2000, 0xAB, 4, 90)), Applied::Due);
        assert_eq!(q.slots[&7].due, 120);
        // Out of the queue: back, due, with the upload's fingerprint.
        assert_eq!(q.look_now(9, 130, 132, (0x3000, 0x100, 0xCD, 4, 60)), Applied::PutBack);
        assert_eq!(q.checked(9), Some((0x3000, 0x100, 0xCD, 4, 60)));
        assert!(q.due_by(9, 131).is_none() && q.due_by(9, 132).is_some());
        assert!(q.queued.may(9));
        // As any slot found the same at the last step: out again.
        let write = q.due_by(9, 132).unwrap();
        assert!(q.done(9, write));
        assert!(!q.slots.contains_key(&9));
    }
}
