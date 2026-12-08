//! One timeline per title queue (design: `docs/amd-engine/design.md`, stage 2).
//!
//! The title's queue calls (submissions, signals, waits, presents) go onto the
//! timeline in call order and return at once. The timeline's submit thread
//! walks it in order and hands the work to the timeline's own host queue; its
//! landing thread waits for the card and publishes what the title may see
//! (fence values, bottom-of-pipe writes) only once the card ran the work.
//!
//! A wait whose value is already on its way to the card (a host point is
//! known) becomes a host-side wait and the thread goes on; one whose value
//! nothing has announced yet holds this timeline only. At a present, a wait
//! that nothing announced is run anyway and counted (`Fault::WaitForced`): on
//! the console it would stop the title for good.
#![cfg(windows)]

use std::any::Any;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, RwLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::*;

use crate::fence::{Fence, Point, State};
use crate::watch::faults::{self, Fault};

/// A reference to a title fence that keeps it alive while work names it.
pub(crate) struct FenceRef(usize);

impl FenceRef {
    pub(crate) fn new(fence: &Fence) -> Self {
        fence.add_ref();
        Self(std::ptr::from_ref(fence) as usize)
    }

    pub(crate) fn get(&self) -> &Fence {
        // SAFETY: held alive by the reference taken in `new`.
        unsafe { &*(self.0 as *const Fence) }
    }
}

impl Drop for FenceRef {
    fn drop(&mut self) {
        self.get().release();
    }
}

/// Host lists a worker made, with what must live until the card ran them.
pub(crate) struct Built {
    pub(crate) lists: Vec<ID3D12CommandList>,
    pub(crate) keep: Box<dyn Any + Send>,
    /// CPU work of the lists, run by the submit thread just before they
    /// are sent, in recorded order (refreshes of host copies from title
    /// memory, title buffer copies); a step may add lists to run first
    /// (uploads).
    pub(crate) before: Vec<Before>,
    /// Work once the card ran them (what shaders wrote, back to title
    /// memory), before anything signalled after them is published.
    pub(crate) after: Vec<After>,
    /// Lists sent after them in a submission of their own (read-backs):
    /// what they read has decayed to the common state by then.
    pub(crate) post: Vec<ID3D12CommandList>,
}

/// A step before a submission ([`Built::before`]).
pub(crate) type Before = Box<dyn FnOnce(&mut Prelude) + Send>;

/// What steps before a submission add: lists to send first (uploads) and
/// what those hold until they ran.
#[derive(Default)]
pub(crate) struct Prelude {
    pub(crate) lists: Vec<ID3D12CommandList>,
    pub(crate) keep: Vec<Box<dyn Any + Send>>,
    /// The queue's list type: lists sent first are of it.
    pub(crate) kind: u32,
    /// One open list the steps' zero fills share, sent before the rest.
    pub(crate) zeros: Option<crate::translate::Recorder>,
}
/// A step after it ran ([`Built::after`]).
pub(crate) type After = Box<dyn FnOnce() + Send>;
// SAFETY: D3D12 command lists may be submitted from any thread once closed.
unsafe impl Send for Built {}

/// How long the submit thread waits for a submission's lists.
const MADE_PATIENCE: Duration = Duration::from_secs(10);

/// A worker's result, waited for by the submit thread.
#[derive(Default)]
pub(crate) struct Made {
    slot: Mutex<Option<Result<Built, String>>>,
    ready: Condvar,
}

impl Made {

    pub(crate) fn give(&self, built: Result<Built, String>) {
        *self.slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(built);
        self.ready.notify_all();
    }

    /// Waits for the result; past [`MADE_PATIENCE`] the work is given up
    /// (dropped, counted) rather than holding the queue, and every present
    /// after it, for ever.
    fn take(&self) -> Result<Built, String> {
        let began = Instant::now();
        let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(built) = slot.take() {
                return built;
            }
            let waited = began.elapsed();
            if waited >= MADE_PATIENCE {
                return Err(format!("its lists did not come in {} s", waited.as_secs()));
            }
            slot = self.ready.wait_timeout(slot, MADE_PATIENCE - waited).unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

/// A list's wait for a value in memory (`WaitValue32/64`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct MemoryWait {
    pub(crate) address: u64,
    /// 1 never, 2 <, 3 ==, 4 <=, 5 >, 6 !=, 7 >=, other: met.
    pub(crate) compare: u32,
    pub(crate) reference: u64,
    /// All ones for the 64-bit form.
    pub(crate) mask: u64,
    pub(crate) wide: bool,
}

impl MemoryWait {
    pub(crate) fn meets(&self, value: u64) -> bool {
        let (v, r) = if self.wide { (value, self.reference) } else { (value & self.mask & 0xffff_ffff, self.reference & 0xffff_ffff) };
        match self.compare {
            1 => false,
            2 => v < r,
            3 => v == r,
            4 => v <= r,
            5 => v > r,
            6 => v != r,
            7 => v >= r,
            _ => true,
        }
    }
}

/// What a bottom-of-pipe write puts at its address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Written {
    Value(u64),
    /// The card's time: 100 MHz ticks since the process started.
    CardTime,
    /// The system's time (QueryPerformanceCounter).
    SystemTime,
}

/// A list's bottom-of-pipe write: done once the card ran what came before it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MemoryWrite {
    pub(crate) address: u64,
    pub(crate) written: Written,
    pub(crate) wide: bool,
    /// Its place in [`WRITES`], given when the title submitted it.
    pub(crate) id: u64,
}

/// What the title gave a queue, in its order.
pub(crate) enum Entry {
    Run(Vec<Arc<Made>>),
    Signal(FenceRef, u64, u64),
    Wait(FenceRef, u64),
    MemoryWait(MemoryWait),
    MemoryWrite(MemoryWrite),
    /// Work of ours at this place (a present), given the host queue.
    Host(Box<dyn FnOnce(&Timeline) + Send>),
    /// Processor work at this place, once everything before it was made
    /// (page mapping copies).
    Cpu(Box<dyn FnOnce() + Send>),
    /// Things the title let go: kept until the card ran everything on the
    /// line before them ([`keep_after_all`]).
    Keep(Vec<Box<dyn Any + Send>>),
}

enum Publish {
    Fence(FenceRef, u64),
    Write(MemoryWrite),
    Keep(#[allow(dead_code)] Box<dyn Any + Send>),
    After(After),
}

#[derive(Default)]
struct Line {
    entries: VecDeque<Entry>,
    presents: usize,
    /// The submit thread is running an entry it took off the line.
    running: bool,
}

pub(crate) struct Timeline {
    id: u32,
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    /// The last point signalled (submit thread only).
    next: AtomicU64,
    line: Mutex<Line>,
    wake: Condvar,
    /// Points sent to the card and what each publishes.
    landing: Mutex<VecDeque<(u64, Vec<Publish>)>>,
    landed: Condvar,
    /// The landing thread is publishing points it took off `landing`.
    publishing: std::sync::atomic::AtomicBool,
    /// Timestamps around submissions (graphics and compute queues).
    stamps: Option<Arc<crate::watch::parts::Stamps>>,
}
// SAFETY: D3D12 queues and fences are free-threaded.
unsafe impl Send for Timeline {}
// SAFETY: as above.
unsafe impl Sync for Timeline {}

static TIMELINES: RwLock<Vec<Arc<Timeline>>> = RwLock::new(Vec::new());

fn timeline(id: u32) -> Option<Arc<Timeline>> {
    TIMELINES.read().unwrap_or_else(PoisonError::into_inner).get(id as usize).cloned()
}

/// Keeps `held` until every queue's card ran all the work on its line now
/// (`MUD_LINGER_BY_CARD`, on; `=0`: for a number of presents, as before):
/// what the title let go lives exactly as long as work that may name it.
/// Back if there is no queue yet, or the switch is off.
pub(crate) fn keep_after_all(held: Box<dyn Any + Send + Sync>) -> Result<(), Box<dyn Any + Send + Sync>> {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("MUD_LINGER_BY_CARD").is_none_or(|v| v != "0")) {
        return Err(held);
    }
    let all = TIMELINES.read().unwrap_or_else(PoisonError::into_inner);
    if all.is_empty() {
        return Err(held);
    }
    // Each queue holds a share; the last share to go lets it go.
    let shared: Arc<Box<dyn Any + Send + Sync>> = Arc::new(held);
    for t in all.iter() {
        t.push_keep(Box::new(shared.clone()));
    }
    Ok(())
}

/// Bumped at every present: held waits nothing announced then run.
static FORCED: AtomicU64 = AtomicU64::new(0);

/// Bottom-of-pipe writes submitted and not yet landed: (id, address, value
/// if known, wide, point once sent).
type PendingWrite = (u64, u64, Option<u64>, bool, Option<Point>);
static WRITES: Mutex<Vec<PendingWrite>> = Mutex::new(Vec::new());
static WRITE_IDS: AtomicU64 = AtomicU64::new(1);

/// The title submitted a write: later waits on its address know it is coming.
pub(crate) fn announce_write(address: u64, written: Written, wide: bool) -> u64 {
    let id = WRITE_IDS.fetch_add(1, Ordering::Relaxed);
    let value = match written {
        Written::Value(v) => Some(v),
        _ => None,
    };
    WRITES.lock().unwrap_or_else(PoisonError::into_inner).push((id, address, value, wide, None));
    id
}

/// How far submissions may run ahead of the submit thread.
const DEPTH: usize = 256;
/// Presents in the line before PresentX waits (`MUD_SUBMIT_FRAMES`).
const PRESENTS: usize = 1;
/// How often held work re-reads memory the title may write without a call.
const TICK: Duration = Duration::from_millis(1);

impl Timeline {
    /// A new timeline with its own host queue of `kind`, and its threads.
    pub(crate) fn new(device: &ID3D12Device, kind: D3D12_COMMAND_LIST_TYPE) -> windows::core::Result<Arc<Self>> {
        let desc = D3D12_COMMAND_QUEUE_DESC { Type: kind, ..Default::default() };
        // SAFETY: plain creation on a live device.
        let queue: ID3D12CommandQueue = unsafe { device.CreateCommandQueue(&desc)? };
        // SAFETY: as above.
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE)? };
        let stamps = crate::watch::parts::Stamps::new(device, &queue).map(Arc::new);
        let mut all = TIMELINES.write().unwrap_or_else(PoisonError::into_inner);
        let id = u32::try_from(all.len()).unwrap_or(u32::MAX);
        let name: Vec<u16> = format!("mudskipper-amd queue {id}").encode_utf16().chain([0]).collect();
        // SAFETY: a null-terminated name, for debugging tools.
        let _ = unsafe { queue.SetName(windows::core::PCWSTR(name.as_ptr())) };
        let t = Arc::new(Self {
            id,
            queue,
            fence,
            next: AtomicU64::new(0),
            line: Mutex::default(),
            wake: Condvar::new(),
            landing: Mutex::default(),
            landed: Condvar::new(),
            publishing: std::sync::atomic::AtomicBool::new(false),
            stamps,
        });
        all.push(t.clone());
        drop(all);
        let submit = t.clone();
        std::thread::Builder::new()
            .name(format!("mudskipper-amd submit {id}"))
            .spawn(move || submit.submit_loop())
            .map_err(|e| windows::core::Error::new(windows::core::HRESULT(-1), e.to_string()))?;
        let land = t.clone();
        std::thread::Builder::new()
            .name(format!("mudskipper-amd landing {id}"))
            .spawn(move || land.landing_loop())
            .map_err(|e| windows::core::Error::new(windows::core::HRESULT(-1), e.to_string()))?;
        Ok(t)
    }

    pub(crate) fn queue(&self) -> &ID3D12CommandQueue {
        &self.queue
    }

    /// Keeps `keep` alive until the card ran everything sent so far (on the
    /// timeline's own thread, after sending work of ours).
    pub(crate) fn keep(&self, keep: Box<dyn Any + Send>) {
        self.mark(vec![Publish::Keep(keep)]);
    }

    /// Puts `held` at the end of the line without waiting for room (the
    /// submit thread lets things go too): joined to a keep already last.
    fn push_keep(&self, held: Box<dyn Any + Send>) {
        let mut line = self.line.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(Entry::Keep(last)) = line.entries.back_mut() {
            last.push(held);
        } else {
            line.entries.push_back(Entry::Keep(vec![held]));
        }
        self.wake.notify_all();
    }

    /// Blocks until the card ran everything sent so far (the timeline's own
    /// thread only: a swap chain resize).
    pub(crate) fn idle(&self) {
        let point = self.mark_point();
        // SAFETY: our own fence; a null event blocks until it is reached.
        let _ = unsafe { self.fence.SetEventOnCompletion(point.n, HANDLE::default()) };
    }

    /// Puts title work on the line (returns at once unless far ahead).
    pub(crate) fn push(&self, entries: impl IntoIterator<Item = Entry>) {
        let mut line = self.line.lock().unwrap_or_else(PoisonError::into_inner);
        while line.entries.len() > DEPTH {
            line = self.wake.wait(line).unwrap_or_else(PoisonError::into_inner);
        }
        for entry in entries {
            if let Entry::Host(_) = entry {
                line.presents += 1;
            }
            line.entries.push_back(entry);
        }
        self.wake.notify_all();
    }

    /// A present: everything held that nothing announced runs, the present
    /// goes on the line, and the call returns once at most one present waits.
    pub(crate) fn present(&self, job: Box<dyn FnOnce(&Timeline) + Send>) {
        FORCED.fetch_add(1, Ordering::AcqRel);
        crate::fence::changed();
        self.push([Entry::Host(job)]);
        let mut line = self.line.lock().unwrap_or_else(PoisonError::into_inner);
        while line.presents > PRESENTS {
            line = self.wake.wait(line).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Blocks until everything on the line was sent and the card ran it.
    #[cfg(test)]
    pub(crate) fn drain(&self) {
        let mut line = self.line.lock().unwrap_or_else(PoisonError::into_inner);
        while !line.entries.is_empty() || line.running {
            line = self.wake.wait(line).unwrap_or_else(PoisonError::into_inner);
        }
        drop(line);
        let mut landing = self.landing.lock().unwrap_or_else(PoisonError::into_inner);
        while !landing.is_empty() || self.publishing.load(Ordering::Acquire) {
            landing = self.landed.wait(landing).unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn submit_loop(&self) {
        loop {
            let entry = {
                let mut line = self.line.lock().unwrap_or_else(PoisonError::into_inner);
                loop {
                    if let Some(e) = line.entries.pop_front() {
                        line.running = true;
                        break e;
                    }
                    self.wake.notify_all();
                    line = self.wake.wait(line).unwrap_or_else(PoisonError::into_inner);
                }
            };
            let present = matches!(entry, Entry::Host(_));
            self.run(entry);
            let mut line = self.line.lock().unwrap_or_else(PoisonError::into_inner);
            line.running = false;
            if present {
                line.presents -= 1;
            }
            self.wake.notify_all();
        }
    }

    fn run(&self, entry: Entry) {
        match entry {
            Entry::Run(parts) => {
                // The budget's sweep, before each submission (as the old
                // engine), not only at presents.
                crate::resource::host::sweep();
                for made in parts {
                    match made.take() {
                        Ok(built) => {
                            use crate::watch::parts;
                            let began = Instant::now();
                            // SAFETY: a plain query.
                            let kind = unsafe { self.queue.GetDesc() }.Type.0 as u32;
                            let mut first = Prelude { lists: Vec::new(), keep: Vec::new(), kind, zeros: None };
                            for step in built.before {
                                step(&mut first);
                            }
                            crate::resource::host::close_zeros(&mut first);
                            parts::add(parts::BEFORE, began.elapsed());
                            // Stamped: before our uploads, before the
                            // title's lists, after them.
                            let stamps = self.stamps.as_ref().filter(|_| !built.lists.is_empty() || !first.lists.is_empty());
                            let mut stamped = None;
                            let mut lists: Vec<Option<ID3D12CommandList>> = Vec::with_capacity(first.lists.len() + built.lists.len() + 3);
                            let stamp = |lists: &mut Vec<Option<ID3D12CommandList>>| {
                                stamps.and_then(|s| {
                                    let (slot, list) = s.stamp()?;
                                    lists.push(Some(list));
                                    Some(slot)
                                })
                            };
                            let start = stamp(&mut lists);
                            lists.extend(first.lists.into_iter().map(Some));
                            let split = stamp(&mut lists);
                            lists.extend(built.lists.iter().cloned().map(Some));
                            let end = stamp(&mut lists);
                            if let (Some(s), Some(a), Some(b), Some(c)) = (stamps, start, split, end) {
                                stamped = Some((s.clone(), a, b, c));
                            }
                            // SAFETY: closed lists made on this device.
                            unsafe { self.queue.ExecuteCommandLists(&lists) };
                            if !built.post.is_empty() {
                                let post: Vec<Option<ID3D12CommandList>> = built.post.iter().cloned().map(Some).collect();
                                // SAFETY: as above.
                                unsafe { self.queue.ExecuteCommandLists(&post) };
                            }
                            let mut marks: Vec<Publish> = built.after.into_iter().map(Publish::After).collect();
                            if let Some((s, a, b, c)) = stamped {
                                marks.push(Publish::After(Box::new(move || s.landed(a, b, c))));
                            }
                            marks.push(Publish::Keep(Box::new((built.keep, first.keep))));
                            self.mark(marks);
                            parts::add(parts::SUBMIT, began.elapsed());
                        }
                        Err(why) => {
                            faults::note(Fault::DrawDropped);
                            tracing::error!(%why, "a submission could not be made; its work did not run");
                        }
                    }
                }
            }
            Entry::Signal(fence, value, id) => {
                let point = self.mark_point();
                fence.get().placed(id, point);
                self.land(point.n, vec![Publish::Fence(fence, value)]);
            }
            Entry::Wait(fence, value) => {
                let forced = FORCED.load(Ordering::Acquire);
                self.hold(forced, || match fence.get().state(value) {
                    State::Reached => Some(None),
                    State::OnCard(point) => Some(Some(point)),
                    State::Announced => None,
                    State::Unknown => (FORCED.load(Ordering::Acquire) != forced).then(|| {
                        faults::note(Fault::WaitForced);
                        tracing::warn!(value, "a queue's fence wait nothing announced ran at a present");
                        None
                    }),
                });
            }
            Entry::MemoryWait(wait) => {
                let forced = FORCED.load(Ordering::Acquire);
                self.hold(forced, || memory_state(&wait, forced));
            }
            Entry::MemoryWrite(write) => {
                let point = self.mark_point();
                for w in WRITES.lock().unwrap_or_else(PoisonError::into_inner).iter_mut() {
                    if w.0 == write.id {
                        w.4 = Some(point);
                    }
                }
                crate::fence::changed();
                self.land(point.n, vec![Publish::Write(write)]);
            }
            Entry::Host(job) => job(self),
            Entry::Cpu(job) => job(),
            Entry::Keep(held) => self.keep(Box::new(held)),
        }
    }

    /// Holds until `free` says the way is clear: `Some(None)` to go on,
    /// `Some(Some(point))` to go on with the card waiting for that point.
    fn hold(&self, _forced: u64, mut free: impl FnMut() -> Option<Option<Point>>) {
        let mut decided = None;
        crate::fence::wait_until(
            || {
                decided = free();
                decided.is_some()
            },
            TICK,
        );
        if let Some(Some(point)) = decided
            && point.timeline != self.id
            && let Some(other) = timeline(point.timeline)
        {
            // SAFETY: the other timeline's host fence, on the same device.
            if let Err(e) = unsafe { self.queue.Wait(&other.fence, point.n) } {
                crate::host::fail(&format!("a queue wait was refused: {e}"));
            }
        }
    }

    /// A new point on this timeline's host fence, after everything sent.
    fn mark_point(&self) -> Point {
        let n = self.next.fetch_add(1, Ordering::AcqRel) + 1;
        // SAFETY: our own fence, on our own queue.
        if let Err(e) = unsafe { self.queue.Signal(&self.fence, n) } {
            crate::host::fail(&format!("a queue signal was refused: {e}"));
        }
        Point { timeline: self.id, n }
    }

    fn mark(&self, publish: Vec<Publish>) {
        let point = self.mark_point();
        self.land(point.n, publish);
    }

    fn land(&self, n: u64, publish: Vec<Publish>) {
        self.landing.lock().unwrap_or_else(PoisonError::into_inner).push_back((n, publish));
        self.landed.notify_all();
    }

    fn landing_loop(&self) {
        // SAFETY: an unnamed auto-reset event of our own.
        let event = unsafe { windows_sys::Win32::System::Threading::CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        loop {
            let next = {
                let mut landing = self.landing.lock().unwrap_or_else(PoisonError::into_inner);
                loop {
                    if let Some(&(n, _)) = landing.front() {
                        break n;
                    }
                    landing = self.landed.wait(landing).unwrap_or_else(PoisonError::into_inner);
                }
            };
            // SAFETY: our fence; the event is ours.
            let done = unsafe { self.fence.GetCompletedValue() };
            if done == u64::MAX {
                removed();
            }
            if done < next {
                // SAFETY: as above.
                if unsafe { self.fence.SetEventOnCompletion(next, HANDLE(event)) }.is_err() {
                    removed();
                }
                // SAFETY: our event; a time-out only re-checks.
                unsafe { windows_sys::Win32::System::Threading::WaitForSingleObject(event, 100) };
                continue;
            }
            let ready: Vec<(u64, Vec<Publish>)> = {
                let mut landing = self.landing.lock().unwrap_or_else(PoisonError::into_inner);
                let count = landing.iter().take_while(|(n, _)| *n <= done).count();
                self.publishing.store(true, Ordering::Release);
                landing.drain(..count).collect()
            };
            for (_, publish) in ready {
                for p in publish {
                    apply(p);
                }
            }
            let _landing = self.landing.lock().unwrap_or_else(PoisonError::into_inner);
            self.publishing.store(false, Ordering::Release);
            self.landed.notify_all();
        }
    }
}

fn removed() -> ! {
    let report = crate::host::host().and_then(|h| h.removal()).unwrap_or_else(|| "a host fence read as removed".into());
    crate::host::fail(&report)
}

fn apply(publish: Publish) {
    match publish {
        Publish::Fence(fence, value) => fence.get().publish(value),
        Publish::Write(w) => {
            let value = match w.written {
                Written::Value(v) => v,
                Written::CardTime => card_time(),
                Written::SystemTime => system_time(),
            };
            write_title(w.address, value, w.wide);
            WRITES.lock().unwrap_or_else(PoisonError::into_inner).retain(|x| x.0 != w.id);
            crate::fence::changed();
        }
        Publish::Keep(_) => {}
        Publish::After(step) => step(),
    }
}

/// Whether a memory wait may go on, and on which point, or must hold.
fn memory_state(wait: &MemoryWait, forced: u64) -> Option<Option<Point>> {
    if wait.address == 0 {
        return Some(None);
    }
    match read_title(wait.address, wait.wide) {
        None => return Some(None),
        Some(v) if wait.meets(v) => return Some(None),
        Some(_) => {}
    }
    let writes = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut announced = false;
    for &(_, address, value, _, point) in writes.iter() {
        if address != wait.address {
            continue;
        }
        // A time written meets "later than" waits; a value is checked.
        if value.is_none_or(|v| wait.meets(v)) {
            match point {
                Some(p) => return Some(Some(p)),
                None => announced = true,
            }
        }
    }
    drop(writes);
    if announced || FORCED.load(Ordering::Acquire) == forced {
        return None;
    }
    faults::note(Fault::WaitForced);
    tracing::warn!(address = format_args!("{:#x}", wait.address), "a list's memory wait nothing announced ran at a present");
    Some(None)
}

fn read_title(address: u64, wide: bool) -> Option<u64> {
    let mut value = 0u64;
    let size = if wide { 8 } else { 4 };
    let mut read = 0usize;
    // SAFETY: a checked read of our own process's memory; it fails instead of faulting.
    let ok = unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory(
            windows_sys::Win32::System::Threading::GetCurrentProcess(),
            address as *const _,
            (&raw mut value).cast(),
            size,
            &mut read,
        )
    };
    (ok != 0 && read == size).then_some(value)
}

fn write_title(address: u64, value: u64, wide: bool) {
    if address == 0 {
        return;
    }
    let size = if wide { 8 } else { 4 };
    let mut written = 0usize;
    // SAFETY: a checked write to our own process's memory; it fails instead of faulting.
    let ok = unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory(
            windows_sys::Win32::System::Threading::GetCurrentProcess(),
            address as *const _,
            (&raw const value).cast(),
            size,
            &mut written,
        )
    };
    if ok == 0 {
        faults::note(Fault::ReadUnmapped);
    }
}

/// The card's clock as the title knows it: 100 MHz since the process started.
pub(crate) fn card_time() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    (START.get_or_init(Instant::now).elapsed().as_nanos() / 10) as u64
}

fn system_time() -> u64 {
    let mut now = 0i64;
    // SAFETY: a valid out pointer.
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut now) };
    now as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::{S_OK, This};

    /// A present forces every timeline's held waits, so tests that hold
    /// run one at a time.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    /// The host device, or none on a PC without a card for it: the tests
    /// that need one then pass without running (2026-12-08: under CI's
    /// `MUD_D3D12_ADAPTER=__ci_no_hardware__` they panicked "a host device",
    /// which stopped the workspace's test run; the other crates' card tests
    /// skip the same way).
    fn host() -> Option<&'static crate::host::Host> {
        if let Err(e) = crate::host::start() {
            eprintln!("skipped: no host device ({e})");
            return None;
        }
        crate::host::host()
    }

    fn fence() -> &'static Fence {
        let mut out: This = std::ptr::null();
        assert_eq!(crate::fence::create(crate::device::device(), 0, 0, &crate::fence::IID, &mut out), S_OK);
        Fence::of(out)
    }

    fn signal(t: &Timeline, f: &Fence, value: u64) {
        let id = f.announce(value);
        t.push([Entry::Signal(FenceRef::new(f), value, id)]);
    }

    #[test]
    fn a_signal_lands_after_the_card_ran_the_work() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(h) = host() else { return };
        let t = Timeline::new(&h.device, D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
        let f = fence();
        signal(&t, f, 5);
        t.drain();
        assert_eq!(f.value(), 5);
    }

    #[test]
    fn a_wait_before_its_signal_on_another_queue_holds_then_runs() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(h) = host() else { return };
        let a = Timeline::new(&h.device, D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
        let b = Timeline::new(&h.device, D3D12_COMMAND_LIST_TYPE_COMPUTE).unwrap();
        let (f, g) = (fence(), fence());
        // a waits for f = 1, then signals g = 1; b signals f = 1 later.
        a.push([Entry::Wait(FenceRef::new(f), 1)]);
        signal(&a, g, 1);
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(g.value(), 0, "a ran past its wait");
        signal(&b, f, 1);
        b.drain();
        a.drain();
        assert_eq!((f.value(), g.value()), (1, 1));
    }

    #[test]
    fn a_wait_nothing_announced_runs_at_a_present_and_is_counted() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(h) = host() else { return };
        let t = Timeline::new(&h.device, D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
        let (f, g) = (fence(), fence());
        let before = faults::count(Fault::WaitForced);
        t.push([Entry::Wait(FenceRef::new(f), 9)]);
        signal(&t, g, 1);
        std::thread::sleep(Duration::from_millis(10));
        assert_eq!(g.value(), 0);
        t.present(Box::new(|_| {}));
        t.drain();
        assert_eq!(g.value(), 1);
        assert!(faults::count(Fault::WaitForced) > before);
    }

    #[test]
    fn a_memory_wait_on_a_write_another_queue_sends_goes_through_the_card() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(h) = host() else { return };
        let a = Timeline::new(&h.device, D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
        let b = Timeline::new(&h.device, D3D12_COMMAND_LIST_TYPE_COMPUTE).unwrap();
        let cell = Box::leak(Box::new(0u64));
        let address = std::ptr::from_mut(cell) as u64;
        let g = fence();
        let wait = MemoryWait { address, compare: 7, reference: 3, mask: u64::MAX, wide: true };
        a.push([Entry::MemoryWait(wait)]);
        signal(&a, g, 1);
        std::thread::sleep(Duration::from_millis(10));
        assert_eq!(g.value(), 0);
        let id = announce_write(address, Written::Value(3), true);
        b.push([Entry::MemoryWrite(MemoryWrite { address, written: Written::Value(3), wide: true, id })]);
        b.drain();
        a.drain();
        // SAFETY: our own cell.
        assert_eq!(unsafe { std::ptr::read_volatile(cell) }, 3);
        assert_eq!(g.value(), 1);
    }

    #[test]
    fn memory_compares_follow_the_console_numbering() {
        let w = |compare, reference, wide| MemoryWait { address: 1, compare, reference, mask: 0, wide };
        assert!(!w(1, 0, true).meets(0));
        assert!(w(2, 5, true).meets(4));
        assert!(w(3, 5, true).meets(5));
        assert!(w(7, 5, true).meets(6));
        assert!(w(0, 5, true).meets(0));
        // 32-bit with mask 0 here means "all bits" only after the list sets it;
        // the timeline is given the mask the list decided.
        let m = MemoryWait { address: 1, compare: 3, reference: 0x1_0000_0005, mask: 0xffff_ffff, wide: false };
        assert!(m.meets(5));
    }
}
