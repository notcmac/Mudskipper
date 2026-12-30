use std::ptr::{from_ref, null};
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
    DXGI_FORMAT_R16G16B16A16_TYPELESS, DXGI_FORMAT_R32_UINT, DXGI_SAMPLE_DESC,
};
use windows::core::{IUnknown, Interface, PCSTR};

use super::{
    ACCESS_COPY_DEST, ACCESS_COPY_SOURCE, ACCESS_DEPTH_STENCIL_WRITE, ACCESS_NO_ACCESS,
    ACCESS_RENDER_TARGET, ACCESS_SHADER_RESOURCE, ACCESS_UNORDERED_ACCESS, GROUP_TEXTURE, Group,
    LAYOUT_COPY_DEST, LAYOUT_COPY_SOURCE, LAYOUT_DEPTH_STENCIL_READ, LAYOUT_DEPTH_STENCIL_WRITE,
    LAYOUT_RENDER_TARGET, LAYOUT_SHADER_RESOURCE, LAYOUT_UNDEFINED, LAYOUT_UNORDERED_ACCESS,
    SYNC_ALL_SHADING, SYNC_COMPUTE_SHADING, SYNC_COPY, SYNC_DEPTH_STENCIL, SYNC_NONE,
    SYNC_RENDER_TARGET, TextureRecord, WHOLE, title_groups, title_transition,
};
use crate::copyback::{self, buffers};
use crate::host::{Host, HostList, host, transition, wait_test_support};
use crate::object::{S_OK, This};
use crate::resource::{self, HostTexture};

struct TitleTexture(IUnknown, Arc<HostTexture>);

impl TitleTexture {
    fn new(
        format: DXGI_FORMAT,
        flags: D3D12_RESOURCE_FLAGS,
        mips: u16,
        initial: D3D12_RESOURCE_STATES,
    ) -> Self {
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            CreationNodeMask: 1,
            VisibleNodeMask: 1,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 64,
            Height: 4,
            DepthOrArraySize: 1,
            MipLevels: mips,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: flags,
            ..Default::default()
        };
        let mut raw = null();
        assert_eq!(
            resource::create_committed(
                null(),
                from_ref(&heap).cast(),
                0,
                from_ref(&desc).cast(),
                initial.0 as u32,
                null(),
                &resource::PAGEABLE_IIDS[0],
                &mut raw
            ),
            S_OK
        );
        assert!(!raw.is_null());
        // The returned guest interface owns one reference and has the IUnknown release slot.
        let owner = unsafe { IUnknown::from_raw(raw.cast_mut().cast()) };
        Self(owner, resource::host_copy(raw).expect("host texture"))
    }

    fn guest(&self) -> This {
        self.0.as_raw().cast()
    }
    fn key(&self) -> usize {
        Arc::as_ptr(&self.1) as usize
    }

    fn copy_from(&self, list: &HostList, src: &Self) {
        list.uses(
            src.guest(),
            &src.1,
            D3D12_RESOURCE_STATE_COPY_SOURCE.0 as u32,
        );
        list.uses(
            self.guest(),
            &self.1,
            D3D12_RESOURCE_STATE_COPY_DEST.0 as u32,
        );
        // Both textures have identical descriptions and outlive the synchronous submission.
        unsafe { list.list.CopyResource(&self.1.texture, &src.1.texture) };
    }
}

fn mip_one_barrier(list: &HostList, texture: This, from_undefined: bool) {
    let mut sync = [SYNC_NONE, SYNC_COPY];
    let mut access = [ACCESS_NO_ACCESS, ACCESS_COPY_DEST];
    let mut layout = [LAYOUT_UNDEFINED, LAYOUT_COPY_DEST];
    if !from_undefined {
        sync.reverse();
        access.reverse();
        layout.reverse();
    }
    title_barrier(
        list,
        TextureRecord {
            sync,
            access,
            layout,
            resource: texture as usize,
            sub: [1, 0, 0, 0, 0, 0],
            flags: 0,
            _pad: 0,
        },
    );
}

fn title_barrier(list: &HostList, entry: TextureRecord) {
    title_barriers(list, &[entry]);
}

fn title_barriers(list: &HostList, entries: &[TextureRecord]) {
    let group = Group {
        kind: GROUP_TEXTURE,
        count: entries.len() as u32,
        records: entries.as_ptr().cast(),
    };
    title_groups(list, 1, from_ref(&group).cast(), super::held::Hold::No);
}

// Host::execute drains its info queue before returning; observe messages as emitted.
unsafe extern "system" fn message(
    _: D3D12_MESSAGE_CATEGORY,
    severity: D3D12_MESSAGE_SEVERITY,
    id: D3D12_MESSAGE_ID,
    description: PCSTR,
    context: *mut std::ffi::c_void,
) {
    if severity.0 <= D3D12_MESSAGE_SEVERITY_ERROR.0 || id == D3D12_MESSAGE_ID_INVALID_BARRIER_ACCESS
    {
        // Each registration passes its own static AtomicI32, valid even during teardown.
        let error = unsafe { &*context.cast::<AtomicI32>() };
        if error.compare_exchange(-1, id.0, Relaxed, Relaxed).is_ok() && !description.is_null() {
            use std::io::Write;
            // The info queue supplies a NUL-terminated description for this callback.
            let text = unsafe { std::ffi::CStr::from_ptr(description.as_ptr().cast()) };
            let _ = writeln!(
                std::io::stderr().lock(),
                "D3D12 ID {}: {}",
                id.0,
                text.to_string_lossy()
            );
        }
    }
}
struct Callback(ID3D12InfoQueue1, u32, &'static AtomicI32);
impl Callback {
    fn listen(host: &Host, error: &'static AtomicI32) -> Option<Self> {
        let queue = host.device.cast::<ID3D12InfoQueue1>().ok()?;
        error.store(-1, Relaxed);
        let mut cookie = 0;
        unsafe {
            queue.RegisterMessageCallback(
                Some(message),
                D3D12_MESSAGE_CALLBACK_FLAG_NONE,
                from_ref(error).cast_mut().cast(),
                &mut cookie,
            )
        }
        .unwrap();
        Some(Self(queue, cookie, error))
    }

    fn assert_clean(&self) {
        assert_eq!(self.2.load(Relaxed), -1, "D3D12 validation message ID");
    }
}
impl Drop for Callback {
    fn drop(&mut self) {
        let _ = unsafe { self.0.UnregisterMessageCallback(self.1) };
    }
}

#[test]
#[ignore = "requires a hardware D3D12 adapter with enhanced barriers; run in isolation with GPU timing off"]
fn generated_copyback_scopes_on_hardware() {
    let host = host().expect("D3D12 host with enhanced barriers");
    eprintln!("D3D12 adapter: {}", wait_test_support::adapter_name(host));
    static ERROR: AtomicI32 = AtomicI32::new(-1);
    let callback = Callback::listen(host, &ERROR);
    assert!(
        !cmac_core::switch::on("CMAC_D3D12_DEBUG") || callback.is_some(),
        "install Windows Graphics Tools for debug validation"
    );

    let [plain, mixed] = std::array::from_fn(|_| {
        TitleTexture::new(
            DXGI_FORMAT_R8G8B8A8_UNORM,
            D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            2,
            D3D12_RESOURCE_STATE_COMMON,
        )
    });
    let bytes = buffers::texture_buffer(plain.guest() as usize, buffers::Case::ReadMap).unwrap();
    buffers::texture_buffer(mixed.guest() as usize, buffers::Case::ReadMap).unwrap();

    let mut read = host.new_list().unwrap();
    read.mark_title();
    plain.copy_from(&read, &mixed); // mixed is read without a barrier in this list.
    let target = D3D12_RESOURCE_STATE_RENDER_TARGET.0 as u32;
    title_transition(&read, plain.guest() as usize, u32::MAX, 0, target);
    read.uses(plain.guest(), &plain.1, target);
    let rtv = host.rtv(0, Some(&plain.1.texture), None);
    unsafe {
        read.list
            .ClearRenderTargetView(rtv, &[1.0, 0.0, 0.0, 1.0], None)
    };
    title_transition(&read, plain.guest() as usize, u32::MAX, target, 0);
    read.close();

    let mut discard = host.new_list().unwrap();
    discard.mark_title();
    mip_one_barrier(&discard, mixed.guest(), true);
    mixed.copy_from(&discard, &plain);
    // Mip zero also needs a bracket, but only the second bracket has NONE sides.
    title_transition(&discard, mixed.guest() as usize, 0, 0, target);
    mip_one_barrier(&discard, mixed.guest(), false);
    discard.close();

    let runs = [&read, &discard];
    let fence = || wait_test_support::queue_state(host, crate::queues::GRAPHICS).signalled;
    let before = fence();
    host.execute(&runs);
    assert_eq!(
        fence() - before,
        1,
        "scope cuts must not add fences (CMAC_GPU_TIMING=0)"
    );
    // The readback is mapped and the submission has completed. Only plain's defined mip zero is checked.
    assert_eq!(
        unsafe { (bytes as *const [u8; 4]).read() },
        [255, 0, 0, 255],
        "production copyback did not land"
    );

    // Re-record the producer after the writer has finished, with its real submitted layouts.
    let mut moved = Vec::new();
    let mut behind = copyback::behind(host, &runs, crate::host::finished() + 1, &mut moved)
        .expect("generated texture copyback");
    behind.sources.sort_unstable();
    let mut expected = [(plain.key(), false, false), (mixed.key(), true, true)];
    expected.sort_unstable();
    assert_eq!(behind.sources, expected);
    assert_eq!(moved, [mixed.key()]);

    // Submit the inspected list separately and balance the producer's readback bookkeeping.
    let done: ID3D12Fence = unsafe { host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    host.run_own(&behind.list.cast().unwrap(), &done, 1)
        .unwrap();
    unsafe { done.SetEventOnCompletion(1, Default::default()) }.unwrap(); // null event waits synchronously
    discard.land_readbacks_for_test();
    unsafe { host.device.GetDeviceRemovedReason() }.unwrap();
    if let Some(callback) = callback {
        callback.assert_clean();
    }
}

/// The title copies a box of a picture to another corner than the first of a footprint in its
/// buffer, and a whole picture into a footprint larger than it: both land where D3D12 says, and
/// what lies beside them in the title's buffer stays (`crate::resource::Landing`, 2026-12-28).
#[test]
#[ignore = "requires a hardware D3D12 adapter with enhanced barriers; run in isolation"]
fn a_part_of_a_picture_lands_and_nothing_beside_it_on_hardware() {
    let host = host().expect("D3D12 host with enhanced barriers");
    eprintln!("D3D12 adapter: {}", wait_test_support::adapter_name(host));
    static ERROR: AtomicI32 = AtomicI32::new(-1);
    let callback = Callback::listen(host, &ERROR);
    eprintln!("D3D12's own checks: {}", callback.is_some());
    // 64 by 4 texels: 0x22 all over, 0x66 in the box.
    let target = D3D12_RESOURCE_STATE_RENDER_TARGET;
    let picture = TitleTexture::new(DXGI_FORMAT_R8G8B8A8_UNORM, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, 1, target);
    let boxed = [9u32, 1, 0, 12, 3, 1];

    const SIZE: usize = 4096;
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_READBACK,
        CreationNodeMask: 1,
        VisibleNodeMask: 1,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: SIZE as u64,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut raw = null();
    let made = resource::create_committed(
        null(),
        from_ref(&heap).cast(),
        0,
        from_ref(&desc).cast(),
        D3D12_RESOURCE_STATE_COPY_DEST.0 as u32,
        null(),
        &resource::PAGEABLE_IIDS[0],
        &mut raw,
    );
    assert_eq!(made, S_OK);
    // As in `TitleTexture::new`.
    let _owner = unsafe { IUnknown::from_raw(raw.cast_mut().cast()) };
    let (bytes, size) = resource::buffer_bytes(raw).expect("the title's buffer");
    assert_eq!(size as usize, SIZE);

    // The box, the corner, the footprint's size and pitch (one no host copy could have), and the size copied.
    for (region, corner, [width, height, pitch], [w, h]) in [
        (Some(boxed), [5u32, 2, 0], [20u32, 4, 96], [3usize, 2usize]),
        (None, [0; 3], [80, 6, 320], [64, 4]),
        (None, [16, 2, 0], [80, 6, 336], [64, 4]),
    ] {
        // Buffers of ours are used again: what the first round left must not come up in the next.
        for round in 0..3 {
            unsafe { bytes.write_bytes(0xEE, SIZE) };
            let mut list = host.new_list().unwrap();
            list.mark_title();
            list.uses(picture.guest(), &picture.1, target.0 as u32);
            let rtv = host.rtv(0, Some(&picture.1.texture), None);
            let rect = windows::Win32::Foundation::RECT { left: 9, top: 1, right: 12, bottom: 3 };
            unsafe {
                list.list.ClearRenderTargetView(rtv, &[f32::from(0x22u8) / 255.0; 4], None);
                list.list.ClearRenderTargetView(rtv, &[f32::from(0x66u8) / 255.0; 4], Some(&[rect]));
            }
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(None),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 512,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                            Width: width,
                            Height: height,
                            Depth: 1,
                            RowPitch: pitch,
                        },
                    },
                },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(None),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            crate::list::read_back_for_test(&list, (raw, &to), corner, (picture.guest(), &from), region).expect("the read back");
            list.close();
            host.execute(&[&list]);
            let title = unsafe { std::slice::from_raw_parts(bytes, SIZE) };
            let mut expected = vec![0xEEu8; SIZE];
            for y in 0..h {
                for x in 0..w {
                    let inside = region.is_some() || ((9..12).contains(&x) && (1..3).contains(&y));
                    let at = 512 + (y + corner[1] as usize) * pitch as usize + (x + corner[0] as usize) * 4;
                    expected[at..at + 4].fill(if inside { 0x66 } else { 0x22 });
                }
            }
            let wrong = title.iter().zip(&expected).filter(|(a, b)| a != b).count();
            assert_eq!(wrong, 0, "{region:?} to {corner:?}, round {round}: bytes that differ");
        }
    }
    unsafe { host.device.GetDeviceRemovedReason() }.unwrap();
    if let Some(callback) = callback {
        callback.assert_clean();
    }
}

fn read_twin_texel(host: &Host, depth: &TitleTexture) -> u32 {
    let (_, twin) = resource::host_side(depth.guest()).expect("host depth texture");
    let twin = twin.expect("D32 colour twin");
    let texture = &twin.colour.texture;
    let (rest, source) = (
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        D3D12_RESOURCE_STATE_COPY_SOURCE,
    );
    let mut texel = [0u8; 4];
    let probe = host.new_list().unwrap();
    // Only the native twin is named in this separate submission. Return it to its resting state.
    unsafe {
        probe
            .list
            .ResourceBarrier(&[transition(texture, rest, source)])
    };
    let (buffer, _) = crate::capture::read_back(&host.device, &probe.list, texture)
        .expect("copy twin to readback");
    unsafe {
        probe
            .list
            .ResourceBarrier(&[transition(texture, source, rest)])
    };
    probe.defer_read_back(buffer, texel.as_mut_ptr(), [4, 1, 4]);
    probe.close();
    host.execute(&[&probe]);
    u32::from_le_bytes(texel)
}

#[test]
#[ignore = "requires hardware D3D12 enhanced barriers and CMAC_D3D12_DEBUG=1; run in isolation"]
fn terminal_depth_uav_twin_copy_on_hardware() {
    const CLEAR: f32 = 0.25;
    let host = host().expect("D3D12 host with enhanced barriers");
    eprintln!("D3D12 adapter: {}", wait_test_support::adapter_name(host));
    static ERROR: AtomicI32 = AtomicI32::new(-1);
    let callback = Callback::listen(host, &ERROR)
        .expect("enable CMAC_D3D12_DEBUG=1 with Windows Graphics Tools installed");
    for (extra_flag, after, inbound) in [
        (
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            LAYOUT_UNORDERED_ACCESS,
            true,
        ),
        (D3D12_RESOURCE_FLAG_NONE, LAYOUT_DEPTH_STENCIL_READ, false),
    ] {
        eprintln!("Terminal depth barrier: guest layout {after}, inbound twin copy {inbound}");
        let depth = TitleTexture::new(
            DXGI_FORMAT_D32_FLOAT,
            D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL | extra_flag,
            1,
            D3D12_RESOURCE_STATE_DEPTH_WRITE,
        );
        let mut list = host.new_list().unwrap();
        list.mark_title();
        list.uses(
            depth.guest(),
            &depth.1,
            D3D12_RESOURCE_STATE_DEPTH_WRITE.0 as u32,
        );
        let view = D3D12_DEPTH_STENCIL_VIEW_DESC {
            Format: DXGI_FORMAT_D32_FLOAT,
            ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        let dsv = host.dsv(&depth.1.texture, Some(&view));
        unsafe {
            list.list
                .ClearDepthStencilView(dsv, D3D12_CLEAR_FLAG_DEPTH, CLEAR, 0, None)
        };

        // (2026-12-22: a twin no view was made of is not copied, `crate::twingate`.)
        if let Some((_, Some(twin))) = resource::host_side(depth.guest()) {
            twin.ask_colour();
        }
        // The inbound counter advances inside record_twin_copy, not at submission or readback.
        let copies = || resource::TWINS[3].load(Relaxed);
        let before = copies();
        title_barrier(
            &list,
            TextureRecord {
                sync: [SYNC_DEPTH_STENCIL, SYNC_NONE],
                access: [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_NO_ACCESS],
                layout: [LAYOUT_DEPTH_STENCIL_WRITE, after],
                resource: depth.guest() as usize,
                sub: WHOLE,
                flags: 0,
                _pad: 0,
            },
        );
        assert_eq!(
            copies(),
            before + u64::from(inbound),
            "inbound copies recorded by the final title barrier (layout {after})"
        );
        callback.assert_clean();
        list.close();
        host.execute(&[&list]);
        callback.assert_clean();
        if inbound {
            assert_eq!(
                read_twin_texel(host, &depth),
                CLEAR.to_bits(),
                "depth bits in the native twin"
            );
            callback.assert_clean();
        }
    }
}

/// A pool of parts of `POOL_PART` bytes that show the same pages.
static POOL_PART: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static POOL_AT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn parts_share(from: usize, to: usize, out: &mut Vec<(usize, [usize; 2])>) -> bool {
    let (base, part) = (POOL_AT.load(Relaxed), POOL_PART.load(Relaxed));
    out.extend(
        (from..to)
            .step_by(64 << 10)
            .map(|at| (at, [1, (at - base) % part])),
    );
    true
}

impl TitleTexture {
    /// The title's objects of `descs` at `addresses` of its alias pool, in
    /// no layout: all made before the first has a host copy, as the title
    /// does.
    fn in_pool<const N: usize>(members: [(usize, &D3D12_RESOURCE_DESC1); N]) -> [Self; N] {
        members
            .map(|(address, desc)| Self::made_in_pool(address, desc))
            .map(|owner| {
                let copy = resource::host_copy(owner.as_raw().cast()).expect("host texture");
                Self(owner, copy)
            })
    }

    /// The title's object of `desc` at `address` of its alias pool, with no
    /// host copy.
    fn made_in_pool(address: usize, desc: &D3D12_RESOURCE_DESC1) -> IUnknown {
        let mut raw = null();
        let device = std::ptr::without_provenance::<u8>(8); // Only compared with null.
        let made = resource::create_at_address(
            device.cast(),
            address as u64,
            from_ref(desc).cast(),
            LAYOUT_UNDEFINED,
            null(),
            &resource::PAGEABLE_IIDS[0],
            &mut raw,
        );
        assert_eq!(made, S_OK);
        // As in `new`.
        unsafe { IUnknown::from_raw(raw.cast_mut().cast()) }
    }

    fn entry(&self, from: (u32, u32, u32), to: (u32, u32, u32), flags: u32) -> TextureRecord {
        TextureRecord {
            sync: [from.0, to.0],
            access: [from.1, to.1],
            layout: [from.2, to.2],
            resource: self.guest() as usize,
            sub: WHOLE,
            flags,
            _pad: 0,
        }
    }
}

/// The title places its pool at `base`, of `parts` parts.
fn place_pool(base: usize, parts: usize) {
    let (kind, flags, protect) = crate::regions::POOL;
    let len = parts * POOL_PART.load(Relaxed);
    crate::regions::reserved(base, len, kind, flags, protect, false);
}

/// 2026-12-30, Beer RR. Two textures are written, read and put back to UNDEFINED by the title, as it does with one
/// whose pages it takes for another, and a later list of the layer's reads the one its guides met in no layout before.
fn a_surface_given_up_by_the_title(keeps: bool) {
    use crate::rrraw::guides::surfaces;
    let host = host().expect("D3D12 host with enhanced barriers");
    static ERROR: AtomicI32 = AtomicI32::new(-1);
    let callback = Callback::listen(host, &ERROR);
    let [late, other] = std::array::from_fn(|_| {
        TitleTexture::new(DXGI_FORMAT_R32_UINT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, 1, D3D12_RESOURCE_STATE_COMMON)
    });
    assert!(!late.1.note_read_late(), "said once");
    assert!(late.1.note_read_late());
    let none = (SYNC_NONE, ACCESS_NO_ACCESS, LAYOUT_UNDEFINED);
    let written = (SYNC_COMPUTE_SHADING, ACCESS_UNORDERED_ACCESS, LAYOUT_UNORDERED_ACCESS);
    let read = (SYNC_COMPUTE_SHADING, ACCESS_SHADER_RESOURCE, LAYOUT_SHADER_RESOURCE);
    let entry = |list: &HostList, texture: &TitleTexture, from: (u32, u32, u32), to: (u32, u32, u32)| {
        title_barrier(list, TextureRecord {
            sync: [from.0, to.0],
            access: [from.1, to.1],
            layout: [from.2, to.2],
            resource: texture.guest() as usize,
            sub: WHOLE,
            flags: 0,
            _pad: 0,
        });
    };
    for frame in 1..=2 {
        // (The last entry on a list of its own: one that ends a texture's use in a submission may be followed by none.)
        for entries in [&[(none, written), (written, read), (read, none)][..], &[(none, none)]] {
            let mut title = host.new_list().unwrap();
            title.mark_title();
            for texture in [&late, &other] {
                entries.iter().for_each(|&(from, to)| entry(&title, texture, from, to));
            }
            title.close();
            host.execute(&[&title]);
        }
        assert_eq!(other.1.layout_of(0), Some(LAYOUT_UNDEFINED), "any other texture is passed as the title says");
        let left = late.1.layout_of(0).unwrap();
        assert_eq!(super::holds(left, ACCESS_SHADER_RESOURCE), keeps, "layout {left} in frame {frame}");
        assert_eq!(left == LAYOUT_UNDEFINED, !keeps);
        assert_eq!(surfaces::counts().put_back, frame, "counted with the switch and without");
        if keeps {
            let layer = host.new_list().unwrap();
            let [enter, leave] = super::around(&late.1.texture, WHOLE, left, ACCESS_COPY_SOURCE);
            super::record_textures7(layer.list.list7(), &[enter]);
            super::record_textures7(layer.list.list7(), &[leave]);
            layer.mark_work();
            layer.close();
            host.execute(&[&layer]);
        }
    }
    if let Some(callback) = &callback {
        callback.assert_clean();
    }
    unsafe { host.device.GetDeviceRemovedReason() }.unwrap();
}

#[test]
fn a_surface_read_late_stays_in_its_layout_with_the_switch() {
    let _alone = crate::WARP_ALONE.lock().unwrap_or_else(|e| e.into_inner());
    crate::host::alone_in_process::alone(
        module_path!(),
        "a_surface_read_late_stays_in_its_layout_with_the_switch",
        &[("CMAC_RR_RAW_KEEP_LAYOUT", "1")],
        || a_surface_given_up_by_the_title(true),
    );
}

#[test]
fn a_surface_read_late_is_only_counted_without_the_switch() {
    let _alone = crate::WARP_ALONE.lock().unwrap_or_else(|e| e.into_inner());
    crate::host::alone_in_process::alone(
        module_path!(),
        "a_surface_read_late_is_only_counted_without_the_switch",
        &[("CMAC_RR_RAW_KEEP_LAYOUT", "0")],
        || a_surface_given_up_by_the_title(false),
    );
}

/// The title's members of a pool that shares memory, through the calls the
/// title makes: one is filled, another of the same pages is discarded into
/// a layout shaders read, part of it is written, and the rest must be zero.
/// With no discard it holds the first one's texels, which shows the two do
/// share memory here.
#[test]
#[ignore = "requires hardware D3D12 enhanced barriers and CMAC_D3D12_DEBUG=1; run in isolation"]
fn a_pooled_texture_discarded_for_shaders_reads_zero_on_hardware() {
    // Read once, at the first host copy in a pool. (Run in isolation.)
    unsafe { std::env::set_var("CMAC_ALIAS_SHARE", "1") };
    let host = host().expect("D3D12 host with enhanced barriers");
    eprintln!("D3D12 adapter: {}", wait_test_support::adapter_name(host));
    static ERROR: AtomicI32 = AtomicI32::new(-1);
    let callback = Callback::listen(host, &ERROR)
        .expect("enable CMAC_D3D12_DEBUG=1 with Windows Graphics Tools installed");
    const HALF: usize = 64 << 20;
    // Never given back: the title's memory outlives its resources.
    let room = std::alloc::Layout::from_size_align(2 * HALF, 64 << 10).unwrap();
    let base = unsafe { std::alloc::alloc_zeroed(room) } as usize;
    assert_ne!(base, 0);
    POOL_AT.store(base, Relaxed);
    POOL_PART.store(HALF, Relaxed);
    crate::regions::mapped_pages_from(parts_share);

    const NOTHING: (u32, u32, u32) = (SYNC_NONE, ACCESS_NO_ACCESS, LAYOUT_UNDEFINED);
    const TARGET: (u32, u32, u32) = (
        SYNC_RENDER_TARGET,
        ACCESS_RENDER_TARGET,
        LAYOUT_RENDER_TARGET,
    );
    const UNORDERED: (u32, u32, u32) = (
        SYNC_COMPUTE_SHADING,
        ACCESS_UNORDERED_ACCESS,
        LAYOUT_UNORDERED_ACCESS,
    );
    const READ: (u32, u32, u32) = (
        SYNC_ALL_SHADING,
        ACCESS_SHADER_RESOURCE,
        LAYOUT_SHADER_RESOURCE,
    );
    const COPY_TO: (u32, u32, u32) = (SYNC_COPY, ACCESS_COPY_DEST, LAYOUT_COPY_DEST);
    const COPY_FROM: (u32, u32, u32) = (SYNC_COPY, ACCESS_COPY_SOURCE, LAYOUT_COPY_SOURCE);
    let (rt, ua) = (
        D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    );
    let (typed, typeless) = (
        DXGI_FORMAT_R16G16B16A16_FLOAT,
        DXGI_FORMAT_R16G16B16A16_TYPELESS,
    );
    // 8 bytes a texel: 16 MiB flat, past one copy of zeros; 16 MiB deep.
    let shaped = |deep: bool, format, flags| D3D12_RESOURCE_DESC1 {
        Dimension: if deep {
            D3D12_RESOURCE_DIMENSION_TEXTURE3D
        } else {
            D3D12_RESOURCE_DIMENSION_TEXTURE2D
        },
        Width: if deep { 256 } else { 2048 },
        Height: if deep { 256 } else { 1024 },
        DepthOrArraySize: if deep { 32 } else { 1 },
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: flags,
        ..Default::default()
    };
    let filler = D3D12_RESOURCE_DESC1 {
        Height: 3072,
        ..shaped(false, typed, rt | ua)
    };
    const DISCARD: u32 = 1;
    const WRITTEN: usize = 512;
    for (what, desc, to, flags, zero) in [
        ("no discard", shaped(false, typed, ua), UNORDERED, 0, false),
        (
            "target, unordered",
            shaped(false, typed, rt | ua),
            UNORDERED,
            DISCARD,
            true,
        ),
        (
            "target, read",
            shaped(false, typed, rt | ua),
            READ,
            DISCARD,
            true,
        ),
        (
            "unordered only",
            shaped(false, typed, ua),
            UNORDERED,
            DISCARD,
            true,
        ),
        (
            "volume, unordered only",
            shaped(true, typed, ua),
            UNORDERED,
            DISCARD,
            true,
        ),
        (
            "typeless, unordered only",
            shaped(false, typeless, ua),
            UNORDERED,
            DISCARD,
            true,
        ),
    ] {
        // The title's pool is placed anew, and its members made, before one is used.
        place_pool(base, 2);
        let [first, second] = TitleTexture::in_pool([(base, &filler), (base + HALF, &desc)]);
        assert!(
            first.1.pooled() && second.1.pooled(),
            "placed in the pool's heap"
        );

        let mut list = host.new_list().unwrap();
        list.mark_title();
        title_barrier(&list, first.entry(NOTHING, TARGET, DISCARD));
        let rtv = host.rtv(0, Some(&first.1.texture), None);
        unsafe { list.list.ClearRenderTargetView(rtv, &[0.75; 4], None) };
        // One is let go and the other taken into use in one call, with no
        // wait for the first's draws but its own.
        title_barriers(
            &list,
            &[
                first.entry(TARGET, NOTHING, 0),
                second.entry(NOTHING, to, flags),
            ],
        );
        callback.assert_clean();
        // What the title writes then stands: a run of texels of the first's.
        title_barriers(&list, &[second.entry(to, COPY_TO, 0)]);
        let written = [0x3Cu8; WRITTEN];
        let (source, bytes) = list.upload(host, WRITTEN as u64).unwrap();
        unsafe { bytes.copy_from(written.as_ptr(), WRITTEN) };
        let at = D3D12_TEXTURE_COPY_LOCATION {
            pResource: unsafe { std::mem::transmute_copy(&second.1.texture) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: unsafe { std::mem::transmute_copy(&source) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: desc.Format,
                        Width: (WRITTEN / 8) as u32,
                        Height: 1,
                        Depth: 1,
                        RowPitch: WRITTEN as u32,
                    },
                },
            },
        };
        // Both are borrowed, and outlive the synchronous submission.
        unsafe { list.list.CopyTextureRegion(&at, 0, 0, 0, &from, None) };
        title_barrier(&list, second.entry(COPY_TO, COPY_FROM, 0));
        let (buffer, placed) =
            crate::capture::read_back(&host.device, &list.list, &second.1.texture).unwrap();
        let shape = placed.Footprint;
        let rows = (shape.Height * shape.Depth) as usize;
        let (row, pitch) = (shape.Width as usize * 8, shape.RowPitch as usize);
        let mut texels = vec![0xAAu8; row * rows];
        list.defer_read_back(buffer, texels.as_mut_ptr(), [row, rows, pitch]);
        list.close();
        host.execute(&[&list]);
        callback.assert_clean();
        assert_eq!(texels[..WRITTEN], written, "{what}: what the title wrote");
        let stale = texels[WRITTEN..].iter().filter(|&&b| b != 0).count();
        eprintln!("{what}: {stale} of {} bytes not zero", texels.len());
        if zero {
            assert_eq!(stale, 0, "{what}: bytes that hold another member's texels");
        } else {
            assert_ne!(stale, 0, "{what}: the two members do not share memory");
        }
    }
}

/// The title places its pool again while view slots still show members of
/// the one before: a slot whose view has ended lets go of its resource, one
/// whose view is live goes on showing it, and the old heap goes with the
/// last of them. Slots that show anything else are left as they are.
#[test]
#[ignore = "requires hardware D3D12 enhanced barriers and CMAC_D3D12_DEBUG=1; run in isolation"]
fn a_replaced_pool_goes_once_no_live_view_shows_it_on_hardware() {
    use crate::{descriptor, hostmem};
    // Read once, at the first host copy in a pool. (Run in isolation.)
    unsafe { std::env::set_var("CMAC_ALIAS_SHARE", "1") };
    let host = host().expect("D3D12 host with enhanced barriers");
    const HALF: usize = 64 << 20;
    // Never given back: the title's memory outlives its resources.
    let room = std::alloc::Layout::from_size_align(2 * HALF, 64 << 10).unwrap();
    let base = unsafe { std::alloc::alloc_zeroed(room) } as usize;
    assert_ne!(base, 0);
    POOL_AT.store(base, Relaxed);
    POOL_PART.store(HALF, Relaxed);
    crate::regions::mapped_pages_from(parts_share);
    let member = D3D12_RESOURCE_DESC1 {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 256,
        Height: 256,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ..Default::default()
    };
    // Two members with pages of their own, in either placement.
    let members = [(base, &member), (base + (16 << 20), &member)];

    // The title's description is followed by words of its own (zeros here).
    let desc = [descriptor::HeapDesc::views(8); 2];
    let mut views = null();
    let made = descriptor::create_heap(
        null(),
        desc.as_ptr(),
        &resource::PAGEABLE_IIDS[0],
        &mut views,
    );
    assert_eq!(made, S_OK);
    // As in `TitleTexture::new`.
    let _views = unsafe { IUnknown::from_raw(views.cast_mut().cast()) };
    let views = descriptor::heap(views);
    let slots = views.host().expect("a host view heap");
    // Listened to from here: the layer reports the size of the host's view
    // heap, past what D3D12 promises and taken by the driver.
    static ERROR: AtomicI32 = AtomicI32::new(-1);
    let callback = Callback::listen(host, &ERROR)
        .expect("enable CMAC_D3D12_DEBUG=1 with Windows Graphics Tools installed");
    let show = |slot: u32, texture: &TitleTexture| {
        descriptor::create_srv(null(), texture.guest(), null(), views.handle(slot).unwrap());
        assert_eq!(
            slots.kept_by(slot).as_ref(),
            Some(&texture.1.texture),
            "slot {slot}"
        );
    };
    const ENDED: u32 = 1;
    const LIVE: u32 = 2;
    const ALONE: u32 = 3;
    const NEXT: u32 = 4;

    place_pool(base, 2);
    let [ended, live] = TitleTexture::in_pool(members);
    let alone = TitleTexture::new(
        DXGI_FORMAT_R16G16B16A16_FLOAT,
        D3D12_RESOURCE_FLAG_NONE,
        1,
        D3D12_RESOURCE_STATE_COMMON,
    );
    show(ENDED, &ended);
    show(LIVE, &live);
    show(ALONE, &alone);
    let at = crate::poolheap::heap_of(&live.1.texture).expect("placed in the pool's heap");
    assert_eq!(crate::poolheap::heap_of(&ended.1.texture), Some(at));
    assert_eq!(crate::poolheap::heap_of(&alone.1.texture), None);
    // The memory report's figure for the pool's heaps: one counts until the
    // host destroys it.
    let shared = || {
        let held = hostmem::now().largest(hostmem::Place::Card);
        let pool = |p: &&(hostmem::Pool, u64)| matches!(p.0, hostmem::Pool::AliasPool);
        held.iter().find(pool).map_or(0, |p| p.1)
    };
    let one = shared();
    assert_ne!(one, 0);

    // The live one has texels to be found after the pool is placed again.
    const NOTHING: (u32, u32, u32) = (SYNC_NONE, ACCESS_NO_ACCESS, LAYOUT_UNDEFINED);
    const TARGET: (u32, u32, u32) = (
        SYNC_RENDER_TARGET,
        ACCESS_RENDER_TARGET,
        LAYOUT_RENDER_TARGET,
    );
    const COPY_FROM: (u32, u32, u32) = (SYNC_COPY, ACCESS_COPY_SOURCE, LAYOUT_COPY_SOURCE);
    let mut list = host.new_list().unwrap();
    list.mark_title();
    title_barrier(&list, live.entry(NOTHING, TARGET, 1));
    let rtv = host.rtv(0, Some(&live.1.texture), None);
    unsafe { list.list.ClearRenderTargetView(rtv, &[1.0; 4], None) };
    title_barrier(&list, live.entry(TARGET, COPY_FROM, 0));
    list.close();
    host.execute(&[&list]);
    drop(list);
    callback.assert_clean();

    drop(ended);
    place_pool(base, 2);
    let [next, _other] = TitleTexture::in_pool(members);
    show(NEXT, &next);
    assert_ne!(crate::poolheap::heap_of(&next.1.texture), Some(at));
    assert_eq!(shared(), 2 * one);

    // A submission looks at the slots.
    let mut list = host.new_list().unwrap();
    list.mark_title();
    let (buffer, placed) =
        crate::capture::read_back(&host.device, &list.list, &live.1.texture).unwrap();
    let shape = placed.Footprint;
    let (row, rows) = (shape.Width as usize * 8, shape.Height as usize);
    let mut texels = vec![0u16; row / 2 * rows];
    list.defer_read_back(
        buffer,
        texels.as_mut_ptr().cast(),
        [row, rows, shape.RowPitch as usize],
    );
    list.close();
    host.execute(&[&list]);
    drop(list);
    callback.assert_clean();
    let white = 0x3C00;
    assert!(
        texels.iter().all(|&t| t == white),
        "the live member's texels"
    );
    assert_eq!(slots.kept_by(ENDED), None);
    let still = |slot: u32, texture: &TitleTexture| {
        assert_eq!(
            slots.kept_by(slot).as_ref(),
            Some(&texture.1.texture),
            "slot {slot}"
        );
    };
    still(LIVE, &live);
    still(ALONE, &alone);
    still(NEXT, &next);

    // The next look changes nothing while the live one is there.
    let later = crate::host::now_ms() + 10_000;
    host.let_replaced_pools_go_at(later);
    still(LIVE, &live);
    assert_eq!(shared(), 2 * one);

    // The title releases it: its view ends, and the heap goes.
    let texture = live.1.texture.clone();
    drop(live);
    host.let_replaced_pools_go_at(later + 10_000);
    assert_eq!(slots.kept_by(LIVE), None);
    // 2026-12-22: not at once. A target the title releases is also held by the thread
    // that ends the slots still showing it: it looks every two seconds, and only then are
    // the texture and with it the heap free. This test asked at once and had failed
    // since; no heap stayed. So: wait until nothing but the reference above holds the
    // texture, for a few seconds at most.
    let began = std::time::Instant::now();
    while crate::host::references(&texture) > 1 {
        assert!(began.elapsed().as_secs() < 10, "something holds the released member for good");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    eprintln!("the released member was let go of after {} ms", began.elapsed().as_millis());
    assert_eq!(shared(), 2 * one, "held by the reference of this test alone");
    drop(texture);
    host.let_replaced_pools_go_at(later + 20_000);
    assert_eq!(shared(), one);
    still(ALONE, &alone);
    still(NEXT, &next);
    assert!(next.1.pooled());
    callback.assert_clean();
}

// 2026-12-22, at the merge of test build 3. The barriers of a copy on the card (`super::card_copy_before`,
// `super::card_copy_after`: the list's padded copies of a host copy, on by default with the rain fix, and Beer RR's
// copies) had run on no card. The three tests below run them there. Nothing of the above is changed.

/// A committed buffer in memory of `kind`, made with `flags` in `state`, or D3D12's refusal.
fn committed_buffer(
    host: &Host,
    kind: D3D12_HEAP_TYPE,
    flags: D3D12_RESOURCE_FLAGS,
    state: D3D12_RESOURCE_STATES,
    size: u64,
) -> windows::core::Result<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a buffer.
    unsafe { host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut buffer) }?;
    Ok(buffer.expect("a buffer with D3D12's success"))
}

/// A buffer in the card's memory made without unordered access, in the common state. No host copy is one (the
/// rule's second row, `super::CopyWriters::Copies`).
fn card_buffer_without_unordered_access(host: &Host, size: u64) -> ID3D12Resource {
    committed_buffer(host, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON, size).unwrap()
}

/// Every kind of buffer a host copy can be (the makers `crate::shadow` calls), and three kinds a host copy never
/// is, as the source of two copies on the card into one buffer the list's shaders read: the list closes (D3D12
/// refuses one whose barrier names an access its buffer was not made for, and a list that does not close ends the
/// program), runs, and the bytes that arrive are the source's.
#[test]
#[ignore = "requires a hardware D3D12 adapter with enhanced barriers; run in isolation"]
fn a_copy_on_the_card_closes_and_carries_its_bytes_for_every_kind_of_source_on_hardware() {
    use super::{COPY_READS, CopyWriters, card_copy_after, card_copy_before, card_copy_scopes, record_copy_barriers, whole_buffer};
    use crate::hostmem::Pool;
    const SIZE: u64 = 64 << 10;
    const LEN: usize = 200;
    const SECOND: usize = 256;
    let host = host().expect("D3D12 host with enhanced barriers");
    eprintln!("D3D12 adapter: {}", wait_test_support::adapter_name(host));
    static ERROR: AtomicI32 = AtomicI32::new(-1);
    // (Heard with CMAC_D3D12_DEBUG=1 and Windows' Graphics Tools; without them the close and the bytes decide.)
    let callback = Callback::listen(host, &ERROR);
    eprintln!("D3D12 validation messages are listened to: {}", callback.is_some());
    let on_card = |buffer: Option<ID3D12Resource>| buffer.map(|buffer| (buffer, std::ptr::null_mut::<u8>()));
    // What it is, the buffer with the CPU's pointer to its bytes (null: none), what the rule says of it, and
    // whether bytes are copied (a reserved buffer has no memory here, and nothing on the card reads read-back
    // memory: their barriers alone are recorded).
    let kinds: [(&str, Option<(ID3D12Resource, *mut u8)>, CopyWriters, bool); 9] = [
        (
            "the card's memory, committed (Host::uav_buffer: a title buffer's side on the card, an uploaded copy, the fed heap, pieces)",
            on_card(host.uav_buffer(Pool::Copies, SIZE)),
            CopyWriters::Shaders,
            true,
        ),
        (
            "the card's memory, made with no layout (Host::owned_title_buffer: memory the GPU owns)",
            on_card(host.owned_title_buffer(SIZE, None)),
            CopyWriters::Shaders,
            true,
        ),
        (
            "system memory the CPU maps (Host::shared_buffer: a title buffer or a window in the PC's memory)",
            host.shared_buffer(Pool::Copies, SIZE),
            CopyWriters::Shaders,
            true,
        ),
        (
            "card memory the CPU maps (Host::card_mapped_buffer_as: a window mapped in the card's memory)",
            host.card_mapped_buffer_as(Pool::Copies, SIZE, true),
            CopyWriters::Shaders,
            true,
        ),
        (
            "card memory the CPU maps, made with no layout (Host::direct_slab_buffer: a packed slab's slices)",
            host.direct_slab_buffer(SIZE),
            CopyWriters::Shaders,
            true,
        ),
        (
            "a reserved buffer, no memory mapped (Host::owned_title_buffer_reserved: the alias pool in tiles; large pieces are reserved too): barriers alone",
            on_card(host.owned_title_buffer_reserved(SIZE)),
            CopyWriters::Shaders,
            false,
        ),
        (
            "upload memory (Host::upload_buffer), which no host copy lies in",
            host.upload_buffer(Pool::Upload, SIZE),
            CopyWriters::Nothing,
            true,
        ),
        (
            "the card's memory made without unordered access, which no host copy is",
            on_card(Some(card_buffer_without_unordered_access(host, SIZE))),
            CopyWriters::Copies,
            true,
        ),
        (
            "read-back memory (Host::read_back_buffer), which no host copy lies in and no copy on the card reads: barriers alone",
            on_card(host.read_back_buffer(Pool::ReadBack, SIZE)),
            CopyWriters::Nothing,
            false,
        ),
    ];
    let mut ran = 0;
    for (index, (what, made, expected, copies)) in kinds.into_iter().enumerate() {
        let Some((source, mapped)) = made else {
            eprintln!("NOT MADE on this PC, so not run: {what}");
            continue;
        };
        let writers = CopyWriters::of(&source);
        assert_eq!(writers, expected, "{what}");
        let pattern: [u8; LEN] = std::array::from_fn(|i| (i as u8).wrapping_mul(7).wrapping_add(index as u8 * 31 + 1));
        let into = host.uav_buffer(Pool::Bind, 4096).unwrap();
        let back = host.read_back_buffer(Pool::ReadBack, 512).unwrap();
        let list = host.new_list().unwrap();
        // SAFETY: an open list; buffers of ours that outlive the submission, which is waited for; ranges inside
        // them; mapped memory of the source's size.
        unsafe {
            if copies && mapped.is_null() {
                let (upload, bytes) = list.upload(host, LEN as u64).unwrap();
                bytes.copy_from(pattern.as_ptr(), LEN);
                list.list.CopyBufferRegion(&source, 0, &upload, 0, LEN as u64);
            } else if copies {
                mapped.copy_from(pattern.as_ptr(), LEN);
            }
            card_copy_before(&list, &source, writers, &into, false);
            if copies {
                list.list.CopyBufferRegion(&into, 0, &source, 0, LEN as u64);
            }
            card_copy_after(&list, &source, writers, &into);
            // A second copy into the same buffer, which the list's shaders read by now.
            card_copy_before(&list, &source, writers, &into, true);
            if copies {
                list.list.CopyBufferRegion(&into, SECOND as u64, &source, 8, (LEN - 8) as u64);
            }
            card_copy_after(&list, &source, writers, &into);
            // Back to the CPU, from what the list's shaders read the destination as.
            let reads = card_copy_scopes(false, writers).reads;
            record_copy_barriers(list.list.list7(), &[whole_buffer(into.as_raw() as usize, reads, COPY_READS)]);
            list.list.CopyBufferRegion(&back, 0, &into, 0, 512);
        }
        let mut out = [0xAAu8; 512];
        list.defer_read_back(back, out.as_mut_ptr(), [512, 1, 512]);
        list.close();
        host.execute(&[&list]);
        unsafe { host.device.GetDeviceRemovedReason() }.unwrap();
        if let Some(callback) = &callback {
            callback.assert_clean();
        }
        if copies {
            assert_eq!(out[..LEN], pattern, "{what}: the first copy");
            assert_eq!(out[SECOND..SECOND + LEN - 8], pattern[8..], "{what}: the second copy");
        }
        eprintln!("closed and ran{}: {what} ({writers:?})", if copies { ", bytes as written" } else { "" });
        ran += 1;
    }
    eprintln!("{ran} of 9 kinds of source ran");
    assert!(ran >= 5, "too few kinds of buffer could be made here to say anything");
}

/// The list's own padded copy of a host copy (`HostList::card_constants_at`: the path the weather's particle
/// count takes), twice into the list's buffer on the card: the list closes and runs, and each copy holds the host
/// copy's bytes followed by zeros up to the next 256 bytes.
#[test]
#[ignore = "requires a hardware D3D12 adapter with enhanced barriers; run in isolation"]
fn the_lists_padded_copy_of_a_host_copy_closes_and_carries_its_bytes_on_hardware() {
    use super::{COPY_READS, CopyWriters, card_copy_scopes, record_copy_barriers, whole_buffer};
    use crate::hostmem::Pool;
    const LEN: usize = 100;
    // The title memory the host copy stands for. Its bytes on the card are put there by a copy, as the feed
    // puts them; nothing here reads or writes the title's side.
    static TITLE: [u8; 4096] = [0; 4096];
    let host = host().expect("D3D12 host with enhanced barriers");
    eprintln!("D3D12 adapter: {}", wait_test_support::adapter_name(host));
    static ERROR: AtomicI32 = AtomicI32::new(-1);
    let callback = Callback::listen(host, &ERROR);
    eprintln!("D3D12 validation messages are listened to: {}", callback.is_some());
    let copy = crate::shadow::Shadow::test_fed(&TITLE);
    assert_eq!(copy.copy_writers(), CopyWriters::Shaders);
    let address = TITLE.as_ptr() as u64;
    let pattern: [u8; 512] = std::array::from_fn(|i| (i as u8).wrapping_mul(13).wrapping_add(5));
    let back = host.read_back_buffer(Pool::ReadBack, 512).unwrap();
    let list = host.new_list().unwrap();
    // SAFETY: an open list; the list's upload memory and the host copy's buffer, the range inside both.
    unsafe {
        let (upload, bytes) = list.upload(host, 512).unwrap();
        bytes.copy_from(pattern.as_ptr(), 512);
        list.list.CopyBufferRegion(&copy.buffer, copy.offset_in(address).unwrap(), &upload, 0, 512);
    }
    // Neither on 256 bytes nor a multiple of them long: zeros follow each to the next 256.
    let (into, at) = list.card_constants_at(&copy, address + 4, LEN as u64).expect("the first padded copy");
    let (again, at_again) = list.card_constants_at(&copy, address + 300, LEN as u64).expect("the second padded copy");
    assert_eq!(into, again, "one buffer on the card a list");
    assert_eq!((at, at_again), (0, 256));
    // SAFETY: as above; the list's buffer on the card and a read-back buffer of ours.
    unsafe {
        let reads = card_copy_scopes(false, CopyWriters::Shaders).reads;
        record_copy_barriers(list.list.list7(), &[whole_buffer(into.as_raw() as usize, reads, COPY_READS)]);
        list.list.CopyBufferRegion(&back, 0, &into, 0, 512);
    }
    let mut out = [0xAAu8; 512];
    list.defer_read_back(back, out.as_mut_ptr(), [512, 1, 512]);
    list.close();
    host.execute(&[&list]);
    unsafe { host.device.GetDeviceRemovedReason() }.unwrap();
    if let Some(callback) = &callback {
        callback.assert_clean();
    }
    assert_eq!(out[..LEN], pattern[4..4 + LEN], "the first copy");
    assert!(out[LEN..256].iter().all(|&b| b == 0), "zeros behind the first copy");
    assert_eq!(out[256..256 + LEN], pattern[300..300 + LEN], "the second copy");
    assert!(out[256 + LEN..].iter().all(|&b| b == 0), "zeros behind the second copy");
    drop(list);
    drop(copy);
}

/// What the two tests above and the rule (`super::CopyWriters::of`) lean on, and the kind of list none of ours is
/// today: on lists of its own that are closed and never run, D3D12 here refuses at the close a barrier that names
/// unordered access of a buffer made without it (so a wrong barrier of a copy would have been seen above), takes
/// the same copy named by the rule, and takes the barriers of a copy as a compute list names them. And it makes
/// no buffer for unordered access in upload or read-back memory, so the rule need not ask such a buffer's heap.
#[test]
#[ignore = "requires a hardware D3D12 adapter with enhanced barriers; run in isolation"]
fn d3d12_refuses_a_copy_barrier_its_buffer_was_not_made_for_and_takes_a_compute_lists_on_hardware() {
    use super::{CopyWriters, after_card_copy, before_card_copy, card_copy_scopes, record_copy_barriers};
    use crate::hostmem::Pool;
    const SIZE: u64 = 64 << 10;
    let host = host().expect("D3D12 host with enhanced barriers");
    eprintln!("D3D12 adapter: {}", wait_test_support::adapter_name(host));
    let plain = card_buffer_without_unordered_access(host, SIZE);
    let unordered = host.uav_buffer(Pool::Copies, SIZE).unwrap();
    let into = host.uav_buffer(Pool::Bind, 4096).unwrap();
    // A list of `kind` with the barriers of a copy from `source` named as `writers`, as a `compute` list or
    // not, and (`copies`) the copy between them: its close.
    let closes = |kind: D3D12_COMMAND_LIST_TYPE, compute: bool, source: &ID3D12Resource, writers: CopyWriters, copies: bool| {
        // SAFETY: plain creation; an open list of ours and live buffers; the list is closed and never run.
        unsafe {
            let allocator: ID3D12CommandAllocator = host.device.CreateCommandAllocator(kind)?;
            let list: ID3D12GraphicsCommandList = host.device.CreateCommandList(0, kind, &allocator, None)?;
            let list7: ID3D12GraphicsCommandList7 = list.cast()?;
            let scopes = card_copy_scopes(compute, writers);
            let (source_at, into_at) = (source.as_raw() as usize, into.as_raw() as usize);
            let (before, count) = before_card_copy(scopes, source_at, into_at, true);
            record_copy_barriers(&list7, &before[..count]);
            if copies {
                list.CopyBufferRegion(&into, 0, source, 0, 64);
            }
            let (after, count) = after_card_copy(scopes, source_at, into_at);
            record_copy_barriers(&list7, &after[..count]);
            list.Close()
        }
    };
    let (direct, compute) = (D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_LIST_TYPE_COMPUTE);
    // Way: unordered access named whatever the buffer was made as.
    let wrong = closes(direct, false, &plain, CopyWriters::Shaders, true);
    eprintln!("unordered access named of a buffer made without it: the list's close says {wrong:?}");
    assert!(wrong.is_err(), "D3D12 here takes a barrier its buffer was not made for: the tests above would not see a wrong one");
    closes(direct, false, &plain, CopyWriters::Copies, true).expect("a direct list, a buffer made without unordered access");
    closes(direct, false, &unordered, CopyWriters::Shaders, true).expect("a direct list, a buffer made for unordered access");
    closes(compute, true, &unordered, CopyWriters::Shaders, true).expect("a compute list, a buffer made for unordered access");
    closes(compute, true, &plain, CopyWriters::Copies, true).expect("a compute list, a buffer made without unordered access");
    // And a compute list refuses the stages a direct list names, which is why the two are told apart.
    let stages = closes(compute, false, &unordered, CopyWriters::Shaders, true);
    eprintln!("a direct list's stages named on a compute list: the list's close says {stages:?}");

    // The rule's short way (`CopyWriters::of`): no buffer for unordered access lies in upload or read-back memory.
    let unordered_flag = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    let upload = committed_buffer(host, D3D12_HEAP_TYPE_UPLOAD, unordered_flag, D3D12_RESOURCE_STATE_GENERIC_READ, SIZE);
    eprintln!("a buffer for unordered access in upload memory: D3D12 says {:?}", upload.as_ref().map(|_| "made"));
    assert!(upload.is_err(), "D3D12 here makes a buffer for unordered access in upload memory: `CopyWriters::of` must ask its heap first");
    let read_back = committed_buffer(host, D3D12_HEAP_TYPE_READBACK, unordered_flag, D3D12_RESOURCE_STATE_COPY_DEST, SIZE);
    eprintln!("a buffer for unordered access in read-back memory: D3D12 says {:?}", read_back.as_ref().map(|_| "made"));
    assert!(read_back.is_err(), "D3D12 here makes a buffer for unordered access in read-back memory: `CopyWriters::of` must ask its heap first");

    // For the record, not asserted: what the close says where a barrier does name upload or read-back memory as
    // a buffer copies write (the rule names neither: `CopyWriters::Nothing`).
    let none = D3D12_RESOURCE_FLAG_NONE;
    let upload = committed_buffer(host, D3D12_HEAP_TYPE_UPLOAD, none, D3D12_RESOURCE_STATE_GENERIC_READ, SIZE).unwrap();
    let read_back = committed_buffer(host, D3D12_HEAP_TYPE_READBACK, none, D3D12_RESOURCE_STATE_COPY_DEST, SIZE).unwrap();
    assert_eq!(CopyWriters::of(&upload), CopyWriters::Nothing);
    assert_eq!(CopyWriters::of(&read_back), CopyWriters::Nothing);
    eprintln!("upload memory named by a copy's barriers: the list's close says {:?}", closes(direct, false, &upload, CopyWriters::Copies, true));
    eprintln!("read-back memory named by a copy's barriers: the list's close says {:?}", closes(direct, false, &read_back, CopyWriters::Copies, false));
    closes(direct, false, &upload, CopyWriters::Nothing, true).expect("a direct list, upload memory named by no barrier");
    closes(direct, false, &read_back, CopyWriters::Nothing, false).expect("a direct list, read-back memory named by no barrier");
    unsafe { host.device.GetDeviceRemovedReason() }.unwrap();
}
