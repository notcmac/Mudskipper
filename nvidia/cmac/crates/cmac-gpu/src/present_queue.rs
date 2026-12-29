//! A command queue of its own for the presents of the layer's own frame
//! generation (`crate::dlssfg`: NGX's DLSS-G called directly, MVFG, FSR and
//! DittoSR), `CMAC_PRESENT_QUEUE`.
//!
//! Ported 2026-12-22.
//!
//! A present runs on the queue its swap chain was made on, behind every list
//! sent to that queue before it. On the graphics queue a generated picture
//! and the title's own picture behind it wait behind the draws of the title's
//! next frame, which are on the queue already when their times come. With
//! the swap chain made on a second `DIRECT` queue of high priority, the list
//! that puts a picture into the back buffer and its `Present` wait only for
//! the list that made the picture.
//!
//! Which swap chains get one ([`wanted`]): a plain one of ours, made while the layer's
//! own frame generation is asked for and can run. Never Streamline's proxy swap chain,
//! never Intel's. So the path with Streamline's frame generation is exactly as it was.
//!
//! The switch: `CMAC_PRESENT_QUEUE=0` (also `off`, `false`, `no`) makes no
//! such queue anywhere, and everything is as before this file. `1` (`on`,
//! `true`, `yes`) makes one for every plain swap chain of ours. Unset, empty
//! or anything else: the rule above. Read when a swap chain is made; it
//! changes no shader and no pipeline, so it is no part of the pipeline
//! cache's identity (`pipeline::manifest`).
//!
//! The order between the two queues, the same in every case:
//!
//! - A value of a fence is waited for only once its `Signal` call has
//!   returned success ([`Signals`], and `crate::dlssfg`'s `sent`). Every
//!   wait so names a signal that is on the other queue already, sent before
//!   it: no wait can wait for itself through the other queue, whatever the
//!   card's order between the queues.
//! - Frame generation (`crate::dlssfg`): the list that makes a frame's
//!   pictures runs on the graphics queue and signals the owner's fence. Each
//!   list that puts one of them into the back buffer runs here, behind a wait
//!   for that value, and signals the next. The list that makes the next
//!   frame's pictures waits, on the graphics queue, for the last value
//!   signalled here: it writes the textures the lists here read
//!   ([`wait_before`]).
//! - A plain present (the title's frame shown as it is: a menu, the map, a
//!   frame read back): on Windows a list that writes a swap chain's buffer
//!   may run only on the swap chain's own queue. So the frame is drawn into
//!   [`PresentQueue::staging`] on the graphics queue; a list here, behind a
//!   wait for a signal sent to the graphics queue after that
//!   ([`Present::copy_to_back`]), copies it into the buffer; then `Present`,
//!   and a signal here behind it ([`Present::presented`]) that the graphics
//!   queue waits for before the staging texture is written again
//!   ([`PresentQueue::before_copy`]).
//! - Before the swap chain's buffers are made again, and before it is let
//!   go: everything sent here has run ([`PresentQueue::idle`], at most 2 s;
//!   otherwise the change waits for the next present).
//!
//! Left out of the port, with the reason:
//!
//! - It works unchanged through the staging texture; alone it asks for no queue here, as
//!   it would gain a copy and nothing else.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

/// Said once for each place: these are faults that would otherwise be said
/// at every present.
macro_rules! once {
    ($level:ident, $($arg:tt)+) => {{
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::$level!($($arg)+);
        }
    }};
}

/// How long [`PresentQueue::idle`] waits for the card.
const IDLE_MS: u32 = 2000;

/// What [`PresentQueue::idle`] found.
///
/// A fence that reads `u64::MAX` is a removed device's: never taken as
/// "everything has run".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrainOutcome {
    Drained,
    TimedOut,
    DeviceRemoved,
}

pub(crate) fn classify_drain(signalled: bool, completed: u64, target: u64) -> DrainOutcome {
    if completed == u64::MAX {
        return DrainOutcome::DeviceRemoved;
    }
    if !signalled {
        return DrainOutcome::TimedOut;
    }
    if completed >= target { DrainOutcome::Drained } else { DrainOutcome::TimedOut }
}

/// What `CMAC_PRESENT_QUEUE` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Asked {
    /// Unset, empty, or no value of the switch: [`wanted`]'s own rule.
    Auto,
    Off,
    On,
}

pub(crate) fn asked(value: Option<&str>) -> Asked {
    let Some(value) = value.map(str::trim) else { return Asked::Auto };
    let is = |words: &[&str]| words.iter().any(|w| value.eq_ignore_ascii_case(w));
    if is(&["0", "off", "false", "no"]) {
        Asked::Off
    } else if is(&["1", "on", "true", "yes"]) {
        Asked::On
    } else {
        Asked::Auto
    }
}

/// The swap chain about to be made, as far as the queue's choice goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Chain {
    /// Streamline's proxy swap chain, or a plain one made because the proxy
    /// could not be: Streamline is loaded and has the queue it was given.
    pub(crate) streamline: bool,
    /// Intel's XeSS frame generation swap chain.
    pub(crate) intel: bool,
    /// The layer's own frame generation is asked for and can run now
    /// (`crate::dlssfg::own_wanted`).
    pub(crate) own_generation: bool,
    /// Its presents are paced for one queue (`CMAC_FG_MIDFRAME`, on by
    /// itself under Wine, where a second queue may be the same queue to the
    /// driver).
    pub(crate) single_queue: bool,
}

/// Whether the swap chain is made on a queue of its own.
///
/// Rule for a plain swap chain is "frame generation or Frame Warp" (`wanted` there); here
/// it is the layer's own frame generation alone (the module's comment says why Frame Warp
/// asks for none), and not where its presents are paced for a single queue. Asked for
/// outright it is made for any plain swap chain; never for Streamline's or Intel's.
pub(crate) fn wanted(asked: Asked, chain: Chain) -> bool {
    if chain.streamline || chain.intel {
        return false;
    }
    match asked {
        Asked::Off => false,
        Asked::On => true,
        Asked::Auto => chain.own_generation && !chain.single_queue,
    }
}

/// The queue a list of frame generation's runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum On {
    /// It makes a frame's pictures.
    Graphics,
    /// It puts one of them into the swap chain's buffer.
    Present,
    /// Never a list's own queue, only what the one before it may have run
    /// on: the swap chain was made again since, and with it its queue. The
    /// next list then waits for the last whichever queue it runs on (a wait
    /// for what the same queue has run already holds nothing up).
    Elsewhere,
}

/// The value of the owner's fence the queue of `this` list is told to wait
/// for before it runs the list; none where the list before it ran on the
/// same queue (a queue runs what it is sent in order), where there was none,
/// or where the swap chain has no queue of its own (`bound` false:
/// everything is on the graphics queue, as before).
///
/// `sent` is the value signalled behind the owner's last list, on whichever
/// queue it ran: with this wait every list of the owner's runs behind the
/// one sent before it, so its fence only rises, and a value reached says
/// that every list up to it has run.
pub(crate) fn wait_before(bound: bool, last: Option<On>, this: On, sent: u64) -> Option<u64> {
    (bound && sent != 0 && last.is_some_and(|last| last != this)).then_some(sent)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tried {
    Sent(u64),
    Unsent,
}

/// A list whose last run has finished (`done`), or a new one.
fn free_or_new<T>(
    lists: &mut Vec<T>,
    done: u64,
    mut sent: impl FnMut(&mut T) -> &mut u64,
    new: impl FnOnce() -> Option<T>,
) -> Option<usize> {
    if let Some(i) = lists.iter_mut().position(|l| *sent(l) <= done) {
        return Some(i);
    }
    let made = new()?;
    lists.push(made);
    Some(lists.len() - 1)
}

/// A list that was sent carries its value; one that was not is let go (it
/// may be half recorded).
fn settle<T>(lists: &mut Vec<T>, index: usize, tried: Tried, mut sent: impl FnMut(&mut T) -> &mut u64) {
    match tried {
        Tried::Sent(v) => *sent(&mut lists[index]) = v,
        Tried::Unsent => {
            lists.swap_remove(index);
        }
    }
}

pub(crate) struct PresentQueue {
    queue: ID3D12CommandQueue,
    /// Signalled on the graphics queue, waited for on this one.
    behind: ID3D12Fence,
    behind_sent: Signals,
    /// Signalled on this queue behind each present.
    after: ID3D12Fence,
    after_sent: Presents,
    /// Signalled on this queue for [`PresentQueue::idle`].
    idle: ID3D12Fence,
    idle_sent: AtomicU64,
    /// Auto-reset event for [`PresentQueue::idle`], as `usize`.
    event: usize,
    /// A list ran here and the signal behind its present could not be sent:
    /// the staging texture is not written again until a proven
    /// [`PresentQueue::idle`].
    quarantined: AtomicBool,
    /// The title's plain present on this queue ([`PresentQueue::staging`]).
    plain: Mutex<Plain>,
    /// Mud-Vision's queue start probe ([`PresentQueue::probe`]); made at its
    /// first call, so a queue never probed holds nothing more than before.
    probe: Mutex<Option<Probe>>,
}

impl Drop for PresentQueue {
    fn drop(&mut self) {
        if self.event != 0 {
            // SAFETY: the event is this queue's alone.
            let _ = unsafe { CloseHandle(HANDLE(self.event as *mut c_void)) };
        }
    }
}

#[derive(Default)]
struct Plain {
    /// The picture of the next plain present, made for the swap chain's
    /// buffers `(width, height, format)`.
    staging: Option<(ID3D12Resource, (u64, u32, i32))>,
    /// Stagings of an earlier size, until a proven [`PresentQueue::idle`].
    old: Vec<ID3D12Resource>,
    /// Copy lists on this queue, each with the value of `after` behind its
    /// present.
    lists: Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList, u64)>,
    /// Lists that ran with no signal behind their present; never used again
    /// before a proven [`PresentQueue::idle`].
    quarantined_lists: Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList)>,
    /// The stagings those lists read; as the lists.
    quarantined_staging: Vec<ID3D12Resource>,
    /// What lists of frame generation's among them read; as the lists.
    quarantined_reads: Vec<Box<dyn std::any::Any + Send>>,
}

/// Values of a fence signalled on one queue and waited for on the other. A
/// value counts only once its signal was sent.
#[derive(Default)]
struct Signals(Mutex<u64>);

impl Signals {
    fn signal(&self, signal: impl FnOnce(u64) -> windows::core::Result<()>) -> windows::core::Result<u64> {
        let mut sent = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let value = *sent + 1;
        signal(value)?;
        *sent = value;
        Ok(value)
    }

    fn sent(&self) -> u64 {
        *self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// One present on this queue at a time, so that the value of `after` a copy
/// list carries is the one signalled behind its `Present`.
#[derive(Default)]
struct Presents {
    sent: Signals,
    turn: Mutex<()>,
}

struct PresentTurn<'a> {
    presents: &'a Presents,
    _held: MutexGuard<'a, ()>,
}

impl Presents {
    fn turn(&self) -> PresentTurn<'_> {
        PresentTurn { presents: self, _held: self.turn.lock().unwrap_or_else(|e| e.into_inner()) }
    }

    fn sent(&self) -> u64 {
        self.sent.sent()
    }
}

impl PresentTurn<'_> {
    fn value(&self) -> u64 {
        self.presents.sent.sent() + 1
    }

    fn signal(self, signal: impl FnOnce(u64) -> windows::core::Result<()>) -> windows::core::Result<u64> {
        self.presents.sent.signal(signal)
    }
}

// SAFETY: D3D12 queues and fences are free-threaded; the event is a Win32
// handle; the rest is behind locks.
unsafe impl Send for PresentQueue {}
// SAFETY: as above.
unsafe impl Sync for PresentQueue {}

fn create_queue_objects(device: &ID3D12Device) -> windows::core::Result<PresentQueue> {
    // SAFETY: plain D3D12 object and Win32 event creation.
    unsafe {
        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
            Priority: D3D12_COMMAND_QUEUE_PRIORITY_HIGH.0,
            ..Default::default()
        })?;
        let behind: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        let after: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        let idle: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        let event = CreateEventW(None, false, false, None)?;
        Ok(PresentQueue {
            queue,
            behind,
            behind_sent: Signals::default(),
            after,
            after_sent: Presents::default(),
            idle,
            idle_sent: AtomicU64::new(0),
            event: event.0 as usize,
            quarantined: AtomicBool::new(false),
            plain: Mutex::new(Plain::default()),
            probe: Mutex::new(None),
        })
    }
}

/// `CMAC_PRESENT_QUEUE`, read once.
fn switch() -> Asked {
    static ASKED: OnceLock<Asked> = OnceLock::new();
    *ASKED.get_or_init(|| asked(std::env::var("CMAC_PRESENT_QUEUE").ok().as_deref()))
}

/// The queue for the swap chain `chain` describes, about to be made; none
/// where it is not wanted ([`wanted`]) or could not be made: the swap chain
/// is then made on the graphics queue, as before. Which it is, is said once.
pub(crate) fn create(device: &ID3D12Device, chain: Chain) -> Option<Arc<PresentQueue>> {
    let asked = switch();
    if !wanted(asked, chain) {
        once!(
            info,
            ?asked,
            ?chain,
            "presents: on the graphics queue (CMAC_PRESENT_QUEUE: a queue of their own only for a plain swap chain \
             made while the layer's own frame generation is on)"
        );
        return None;
    }
    match create_queue_objects(device) {
        Ok(made) => {
            once!(
                info,
                ?asked,
                ?chain,
                "presents: on a queue of their own, the pictures of frame generation no longer behind the next \
                 frame's draws (CMAC_PRESENT_QUEUE=0 puts them back on the graphics queue)"
            );
            Some(Arc::new(made))
        }
        Err(e) => {
            tracing::warn!(error = %e, "presents: no queue of their own could be made; on the graphics queue as before");
            None
        }
    }
}

/// How a list of frame generation's sent to this queue went ([`Present::run`]).
#[derive(Debug)]
pub(crate) enum Ran {
    /// It runs, with the signal behind it.
    Sent,
    /// Nothing was sent.
    Unsent(windows::core::Error),
    /// The list runs and no signal follows it: its end shows on no fence.
    Unsignalled(windows::core::Error),
}

impl PresentQueue {
    pub(crate) fn queue(&self) -> &ID3D12CommandQueue {
        &self.queue
    }

    pub(crate) fn is_quarantined(&self) -> bool {
        self.quarantined.load(Acquire)
    }

    /// This queue waits for everything sent to `graphics` so far.
    fn behind(&self, graphics: &ID3D12CommandQueue) -> bool {
        let waited = self
            .behind_sent
            // SAFETY: a live queue and our fence.
            .signal(|value| unsafe { graphics.Signal(&self.behind, value) })
            // SAFETY: our queue and fence; the value's signal was sent above.
            .and_then(|value| unsafe { self.queue.Wait(&self.behind, value) });
        if let Err(e) = &waited {
            once!(warn, error = %e, "presents: the present queue could not be told to wait for the graphics queue (said once)");
        }
        waited.is_ok()
    }

    /// The turn of one present on this queue: held from before its list is
    /// sent until the signal behind its `Present` ([`Present::presented`]).
    pub(crate) fn present(&self) -> Present<'_> {
        Present { queue: self, turn: self.after_sent.turn() }
    }

    /// `graphics` waits for the last present here, which read the staging
    /// texture. False if that cannot be had (a present with no signal behind
    /// it, a removed device, a wait not taken): the caller must not write
    /// the staging texture then.
    pub(crate) fn before_copy(&self, graphics: &ID3D12CommandQueue) -> bool {
        if self.is_quarantined() {
            return false;
        }
        // SAFETY: our fence.
        if unsafe { self.after.GetCompletedValue() } == u64::MAX {
            return false;
        }
        let value = self.after_sent.sent();
        if value != 0 {
            // SAFETY: a live queue and our fence; the value's signal was sent.
            if let Err(e) = unsafe { graphics.Wait(&self.after, value) } {
                once!(warn, error = %e, "presents: the graphics queue could not be told to wait for the last present (said once)");
                return false;
            }
        }
        true
    }

    /// The texture the title's plain present is drawn into on the graphics
    /// queue, as `buffer` (one of the swap chain's) is: same size, format and
    /// state of rest. Made again when those change; the earlier one is kept
    /// until a proven [`PresentQueue::idle`].
    pub(crate) fn staging(&self, device: &ID3D12Device, buffer: &ID3D12Resource) -> Option<ID3D12Resource> {
        if self.is_quarantined() {
            return None;
        }
        // SAFETY: a live back buffer of the swap chain.
        let desc = unsafe { buffer.GetDesc() };
        let key = (desc.Width, desc.Height, desc.Format.0);
        let mut plain = self.plain.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((staging, made_for)) = &plain.staging
            && *made_for == key
        {
            return Some(staging.clone());
        }
        let desc = D3D12_RESOURCE_DESC { Alignment: 0, Flags: desc.Flags | D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, ..desc };
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a texture.
        let created = unsafe {
            device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_PRESENT, None, &mut made)
        };
        match (created, made) {
            (Ok(()), Some(made)) => {
                crate::hostmem::committed(crate::hostmem::Pool::FrameGen, &heap, &made);
                if let Some((earlier, _)) = plain.staging.replace((made.clone(), key)) {
                    plain.old.push(earlier);
                }
                Some(made)
            }
            (created, _) => {
                once!(warn, error = ?created.err(), "presents: no texture for the plain present on the present queue (said once)");
                None
            }
        }
    }

    /// Waits, for at most [`IDLE_MS`], until everything sent to this queue so
    /// far has run. Only when that is proven are earlier stagings and
    /// quarantined lists let go.
    pub(crate) fn idle(&self) -> DrainOutcome {
        // SAFETY: our fence; looked at before anything is signalled.
        if unsafe { self.idle.GetCompletedValue() } == u64::MAX {
            return DrainOutcome::DeviceRemoved;
        }
        let value = self.idle_sent.fetch_add(1, Relaxed) + 1;
        let event = HANDLE(self.event as *mut c_void);
        // SAFETY: our queue, fence and auto-reset event; the wait has an end.
        let (signalled, completed) = unsafe {
            let signalled = self.queue.Signal(&self.idle, value).is_ok();
            if signalled {
                let now = self.idle.GetCompletedValue();
                if now != u64::MAX && now < value && self.idle.SetEventOnCompletion(value, event).is_ok() {
                    WaitForSingleObject(event, IDLE_MS);
                }
            }
            (signalled, self.idle.GetCompletedValue())
        };
        let outcome = classify_drain(signalled, completed, value);
        match outcome {
            DrainOutcome::Drained => {
                let mut plain = self.plain.lock().unwrap_or_else(|e| e.into_inner());
                plain.old.clear();
                plain.quarantined_lists.clear();
                plain.quarantined_staging.clear();
                plain.quarantined_reads.clear();
                self.quarantined.store(false, Release);
            }
            DrainOutcome::TimedOut => {
                tracing::warn!(
                    signalled,
                    completed,
                    value,
                    "presents: the present queue had not run everything after {IDLE_MS} ms; what its lists name is kept"
                );
            }
            DrainOutcome::DeviceRemoved => {
                once!(warn, signalled, value, "presents: the present queue's fence reads a removed device (said once)");
            }
        }
        outcome
    }

    /// Keeps a list that was sent here with no signal behind it
    /// ([`Ran::Unsignalled`]) and was not seen to finish: let go only at a
    /// proven [`PresentQueue::idle`], whatever becomes of its owner meanwhile
    /// (this queue outlives the swap chain's last present, and is drained
    /// before the swap chain is let go).
    pub(crate) fn keeps(&self, allocator: ID3D12CommandAllocator, list: ID3D12GraphicsCommandList) {
        self.plain.lock().unwrap_or_else(|e| e.into_inner()).quarantined_lists.push((allocator, list));
    }

    /// Whether lists are kept here that were not seen to finish.
    pub(crate) fn keeps_any(&self) -> bool {
        !self.plain.lock().unwrap_or_else(|e| e.into_inner()).quarantined_lists.is_empty()
    }

    /// Keeps `read`, which a list given to [`PresentQueue::keeps`] reads (its
    /// pictures, the panel's buffer), as long as that list.
    pub(crate) fn keeps_read(&self, read: Box<dyn std::any::Any + Send>) {
        self.plain.lock().unwrap_or_else(|e| e.into_inner()).quarantined_reads.push(read);
    }

    /// A present ran with no signal behind it: its list and the staging it
    /// read are set aside, and nothing is drawn for this queue until a
    /// proven [`PresentQueue::idle`].
    fn quarantine_untracked_present(&self, attempted_value: u64) {
        self.quarantined.store(true, Release);
        let mut plain = self.plain.lock().unwrap_or_else(|e| e.into_inner());
        let mut i = 0;
        while i < plain.lists.len() {
            if plain.lists[i].2 >= attempted_value {
                let (allocator, list, _) = plain.lists.swap_remove(i);
                plain.quarantined_lists.push((allocator, list));
            } else {
                i += 1;
            }
        }
        if let Some((staging, _)) = plain.staging.take() {
            plain.quarantined_staging.push(staging);
        }
    }
}

/// What a GPU wait for `value` of a fence comes to under the order rule (the
/// module's comment): a value is waited for only once its `Signal` call has
/// returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WaitRule {
    /// Nothing to wait for: value 0, or the fence has reached it already.
    Skip,
    /// The wait is sent.
    Wait,
    /// Never sent: the fence is one of this queue's own and `value` was not
    /// signalled yet (the queue would wait for itself), or the fence reads a
    /// removed device.
    Refuse,
}

/// The order rule for a wait on this queue. `completed` is the fence's
/// completed value; `own_sent` is the last value whose signal was sent when
/// the fence is one of this queue's own, `None` for another owner's fence
/// (whose caller hands only a sent value: `mudvision::frame::Sent`).
pub(crate) fn wait_rule(value: u64, completed: u64, own_sent: Option<u64>) -> WaitRule {
    if completed == u64::MAX {
        return WaitRule::Refuse;
    }
    if own_sent.is_some_and(|sent| value > sent) {
        return WaitRule::Refuse;
    }
    if value == 0 || completed >= value { WaitRule::Skip } else { WaitRule::Wait }
}

/// Mud-Vision's queue start probe (`gdfg::mudvision::probe`, M0): two
/// textures of ours, a 4K-sized copy between them, the lists that run it and
/// a fence behind each.
struct Probe {
    from: ID3D12Resource,
    to: ID3D12Resource,
    fence: ID3D12Fence,
    sent: Signals,
    lists: Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList, u64)>,
}

/// The size of the probe's copy: a 4K picture of 8-bit colour.
const PROBE_SIZE: (u64, u32) = (3840, 2160);

impl Probe {
    fn new(device: &ID3D12Device) -> windows::core::Result<Probe> {
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: PROBE_SIZE.0,
            Height: PROBE_SIZE.1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        // Each texture rests in the state the copy needs, so the probe's list
        // has no barrier at all.
        let texture = |state| -> windows::core::Result<ID3D12Resource> {
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: plain creation of a texture.
            unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made)? };
            let made = made.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_POINTER))?;
            let bytes = crate::hostmem::committed_sized(crate::hostmem::Pool::FrameGen, &heap, &made);
            crate::gdfg::mudvision::memory::made(bytes.unwrap_or(0));
            Ok(made)
        };
        let from = texture(D3D12_RESOURCE_STATE_COPY_SOURCE)?;
        let to = texture(D3D12_RESOURCE_STATE_COPY_DEST)?;
        // SAFETY: plain creation of a fence.
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE)? };
        Ok(Probe { from, to, fence, sent: Signals::default(), lists: Vec::new() })
    }
}

/// Mud-Vision's calls (`crate::gdfg::mudvision`, AMD only, every one behind
/// its switches). With Mud-Vision off none is ever called, so this queue
/// behaves as before.
impl PresentQueue {
    /// A probe list (a 4K-sized copy between two of our textures, bracketed
    /// by timestamps) behind a GPU wait for `after`; no back buffer touched;
    /// not counted as a present. Off: never called.
    ///
    /// Writes timestamp `at` before the copy and `at + 1` after it into
    /// `stamps` (the caller's heap, resolved by the caller once
    /// [`PresentQueue::probe_ran`] says the probe has run). `after` must be a
    /// value whose `Signal` call has returned (a `mudvision::frame::Sent`).
    /// The probe holds no present's turn: it runs between this queue's lists
    /// in the order it is sent. With `resolve`, the two stamps are resolved
    /// into it at byte `at * 8` in the same list (the probe's own read-back,
    /// L04). False: nothing was sent.
    ///
    /// Only under Mud-Vision's master (`mudvision::probe::effective`): its
    /// wait holds back every present sent after it, which only the slides,
    /// which wait for the same value, can afford (review 2026-12-29).
    pub(crate) fn probe(
        &self,
        device: &ID3D12Device,
        after: (&ID3D12Fence, u64),
        stamps: &ID3D12QueryHeap,
        at: u32,
        resolve: Option<&ID3D12Resource>,
    ) -> bool {
        if self.is_quarantined() || !crate::gdfg::mudvision::on() {
            return false;
        }
        let mut slot = self.probe.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            match Probe::new(device) {
                Ok(made) => *slot = Some(made),
                Err(e) => {
                    once!(warn, error = %e, "mud-vision: no textures for the present queue's probe (said once)");
                    return false;
                }
            }
        }
        let Some(probe) = slot.as_mut() else { return false };
        // SAFETY: our fence.
        let done = unsafe { probe.fence.GetCompletedValue() };
        if done == u64::MAX {
            return false;
        }
        let new = || {
            // SAFETY: plain creation of an allocator and a list.
            let made = unsafe {
                (|| -> windows::core::Result<(ID3D12CommandAllocator, ID3D12GraphicsCommandList, u64)> {
                    let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                    let list: ID3D12GraphicsCommandList =
                        device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
                    list.Close()?;
                    Ok((allocator, list, 0))
                })()
            };
            made.inspect_err(|e| once!(warn, error = %e, "mud-vision: no list for the present queue's probe (said once)")).ok()
        };
        let Some(index) = free_or_new(&mut probe.lists, done, |l| &mut l.2, new) else {
            return false;
        };
        let (from, to) = (probe.from.clone(), probe.to.clone());
        let (allocator, list, _) = &mut probe.lists[index];
        // SAFETY: the list's last run has finished; both textures rest in
        // the states the copy needs. Cast before anything is sent.
        let prepared: windows::core::Result<ID3D12CommandList> = unsafe {
            (|| {
                allocator.Reset()?;
                list.Reset(&*allocator, None)?;
                list.EndQuery(stamps, D3D12_QUERY_TYPE_TIMESTAMP, at);
                list.CopyResource(&to, &from);
                list.EndQuery(stamps, D3D12_QUERY_TYPE_TIMESTAMP, at + 1);
                if let Some(back) = resolve {
                    list.ResolveQueryData(stamps, D3D12_QUERY_TYPE_TIMESTAMP, at, 2, back, u64::from(at) * 8);
                }
                list.Close()?;
                list.cast()
            })()
        };
        let cmd = match prepared {
            Ok(cmd) => cmd,
            Err(e) => {
                once!(warn, error = %e, "mud-vision: the present queue's probe could not be recorded (said once)");
                settle(&mut probe.lists, index, Tried::Unsent, |l| &mut l.2);
                return false;
            }
        };
        // The probe's own fence is checked here: its lock is held.
        let own_sent = if after.0.as_raw() == probe.fence.as_raw() { Some(probe.sent.sent()) } else { self.fixed_sent(after.0) };
        if self.wait_by_rule(after.0, after.1, own_sent).is_err() {
            settle(&mut probe.lists, index, Tried::Unsent, |l| &mut l.2);
            return false;
        }
        // SAFETY: a closed list on our queue.
        unsafe { self.queue.ExecuteCommandLists(&[Some(cmd)]) };
        // SAFETY: our queue and fence.
        match probe.sent.signal(|value| unsafe { self.queue.Signal(&probe.fence, value) }) {
            Ok(value) => {
                settle(&mut probe.lists, index, Tried::Sent(value), |l| &mut l.2);
                true
            }
            Err(e) => {
                // It runs with no signal behind it: its list is kept until a
                // proven idle, as a present's would be.
                once!(warn, error = %e, "mud-vision: no signal behind the present queue's probe (said once)");
                let (allocator, list, _) = probe.lists.swap_remove(index);
                self.keeps(allocator, list);
                true
            }
        }
    }

    /// Whether every probe sent so far has run (its timestamps can be
    /// resolved). True when none was sent.
    pub(crate) fn probe_ran(&self) -> bool {
        let slot = self.probe.lock().unwrap_or_else(|e| e.into_inner());
        let Some(probe) = slot.as_ref() else { return true };
        // SAFETY: our fence.
        let done = unsafe { probe.fence.GetCompletedValue() };
        done != u64::MAX && done >= probe.sent.sent()
    }

    /// The present queue waits on the GPU for `value` of `fence` (a signal
    /// already sent) before what is sent to it next: Mud-Vision's slide
    /// lists wait for `mv_ready` and the compute queue this way.
    ///
    /// The order rule ([`wait_rule`]): nothing is sent for value 0 or a value
    /// reached already; a wait for one of this queue's own fences at a value
    /// not yet signalled, or on a removed device, is refused (an error, and
    /// nothing is sent).
    pub(crate) fn wait_other(&self, fence: &ID3D12Fence, value: u64) -> windows::core::Result<()> {
        let own_sent = self.own_sent(fence);
        self.wait_by_rule(fence, value, own_sent)
    }

    /// [`PresentQueue::wait_other`] with `own_sent` known.
    fn wait_by_rule(&self, fence: &ID3D12Fence, value: u64, own_sent: Option<u64>) -> windows::core::Result<()> {
        // SAFETY: a live fence.
        let completed = unsafe { fence.GetCompletedValue() };
        match wait_rule(value, completed, own_sent) {
            WaitRule::Skip => Ok(()),
            // SAFETY: our queue; the value's signal was sent (the rule above,
            // and the caller's `Sent` for another owner's fence).
            WaitRule::Wait => unsafe { self.queue.Wait(fence, value) },
            WaitRule::Refuse => {
                once!(
                    warn,
                    value,
                    completed,
                    ?own_sent,
                    "mud-vision: a wait on the present queue was refused (a value not signalled yet, or a removed device; said once)"
                );
                Err(windows::Win32::Foundation::E_INVALIDARG.into())
            }
        }
    }

    /// The last value sent of `fence` when it is one of this queue's own.
    fn own_sent(&self, fence: &ID3D12Fence) -> Option<u64> {
        self.fixed_sent(fence).or_else(|| {
            let slot = self.probe.lock().unwrap_or_else(|e| e.into_inner());
            slot.as_ref().filter(|p| p.fence.as_raw() == fence.as_raw()).map(|p| p.sent.sent())
        })
    }

    /// As [`PresentQueue::own_sent`] for the fences made with the queue (not the probe's).
    fn fixed_sent(&self, fence: &ID3D12Fence) -> Option<u64> {
        let raw = fence.as_raw();
        if raw == self.behind.as_raw() {
            Some(self.behind_sent.sent())
        } else if raw == self.after.as_raw() {
            Some(self.after_sent.sent())
        } else if raw == self.idle.as_raw() {
            Some(self.idle_sent.load(Relaxed))
        } else {
            None
        }
    }

    /// The queue's timestamp frequency in Hz (stamps on this queue).
    pub(crate) fn timestamp_frequency(&self) -> Option<u64> {
        // SAFETY: our live queue.
        unsafe { self.queue.GetTimestampFrequency().ok() }.filter(|&f| f > 0)
    }
}

pub(crate) struct Present<'a> {
    queue: &'a PresentQueue,
    turn: PresentTurn<'a>,
}

impl Present<'_> {
    /// Inside this present's turn, before its list: the queue waits on the
    /// GPU for `value` of `fence` (a signal already sent), Mud-Vision's
    /// slide made on another queue (`mudvision::queue::run_slide`, QUEUE=
    /// compute|graphics). The order rule of [`PresentQueue::wait_other`].
    pub(crate) fn wait_other(&self, fence: &ID3D12Fence, value: u64) -> windows::core::Result<()> {
        self.queue.wait_other(fence, value)
    }

    /// Sends this queue the list that copies `staging` into `buffer`, the
    /// swap chain's current one, behind a wait for everything sent to
    /// `graphics` so far (the list that drew `staging` among it). False if
    /// nothing was sent: the caller does not present then.
    #[inline(never)]
    pub(crate) fn copy_to_back(
        &self,
        device: &ID3D12Device,
        graphics: &ID3D12CommandQueue,
        buffer: &ID3D12Resource,
        staging: &ID3D12Resource,
    ) -> bool {
        if self.queue.is_quarantined() {
            return false;
        }
        // SAFETY: our fence.
        let done = unsafe { self.queue.after.GetCompletedValue() };
        if done == u64::MAX {
            return false;
        }
        if !self.queue.behind(graphics) {
            return false;
        }
        let value = self.turn.value();
        let mut plain = self.queue.plain.lock().unwrap_or_else(|e| e.into_inner());
        let new = || {
            // SAFETY: plain creation of an allocator and a list.
            let made = unsafe {
                (|| -> windows::core::Result<(ID3D12CommandAllocator, ID3D12GraphicsCommandList, u64)> {
                    let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                    let list: ID3D12GraphicsCommandList =
                        device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
                    list.Close()?;
                    Ok((allocator, list, 0))
                })()
            };
            made.inspect_err(|e| once!(warn, error = %e, "presents: no list for the copy on the present queue (said once)")).ok()
        };
        let Some(index) = free_or_new(&mut plain.lists, done, |l| &mut l.2, new) else {
            return false;
        };
        let (allocator, list, _) = &mut plain.lists[index];
        // SAFETY: the list's last run has finished; `staging` and `buffer`
        // rest in the PRESENT state. The list is cast before anything is
        // sent, so an error here is one before the submission.
        let prepared: windows::core::Result<ID3D12CommandList> = unsafe {
            (|| {
                allocator.Reset()?;
                list.Reset(&*allocator, None)?;
                list.ResourceBarrier(&[
                    crate::host::transition(staging, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_COPY_SOURCE),
                    crate::host::transition(buffer, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_COPY_DEST),
                ]);
                list.CopyResource(buffer, staging);
                list.ResourceBarrier(&[
                    crate::host::transition(staging, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_PRESENT),
                    crate::host::transition(buffer, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PRESENT),
                ]);
                list.Close()?;
                list.cast()
            })()
        };
        let tried = match prepared {
            Ok(cmd) => {
                // SAFETY: a closed list, sent to the queue the swap chain was made on.
                unsafe { self.queue.queue.ExecuteCommandLists(&[Some(cmd)]) };
                Tried::Sent(value)
            }
            Err(e) => {
                once!(warn, error = %e, "presents: the copy on the present queue could not be recorded (said once)");
                Tried::Unsent
            }
        };
        settle(&mut plain.lists, index, tried, |l| &mut l.2);
        tried == Tried::Sent(value)
    }

    /// Runs `list`, a closed list of frame generation's that puts a picture
    /// into the swap chain's buffer, on this queue: behind a wait for `after`
    /// of `fence` where there is one ([`wait_before`]), and with `next`
    /// signalled on `fence` behind it.
    pub(crate) fn run(&self, list: &ID3D12GraphicsCommandList, fence: &ID3D12Fence, after: Option<u64>, next: u64) -> Ran {
        let queue = &self.queue.queue;
        // The cast first: an error before anything is sent.
        let cmd: ID3D12CommandList = match list.cast() {
            Ok(cmd) => cmd,
            Err(e) => return Ran::Unsent(e),
        };
        // SAFETY: our queue, the caller's fence and closed list; `after` is
        // a value whose signal was sent (the caller's `sent`).
        unsafe {
            if let Some(after) = after
                && let Err(e) = queue.Wait(fence, after)
            {
                return Ran::Unsent(e);
            }
            queue.ExecuteCommandLists(&[Some(cmd)]);
            match queue.Signal(fence, next) {
                Ok(()) => Ran::Sent,
                Err(e) => Ran::Unsignalled(e),
            }
        }
    }

    /// [`Present::run`] with the wait on another fence than the one signalled (Mud-Vision's picture ring, whose
    /// lists on the graphics queue signal a fence of their own: `dlssfg::MvSplit`).
    pub(crate) fn run_waiting(&self, list: &ID3D12GraphicsCommandList, wait: Option<(&ID3D12Fence, u64)>, fence: &ID3D12Fence, next: u64) -> Ran {
        let queue = &self.queue.queue;
        let cmd: ID3D12CommandList = match list.cast() {
            Ok(cmd) => cmd,
            Err(e) => return Ran::Unsent(e),
        };
        // SAFETY: our queue, the caller's fences and closed list; the waited value's signal was sent.
        unsafe {
            if let Some((on, value)) = wait
                && let Err(e) = queue.Wait(on, value)
            {
                return Ran::Unsent(e);
            }
            queue.ExecuteCommandLists(&[Some(cmd)]);
            match queue.Signal(fence, next) {
                Ok(()) => Ran::Sent,
                Err(e) => Ran::Unsignalled(e),
            }
        }
    }

    /// The present was called: a signal behind it, which the graphics queue
    /// waits for before the staging texture is written again.
    pub(crate) fn presented(self) {
        let Present { queue, turn } = self;
        let attempted = turn.value();
        // SAFETY: our queue and fence.
        if let Err(e) = turn.signal(|value| unsafe { queue.queue.Signal(&queue.after, value) }) {
            tracing::warn!(
                error = %e,
                attempted,
                "presents: no signal could be sent behind a present; nothing is drawn for the present queue until it is known to have run everything"
            );
            queue.quarantine_untracked_present(attempted);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NATIVE: Chain = Chain { streamline: false, intel: false, own_generation: false, single_queue: false };

    #[test]
    fn the_switch_reads_off_on_and_everything_else_as_its_own_rule() {
        for off in ["0", " 0 ", "off", "OFF", "false", "no"] {
            assert_eq!(asked(Some(off)), Asked::Off, "{off:?}");
        }
        for on in ["1", " 1 ", "on", "On", "true", "yes"] {
            assert_eq!(asked(Some(on)), Asked::On, "{on:?}");
        }
        // `fallback` is no value here.
        for auto in ["", " ", "auto", "fallback", "2"] {
            assert_eq!(asked(Some(auto)), Asked::Auto, "{auto:?}");
        }
        assert_eq!(asked(None), Asked::Auto);
    }

    #[test]
    fn the_present_queue_is_for_the_layers_own_frame_generation_on_a_plain_swap_chain() {
        // By itself: with the layer's own frame generation, and only then.
        assert!(!wanted(Asked::Auto, NATIVE));
        assert!(wanted(Asked::Auto, Chain { own_generation: true, ..NATIVE }));
        // Not where its presents are paced for one queue (Wine, CMAC_FG_MIDFRAME=1).
        assert!(!wanted(Asked::Auto, Chain { own_generation: true, single_queue: true, ..NATIVE }));
        // Off is off whatever is on; on is on for any plain swap chain.
        for own_generation in [false, true] {
            for single_queue in [false, true] {
                let chain = Chain { own_generation, single_queue, ..NATIVE };
                assert!(!wanted(Asked::Off, chain), "{chain:?}");
                assert!(wanted(Asked::On, chain), "{chain:?}");
            }
        }
    }

    #[test]
    fn streamlines_and_intels_swap_chains_never_get_a_present_queue() {
        for asked in [Asked::Auto, Asked::Off, Asked::On] {
            for own_generation in [false, true] {
                for single_queue in [false, true] {
                    for (streamline, intel) in [(true, false), (false, true), (true, true)] {
                        let chain = Chain { streamline, intel, own_generation, single_queue };
                        assert!(!wanted(asked, chain), "{asked:?} {chain:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_list_waits_only_for_a_list_before_it_on_the_other_queue() {
        use On::{Graphics, Present};
        // No queue of its own: nothing waits, as before.
        for last in [None, Some(Graphics), Some(Present)] {
            for this in [Graphics, Present] {
                assert_eq!(wait_before(false, last, this, 7), None, "{last:?} {this:?}");
            }
        }
        // The first list of all waits for nothing.
        assert_eq!(wait_before(true, None, Graphics, 0), None);
        assert_eq!(wait_before(true, None, Present, 0), None);
        // The picture into the buffer waits for the list that made it.
        assert_eq!(wait_before(true, Some(Graphics), Present, 7), Some(7));
        // The next frame's pictures wait for the last one shown.
        assert_eq!(wait_before(true, Some(Present), Graphics, 9), Some(9));
        // The same queue runs in order by itself.
        assert_eq!(wait_before(true, Some(Present), Present, 8), None);
        assert_eq!(wait_before(true, Some(Graphics), Graphics, 8), None);
        // After the swap chain was made again, whichever queue comes first waits.
        assert_eq!(wait_before(true, Some(On::Elsewhere), Graphics, 8), Some(8));
        assert_eq!(wait_before(true, Some(On::Elsewhere), Present, 8), Some(8));
        assert_eq!(wait_before(false, Some(On::Elsewhere), Graphics, 8), None);
    }

    #[test]
    fn a_value_whose_signal_failed_is_never_waited_for() {
        use windows::Win32::Foundation::E_FAIL;
        let signals = Signals::default();
        assert_eq!(signals.signal(|_| Ok(())).ok(), Some(1));
        assert!(signals.signal(|_| Err(E_FAIL.into())).is_err());
        assert_eq!(signals.sent(), 1);
        assert_eq!(signals.signal(|_| Ok(())).ok(), Some(2));
    }

    #[test]
    fn presents_on_two_threads_signal_the_values_their_lists_were_given() {
        let presents = Presents::default();
        let given = Mutex::new(Vec::new());
        std::thread::scope(|s| {
            for _ in 0..2 {
                s.spawn(|| {
                    for _ in 0..200 {
                        let turn = presents.turn();
                        let value = turn.value();
                        std::thread::sleep(std::time::Duration::from_micros(50));
                        let sent = turn.signal(|_| Ok(())).expect("sent");
                        given.lock().unwrap().push((value, sent));
                    }
                });
            }
        });
        let given = given.into_inner().unwrap();
        let wrong: Vec<_> = given.iter().filter(|(value, sent)| value != sent).collect();
        assert!(
            wrong.is_empty(),
            "{} of {} presents signalled another value than their list's, (list, signal): {:?}",
            wrong.len(),
            given.len(),
            &wrong[..wrong.len().min(4)]
        );
        let mut values: Vec<u64> = given.iter().map(|g| g.0).collect();
        values.sort_unstable();
        values.dedup();
        assert_eq!(values.len(), given.len(), "two lists were given one value");
        assert_eq!(presents.sent(), 400);
    }

    /// Mud-Vision's waits on this queue keep the order rule: a value is
    /// waited for only once its signal was sent.
    #[test]
    fn a_wait_on_the_present_queue_is_only_for_a_value_already_sent() {
        // Another owner's fence (a host queue's `Sent`): waited for until reached.
        assert_eq!(wait_rule(5, 4, None), WaitRule::Wait);
        assert_eq!(wait_rule(5, 5, None), WaitRule::Skip);
        assert_eq!(wait_rule(5, 9, None), WaitRule::Skip);
        assert_eq!(wait_rule(0, 0, None), WaitRule::Skip);
        // One of this queue's own: never for a value not signalled yet (the
        // queue would wait for itself), whatever the fence reads.
        assert_eq!(wait_rule(3, 1, Some(2)), WaitRule::Refuse);
        assert_eq!(wait_rule(3, 0, Some(0)), WaitRule::Refuse);
        assert_eq!(wait_rule(2, 1, Some(2)), WaitRule::Wait);
        assert_eq!(wait_rule(2, 2, Some(2)), WaitRule::Skip);
        assert_eq!(wait_rule(0, 0, Some(0)), WaitRule::Skip);
        // A removed device's fence is never waited on, nor taken as reached.
        assert_eq!(wait_rule(5, u64::MAX, None), WaitRule::Refuse);
        assert_eq!(wait_rule(0, u64::MAX, Some(0)), WaitRule::Refuse);
    }

    /// The `Signals` a probe counts with: a value whose signal failed is
    /// never one `wait_rule` lets through on the probe's own fence.
    #[test]
    fn a_probe_value_whose_signal_failed_is_refused_as_a_wait() {
        use windows::Win32::Foundation::E_FAIL;
        let sent = Signals::default();
        assert_eq!(sent.signal(|_| Ok(())).ok(), Some(1));
        assert!(sent.signal(|_| Err(E_FAIL.into())).is_err());
        assert_eq!(wait_rule(2, 1, Some(sent.sent())), WaitRule::Refuse);
        assert_eq!(wait_rule(1, 0, Some(sent.sent())), WaitRule::Wait);
    }

    #[test]
    fn drain_classification_treats_u64_max_as_device_removed_never_drained() {
        assert_eq!(classify_drain(true, 6, 7), DrainOutcome::TimedOut);
        assert_eq!(classify_drain(true, 0, 1), DrainOutcome::TimedOut);
        assert_eq!(classify_drain(true, 7, 7), DrainOutcome::Drained);
        assert_eq!(classify_drain(true, 9, 7), DrainOutcome::Drained);
        assert_eq!(classify_drain(true, u64::MAX, 7), DrainOutcome::DeviceRemoved);
        assert_eq!(classify_drain(false, 7, 7), DrainOutcome::TimedOut);
        assert_eq!(classify_drain(false, u64::MAX, 7), DrainOutcome::DeviceRemoved);
    }

    #[test]
    fn a_copy_list_is_used_again_only_once_its_run_has_finished() {
        fn sent(l: &mut (u32, u64)) -> &mut u64 {
            &mut l.1
        }
        let mut lists: Vec<(u32, u64)> = Vec::new();
        let mut made = 0;
        let mut take = |lists: &mut Vec<(u32, u64)>, done: u64| {
            free_or_new(lists, done, sent, || {
                made += 1;
                Some((made, 0))
            })
        };
        // The first present: a new list, sent with value 1.
        let a = take(&mut lists, 0).unwrap();
        settle(&mut lists, a, Tried::Sent(1), sent);
        // The card has not run it: the second present takes another.
        let b = take(&mut lists, 0).unwrap();
        assert_ne!(lists[b].0, 1);
        settle(&mut lists, b, Tried::Sent(2), sent);
        // The first has run: it is the one used again, the second is not.
        let c = take(&mut lists, 1).unwrap();
        assert_eq!(lists[c].0, 1);
        // One that could not be recorded is let go, not kept half made.
        settle(&mut lists, c, Tried::Unsent, sent);
        assert_eq!(lists.iter().map(|l| l.0).collect::<Vec<_>>(), [2]);
        // None to be had and none to be made: no present, no panic.
        assert_eq!(free_or_new(&mut lists, 0, sent, || None), None);
    }

    /// The two queues as the card may run them, for the order the module's
    /// comment states: each queue runs what it was sent in order, and a wait
    /// holds its queue until the value was signalled (by the other queue).
    mod model {
        use super::super::{On, Signals, wait_before};
        use std::collections::VecDeque;

        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(super) enum Fence {
            /// Frame generation's own (`crate::dlssfg`'s).
            Owner,
            Behind,
            After,
        }

        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(super) enum Texture {
            /// Frame generation's pictures of a frame.
            Pictures,
            Staging,
            Buffer,
        }

        #[derive(Clone, Copy, Debug)]
        pub(super) enum Op {
            Wait(Fence, u64),
            Signal(Fence, u64),
            /// A list that writes `frame` into the texture.
            Write(Texture, u32),
            /// A list that copies the first texture into the swap chain's
            /// buffer, which must then hold `frame`.
            Show(Texture, u32),
            /// The present of `frame`.
            Flip(u32),
        }

        #[derive(Default)]
        pub(super) struct Card {
            pub(super) queues: [VecDeque<Op>; 2],
            owner_sent: u64,
            owner_last: Option<On>,
            behind: Signals,
            after: Signals,
        }

        const GRAPHICS: usize = 0;
        const PRESENT: usize = 1;

        impl Card {
            /// A list of frame generation's, as `Presenting::run` sends it.
            fn owner_list(&mut self, on: On, op: Op) {
                let queue = if on == On::Graphics { GRAPHICS } else { PRESENT };
                if let Some(value) = wait_before(true, self.owner_last, on, self.owner_sent) {
                    self.queues[queue].push_back(Op::Wait(Fence::Owner, value));
                }
                self.queues[queue].push_back(op);
                self.owner_sent += 1;
                self.queues[queue].push_back(Op::Signal(Fence::Owner, self.owner_sent));
                self.owner_last = Some(on);
            }

            /// A frame with `shown` pictures of frame generation's (the
            /// generated ones and the title's own).
            pub(super) fn generated(&mut self, frame: u32, shown: u32) {
                self.owner_list(On::Graphics, Op::Write(Texture::Pictures, frame));
                for _ in 0..shown {
                    self.owner_list(On::Present, Op::Show(Texture::Pictures, frame));
                    self.queues[PRESENT].push_back(Op::Flip(frame));
                    let value = self.after.signal(|_| Ok(())).unwrap();
                    self.queues[PRESENT].push_back(Op::Signal(Fence::After, value));
                }
            }

            /// A frame the title's plain present shows, as `Host::present`
            /// sends it: `before_copy`, the list that draws the staging
            /// texture, `copy_to_back`, the present, `presented`.
            pub(super) fn plain(&mut self, frame: u32) {
                let after = self.after.sent();
                if after != 0 {
                    self.queues[GRAPHICS].push_back(Op::Wait(Fence::After, after));
                }
                self.queues[GRAPHICS].push_back(Op::Write(Texture::Staging, frame));
                let behind = self.behind.signal(|_| Ok(())).unwrap();
                self.queues[GRAPHICS].push_back(Op::Signal(Fence::Behind, behind));
                self.queues[PRESENT].push_back(Op::Wait(Fence::Behind, behind));
                self.queues[PRESENT].push_back(Op::Show(Texture::Staging, frame));
                self.queues[PRESENT].push_back(Op::Flip(frame));
                let value = self.after.signal(|_| Ok(())).unwrap();
                self.queues[PRESENT].push_back(Op::Signal(Fence::After, value));
            }

            /// Runs both queues to their ends, the queue `prefer` names first
            /// at each step it can go on (`prefer(step)`); the frames
            /// presented, in order. Panics where a queue could never go on,
            /// or a picture shown is not its frame's.
            pub(super) fn run(mut self, prefer: impl Fn(usize) -> usize) -> Vec<u32> {
                let mut fences = [0u64; 3];
                let mut textures = [0u32; 3];
                let mut flipped = Vec::new();
                let mut step = 0;
                loop {
                    let first = prefer(step) % 2;
                    let mut ran = false;
                    for queue in [first, 1 - first] {
                        let Some(&op) = self.queues[queue].front() else { continue };
                        match op {
                            Op::Wait(fence, value) if fences[fence as usize] < value => continue,
                            Op::Wait(..) => {}
                            Op::Signal(fence, value) => {
                                assert!(fences[fence as usize] < value, "a fence went back: {fence:?} to {value}");
                                fences[fence as usize] = value;
                            }
                            Op::Write(texture, frame) => textures[texture as usize] = frame,
                            Op::Show(from, frame) => {
                                assert_eq!(textures[from as usize], frame, "{from:?} was written again before it was shown");
                                textures[Texture::Buffer as usize] = frame;
                            }
                            Op::Flip(frame) => {
                                assert_eq!(textures[Texture::Buffer as usize], frame, "the buffer presented holds another frame");
                                flipped.push(frame);
                            }
                        }
                        self.queues[queue].pop_front();
                        ran = true;
                        break;
                    }
                    if !ran {
                        assert!(
                            self.queues.iter().all(VecDeque::is_empty),
                            "the queues wait for each other: {:?} and {:?}, fences {fences:?}",
                            self.queues[0].front(),
                            self.queues[1].front()
                        );
                        return flipped;
                    }
                    step += 1;
                }
            }
        }
    }

    /// Frames as a run of play sends them: generated ones (2x to 6x), the
    /// plain ones of a menu between them, frame generation switched off and
    /// on again. Whatever the card's order between the two queues: nothing
    /// waits for itself, every picture shown is its own frame's, and the
    /// frames come out in order, each as often as it was sent.
    #[test]
    fn the_two_queues_show_every_frame_once_in_order_whatever_the_cards_order() {
        // (generated pictures shown to a frame, or 0 for a plain present)
        let play: &[u32] = &[2, 2, 0, 0, 2, 3, 6, 0, 2, 0, 0, 0, 4, 4, 5, 0, 2, 2];
        let expected: Vec<u32> =
            play.iter().enumerate().flat_map(|(frame, &shown)| std::iter::repeat_n(frame as u32 + 1, shown.max(1) as usize)).collect();
        let orders: [(&str, Box<dyn Fn(usize) -> usize>); 5] = [
            ("the graphics queue first", Box::new(|_| 0)),
            ("the present queue first", Box::new(|_| 1)),
            ("in turn", Box::new(|step| step)),
            ("two and one", Box::new(|step| usize::from(step % 3 == 0))),
            ("by a fixed scramble", Box::new(|step| (step.wrapping_mul(2_654_435_761) >> 7) & 1)),
        ];
        for (name, prefer) in orders {
            let mut card = model::Card::default();
            for (frame, &shown) in play.iter().enumerate() {
                match shown {
                    0 => card.plain(frame as u32 + 1),
                    n => card.generated(frame as u32 + 1, n),
                }
            }
            assert_eq!(card.run(prefer), expected, "{name}");
        }
    }

    /// The model does find the fault the waits are there against: without
    /// the wait before the next frame's pictures, the graphics queue running
    /// first writes them while the present queue still has the last frame's
    /// to show.
    #[test]
    #[should_panic(expected = "was written again before it was shown")]
    fn without_its_waits_the_model_shows_a_picture_of_the_wrong_frame() {
        let mut card = model::Card::default();
        card.generated(1, 2);
        card.generated(2, 2);
        for queue in &mut card.queues {
            queue.retain(|op| !matches!(op, model::Op::Wait(model::Fence::Owner, _)));
        }
        card.run(|_| 0);
    }

    #[test]
    #[ignore = "needs a card: a D3D12 hardware adapter (two queues, fences and a copy between them); not run while the game runs"]
    fn d3d12_present_queue_direct_queue_fence_and_copy_on_hardware() {
        use windows::Win32::Foundation::WAIT_OBJECT_0;
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};

        // SAFETY: every queue, list and resource lives through the fenced
        // submissions. The target is an ordinary texture, so it can be read
        // back on the graphics queue after the present queue wrote it.
        unsafe {
            let mut made: Option<ID3D12Device> = None;
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut made).expect("D3D12 device");
            let device = made.expect("device");
            let format = DXGI_FORMAT_R8G8B8A8_UNORM;

            let pq = create_queue_objects(&device).expect("present queue");
            assert_eq!(pq.queue().GetDesc().Type, D3D12_COMMAND_LIST_TYPE_DIRECT);
            let graphics: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .expect("graphics queue");
            let gate: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("graphics gate");
            let end: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("readback fence");
            const SIDE: u32 = 64;
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(SIDE),
                Height: SIDE,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            let mut target: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_PRESENT,
                    None,
                    &mut target,
                )
                .expect("target");
            let target = target.expect("target texture");
            let staging = pq.staging(&device, &target).expect("staging texture");
            let rtv: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                    NumDescriptors: 1,
                    ..Default::default()
                })
                .expect("RTV heap");
            let rtv_at = rtv.GetCPUDescriptorHandleForHeapStart();
            device.CreateRenderTargetView(&staging, None, rtv_at);

            let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut total = 0;
            device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut footprint), None, None, Some(&mut total));
            let mut readback: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                        Width: total,
                        Height: 1,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut readback,
                )
                .expect("readback buffer");
            let readback = readback.expect("readback");
            let new_list = || {
                let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("allocator");
                let list: ID3D12GraphicsCommandList =
                    device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).expect("list");
                (allocator, list)
            };
            let (_paint_allocator, paint) = new_list();
            paint.ResourceBarrier(&[crate::host::transition(&staging, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
            paint.ClearRenderTargetView(rtv_at, &[1.0, 0.0, 1.0, 1.0], None);
            paint.ResourceBarrier(&[crate::host::transition(&staging, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_PRESENT)]);
            paint.Close().expect("close the paint list");
            let (_read_allocator, read) = new_list();
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&target),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&readback),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
            };
            read.ResourceBarrier(&[crate::host::transition(&target, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            read.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            read.ResourceBarrier(&[crate::host::transition(&target, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_PRESENT)]);
            read.Close().expect("close the readback list");

            graphics.Wait(&gate, 1).expect("hold the graphics queue before the paint");
            graphics.ExecuteCommandLists(&[Some(paint.cast().expect("paint list"))]);
            let turn = pq.present();
            let copied = turn.copy_to_back(&device, &graphics, &target, &staging);
            turn.presented();
            let graphics_waiting = pq.before_copy(&graphics);
            graphics.ExecuteCommandLists(&[Some(read.cast().expect("readback list"))]);
            let readback_sent = graphics.Signal(&end, 1);
            let blocked = (pq.behind.GetCompletedValue(), pq.after.GetCompletedValue(), end.GetCompletedValue());
            gate.Signal(1).expect("let the graphics queue go");
            assert!(copied, "the copy from the staging texture");
            assert!(graphics_waiting, "the graphics queue waits for the present");
            readback_sent.expect("signal behind the readback");
            assert_eq!(blocked, (0, 0, 0), "the copy and the readback wait for the paint");
            assert_eq!(pq.idle(), DrainOutcome::Drained);
            assert_eq!(pq.behind.GetCompletedValue(), 1);
            assert_eq!(pq.after.GetCompletedValue(), 1);
            let event = CreateEventW(None, false, false, None).expect("readback event");
            let waited = end.SetEventOnCompletion(1, event).map(|()| WaitForSingleObject(event, 10_000));
            let _ = CloseHandle(event);
            assert_eq!(waited.expect("readback completion event"), WAIT_OBJECT_0);
            assert_eq!(end.GetCompletedValue(), 1);
            device.GetDeviceRemovedReason().expect("the device is well");

            let mut at = std::ptr::null_mut();
            readback.Map(0, None, Some(&mut at)).expect("map the readback");
            let data = at.cast::<u8>().add(footprint.Offset as usize);
            for y in 0..SIDE as usize {
                let row = std::slice::from_raw_parts(data.add(y * footprint.Footprint.RowPitch as usize), SIDE as usize * 4);
                assert!(row.chunks_exact(4).all(|texel| texel == [255, 0, 255, 255]), "unexpected texels in row {y}");
            }
            readback.Unmap(0, None);
        }
    }

    /// Frame generation's lists on the two queues ([`Present::run`],
    /// [`wait_before`]): the picture shown is the one made before it, and
    /// the next one is made only after it was shown.
    #[test]
    #[ignore = "needs a card: a D3D12 hardware adapter (the order of one owner's lists on two queues); not run while the game runs"]
    fn d3d12_one_owners_lists_run_in_turn_on_two_queues_on_hardware() {
        use windows::Win32::Foundation::WAIT_OBJECT_0;
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};

        // SAFETY: as the test above.
        unsafe {
            let mut made: Option<ID3D12Device> = None;
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut made).expect("D3D12 device");
            let device = made.expect("device");
            let pq = create_queue_objects(&device).expect("present queue");
            let graphics: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .expect("graphics queue");
            let gate: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("graphics gate");
            let owner: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("the owner's fence");
            const SIDE: u32 = 64;
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(SIDE),
                Height: SIDE,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            };
            let texture = |flags| {
                let mut made: Option<ID3D12Resource> = None;
                device
                    .CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                        D3D12_HEAP_FLAG_NONE,
                        &D3D12_RESOURCE_DESC { Flags: flags, ..desc },
                        D3D12_RESOURCE_STATE_PRESENT,
                        None,
                        &mut made,
                    )
                    .expect("texture");
                made.expect("texture")
            };
            // The owner's picture, and the buffer it is shown in.
            let picture = texture(D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET);
            let buffer = texture(D3D12_RESOURCE_FLAG_NONE);
            let rtv: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                    NumDescriptors: 1,
                    ..Default::default()
                })
                .expect("RTV heap");
            let rtv_at = rtv.GetCPUDescriptorHandleForHeapStart();
            device.CreateRenderTargetView(&picture, None, rtv_at);
            let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut total = 0;
            device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut footprint), None, None, Some(&mut total));
            let mut readback: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                        Width: total,
                        Height: 1,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut readback,
                )
                .expect("readback buffer");
            let readback = readback.expect("readback");
            let mut allocators = Vec::new();
            let mut new_list = || {
                let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("allocator");
                let list: ID3D12GraphicsCommandList =
                    device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).expect("list");
                allocators.push(allocator);
                list
            };
            // The lists that make the picture: the first frame's magenta, the next frame's green.
            let paint = |list: &ID3D12GraphicsCommandList, colour: [f32; 4]| {
                list.ResourceBarrier(&[crate::host::transition(&picture, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
                list.ClearRenderTargetView(rtv_at, &colour, None);
                list.ResourceBarrier(&[crate::host::transition(&picture, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_PRESENT)]);
                list.Close().expect("close a paint list");
            };
            let (first, next) = (new_list(), new_list());
            paint(&first, [1.0, 0.0, 1.0, 1.0]);
            paint(&next, [0.0, 1.0, 0.0, 1.0]);
            // The list that shows it, and one that reads what was shown.
            let show = new_list();
            show.ResourceBarrier(&[
                crate::host::transition(&picture, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_COPY_SOURCE),
                crate::host::transition(&buffer, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_COPY_DEST),
            ]);
            show.CopyResource(&buffer, &picture);
            show.ResourceBarrier(&[
                crate::host::transition(&picture, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_PRESENT),
                crate::host::transition(&buffer, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PRESENT),
            ]);
            show.Close().expect("close the show list");
            let read = new_list();
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&buffer),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&readback),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
            };
            read.ResourceBarrier(&[crate::host::transition(&buffer, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            read.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            read.ResourceBarrier(&[crate::host::transition(&buffer, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_PRESENT)]);
            read.Close().expect("close the readback list");

            // As `crate::dlssfg` sends them, with the graphics queue held
            // back first so that the present queue could run ahead if no
            // wait kept it.
            let (mut sent, mut last) = (0u64, None);
            graphics.Wait(&gate, 1).expect("hold the graphics queue");
            assert_eq!(wait_before(true, last, On::Graphics, sent), None);
            graphics.ExecuteCommandLists(&[Some(first.cast().expect("first paint"))]);
            graphics.Signal(&owner, sent + 1).expect("signal behind the first paint");
            (sent, last) = (sent + 1, Some(On::Graphics));
            let turn = pq.present();
            let after = wait_before(true, last, On::Present, sent);
            assert_eq!(after, Some(1));
            assert!(matches!(turn.run(&show, &owner, after, sent + 1), Ran::Sent));
            turn.presented();
            (sent, last) = (sent + 1, Some(On::Present));
            let after = wait_before(true, last, On::Graphics, sent);
            assert_eq!(after, Some(2));
            // The read of what was shown goes between the wait and the next
            // paint: it must see the first frame's picture.
            graphics.Wait(&owner, after.unwrap()).expect("the graphics queue waits for the show");
            graphics.ExecuteCommandLists(&[Some(read.cast().expect("readback list"))]);
            graphics.ExecuteCommandLists(&[Some(next.cast().expect("next paint"))]);
            graphics.Signal(&owner, sent + 1).expect("signal behind the next paint");
            sent += 1;
            let held = owner.GetCompletedValue();
            gate.Signal(1).expect("let the graphics queue go");
            assert_eq!(held, 0, "nothing ran while the graphics queue was held");
            let event = CreateEventW(None, false, false, None).expect("event");
            let waited = owner.SetEventOnCompletion(sent, event).map(|()| WaitForSingleObject(event, 10_000));
            let _ = CloseHandle(event);
            assert_eq!(waited.expect("completion event"), WAIT_OBJECT_0);
            assert_eq!(owner.GetCompletedValue(), 3);
            assert_eq!(pq.idle(), DrainOutcome::Drained);
            device.GetDeviceRemovedReason().expect("the device is well");

            let mut at = std::ptr::null_mut();
            readback.Map(0, None, Some(&mut at)).expect("map the readback");
            let data = at.cast::<u8>().add(footprint.Offset as usize);
            for y in 0..SIDE as usize {
                let row = std::slice::from_raw_parts(data.add(y * footprint.Footprint.RowPitch as usize), SIDE as usize * 4);
                assert!(row.chunks_exact(4).all(|texel| texel == [255, 0, 255, 255]), "the picture shown in row {y} is not the first frame's");
            }
            readback.Unmap(0, None);
        }
    }

    /// Mud-Vision's probe on the present queue: held behind a wait for the
    /// graphics queue's value, timestamps in order, `probe_ran` once it ran;
    /// `wait_other` refuses a value of the queue's own fence not yet sent.
    #[test]
    #[ignore = "needs a card: a D3D12 hardware adapter (a probe on the present queue behind a graphics wait); not run while the game runs"]
    fn d3d12_the_probe_waits_for_the_graphics_value_and_stamps_in_order_on_hardware() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        // SAFETY: every object lives through the fenced work below.
        unsafe {
            let mut made: Option<ID3D12Device> = None;
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut made).expect("D3D12 device");
            let device = made.expect("device");
            let pq = create_queue_objects(&device).expect("present queue");
            assert!(pq.timestamp_frequency().is_some());
            assert!(pq.probe_ran(), "no probe sent: nothing to wait for");
            let gate: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("gate");
            let heap: ID3D12QueryHeap = {
                let mut h: Option<ID3D12QueryHeap> = None;
                device
                    .CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0 }, &mut h)
                    .expect("query heap");
                h.expect("heap")
            };
            // Refused: the queue's own fence at a value never signalled.
            assert!(pq.wait_other(&pq.after, 1).is_err());
            assert!(pq.probe(&device, (&gate, 1), &heap, 0, None));
            std::thread::sleep(std::time::Duration::from_millis(50));
            assert!(!pq.probe_ran(), "the probe ran before the value it waits for");
            gate.Signal(1).expect("let the probe go");
            assert_eq!(pq.idle(), DrainOutcome::Drained);
            assert!(pq.probe_ran());
            device.GetDeviceRemovedReason().expect("the device is well");
        }
    }

    #[test]
    #[ignore = "needs a card and a desktop: a swap chain made on the present queue, one plain present through the staging texture; not run while the game runs"]
    fn d3d12_a_swap_chain_on_the_present_queue_presents_through_the_staging_texture() {
        use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, LRESULT, WPARAM};
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
        use windows::Win32::Graphics::Dxgi::{
            CreateDXGIFactory1, DXGI_PRESENT, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
            IDXGIFactory4, IDXGISwapChain3,
        };
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, WINDOW_EX_STYLE, WNDCLASSW, WS_OVERLAPPEDWINDOW,
        };
        use windows::core::w;

        unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            // SAFETY: the default procedure for a window of ours.
            unsafe { DefWindowProcW(hwnd, msg, w, l) }
        }

        // SAFETY: plain creation of a factory, a device, a window and a swap chain, all let go at the end.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory1().expect("DXGI factory");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).expect("D3D12 device");
            let device = device.expect("device");
            let pq = create_queue_objects(&device).expect("present queue");
            let graphics: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .expect("graphics queue");

            let hinstance: HMODULE = GetModuleHandleW(None).expect("module handle");
            let class_name = w!("CmacPresentQueueTestWindow");
            let class = WNDCLASSW { lpfnWndProc: Some(wnd_proc), hInstance: hinstance.into(), lpszClassName: class_name, ..Default::default() };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_name,
                w!("cmac-present-queue-test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                256,
                256,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("test window");

            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: 256,
                Height: 256,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 3,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                ..Default::default()
            };
            let swap_chain: IDXGISwapChain3 = factory
                .CreateSwapChainForHwnd(pq.queue(), hwnd, &desc, None, None)
                .expect("a swap chain on the present queue")
                .cast()
                .expect("IDXGISwapChain3");
            let back: ID3D12Resource = swap_chain.GetBuffer(swap_chain.GetCurrentBackBufferIndex()).expect("back buffer");
            let staging = pq.staging(&device, &back).expect("staging texture");
            assert!(pq.before_copy(&graphics), "the first present waits for nothing");
            let turn = pq.present();
            assert!(turn.copy_to_back(&device, &graphics, &back, &staging), "the copy into the back buffer");
            let hr = swap_chain.Present(0, DXGI_PRESENT(0));
            assert!(hr.is_ok(), "Present: {hr:?}");
            turn.presented();
            assert_eq!(pq.idle(), DrainOutcome::Drained);
            let removed = device.GetDeviceRemovedReason();
            assert!(removed.is_ok(), "the device was removed by a present on the present queue: {removed:?}");
            drop(back);
            drop(swap_chain);
            let _ = DestroyWindow(hwnd);
        }
    }
}
