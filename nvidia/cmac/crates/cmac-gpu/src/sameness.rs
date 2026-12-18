//! `CMAC_SAME_COUNT=1`, a measurement only: how many of the bytes that go
//! to the copy queue each frame are the bytes that went there last time.
//!
//! Nothing is skipped and nothing that is sent changes: each range that is
//! about to go up is hashed in blocks of [`BLOCK`] bytes and the hashes are
//! held against those of the last send of the same place. The fed graphics
//! heap (`crate::heapfeed`) has one table over its whole range, by block from
//! its start, counted by the title's announcement; a buffer object's or a
//! taken buffer's copy (`crate::shadow`, `owned_upload_held`) has a table of
//! its own, kept while the copy lives. A block never sent before (the heap's
//! first fill is not hashed) is not compared.
//!
//! It costs a read and a hash of every byte sent, on the thread that sends,
//! and for buffer objects a read into the PC's memory first: the frame rate
//! with it on is not the frame rate without it. Its counts are of bytes, and
//! those hold. A hash is 32 bits: about one block in four thousand million
//! that changed is counted as the same.
//!
//! The lines, with the frame-rate line: "bytes sent again unchanged
//! (CMAC_SAME_COUNT)".

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, Weak};

/// The bytes one hash is of.
pub(crate) const BLOCK: usize = 1024;

/// Whether the measurement is on (`CMAC_SAME_COUNT`, read once).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| cmac_core::switch::on("CMAC_SAME_COUNT"))
}

/// A block's hash, never 0 (0 in a table: not sent yet).
fn hash(bytes: &[u8]) -> u32 {
    let mut acc: u64 = 0x243F_6A88_85A3_08D3 ^ bytes.len() as u64;
    let mut words = bytes.chunks_exact(8);
    for w in &mut words {
        let w = u64::from_le_bytes([w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7]]);
        acc = (acc.rotate_left(5) ^ w).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
    for &b in words.remainder() {
        acc = (acc.rotate_left(5) ^ u64::from(b)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
    acc ^= acc >> 29;
    acc = acc.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    ((acc ^ (acc >> 32)) as u32) | 1
}

/// How many kinds of announcement the heap's counts are by
/// (`crate::heapfeed::Event`).
const EVENTS: usize = 9;

/// The fed heap's table: a hash per block from the heap's start.
static HEAP: OnceLock<Box<[AtomicU32]>> = OnceLock::new();

/// Per announcement kind since the last line: bytes announced, of them bytes
/// in whole blocks sent before (compared), of those the bytes whose block
/// is as it was last sent.
static HEAP_COUNTS: [[AtomicU64; 3]; EVENTS] = [const { [const { AtomicU64::new(0) }; 3] }; EVENTS];

/// The title announces `[from, to)` of the fed heap, which lies at
/// `[start, start + len)` of title memory, as written (`event`: which kind
/// of announcement, `crate::heapfeed::Event` as a number).
pub(crate) fn heap(start: usize, len: usize, from: usize, to: usize, event: usize) {
    if from >= to || from < start || to > start + len || event >= EVENTS {
        return;
    }
    let table = HEAP.get_or_init(|| (0..len / BLOCK + 1).map(|_| AtomicU32::new(0)).collect());
    let first = (from - start).div_ceil(BLOCK);
    let last = (to - start) / BLOCK;
    let (mut compared, mut same) = (0u64, 0u64);
    let mut block = [0u8; BLOCK];
    for i in first..last {
        let Some(slot) = table.get(i) else { break };
        // (A page that faults is passed over: the feed's own read answers for it.)
        if !crate::safecopy::copy_known((start + i * BLOCK) as *const u8, block.as_mut_ptr(), BLOCK) {
            continue;
        }
        let now = hash(&block);
        let before = slot.swap(now, Relaxed);
        if before != 0 {
            compared += BLOCK as u64;
            if before == now {
                same += BLOCK as u64;
            }
        }
    }
    let c = &HEAP_COUNTS[event];
    c[0].fetch_add((to - from) as u64, Relaxed);
    c[1].fetch_add(compared, Relaxed);
    c[2].fetch_add(same, Relaxed);
}

/// A copy's table: the copy it is of (held weakly, so that its address
/// names it for as long as the table is kept) and a hash per block.
type Owned = HashMap<usize, (Weak<crate::shadow::Shadow>, Vec<u32>)>;

static OWNED: Mutex<Option<Owned>> = Mutex::new(None);

/// Per class (buffer objects, taken buffers) since the last line: uploads;
/// their bytes; uploads of a copy sent before; their bytes (compared); of
/// those the bytes in blocks as they were last sent; the bytes from the
/// first block that differs to the end of the last that does; uploads of
/// which no block differs.
static OWNED_COUNTS: [[AtomicU64; 7]; 2] = [const { [const { AtomicU64::new(0) }; 7] }; 2];

/// `bytes` go up to the copy `copy` from its start (`object`: a buffer
/// object's, else a taken buffer's).
pub(crate) fn owned(copy: &Arc<crate::shadow::Shadow>, object: bool, bytes: &[u8]) {
    let now: Vec<u32> = bytes.chunks(BLOCK).map(hash).collect();
    let c = &OWNED_COUNTS[usize::from(!object)];
    c[0].fetch_add(1, Relaxed);
    c[1].fetch_add(bytes.len() as u64, Relaxed);
    let key = Arc::as_ptr(copy) as usize;
    let mut tables = OWNED.lock().unwrap_or_else(|e| e.into_inner());
    let tables = tables.get_or_insert_with(HashMap::new);
    if let Some((of, before)) = tables.get_mut(&key)
        && std::ptr::eq(of.as_ptr(), Arc::as_ptr(copy))
        && before.len() == now.len()
    {
        let differs = |i: usize| before[i] != now[i];
        let first = (0..now.len()).find(|&i| differs(i));
        let last = (0..now.len()).rev().find(|&i| differs(i));
        let block_len = |i: usize| if i + 1 == now.len() { bytes.len() - i * BLOCK } else { BLOCK };
        let same: usize = (0..now.len()).filter(|&i| !differs(i)).map(block_len).sum();
        c[2].fetch_add(1, Relaxed);
        c[3].fetch_add(bytes.len() as u64, Relaxed);
        c[4].fetch_add(same as u64, Relaxed);
        match (first, last) {
            (Some(a), Some(b)) => {
                c[5].fetch_add((b * BLOCK + block_len(b) - a * BLOCK) as u64, Relaxed);
            }
            _ => {
                c[6].fetch_add(1, Relaxed);
            }
        }
        *before = now;
        return;
    }
    // The tables of copies that are gone, now and then.
    if tables.len() >= 256 && tables.len().is_power_of_two() {
        tables.retain(|_, (of, _)| of.strong_count() != 0);
    }
    tables.insert(key, (Arc::downgrade(copy), now));
}

/// The lines, per frame over `frames` frames (nothing with the measurement
/// off or nothing counted).
pub(crate) fn line(frames: f64) {
    if !on() {
        return;
    }
    let mb = |v: u64| v as f64 / 1e6 / frames;
    let heap: Vec<[u64; 3]> = HEAP_COUNTS.iter().map(|c| [c[0].swap(0, Relaxed), c[1].swap(0, Relaxed), c[2].swap(0, Relaxed)]).collect();
    if heap.iter().any(|c| c[0] != 0) {
        const WORDS: [&str; EVENTS] = [
            "cache write-backs",
            "the frame heaps' flip",
            "transient releases",
            "transient kicks",
            "retired transient pages",
            "the material constants",
            "the record pool",
            "views' instance lists",
            "writes of ours",
        ];
        let by: Vec<String> = heap
            .iter()
            .zip(WORDS)
            .filter(|(c, _)| c[0] != 0)
            .map(|(c, words)| format!("{words} {:.2} / {:.2} / {:.2}", mb(c[0]), mb(c[1]), mb(c[2])))
            .collect();
        let sum = |i: usize| heap.iter().map(|c| c[i]).sum::<u64>();
        tracing::info!(
            "bytes sent again unchanged (CMAC_SAME_COUNT), the fed graphics heap, per frame over {frames:.0} frames, as MB \
             announced / of them in whole {BLOCK}-byte blocks sent before / of those in blocks that are as they were last \
             sent: all {:.2} / {:.2} / {:.2}; {}",
            mb(sum(0)),
            mb(sum(1)),
            mb(sum(2)),
            by.join(", "),
        );
    }
    for (i, words) in ["buffer objects", "taken buffers"].into_iter().enumerate() {
        let c = OWNED_COUNTS[i].each_ref().map(|c| c.swap(0, Relaxed));
        if c[0] == 0 {
            continue;
        }
        tracing::info!(
            "bytes sent again unchanged (CMAC_SAME_COUNT), {words}, per frame over {frames:.0} frames: {:.1} uploads of \
             {:.2} MB; {:.1} of them ({:.2} MB) of a copy sent before, of which {:.2} MB lie in {BLOCK}-byte blocks that are \
             as they were last sent; from the first block that differs to the last, {:.2} MB; {:.1} uploads with no block \
             that differs",
            c[0] as f64 / frames,
            mb(c[1]),
            c[2] as f64 / frames,
            mb(c[3]),
            mb(c[4]),
            mb(c[5]),
            c[6] as f64 / frames,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blocks_hash_is_never_the_unsent_mark_and_follows_its_bytes() {
        let zeros = [0u8; BLOCK];
        let mut one = zeros;
        one[BLOCK - 1] = 1;
        assert_ne!(hash(&zeros), 0);
        assert_ne!(hash(&[]), 0);
        assert_eq!(hash(&zeros), hash(&[0u8; BLOCK]));
        assert_ne!(hash(&zeros), hash(&one));
        // A short last block is told from a whole one of the same bytes.
        assert_ne!(hash(&zeros[..BLOCK - 8]), hash(&zeros));
    }
}
