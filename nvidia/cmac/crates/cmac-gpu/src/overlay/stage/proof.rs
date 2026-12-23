//! A staged picture drawn for a test: the same programs, buffers and lists as at a present, over
//! a picture given in place of the game's, on a device of its own, and read back. With it the
//! menus' tests look at what the card draws (the glass, the shadow, the glide) and not only at
//! what was painted. Nothing in the engine calls it.
//!
//! The device is Windows' software one (WARP), so that a test never takes the card from a game
//! that runs. There is one for the whole process, used by one test at a time: with several at work
//! at once the software device itself failed (an access violation in `d3d10warp.dll`, 2026-12-22).

use std::sync::{LazyLock, Mutex};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};

use super::{Card, Kept, Part, Programs, Sheet, Shown, Staged, Surface, Values, draw, present, transition};

/// What one test has drawn; the device it is drawn with is everyone's.
pub struct Proof {
    shown: Shown,
    values: Values,
}

struct Machine {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    views: ID3D12DescriptorHeap,
    programs: Programs,
    fence: ID3D12Fence,
    event: HANDLE,
    sent: u64,
}
// SAFETY: D3D12 objects are free-threaded and an event can be waited for by any thread; what
// changes is reached through the lock alone.
unsafe impl Send for Machine {}

/// None where the machine has no Direct3D 12 at all.
static MACHINE: LazyLock<Mutex<Option<Machine>>> = LazyLock::new(|| Mutex::new(Machine::new()));

struct On<'a> {
    device: &'a ID3D12Device,
    views: &'a ID3D12DescriptorHeap,
    programs: &'a Programs,
}

fn buffer(device: &ID3D12Device, kind: D3D12_HEAP_TYPE, size: u64) -> Option<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(256),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let state = if kind == D3D12_HEAP_TYPE_UPLOAD { D3D12_RESOURCE_STATE_GENERIC_READ } else { D3D12_RESOURCE_STATE_COPY_DEST };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a plain committed buffer; the out pointer is ours.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made) }.ok()?;
    made
}

impl Card for On<'_> {
    fn device(&self) -> &ID3D12Device {
        self.device
    }

    fn view(&self, back: &ID3D12Resource) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        // SAFETY: our one-slot heap and a live texture.
        unsafe {
            let at = self.views.GetCPUDescriptorHandleForHeapStart();
            self.device.CreateRenderTargetView(back, None, at);
            at
        }
    }

    fn upload(&self, size: u64) -> Option<(ID3D12Resource, *mut u8)> {
        let made = buffer(self.device, D3D12_HEAP_TYPE_UPLOAD, size)?;
        let mut data = std::ptr::null_mut();
        // SAFETY: a live upload buffer, mapped whole.
        unsafe { made.Map(0, None, Some(&mut data)) }.ok()?;
        Some((made, data.cast()))
    }

    fn programs(&self) -> Option<&Programs> {
        Some(self.programs)
    }
}

const FORMAT: DXGI_FORMAT = DXGI_FORMAT_R8G8B8A8_UNORM;

/// Frame times (ms) for the lines a test draws, the newest last.
pub fn feed(times: &[f32]) {
    let now = std::time::Instant::now();
    times.iter().for_each(|ms| crate::overlay::stats::newest::push(*ms, now));
}

impl Machine {
    fn new() -> Option<Self> {
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain creation; the out pointers are ours.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
            let software: IDXGIAdapter = factory.EnumWarpAdapter().ok()?;
            D3D12CreateDevice(&software, D3D_FEATURE_LEVEL_12_0, &mut device).ok()?;
            let device = device?;
            let queue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).ok()?;
            let views = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() })
                .ok()?;
            let programs = Programs::make(&device).ok()?;
            let fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
            let event = CreateEventW(None, false, false, None).ok()?;
            Some(Self { device, queue, views, programs, fence, event, sent: 0 })
        }
    }
}

impl Proof {
    /// None where the machine has no Direct3D 12 at all.
    pub fn new() -> Option<Self> {
        let machine = MACHINE.lock().unwrap_or_else(|e| e.into_inner());
        machine.as_ref().map(|_| Self { shown: Shown::default(), values: Values::default() })
    }

    /// Whether the blur's programs were made too.
    pub fn blurs(&self) -> bool {
        MACHINE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|m| m.programs.frost.is_some())
    }

    /// One present for an output of `size` whose picture is `behind`: the output after, or none
    /// if `owner` says that it is done. `squeeze` as the window's shape asks for (1 for not).
    pub fn present(&mut self, size: (u32, u32), behind: &[[u8; 4]], squeeze: (f32, f32), owner: &dyn Staged) -> Option<Vec<[u8; 4]>> {
        let mut shown = std::mem::take(&mut self.shown);
        let out = run(size, behind, squeeze, |on, to| present(on, to, &mut shown, owner));
        self.shown = shown;
        out
    }

    /// `parts` drawn over `behind`, their pieces from `picture`, their plots from `values`.
    /// (`values`: the times, and how far the newest has moved in from the right edge.)
    pub fn parts(&mut self, size: (u32, u32), behind: &[[u8; 4]], parts: &[Part], picture: ((u32, u32), &[[u8; 4]]), values: (&[f32], f32)) -> Option<Vec<[u8; 4]>> {
        let mut store = std::mem::take(&mut self.values);
        let mut held = Sheet::default();
        let out = run(size, behind, (1.0, 1.0), |on, to| {
            held.take(on, picture.0, picture.1, None);
            let copy = held.current.clone()?;
            let numbers = store.take(on, values.0)?;
            let line = (&numbers.resource, values.0.len() as u32, values.1);
            draw(on, on.programs, to, parts, [Some((&copy.resource, picture.0.0 * 4)), None, None], Some(line), None).then(|| vec![copy as Kept, numbers as Kept])
        });
        self.values = store;
        out
    }
}

/// One list recorded, run and waited for: the output after.
fn run(
    (width, height): (u32, u32),
    behind: &[[u8; 4]],
    squeeze: (f32, f32),
    record: impl FnOnce(&On, &Surface) -> Option<Vec<Kept>>,
) -> Option<Vec<[u8; 4]>> {
    assert_eq!(behind.len(), (width * height) as usize);
    let mut machine = MACHINE.lock().unwrap_or_else(|e| e.into_inner());
    let m = machine.as_mut()?;
    let on = On { device: &m.device, views: &m.views, programs: &m.programs };
    let pitch = (width * 4).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT);
    let bytes = u64::from(pitch) * u64::from(height);
    let (from, data) = on.upload(bytes)?;
    for (y, row) in behind.chunks_exact(width as usize).enumerate() {
        // SAFETY: inside the buffer, `pitch` bytes a row.
        unsafe { std::ptr::copy_nonoverlapping(row.as_ptr().cast::<u8>(), data.add(y * pitch as usize), row.len() * 4) };
    }
    let back_to = buffer(&m.device, D3D12_HEAP_TYPE_READBACK, bytes)?;
    let print = |resource: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: a borrowed pointer the location never releases.
        pResource: unsafe { std::mem::transmute_copy(resource) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: FORMAT, Width: width, Height: height, Depth: 1, RowPitch: pitch },
            },
        },
    };
    // SAFETY: one list on our own queue, waited for before anything it reads goes; every
    // resource in the state its barriers name.
    unsafe {
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(width),
            Height: height,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: FORMAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let mut back: Option<ID3D12Resource> = None;
        m.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back).ok()?;
        let back = back?;
        let allocator: ID3D12CommandAllocator = m.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).ok()?;
        let list: ID3D12GraphicsCommandList = m.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).ok()?;
        let target = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&back),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        list.CopyTextureRegion(&target, 0, 0, 0, &print(&from), None);
        let kept = record(
            &on,
            &Surface { list: &list, back: &back, format: FORMAT, size: (width, height), squeeze, pq: false, paper_white: 200.0 },
        );
        list.ResourceBarrier(&[transition(&back, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        list.CopyTextureRegion(&print(&back_to), 0, 0, 0, &target, None);
        list.Close().ok()?;
        m.queue.ExecuteCommandLists(&[Some(windows::core::Interface::cast(&list).ok()?)]);
        m.sent += 1;
        m.queue.Signal(&m.fence, m.sent).ok()?;
        if m.fence.GetCompletedValue() < m.sent {
            m.fence.SetEventOnCompletion(m.sent, m.event).ok()?;
            WaitForSingleObject(m.event, INFINITE);
        }
        kept?;
        let mut data = std::ptr::null_mut();
        back_to.Map(0, None, Some(&mut data)).ok()?;
        let mut out = Vec::with_capacity((width * height) as usize);
        for y in 0..height as usize {
            let row = data.cast::<u8>().add(y * pitch as usize).cast::<[u8; 4]>();
            out.extend_from_slice(std::slice::from_raw_parts(row, width as usize));
        }
        back_to.Unmap(0, None);
        Some(out)
    }
}
