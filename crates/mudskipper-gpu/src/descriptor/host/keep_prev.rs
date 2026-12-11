//! `MUD_KEEP_OTHER=2` (A/B-able with `MUD_AB` naming `MUD_KEEP_OTHER`): a
//! slot the title writes with a view of a texture that is not ready yet
//! keeps showing the texture it showed until the new one is shown, for at
//! most `MUD_KEEP_OTHER_MS` (2,000 in this mode), whatever the old texture
//! was: another texture ([`HostHeap::keep_other`] with `1` wanted the same
//! format and a digest of the copy's fills), the same texture moved or of
//! another size that the other rules turned down (a new place that cannot be
//! read: one at address 0, a title that writes a texture's view before its
//! memory is there), in the mirror, after an upload and on a full card. Kept
//! where the views have the same dimension and their texels the same kind of
//! number (floats and normalized ones, unsigned or signed integers): the
//! shader reads the old one as the new; another dimension or kind is never
//! kept. On the console a slot written shows its new texture at once; here
//! it showed the gray stand-in, or a null view (black) for data formats and
//! views at address 0, for 88 ms on the mean and up to a second or two.
//! Kept apart from `super` (its file stays under the size the asset policy
//! allows).
//!
//! Drive 3 of 2026-12-11 (play-1797003031): 282,197 of 325,000 slots showed
//! the stand-in until their texture's upload; 33,201 went gray after showing
//! a texture, 1,553 data formats got a null view; the user saw cars and a
//! building go black and back.

use super::*;

/// Whether `MUD_KEEP_OTHER` is `2` (and on now: [`keep_other`]).
pub(super) fn keep_previous() -> bool {
    static TWO: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TWO.get_or_init(|| std::env::var("MUD_KEEP_OTHER").is_ok_and(|v| v.trim() == "2")) && keep_other()
}

/// How long a slot is kept in this mode (ms): `MUD_KEEP_OTHER_MS`, else
/// 2,000 (99% of the waits from a slot's write to its texture shown were
/// under 2 s in drive 3).
pub(super) fn previous_ms() -> u64 {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MS.get_or_init(|| std::env::var("MUD_KEEP_OTHER_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(2000))
}

/// The kind of number a texel of DXGI `format` is read as: 0 a float (and
/// normalized, block-compressed, depth), 1 an unsigned integer, 2 a signed
/// one. Pure.
pub(super) fn number_kind(format: u32) -> u8 {
    match format {
        3 | 7 | 12 | 17 | 22 | 25 | 30 | 36 | 42 | 47 | 50 | 57 | 62 => 1,
        4 | 8 | 14 | 18 | 32 | 38 | 43 | 52 | 59 | 64 => 2,
        _ => 0,
    }
}

/// Whether a slot of the title's view shape `old` (format, dimension) may
/// show it in place of one of shape `new`: the same dimension, texels read
/// as the same kind of number. Pure but for the format's translation.
pub(super) fn may_stand_for((old_format, old_dimension): (u32, u32), (new_format, new_dimension): (u32, u32)) -> bool {
    old_dimension == new_dimension
        && number_kind(crate::resource::pc_format(old_format)) == number_kind(crate::resource::pc_format(new_format))
}

impl HostHeap {
    /// In this mode ([`keep_previous`]): slot `index`, which shows `old`
    /// (record `shown`) and is written with `view` (record `new`) of `kin`,
    /// which the rule for its kind did not keep, keeps showing `old` as
    /// [`HostHeap::keep_other`] keeps another texture. Whether it does.
    pub(super) fn keep_previous_too(&self, index: u32, kin: Kin, (shown, old): (u64, &View), (new, view): (u64, &View), handle: u64) -> bool {
        if !keep_previous() || !matches!(kin, Kin::Moved | Kin::Sized | Kin::Other) || !is_texture_view(old) {
            return false;
        }
        // A refusal the rule for its kind left for these views (a moved
        // one's: `keep_safely`) stands aside; `keep_other`'s own are kept
        // (`until` set), so that it is not asked again at every write.
        {
            let own = std::ptr::from_ref(self) as usize;
            let mut kept = SAFE_KEPT.lock().unwrap_or_else(|e| e.into_inner());
            if kept.get(&(own, index)).is_some_and(|k| k.shown == shown && k.new == new && !k.kept && k.until.is_none()) {
                kept.remove(&(own, index));
            }
        }
        let kept = self.keep_other(index, (shown, old), (new, view), handle);
        if kept {
            PREVIOUS_KEPT[match kin {
                Kin::Moved => 0,
                Kin::Sized => 1,
                _ => 2,
            }]
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        kept
    }
}

/// Which blocks of textures were under half full at the last look
/// ([`refresh_sparse`]): the blocks' numbers set.
static SPARSE_BLOCKS: Mutex<(u64, Vec<bool>)> = Mutex::new((0, Vec::new()));

/// Since the start: slots this mode did not keep, as the copy they show lies
/// in a block under half full while the card is over its line.
static SPARSE_REFUSED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// At the texture pass (no slot's lock held), at most every 250 ms: which
/// blocks of textures are under half full now (as `crate::resource::unpin`
/// tells them: some bytes alive, under half the block). Not asked under a
/// slot's lock: the pool's lock is the repacking's, which takes slots.
pub(super) fn refresh_sparse() {
    if !keep_previous() {
        return;
    }
    let now = crate::host::now_ms();
    if SPARSE_BLOCKS.lock().unwrap_or_else(|e| e.into_inner()).0 + 250 > now {
        return;
    }
    let live = crate::pool::live_by_block();
    let half = crate::pool::block_bytes() / 2;
    let sparse: Vec<bool> = live.iter().map(|&l| l > 0 && l < half).collect();
    *SPARSE_BLOCKS.lock().unwrap_or_else(|e| e.into_inner()) = (now, sparse);
}

/// In this mode: whether the copy a slot shows (`shows`, the slot's own
/// reference) lies in a block of textures under half full while the card is
/// over its line: kept, it would hold the block from being emptied by the
/// repacking (`MUD_POOL_REPACK_BLOCKS`; drive A of 2026-12-11, fps down to 8
/// at the card's budget), so it is not kept.
pub(super) fn holds_sparse(shows: *mut std::ffi::c_void) -> bool {
    use windows::core::Interface;
    if crate::resource::room_lately() {
        return false;
    }
    // SAFETY: the slot's reference, alive while the slot keeps it (its lock
    // is held); borrowed for the question alone.
    let Some(texture) = (unsafe { ID3D12Resource::from_raw_borrowed(&shows) }) else {
        return false;
    };
    let Some(block) = crate::pool::block_of(texture) else {
        return false;
    };
    let sparse = SPARSE_BLOCKS.lock().unwrap_or_else(|e| e.into_inner()).1.get(block).copied().unwrap_or(false);
    if sparse {
        SPARSE_REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    sparse
}

/// Since the start: slots kept in this mode after the rule for their kind
/// turned them down, by kind (moved, sized, other).
static PREVIOUS_KEPT: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// Since the start: slots [`HostHeap::keep_other`] kept in this mode, whose
/// old view had the new one's format, and another format of the same kind of
/// number (a BC7 albedo standing for a BC5 normal map, say: whether that is
/// common decides if this mode keeps such ones).
static SHAPE_KEPT: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// [`HostHeap::keep_other`] kept a slot in this mode; `same`: the views have
/// the same format.
pub(super) fn note_kept(same: bool) {
    SHAPE_KEPT[usize::from(!same)].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// For the stand-in lines.
pub(super) fn previous_text() -> String {
    use std::sync::atomic::Ordering::Relaxed;
    let [moved, sized, other] = PREVIOUS_KEPT.each_ref().map(|n| n.load(Relaxed));
    let [same, different] = SHAPE_KEPT.each_ref().map(|n| n.load(Relaxed));
    format!(
        "MUD_KEEP_OTHER=2 {}: kept as their previous texture where their own rule did not, moved {moved}, of another size {sized}, other {other} \
         (at most {} ms); all kept in this mode: {same} of the same format, {different} of another format of the same kind of number; \
         not kept as their copy lay in a block under half full while the card was over its line: {}",
        if keep_previous() { "on" } else { "off" },
        previous_ms(),
        SPARSE_REFUSED.load(Relaxed)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texels_are_floats_unsigned_or_signed() {
        // R8G8B8A8_UNORM, BC7, R32_FLOAT, R16_UNORM: floats.
        for f in [28, 98, 41, 56] {
            assert_eq!(number_kind(f), 0, "{f}");
        }
        // R32_UINT, R8G8B8A8_UINT, R16_UINT: unsigned.
        for f in [42, 30, 57] {
            assert_eq!(number_kind(f), 1, "{f}");
        }
        // R32_SINT, R8_SINT: signed.
        for f in [43, 64] {
            assert_eq!(number_kind(f), 2, "{f}");
        }
    }
}
