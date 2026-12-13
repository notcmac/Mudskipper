//! The title's own list of pipelines (`MUD_PRECOMPILED_LOG=1`, off unless
//! set; the decompile review's compile-ahead step a, 2026-12-12): what the
//! title asks device methods 0x1c8 and 0x218 for, and whether the pipelines
//! it then makes the ordinary way are named by it.
//!
//! What the title does (its executable 1.0.2.1, image offsets):
//!
//! - It keeps a cache of precompiled pipelines (a file named with
//!   `.d3d12PipelineCache`, +0x5a161e0; header checked by +0x248f400, read
//!   by +0x248e070 into 0x70-byte entries and one blob).
//! - When it makes a graphics pipeline (+0x24771a0, from +0x2476e20) it
//!   keeps it by its key and queues a job (+0x24772f0, at most eight at a
//!   time) that runs +0x24774c0: for each cached variant of that pipeline
//!   it calls device method 0x1c8 with `&entry[8]` (the root signature,
//!   then the cache's words; the variant's key is `entry[3..7]`, 0x40
//!   bytes before), and keeps what comes back in a map.
//! - Its compute pipelines (+0x247fd30) first try +0x2480050: a cached
//!   one's description (`node + 0x18`, its key at `node + 0x10`) through
//!   method 0x218; on failure the ordinary method 0x1f0 right after, on the
//!   same thread.
//!
//! Mudskipper answers both E_NOTIMPL (`crate::device`, unchanged), so the
//! graphics variants are made later, the ordinary way, when first used.
//! This module logs every call's description (the 0x40 bytes before it and
//! after it, and the first 64 bytes behind each of its first six words that
//! look like addresses), keeps every word it saw, and for each pipeline the
//! title then makes says whether one of its shaders' container addresses or
//! container digests (the `DXBC` header's 16 bytes, as two words) is among
//! them, and whether it followed a call on the same thread. A
//! `MUD_FRESH_WHY` line says it too (`named_by_precompiled_list`). The
//! question: does the title's own list name the pipelines that freeze in
//! play? If so, step b makes them at the call (the host's workers, the title
//! still answered E_NOTIMPL).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// Whether `MUD_PRECOMPILED_LOG` is on.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_PRECOMPILED_LOG"))
}

/// Bytes read before and after a description.
const AROUND: usize = 0x40;
/// Words behind which 64 bytes are read, at most.
const POINTED: usize = 6;
/// Lines of calls said at most (a guard; the counts go on).
const MOST_LINES: u64 = 100_000;
/// Words kept at most.
const MOST_WORDS: usize = 2_000_000;

/// Whether `w` looks like an address of the title's (user space, 8-aligned,
/// above the first 64 KiB).
pub(crate) fn address_like(w: u64) -> bool {
    (0x1_0000..0x7fff_ffff_0000).contains(&w) && w.is_multiple_of(8)
}

/// The 64-bit words of `bytes` (little-endian; a short tail left out).
pub(crate) fn words(bytes: &[u8]) -> Vec<u64> {
    bytes.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap_or_default())).collect()
}

/// A shader container's digest as two words (`DXBC` then 16 bytes), if it
/// has that header.
pub(crate) fn digest(container: &[u8]) -> Option<[u64; 2]> {
    if container.len() < 20 || &container[..4] != b"DXBC" {
        return None;
    }
    let w = |at: usize| u64::from_le_bytes(container[at..at + 8].try_into().unwrap_or_default());
    Some([w(4), w(12)])
}

/// Which call first showed a word: the method (0x1c8, 0x218) and its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Seen {
    pub(crate) slot: u16,
    pub(crate) call: u32,
}

/// Every word the calls showed (worth keeping: 0x10000 and up), with the
/// call that first showed it.
#[derive(Default)]
pub(crate) struct Words {
    seen: HashMap<u64, Seen>,
}

impl Words {
    /// Keeps `words` as shown by `by` (the first call to show one keeps it).
    pub(crate) fn keep(&mut self, words: impl IntoIterator<Item = u64>, by: Seen) {
        for w in words {
            if w < 0x1_0000 || self.seen.len() >= MOST_WORDS {
                continue;
            }
            self.seen.entry(w).or_insert(by);
        }
    }

    /// The first of `candidates` (a word and what it is) shown by a call.
    pub(crate) fn find<'a>(&self, candidates: &[(u64, &'a str)]) -> Option<(Seen, &'a str, u64)> {
        candidates.iter().find_map(|&(w, what)| self.seen.get(&w).map(|&s| (s, what, w)))
    }

    pub(crate) fn len(&self) -> usize {
        self.seen.len()
    }
}

static WORDS: Mutex<Option<Words>> = Mutex::new(None);
/// Pipelines named by a call, by key: how.
static NAMED: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

static CALLS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static CREATED: AtomicU64 = AtomicU64::new(0);
static BY_ADDRESS: AtomicU64 = AtomicU64::new(0);
static BY_DIGEST: AtomicU64 = AtomicU64::new(0);
static AFTER_A_CALL: AtomicU64 = AtomicU64::new(0);
static LINES: AtomicU64 = AtomicU64::new(0);
static LAST_SUMMARY: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// The last call on this thread not yet followed by a pipeline made.
    static LAST_CALL: Cell<Option<Seen>> = const { Cell::new(None) };
    /// The container addresses of the shaders being copied for the next
    /// pipeline (`note_address`).
    static ADDRESSES: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

/// Device method `slot` (0x1c8 or 0x218), its `call`th time, with
/// `desc`: logged and its words kept.
pub(crate) fn called(slot: usize, call: u32, desc: *const u8) {
    if !on() || desc.is_null() {
        return;
    }
    let by = Seen { slot: slot as u16, call };
    CALLS[usize::from(slot == 0x218)].fetch_add(1, Relaxed);
    LAST_CALL.with(|c| c.set(Some(by)));
    let start = (desc as usize).saturating_sub(AROUND);
    let mut around = [0u8; 2 * AROUND];
    let read = crate::host::read_into(start as *const u8, &mut around);
    let around_words = if read { words(&around) } else { Vec::new() };
    let mut kept = around_words.clone();
    let mut behind = Vec::new();
    for &w in around_words[around_words.len().min(AROUND / 8)..].iter().filter(|&&w| address_like(w)).take(POINTED) {
        let mut block = [0u8; 64];
        if crate::host::read_into(w as *const u8, &mut block) {
            let b = words(&block);
            behind.push(format!("{w:#x}: {:x?}", b));
            kept.extend(b);
        }
    }
    let total = {
        let mut words = WORDS.lock().unwrap_or_else(|e| e.into_inner());
        let words = words.get_or_insert_with(Words::default);
        words.keep(kept, by);
        words.len()
    };
    if LINES.fetch_add(1, Relaxed) < MOST_LINES {
        tracing::info!(
            slot = format_args!("{slot:#x}"),
            call,
            thread = ?std::thread::current().id(),
            frame = crate::frame::current(),
            description = format_args!("{desc:p}"),
            before = format_args!("{:x?}", &around_words[..around_words.len().min(AROUND / 8)]),
            from_it = format_args!("{:x?}", &around_words[around_words.len().min(AROUND / 8)..]),
            behind = %behind.join(" | "),
            words_kept = total,
            "precompiled list: the title asks for a cached pipeline (answered E_NOTIMPL; 0x1c8: a graphics variant, its key 0x28..0x40 before; 0x218: a compute one, its key 8 before) (MUD_PRECOMPILED_LOG)"
        );
    }
}

/// A shader container at `address` is being copied for the next pipeline
/// made on this thread.
pub(crate) fn note_address(address: *const u8) {
    if on() {
        ADDRESSES.with(|a| a.borrow_mut().push(address as u64));
    }
}

/// The title made the pipeline `key` of `shaders`: whether the calls named
/// it, said, and kept for [`named`].
pub(crate) fn created(key: &str, shaders: &[std::sync::Arc<super::Shader>]) {
    if !on() {
        return;
    }
    let addresses = ADDRESSES.with(|a| std::mem::take(&mut *a.borrow_mut()));
    let after = LAST_CALL.with(|c| c.take());
    CREATED.fetch_add(1, Relaxed);
    let mut candidates: Vec<(u64, &str)> = addresses.iter().map(|&a| (a, "a container's address")).collect();
    for s in shaders {
        if let Some([a, b]) = digest(&s.container) {
            candidates.push((a, "a container's digest"));
            candidates.push((b, "a container's digest"));
        }
    }
    let found = WORDS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|w| w.find(&candidates));
    if let Some((_, what, _)) = found {
        (if what.contains("address") { &BY_ADDRESS } else { &BY_DIGEST }).fetch_add(1, Relaxed);
    }
    if after.is_some() {
        AFTER_A_CALL.fetch_add(1, Relaxed);
    }
    if found.is_some() || after.is_some() {
        let how = [
            found.map(|(s, what, w)| format!("{what} {w:#x} in call {} of {:#x}", s.call, s.slot)),
            after.map(|s| format!("made right after call {} of {:#x} on this thread", s.call, s.slot)),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("; ");
        if LINES.fetch_add(1, Relaxed) < MOST_LINES {
            let programs: Vec<String> = shaders.iter().map(|s| format!("{} {} {}", s.stage, s.hash, s.program_name())).collect();
            tracing::info!(
                key,
                programs = programs.join(" + ").as_str(),
                how = how.as_str(),
                frame = crate::frame::current(),
                "precompiled list: a pipeline the title made the ordinary way, named by its cached list (MUD_PRECOMPILED_LOG)"
            );
        }
        NAMED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(key.to_owned(), how);
    }
    summary();
}

/// How the calls named pipeline `key`, if they did (`None` with the switch
/// off: not looked at).
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) fn named(key: &str) -> Option<String> {
    if !on() {
        return None;
    }
    Some(
        NAMED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|n| n.get(key).cloned())
            .unwrap_or_else(|| "no".to_owned()),
    )
}

/// Every 10 s at most: the counts.
fn summary() {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let last = LAST_SUMMARY.load(Relaxed);
    if now < last + 10 || LAST_SUMMARY.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    tracing::info!(
        calls_0x1c8 = CALLS[0].load(Relaxed),
        calls_0x218 = CALLS[1].load(Relaxed),
        pipelines_made = CREATED.load(Relaxed),
        named_by_address = BY_ADDRESS.load(Relaxed),
        named_by_digest = BY_DIGEST.load(Relaxed),
        right_after_a_call = AFTER_A_CALL.load(Relaxed),
        "precompiled list: calls since the start, pipelines the title made the ordinary way since, and how many its list named (MUD_PRECOMPILED_LOG)"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_told_from_other_words() {
        assert!(address_like(0x1_4000_0000));
        assert!(address_like(0x1b8_4870_edb0));
        assert!(!address_like(0x1_4000_0004));
        assert!(!address_like(0x8000));
        assert!(!address_like(0xffff_8000_0000_0000));
        assert!(!address_like(0x3f80_0000_0000_0000));
    }

    #[test]
    fn words_are_little_endian_and_whole() {
        let mut bytes = (1u64..=3).flat_map(u64::to_le_bytes).collect::<Vec<_>>();
        bytes.push(0xff);
        assert_eq!(words(&bytes), vec![1, 2, 3]);
    }

    #[test]
    fn a_digest_is_the_dxbc_headers_sixteen_bytes() {
        let mut c = b"DXBC".to_vec();
        c.extend(0x1122_3344_5566_7788u64.to_le_bytes());
        c.extend(0x99aa_bbcc_ddee_ff00u64.to_le_bytes());
        c.extend([0; 8]);
        assert_eq!(digest(&c), Some([0x1122_3344_5566_7788, 0x99aa_bbcc_ddee_ff00]));
        assert_eq!(digest(b"DXIL0123456789abcdef01"), None);
        assert_eq!(digest(b"DXBC"), None);
    }

    #[test]
    fn the_first_call_to_show_a_word_keeps_it() {
        let mut w = Words::default();
        let first = Seen { slot: 0x1c8, call: 1 };
        let second = Seen { slot: 0x218, call: 7 };
        w.keep([0x1_0000_0000, 5, 0x2_0000_0000], first);
        w.keep([0x2_0000_0000, 0x3_0000_0000], second);
        assert_eq!(w.len(), 3);
        assert_eq!(w.find(&[(5, "small"), (0x9, "none")]), None);
        assert_eq!(w.find(&[(0x7, "none"), (0x2_0000_0000, "address")]), Some((first, "address", 0x2_0000_0000)));
        assert_eq!(w.find(&[(0x3_0000_0000, "digest")]), Some((second, "digest", 0x3_0000_0000)));
    }
}
