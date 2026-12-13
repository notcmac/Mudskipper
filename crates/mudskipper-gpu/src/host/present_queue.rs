//! The presents on a queue of their own (`MUD_PRESENT_QUEUE`; on by
//! default since 2026-12-12, `0` turns it off; `MUD_AB` can pick it once
//! the run has it; the latency review, 2026-12-12).
//!
//! Measured (run 8, play-1797047703, standing, the user's mode with frame
//! generation on, `MUD_AB=20` phases): the game's frames 20.7-25.9 ms on
//! average with it against 33.2-40.3 without (43 against 29-34 fps), p90 31-50
//! against 59-70 ms, and the input to the real frame handed over about 88
//! against 158 ms. Without frame generation it changes nothing per frame
//! ([`takes`] needs the pacer), and the swap chain on the queue of ours cost
//! nothing measurable (run 9, play-1797048003: 20.0-21.2 ms against 21.4-21.6
//! in runs 7a and 7b).
//!
//! Drive D (PresentMon, play-1797040901): our pacer handed the frames to the
//! swap chain evenly, 10-12 ms apart, but how long each was on screen swung
//! (2.7 then 17.5 ms; 13% under 4 ms): each present's copy into the swap
//! chain's buffer, and the present itself, went on the drawing queue behind
//! the next frame's lists already sent (our Present to the copy done: 13 ms,
//! 90% 19), so the flips came when the card got through those, not when the
//! pacer said.
//!
//! With the switch the swap chain (FFX's, or DXGI's) is made on a direct
//! queue of ours, of high priority (global real-time where Windows allows it):
//!
//! - the pacer's presents (`super::multi`, our in-between frames and the
//!   game's picture, from textures of ours): their list (the copy into the
//!   buffer, the overlay) runs on that queue ([`execute`]), after only what
//!   the picture needs (its copy's value on the host fence, [`AFTER`]; the
//!   in-between frames were made before the pacer shows them), so it is not
//!   behind the next frame;
//! - every other present (the title's frames without our frames, the
//!   menus): its list runs on that queue too ([`swap_chain_ours`]), after an
//!   empty list of ours sent on the drawing queue in line with what drew the
//!   picture (`Host::order_mark`): the same order as before. (With FFX's
//!   swap chain, removed 2026-12-12, these lists ran on the drawing queue and
//!   FFX wrote its swap chain's buffers on its own queue; a plain swap
//!   chain's buffers written on another queue than its own lose the device
//!   at the first present: the tests' `a_swap_chain_on_a_queue_of_its_own_*`.)
//!
//! In a `MUD_AB` phase without it, the pacer's presents go the other way too:
//! as before the switch, the swap chain alone on the queue of ours. It is
//! not used with FFX generating the frames itself (`MUD_FRAMEGEN_ASYNC=0`,
//! or `MUD_AB` naming it): FFX would then interpolate on this queue from
//! what the drawing queue writes. A line every 5 s: the presents, and the
//! time from the Present call to the card done with its copy, on this queue
//! and on the drawing queue.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::Interface;

use super::{Host, HostList};

/// On or off for the run, or `MUD_AB`'s bit.
fn bit() -> &'static Result<bool, u32> {
    static BIT: OnceLock<Result<bool, u32>> = OnceLock::new();
    BIT.get_or_init(|| match crate::ab::bit("MUD_PRESENT_QUEUE") {
        Some(bit) => Err(bit),
        None => Ok(wanted(std::env::var("MUD_PRESENT_QUEUE").ok().as_deref())),
    })
}

/// `MUD_PRESENT_QUEUE`'s value: on unless `0` or `off`. Pure.
fn wanted(value: Option<&str>) -> bool {
    !matches!(value.map(str::trim), Some("0" | "off"))
}

/// Whether the pacer's presents go on the queue of ours now.
fn on() -> bool {
    match bit() {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// The queue of ours, with its fence and the last value asked for.
struct Queue {
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    signalled: u64,
    /// Per list slot of the presenter (`Presenter::ahead`): the value its
    /// last run on this queue signals.
    slots: Vec<u64>,
}

// SAFETY: D3D12 objects are free-threaded; used under `QUEUE`'s lock.
unsafe impl Send for Queue {}

static QUEUE: Mutex<Option<Queue>> = Mutex::new(None);

fn queue() -> std::sync::MutexGuard<'static, Option<Queue>> {
    QUEUE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The queue the swap chain is made on: ours where the switch may be on
/// (and FFX does not generate the frames itself), else the drawing queue.
pub(super) fn for_swap_chain(host: &Host) -> ID3D12CommandQueue {
    if matches!(bit(), Ok(false)) {
        return host.queue.clone();
    }
    if crate::ab::bit("MUD_FRAMEGEN_ASYNC").is_some()
        || std::env::var("MUD_FRAMEGEN_ASYNC").is_ok_and(|v| matches!(v.trim(), "0" | "off"))
    {
        tracing::warn!(
            "MUD_PRESENT_QUEUE: not with FFX generating the frames itself (MUD_FRAMEGEN_ASYNC off or in MUD_AB): presents on the drawing queue"
        );
        return host.queue.clone();
    }
    let mut guard = queue();
    if let Some(q) = guard.as_ref() {
        return q.queue.clone();
    }
    let made = [D3D12_COMMAND_QUEUE_PRIORITY_GLOBAL_REALTIME, D3D12_COMMAND_QUEUE_PRIORITY_HIGH].into_iter().find_map(|priority| {
        let desc =
            D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, Priority: priority.0, ..Default::default() };
        // SAFETY: plain creations of objects of ours.
        unsafe {
            let queue = host.device.CreateCommandQueue::<ID3D12CommandQueue>(&desc).ok()?;
            let fence = host.device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE).ok()?;
            Some((queue, fence, priority))
        }
    });
    let Some((queue, fence, priority)) = made else {
        tracing::warn!("MUD_PRESENT_QUEUE: no queue of ours could be made: presents on the drawing queue");
        return host.queue.clone();
    };
    tracing::info!(
        realtime = priority == D3D12_COMMAND_QUEUE_PRIORITY_GLOBAL_REALTIME,
        ab = bit().is_err(),
        "MUD_PRESENT_QUEUE: the swap chain on a queue of ours (priority high, or global real-time where allowed); the pacer's presents run there, not behind the next frame"
    );
    *guard = Some(Queue { queue: queue.clone(), fence, signalled: 0, slots: Vec::new() });
    queue
}

/// Whether the swap chain is on the queue of ours.
fn made() -> bool {
    queue().is_some()
}

/// Whether the swap chain is on the queue of ours: then every present's list
/// (the copy into its buffer, the overlay) runs there ([`execute`]), the
/// pacer's and every other (its buffers written on another queue lost the
/// device at the first present, 2026-12-12).
pub(super) fn swap_chain_ours() -> bool {
    made()
}

/// [`execute`]'s slot for a list not of the presenter's slots (waited for
/// by its caller, [`wait`]).
pub(super) const NO_SLOT: usize = usize::MAX;

/// Waits until `fence` reaches `value` (a list run on the queue of ours).
pub(super) fn wait(fence: &ID3D12Fence, value: u64) {
    // SAFETY: our fence; a plain wait on an event of ours.
    unsafe {
        if fence.GetCompletedValue() >= value {
            return;
        }
        match CreateEventW(None, false, false, None) {
            Ok(event) => {
                if fence.SetEventOnCompletion(value, event).is_ok() {
                    WaitForSingleObject(event, INFINITE);
                }
                let _ = windows::Win32::Foundation::CloseHandle(event);
            }
            Err(_) => {
                while fence.GetCompletedValue() < value {
                    std::thread::sleep(Duration::from_micros(200));
                }
            }
        }
    }
}

thread_local! {
    /// The pacer's present being made needs the card to have reached this
    /// value of this fence first (the copy of the game's picture into a
    /// texture of ours); set by `super::multi` around its present.
    pub(super) static AFTER: Cell<Option<(usize, u64)>> = const { Cell::new(None) };
}

/// Whether presenter slot `slot`'s list has run on the queue of ours (or
/// never went there): it may be recorded again.
pub(super) fn slot_free(slot: usize) -> bool {
    let guard = queue();
    let Some(q) = guard.as_ref() else { return true };
    match q.slots.get(slot) {
        Some(&value) if value != 0 => {
            // SAFETY: our fence.
            unsafe { q.fence.GetCompletedValue() >= value }
        }
        _ => true,
    }
}

/// Whether the present being made (its list in a slot of its own) goes on
/// the queue of ours: there is one, it is on now, and it is the pacer's
/// present of a texture of ours; not while the card's costs are timed (their
/// read follows the drawing queue's flights).
pub(super) fn takes() -> bool {
    made() && on() && super::multi::pacing() && !super::costs::on()
}

/// Runs the closed `list` of presenter slot `slot` on the queue of ours,
/// after the card has reached what [`AFTER`] names; the fence and the value
/// it reaches once the list has run. `None`: not run (the caller sends it
/// the usual way).
pub(super) fn execute(host: &Host, list: &HostList, slot: usize) -> Option<(ID3D12Fence, u64)> {
    let mut guard = queue();
    let q = guard.as_mut()?;
    let sent: ID3D12CommandList = list.list.cast().ok()?;
    let after = AFTER.with(Cell::get);
    q.signalled += 1;
    let value = q.signalled;
    // SAFETY: our queue and fences; a closed list whose slot is free.
    unsafe {
        if let Some((_, needed)) = after.filter(|&(fence, _)| fence == host.fence.as_raw() as usize)
            && host.fence.GetCompletedValue() < needed
        {
            q.queue.Wait(&host.fence, needed).ok()?;
        }
        q.queue.ExecuteCommandLists(&[Some(sent)]);
        q.queue.Signal(&q.fence, value).ok()?;
    }
    if slot != NO_SLOT {
        if q.slots.len() <= slot {
            q.slots.resize(slot + 1, 0);
        }
        q.slots[slot] = value;
    }
    Some((q.fence.clone(), value))
}

/// Just before the swap chain's Present: a present whose list went on the
/// drawing queue (`copied`: the host fence's value once it has run; 0: it
/// was waited for) is waited for by the queue of ours, so it shows after
/// it, as before. Then the time from now to the card done with the copy is
/// noted for the line (`ours`: the list ran on the queue of ours).
pub(super) fn before_present(host: &Host, copied: u64, ours: Option<&(ID3D12Fence, u64)>) {
    let guard = queue();
    let Some(q) = guard.as_ref() else { return };
    if ours.is_none() && copied != 0 {
        // SAFETY: our queue, the host's fence.
        unsafe {
            if host.fence.GetCompletedValue() < copied {
                let _ = q.queue.Wait(&host.fence, copied);
            }
        }
    }
    let timed = match ours {
        Some((fence, value)) => Some((fence.clone(), *value, true)),
        None => (copied != 0).then(|| (host.fence.clone(), copied, false)),
    };
    drop(guard);
    if let Some((fence, value, ours)) = timed {
        timer().lock().unwrap_or_else(PoisonError::into_inner).send(Timed(fence, value, ours, Instant::now())).ok();
    }
}

/// Waits (at most `most`) until what was sent to the queue of ours has run:
/// before the swap chain's buffers are made again.
pub(super) fn idle(most: Duration) {
    let (fence, value) = {
        let guard = queue();
        let Some(q) = guard.as_ref() else { return };
        (q.fence.clone(), q.signalled)
    };
    let until = Instant::now() + most;
    // SAFETY: our fence.
    while unsafe { fence.GetCompletedValue() } < value && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The present-to-copy-done times' thread: entries of (fence, value, on our
/// queue, when the Present was called).
struct Timed(ID3D12Fence, u64, bool, Instant);

// SAFETY: D3D12 fences are free-threaded.
unsafe impl Send for Timed {}

fn timer() -> &'static Mutex<Sender<Timed>> {
    static TIMER: OnceLock<Mutex<Sender<Timed>>> = OnceLock::new();
    TIMER.get_or_init(|| {
        let (send, receive) = channel::<Timed>();
        let spawned = std::thread::Builder::new().name("mudskipper present timer".into()).spawn(move || time(&receive));
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "MUD_PRESENT_QUEUE: no thread to time the presents' copies");
        }
        Mutex::new(send)
    })
}

/// Since the last line, per queue (ours, the drawing queue): presents timed,
/// the sum and the most of their times (us).
static TIMES: [[AtomicU64; 3]; 2] = [const { [const { AtomicU64::new(0) }; 3] }; 2];

fn time(receive: &Receiver<Timed>) {
    // SAFETY: a plain unnamed auto-reset event of this thread's.
    let Ok(event) = (unsafe { CreateEventW(None, false, false, None) }) else { return };
    let mut said = Instant::now();
    let mut durations: [Vec<f32>; 2] = [Vec::new(), Vec::new()];
    while let Ok(Timed(fence, value, ours, at)) = receive.recv() {
        // SAFETY: a live fence and our event.
        unsafe {
            if fence.GetCompletedValue() < value && fence.SetEventOnCompletion(value, event).is_ok() {
                WaitForSingleObject(event, INFINITE);
            }
        }
        let us = at.elapsed().as_micros() as u64;
        let k = usize::from(!ours);
        TIMES[k][0].fetch_add(1, Relaxed);
        TIMES[k][1].fetch_add(us, Relaxed);
        TIMES[k][2].fetch_max(us, Relaxed);
        durations[k].push(us as f32 / 1000.0);
        if said.elapsed() >= Duration::from_secs(5) {
            say(&mut durations, on());
            said = Instant::now();
        }
    }
}

/// The line every 5 s.
fn say(durations: &mut [Vec<f32>; 2], on_now: bool) {
    let part = |k: usize, d: &mut Vec<f32>| {
        let n = TIMES[k][0].swap(0, Relaxed);
        let sum = TIMES[k][1].swap(0, Relaxed);
        let most = TIMES[k][2].swap(0, Relaxed);
        d.sort_by(f32::total_cmp);
        let at = |q: f32| d.get(((d.len().max(1) - 1) as f32 * q) as usize).copied().unwrap_or(0.0);
        let text = format!(
            "{n} presents, {:.2} ms on average, median {:.2}, 90% {:.2}, most {:.2}",
            sum as f64 / 1000.0 / n.max(1) as f64,
            at(0.5),
            at(0.9),
            most as f64 / 1000.0
        );
        d.clear();
        text
    };
    let [ours, drawing] = durations;
    tracing::info!(
        "MUD_PRESENT_QUEUE ({}), the last 5 s, from the Present call to the card done with its copy: on the queue of ours {}; on the drawing queue {}",
        if on_now { "on" } else { "off this phase" },
        part(0, ours),
        part(1, drawing),
    );
}

#[cfg(test)]
mod tests {
    #[test]
    fn on_unless_zero_or_off() {
        assert!(super::wanted(None));
        assert!(super::wanted(Some("1")));
        assert!(super::wanted(Some("")));
        assert!(!super::wanted(Some("0")));
        assert!(!super::wanted(Some(" off ")));
    }

    /// A plain flip-model swap chain made on a queue of its own, as the
    /// presenter makes it, on a device and a hidden window of the test's own:
    /// with its buffers written on that queue (as every present does since
    /// 2026-12-12, [`super::swap_chain_ours`]) a few presents go and the
    /// device stays. `written_elsewhere`: written on another queue that the
    /// swap chain's waits for on the card (as the presents not the pacer's
    /// were, which lost the device at the first present without FFX's swap
    /// chain); whether the device stayed.
    fn presents_on_a_queue_of_its_own(written_elsewhere: bool) -> Option<bool> {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        use windows::Win32::Graphics::Dxgi::*;
        use windows::Win32::UI::WindowsAndMessaging::*;
        use windows::core::{Interface, w};
        // SAFETY: plain creations of objects of the test's own; the lists are
        // waited for before their objects go.
        unsafe {
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).ok()?;
            let device = device?;
            let factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
            let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("mudskipper present test"), WS_OVERLAPPEDWINDOW, 0, 0, 256, 256, None, None, None, None).ok()?;
            let direct = D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() };
            let ours: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Priority: D3D12_COMMAND_QUEUE_PRIORITY_HIGH.0, ..direct }).ok()?;
            let drawing: ID3D12CommandQueue = device.CreateCommandQueue(&direct).ok()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: 256,
                Height: 256,
                Format: DXGI_FORMAT_R10G10B10A2_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 3,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                ..Default::default()
            };
            let swap: IDXGISwapChain3 = factory.CreateSwapChainForHwnd(&ours, hwnd, &desc, None, None).ok()?.cast().ok()?;
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).ok()?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).ok()?;
            list.Close().ok()?;
            let heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() })
                .ok()?;
            let mut value = 0u64;
            for k in 0..6 {
                let back: ID3D12Resource = swap.GetBuffer(swap.GetCurrentBackBufferIndex()).ok()?;
                allocator.Reset().ok()?;
                list.Reset(&allocator, None).ok()?;
                let view = heap.GetCPUDescriptorHandleForHeapStart();
                device.CreateRenderTargetView(&back, None, view);
                list.ResourceBarrier(&[crate::host::transition(&back, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
                list.ClearRenderTargetView(view, &[k as f32 / 6.0, 0.2, 0.4, 1.0], None);
                list.ResourceBarrier(&[crate::host::transition(&back, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_PRESENT)]);
                list.Close().ok()?;
                let sent: ID3D12CommandList = list.cast().ok()?;
                value += 1;
                if written_elsewhere {
                    drawing.ExecuteCommandLists(&[Some(sent)]);
                    drawing.Signal(&fence, value).ok()?;
                    ours.Wait(&fence, value).ok()?;
                } else {
                    ours.ExecuteCommandLists(&[Some(sent)]);
                    ours.Signal(&fence, value).ok()?;
                }
                let shown = swap.Present(0, DXGI_PRESENT(0));
                value += 1;
                ours.Signal(&fence, value).ok()?;
                super::wait(&fence, value);
                if let Err(e) = device.GetDeviceRemovedReason() {
                    eprintln!("frame {k}: Present {shown:?}, device removed: {e}");
                    let _ = DestroyWindow(hwnd);
                    return Some(false);
                }
            }
            let _ = DestroyWindow(hwnd);
            Some(device.GetDeviceRemovedReason().is_ok())
        }
    }

    #[test]
    fn a_swap_chain_on_a_queue_of_its_own_presents_with_its_buffers_written_there() {
        match presents_on_a_queue_of_its_own(false) {
            Some(stayed) => assert!(stayed, "the device was lost presenting"),
            None => eprintln!("no device or window for the test here; not checked"),
        }
    }

    /// What the presents not the pacer's did before 2026-12-12 with a plain
    /// swap chain: the device is lost at the first present with "a resource
    /// to which it does not have the required access privileges", as in the
    /// game (seen 2026-12-12 on the AMD card). Run by hand and alone
    /// (`present_queue::tests::a_swap_chain_on_a_queue_of_its_own_with --
    /// --ignored`): the device it loses is the adapter's one device, which
    /// the other tests share.
    #[test]
    #[ignore]
    fn a_swap_chain_on_a_queue_of_its_own_with_its_buffers_written_elsewhere() {
        eprintln!("device stayed: {:?}", presents_on_a_queue_of_its_own(true));
    }
}
