//! The kept mip textures as the trimmer by age lets them go
//! (`crate::cardmem::trim`, `CMAC_VRAM_TRIM`), and which of those were asked
//! for again.
//!
//! From LARP More Better v0.8.1 (commit 82a3657, GPL-3.0-or-later),
//! `crates/larp-gpu/src/mips.rs` (`trim_offer`, `trim_let_go`,
//! `trimmed_recent`). 2026-12-22.

use std::collections::HashMap;
use std::sync::Arc;

use super::{MIPS, Name, Store, Stored};
use crate::cardmem::trim::{Candidate, Gone, Kind, made_again};

/// The most names remembered; one more empties the record.
const MOST: usize = 2048;

/// The names the trimmer let go, by when (`crate::host::moment`, at least 1);
/// 0: asked for again since, not made again yet.
#[derive(Default)]
pub(super) struct Names(HashMap<Name, u64>);

impl Names {
    /// A change asks for `name`, which the store has not.
    pub(super) fn asked(&mut self, name: Name) {
        if let Some(at) = self.0.get_mut(&name).filter(|at| **at != 0) {
            made_again(Kind::Mips, *at);
            *at = 0;
        }
    }

    /// A texture of `name` enters the store: whether the trimmer let one of
    /// the name go before.
    pub(super) fn made(&mut self, name: Name) -> bool {
        match self.0.remove(&name) {
            Some(0) => true,
            Some(at) => {
                made_again(Kind::Mips, at);
                true
            }
            None => false,
        }
    }

    fn went(&mut self, name: Name, at: u64) {
        if self.0.len() >= MOST {
            self.0.clear();
        }
        self.0.insert(name, at.max(1));
    }
}

/// Whether nothing but the store has a use for `s`: no handle shows it, no
/// queued copy, registry entry or change holds it, and no descriptor slot
/// keeps its host texture (one that does would only keep the memory, not lose
/// its picture: the slot has a reference of its own).
fn unused(s: &Stored) -> bool {
    s.users == 0 && Arc::strong_count(&s.hosted) == 1 && s.hosted.made().is_some_and(|t| crate::host::references(t) == 1)
}

impl Store {
    fn trim_offer(&self, ms: u64, frames: u64, out: &mut Vec<Candidate>) {
        for (&since, name) in &self.kept {
            let Some(s) = self.by_name.get(name) else { continue };
            if s.users != 0 || s.bytes == 0 || !crate::host::long_ago(s.kept_at, ms, frames) {
                continue;
            }
            out.push(Candidate {
                kind: Kind::Mips,
                key: [since, 0],
                used: s.kept_at,
                bytes: s.bytes,
                held: !unused(s),
                back: s.back,
            });
        }
    }

    fn trim_let_go(&mut self, chosen: &[Candidate], frame: u64, now: u64) -> Vec<Stored> {
        let mut gone = Vec::new();
        for c in chosen {
            let since = c.key[0];
            let Some(&name) = self.kept.get(&since) else { continue };
            // (`since` is given once, so this is the keep that was offered; looked at again all the same.)
            if !self.by_name.get(&name).is_some_and(|s| s.kept_at == c.used && unused(s)) {
                continue;
            }
            self.kept.remove(&since);
            if let Some(s) = self.leave(name, frame, crate::amd_speed::mips::Cause::Age) {
                self.trimmed.went(name, now);
                gone.push(s);
            }
        }
        gone
    }
}

/// The kept textures idle for `ms` and `frames`; none while the handles' lock
/// is taken.
pub(crate) fn trim_offer(ms: u64, frames: u64, out: &mut Vec<Candidate>) {
    let Ok(mips) = MIPS.try_lock() else { return };
    if let Some(m) = mips.as_ref() {
        m.store.trim_offer(ms, frames, out);
    }
}

/// The `chosen` still unused leave the store; freed by the caller, with the
/// handles' lock let go.
pub(crate) fn trim_let_go(chosen: &[Candidate]) -> Gone {
    let mut gone = Gone::none();
    let (frame, now) = (crate::frame::current(), crate::host::moment());
    let went = {
        let Ok(mut mips) = MIPS.try_lock() else { return gone };
        let Some(m) = mips.as_mut() else { return gone };
        m.store.trim_let_go(chosen, frame, now)
    };
    for s in went {
        gone.push(s.bytes, s.hosted);
    }
    gone
}
