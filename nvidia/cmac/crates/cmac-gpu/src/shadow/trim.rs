//! The card's copies of title buffers as the trimmer by age lets them go
//! (`crate::cardmem::trim`, `CMAC_VRAM_TRIM`).
//!
//! The next ask for a buffer whose copy went makes another and fills it from
//! title memory, as the first ask for any buffer does ([`super::lookup`]);
//! the table's change is told as when a copy is replaced
//! (`descriptor::stage::changed`: staged views and the draw states' answers of
//! that memory are made again).
//!
//! From LARP More Better v0.8.1 (commit 82a3657, GPL-3.0-or-later),
//! `crates/larp-gpu/src/shadow.rs` (`trim_offer`, `trim_let_go`,
//! `made_again_whole`, `copy_held`). 2026-12-22.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::{BUFFERS, OPENED, Shadow};
use crate::cardmem::trim::{Candidate, Gone, Kind, made_again};

/// Whether title memory alone makes the copy again as it is: a mirrored title
/// buffer with a side on the card, for which no shader write was ever declared
/// (`before` is made at the first), with nothing on its way in or back.
fn from_title_memory(s: &Shadow) -> bool {
    let Some(card) = &s.card else { return false };
    if s.owned || s.window || s.taken || s.pieces || s.fed || s.uploaded.is_some() || s.readback.is_some() {
        return false;
    }
    !card.has_dirty.load(Ordering::Acquire)
        && !card.has_sent.load(Ordering::Acquire)
        && s.pending.try_lock().is_ok_and(|p| p.is_empty())
        && card.before.try_lock().is_ok_and(|b| b.is_none())
}

/// Whether anything beside the table has it: a list not reset since it used
/// the copy or an answer a draw state keeps (the count of `s`), a descriptor
/// slot that views its buffer (the buffer's own count).
fn held(s: &Arc<Shadow>) -> bool {
    Arc::strong_count(s) > 1 || crate::host::references(&s.buffer) > 1
}

/// The bytes the card has for it.
fn bytes(s: &Shadow) -> u64 {
    s.card.as_ref().map_or(0, |c| c.size)
}

/// The copies idle for `ms` and `frames`; none while the table is open for a
/// change.
pub(crate) fn offer(ms: u64, frames: u64, out: &mut Vec<Candidate>) {
    let Ok(table) = BUFFERS.try_read() else { return };
    let first = out.len();
    for (key, entry) in table.iter() {
        let Some(s) = &entry.shadow else { continue };
        let used = s.used.load(Ordering::Acquire);
        if s.card.is_none() || !crate::host::long_ago(used, ms, frames) || !from_title_memory(s) {
            continue;
        }
        out.push(Candidate {
            kind: Kind::Buffer,
            key: [key.0, key.1 as u64],
            used,
            bytes: bytes(s),
            held: held(s),
            back: false,
        });
    }
    drop(table);
    let came_back = CAME_BACK.lock().unwrap_or_else(|e| e.into_inner());
    if !came_back.is_empty() {
        for c in &mut out[first..] {
            c.back = came_back.get(&c.key[0]).is_some_and(|&at| at == 0);
        }
    }
}

/// The `chosen` that are still unused leave the table, under its write lock
/// (no ask finds a copy meanwhile): freed by the caller, with the lock let go.
pub(crate) fn let_go(chosen: &[Candidate]) -> Gone {
    let mut gone = Gone::none();
    let mut went: Vec<(u64, Arc<Shadow>)> = Vec::new();
    {
        let Ok(mut table) = BUFFERS.try_write() else { return gone };
        // (As `super::buffers_mut`: no thread's kept answer holds from here.)
        OPENED.fetch_add(1, Ordering::Release);
        for c in chosen {
            let key = (c.key[0], c.key[1] as usize);
            let Some(entry) = table.get_mut(&key) else { continue };
            let unused = entry
                .shadow
                .as_ref()
                .is_some_and(|s| s.used.load(Ordering::Acquire) == c.used && from_title_memory(s) && !held(s));
            if !unused {
                continue;
            }
            if let Some(s) = entry.shadow.take() {
                crate::descriptor::stage::changed(key.0, entry.end);
                went.push((key.0, s));
            }
        }
    }
    if went.is_empty() {
        return gone;
    }
    let now = crate::host::moment().max(1);
    {
        let mut back = CAME_BACK.lock().unwrap_or_else(|e| e.into_inner());
        if back.len() + went.len() > MOST {
            back.clear();
        }
        back.extend(went.iter().map(|&(start, _)| (start, now)));
        REMEMBERED.store(back.len(), Ordering::Relaxed);
    }
    for (start, s) in went {
        tracing::debug!(
            start = format_args!("{start:#x}"),
            len = s.len,
            "card memory: an idle title buffer's copy let go, held by no list and no slot"
        );
        gone.push(bytes(&s), s);
    }
    gone
}

/// The most title buffers remembered; more empty the record.
const MOST: usize = 4096;
/// By start address, when the trimmer let its copy go (at least 1); 0: made
/// again since.
static CAME_BACK: Mutex<BTreeMap<u64, u64>> = Mutex::new(BTreeMap::new());
/// How many, for [`made`] to ask with no lock.
static REMEMBERED: AtomicUsize = AtomicUsize::new(0);

/// A title buffer's copy at `start` was made ([`super::lookup`]).
pub(super) fn made(start: u64) {
    if REMEMBERED.load(Ordering::Relaxed) == 0 {
        return;
    }
    let mut back = CAME_BACK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(at) = back.get_mut(&start).filter(|at| **at != 0) {
        made_again(Kind::Buffer, *at);
        *at = 0;
    }
}

/// A use of a title buffer's copy: noted while there is a trimmer, where it
/// is one that may be let go.
pub(super) fn used(s: &Shadow) {
    if s.card.is_some() && crate::cardmem::trim::on() {
        crate::host::note_used(&s.used);
    }
}
