//! `MUD_LEVEL_VIEW_SWAP=1` (off unless set; A/B-able with `MUD_AB` naming
//! it): the decompile plan's R2.4 (chapter 9 P2 with chapter 10 P3).
//!
//! The title changes a streamed texture's levels by writing its slot again
//! with a view of the same memory and the same resource and another level
//! range (`FUN_144ecc510`: MostDetailedMip and MipLevels): a lowering in
//! place, on the same memory, whose pages it lets go two frames later. Here
//! such a write whose host copy could not show it at once (its upload not
//! run, its memory changed since, or a level the copy lacks) left the slot
//! on its old view until the texture pass had uploaded the texture again and
//! flipped it.
//!
//! With the switch, the slot is made at once from the host copy it shows,
//! the texture's own (host copies are kept by the title resource's address
//! and resource words: `crate::resource::texture_at`), with the new level
//! range clamped to the most detailed level that copy holds: no wait, no
//! stand-in, no second copy. Where the copy holds the whole new range (a
//! lowering) that is the title's view, and the slot is done. Where it does
//! not (a raise), the slot shows the copy's most detailed level; the texture
//! is asked for the new one (`crate::resource::want_level`), and the slot is
//! put back in the texture pass's queue, which uploads it, and made again
//! from the copy that has it once that is written (`remake_later`, as a slot
//! made from an older copy is). Kept to 2D views, the ones the title streams
//! by level (`crate::resource::first_mip`).
//!
//! Counted: swaps at once, swaps clamped and how long until the title's
//! level was shown, and writes left as before (no copy of the texture
//! shown, or one not written). Kept apart from `super` (its file stays under
//! the size the asset policy allows).

use super::*;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Whether it is on (`MUD_LEVEL_VIEW_SWAP`; with `MUD_AB` naming it, on and
/// off phase by phase).
fn on() -> bool {
    if let Some(on) = crate::ab::pick("MUD_LEVEL_VIEW_SWAP") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_LEVEL_VIEW_SWAP"))
}

/// Since the start: swapped at once, swapped clamped, left (the slot shows
/// no copy of the texture), left (the copy is not written, or made level by
/// level, or its view could not be made).
static SWAPS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Clamped slots until the title's level is shown: (heap, slot) to the
/// record and when (ms).
static CLAMPED: std::sync::LazyLock<Mutex<std::collections::HashMap<(usize, u32), (u64, u64)>>> =
    std::sync::LazyLock::new(Mutex::default);

/// Since the start: clamped slots shown at the title's level, the ms they
/// were clamped in all, the longest.
static CLAMPED_MS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The 2D view's words `desc` from level `level` on at least: its most
/// detailed level (word 4) raised to it, its levels (word 5, unless all)
/// cut by as many. Whether they changed. Pure.
pub(super) fn clamp_levels(desc: &mut [u32; 16], level: u32) -> bool {
    if desc[1] != 4 || desc[4] >= level {
        return false;
    }
    let lost = level - desc[4];
    desc[4] = level;
    if desc[5] != u32::MAX {
        desc[5] = desc[5].saturating_sub(lost).max(1);
    }
    true
}

impl HostHeap {
    /// In [`HostHeap::mirror`], under slot `index`'s lock: the slot shows
    /// `old` and is written with `view` (the record `key`, at `handle`), a
    /// view of the same placed texture ([`Kin::Same`]) its copy cannot show
    /// at once. With the switch, made now from the copy the slot shows, the
    /// level range clamped to it. Whether it was.
    pub(super) fn level_view_swap(
        &self,
        index: u32,
        old: &View,
        (key, view): (u64, &View),
        handle: u64,
    ) -> bool {
        if self.sampler || !on() || !super::slot_causes::levels_only(old, view) {
            return false;
        }
        let View::Placed(false, resource, desc) = view else {
            return false;
        };
        if desc[1] != 4 {
            return false;
        }
        let address = placed_address(desc);
        let (Some(texture), Some(kept)) = (
            crate::resource::placed_known(address, resource),
            self.kept_in(index),
        ) else {
            SWAPS[2].fetch_add(1, Relaxed);
            return false;
        };
        use windows::core::Interface;
        let shows = |copy: &std::sync::Arc<crate::resource::HostTexture>| {
            copy.texture.as_raw() == kept.as_raw()
        };
        let current = crate::resource::made_copy(texture);
        let (copy, is_current) = match current.as_ref().filter(|c| shows(c)) {
            Some(copy) => (copy.clone(), true),
            None => {
                let older = current
                    .as_ref()
                    .and_then(|c| {
                        c.before
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .as_ref()
                            .and_then(std::sync::Weak::upgrade)
                    })
                    .or_else(|| crate::resource::replaced_copy(texture));
                match older.filter(|c| shows(c)) {
                    Some(copy) => (copy, false),
                    None => {
                        SWAPS[2].fetch_add(1, Relaxed);
                        return false;
                    }
                }
            }
        };
        if copy.tiled.is_some() || unfilled_copy(&copy) {
            SWAPS[3].fetch_add(1, Relaxed);
            return false;
        }
        // The most detailed level it holds: from its first level, or from
        // the one its fill began at if later.
        let held = copy
            .holds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|&(from, _)| from);
        let from = held.unwrap_or(copy.base).max(copy.base);
        let mut words = *desc;
        let clamped = clamp_levels(&mut words, from);
        let shader = View::Shader(texture as usize, words[..10].try_into().ok());
        let Some(made) = make_pinned(&shader, self.at(index), texture, copy) else {
            SWAPS[3].fetch_add(1, Relaxed);
            return false;
        };
        self.put(index);
        self.keep(index, made);
        self.quick_is(index, 0);
        self.made.set(index, key);
        self.quick_is(index, key);
        if !clamped && is_current {
            SWAPS[0].fetch_add(1, Relaxed);
            self.shown_now(index);
            return true;
        }
        // The title's level comes: the texture asked for it (a copy that has
        // it, made and uploaded by the pass), the slot made again from that
        // copy once it is written.
        SWAPS[1].fetch_add(1, Relaxed);
        crate::resource::want_level(texture, crate::resource::first_mip(desc));
        let own = std::ptr::from_ref(self) as usize;
        CLAMPED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((own, index), (key, crate::host::now_ms()));
        let flip = self.remake_later(index, handle, key);
        FLIPS.lock().unwrap_or_else(|e| e.into_inner()).push(flip);
        true
    }

    /// [`HostHeap::shown_now`]: slot `index` shows its record's texture: a
    /// clamp of it ([`HostHeap::level_view_swap`]) is over, if it was of that
    /// record.
    pub(super) fn level_swap_shown(&self, index: u32) {
        if SWAPS[1].load(Relaxed) == 0 {
            return;
        }
        let own = std::ptr::from_ref(self) as usize;
        let mut clamped = CLAMPED.lock().unwrap_or_else(|e| e.into_inner());
        let Some(&(key, since)) = clamped.get(&(own, index)) else {
            return;
        };
        clamped.remove(&(own, index));
        // (Written again since: that write's.)
        if self.made.get(index) != Some(key) {
            return;
        }
        let ms = crate::host::now_ms().saturating_sub(since);
        CLAMPED_MS[0].fetch_add(1, Relaxed);
        CLAMPED_MS[1].fetch_add(ms, Relaxed);
        CLAMPED_MS[2].fetch_max(ms, Relaxed);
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
    let [at_once, clamped, no_copy, not_written] = SWAPS.each_ref().map(|n| n.load(Relaxed));
    let [shown, ms, longest] = CLAMPED_MS.each_ref().map(|n| n.load(Relaxed));
    let waiting = CLAMPED.lock().unwrap_or_else(|e| e.into_inner()).len();
    tracing::info!(
        "level changes made a view change on the same copy (MUD_LEVEL_VIEW_SWAP), since the start: {at_once} at once at the title's levels, \
         {clamped} clamped to the levels their copy held ({shown} of them at the title's levels since, {:.1} ms clamped on average, the longest {longest}; \
         {waiting} clamped now); left as before: {no_copy} whose slot showed no copy of the texture, {not_written} whose copy was not written or not made",
        ms as f64 / shown.max(1) as f64
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_is_clamped_to_the_levels_held() {
        let mut desc = [0u32; 16];
        desc[1] = 4;
        desc[4] = 1;
        desc[5] = 9;
        // From level 3 on: two levels fewer.
        assert!(clamp_levels(&mut desc, 3));
        assert_eq!((desc[4], desc[5]), (3, 7));
        // Already from there: as it is.
        assert!(!clamp_levels(&mut desc, 3));
        // All levels stay all.
        desc[4] = 0;
        desc[5] = u32::MAX;
        assert!(clamp_levels(&mut desc, 2));
        assert_eq!((desc[4], desc[5]), (2, u32::MAX));
        // Not a 2D view: left.
        desc[1] = 5;
        desc[4] = 0;
        assert!(!clamp_levels(&mut desc, 2));
    }
}
