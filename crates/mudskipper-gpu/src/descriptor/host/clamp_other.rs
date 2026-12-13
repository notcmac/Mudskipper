//! `MUD_CLAMP_OTHER=1` (off unless set; A/B-able with `MUD_AB` naming it):
//! the full sweep's S3 (2026-12-12).
//!
//! A slot the title writes with a view of another texture (not the one it
//! showed: `level_swap` has those) whose host copy holds fewer levels than
//! the view asks for (the copy made from a later level, for the card's
//! pressure or `MUD_LEVELS_FIRST`, or the title raised the view since) was
//! found to have no copy (`crate::resource::there_now`: `NoCopy`) and went
//! to the gray stand-in until the texture pass had made and uploaded a copy
//! with the level: 263,348 such slots in one drive, gray where a blurrier
//! picture of the right texture was on the card.
//!
//! With the switch, such a slot is made at once from the texture's copy,
//! the view's level range clamped to the most detailed level the copy holds
//! (`level_swap::clamp_levels`), where that copy is proven to hold what
//! title memory has now at its own levels (`there_now` from that level,
//! or its bytes, `MUD_SHOW_KNOWN_BYTES`): the right texture, blurrier for a
//! while, never another's or stale bytes. The missing level is asked for
//! (`crate::resource::want_level`), the slot put back in the texture pass's
//! queue, which uploads it, and made again from the copy that has it once
//! that is written (`remake_later`, as `MUD_LEVEL_VIEW_SWAP` does). Kept to
//! 2D views of placed textures (the ones the title streams by level).
//! Anything else, or a copy not proven current, goes on as before.
//!
//! Counted: slots clamped, and how long until the title's level was shown;
//! slots left as before by why. Kept apart from `super` (its file stays
//! under the size the asset policy allows).

use super::*;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Whether it is on (`MUD_CLAMP_OTHER`; with `MUD_AB` naming it, on and off
/// phase by phase).
fn on() -> bool {
    if let Some(on) = crate::ab::pick("MUD_CLAMP_OTHER") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_CLAMP_OTHER"))
}

// Since the start: clamped; left as before because: the texture or its copy
// is not known, the copy holds the view's levels (another cause), the copy
// was never written or is tiled, the copy is not proven current, its view
// could not be made.
const CLAMPED_N: usize = 0;
const NO_COPY: usize = 1;
const NOT_FEWER: usize = 2;
const NOT_WRITTEN: usize = 3;
const UNPROVEN: usize = 4;
const NOT_MADE: usize = 5;
static COUNTS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Clamped slots until the title's level is shown: (heap, slot) to the
/// record and when (ms).
static CLAMPED: std::sync::LazyLock<Mutex<std::collections::HashMap<(usize, u32), (u64, u64)>>> =
    std::sync::LazyLock::new(Mutex::default);

/// Since the start: clamped slots shown at the title's level, the ms they
/// were clamped in all, the longest.
static SHOWN_MS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The level a view from level `first` is clamped to, for a copy made from
/// level `base` and filled from level `held` (`None`: not said): the most
/// detailed level the copy holds, where that is past `first`; `None` where
/// the copy holds the view's levels. Pure.
pub(super) fn clamp_to(first: u32, base: u32, held: Option<u32>) -> Option<u32> {
    let from = held.unwrap_or(base).max(base);
    (from > first).then_some(from)
}

impl HostHeap {
    /// In [`HostHeap::mirror`], under slot `index`'s lock: the slot is
    /// written with `view` (the record `key`, at `handle`), whose texture's
    /// copy was found to lack the view's levels (`There::NoCopy`), and no
    /// rule kept what it showed. With the switch, made now from that copy,
    /// the levels clamped to those it holds. Whether it was.
    pub(super) fn clamp_other(&self, index: u32, (key, view): (u64, &View), handle: u64) -> bool {
        if self.sampler || !on() {
            return false;
        }
        let View::Placed(false, resource, desc) = view else {
            return false;
        };
        if resource[0] == 1 || desc[1] != 4 {
            return false;
        }
        let left = |why: usize| {
            COUNTS[why].fetch_add(1, Relaxed);
            false
        };
        let address = placed_address(desc);
        let Some(texture) = crate::resource::placed_known(address, resource) else {
            return left(NO_COPY);
        };
        let Some(copy) = crate::resource::made_copy(texture) else {
            return left(NO_COPY);
        };
        if copy.tiled.is_some() || unfilled_copy(&copy) {
            return left(NOT_WRITTEN);
        }
        let held = copy.holds.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|&(from, _)| from);
        let first = crate::resource::first_mip(desc);
        let Some(from) = clamp_to(first, copy.base, held) else {
            return left(NOT_FEWER);
        };
        // What the copy holds is what title memory holds now, at its own
        // levels: as a slot written with a view from that level would find.
        let mut found = crate::resource::there_now(address, resource, from);
        if found == crate::resource::There::Changed && show_known_bytes() {
            found = known_by_bytes(address, resource, from);
        }
        if found != crate::resource::There::Yes || !is_copy_now(texture, &copy) {
            return left(UNPROVEN);
        }
        let mut words = *desc;
        if !super::level_swap::clamp_levels(&mut words, from) {
            return left(NOT_FEWER);
        }
        let shader = View::Shader(texture as usize, words[..10].try_into().ok());
        let Some(made) = make_pinned(&shader, self.at(index), texture, copy) else {
            return left(NOT_MADE);
        };
        self.put(index);
        self.keep(index, made);
        self.twin_made(index, false);
        self.quick_is(index, 0);
        self.made.set(index, key);
        self.quick_is(index, key);
        COUNTS[CLAMPED_N].fetch_add(1, Relaxed);
        // The title's level comes: the texture asked for it (a copy that has
        // it, made and uploaded by the pass), the slot made again from that
        // copy once it is written.
        crate::resource::want_level(texture, first);
        let own = std::ptr::from_ref(self) as usize;
        CLAMPED.lock().unwrap_or_else(|e| e.into_inner()).insert((own, index), (key, crate::host::now_ms()));
        let flip = self.remake_later(index, handle, key);
        FLIPS.lock().unwrap_or_else(|e| e.into_inner()).push(flip);
        true
    }

    /// [`HostHeap::shown_now`]: slot `index` shows its record's texture: a
    /// clamp of it ([`HostHeap::clamp_other`]) is over, if it was of that
    /// record.
    pub(super) fn clamp_other_shown(&self, index: u32) {
        if COUNTS[CLAMPED_N].load(Relaxed) == 0 {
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
        SHOWN_MS[0].fetch_add(1, Relaxed);
        SHOWN_MS[1].fetch_add(ms, Relaxed);
        SHOWN_MS[2].fetch_max(ms, Relaxed);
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
    let [clamped, no_copy, not_fewer, not_written, unproven, not_made] = COUNTS.each_ref().map(|n| n.load(Relaxed));
    let [shown, ms, longest] = SHOWN_MS.each_ref().map(|n| n.load(Relaxed));
    let waiting = CLAMPED.lock().unwrap_or_else(|e| e.into_inner()).len();
    tracing::info!(
        "slots written with another texture whose copy lacked the view's levels (MUD_CLAMP_OTHER), since the start: {clamped} shown \
         at once from that copy clamped to its levels instead of the stand-in ({shown} of them at the title's levels since, {:.1} ms \
         clamped on average, the longest {longest}; {waiting} clamped now); left as before: {no_copy} with no copy known, {not_fewer} \
         whose copy held the levels, {not_written} whose copy was not written, {unproven} whose copy was not proven current, \
         {not_made} whose view could not be made",
        ms as f64 / shown.max(1) as f64
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_is_clamped_only_past_the_levels_the_copy_holds() {
        // A copy from level 2: a view from 0 is clamped to 2.
        assert_eq!(clamp_to(0, 2, None), Some(2));
        // Filled from a later level than made: from that one.
        assert_eq!(clamp_to(0, 2, Some(3)), Some(3));
        // Filled from before its base (not possible, but the base holds).
        assert_eq!(clamp_to(1, 2, Some(0)), Some(2));
        // The copy holds the view's levels: nothing to clamp.
        assert_eq!(clamp_to(2, 2, Some(2)), None);
        assert_eq!(clamp_to(3, 0, None), None);
        assert_eq!(clamp_to(0, 0, Some(0)), None);
    }

    #[test]
    fn the_clamped_view_starts_at_the_held_level() {
        let mut desc = [0u32; 16];
        desc[1] = 4;
        desc[4] = 0;
        desc[5] = 10;
        let from = clamp_to(crate::resource::first_mip(&desc), 3, None).unwrap();
        assert!(super::super::level_swap::clamp_levels(&mut desc, from));
        assert_eq!((desc[4], desc[5]), (3, 7));
    }
}
