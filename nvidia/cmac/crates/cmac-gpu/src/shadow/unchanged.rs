//! From vodka (skuza-oss/vodka, GPL-3.0-or-later), v0.9.0 (e71f45a), `mod unchanged` of
//! `crates/larp-gpu/src/shadow.rs` (c54de2c), 2026-12-22: as it stands there but for the
//! switch, which is on here unless `0` (`CMAC_UNLOCK_SKIP_UNCHANGED`; off there). Not with
//! `CMAC_OBJECT_SPANS`, which cuts every upload to what changed under the uploads' lock.
//!
//! `CMAC_UNLOCK_SKIP_UNCHANGED` (on unless `0`; needs
//! [`copy_off_lock`]): a close of a buffer object whose title bytes are
//! those its newest upload carried sends nothing.
//!
//! The title's unlock names no written range, so every close sends the
//! whole object ([`owned_upload`]). Where the bytes did not change, the
//! write-combined stores, the upload memory and the card's copy buy
//! nothing: the copy on the card already holds them.
//!
//! **What is compared.** A 64-bit hash of the object's title bytes, read
//! through the guarded reader into memory of ours a chunk at a time, against
//! the hash of the bytes the copy's newest upload carried. Uploads of a copy
//! are numbered as they are cut ([`Sent::cut`], under `OWNED_SENDS`, so in
//! the order they reach the card), and a hash is kept with the number of
//! the upload it was taken of ([`Sent::carried`]). A close is the same only
//! if the hash kept is of the newest cut: a first upload, an upload that
//! was not hashed, or one still being copied on another thread leaves
//! nothing to compare with, and the close goes up. So the card holds, after
//! the uploads queued, bytes that hash as the title's did after this close
//! began: what an upload of this close would have left there.
//!
//! **Whose copies.** A buffer object's uploaded copy while the object is in
//! its class (`crate::bufobj`): the layer's uploads are then the only
//! writers of the copy. Never a taken buffer's (the GPU writes those, and
//! the CPU may write the same bytes over what the GPU left), a readback
//! object's, or a copy written in place (`CMAC_OBJECT_DIRECT`).
//!
//! **What it costs where it does not pay.** Hashing is a pass over the
//! object. So a copy starts unhashed ([`FIRST_PASS`]); a close then takes
//! its hash on the way into upload memory ([`Look::Learn`]), the next one
//! hashes before deciding ([`Look::Probe`]), and each one that finds other
//! bytes doubles the closes passed over before the next look, to
//! [`MOST_MISSES`] doublings: an object that changes at every close pays
//! two passes in 65 closes.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard};

use super::Shadow;

/// Bytes mixed at a time, in three lanes of two words.
const STRIPE: usize = 48;
/// Title bytes read at a time into memory of ours before they are
/// hashed: whole stripes, small enough to stay in the first-level cache.
const CHUNK: usize = STRIPE * 512;
/// Closes of a new copy passed over before the first look: an object
/// written once more after its first use pays nothing.
const FIRST_PASS: u8 = 1;
/// Doublings of the closes passed over after a look that found other
/// bytes: 63 closes at most.
const MOST_MISSES: u8 = 6;

/// Whether closes look ([`super::copy_off_lock`] asked by the caller).
pub(super) fn on() -> bool {
    #[cfg(test)]
    if tests::FORCED.with(|f| f.get()) {
        return true;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = asked(std::env::var("CMAC_UNLOCK_SKIP_UNCHANGED").ok().as_deref());
        if on {
            tracing::info!(
                "buffer objects: a close whose bytes are those the copy's newest upload carried sends nothing \
                 (CMAC_UNLOCK_SKIP_UNCHANGED)"
            );
        }
        on
    })
}

fn asked(value: Option<&str>) -> bool {
    !value.is_some_and(|v| ["0", "off", "false", "no"].iter().any(|s| v.trim().eq_ignore_ascii_case(s)))
}

/// How a close takes its bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Look {
    /// Copied, not hashed.
    Plain,
    /// Copied, and hashed on the way: the next close can compare.
    Learn,
    /// Hashed first: the same as the newest upload's go nowhere.
    Probe,
}

/// What a copy keeps for it.
pub(super) struct Sent(Mutex<State>);

struct State {
    /// Uploads of the copy cut so far.
    cuts: u64,
    /// The upload whose bytes' hash is known, by its number, and the
    /// hash.
    known: Option<(u64, u64)>,
    /// Closes to pass over before the next look.
    pass: u8,
    /// Looks in a row that found other bytes.
    misses: u8,
}

impl Sent {
    pub(super) const fn new() -> Sent {
        Sent(Mutex::new(State { cuts: 0, known: None, pass: FIRST_PASS, misses: 0 }))
    }

    /// (Its own lock, under which nothing else is taken. Taken with
    /// `OWNED_SENDS` held at a cut, never the other way round.)
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A close begins: how it takes its bytes.
    pub(super) fn look(&self) -> Look {
        let mut s = self.state();
        if s.known.is_some_and(|(cut, _)| cut == s.cuts) {
            Look::Probe
        } else if s.pass > 0 {
            s.pass -= 1;
            Look::Plain
        } else {
            Look::Learn
        }
    }

    /// A close that looked ([`Look::Probe`]) read bytes that hash to
    /// `hash` (`None`: a page was not readable): whether the copy's
    /// newest upload carried the same, so that this close sends
    /// nothing. If not, the closes passed over before the next look
    /// double.
    pub(super) fn same(&self, hash: Option<u64>) -> bool {
        let mut s = self.state();
        if hash.is_some_and(|hash| s.known == Some((s.cuts, hash))) {
            s.misses = 0;
            return true;
        }
        s.misses = (s.misses + 1).min(MOST_MISSES);
        s.pass = (1 << s.misses) - 1;
        false
    }

    /// With `OWNED_SENDS` held, in the section that queues it: an
    /// upload of the copy is cut. Its number: what was known is of an
    /// older upload from now on.
    pub(super) fn cut(&self) -> u64 {
        let mut s = self.state();
        s.cuts += 1;
        s.cuts
    }

    /// The upload cut as `cut` carried bytes that hash to `hash`. Kept
    /// unless a later upload's hash is (closes of one copy read one
    /// after the other, `Shadow::closing`; this holds without it too).
    pub(super) fn carried(&self, cut: u64, hash: u64) {
        let mut s = self.state();
        if s.known.is_none_or(|(known, _)| known < cut) {
            s.known = Some((cut, hash));
        }
    }
}

/// Since the last line: closes that sent nothing and their bytes,
/// looks that found other bytes, closes hashed on their way up, and
/// the bytes hashed.
static COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
const SAME: usize = 0;
const SAME_BYTES: usize = 1;
const OTHER: usize = 2;
const LEARNED: usize = 3;
const HASHED_BYTES: usize = 4;

fn count(at: usize, n: u64) {
    COUNTS[at].fetch_add(n, Relaxed);
}

/// How the close of `shadow`, an upload copied with the lock let go,
/// takes its bytes.
pub(super) fn look(shadow: &Shadow) -> Look {
    match &shadow.uploaded {
        Some(object) if on() && object.in_class() && shadow.object_direct.is_none() && shadow.readback.is_none() => {
            let look = shadow.sent.look();
            if look == Look::Learn {
                count(LEARNED, 1);
                count(HASHED_BYTES, shadow.len);
            }
            look
        }
        _ => Look::Plain,
    }
}

/// A close of `shadow` that looks ([`Look::Probe`]): whether its title
/// bytes, read now, are those its newest upload carried, so that
/// nothing goes up (counted). Takes no lock of the uploads. Called with
/// the copy's own lock held (`Shadow::closing`), as every close that
/// notes the object's bytes for the check is.
pub(super) fn same(shadow: &Shadow) -> bool {
    let Some(object) = &shadow.uploaded else { return false };
    count(HASHED_BYTES, shadow.len);
    let hash = hash_title(object.start, object.len);
    // (The class asked after the bytes are read: an object that left it
    // meanwhile goes up, as every close of one outside it does.)
    if !shadow.sent.same(hash) || !object.in_class() {
        count(OTHER, 1);
        return false;
    }
    count(SAME, 1);
    count(SAME_BYTES, shadow.len);
    // The check's hash is of the object's last event: taken again, the
    // bytes being those that went up before.
    #[cfg(feature = "diagnostics")]
    crate::bufobj::check::now(object);
    true
}

/// With the frame line, when in use.
pub(super) fn line(frames: f64) {
    if !super::copy_off_lock() || !on() {
        return;
    }
    let c: [u64; 5] = std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed));
    tracing::info!(
        "buffer objects' closes with the bytes their copy holds, not sent again (CMAC_UNLOCK_SKIP_UNCHANGED) per frame: \
         {:.1} ({:.3} MB); looked and found other bytes {:.1}; hashed on the way up {:.1}; hashed {:.3} MB",
        c[SAME] as f64 / frames,
        c[SAME_BYTES] as f64 / 1e6 / frames,
        c[OTHER] as f64 / frames,
        c[LEARNED] as f64 / frames,
        c[HASHED_BYTES] as f64 / 1e6 / frames,
    );
}

// ----- The hash -----

/// The lanes' constants (odd, of mixed bits).
const KEYS: [u64; 4] = [0x2d35_8dcc_aa6c_78a5, 0x8bb8_4b93_962e_acc9, 0x4b33_a62e_d433_d4a3, 0x4d5a_2da5_1de1_aa47];

/// The 128-bit product of `a` and `b`, its halves folded: every bit of
/// either word reaches every bit of the result.
#[inline(always)]
fn fold(a: u64, b: u64) -> u64 {
    let product = u128::from(a) * u128::from(b);
    product as u64 ^ (product >> 64) as u64
}

#[inline(always)]
fn word(stripe: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(stripe[at..at + 8].try_into().unwrap())
}

/// A hash of a run of bytes given in chunks of whole stripes and a
/// last part: the same for the same bytes however they are cut. It
/// tells unchanged bytes from changed ones; it is no defence against
/// bytes made to collide.
struct Hasher {
    lanes: [u64; 3],
    len: u64,
}

impl Hasher {
    fn new() -> Hasher {
        Hasher { lanes: [KEYS[0], KEYS[1], KEYS[2]], len: 0 }
    }

    /// `bytes`: whole stripes.
    #[inline]
    fn stripes(&mut self, bytes: &[u8]) {
        debug_assert!(bytes.len().is_multiple_of(STRIPE));
        let [mut a, mut b, mut c] = self.lanes;
        for s in bytes.chunks_exact(STRIPE) {
            a = fold(word(s, 0) ^ KEYS[1], word(s, 8) ^ a);
            b = fold(word(s, 16) ^ KEYS[2], word(s, 24) ^ b);
            c = fold(word(s, 32) ^ KEYS[3], word(s, 40) ^ c);
        }
        self.lanes = [a, b, c];
        self.len += bytes.len() as u64;
    }

    /// `rest`: the bytes after the last whole stripe, fewer than one.
    fn finish(mut self, rest: &[u8]) -> u64 {
        debug_assert!(rest.len() < STRIPE);
        if !rest.is_empty() {
            let mut last = [0u8; STRIPE];
            last[..rest.len()].copy_from_slice(rest);
            self.stripes(&last);
            self.len -= (STRIPE - rest.len()) as u64;
        }
        let [a, b, c] = self.lanes;
        fold(fold(a ^ KEYS[3], b ^ self.len), c ^ KEYS[0])
    }
}

/// The hash of `bytes`.
#[cfg(any(test, feature = "diagnostics"))]
pub(super) fn hash(bytes: &[u8]) -> u64 {
    let whole = bytes.len() - bytes.len() % STRIPE;
    let mut hasher = Hasher::new();
    hasher.stripes(&bytes[..whole]);
    hasher.finish(&bytes[whole..])
}

thread_local! {
    /// The chunk title bytes are read into (made at a thread's first look).
    static SCRATCH: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The hash of `len` bytes that `read` gives a chunk at a time (the
/// bytes from `at` on, into memory of ours; false if it cannot), each
/// chunk handed to `each` once read. `None` if a read failed: what
/// `each` was handed until then is of no use.
fn hash_chunks(len: usize, mut read: impl FnMut(usize, &mut [u8]) -> bool, mut each: impl FnMut(usize, &[u8])) -> Option<u64> {
    SCRATCH.with(|scratch| {
        let mut scratch = scratch.borrow_mut();
        scratch.resize(CHUNK, 0);
        let mut hasher = Hasher::new();
        let mut at = 0;
        while len - at >= CHUNK {
            if !read(at, &mut scratch) {
                return None;
            }
            hasher.stripes(&scratch);
            each(at, &scratch);
            at += CHUNK;
        }
        let last = &mut scratch[..len - at];
        if !last.is_empty() {
            if !read(at, last) {
                return None;
            }
            each(at, last);
        }
        let whole = last.len() - last.len() % STRIPE;
        hasher.stripes(&last[..whole]);
        Some(hasher.finish(&last[whole..]))
    })
}

/// The hash of the `len` bytes of title memory at `start`, read now;
/// `None` if a page of them is not readable.
fn hash_title(start: usize, len: usize) -> Option<u64> {
    hash_chunks(len, |at, chunk| crate::host::read_title((start + at) as *const u8, chunk), |_, _| {})
}

/// The bytes of title memory at `start` into `into` (upload memory:
/// written, never read), and their hash, taken of each chunk in memory
/// of ours on its way. `None` if a page is not readable (`into` is then
/// written in part).
#[cfg(not(feature = "diagnostics"))]
pub(super) fn read_hashed(start: usize, into: &mut [u8]) -> Option<u64> {
    hash_chunks(
        into.len(),
        |at, chunk| crate::host::read_title((start + at) as *const u8, chunk),
        |at, chunk| into[at..at + chunk.len()].copy_from_slice(chunk),
    )
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    thread_local! {
        /// A test's closes look, whatever the environment says.
        pub(in crate::shadow) static FORCED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    fn bytes(len: usize, salt: u64) -> Vec<u8> {
        let mut x = salt.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect()
    }

    /// [`hash_chunks`] over `source`, with what `each` was handed.
    fn chunked(source: &[u8]) -> (Option<u64>, Vec<u8>) {
        let mut seen = vec![0u8; source.len()];
        let hash = hash_chunks(
            source.len(),
            |at, chunk| {
                chunk.copy_from_slice(&source[at..at + chunk.len()]);
                true
            },
            |at, chunk| seen[at..at + chunk.len()].copy_from_slice(chunk),
        );
        (hash, seen)
    }

    #[test]
    fn the_hash_is_of_the_bytes_however_they_are_cut_into_chunks() {
        for len in [0, 1, 7, 8, 47, 48, 49, 95, 96, 4099, CHUNK - 1, CHUNK, CHUNK + 1, CHUNK + STRIPE, 2 * CHUNK + 95] {
            let source = bytes(len, len as u64 + 1);
            let (hash, seen) = chunked(&source);
            assert_eq!(hash, Some(super::hash(&source)), "{len}");
            assert_eq!(seen, source, "{len}: every byte is handed on once, in place");
        }
    }

    #[test]
    fn a_read_that_fails_gives_no_hash() {
        for (len, fail_at) in [(1, 0), (CHUNK, 0), (2 * CHUNK + 5, CHUNK), (2 * CHUNK + 5, 2 * CHUNK)] {
            let mut handed = 0;
            let hash = hash_chunks(
                len,
                |at, chunk| {
                    chunk.fill(0x11);
                    at != fail_at
                },
                |_, chunk| handed += chunk.len(),
            );
            assert_eq!(hash, None, "{len} {fail_at}");
            assert_eq!(handed, fail_at, "nothing of the chunk that failed is handed on");
        }
    }

    #[test]
    fn any_changed_byte_changes_the_hash() {
        let len = 3 * STRIPE + 21;
        let source = bytes(len, 7);
        let h = hash(&source);
        for at in 0..len {
            for bit in [0x01u8, 0x80] {
                let mut other = source.clone();
                other[at] ^= bit;
                assert_ne!(hash(&other), h, "byte {at} bit {bit:#x}");
            }
        }
        // The length is part of it: zeros added or taken at the end.
        let mut longer = source.clone();
        longer.push(0);
        assert_ne!(hash(&longer), h);
        for zeros in 0..=2 * STRIPE {
            assert_ne!(hash(&vec![0u8; zeros]), hash(&vec![0u8; zeros + 1]), "{zeros} zeros");
        }
    }

    /// Changes that a multiply-only mix lets cancel: the top bits of
    /// two words of one lane (two floats negated), two stripes or two
    /// lanes swapped.
    #[test]
    fn changes_that_pair_up_do_not_cancel() {
        let source = bytes(8 * STRIPE, 3);
        let h = hash(&source);
        for (a, b) in [(7, 15), (7, STRIPE + 7), (15, STRIPE + 15), (3, 7), (STRIPE + 31, 5 * STRIPE + 31)] {
            let mut other = source.clone();
            other[a] ^= 0x80;
            other[b] ^= 0x80;
            assert_ne!(hash(&other), h, "top bits of bytes {a} and {b}");
        }
        let mut swapped = source.clone();
        swapped.copy_within(STRIPE..2 * STRIPE, 0);
        swapped[STRIPE..2 * STRIPE].copy_from_slice(&source[..STRIPE]);
        assert_ne!(hash(&swapped), h, "two stripes swapped");
        let mut lanes = source.clone();
        lanes.copy_within(16..32, 0);
        lanes[16..32].copy_from_slice(&source[..16]);
        assert_ne!(hash(&lanes), h, "two lanes swapped");
        // No two of many buffers that differ a little share a hash.
        let mut seen = std::collections::HashSet::new();
        for i in 0..4096u32 {
            let mut other = source.clone();
            other[100..104].copy_from_slice(&i.to_le_bytes());
            assert!(seen.insert(hash(&other)), "{i}");
        }
    }

    #[test]
    fn the_switch_is_on_unless_turned_off() {
        for off in ["0", " 0 ", "off", "OFF", "false", "no"] {
            assert!(!asked(Some(off)), "{off:?}");
        }
        for on in [None, Some(""), Some("1"), Some("on")] {
            assert!(asked(on), "{on:?}");
        }
    }

    #[test]
    fn a_copy_learns_then_looks_and_backs_off_where_the_bytes_change() {
        let sent = Sent::new();
        // Its first upload and the close after it: nothing hashed.
        assert_eq!(sent.cut(), 1);
        assert_eq!(sent.look(), Look::Plain);
        assert_eq!(sent.cut(), 2);
        // The next is hashed on its way, and the one after looks.
        assert_eq!(sent.look(), Look::Learn);
        let cut = sent.cut();
        sent.carried(cut, 0xaa);
        for _ in 0..3 {
            assert_eq!(sent.look(), Look::Probe);
            assert!(sent.same(Some(0xaa)), "the same bytes: nothing cut, and the next close looks again");
        }
        // Other bytes: sent unhashed, and one close is passed over.
        assert_eq!(sent.look(), Look::Probe);
        assert!(!sent.same(Some(0xbb)));
        sent.cut();
        assert_eq!(sent.look(), Look::Plain);
        sent.cut();
        assert_eq!(sent.look(), Look::Learn);
        let cut = sent.cut();
        sent.carried(cut, 0xbb);
        // Other bytes at each look: 3, 7, ... 63 closes passed over.
        for passed in [3u32, 7, 15, 31, 63, 63, 63] {
            assert_eq!(sent.look(), Look::Probe);
            assert!(!sent.same(Some(0xcc)));
            sent.cut();
            for _ in 0..passed {
                assert_eq!(sent.look(), Look::Plain);
                sent.cut();
            }
            assert_eq!(sent.look(), Look::Learn);
            let cut = sent.cut();
            sent.carried(cut, 0xbb);
        }
        // The same bytes once: the count of misses starts over.
        assert_eq!(sent.look(), Look::Probe);
        assert!(sent.same(Some(0xbb)));
        assert_eq!(sent.look(), Look::Probe);
        assert!(!sent.same(Some(0xdd)));
        sent.cut();
        assert_eq!(sent.look(), Look::Plain);
        sent.cut();
        assert_eq!(sent.look(), Look::Learn);
    }

    #[test]
    fn only_the_newest_uploads_hash_is_compared_with() {
        // An upload cut since (a first upload, an unhashed close, one
        // on another thread still copying): nothing to compare with.
        let sent = Sent::new();
        let first = sent.cut();
        sent.carried(first, 0xaa);
        assert_eq!(sent.look(), Look::Probe);
        let second = sent.cut();
        assert!(!sent.same(Some(0xaa)), "the newest upload's bytes are not known");
        assert_ne!(sent.look(), Look::Probe);
        // Two closes that end their reads out of order: the later cut's
        // hash stays.
        sent.carried(second, 0xbb);
        sent.carried(first, 0xaa);
        assert_eq!(sent.look(), Look::Probe);
        assert!(!sent.same(Some(0xaa)));
        sent.carried(second, 0xbb);
        assert!(sent.same(Some(0xbb)));
        // Bytes that could not be read are never the same.
        assert!(!sent.same(None));
    }

    /// One object closed again and again, with its bytes changed at
    /// some closes and not at others (and changed back): the card,
    /// after the uploads queued, always holds the title's bytes.
    #[test]
    fn the_card_holds_the_titles_bytes_after_every_close_looked_or_not() {
        let mut x = 0x1234_5678_9abc_def1u64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let versions: Vec<Vec<u8>> = (0..4).map(|v| bytes(3 * STRIPE + 5, v)).collect();
        let sent = Sent::new();
        let mut title = versions[0].clone();
        let mut card = Vec::new();
        let (mut same, mut sends) = (0, 0);
        // Its first upload.
        sent.cut();
        card.clone_from(&title);
        for close in 0..30_000 {
            // Long runs of the same bytes, then a change at every other
            // close (to bytes it held before, among others).
            let every = if close < 20_000 { 40 } else { 2 };
            if next() % every == 0 {
                title.clone_from(&versions[(next() % 4) as usize]);
            }
            if close == 20_000 {
                assert!(same > 4 * sends, "an object that seldom changes seldom goes up: {same} of {}", same + sends);
            }
            let look = sent.look();
            if look == Look::Probe && sent.same(Some(hash(&title))) {
                same += 1;
            } else {
                let cut = sent.cut();
                card.clone_from(&title);
                sends += 1;
                if look == Look::Learn {
                    sent.carried(cut, hash(&title));
                }
            }
            assert_eq!(card, title, "close {close}");
        }
    }
}
