//! PresentX (spec: `docs/amd-engine/abi-queue.md` section 7). The present goes
//! onto the queue's timeline: its thread copies plane 0 (and, later, the
//! interface plane over it) into the swap chain made on the title's window and
//! presents with no vsync; pacing comes from the frame clock (`frame.rs`).
//! The title's thread only waits while more than one present is in the line.

use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::Interface;

use crate::object::This;
use crate::timeline::Timeline;
use crate::translate::{Kept, Recorder};

/// The common prefix of every plane: token, resource count, resources.
#[repr(C)]
pub(crate) struct Plane {
    token: u64,
    count: u32,
    resources: *const This,
}

const BUFFERS: u32 = 2;

/// A present's list and back buffer, kept until the card ran them.
struct Sent(#[allow(dead_code)] Kept, #[allow(dead_code)] ID3D12Resource);
// SAFETY: held, then dropped by the landing thread.
unsafe impl Send for Sent {}

struct Presenter {
    window: HWND,
    chain: IDXGISwapChain3,
    /// One render target view per back buffer (for the black frame).
    views: ID3D12DescriptorHeap,
    size: (u32, u32),
    format: DXGI_FORMAT,
}
// SAFETY: used under the lock by one timeline thread at a time.
unsafe impl Send for Presenter {}

static PRESENTER: Mutex<Option<Presenter>> = Mutex::new(None);

/// Called on the title's thread.
pub(crate) fn present(timeline: &Timeline, planes: u32, parameters: *const Plane) {
    let scene = (planes > 0 && !parameters.is_null())
        .then(|| {
            // SAFETY: the first plane's prefix is always there.
            let p = unsafe { &*parameters };
            // SAFETY: `count` resources at `resources`.
            (p.count > 0 && !p.resources.is_null()).then(|| unsafe { *p.resources } as usize)
        })
        .flatten();
    let submitted = Instant::now();
    timeline.present(Box::new(move |t| show(t, scene, submitted)));
}

/// On the timeline's thread, after everything the title sent before it.
fn show(timeline: &Timeline, scene: Option<usize>, _submitted: Instant) {
    let queue = timeline.queue();
    let picture = scene.and_then(crate::resource::host_texture);
    let size = picture.as_ref().map(|(_, w, h, _)| (*w, *h));
    let mut guard = PRESENTER.lock().unwrap_or_else(PoisonError::into_inner);
    if guard.is_none() {
        match Presenter::new(queue, size) {
            Ok(p) => *guard = Some(p),
            Err(e) => {
                tracing::warn!(%e, "no swap chain yet");
                return;
            }
        }
    }
    let Some(p) = guard.as_mut() else { return };
    if let Err(e) = p.show(timeline, picture) {
        tracing::warn!(%e, "a present failed");
    }
    crate::watch::frames::presented();
    crate::resource::host::presented();
    crate::copies::presented();
    crate::descriptor::host::presented();
    crate::pipeline::book::presented();
}

fn title_window() -> Option<HWND> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible};
    unsafe extern "system" fn visit(hwnd: windows_sys::Win32::Foundation::HWND, found: isize) -> i32 {
        let mut process = 0;
        // SAFETY: a window from the enumeration; `found` is ours.
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut process);
            if process == windows_sys::Win32::System::Threading::GetCurrentProcessId() && IsWindowVisible(hwnd) != 0 {
                *(found as *mut usize) = hwnd as usize;
                return 0;
            }
        }
        1
    }
    let mut found = 0usize;
    // SAFETY: the callback only writes `found`, which outlives the call.
    unsafe { EnumWindows(Some(visit), &raw mut found as isize) };
    (found != 0).then_some(HWND(found as *mut _))
}

fn client_size(window: HWND) -> (u32, u32) {
    let mut r = RECT::default();
    // SAFETY: a live window and an out rectangle.
    let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::GetClientRect(window, &mut r) };
    (((r.right - r.left).max(1)) as u32, ((r.bottom - r.top).max(1)) as u32)
}

/// The swap chain format for a picture format: 8-bit colour, 10-bit colour
/// or half floats; anything else shows as 8-bit.
fn swap_format(format: DXGI_FORMAT) -> DXGI_FORMAT {
    match format.0 {
        23..=25 => DXGI_FORMAT_R10G10B10A2_UNORM,
        9..=14 => DXGI_FORMAT_R16G16B16A16_FLOAT,
        87 | 90 | 91 => DXGI_FORMAT_B8G8R8A8_UNORM,
        _ => DXGI_FORMAT_R8G8B8A8_UNORM,
    }
}

impl Presenter {
    fn new(queue: &ID3D12CommandQueue, size: Option<(u32, u32)>) -> windows::core::Result<Self> {
        let window = title_window().ok_or_else(|| windows::core::Error::new(windows::core::HRESULT(-1), "the title has no window yet"))?;
        let size = size.unwrap_or_else(|| client_size(window));
        let format = DXGI_FORMAT_R8G8B8A8_UNORM;
        // SAFETY: plain creation.
        let factory: IDXGIFactory2 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))? };
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: size.0,
            Height: size.1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: BUFFERS,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            ..Default::default()
        };
        // SAFETY: the title's window, our queue.
        let chain = unsafe { factory.CreateSwapChainForHwnd(queue, window, &desc, None, None)? };
        // The title handles its own keys (Alt+Enter included).
        // SAFETY: as above.
        let _ = unsafe { factory.MakeWindowAssociation(window, DXGI_MWA_NO_ALT_ENTER) };
        let device = &crate::host::host().ok_or_else(|| windows::core::Error::new(windows::core::HRESULT(-1), "no host"))?.device;
        let heap = D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: BUFFERS, ..Default::default() };
        // SAFETY: plain creation.
        let views = unsafe { device.CreateDescriptorHeap(&heap)? };
        tracing::info!(width = size.0, height = size.1, "swap chain on the title's window");
        Ok(Self { window, chain: chain.cast()?, views, size, format })
    }

    fn show(&mut self, timeline: &Timeline, picture: Option<(ID3D12Resource, u32, u32, u32)>) -> windows::core::Result<()> {
        let queue = timeline.queue();
        let size = picture.as_ref().map_or_else(|| client_size(self.window), |(_, w, h, _)| (*w, *h));
        let format = picture.as_ref().map_or(self.format, |(t, ..)| {
            // SAFETY: a plain query.
            swap_format(unsafe { t.GetDesc() }.Format)
        });
        if size != self.size || format != self.format {
            timeline.idle();
            // SAFETY: nothing of ours holds the buffers.
            unsafe { self.chain.ResizeBuffers(BUFFERS, size.0, size.1, format, DXGI_SWAP_CHAIN_FLAG(0))? };
            (self.size, self.format) = (size, format);
        }
        // SAFETY: a plain query.
        let index = unsafe { self.chain.GetCurrentBackBufferIndex() };
        // SAFETY: our own buffer.
        let back: ID3D12Resource = unsafe { self.chain.GetBuffer(index)? };
        let r = Recorder::take(0)?;
        let list = &r.list;
        let barrier = |resource: &ID3D12Resource, before, after| D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                    // SAFETY: borrowed for the call; the barrier does not own it.
                    pResource: unsafe { std::mem::transmute_copy(resource) },
                    Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                    StateBefore: before,
                    StateAfter: after,
                }),
            },
        };
        // SAFETY: recording on our own open list.
        unsafe {
            match &picture {
                Some((texture, _, _, state)) => {
                    let state = D3D12_RESOURCE_STATES(*state as i32);
                    let mut first = vec![barrier(&back, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_COPY_DEST)];
                    if state != D3D12_RESOURCE_STATE_COPY_SOURCE {
                        first.push(barrier(texture, state, D3D12_RESOURCE_STATE_COPY_SOURCE));
                    }
                    list.ResourceBarrier(&first);
                    list.CopyResource(&back, texture);
                    let mut last = vec![barrier(&back, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PRESENT)];
                    if state != D3D12_RESOURCE_STATE_COPY_SOURCE {
                        last.push(barrier(texture, D3D12_RESOURCE_STATE_COPY_SOURCE, state));
                    }
                    list.ResourceBarrier(&last);
                }
                None => {
                    // Nothing to show yet: black.
                    list.ResourceBarrier(&[barrier(&back, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
                    if let Some(h) = crate::host::host() {
                        let step = h.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) as usize;
                        let mut rtv = self.views.GetCPUDescriptorHandleForHeapStart();
                        rtv.ptr += step * index as usize;
                        h.device.CreateRenderTargetView(&back, None, rtv);
                        list.ClearRenderTargetView(rtv, &[0.0, 0.0, 0.0, 1.0], None);
                    }
                    list.ResourceBarrier(&[barrier(&back, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_PRESENT)]);
                }
            }
            list.Close()?;
            queue.ExecuteCommandLists(&[Some(list.cast()?)]);
        }
        timeline.keep(Box::new(Sent(Kept(Some(r)), back)));
        // SAFETY: no vsync: the frame clock paces.
        unsafe { self.chain.Present(0, DXGI_PRESENT(0)) }.ok()
    }
}
