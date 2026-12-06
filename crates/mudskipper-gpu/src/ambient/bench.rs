//! What the stand-ins for the title's indirect light and reflections
//! ([`super::after`]) cost the host GPU: the passes a frame runs with the
//! default settings, each timed alone (a full wait for unordered writes
//! after it, a timestamp on either side), on images of ours at the sizes the
//! title uses. Ignored by default; run it with the game closed (it would
//! share the card) as
//! `cargo test -p mudskipper-gpu --lib ambient::bench -- --ignored --nocapture`.
//! It needs no title files. `MUD_BENCH_SIZES=2560x1440,1280x720` (the
//! default) picks the sizes of the picture.
//!
//! The images are made up, in two scenes: a street out of doors (ground,
//! blocks, a quarter of sky; the title's light the sky's) and a room (no sky,
//! the title's light almost black, where the stand-ins do their whole work);
//! the title's light packed as it packs it, a sky probe, rays that mostly
//! missed. Passes whose work follows what they find (early outs
//! indoors, rays that hit, lamps found) may cost more or less in game; the
//! lamps' pass finds none here, so its time is a lower bound.

use super::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_R32_UINT,
    DXGI_FORMAT_R9G9B9E5_SHAREDEXP, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::Interface;

/// Frames timed after the warm-up, and frames of warm-up (the cells, points
/// and sums fill over the first frames, as in game).
const RUNS: usize = 15;
const WARM: usize = 6;
/// The light the air scatters, and the alpha froxels (`CS_SpatialFilterAlpha`).
const AIR: [u32; 3] = [160, 90, 64];
const ALPHA: [u32; 3] = [32, 16, 64];
const PROBE: u32 = 128;
/// The camera: `[near, tan_y]` and `tan_x` (16:9).
const CAMERA: [f32; 2] = [0.1, 0.461538];
const TAN_X: f32 = 0.820513;

/// A made-up value from a place, 0 to 1.
fn noise(x: u32, y: u32, z: u32) -> f32 {
    let mut h = x.wrapping_mul(0x8da6_b343) ^ y.wrapping_mul(0xd816_3841) ^ z.wrapping_mul(0xcb1a_b31f);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a_2d39);
    h ^= h >> 15;
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// The passes' `pack` (and R9G9B9E5's layout: mantissas of 9 bits, then a
/// shared exponent biased by 24 from the mantissa).
fn pack(c: [f32; 3]) -> u32 {
    let c = c.map(|v| v.clamp(0.0, 65408.0));
    let top = c[0].max(c[1]).max(c[2]);
    let mut e = (top.max(1e-9).log2().floor() as i32 + 16).clamp(0, 31);
    let mut scale = 2f32.powi(24 - e);
    if top * scale >= 511.5 {
        e = (e + 1).min(31);
        scale = 2f32.powi(24 - e);
    }
    let m = c.map(|v| ((v * scale + 0.5) as u32).min(511));
    m[0] | m[1] << 9 | m[2] << 18 | (e as u32) << 27
}

/// A small float of `mantissa` bits and a 5-bit exponent (no sign), as
/// R11G11B10 keeps its parts; denormals flushed.
fn small_float(v: f32, mantissa: u32) -> u32 {
    if v.is_nan() || v <= 0.0 {
        return 0;
    }
    let bits = v.to_bits();
    let e = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    if e <= 0 {
        return 0;
    }
    if e >= 31 {
        return (30 << mantissa) | ((1 << mantissa) - 1);
    }
    (e as u32) << mantissa | (bits >> (23 - mantissa)) & ((1 << mantissa) - 1)
}

fn r11g11b10(c: [f32; 3]) -> u32 {
    small_float(c[0], 6) | small_float(c[1], 6) << 11 | small_float(c[2], 5) << 22
}

/// Depth (reversed, `near / z`, 0 the sky) of a street seen from 1.7 m: the
/// ground below the horizon, blocks of 20 to 90 m above it, the sky over them.
fn street(x: u32, y: u32, size: [u32; 2]) -> f32 {
    let [w, h] = size.map(|v| v as f32);
    let ndc_y = 1.0 - 2.0 * (y as f32 + 0.5) / h;
    let block = x * 13 / size[0];
    let top = 0.1 + 0.45 * noise(block, 7, 1);
    let z = if ndc_y < -0.002 {
        (1.7 / (-ndc_y * CAMERA[1])).clamp(1.0, 900.0)
    } else if ndc_y < top {
        20.0 + 70.0 * noise(block, 3, 2) + 3.0 * ((x as f32 / w) * 40.0).sin()
    } else {
        return 0.0;
    };
    CAMERA[0] / (z * (1.0 + 0.01 * (noise(x, y, 9) - 0.5)))
}

/// The title's own light: out of doors the sky's; indoors its resolve
/// leaves (nearly) black, and the stand-ins do their whole work.
fn light(x: u32, y: u32, indoors: bool) -> [f32; 3] {
    let n = noise(x, y, 4);
    if n < 0.08 {
        [0.0; 3]
    } else {
        let k = (0.3 + 1.2 * n) * if indoors { 0.002 } else { 1.0 };
        [0.62 * k, 0.56 * k, 0.48 * k]
    }
}

/// Depth of a room 3 to 8 m deep (no sky).
fn room(x: u32, y: u32, size: [u32; 2]) -> f32 {
    let [w, h] = size.map(|v| v as f32);
    let (u, v) = (x as f32 / w, y as f32 / h);
    let z = 3.0 + 4.0 * (1.0 - (2.0 * u - 1.0).abs()) * (1.0 - (2.0 * v - 1.0).abs()) + 0.5 * (u * 30.0).sin().abs();
    CAMERA[0] / (z * (1.0 + 0.01 * (noise(x, y, 9) - 0.5)))
}

/// The title's 288-byte view constants for [`CAMERA`]
/// (`super::tests::camera_frame_solves_position_from_planes`).
fn view288() -> [u8; 288] {
    let pos = [-1292.0f32, 399.6, 2.15];
    let (right, up, forward) = ([0.8f32, 0.6, 0.0], [0.0f32, 0.0, 1.0], [0.6f32, -0.8, 0.0]);
    let (near, far, tan_y) = (CAMERA[0], 10000.0f32, CAMERA[1]);
    let mut words = [0.0f32; 72];
    words[0] = TAN_X;
    words[1] = tan_y;
    words[2] = -near * far / (far - near);
    words[3] = -far / (far - near);
    for k in 0..3 {
        words[4 + 3 * k] = right[k] * TAN_X;
        words[5 + 3 * k] = up[k] * tan_y;
        words[6 + 3 * k] = forward[k];
    }
    words[13] = near;
    words[14] = far;
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let norm = |v: [f32; 3]| {
        let l = dot(v, v).sqrt();
        v.map(|c| c / l)
    };
    let side = |t: f32, s: [f32; 3], sign: f32| norm([0, 1, 2].map(|k| forward[k] * t + sign * s[k]));
    let planes = [side(TAN_X, right, 1.0), side(TAN_X, right, -1.0), side(tan_y, up, 1.0), side(tan_y, up, -1.0)];
    for (i, n) in planes.into_iter().enumerate() {
        words[40 + i * 4..][..3].copy_from_slice(&n);
        words[43 + i * 4] = -dot(n, pos);
    }
    let mut bytes = [0u8; 288];
    for (i, w) in words.into_iter().enumerate() {
        bytes[i * 4..][..4].copy_from_slice(&w.to_le_bytes());
    }
    bytes
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Tex2D,
    Tex3D,
    Cube,
}

/// An image of ours, its texels in the upload buffer (all formats here are
/// 32 bits a texel).
struct Image {
    resource: ID3D12Resource,
    parts: Vec<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>,
    format: DXGI_FORMAT,
    kind: Kind,
    depth: u32,
    /// A pass writes it: restored from the upload buffer before every frame.
    written: bool,
}

/// A step of the frame: one dispatch, as `super::after` binds it.
struct Step {
    name: &'static str,
    ext: bool,
    pso: ID3D12PipelineState,
    groups: [u32; 3],
    words: [u32; 16],
    /// Heap slots: `t0`, `t1` (main: the probe at root parameter 7), `t2`, `u0`.
    t: [usize; 3],
    u0: usize,
    /// Whether a frame with the default settings runs it (`tally` is the
    /// stand-in's when the title's raw light is not found).
    in_game: bool,
}

fn sizes() -> Vec<[u32; 2]> {
    let set = std::env::var("MUD_BENCH_SIZES").unwrap_or_else(|_| "2560x1440,1280x720".into());
    set.split(',')
        .filter_map(|s| {
            let (w, h) = s.trim().split_once('x')?;
            Some([w.parse().ok()?, h.parse().ok()?])
        })
        .collect()
}

#[test]
#[ignore = "benchmark; see the module notes"]
fn bench_stand_in_passes() {
    let Some(host) = host() else {
        eprintln!("no host GPU");
        return;
    };
    let device = &host.device;
    let pass = make(device, |bytes| host.uav_buffer(bytes)).expect("the passes");
    // SAFETY: a live device.
    let adapter = unsafe {
        let luid = device.GetAdapterLuid();
        CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
            .and_then(|f| f.EnumAdapterByLuid::<IDXGIAdapter1>(luid))
            .and_then(|a| a.GetDesc1())
            .map(|d| String::from_utf16_lossy(&d.Description).trim_end_matches('\0').to_owned())
            .unwrap_or_else(|_| "an unnamed adapter".to_owned())
    };
    for size in sizes() {
        for indoors in [false, true] {
            run(host, &pass, &adapter, size, indoors, false);
        }
    }
}

/// `gather_split` gives what `gather` gives, from the same cells and sums,
/// but for the order its sums are rounded in (on the card, both scenes).
#[test]
fn the_split_gather_matches_the_gather() {
    let Some(host) = host() else {
        return;
    };
    let pass = make(&host.device, |bytes| host.uav_buffer(bytes)).expect("the passes");
    for indoors in [false, true] {
        let worst = run(host, &pass, "", [640, 360], indoors, true).expect("compared");
        eprintln!("split gather, indoors {indoors}: the largest difference is {worst:.4} of the tolerance");
        assert!(worst <= 1.0, "indoors {indoors}: off by {worst} of the tolerance");
    }
}

fn texture(device: &ID3D12Device, kind: Kind, format: DXGI_FORMAT, [w, h, d]: [u32; 3], uav: bool) -> ID3D12Resource {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: if kind == Kind::Tex3D { D3D12_RESOURCE_DIMENSION_TEXTURE3D } else { D3D12_RESOURCE_DIMENSION_TEXTURE2D },
        Width: u64::from(w),
        Height: h,
        DepthOrArraySize: d as u16,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: if uav { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a valid description.
    unsafe {
        device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut made,
            )
            .expect("an image");
    }
    made.expect("an image")
}

fn buffer(device: &ID3D12Device, kind: D3D12_HEAP_TYPE, bytes: u64, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a valid description.
    unsafe {
        device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: bytes.max(256),
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                },
                state,
                None,
                &mut made,
            )
            .expect("a buffer");
    }
    made.expect("a buffer")
}

fn copy_in(list: &ID3D12GraphicsCommandList, upload: &ID3D12Resource, image: &Image) {
    for (sub, part) in image.parts.iter().enumerate() {
        // SAFETY: live resources; the footprints were made for this image.
        unsafe {
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&image.resource),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: sub as u32 },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(upload),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *part },
            };
            list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        }
    }
}

/// The stand-in's passes on images of `size`, timed (`check`: none timed,
/// the split gather compared with the gather instead: the largest
/// difference as a share of the tolerance).
fn run(host: &crate::host::Host, pass: &Pass, adapter: &str, size: [u32; 2], indoors: bool, check: bool) -> Option<f64> {
    let device = &host.device;
    let [w, h] = size;
    let half = [w / 2, h / 2];
    // What each image holds, by texel and slice.
    type Fill = Box<dyn Fn(u32, u32, u32) -> u32>;
    let lit = move |x: u32, y: u32| pack(light(x, y, indoors));
    let light = move |x: u32, y: u32| light(x, y, indoors);
    let depth_of = move |x: u32, y: u32| if indoors { room(x, y, size) } else { street(x, y, size) };
    #[rustfmt::skip]
    let images: Vec<(&str, Kind, DXGI_FORMAT, [u32; 3], bool, Fill)> = vec![
        ("depth", Kind::Tex2D, DXGI_FORMAT_R32_FLOAT, [w, h, 1], false, Box::new(move |x, y, _| depth_of(x, y).to_bits())),
        ("light", Kind::Tex2D, DXGI_FORMAT_R32_UINT, [w, h, 1], true, Box::new(move |x, y, _| lit(x, y))),
        ("radiance", Kind::Tex2D, DXGI_FORMAT_R11G11B10_FLOAT, [half[0], half[1], 1], true, Box::new(move |x, y, _| r11g11b10(light(x, y)))),
        ("raw light", Kind::Tex2D, DXGI_FORMAT_R11G11B10_FLOAT, [w, h, 1], false, Box::new(move |x, y, _| r11g11b10(light(x, y).map(|c| c * 0.8)))),
        ("sky probe", Kind::Cube, DXGI_FORMAT_R9G9B9E5_SHAREDEXP, [PROBE, PROBE, 6], false, Box::new(|x, y, f| {
            let k = 1.0 + 0.2 * f as f32 + 0.1 * noise(x, y, f);
            pack([0.35 * k, 0.55 * k, 1.0 * k])
        })),
        ("ray meta", Kind::Tex2D, DXGI_FORMAT_R32_UINT, [half[0], half[1], 1], false, Box::new(|x, y, _| {
            let bits = (noise(x, y, 5) * 1_073_741_823.0) as u32;
            if noise(x, y, 6) < 0.3 { 1 << 30 | bits } else { bits }
        })),
        ("missed rays", Kind::Tex2D, DXGI_FORMAT_R11G11B10_FLOAT, [half[0], half[1], 1], true, Box::new(move |x, y, _| r11g11b10(light(x, y).map(|c| c * 0.4)))),
        ("reflections", Kind::Tex2D, DXGI_FORMAT_R32_UINT, [w, h, 1], true, Box::new(move |x, y, _| lit(x, y))),
        ("glass reflections", Kind::Tex2D, DXGI_FORMAT_R32_UINT, [w, h, 1], true, Box::new(move |x, y, _| lit(x, y))),
        ("water reflections", Kind::Tex2D, DXGI_FORMAT_R32_UINT, [w, h, 1], true, Box::new(move |x, y, _| lit(x, y))),
        ("alpha froxels", Kind::Tex3D, DXGI_FORMAT_R11G11B10_FLOAT, ALPHA, true, Box::new(|x, y, z| r11g11b10([0.3 * noise(x, y, z); 3]))),
        ("air", Kind::Tex3D, DXGI_FORMAT_R11G11B10_FLOAT, AIR, true, Box::new(|x, y, z| r11g11b10([0.05 * noise(x, y, z); 3]))),
        ("second bounce", Kind::Tex2D, DXGI_FORMAT_R32_UINT, [w, h, 1], true, Box::new(move |x, y, _| lit(x, y))),
    ];
    // SAFETY (whole block): plain D3D12 creations and recordings with valid
    // descriptions; every object outlives the lists that name it, which are
    // waited for before the next is recorded.
    unsafe {
        // Footprints, then one upload buffer for all of them.
        let mut at = 0u64;
        let mut made: Vec<Image> = Vec::new();
        for (_, kind, format, dims, written, _) in &images {
            let resource = texture(device, *kind, *format, *dims, *written);
            let desc = resource.GetDesc();
            let count = if *kind == Kind::Cube { 6 } else { 1 };
            let mut parts = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); count];
            let mut total = 0u64;
            device.GetCopyableFootprints(&desc, 0, count as u32, at, Some(parts.as_mut_ptr()), None, None, Some(&mut total));
            at = (at + total).next_multiple_of(512);
            made.push(Image { resource, parts, format: *format, kind: *kind, depth: dims[2], written: *written });
        }
        let upload = buffer(device, D3D12_HEAP_TYPE_UPLOAD, at, D3D12_RESOURCE_STATE_GENERIC_READ);
        let mut mapped = std::ptr::null_mut();
        upload.Map(0, None, Some(&mut mapped)).expect("the upload buffer");
        let base = mapped.cast::<u8>();
        for (image, (.., fill)) in made.iter().zip(&images) {
            for (sub, part) in image.parts.iter().enumerate() {
                let f = part.Footprint;
                for z in 0..f.Depth {
                    for y in 0..f.Height {
                        let row = base.add((part.Offset + u64::from((z * f.Height + y) * f.RowPitch)) as usize).cast::<u32>();
                        let slice = if image.kind == Kind::Cube { sub as u32 } else { z };
                        for x in 0..f.Width {
                            row.add(x as usize).write_unaligned(fill(x, y, slice));
                        }
                    }
                }
            }
        }
        let view_bytes = view288();
        let views_buf = buffer(device, D3D12_HEAP_TYPE_UPLOAD, 288, D3D12_RESOURCE_STATE_GENERIC_READ);
        let mut v = std::ptr::null_mut();
        views_buf.Map(0, None, Some(&mut v)).expect("the view constants");
        std::ptr::copy_nonoverlapping(view_bytes.as_ptr(), v.cast::<u8>(), 288);

        // The heap: one slot an image, then the view constants.
        let slots = made.len() + 1;
        let heap: ID3D12DescriptorHeap = device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: slots as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })
            .expect("a heap");
        let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
        let cpu = heap.GetCPUDescriptorHandleForHeapStart().ptr;
        let gpu = heap.GetGPUDescriptorHandleForHeapStart().ptr;
        let at_cpu = |i: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + i * step };
        let at_gpu = |i: usize| D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu + (i * step) as u64 };
        for (i, image) in made.iter().enumerate() {
            if image.written {
                let mut desc = D3D12_UNORDERED_ACCESS_VIEW_DESC { Format: image.format, ..Default::default() };
                if image.kind == Kind::Tex3D {
                    desc.ViewDimension = D3D12_UAV_DIMENSION_TEXTURE3D;
                    desc.Anonymous.Texture3D = D3D12_TEX3D_UAV { MipSlice: 0, FirstWSlice: 0, WSize: image.depth };
                } else {
                    desc.ViewDimension = D3D12_UAV_DIMENSION_TEXTURE2D;
                    desc.Anonymous.Texture2D = D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 };
                }
                device.CreateUnorderedAccessView(&image.resource, None::<&ID3D12Resource>, Some(&desc), at_cpu(i));
            } else {
                let mut desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: image.format,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    ..Default::default()
                };
                if image.kind == Kind::Cube {
                    desc.ViewDimension = D3D12_SRV_DIMENSION_TEXTURECUBE;
                    desc.Anonymous.TextureCube = D3D12_TEXCUBE_SRV { MostDetailedMip: 0, MipLevels: 1, ResourceMinLODClamp: 0.0 };
                } else {
                    desc.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2D;
                    desc.Anonymous.Texture2D =
                        D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, PlaneSlice: 0, ResourceMinLODClamp: 0.0 };
                }
                device.CreateShaderResourceView(&image.resource, Some(&desc), at_cpu(i));
            }
        }
        let view_slot = made.len();
        device.CreateShaderResourceView(
            &views_buf,
            Some(&D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV { FirstElement: 0, NumElements: 72, StructureByteStride: 0, Flags: D3D12_BUFFER_SRV_FLAG_RAW },
                },
            }),
            at_cpu(view_slot),
        );
        let slot = |name: &str| images.iter().position(|i| i.0 == name).expect("an image");
        let (depth, light_at, radiance, raw, probe, meta) =
            (slot("depth"), slot("light"), slot("radiance"), slot("raw light"), slot("sky probe"), slot("ray meta"));

        // The root constants, as `super::after` makes them.
        let [strength, radius] = shade();
        let settle = settle();
        let main_words = |level: f32, size: [u32; 2], alpha: bool| -> [u32; 16] {
            let mut words = [0u32; 16];
            for (to, v) in words.iter_mut().zip([level, 0.0, strength, radius, CAMERA[0], CAMERA[1]]) {
                *to = v.to_bits();
            }
            words[6] = size[0];
            words[7] = size[1];
            words[8] = 0.1f32.to_bits();
            words[9] = if alpha { alpha_limit().max(2.0) } else { 4.0f32 }.to_bits();
            words[10] = air().to_bits();
            words[11] = u32::from(if alpha { crate::live::AMBIENT_LOCAL_GATE.get() } else { crate::lightprobe::on() });
            words[12] = settle.map_or(0.0, |s| s.jump).to_bits();
            words[13] = settle.map_or(0.0, |s| s.fresh).to_bits();
            words[14] = (1.0f32 / 30.0).to_bits();
            words
        };
        let reflect = |share: f32, size: [u32; 2]| -> [u32; 16] {
            use crate::live::{AMBIENT_LOCAL_GATE, REFLECT_LEAST, REFLECT_MOST, REFLECT_SKYLIT};
            let base = reflect_words_gated(
                share,
                REFLECT_MOST.get().max(0.0),
                REFLECT_LEAST.get().max(0.0),
                size,
                CAMERA,
                1.0,
                REFLECT_SKYLIT.get(),
                AMBIENT_LOCAL_GATE.get(),
                crate::live::reflect_room(),
            );
            let mut words = [0u32; 16];
            words[..15].copy_from_slice(&base);
            words
        };
        let mut probe_words = [0u32; 16];
        probe_words[13] = 1.0f32.to_bits();
        let mut resolve_ext = main_words(0.8, size, false);
        resolve_ext[0] = 1.0f32.to_bits();
        let mut second = [0u32; 16];
        for (to, v) in second.iter_mut().zip([1.0, 0.0, strength, radius, CAMERA[0], CAMERA[1]]) {
            *to = v.to_bits();
        }
        second[6] = w;
        second[7] = h;
        let [px, py, pz] = POINTS_GROUPS;
        let (gw, gh) = (w.div_ceil(8), h.div_ceil(8));
        let main = |name, pso: &ID3D12PipelineState, groups, words, u0, in_game| Step {
            name,
            ext: false,
            pso: pso.clone(),
            groups,
            words,
            t: [depth, probe, depth],
            u0,
            in_game,
        };
        let ext = |name, pso: &ID3D12PipelineState, groups, words, t, u0| Step { name, ext: true, pso: pso.clone(), groups, words, t, u0, in_game: true };
        let radiance_words = main_words(0.8, half, false);
        let resolve = main_words(0.8, size, false);
        let steps = [
            main("keep (after the radiance)", &pass.keep, [8, 9, 1], radiance_words, radiance, true),
            main("mean", &pass.mean, [1, 1, 1], radiance_words, radiance, true),
            main("place (after the resolve)", &pass.place, [8, 9, 1], resolve, light_at, true),
            main("tally (raw light not found)", &pass.tally, [px, py, pz], resolve, light_at, false),
            ext("tally_raw", &pass.tally_raw, [px, py, pz], resolve_ext, [depth, raw, view_slot], light_at),
            ext("cache_depth", &pass.cache_depth, [CACHED_W.div_ceil(8), CACHED_H.div_ceil(8), 1], resolve_ext, [depth, raw, view_slot], light_at),
            main("gather (MUD_AMBIENT_GATHER_SPLIT=0)", &pass.gather, [px, py, pz], resolve, light_at, !gather_split()),
            main("gather_split", &pass.gather_split, [px, py, pz], resolve, light_at, gather_split()),
            main("typical", &pass.typical, [1, 1, 1], resolve, light_at, true),
            ext("add_lights (no lamps found)", &pass.add_lights, [px, py, pz], resolve_ext, [depth, raw, view_slot], light_at),
            main("raise", &pass.raise, [gw, gh, 1], resolve, light_at, true),
            main("sample_probe (after the ray miss)", &pass.probe, [1, 1, 1], probe_words, light_at, true),
            ext(
                "bound_raymiss (half size)",
                &pass.raymiss,
                [half[0].div_ceil(8), half[1].div_ceil(8), 1],
                reflect(1.0, half),
                [depth, meta, view_slot],
                slot("missed rays"),
            ),
            main("sky_bands (opaque reflections)", &pass.sky_bands, [1, 1, 1], reflect(1.0, size), slot("reflections"), true),
            main("sky_local", &pass.sky_local, [px, py, pz], reflect(1.0, size), slot("reflections"), true),
            main("mirror, opaque", &pass.mirror, [gw, gh, 1], reflect(1.0, size), slot("reflections"), true),
            main("mirror, glass", &pass.mirror, [gw, gh, 1], reflect(1.0, size), slot("glass reflections"), true),
            main("mirror, water", &pass.mirror, [gw, gh, 1], reflect(1.0, size), slot("water reflections"), true),
            main(
                "bound_alpha (froxels)",
                &pass.alpha,
                [ALPHA[0].div_ceil(8), ALPHA[1].div_ceil(4), ALPHA[2].div_ceil(2)],
                main_words(0.8, [ALPHA[0], ALPHA[1]], true),
                slot("alpha froxels"),
                true,
            ),
            main(
                "clear_air",
                &pass.air,
                [AIR[0].div_ceil(8), AIR[1].div_ceil(8), AIR[2].div_ceil(2)],
                main_words(0.8, [AIR[0], AIR[1]], false),
                slot("air"),
                air() > 0.0,
            ),
            // (After CS_ApplyProbeIrradiance only: menus, the wardrobe, mirrors.)
            Step {
                in_game: false,
                ..ext("secondary_u32 (menus, mirrors)", &pass.secondary_u32, [gw, gh, 1], second, [depth, depth, depth], slot("second bounce"))
            },
        ];

        let queue: ID3D12CommandQueue = device
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
            .expect("a queue");
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
        let list: ID3D12GraphicsCommandList =
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).expect("a list");
        list.Close().expect("a closed list");
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
        let event = CreateEventW(None, false, false, None).expect("an event");
        let frequency = queue.GetTimestampFrequency().expect("a frequency") as f64;
        let stamps_n = (steps.len() * 2) as u32;
        let stamps: ID3D12QueryHeap = {
            let mut heap: Option<ID3D12QueryHeap> = None;
            device
                .CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: stamps_n, NodeMask: 0 }, &mut heap)
                .expect("a query heap");
            heap.expect("a query heap")
        };
        let back = buffer(device, D3D12_HEAP_TYPE_READBACK, u64::from(stamps_n) * 8, D3D12_RESOURCE_STATE_COPY_DEST);
        let mut submitted = 0u64;
        let mut submit = || {
            list.Close().expect("a closed list");
            queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().expect("a command list"))]);
            submitted += 1;
            queue.Signal(&fence, submitted).expect("a signal");
            fence.SetEventOnCompletion(submitted, event).expect("an event");
            WaitForSingleObject(event, INFINITE);
        };

        // Everything in: images to their states, the stand-in's buffers too.
        allocator.Reset().expect("a reset");
        list.Reset(&allocator, None).expect("a reset");
        let mut first = Vec::new();
        for image in &made {
            copy_in(&list, &upload, image);
            first.push(crate::host::transition(
                &image.resource,
                D3D12_RESOURCE_STATE_COPY_DEST,
                if image.written { D3D12_RESOURCE_STATE_UNORDERED_ACCESS } else { D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE },
            ));
        }
        list.ResourceBarrier(&first);
        submit();
        device.GetDeviceRemovedReason().expect("the card was lost");

        let uav_wait = D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() };
        // One step's dispatch, bound as `super::after` binds it.
        let record = |s: &Step| {
            if s.ext {
                list.SetComputeRootSignature(&pass.ext_root);
                list.SetComputeRoot32BitConstants(0, 16, s.words.as_ptr().cast(), 0);
                list.SetComputeRootDescriptorTable(1, at_gpu(s.t[0]));
                list.SetComputeRootDescriptorTable(2, at_gpu(s.t[1]));
                list.SetComputeRootDescriptorTable(3, at_gpu(s.t[2]));
                list.SetComputeRootDescriptorTable(4, at_gpu(s.u0));
                for (k, b) in [&pass.cells, &pass.points, &pass.stats, &pass.skies, &pass.extra].into_iter().enumerate() {
                    list.SetComputeRootUnorderedAccessView(5 + k as u32, b.GetGPUVirtualAddress());
                }
            } else {
                list.SetComputeRootSignature(&pass.root);
                list.SetComputeRoot32BitConstants(0, 16, s.words.as_ptr().cast(), 0);
                list.SetComputeRootDescriptorTable(1, at_gpu(s.t[0]));
                list.SetComputeRootDescriptorTable(2, at_gpu(s.u0));
                for (k, b) in [&pass.cells, &pass.points, &pass.stats, &pass.skies].into_iter().enumerate() {
                    list.SetComputeRootUnorderedAccessView(3 + k as u32, b.GetGPUVirtualAddress());
                }
                list.SetComputeRootDescriptorTable(7, at_gpu(s.t[1]));
            }
            list.SetPipelineState(&s.pso);
            list.Dispatch(s.groups[0], s.groups[1], s.groups[2]);
        };
        let mut frame = || -> Vec<f64> {
            allocator.Reset().expect("a reset");
            list.Reset(&allocator, None).expect("a reset");
            // What the passes wrote last frame back as it was (untimed).
            let written: Vec<&Image> = made.iter().filter(|i| i.written).collect();
            let to_copy: Vec<_> = written
                .iter()
                .map(|i| crate::host::transition(&i.resource, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_DEST))
                .collect();
            list.ResourceBarrier(&to_copy);
            for image in &written {
                copy_in(&list, &upload, image);
            }
            let to_uav: Vec<_> = written
                .iter()
                .map(|i| crate::host::transition(&i.resource, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS))
                .collect();
            list.ResourceBarrier(&to_uav);
            list.SetDescriptorHeaps(&[Some(heap.clone())]);
            for (i, s) in steps.iter().enumerate() {
                list.ResourceBarrier(std::slice::from_ref(&uav_wait));
                list.EndQuery(&stamps, D3D12_QUERY_TYPE_TIMESTAMP, (i * 2) as u32);
                record(s);
                list.ResourceBarrier(std::slice::from_ref(&uav_wait));
                list.EndQuery(&stamps, D3D12_QUERY_TYPE_TIMESTAMP, (i * 2 + 1) as u32);
            }
            list.ResolveQueryData(&stamps, D3D12_QUERY_TYPE_TIMESTAMP, 0, stamps_n, &back, 0);
            submit();
            device.GetDeviceRemovedReason().expect("the card was lost");
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data)).expect("the stamps");
            let t = std::slice::from_raw_parts(data.cast::<u64>(), stamps_n as usize);
            let ms = (0..steps.len()).map(|i| t[i * 2 + 1].saturating_sub(t[i * 2]) as f64 / frequency * 1e3).collect();
            back.Unmap(0, None);
            ms
        };
        for _ in 0..WARM {
            frame();
        }
        if check {
            // Each gather alone, after the frames: they read the cells, the
            // depth and the scale (`stats`) and write only the points and
            // the sky shares, so both see the same.
            let points = POINT_BYTES;
            let skies = u64::from(160u32 * 90) * 16;
            let back = buffer(device, D3D12_HEAP_TYPE_READBACK, 2 * (points + skies), D3D12_RESOURCE_STATE_COPY_DEST);
            let gathered = |name: &str, at: u64| {
                let s = steps.iter().find(|s| s.name.starts_with(name)).expect("a gather");
                allocator.Reset().expect("a reset");
                list.Reset(&allocator, None).expect("a reset");
                list.SetDescriptorHeaps(&[Some(heap.clone())]);
                record(s);
                list.ResourceBarrier(&[
                    crate::host::transition(&pass.points, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE),
                    crate::host::transition(&pass.skies, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE),
                ]);
                list.CopyBufferRegion(&back, at, &pass.points, 0, points);
                list.CopyBufferRegion(&back, at + points, &pass.skies, 0, skies);
            };
            gathered("gather (", 0);
            submit();
            gathered("gather_split", points + skies);
            submit();
            device.GetDeviceRemovedReason().expect("the card was lost");
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data)).expect("the gathers");
            let n = ((points + skies) / 4) as usize;
            let all = std::slice::from_raw_parts(data.cast::<f32>(), 2 * n);
            let (one, split) = all.split_at(n);
            // A thousandth of the two values, and a ten-thousandth besides
            // (the points' directions are differences that may be near 0).
            let worst = one
                .iter()
                .zip(split)
                .map(|(&a, &b)| {
                    assert!(a.is_finite() && b.is_finite(), "not a number: {a} against {b}");
                    f64::from((a - b).abs()) / (1e-3 * f64::from(a.abs() + b.abs()) + 1e-4)
                })
                .fold(0.0, f64::max);
            assert!(one.iter().any(|&v| v != 0.0), "the gather wrote nothing");
            back.Unmap(0, None);
            return Some(worst);
        }
        let runs: Vec<Vec<f64>> = (0..RUNS).map(|_| frame()).collect();
        let median = |i: usize| {
            let mut x: Vec<f64> = runs.iter().map(|r| r[i]).collect();
            x.sort_by(f64::total_cmp);
            x[x.len() / 2]
        };
        let scene = if indoors { "a room, the title's light almost black" } else { "a street out of doors" };
        eprintln!("stand-in passes on {adapter}, picture {w}x{h}, {scene}: medians of {RUNS} frames, each pass alone");
        let mut total = 0.0;
        for (i, s) in steps.iter().enumerate() {
            let ms = median(i);
            if s.in_game {
                total += ms;
            }
            let groups = s.groups[0] * s.groups[1] * s.groups[2];
            eprintln!("  {:<36} {ms:7.3} ms  {groups:>6} groups{}", s.name, if s.in_game { "" } else { "  (not in the sum)" });
        }
        eprintln!("  {:<36} {total:7.3} ms", "a gameplay frame's sum");
        drop(steps);
    }
    None
}
