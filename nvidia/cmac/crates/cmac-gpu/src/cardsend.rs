//! What goes up to copies in the card's memory goes up as it was when its
//! submission was prepared, from memory of the submission's own, in the
//! card's memory the CPU writes when there is some (`CMAC_SEND_BAR=1`;
//! `=own`: the same memory in the PC's upload heap; `=0`, and unset: off,
//! as before: off by default since 2026-12-06, not yet tried on an NVIDIA
//! card). On an AMD card `CMAC_AMD_SEND_BAR` (off by default) takes unset
//! as `1` (sc-new-02, `crate::amd_speed::texture_upload::SEND_BAR`); an
//! explicit `CMAC_SEND_BAR` value wins.
//! Ported from Mudskipper (`mudskipper-gpu` `host/send.rs`, `MUD_SEND_OWN`
//! and `MUD_SEND_BAR`, GPL-3.0-or-later), engine exchange §4.9. Each range
//! is a copy, as here before; with `CMAC_SEND_PAIRS=1` (and a snapshot:
//! `CMAC_SEND_BAR` on) runs of whole words up to 256 bytes go as pairs of
//! offset and value instead, stored by one dispatch per copy ([`pairs_on`]).
//!
//! The sends (`Host::card_before`) were copies out of the copies' CPU sides
//! in the PC's memory, which the card makes when it comes to the
//! submission. By then later submissions may be prepared, and their
//! refreshes have written the same CPU sides: the earlier submission's
//! shaders then read a later one's bytes (the title's buffer copies are
//! done by us as a submission is prepared: "a value to a buffer, a draw
//! that reads it" in one submission and another value in the next is
//! ordinary). So each submission's bytes are copied out of the CPU sides
//! when they are taken from the dirty lists ([`take`]), and the card copies
//! them from there. In the card's memory those copies cross no bus on the
//! drawing queue (Mudskipper: the card's sending 0.21 to 0.03 ms a frame);
//! the CPU's stores cross it instead.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;

use crate::shadow::Shadow;

/// Where the snapshots are: `None` off, `Some(true)` the card's memory the
/// CPU writes (else the upload heap), `Some(false)` the upload heap.
fn wanted() -> Option<bool> {
    static ON: OnceLock<Option<bool>> = OnceLock::new();
    *ON.get_or_init(|| {
        let v = std::env::var("CMAC_SEND_BAR").ok();
        let amd = crate::amd_speed::texture_upload::SEND_BAR.on();
        let on = mode(v.as_deref(), amd);
        if let Some(bar) = on {
            tracing::info!(
                in_card_memory = bar,
                amd_default = amd && v.as_deref().is_none_or(|v| v.trim().is_empty()),
                "copies in the card's memory: each submission's changed bytes sent from a snapshot of its own (CMAC_SEND_BAR)"
            );
        }
        on
    })
}

/// [`wanted`]'s answer for `CMAC_SEND_BAR`'s value (`None`: unset) and
/// whether `CMAC_AMD_SEND_BAR` is on (an AMD card only): unset (or empty)
/// is off, or the card's memory with the AMD switch; a set value wins.
pub(crate) fn mode(value: Option<&str>, amd_default: bool) -> Option<bool> {
    let v = value.unwrap_or_default().trim().to_ascii_lowercase();
    match v.as_str() {
        // (Off by default since 2026-12-06: not yet tried on an NVIDIA
        // card; `1` turns it on.)
        "1" | "bar" => Some(true),
        "own" | "ram" => Some(false),
        "" if amd_default => Some(true),
        _ => None,
    }
}

/// The spare snapshot memory now, bytes.
fn spare_bytes() -> u64 {
    SPARE.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|m| m.size).sum()
}

/// A submission's snapshot memory, mapped.
struct Memory {
    buffer: ID3D12Resource,
    data: usize,
    size: u64,
}

// SAFETY: a D3D12 object (free-threaded) and its mapping, with one owner.
unsafe impl Send for Memory {}

/// What submissions that have run gave back, the largest first.
static SPARE: Mutex<Vec<Memory>> = Mutex::new(Vec::new());

/// At most this much is kept spare.
const KEPT: u64 = 256 << 20;

/// Lets go of the spare snapshot memory (the commit valve,
/// `crate::commit`).
pub(crate) fn let_go_spare() {
    let spare = std::mem::take(&mut *SPARE.lock().unwrap_or_else(|e| e.into_inner()));
    crate::amd_speed::texture_upload::send_pool(false, spare.iter().map(|m| m.size).sum());
    crate::releases::release_each(spare, |m| m.size);
}

/// Since the last look: bytes taken into snapshots, and memory made.
pub(crate) static STATS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

fn memory(host: &crate::host::Host, bar: bool, size: u64) -> Option<Memory> {
    {
        let mut spare = SPARE.lock().unwrap_or_else(|e| e.into_inner());
        let fit = spare.iter().enumerate().filter(|(_, m)| m.size >= size).min_by_key(|(_, m)| m.size).map(|(i, _)| i);
        if let Some(i) = fit {
            return Some(spare.swap_remove(i));
        }
    }
    // By doubles, so that the next of about this size finds it.
    let size = size.max(4 << 20).next_power_of_two();
    let mapped = if bar { host.card_mapped_buffer_as(crate::hostmem::Pool::Copies, size, false) } else { None };
    let (buffer, data) = match mapped {
        Some(made) => made,
        None => host.upload_buffer(crate::hostmem::Pool::Copies, size)?,
    };
    crate::host::name(&buffer, || "cmac: bytes a submission sends up".into());
    STATS[1].fetch_add(size, Ordering::Relaxed);
    crate::amd_speed::texture_upload::send_pool(true, size);
    Some(Memory { buffer, data: data as usize, size })
}

/// Whether runs of whole words up to [`SHORT`] bytes go up as pairs of
/// offset and value, stored by one dispatch per copy, in place of a copy
/// each (`CMAC_SEND_PAIRS=1`; off without it). Only with a snapshot
/// (`CMAC_SEND_BAR` on): the pairs are written when it is taken.
///
/// A refresh that sends only what changed makes many short runs (Mudskipper
/// saw some 80,000 runs of a few words a frame), and each copy command costs
/// the card more than its bytes; one dispatch stores them all.
pub(crate) fn pairs_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = std::env::var("CMAC_SEND_PAIRS").is_ok_and(|v| v.trim() == "1");
        let on = asked && wanted().is_some();
        if on {
            tracing::info!("copies in the card's memory: short runs sent as pairs of offset and value (CMAC_SEND_PAIRS)");
        } else if asked {
            tracing::warn!("CMAC_SEND_PAIRS=1 is left off: it needs the snapshot of CMAC_SEND_BAR (1 or own)");
        }
        on
    })
}

/// Runs up to this many bytes go as pairs ([`pairs_on`]).
const SHORT: usize = 256;

/// Whether the run `[a, b)` of a copy goes as pairs: whole words (a byte
/// beside them in a word may be the card's), short.
fn short(a: usize, b: usize) -> bool {
    b - a <= SHORT && a.is_multiple_of(4) && b.is_multiple_of(4)
}

/// Of a range that goes as pairs, in [`Sent::at`].
const PAIRED: u64 = u64::MAX;

/// Where each copy's bytes go in a snapshot: per range its place
/// ([`PAIRED`] for one that goes as pairs, with `pairs`), then the copy's
/// pairs (where, how many); and the bytes in all. Each piece starts on 16.
fn layout<'a>(copies: impl Iterator<Item = &'a [(usize, usize)]>, pairs: bool) -> (Vec<Vec<u64>>, Vec<(u64, u32)>, u64) {
    let mut total = 0u64;
    let mut at = Vec::new();
    let mut paired = Vec::new();
    for ranges in copies {
        let mut words = 0u64;
        at.push(
            ranges
                .iter()
                .map(|&(a, b)| {
                    if pairs && short(a, b) {
                        words += ((b - a) / 4) as u64;
                        return PAIRED;
                    }
                    let here = total;
                    total += ((b - a) as u64).next_multiple_of(16);
                    here
                })
                .collect(),
        );
        paired.push((total, words as u32));
        total += (words * 8).next_multiple_of(16);
    }
    (at, paired, total)
}

/// Writes the pairs of the runs of `ranges` that go as pairs ([`short`]):
/// per word its offset in the copy and its value, read from `from`, in
/// order from `to`. The count written.
///
/// # Safety
/// `from` is readable at every run's offsets; `to` has room for every
/// pair, and is aligned for `[u32; 2]`.
unsafe fn write_pairs(from: *const u8, ranges: &[(usize, usize)], to: *mut [u32; 2]) -> usize {
    let mut n = 0;
    for &(a, b) in ranges.iter().filter(|&&(a, b)| short(a, b)) {
        for offset in (a..b).step_by(4) {
            // SAFETY: the caller's.
            unsafe {
                let word = from.add(offset).cast::<u32>().read_unaligned();
                to.add(n).write([offset as u32, word]);
            }
            n += 1;
        }
    }
    n
}

/// The pass that stores pairs: one thread a pair.
const SCATTER: &str = r#"
#define RS "RootConstants(num32BitConstants=2, b0), SRV(t0), UAV(u0)"
cbuffer Part : register(b0) { uint at; uint count; };
ByteAddressBuffer pairs : register(t0);
RWByteAddressBuffer card : register(u0);
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (id.x >= count) return;
    uint2 p = pairs.Load2(at + id.x * 8u);
    card.Store(p.x, p.y);
}
"#;

struct Pass {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}

// SAFETY: D3D12 objects, free-threaded.
unsafe impl Send for Pass {}
unsafe impl Sync for Pass {}

/// The pass, made at the first ask; `None` if the host refused it (then no
/// pairs are made).
fn pass(host: &crate::host::Host) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| {
        let made = (|| -> windows::core::Result<Pass> {
            let code = crate::host::compile(SCATTER, windows::core::s!("main"), windows::core::s!("cs_5_1"))?;
            // SAFETY: the code lives through the calls; the root signature
            // is inside it.
            unsafe {
                let root: ID3D12RootSignature = host.device.CreateRootSignature(0, &code)?;
                let pso: ID3D12PipelineState = host.device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                    ..Default::default()
                })?;
                crate::host::name(&pso, || "cmac: changed words sent to the card".into());
                Ok(Pass { root, pso })
            }
        })();
        made.map_err(|e| tracing::warn!(error = %e, "copies in the card's memory: short runs go as copies, the pass for pairs could not be made")).ok()
    })
    .as_ref()
}

/// Since the last line: words sent as pairs, and dispatches that stored
/// them.
static PAIRS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Once a second, with pairs on: words sent as pairs and their dispatches
/// per frame.
pub(crate) fn line(frames: f64) {
    // sc-new-02: "send-up: snapshot on/off, MB per frame X in N ranges,
    // snapshot pool MB" (CMAC_AMD_SEND_BAR or the AMD counters only).
    crate::amd_speed::texture_upload::send_up_line(frames, || {
        (wanted().is_some(), STATS[0].swap(0, Ordering::Relaxed), spare_bytes())
    });
    if !pairs_on() {
        return;
    }
    let [words, dispatches] = [0, 1].map(|i| PAIRS[i].swap(0, Ordering::Relaxed) as f64 / frames.max(1.0));
    tracing::debug!(
        "copies in the card's memory per frame: {words:.0} words sent as pairs of offset and value by {dispatches:.1} \
         dispatches (CMAC_SEND_PAIRS)"
    );
}

/// A submission's snapshot: alive until the submission has run (kept in
/// its card plan), then given back.
pub(crate) struct Sent {
    memory: Option<Memory>,
    /// Per copy taken, per range, where in the memory its bytes are
    /// ([`PAIRED`]: it goes as pairs).
    at: Vec<Vec<u64>>,
    /// Per copy taken, where its pairs are in the memory, and how many.
    pairs: Vec<(u64, u32)>,
}

impl Sent {
    /// The snapshot's buffer.
    pub(crate) fn buffer(&self) -> &ID3D12Resource {
        // (Taken only in the drop.)
        &self.memory.as_ref().expect("snapshot memory").buffer
    }

    /// Where the bytes of the `range`th range of the `copy`th copy are;
    /// `None` if they go as pairs ([`Sent::store_pairs`]).
    pub(crate) fn at(&self, copy: usize, range: usize) -> Option<u64> {
        let at = self.at[copy][range];
        (at != PAIRED).then_some(at)
    }

    /// How many pairs the `copy`th copy has.
    pub(crate) fn pairs(&self, copy: usize) -> u32 {
        self.pairs.get(copy).map_or(0, |p| p.1)
    }

    /// Records into `list` the dispatches that store the pairs of each copy
    /// of `buffers` (in the order taken; `None`: none for it), each in the
    /// state to be written by shaders. Leaves the list's compute state
    /// set: who records behind sets their own.
    ///
    /// # Safety
    /// An open list of ours; live buffers, those with pairs in the
    /// unordered access state.
    pub(crate) unsafe fn store_pairs(&self, host: &crate::host::Host, list: &ID3D12GraphicsCommandList, buffers: &[Option<&ID3D12Resource>]) {
        let Some(pass) = pass(host) else {
            return;
        };
        let mut set = false;
        for (buffer, &(at, words)) in buffers.iter().zip(&self.pairs) {
            let Some(buffer) = buffer.filter(|_| words > 0) else {
                continue;
            };
            // SAFETY: the caller's; the pairs lie in the snapshot.
            unsafe {
                if !set {
                    list.SetComputeRootSignature(&pass.root);
                    list.SetPipelineState(&pass.pso);
                    list.SetComputeRootShaderResourceView(1, self.buffer().GetGPUVirtualAddress());
                    set = true;
                }
                list.SetComputeRootUnorderedAccessView(2, buffer.GetGPUVirtualAddress());
                const MOST: u32 = 64 * D3D12_CS_DISPATCH_MAX_THREAD_GROUPS_PER_DIMENSION;
                let mut done = 0;
                while done < words {
                    let n = (words - done).min(MOST);
                    let constants = [at as u32 + done * 8, n];
                    list.SetComputeRoot32BitConstants(0, 2, constants.as_ptr().cast(), 0);
                    list.Dispatch(n.div_ceil(64), 1, 1);
                    PAIRS[1].fetch_add(1, Ordering::Relaxed);
                    done += n;
                }
            }
            PAIRS[0].fetch_add(u64::from(words), Ordering::Relaxed);
        }
    }
}

impl Drop for Sent {
    fn drop(&mut self) {
        let Some(memory) = self.memory.take() else {
            return;
        };
        let mut spare = SPARE.lock().unwrap_or_else(|e| e.into_inner());
        spare.push(memory);
        spare.sort_by_key(|m| std::cmp::Reverse(m.size));
        let mut gone = Vec::new();
        while spare.iter().map(|m| m.size).sum::<u64>() > KEPT {
            gone.push(spare.remove(0));
        }
        drop(spare);
        crate::amd_speed::texture_upload::send_pool(false, gone.iter().map(|m| m.size).sum());
        // (Released under the lock, on the thread that lands, until 2026-12-22.)
        crate::releases::release_each(gone, |m| m.size);
    }
}

/// Copies in the card's memory with their changed ranges
/// (`crate::shadow::card_dirty`).
type Dirty = [(std::sync::Arc<Shadow>, Vec<(usize, usize)>)];

/// Copies what `dirty` sends up out of the CPU sides into memory of the
/// submission's own, if the switch is on (and the memory could be had).
pub(crate) fn take(host: &crate::host::Host, dirty: &Dirty) -> Option<Sent> {
    // sc-new-02: the volume sent up (CMAC_AMD_SEND_BAR or the AMD counters
    // only; else nothing is counted).
    crate::amd_speed::texture_upload::send_up_noted(dirty.iter().map(|(_, r)| r.as_slice()));
    let bar = wanted()?;
    let pairs = pairs_on() && pass(host).is_some();
    let (mut at, mut paired, mut total) = layout(dirty.iter().map(|(_, r)| r.as_slice()), pairs);
    if pairs && total > u64::from(u32::MAX) {
        // (The pass's offsets are 32-bit: copies alone.)
        (at, paired, total) = layout(dirty.iter().map(|(_, r)| r.as_slice()), false);
    }
    if total == 0 {
        return None;
    }
    let memory = memory(host, bar, total)?;
    for (((shadow, ranges), at), &(pairs_at, words)) in dirty.iter().zip(&at).zip(&paired) {
        let Some(from) = shadow.card_cpu_side() else {
            continue;
        };
        for (&(a, b), &to) in ranges.iter().zip(at) {
            if to == PAIRED {
                continue;
            }
            // SAFETY: `[a, b)` lies in the copy's CPU side (the dirty
            // ranges are its offsets), which only the submitting thread,
            // this one, writes; `to` and the run lie in the memory (sized
            // for all of them above), mapped for writing.
            unsafe { std::ptr::copy_nonoverlapping(from.add(a), (memory.data + to as usize) as *mut u8, b - a) };
        }
        if words > 0 {
            // SAFETY: as above; the pairs' place (on 16) has room for them.
            unsafe { write_pairs(from, ranges, (memory.data + pairs_at as usize) as *mut [u32; 2]) };
        }
    }
    STATS[0].fetch_add(total, Ordering::Relaxed);
    Some(Sent { memory: Some(memory), at, pairs: paired })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// sc-new-02: without the AMD switch (every NVIDIA card) the answer for
    /// each `CMAC_SEND_BAR` value is the old one; with it only unset (or
    /// empty) changes, to the card's memory.
    #[test]
    fn send_bar_mode_off_path_is_unchanged() {
        for v in [None, Some(""), Some(" "), Some("0"), Some("off"), Some("x")] {
            assert_eq!(mode(v, false), None, "{v:?}");
        }
        for v in [Some("1"), Some("bar"), Some(" BAR ")] {
            assert_eq!(mode(v, false), Some(true));
            assert_eq!(mode(v, true), Some(true));
        }
        for v in [Some("own"), Some("ram")] {
            assert_eq!(mode(v, false), Some(false));
            assert_eq!(mode(v, true), Some(false), "a set value wins");
        }
        assert_eq!(mode(None, true), Some(true));
        assert_eq!(mode(Some(""), true), Some(true));
        assert_eq!(mode(Some("0"), true), None, "an explicit 0 wins");
        assert_eq!(mode(Some("x"), true), None);
        // The switch is never on for another card.
        crate::amd_speed::test_card(false, || assert!(!crate::amd_speed::texture_upload::SEND_BAR.on()));
    }

    #[test]
    fn without_pairs_every_range_is_a_copy_on_16() {
        let a: &[(usize, usize)] = &[(0, 4), (100, 117)];
        let b: &[(usize, usize)] = &[(8, 12)];
        let (at, pairs, total) = layout([a, b].into_iter(), false);
        assert_eq!(at, vec![vec![0, 16], vec![48]]);
        assert_eq!(pairs, vec![(48, 0), (64, 0)]);
        assert_eq!(total, 64);
    }

    #[test]
    fn short_runs_of_whole_words_go_as_pairs_behind_the_copies() {
        // Whole words up to 256 bytes: pairs; a long run, and one not on
        // words, a copy each.
        let a: &[(usize, usize)] = &[(0, 8), (64, 64 + 512), (1001, 1004), (2048, 2048 + 256)];
        let (at, pairs, total) = layout([a].into_iter(), true);
        assert_eq!(at, vec![vec![PAIRED, 0, 512, PAIRED]]);
        // 2 + 64 words behind the copies' 512 + 16 bytes.
        assert_eq!(pairs, vec![(528, 66)]);
        assert_eq!(total, 528 + 66 * 8);
    }

    #[test]
    fn a_copy_of_pairs_alone_has_them_at_its_start() {
        let a: &[(usize, usize)] = &[(4, 8)];
        let b: &[(usize, usize)] = &[(0, 300)];
        let (at, pairs, total) = layout([a, b].into_iter(), true);
        assert_eq!(at, vec![vec![PAIRED], vec![16]]);
        assert_eq!(pairs, vec![(0, 1), (16 + 304, 0)]);
        assert_eq!(total, 16 + 304);
    }

    #[test]
    fn pairs_hold_each_word_with_its_offset() {
        let side: Vec<u8> = (0..64u8).collect();
        let ranges = [(4usize, 12usize), (13, 17), (32, 36)];
        let mut out = vec![[0u32; 2]; 8];
        // SAFETY: the side covers every run; `out` has room.
        let n = unsafe { write_pairs(side.as_ptr(), &ranges, out.as_mut_ptr()) };
        assert_eq!(n, 3);
        let word = |at: usize| u32::from_le_bytes(side[at..at + 4].try_into().unwrap());
        assert_eq!(&out[..3], &[[4, word(4)], [8, word(8)], [32, word(32)]]);
    }
}
