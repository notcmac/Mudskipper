//! np-narrow (2026-12-27): a host list that did not close (`HostList::close_native`, Close's
//! E_INVALIDARG on the first world frame with `CMAC_AMD_TWIN_GLOBAL_NARROW` on, 8/8 tries
//! [measured, c2tg-result.md]) names itself, without the debug layer.
//!
//! - On any card (logging only, no behaviour change: the run ends there as before, `host::fail`):
//!   one ERROR line `host list did not close: ...` and the black box's `lists_not_closed` (759),
//!   with the code Close answered and how many lists did not close so far. Nothing runs while
//!   lists close: the failure branch alone.
//! - While `CMAC_AMD_TWIN_GLOBAL_NARROW` is on (an AMD card, [`on`]): each list also keeps the
//!   last [`KEPT`] global barriers of the title's calls recorded into it, with the twin mark
//!   `crate::barriers` gave each (narrowed or not), and (np-narrow review, 2026-12-27) the last
//!   [`KEPT`] texture barriers of those calls (sync, access, layout), so a refused texture
//!   barrier shows too ([`Ring`], cleared when the list opens); the line and the event's note
//!   list their fields. The host's own barriers (the twins' copy transitions) are not kept.
//!   Off, nothing is kept: a list's ring stays empty and no lock is taken ([`Ring::note`] and
//!   [`Ring::clear`] take the caller's reading of [`on`]).

use crate::amd_speed;
use crate::barriers::{Global, Texture};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// `lists_not_closed`: p0 the lists that did not close so far in the run (this one included); p1
/// the HRESULT Close answered (as u32); p2 `pack_u32x2(title globals, title texture barriers)` the
/// list recorded since it opened (while kept, else 0); p3 `pack_u32x2(globals listed, of them
/// narrowed twins)`. aux 1 while the ring is kept ([`on`]), else 0. The note: the line (the
/// texture barriers listed too).
pub const BB_LISTS_NOT_CLOSED: u16 = 759;

/// The globals a list keeps, its last; as many texture barriers.
pub const KEPT: usize = 16;

/// One kept global: its fields as recorded, and whether it is a narrowed twin global.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) sync: [u32; 2],
    pub(crate) access: [u32; 2],
    pub(crate) twin: bool,
}

/// One kept texture barrier: its fields as recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TextureEntry {
    pub(crate) sync: [u32; 2],
    pub(crate) access: [u32; 2],
    pub(crate) layout: [u32; 2],
}

/// Whether lists keep their last globals: `CMAC_AMD_TWIN_GLOBAL_NARROW` on (an AMD card).
#[inline]
pub(crate) fn on() -> bool {
    super::twin_narrow::on()
}

/// A list's last [`KEPT`] title globals and texture barriers ([`on`] only).
#[derive(Default)]
pub(crate) struct Ring {
    last: Mutex<Rings>,
}

#[derive(Default)]
struct Rings {
    globals: Last<Entry>,
    textures: Last<TextureEntry>,
}

struct Last<T> {
    entries: Vec<T>,
    next: usize,
    seen: u64,
}

impl<T> Default for Last<T> {
    fn default() -> Self {
        Self { entries: Vec::new(), next: 0, seen: 0 }
    }
}

impl<T: Copy> Last<T> {
    fn push(&mut self, e: T) {
        if self.entries.len() < KEPT {
            self.entries.push(e);
        } else {
            self.entries[self.next] = e;
        }
        self.next = (self.next + 1) % KEPT;
        self.seen += 1;
    }

    /// Oldest first.
    fn in_order(&self) -> Vec<T> {
        if self.entries.len() < KEPT {
            return self.entries.clone();
        }
        let mut out = self.entries[self.next..].to_vec();
        out.extend_from_slice(&self.entries[..self.next]);
        out
    }
}

/// What a ring kept: its globals and texture barriers, oldest first, and how many of each the
/// list recorded since it opened.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Kept {
    pub(crate) globals: Vec<Entry>,
    pub(crate) textures: Vec<TextureEntry>,
    pub(crate) globals_seen: u64,
    pub(crate) textures_seen: u64,
}

impl Ring {
    fn lock(&self) -> std::sync::MutexGuard<'_, Rings> {
        self.last.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One title call's globals as recorded, each with its twin mark (`twin`, missing marks
    /// false), and its texture barriers; only while `on` (the caller's reading of [`on`]): off,
    /// nothing is kept and no lock is taken.
    pub(crate) fn note(&self, on: bool, globals: &[Global], twin: &[bool], textures: &[Texture]) {
        if !on || (globals.is_empty() && textures.is_empty()) {
            return;
        }
        let mut last = self.lock();
        for (i, g) in globals.iter().enumerate() {
            last.globals.push(Entry { sync: g.sync, access: g.access, twin: twin.get(i).copied().unwrap_or(false) });
        }
        for t in textures {
            last.textures.push(TextureEntry { sync: t.sync, access: t.access, layout: t.layout });
        }
    }

    /// The list opened again: nothing of its last recording; only while `on` (as [`Ring::note`]).
    pub(crate) fn clear(&self, on: bool) {
        if on {
            *self.lock() = Rings::default();
        }
    }

    /// What the ring kept.
    pub(crate) fn last(&self) -> Kept {
        let last = self.lock();
        Kept {
            globals: last.globals.in_order(),
            textures: last.textures.in_order(),
            globals_seen: last.globals.seen,
            textures_seen: last.textures.seen,
        }
    }
}

static LISTS: AtomicU64 = AtomicU64::new(0);

/// A list's Close answered `code`: the line (returned, for the caller's failure text) and the
/// event. Any card; `ring` is empty unless [`on`].
#[cold]
pub(crate) fn failed(ring: &Ring, code: i32) -> String {
    let lists = LISTS.fetch_add(1, Relaxed) + 1;
    let kept = ring.last();
    let on = on();
    let text = line(lists, code, &kept, on);
    tracing::error!("{text}");
    if mudskipper_blackbox::running() {
        amd_speed::event_note(BB_LISTS_NOT_CLOSED, u16::from(on), words(lists, code, &kept), &text);
    }
    text
}

/// `lists_not_closed` (759)'s four words. Pure.
pub(crate) fn words(lists: u64, code: i32, kept: &Kept) -> [u64; 4] {
    use mudskipper_blackbox::payload::pack_u32x2;
    let twins = kept.globals.iter().filter(|e| e.twin).count() as u64;
    [
        lists,
        u64::from(code as u32),
        pack_u32x2(kept.globals_seen, kept.textures_seen),
        pack_u32x2(kept.globals.len() as u64, twins),
    ]
}

/// The line. Pure.
pub(crate) fn line(lists: u64, code: i32, kept: &Kept, on: bool) -> String {
    let mut text = format!("host list did not close: Close answered {:#010x} (list {lists} of the run)", code as u32);
    if !on {
        text.push_str("; its barriers are not kept (CMAC_AMD_TWIN_GLOBAL_NARROW off)");
        return text;
    }
    text.push_str(&format!("; its last {} of {} title globals, oldest first:", kept.globals.len(), kept.globals_seen));
    for e in &kept.globals {
        text.push_str(&format!(
            " [sync {:#x}->{:#x} access {:#x}->{:#x}{}]",
            e.sync[0],
            e.sync[1],
            e.access[0],
            e.access[1],
            if e.twin { " narrowed twin" } else { "" }
        ));
    }
    text.push_str(&format!("; its last {} of {} title texture barriers, oldest first:", kept.textures.len(), kept.textures_seen));
    for t in &kept.textures {
        text.push_str(&format!(
            " [sync {:#x}->{:#x} access {:#x}->{:#x} layout {}->{}]",
            t.sync[0], t.sync[1], t.access[0], t.access[1], t.layout[0], t.layout[1]
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(n: u32) -> Global {
        Global { sync: [n, n + 1], access: [n + 2, n + 3] }
    }

    fn t(n: u32) -> Texture {
        crate::barriers::test_texture([n, n + 1], [n + 2, n + 3], [n + 4, n + 5], [0; 6])
    }

    #[test]
    fn the_ring_keeps_the_last_in_order_with_marks() {
        let ring = Ring::default();
        assert_eq!(ring.last(), Kept::default());
        let globals: Vec<Global> = (0..20).map(|i| g(i * 4)).collect();
        // The marks shorter than the globals: the rest unmarked.
        ring.note(true, &globals[..3], &[false, true], &[]);
        let kept = ring.last();
        assert_eq!((kept.globals_seen, kept.textures_seen), (3, 0));
        assert_eq!(kept.globals.iter().map(|e| e.twin).collect::<Vec<_>>(), vec![false, true, false]);
        assert_eq!(kept.globals[1], Entry { sync: [4, 5], access: [6, 7], twin: true });
        ring.note(true, &globals[3..], &[], &[]);
        let kept = ring.last();
        assert_eq!(kept.globals_seen, 20);
        assert_eq!(kept.globals.len(), KEPT);
        assert_eq!(kept.globals[0].sync[0], 4 * 4);
        assert_eq!(kept.globals[KEPT - 1].sync[0], 19 * 4);
        ring.clear(true);
        assert_eq!(ring.last(), Kept::default());
    }

    /// Review finding 4: a call's texture barriers are kept beside its globals, in their own ring
    /// of [`KEPT`], oldest first, also from a call with no global.
    #[test]
    fn the_ring_keeps_the_last_texture_barriers() {
        let ring = Ring::default();
        let textures: Vec<Texture> = (0..20).map(|i| t(i * 8)).collect();
        ring.note(true, &[], &[], &textures[..2]);
        let kept = ring.last();
        assert_eq!((kept.globals_seen, kept.textures_seen), (0, 2));
        assert_eq!(kept.textures[1], TextureEntry { sync: [8, 9], access: [10, 11], layout: [12, 13] });
        ring.note(true, &[g(0)], &[true], &textures[2..]);
        let kept = ring.last();
        assert_eq!((kept.globals_seen, kept.textures_seen), (1, 20));
        assert_eq!(kept.textures.len(), KEPT);
        assert_eq!(kept.textures[0].sync[0], 4 * 8);
        assert_eq!(kept.textures[KEPT - 1].sync[0], 19 * 8);
        assert_eq!(kept.globals, vec![Entry { sync: [0, 1], access: [2, 3], twin: true }]);
    }

    /// Review finding 5: off (the switch's reading false), a note keeps nothing and a clear leaves
    /// what is there; the gates `title_groups` and `HostList::open` pass it through.
    #[test]
    fn off_the_ring_keeps_nothing() {
        let ring = Ring::default();
        ring.note(false, &[g(0), g(4)], &[true, false], &[t(0)]);
        assert_eq!(ring.last(), Kept::default());
        ring.note(true, &[g(0)], &[], &[t(0)]);
        let before = ring.last();
        ring.clear(false);
        assert_eq!(ring.last(), before);
    }

    #[test]
    fn words_of_a_failed_close() {
        assert!(amd_speed::plan_code(BB_LISTS_NOT_CLOSED));
        let kept = Kept {
            globals: vec![Entry { sync: [1, 2], access: [3, 4], twin: true }, Entry { sync: [1, 2], access: [0, 0], twin: false }],
            textures: vec![TextureEntry { sync: [1, 2], access: [3, 4], layout: [5, 6] }],
            globals_seen: 40,
            textures_seen: 7,
        };
        let e_invalidarg = 0x8007_0057u32 as i32;
        assert_eq!(words(3, e_invalidarg, &kept), [3, 0x8007_0057, 40 | 7 << 32, 2 | 1 << 32]);
        assert_eq!(words(1, e_invalidarg, &Kept::default()), [1, 0x8007_0057, 0, 0]);
    }

    /// Off another card the ring is never kept (the switch is AMD's).
    #[test]
    fn off_amd_no_ring_is_kept() {
        amd_speed::test_card(false, || {
            assert!(!on());
            let ring = Ring::default();
            ring.note(on(), &[g(0)], &[true], &[t(0)]);
            assert_eq!(ring.last(), Kept::default());
        });
    }
}
