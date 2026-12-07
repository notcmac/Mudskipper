//! The descriptor view mirror (`MUD_VIEW_MIRROR=1`; off by default, and
//! with it off nothing here does anything). After larp's
//! `LARP_OPT_VIEW_MIRROR` (`larp-gpu/src/perf_flags.rs`, its
//! `descriptor/host.rs` `strides_held` and `null_kind`), on Mudskipper's own
//! view heaps:
//!
//! - **The table of strides, addresses and sizes.** Each write of a title
//!   slot ([`HostHeap::note_buffer`]) wrote the slot's four words (stride
//!   and kind, address low and high, size) into the table's write-combined
//!   mapping, and again into its twin in the card's memory where there is
//!   one: eight stores across the bus, mostly the same words as before. A
//!   copy of the words in the PC's memory says whether they changed; only
//!   then are they written. The table starts zeroed, and so does the copy.
//!   `note_buffer` is the only writer of a title slot's words, under the
//!   slot's lock, so the copy is always what the table holds.
//! - **Null views written again.** A title slot whose view cannot be made
//!   yet is made a null view of the view's kind (`null_for`) and copied into
//!   the heap. The same slot is often made the same null view again. A
//!   byte per title slot says which null view ([`null_key`]) the slot was
//!   last given here; if it holds that one already, neither the view nor its
//!   copy into the heap is made. Every other write of a title slot forgets
//!   it: the copy into the heap ([`HostHeap::copy_to`], `copy_from`), a view
//!   made in place (`HostHeap::at` without a staging slot) and the ranges
//!   copied whole (`null_range`, `template_copy`). The byte is noted only
//!   where the write went through this thread's staging slot, under the
//!   slot's lock, as every write of a title slot is.
//!
//! The same on AMD and NVIDIA cards: it leaves out writes of bytes the heap
//! or the table holds already.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

use super::{HostHeap, View, staged};

/// Whether it is on (`MUD_VIEW_MIRROR=1`). Read once.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("MUD_VIEW_MIRROR").is_some_and(|v| v == "1");
        if on {
            tracing::info!("descriptor view mirror: on, unchanged table words and null views written again are left out (MUD_VIEW_MIRROR)");
        }
        on
    })
}

/// Of a view heap's title slots: the table's words and the null view each
/// holds, as last written.
pub(super) struct Mirror {
    /// Per title slot below `SLOT_STRIDES_COUNT`: stride and kind with the
    /// size above them, and the address.
    table: Box<[[AtomicU64; 2]]>,
    /// Per title slot: the [`null_key`] of the null view it holds; 0: not
    /// known to hold one.
    nulls: Box<[AtomicU8]>,
}

/// Table writes left out, null views left out (counted).
static LEFT_OUT: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

impl Mirror {
    /// A view heap's (`count` title slots); `None` with the mirror off and
    /// for sampler heaps.
    pub(super) fn new(count: u32, sampler: bool) -> Option<Mirror> {
        if sampler || !on() {
            return None;
        }
        let tabled = count.min(mudskipper_shader::emit::SLOT_STRIDES_COUNT) as usize;
        Some(Mirror {
            table: (0..tabled).map(|_| [AtomicU64::new(0), AtomicU64::new(0)]).collect(),
            nulls: (0..count).map(|_| AtomicU8::new(0)).collect(),
        })
    }

    /// Whether title slot `index`'s table words are to be written: they are
    /// not `words` already. Noted as written. (Under the slot's lock.)
    fn table_differs(&self, index: u32, words: [u64; 2]) -> bool {
        let Some(held) = self.table.get(index as usize) else {
            return true;
        };
        if held[0].load(Relaxed) == words[0] && held[1].load(Relaxed) == words[1] {
            if LEFT_OUT[0].fetch_add(1, Relaxed) == 0 {
                tracing::info!(index, "descriptor view mirror: the first table words left as they were (MUD_VIEW_MIRROR)");
            }
            return false;
        }
        held[0].store(words[0], Relaxed);
        held[1].store(words[1], Relaxed);
        true
    }

    fn forget(&self, index: u32) {
        if let Some(key) = self.nulls.get(index as usize)
            && key.load(Relaxed) != 0
        {
            key.store(0, Relaxed);
        }
    }
}

/// The table words of a slot: stride and kind (`low`), the view's size above
/// them, and its address.
pub(super) fn table_words(low: u32, size: u32, address: u64) -> [u64; 2] {
    [u64::from(low) | u64::from(size) << 32, address]
}

/// Which null view `null_for` makes for `view` (`is_buffer`: whether a
/// resource is a buffer): views with the same key get the same descriptor.
/// 0: none said (the mirror leaves such a slot alone).
pub(super) fn null_key(view: &View, is_buffer: impl Fn(usize) -> bool) -> u8 {
    // An unordered null view: of a buffer, or of a texture of the title's
    // dimension (`null_uav_desc`, which reads nothing else).
    let unordered = |buffer: bool, dimension: Option<u32>| match (buffer, dimension) {
        (true, _) => 0x10,
        (false, None) => 0x20,
        (false, Some(d)) if d < 0x20 => 0x20 | d as u8,
        _ => 0,
    };
    // `null_like`: a null texture view of the title's dimension, else the
    // plain null view.
    let like = |dimension: u32| if (2..=10).contains(&dimension) { 0x40 | dimension as u8 } else { 0x01 };
    match view {
        View::Unordered(r, _, desc) => unordered(is_buffer(*r) || desc.is_some_and(|d| d[1] == 1), desc.map(|d| d[1])),
        View::Placed(true, resource, desc) => unordered(resource[0] == 1, Some(desc[1])),
        View::Shader(r, desc) if is_buffer(*r) || desc.is_some_and(|d| d[1] == 1) => 0x02,
        View::Placed(false, resource, _) if resource[0] == 1 => 0x02,
        View::Shader(_, Some(desc)) => like(desc[1]),
        View::Placed(false, _, desc) => like(desc[1]),
        View::Constant(..) => 0x03,
        _ => 0x01,
    }
}

impl HostHeap {
    /// Whether title slot `index`'s table words are to be written (always,
    /// with the mirror off).
    pub(super) fn mirror_table(&self, index: u32, words: [u64; 2]) -> bool {
        self.view_mirror.as_ref().is_none_or(|m| m.table_differs(index, words))
    }

    /// Title slot `index` is to be made the null view `null_for` makes of
    /// `view`: `None` without the mirror (or where the write would not go
    /// through this thread's staging slot); `Some((key, true))` if it holds
    /// that view already and is left as it is; `Some((key, false))` to make
    /// it, and then [`HostHeap::mirror_nulled`].
    pub(super) fn mirror_null(&self, index: u32, view: &View) -> Option<(u8, bool)> {
        let mirror = self.view_mirror.as_ref()?;
        let held = mirror.nulls.get(index as usize)?;
        if staged(false, 0).is_none() || crate::rt::slots::held(index) {
            return None;
        }
        let key = null_key(view, |r| crate::resource::buffer_bytes(r as crate::object::This).is_some());
        if key == 0 {
            return None;
        }
        let shown = held.load(Relaxed) == key;
        if shown && LEFT_OUT[1].fetch_add(1, Relaxed) == 0 {
            tracing::info!(index, "descriptor view mirror: the first null view left as it was (MUD_VIEW_MIRROR)");
        }
        Some((key, shown))
    }

    /// Title slot `index` was made the null view `key` now
    /// ([`HostHeap::mirror_null`]).
    pub(super) fn mirror_nulled(&self, index: u32, key: u8) {
        if let Some(held) = self.view_mirror.as_ref().and_then(|m| m.nulls.get(index as usize)) {
            held.store(key, Relaxed);
        }
    }

    /// Slot `index` is written otherwise: what it holds is not known.
    pub(super) fn mirror_forget(&self, index: u32) {
        if let Some(m) = &self.view_mirror {
            m.forget(index);
        }
    }

    /// As [`HostHeap::mirror_forget`], for slots `first..first + n`.
    pub(super) fn mirror_forget_range(&self, first: u32, n: u32) {
        if let Some(m) = &self.view_mirror {
            let end = first.saturating_add(n).min(m.nulls.len() as u32);
            for index in first..end {
                m.forget(index);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mirror(count: u32) -> Mirror {
        Mirror {
            table: (0..count).map(|_| [AtomicU64::new(0), AtomicU64::new(0)]).collect(),
            nulls: (0..count).map(|_| AtomicU8::new(0)).collect(),
        }
    }

    /// The table starts zeroed: zero words are there already; a change is
    /// written once, and a change back written again.
    #[test]
    fn table_words_are_written_only_when_they_change() {
        let m = mirror(4);
        assert!(!m.table_differs(1, [0, 0]));
        let words = table_words(16, 4096, 0x1234_5678_9000);
        assert!(m.table_differs(1, words));
        assert!(!m.table_differs(1, words));
        assert!(m.table_differs(1, table_words(16, 8192, 0x1234_5678_9000)), "another size");
        assert!(m.table_differs(1, table_words(16, 8192, 0x1234_5678_A000)), "another address");
        assert!(m.table_differs(1, [0, 0]), "back to nothing");
        assert!(!m.table_differs(2, [0, 0]), "slots are apart");
        assert!(m.table_differs(9, [0, 0]), "past the mirror: always written");
    }

    #[test]
    fn table_words_keep_the_size_above_the_stride() {
        assert_eq!(table_words(0x8000_0010, 0xFFFF_FFFC, 7), [0xFFFF_FFFC_8000_0010, 7]);
    }

    #[test]
    fn a_forgotten_slot_holds_no_known_null() {
        let m = mirror(2);
        m.nulls[1].store(0x02, Relaxed);
        m.forget(1);
        assert_eq!(m.nulls[1].load(Relaxed), 0);
        m.forget(7);
    }

    /// Views `null_for` makes the same null view of share a key; those it
    /// makes another of do not.
    #[test]
    fn null_keys_follow_the_null_view_made() {
        let buffer = |r: usize| r == 1;
        let mut tex2d = [0u32; 10];
        tex2d[1] = 4;
        let mut cube = [0u32; 10];
        cube[1] = 9;
        let mut buf = [0u32; 10];
        buf[1] = 1;
        let mut none = [0u32; 10];
        none[1] = 0;
        // Shader views of buffers: the null buffer view, however described.
        assert_eq!(null_key(&View::Shader(1, None), buffer), 0x02);
        assert_eq!(null_key(&View::Shader(2, Some(buf)), buffer), 0x02);
        let mut placed_buffer = [0u32; 14];
        placed_buffer[0] = 1;
        assert_eq!(null_key(&View::Placed(false, placed_buffer, [0; 16]), buffer), 0x02);
        // Textures: by dimension; no description or an unknown one, the plain null view.
        assert_eq!(null_key(&View::Shader(2, Some(tex2d)), buffer), 0x44);
        assert_eq!(null_key(&View::Shader(2, Some(cube)), buffer), 0x49);
        assert_eq!(null_key(&View::Shader(2, Some(none)), buffer), 0x01);
        assert_eq!(null_key(&View::Shader(2, None), buffer), 0x01);
        let mut placed_desc = [0u32; 16];
        placed_desc[1] = 9;
        assert_eq!(null_key(&View::Placed(false, [0; 14], placed_desc), buffer), 0x49);
        // Unordered: buffer, else by dimension.
        assert_eq!(null_key(&View::Unordered(1, 0, None), buffer), 0x10);
        assert_eq!(null_key(&View::Unordered(2, 0, Some(buf)), buffer), 0x10);
        assert_eq!(null_key(&View::Unordered(2, 0, None), buffer), 0x20);
        assert_eq!(null_key(&View::Unordered(2, 0, Some(tex2d)), buffer), 0x24);
        let mut far = [0u32; 10];
        far[1] = 0x40;
        assert_eq!(null_key(&View::Unordered(2, 0, Some(far)), buffer), 0, "past the keys: left alone");
        assert_eq!(null_key(&View::Placed(true, placed_buffer, [0; 16]), buffer), 0x10);
        assert_eq!(null_key(&View::Placed(true, [0; 14], placed_desc), buffer), 0x29);
        assert_eq!(null_key(&View::Constant(0x1000, 256), buffer), 0x03);
        // The keys of different null views differ.
        let keys = [0x01, 0x02, 0x03, 0x10, 0x20, 0x24, 0x29, 0x44, 0x49];
        for (i, a) in keys.iter().enumerate() {
            assert!(!keys[i + 1..].contains(a));
        }
    }
}
