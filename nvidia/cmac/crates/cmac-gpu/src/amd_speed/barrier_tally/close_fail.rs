//! np-narrow (2026-12-27): a host list that did not close (`HostList::close_native`, Close's
//! E_INVALIDARG on the first world frame with `CMAC_AMD_TWIN_GLOBAL_NARROW` on, 8/8 tries
//! [measured, c2tg-result.md]) names itself, without the debug layer.
//!
//! - On any card (logging only, no behaviour change: the run ends there as before, `host::fail`):
//!   one ERROR line `host list did not close: ...` and the black box's `lists_not_closed` (759),
//!   with the code Close answered and how many lists did not close so far. Nothing runs while
//!   lists close: the failure branch alone.
//! - While `CMAC_AMD_TWIN_GLOBAL_NARROW` is on (an AMD card, [`on`]): each list also keeps the
//!   last [`KEPT`] global barriers of the title's calls recorded into it ([`Ring`], cleared when
//!   the list opens), with the twin mark `crate::barriers` gave each (narrowed or not), and the
//!   line and the event's note list their fields. Off, nothing is kept: a list's ring stays empty
//!   and no lock is taken.

use crate::amd_speed;
use crate::barriers::Global;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// `lists_not_closed`: p0 the lists that did not close so far in the run (this one included); p1
/// the HRESULT Close answered (as u32); p2 the title globals the list recorded since it opened
/// (while kept, else 0); p3 `pack_u32x2(globals listed, of them narrowed twins)`. aux 1 while the
/// ring is kept ([`on`]), else 0. The note: the line.
pub const BB_LISTS_NOT_CLOSED: u16 = 759;

/// The globals a list keeps, its last.
pub const KEPT: usize = 16;

/// One kept global: its fields as recorded, and whether it is a narrowed twin global.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) sync: [u32; 2],
    pub(crate) access: [u32; 2],
    pub(crate) twin: bool,
}

/// Whether lists keep their last globals: `CMAC_AMD_TWIN_GLOBAL_NARROW` on (an AMD card).
#[inline]
pub(crate) fn on() -> bool {
    super::twin_narrow::on()
}

/// A list's last [`KEPT`] title globals ([`on`] only).
#[derive(Default)]
pub(crate) struct Ring {
    last: Mutex<Last>,
}

#[derive(Default)]
struct Last {
    entries: Vec<Entry>,
    next: usize,
    seen: u64,
}

impl Last {
    fn push(&mut self, e: Entry) {
        if self.entries.len() < KEPT {
            self.entries.push(e);
        } else {
            self.entries[self.next] = e;
        }
        self.next = (self.next + 1) % KEPT;
        self.seen += 1;
    }

    /// Oldest first.
    fn in_order(&self) -> Vec<Entry> {
        if self.entries.len() < KEPT {
            return self.entries.clone();
        }
        let mut out = self.entries[self.next..].to_vec();
        out.extend_from_slice(&self.entries[..self.next]);
        out
    }
}

impl Ring {
    fn lock(&self) -> std::sync::MutexGuard<'_, Last> {
        self.last.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One title call's globals as recorded, each with its twin mark (`twin`, missing marks false).
    pub(crate) fn note(&self, globals: &[Global], twin: &[bool]) {
        if globals.is_empty() {
            return;
        }
        let mut last = self.lock();
        for (i, g) in globals.iter().enumerate() {
            last.push(Entry { sync: g.sync, access: g.access, twin: twin.get(i).copied().unwrap_or(false) });
        }
    }

    /// The list opened again: nothing of its last recording.
    pub(crate) fn clear(&self) {
        *self.lock() = Last::default();
    }

    /// The kept globals, oldest first, and how many the list recorded since it opened.
    pub(crate) fn last(&self) -> (Vec<Entry>, u64) {
        let last = self.lock();
        (last.in_order(), last.seen)
    }
}

static LISTS: AtomicU64 = AtomicU64::new(0);

/// A list's Close answered `code`: the line (returned, for the caller's failure text) and the
/// event. Any card; `ring` is empty unless [`on`].
#[cold]
pub(crate) fn failed(ring: &Ring, code: i32) -> String {
    let lists = LISTS.fetch_add(1, Relaxed) + 1;
    let (entries, seen) = ring.last();
    let kept = on();
    let text = line(lists, code, &entries, seen, kept);
    tracing::error!("{text}");
    if mudskipper_blackbox::running() {
        amd_speed::event_note(BB_LISTS_NOT_CLOSED, u16::from(kept), words(lists, code, &entries, seen), &text);
    }
    text
}

/// `lists_not_closed` (759)'s four words. Pure.
pub(crate) fn words(lists: u64, code: i32, entries: &[Entry], seen: u64) -> [u64; 4] {
    use mudskipper_blackbox::payload::pack_u32x2;
    let twins = entries.iter().filter(|e| e.twin).count() as u64;
    [lists, u64::from(code as u32), seen, pack_u32x2(entries.len() as u64, twins)]
}

/// The line. Pure.
pub(crate) fn line(lists: u64, code: i32, entries: &[Entry], seen: u64, kept: bool) -> String {
    let mut text = format!("host list did not close: Close answered {:#010x} (list {lists} of the run)", code as u32);
    if !kept {
        text.push_str("; its globals are not kept (CMAC_AMD_TWIN_GLOBAL_NARROW off)");
        return text;
    }
    text.push_str(&format!("; its last {} of {seen} title globals, oldest first:", entries.len()));
    for e in entries {
        text.push_str(&format!(
            " [sync {:#x}->{:#x} access {:#x}->{:#x}{}]",
            e.sync[0],
            e.sync[1],
            e.access[0],
            e.access[1],
            if e.twin { " narrowed twin" } else { "" }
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

    #[test]
    fn the_ring_keeps_the_last_in_order_with_marks() {
        let ring = Ring::default();
        assert_eq!(ring.last(), (vec![], 0));
        let globals: Vec<Global> = (0..20).map(|i| g(i * 4)).collect();
        // The marks shorter than the globals: the rest unmarked.
        ring.note(&globals[..3], &[false, true]);
        let (entries, seen) = ring.last();
        assert_eq!(seen, 3);
        assert_eq!(entries.iter().map(|e| e.twin).collect::<Vec<_>>(), vec![false, true, false]);
        assert_eq!(entries[1], Entry { sync: [4, 5], access: [6, 7], twin: true });
        ring.note(&globals[3..], &[]);
        let (entries, seen) = ring.last();
        assert_eq!(seen, 20);
        assert_eq!(entries.len(), KEPT);
        assert_eq!(entries[0].sync[0], 4 * 4);
        assert_eq!(entries[KEPT - 1].sync[0], 19 * 4);
        ring.clear();
        assert_eq!(ring.last(), (vec![], 0));
    }

    #[test]
    fn words_of_a_failed_close() {
        assert!(amd_speed::plan_code(BB_LISTS_NOT_CLOSED));
        let entries = [Entry { sync: [1, 2], access: [3, 4], twin: true }, Entry { sync: [1, 2], access: [0, 0], twin: false }];
        let e_invalidarg = 0x8007_0057u32 as i32;
        assert_eq!(words(3, e_invalidarg, &entries, 40), [3, 0x8007_0057, 40, 2 | 1 << 32]);
        assert_eq!(words(1, e_invalidarg, &[], 0), [1, 0x8007_0057, 0, 0]);
    }

    /// Off another card the ring is never kept (the switch is AMD's).
    #[test]
    fn off_amd_no_ring_is_kept() {
        amd_speed::test_card(false, || assert!(!on()));
    }
}
