//! `CMAC_SAME_CHECK=1` (off; a measurement's): whether the card holds what
//! `crate::same` says it holds, read back from the card. Ours, 2026-12-25.
//!
//! Every other second, of the title's graphics heap and of the taken buffers and
//! buffer objects closed last:
//! 1. behind one submission, the hashes known are noted;
//! 2. behind the next graphics submission, whose sends carried every copy queued
//!    before that, the card copies the bytes to memory the CPU reads;
//! 3. when that is done, each block whose hash is known and is the one noted has
//!    to have it in the card's bytes too.
//!
//! A block whose hash moved in between was sent meanwhile and is left out. One
//! that was sent twice meanwhile and has its first bytes again can be found
//! different once: what counts is a block found so at two looks one after the
//! other.

use super::*;

const PAUSE: std::time::Duration = std::time::Duration::from_millis(1500);
/// Copies beside the heap at a look, and the most bytes of one.
const COPIES: usize = 48;
const LARGEST: u64 = 4 << 20;

pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("CMAC_SAME_CHECK").is_ok_and(|v| matches!(v.trim(), "1" | "2"));
        if on {
            tracing::info!("what the card is said to hold is read back from it every other second (CMAC_SAME_CHECK)");
        }
        on
    })
}

/// `CMAC_SAME_CHECK=2`: a program whose bind names the whole heap is taken for one
/// that writes nothing where the title's processor alone does (`crate::same`, its
/// `KEEP_OFF_THE_PROCESSORS`), to find out whether it is. Never to play with.
pub(super) fn trusts() -> bool {
    static TRUSTS: OnceLock<bool> = OnceLock::new();
    *TRUSTS.get_or_init(|| std::env::var("CMAC_SAME_CHECK").is_ok_and(|v| v.trim() == "2"))
}

/// The copies closed last, the newest at the end.
static WATCHED: Mutex<Vec<std::sync::Arc<crate::shadow::Shadow>>> = Mutex::new(Vec::new());

/// A write lock on what `shadow` is the copy of closes.
pub(super) fn watches(shadow: &std::sync::Arc<crate::shadow::Shadow>) {
    if !on() || shadow.span().1 > LARGEST {
        return;
    }
    let mut watched = WATCHED.lock().unwrap_or_else(|e| e.into_inner());
    if !watched.iter().any(|w| std::sync::Arc::ptr_eq(w, shadow)) {
        if watched.len() >= COPIES {
            drop(watched.remove(0));
        }
        watched.push(shadow.clone());
    }
}

/// A stretch of a card buffer whose bytes are known by their hashes.
struct Stretch {
    /// `None`: the title's graphics heap.
    copy: Option<std::sync::Arc<crate::shadow::Shadow>>,
    buffer: ID3D12Resource,
    offset: u64,
    len: u64,
    noted: Vec<u64>,
}

impl Stretch {
    fn known(&self) -> Option<Vec<u64>> {
        match &self.copy {
            None => crate::heapfeed::known(),
            Some(copy) => copy.known(),
        }
    }

    /// Of the bytes `card` the card holds: the blocks known to hold them, and
    /// those among them that hold others.
    fn compare(&self, card: &[u8]) -> (usize, Vec<usize>) {
        let now = self.known().unwrap_or_default();
        let known = self.noted.iter().zip(&now).enumerate().filter(|(_, (a, b))| **a != 0 && a == b);
        let mut looked = 0;
        let mut others = Vec::new();
        for (block, (&hash, _)) in known {
            let from = block * crate::same::BLOCK;
            let Some(bytes) = card.get(from..(from + crate::same::BLOCK).min(card.len())) else { break };
            looked += 1;
            if crate::same::hash(bytes) != hash {
                others.push(block);
            }
        }
        (looked, others)
    }
}

enum Step {
    Idle(std::time::Instant),
    Noted(Vec<Stretch>),
    Copied(Vec<Stretch>, ID3D12Resource, u64),
}

struct Check {
    step: Step,
    fence: ID3D12Fence,
    sent: u64,
    /// (Reused once the fence is past its newest run.)
    list: Option<(ID3D12CommandAllocator, ID3D12GraphicsCommandList)>,
    /// The heap's blocks found different at the look before.
    before: Vec<usize>,
    looks: u32,
}

static CHECK: Mutex<Option<Check>> = Mutex::new(None);

/// The read back ran for `CMAC_AMD_HEAP_SAME`'s check alone and its state is still held.
static AMD_USED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `CMAC_AMD_HEAP_SAME`'s check is over: the read back's state (its 174 MB read-back buffer
/// among it) is let go once the card is past any copy into it.
fn amd_let_go() {
    let mut check = CHECK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = check.as_ref()
        && let Step::Copied(_, _, value) = &c.step
        // SAFETY: a live fence.
        && unsafe { c.fence.GetCompletedValue() } < *value
    {
        return;
    }
    *check = None;
    AMD_USED.store(false, Ordering::Relaxed);
}

/// A graphics submission is with its queue, whose lock the caller holds.
pub(super) fn after(host: &Host) {
    // (`CMAC_AMD_HEAP_SAME`, AMD only: while its check runs the heap alone is read back with no
    // switch set, for its self-check proves what the card holds. Nothing is watched beside it:
    // `watches` asks `on()` alone.)
    if !on() {
        if !crate::heapfeed::amd_same_reads_back() {
            if AMD_USED.load(Ordering::Relaxed) {
                amd_let_go();
            }
            return;
        }
        AMD_USED.store(true, Ordering::Relaxed);
    }
    let mut check = CHECK.lock().unwrap_or_else(|e| e.into_inner());
    if check.is_none() {
        // SAFETY: a live device.
        let Ok(fence) = (unsafe { host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }) else { return };
        *check = Some(Check { step: Step::Idle(std::time::Instant::now()), fence, sent: 0, list: None, before: Vec::new(), looks: 0 });
    }
    let check = check.as_mut().expect("made above");
    check.step = match std::mem::replace(&mut check.step, Step::Idle(std::time::Instant::now())) {
        Step::Idle(since) if since.elapsed() < PAUSE => Step::Idle(since),
        Step::Idle(since) => match noted() {
            Some(stretches) => Step::Noted(stretches),
            None => Step::Idle(since),
        },
        Step::Noted(stretches) => match check.copy(host, &stretches) {
            Ok(read) => Step::Copied(stretches, read, check.sent),
            Err(e) => {
                tracing::warn!(error = %e, "CMAC_SAME_CHECK: the card's bytes could not be copied");
                Step::Idle(std::time::Instant::now())
            }
        },
        // SAFETY: a live fence.
        Step::Copied(stretches, read, value) if unsafe { check.fence.GetCompletedValue() } < value => {
            Step::Copied(stretches, read, value)
        }
        Step::Copied(stretches, read, _) => {
            check.compare(&stretches, &read);
            Step::Idle(std::time::Instant::now())
        }
    };
}

fn noted() -> Option<Vec<Stretch>> {
    let mut stretches = Vec::new();
    if let Some((buffer, _, len)) = crate::heapfeed::card_buffer()
        && let Some(noted) = crate::heapfeed::known()
    {
        stretches.push(Stretch { copy: None, buffer, offset: 0, len, noted });
    }
    let copies = std::mem::take(&mut *WATCHED.lock().unwrap_or_else(|e| e.into_inner()));
    for copy in copies {
        if let Some(noted) = copy.known() {
            let (buffer, offset, len) = (copy.buffer.clone(), copy.base_offset(), copy.span().1);
            stretches.push(Stretch { copy: Some(copy), buffer, offset, len, noted });
        }
    }
    (!stretches.is_empty()).then_some(stretches)
}

impl Check {
    /// The stretches' bytes, one behind the other, each from 256 bytes on.
    fn copy(&mut self, host: &Host, stretches: &[Stretch]) -> windows::core::Result<ID3D12Resource> {
        let all: u64 = stretches.iter().map(|s| s.len.next_multiple_of(256)).sum();
        let read = host.read_back_buffer(Pool::FedHeap, all).ok_or_else(windows::core::Error::empty)?;
        // SAFETY: a live device; the allocator's newest run is over (the step
        // before was past it); live buffers, each copy inside both; the read-back
        // buffer and the copies are held until the fence is past the run.
        unsafe {
            if let Some((allocator, list)) = &self.list {
                allocator.Reset()?;
                list.Reset(allocator, None)?;
            } else {
                let allocator: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                let list = host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
                self.list = Some((allocator, list));
            }
            let (_, list) = self.list.as_ref().expect("made above");
            let mut at = 0;
            for s in stretches {
                list.CopyBufferRegion(&read, at, &s.buffer, s.offset, s.len);
                at += s.len.next_multiple_of(256);
            }
            list.Close()?;
            let list: ID3D12CommandList = list.cast()?;
            self.sent += 1;
            host.with_queue(crate::queues::GRAPHICS, |q| {
                q.ExecuteCommandLists(&[Some(list)]);
                q.Signal(&self.fence, self.sent)
            })?;
        }
        Ok(read)
    }

    fn compare(&mut self, stretches: &[Stretch], read: &ID3D12Resource) {
        let mut data = std::ptr::null_mut();
        // SAFETY: a read-back buffer the card is done with.
        if unsafe { read.Map(0, None, Some(&raw mut data)) }.is_err() || data.is_null() {
            return;
        }
        let mut at = 0usize;
        let [mut blocks, mut others] = [0usize; 2];
        let mut again = 0;
        self.looks += 1;
        if self.looks % 16 == 1 {
            let (own, parts) = crate::heapfeed::parts_kib();
            let mut anyway = crate::heapfeed::sent_anyway();
            anyway.sort_unstable_by_key(|&(.., blocks)| std::cmp::Reverse(blocks));
            anyway.truncate(24);
            let anyway: Vec<String> = anyway.iter().map(|(from, to, kib)| format!("{from:x}-{to:x}: {:.1}", *kib as f64 / 1e3)).collect();
            tracing::info!(
                "CMAC_SAME_CHECK: of the heap, in KiB: the card's own ranges {own:x?}, the processor's parts (from, to, end) {parts:x?}; \
                 sent though unchanged since this was said last, MB: {anyway:?}"
            );
        }
        for s in stretches {
            // SAFETY: mapped above; the copy wrote these bytes.
            let card = unsafe { std::slice::from_raw_parts(data.cast::<u8>().add(at), s.len as usize) };
            at += s.len.next_multiple_of(256) as usize;
            let (looked, wrong) = s.compare(card);
            let Some(copy) = &s.copy else {
                let twice: Vec<usize> = wrong.iter().copied().filter(|block| self.before.binary_search(block).is_ok()).collect();
                tracing::info!(
                    "CMAC_SAME_CHECK look {}: the title's graphics heap: {looked} KiB known of {}, {} of them not what the card \
                     holds, {} at the look before too{}",
                    self.looks,
                    s.noted.len(),
                    wrong.len(),
                    twice.len(),
                    if wrong.is_empty() { String::new() } else { format!(": KiB {:x?}", &wrong[..wrong.len().min(24)]) },
                );
                again += twice.len();
                // (`CMAC_AMD_HEAP_SAME`: what the card holds decides its self-check; nothing with it off.)
                crate::heapfeed::amd_same_card_look(looked, wrong.len(), twice.len());
                self.before = wrong;
                continue;
            };
            blocks += looked;
            others += wrong.len();
            if !wrong.is_empty() {
                tracing::info!(
                    "CMAC_SAME_CHECK: a copy of {:#x}, {}: {} of {looked} KiB known not what the card holds: KiB {:x?}",
                    s.len,
                    if copy.uploaded() { "a buffer object" } else { "a taken buffer" },
                    wrong.len(),
                    &wrong[..wrong.len().min(24)],
                );
            }
        }
        // SAFETY: mapped above; nothing of it is used any more.
        unsafe { read.Unmap(0, None) };
        tracing::info!(
            "CMAC_SAME_CHECK look {}: {} copies: {blocks} KiB known, {others} not what the card holds; of the heap {again} twice",
            self.looks,
            stretches.iter().filter(|s| s.copy.is_some()).count(),
        );
    }
}
