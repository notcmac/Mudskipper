//! `MUD_LEVEL_MOVE_KEEP=1` (off unless set; A/B-able with `MUD_AB` naming
//! it): the raises and moves of texture levels the title makes at retire,
//! kept on the old level until the new one is on the card.
//!
//! The title's level mover (`FUN_1443c4bf0`, image +0x43c4bf0) points a
//! texture at the new memory its batch filled and writes the texture's slot
//! again for it; on the console the old level shows until that write and the
//! new one from it on. Here the new memory's host copy is made and uploaded
//! after the write, and the slot showed the stand-in (or a null view) until
//! then: the black cars and buildings, back after a moment
//! (`MUD_SLOT_CAUSES`' "move").
//!
//! The loader hooks the mover's entry (`mudskipper_loader::level_move`) and
//! calls [`entered`] with its two arguments before it runs: the texture
//! (from the stream table, +0x9c3e108, by the job's stream index at +6), its
//! memory now (the old, texture +0x18), the new memory (the list entry's
//! second word) and its slot (texture +0x28, its view; view +0x18). When that
//! slot is then written with a view of the same resource at the new memory
//! ([`HostHeap::move_kept`], in `HostHeap::mirror`), it is the very texture
//! moved, not another that took its slot: the slot keeps the copy of the old
//! level it shows, as `MUD_KEEP_MOVED` keeps (the copy watched, let go if it
//! is filled again from the old memory, which may hold another texture by
//! then), with no look at the bytes, and is put back in the texture pass's
//! queue each frame, which uploads the new memory's copy; the first look
//! that finds that copy on the card (`crate::resource::there_now`) makes the
//! slot from it. At most [`KEEP_MS`]. Kept apart from `super` (its file
//! stays under the size the asset policy allows).

use super::*;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Whether it is on (`MUD_LEVEL_MOVE_KEEP`; with `MUD_AB` naming it, on and
/// off phase by phase: the loader then hooks the mover in both).
fn on() -> bool {
    #[cfg(test)]
    if let Some(on) = ON_IN_TEST.with(std::cell::Cell::get) {
        return on;
    }
    if let Some(on) = crate::ab::pick("MUD_LEVEL_MOVE_KEEP") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_LEVEL_MOVE_KEEP"))
}

#[cfg(test)]
thread_local! {
    /// The switch as a test on this thread sets it.
    static ON_IN_TEST: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// How long a slot keeps the old level at most (ms): past it, the slot is
/// made as before (the stand-in until the new copy is there).
const KEEP_MS: u64 = 5_000;

/// The title's stream table (image offset): 16 bytes a streamed texture,
/// the texture at +0.
const STREAM_TABLE: u64 = 0x9c3_e108;

/// The title's texture classes (image offset): 56 bytes a class, by the low
/// 12 bits of a job's first word; dword +4 bits 24-26: the count of levels
/// that reload whole.
pub(super) const CLASSES: u64 = 0x9c3_e1d0;

/// Whether a job entry whose levels are `cur` now (its first word's bits
/// 0-2) and `wanted` (bits 61-63), of a class that reloads `whole` levels
/// whole, moves the texture to its new memory (`FUN_1443c4bf0`, larp's
/// `tex_mip_swap_in_levels`): it holds some, and either count reloads whole;
/// else it is its first residency, or levels added or dropped in place.
/// Pure.
pub(super) fn moves(cur: u32, wanted: u32, whole: u32) -> bool {
    cur != 0 && (whole >= cur || whole >= wanted)
}

/// The count of levels the class of `job` reloads whole, read through
/// `read`. Pure but for `read`.
pub(super) fn whole_levels(base: u64, job: u64, read: &impl Fn(u64, usize) -> Option<u64>) -> Option<u32> {
    let key = read(job, 4)?;
    Some((read(base + CLASSES + 56 * (key & 0xfff) + 4, 4)? >> 24) as u32 & 7)
}

/// A move the title told of: the texture's memory before and after, and
/// when (ms).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Told {
    old: u64,
    new: u64,
    at: u64,
}

/// The moves told of, by their slot's handle.
static TOLD: std::sync::LazyLock<Mutex<std::collections::HashMap<u64, Told>>> = std::sync::LazyLock::new(Mutex::default);

/// The slots keeping their old level, by heap and slot: the record kept for,
/// the slot's handle, since when (ms).
static KEEPING: std::sync::LazyLock<Mutex<std::collections::HashMap<(usize, u32), (u64, u64, u64)>>> =
    std::sync::LazyLock::new(Mutex::default);

/// Since the start: moves told; writes of their slots that kept the old
/// level; that were shown at once (the new copy was on the card); kept slots
/// shown at the new level, ms they were kept in all, the longest; writes let
/// go: not the move told (all of [`NOT_TOLD`]), at [`KEEP_MS`], their copy
/// filled again; then the not told by why: the slot showed no placed view
/// of ours, another resource, the resource at another place than the old
/// one told (and kept for no move before), no copy; and writes kept as a
/// move after one the slot was kept for already.
static COUNTS: [AtomicU64; 14] = [const { AtomicU64::new(0) }; 14];

/// [`COUNTS`]' whys of a write not the move told.
const NOT_TOLD: [usize; 4] = [9, 10, 11, 12];

/// Two addresses in the same 64 KiB page (the title keeps flags in the low
/// bits of a texture's memory word). Pure.
fn same_place(a: u64, b: u64) -> bool {
    a & !0xffff == b & !0xffff
}

/// The slot's handle and the move the level mover's arguments `job` and
/// `entry` say, read through `read` (`n` bytes at an address); `None` where
/// it moves nothing (no texture, no level left, no new memory) or a word is
/// not there. Pure but for `read`.
fn told_of(base: u64, job: u64, entry: u64, at: u64, read: impl Fn(u64, usize) -> Option<u64>) -> Option<(u64, Told)> {
    let table = read(base + STREAM_TABLE, 8).filter(|&t| t != 0)?;
    let index = read(job + 6, 2)?;
    let texture = read(table + index * 16, 8).filter(|&t| t != 0)?;
    // (Its first residency, or levels in place: the same memory, no move.)
    let levels = read(entry, 8)?;
    if !moves((levels & 7) as u32, (levels >> 61) as u32, whole_levels(base, job, &read)?) {
        return None;
    }
    let new = read(entry + 8, 8).filter(|&m| m != 0)?;
    let old = read(texture + 0x18, 8)?;
    let view = read(texture + 0x28, 8).filter(|&v| v != 0)?;
    let handle = read(view + 0x18, 8).filter(|&h| h != 0)?;
    Some((handle, Told { old, new, at }))
}

/// `n` little-endian bytes of title memory at `at`, if there.
fn read_le(at: u64, n: usize) -> Option<u64> {
    let mut bytes = [0u8; 8];
    (at != 0 && n <= 8 && crate::host::read_there(at as *const u8, &mut bytes[..n]) == n)
        .then(|| u64::from_le_bytes(bytes))
}

/// The loader's hook at the level mover's entry
/// (`mudskipper_loader::level_move`): `job` and `entry`, its arguments. On
/// the title's thread; does not unwind.
pub extern "system" fn entered(job: u64, entry: u64) {
    if !on() {
        return;
    }
    let Some(base) = crate::titlecalls::image_base() else {
        return;
    };
    let now = crate::host::now_ms();
    let Some((handle, told)) = told_of(base as u64, job, entry, now, read_le) else {
        return;
    };
    COUNTS[0].fetch_add(1, Relaxed);
    let mut moves = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    if moves.len() >= 1 << 16 {
        moves.retain(|_, t| now.saturating_sub(t.at) < 2 * KEEP_MS);
    }
    moves.insert(handle, told);
}

impl HostHeap {
    /// In [`HostHeap::mirror`], under slot `index`'s lock: the slot, made
    /// from the record `shown`, is written with `view` (the record `key`, at
    /// `handle`). If that is the move the title told of (the same resource,
    /// from the memory `shown`'s view names to the new memory) and the new
    /// memory's copy is not on the card yet, the slot keeps showing the old
    /// level's copy and is put back in the texture pass's queue. Whether it
    /// keeps.
    pub(super) fn move_kept(&self, index: u32, handle: u64, (shown, key): (u64, u64), view: &View) -> bool {
        use windows::core::Interface;
        if self.sampler || shown == 0 || !on() {
            return false;
        }
        let View::Placed(false, resource, desc) = view else {
            return false;
        };
        let Some(told) = TOLD.lock().unwrap_or_else(|e| e.into_inner()).get(&handle).copied() else {
            return false;
        };
        let new_at = placed_address(desc);
        if resource[0] == 1 || !same_place(new_at, told.new) {
            return false;
        }
        let own = std::ptr::from_ref(self) as usize;
        let now = crate::host::now_ms();
        // Let go: counted by why; the move and the slot's keeping forgotten.
        let release = |why: usize| {
            COUNTS[why].fetch_add(1, Relaxed);
            if NOT_TOLD.contains(&why) {
                COUNTS[6].fetch_add(1, Relaxed);
            }
            TOLD.lock().unwrap_or_else(|e| e.into_inner()).remove(&handle);
            KEEPING.lock().unwrap_or_else(|e| e.into_inner()).remove(&(own, index));
            false
        };
        let Some(View::Placed(false, was, from)) = view_at(shown as u32, (shown >> 32) as u32) else {
            return release(9);
        };
        if was[0] != resource[0] || was[2..13] != resource[2..13] {
            return release(10);
        }
        // (Kept for a move before and moved again before the new level was
        // shown: it shows the older place still, the same texture.)
        let chained = KEEPING.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&(own, index));
        if !same_place(placed_address(&from), told.old) && !chained {
            return release(11);
        }
        // Its new copy holds what the new view shows, on the card: made from
        // it now, as any slot is (a slot that kept is counted as shown, with
        // its time, when it is).
        if crate::resource::there_now(new_at, resource, crate::resource::first_mip(desc)) == crate::resource::There::Yes {
            if !KEEPING.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&(own, index)) {
                COUNTS[2].fetch_add(1, Relaxed);
                TOLD.lock().unwrap_or_else(|e| e.into_inner()).remove(&handle);
            }
            return false;
        }
        if now.saturating_sub(told.at) >= KEEP_MS {
            return release(7);
        }
        let asked = SAFE_KEPT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(own, index))
            .map(|k| (k.shown == shown && k.new == key, k.holds_now(now)));
        match asked {
            Some((true, true)) => {}
            // (Its copy filled again since: let go, `check_kept` gives the
            // stand-in until the new one is made.)
            Some((true, false)) => return release(8),
            _ => {
                let Some(shows) = self.kept_in(index) else {
                    return release(12);
                };
                // The copy shown, watched if it is the texture's own at the
                // old place (filled again from there, which may hold another
                // texture by then, it is let go); an older one is filled no
                // more.
                let copy = crate::resource::placed_known(placed_address(&from), &was)
                    .and_then(crate::resource::made_copy)
                    .filter(|c| c.texture.as_raw() == shows.as_raw())
                    .map(|c| {
                        let held = *c.holds.lock().unwrap_or_else(|e| e.into_inner());
                        (c.holds.clone(), held)
                    });
                let entry = SafeKeep { shown, new: key, handle, copy, kept: true, at: now, until: None };
                SAFE_KEPT.lock().unwrap_or_else(|e| e.into_inner()).insert((own, index), entry);
                COUNTS[1].fetch_add(1, Relaxed);
                COUNTS[13].fetch_add(u64::from(chained), Relaxed);
                // (Kept since the first move, for the record of the last.)
                KEEPING
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .entry((own, index))
                    .and_modify(|k| (k.0, k.1) = (key, handle))
                    .or_insert((key, handle, now));
            }
        }
        // (Looked at again by the next pass, which uploads the new copy.)
        self.requeue_unfilled(index);
        true
    }

    /// [`HostHeap::shown_now`]: slot `index` shows its record's texture: a
    /// keeping of the old level for that record is over.
    pub(super) fn level_move_shown(&self, index: u32) {
        if COUNTS[1].load(Relaxed) == 0 {
            return;
        }
        let own = std::ptr::from_ref(self) as usize;
        let mut keeping = KEEPING.lock().unwrap_or_else(|e| e.into_inner());
        let Some(&(key, handle, since)) = keeping.get(&(own, index)) else {
            return;
        };
        if self.made.get(index) != Some(key) {
            return;
        }
        keeping.remove(&(own, index));
        drop(keeping);
        TOLD.lock().unwrap_or_else(|e| e.into_inner()).remove(&handle);
        let ms = crate::host::now_ms().saturating_sub(since);
        COUNTS[3].fetch_add(1, Relaxed);
        COUNTS[4].fetch_add(ms, Relaxed);
        COUNTS[5].fetch_max(ms, Relaxed);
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
    let c: [u64; 14] = std::array::from_fn(|k| COUNTS[k].load(Relaxed));
    let keeping = KEEPING.lock().unwrap_or_else(|e| e.into_inner()).len();
    tracing::info!(
        "texture level moves told by the title's mover (MUD_LEVEL_MOVE_KEEP), since the start: {} told; their slots' writes: {} kept the old \
         level ({} of them moved again while kept), {} shown at once (the new copy on the card); {} kept slots shown at the new level, \
         {:.1} ms on average, the longest {} ms; {keeping} keeping now; let go: {} not the move told ({} no placed view shown, {} another \
         resource, {} another place, {} no copy shown), {} at {} ms, {} as their copy was filled again",
        c[0],
        c[1],
        c[13],
        c[2],
        c[3],
        c[4] as f64 / c[3].max(1) as f64,
        c[5],
        c[6],
        c[9],
        c[10],
        c[11],
        c[12],
        c[7],
        KEEP_MS,
        c[8],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_move_is_read_as_the_mover_reads_it() {
        // The image at 0x1000_0000; its stream table at 0x5000; texture 3 at
        // 0x6000, its view at 0x7000, the slot at 0x9_0040.
        let base = 0x1000_0000u64;
        let words: std::collections::HashMap<u64, u64> = [
            (base + STREAM_TABLE, 0x5000),
            // The job's class 7, which reloads 3 levels whole.
            (0x100, 7),
            (base + CLASSES + 56 * 7 + 4, 3 << 24),
            (0x100 + 6, 3),
            (0x5000 + 3 * 16, 0x6000),
            (0x200, 2 | 5 << 61),
            (0x208, 0xd_1234_0000),
            (0x6000 + 0x18, 0xd_0000_0000),
            (0x6000 + 0x28, 0x7000),
            (0x7000 + 0x18, 0x9_0040),
        ]
        .into_iter()
        .collect();
        let read = |at: u64, _: usize| words.get(&at).copied();
        assert_eq!(
            told_of(base, 0x100, 0x200, 42, read),
            Some((0x9_0040, Told { old: 0xd_0000_0000, new: 0xd_1234_0000, at: 42 }))
        );
        // No level held yet: its first residency, no move.
        let mut none = words.clone();
        none.insert(0x200, 5 << 61);
        assert_eq!(told_of(base, 0x100, 0x200, 42, |at, _| none.get(&at).copied()), None);
        // A class that reloads fewer levels whole than both counts: levels
        // added in place, no move.
        let mut in_place = words.clone();
        in_place.insert(base + CLASSES + 56 * 7 + 4, 1 << 24);
        assert_eq!(told_of(base, 0x100, 0x200, 42, |at, _| in_place.get(&at).copied()), None);
        // No texture in the table there.
        let mut gone = words.clone();
        gone.insert(0x5000 + 3 * 16, 0);
        assert_eq!(told_of(base, 0x100, 0x200, 42, |at, _| gone.get(&at).copied()), None);
    }

    #[test]
    fn a_move_is_a_swap_of_memory_as_the_mover_makes_it() {
        // Held none: the first residency.
        assert!(!moves(0, 3, 7));
        // Either count reloads whole: a new set of memory.
        assert!(moves(2, 5, 3));
        assert!(moves(5, 2, 3));
        // Both above it: in place.
        assert!(!moves(4, 5, 3));
    }

    /// With `MUD_TEX_FAMILY_SHARE`, a texture the title views in BC7 and in
    /// BC7 sRGB has one typeless host copy: a slot of each format shows it,
    /// each made from its own record. A move told of keeps the sRGB slot on
    /// that copy (found, and watched, by the sRGB description) while the new
    /// place has no copy, again when it moves on before that (a chained
    /// keep), and the slot shows the new place's copy once that is on the
    /// card; the linear slot shows the old copy all along.
    #[test]
    fn a_shared_copy_viewed_in_two_formats_is_kept_through_moves() {
        use windows::core::Interface;
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        let _one = crate::watch::one_test_at_a_time();
        if host().is_none() || !show_known() || !wait_standin() || !crate::resource::held_only() {
            return;
        }
        let _share = crate::resource::family_share::InTest::set(true);
        ON_IN_TEST.set(Some(true));
        let linear = [3u32, 0, 0, 0, 256, 0, 256, 0x9_0001, 98, 1, 0, 0x105, 0, 0];
        let mut srgb = linear;
        srgb[8] = 99;
        let len = (crate::resource::placed_bytes(&linear).unwrap() as usize).next_multiple_of(64 << 10);
        // SAFETY: memory of our own that stays: places a, b and c.
        let a = unsafe { VirtualAlloc(std::ptr::null(), 3 * len, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        let (b, c) = (a + len, a + 2 * len);
        crate::soft::title_memory_soft(a, 3 * len, true);
        // A copy of the texture at `at`, made, filled and on the card.
        let filled = |at: usize| {
            let texture = crate::resource::texture_at(at as u64, &srgb).unwrap();
            assert_eq!(crate::resource::texture_at(at as u64, &linear), Some(texture), "one resource for both formats");
            crate::resource::want_level(texture, 0);
            let copy = crate::resource::host_copy(texture).unwrap();
            // SAFETY: a live texture.
            assert_eq!(unsafe { copy.texture.GetDesc() }.Format.0, 97, "a typeless copy");
            let began = std::time::Instant::now();
            while crate::pool::begun_before(&copy.texture).is_some() && began.elapsed().as_secs() < 20 {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            *copy.holds.lock().unwrap() = Some((0, crate::texture::Digest(7)));
            copy.filled_by(crate::watch::next_asking(), 0);
            copy
        };
        let old = filled(a);
        let heap = HostHeap::new(false, 16).unwrap();
        let own = std::ptr::from_ref(&heap) as usize;
        let mut slots = [[0u32; 8]; 2];
        let handles = [0, 1].map(|i| slots[i].as_mut_ptr() as u64);
        let write = |index: u32, resource: [u32; 14], at: usize| {
            let handle = handles[index as usize];
            let mut desc = [0u32; 16];
            (desc[0], desc[1], desc[2], desc[4], desc[5]) = (resource[8], 4, 5768, 0, 9);
            (desc[10], desc[11]) = (at as u32, (at as u64 >> 32) as u32);
            crate::descriptor::record(handle, View::Placed(false, resource, desc));
            heap.mirror(index, handle, false);
            record_key(handle)
        };
        let shows = |index: u32, copy: &crate::resource::HostTexture| {
            heap.kept_in(index).is_some_and(|k| k.as_raw() == copy.texture.as_raw())
        };
        let keys = [write(0, srgb, a), write(1, linear, a)];
        for index in 0..2 {
            assert!(heap.made.get(index) == Some(keys[index as usize]) && shows(index, &old), "slot {index} shows the copy");
        }
        // Moved: a to b, told; b has no copy.
        let told = |old: usize, new: usize| {
            let at = crate::host::now_ms();
            TOLD.lock().unwrap().insert(handles[0], Told { old: old as u64, new: new as u64, at });
        };
        let chained = COUNTS[13].load(Relaxed);
        told(a, b);
        write(0, srgb, b);
        assert!(shows(0, &old) && heap.made.get(0) == Some(keys[0]), "kept on the shared copy");
        assert!(
            SAFE_KEPT.lock().unwrap().get(&(own, 0)).is_some_and(|k| k.copy.is_some()),
            "the copy found by the sRGB description, and watched"
        );
        // Moved on to c before b was shown: kept still.
        told(b, c);
        write(0, srgb, c);
        assert!(shows(0, &old), "kept through a chained move");
        assert!(COUNTS[13].load(Relaxed) > chained);
        assert!(heap.made.get(1) == Some(keys[1]) && shows(1, &old), "the linear slot untouched");
        // The new place's copy on the card: the slot, looked at again from
        // its record (as the texture pass does), shows it.
        let new = filled(c);
        heap.mirror(0, handles[0], false);
        let key = record_key(handles[0]);
        assert!(shows(0, &new) && heap.made.get(0) == Some(key), "the moved texture shown");
        assert!(!KEEPING.lock().unwrap().contains_key(&(own, 0)));
        ON_IN_TEST.set(None);
        crate::soft::title_memory_soft(a, 3 * len, false);
    }

    #[test]
    fn places_are_told_by_their_64_kib_page() {
        assert!(same_place(0xd_1234_0000, 0xd_1234_0400));
        assert!(!same_place(0xd_1234_0000, 0xd_1235_0000));
    }
}
