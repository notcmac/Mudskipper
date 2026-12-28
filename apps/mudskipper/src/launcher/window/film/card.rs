//! The opening film on the graphics card: Direct3D 11, drawn into a picture
//! of its own and read back, so the window shows it the way it shows
//! everything else. Nothing of it is left once the film is over.
//!
//! The passes and the camera are Tequila's (`launcher/src/logo3d.ts`,
//! recompdev, GPL-3.0-or-later), written anew for Direct3D. (2026-12-26.)

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{Error, PCSTR, Result, s, w};

use super::solid::{Solid, Vertex};
use super::{FISH_W, HEIGHT, REST_DIST, REST_PITCH, REST_YAW, SETTLED, WIDTH, ramp, smooth};

const SHADERS: &str = include_str!("film.hlsl");

/// What every shader is told, as `film.hlsl`'s `Film` has it.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Told {
    camera: [f32; 16],
    eye: [f32; 4],
    deep: f32,
    level: f32,
    front: f32,
    sweep: f32,
    dusk: f32,
    time: f32,
    dawn: f32,
    open: f32,
    pillow: [f32; 2],
    heart: [f32; 2],
    aspect: f32,
    shine: f32,
    keep: f32,
    spare: f32,
    piece: [f32; 4],
    sheet: [f32; 4],
    kind: [f32; 4],
    art: [f32; 4],
    ink: [f32; 4],
    walk: [f32; 4],
}

/// One solid and what is told of it.
pub(super) struct Piece {
    pub solid: Solid,
    /// Its middle: what its landing goes by.
    pub middle: [f32; 2],
    pub kind: [f32; 4],
}

/// Everything the film is made of, worked out before the card is asked for.
pub(super) struct Scene {
    /// The fish, then the name.
    pub pieces: [Piece; 2],
    /// The fish's picture: blue, green, red and opacity, multiplied in.
    pub picture: Vec<u8>,
    pub side: u32,
    /// Where the picture lies: its left, its top and its side.
    pub art: [f32; 4],
    /// The page's colour for the name.
    pub ink: [f32; 3],
}

/// Where a solid lands on the screen: its middle in pixels (y downwards) and
/// the pixels a unit takes, across and up.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Landing {
    pub middle: [f32; 2],
    pub scale: [f32; 2],
}

/// One moment of the film.
#[derive(Clone, Copy)]
pub(super) struct Moment {
    pub time: f32,
    /// How far the logo is on its way to the page, 0 to 1.
    pub fly: f32,
    /// How much of the studio is left, 1 to 0.
    pub open: f32,
    /// How much of the whole film is left, 1 to 0.
    pub keep: f32,
    pub landing: Option<[Landing; 2]>,
}

struct Mesh {
    vertices: ID3D11Buffer,
    sides: ID3D11Buffer,
    faces: ID3D11Buffer,
    counts: [u32; 2],
    slopes: ID3D11ShaderResourceView,
    middle: [f32; 2],
    kind: [f32; 4],
    sheet: [f32; 4],
}

/// A picture drawn into and read from.
struct Target {
    draw: ID3D11RenderTargetView,
    read: ID3D11ShaderResourceView,
    texture: ID3D11Texture2D,
    size: [u32; 2],
}

/// The pictures as large as the film.
struct Screen {
    size: [u32; 2],
    solid: ID3D11Texture2D,
    solid_draw: ID3D11RenderTargetView,
    depth: ID3D11DepthStencilView,
    logo: Target,
    lights: Target,
    halo: Vec<Target>,
    last: ID3D11Texture2D,
    last_draw: ID3D11RenderTargetView,
    back: ID3D11Texture2D,
}

pub(super) struct Card {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    told: ID3D11Buffer,
    sprites: ID3D11Buffer,
    solid_vs: ID3D11VertexShader,
    face_vs: ID3D11VertexShader,
    screen_vs: ID3D11VertexShader,
    sprite_vs: ID3D11VertexShader,
    mask_ps: ID3D11PixelShader,
    side_ps: ID3D11PixelShader,
    face_ps: ID3D11PixelShader,
    sprite_ps: ID3D11PixelShader,
    glow_ps: ID3D11PixelShader,
    final_ps: ID3D11PixelShader,
    solid_layout: ID3D11InputLayout,
    sprite_layout: ID3D11InputLayout,
    sampler: ID3D11SamplerState,
    raster: ID3D11RasterizerState,
    near: ID3D11DepthStencilState,
    mark: ID3D11DepthStencilState,
    marked: ID3D11DepthStencilState,
    none: ID3D11DepthStencilState,
    replace: ID3D11BlendState,
    add: ID3D11BlendState,
    unseen: ID3D11BlendState,
    meshes: Vec<Mesh>,
    ramp: ID3D11ShaderResourceView,
    picture: ID3D11ShaderResourceView,
    art: [f32; 4],
    ink: [f32; 3],
    screen: Option<Screen>,
}

fn made<T>(f: impl FnOnce(Option<*mut Option<T>>) -> Result<()>) -> Result<T> {
    let mut out = None;
    f(Some(&mut out))?;
    out.ok_or_else(Error::empty)
}

type Compile = unsafe extern "system" fn(*const u8, usize, PCSTR, *const u8, *const u8, PCSTR, PCSTR, u32, u32, *mut Option<ID3DBlob>, *mut Option<ID3DBlob>) -> windows::core::HRESULT;

/// Windows' own shader compiler, found as it is wanted: the launcher starts
/// without it.
fn compiler() -> Result<Compile> {
    // SAFETY: a system library by its plain name from the system's folder,
    // and its documented function as d3dcompiler.h gives it.
    unsafe {
        let library = LoadLibraryExW(w!("d3dcompiler_47.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
        let found = GetProcAddress(library, s!("D3DCompile")).ok_or_else(Error::from_thread)?;
        Ok(std::mem::transmute::<unsafe extern "system" fn() -> isize, Compile>(found))
    }
}

fn compiled(compile: Compile, entry: &str, target: PCSTR) -> Result<Vec<u8>> {
    let name = std::ffi::CString::new(entry).map_err(|_| Error::empty())?;
    let (mut code, mut said) = (None, None);
    // SAFETY: our own source and names, alive over the call.
    let done = unsafe { compile(SHADERS.as_ptr(), SHADERS.len(), s!("film.hlsl"), std::ptr::null(), std::ptr::null(), PCSTR(name.as_ptr().cast()), target, 0, 0, &mut code, &mut said) };
    let bytes = |b: ID3DBlob| {
        // SAFETY: the blob's own bytes, copied while it lives.
        unsafe { std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize()).to_vec() }
    };
    if done.is_err() {
        let why = said.map(bytes).unwrap_or_default();
        return Err(Error::new(done, format!("{entry}: {}", String::from_utf8_lossy(&why))));
    }
    code.map(bytes).ok_or_else(Error::empty)
}

fn buffer(device: &ID3D11Device, bytes: &[u8], usage: D3D11_USAGE, bind: D3D11_BIND_FLAG) -> Result<ID3D11Buffer> {
    let dynamic = usage == D3D11_USAGE_DYNAMIC;
    let desc = D3D11_BUFFER_DESC { ByteWidth: bytes.len() as u32, Usage: usage, BindFlags: bind.0 as u32, CPUAccessFlags: if dynamic { D3D11_CPU_ACCESS_WRITE.0 as u32 } else { 0 }, ..Default::default() };
    let data = D3D11_SUBRESOURCE_DATA { pSysMem: bytes.as_ptr().cast(), ..Default::default() };
    // SAFETY: a filled description and bytes that live over the call.
    made(|out| unsafe { device.CreateBuffer(&desc, Some(&data), out) })
}

/// The bytes of plain numbers.
fn raw<T: Copy>(items: &[T]) -> &[u8] {
    // SAFETY: only used on `repr(C)` numbers without gaps.
    unsafe { std::slice::from_raw_parts(items.as_ptr().cast(), size_of_val(items)) }
}

struct Kind {
    format: DXGI_FORMAT,
    levels: u32,
    samples: u32,
    bind: i32,
    usage: D3D11_USAGE,
}

fn texture(device: &ID3D11Device, [width, height]: [u32; 2], k: &Kind, data: Option<(&[u8], u32)>) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: k.levels,
        ArraySize: 1,
        Format: k.format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: k.samples, Quality: 0 },
        Usage: k.usage,
        BindFlags: k.bind as u32,
        CPUAccessFlags: if k.usage == D3D11_USAGE_STAGING { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
        MiscFlags: if k.levels != 1 { D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32 } else { 0 },
    };
    let first = data.map(|(bytes, pitch)| D3D11_SUBRESOURCE_DATA { pSysMem: bytes.as_ptr().cast(), SysMemPitch: pitch, SysMemSlicePitch: 0 });
    // SAFETY: a filled description and, where given, the rows it names.
    made(|out| unsafe { device.CreateTexture2D(&desc, first.as_ref().map(std::ptr::from_ref), out) })
}

const READ: i32 = D3D11_BIND_SHADER_RESOURCE.0;
const DRAW: i32 = D3D11_BIND_RENDER_TARGET.0;

fn target(device: &ID3D11Device, size: [u32; 2], levels: u32) -> Result<Target> {
    let texture = texture(device, size, &Kind { format: DXGI_FORMAT_R8G8B8A8_UNORM, levels, samples: 1, bind: READ | DRAW, usage: D3D11_USAGE_DEFAULT }, None)?;
    // SAFETY: views of our own texture.
    unsafe {
        let draw = made(|out| device.CreateRenderTargetView(&texture, None, out))?;
        let read = made(|out| device.CreateShaderResourceView(&texture, None, out))?;
        Ok(Target { draw, read, texture, size })
    }
}

/// The dusk the name's chrome shows, by the distance to the horizon: the sky
/// over it, then the water under it (Mudskipper's own colours).
fn dusk() -> Vec<u8> {
    const MOST: f32 = 240.0;
    const ABOVE: [(f32, u32); 10] = [(0.0, 0xfff1ea), (5.0, 0xffe6dc), (12.0, 0xffcfc2), (20.0, 0xffaea8), (30.0, 0xf88ab2), (42.0, 0xc768b8), (62.0, 0x7d4fae), (96.0, 0x43307f), (150.0, 0x20184b), (MOST, 0x0f0c29)];
    const BELOW: [(f32, u32); 11] = [(0.0, 0x2a1240), (4.0, 0x2a1240), (9.0, 0x4d1d62), (16.0, 0x8d2b7a), (24.0, 0xd8467f), (34.0, 0xff7d66), (46.0, 0xffae7c), (64.0, 0xffdcc2), (100.0, 0xf4b3a2), (160.0, 0x8a4478), (MOST, 0x1c1030)];
    let mut out = vec![255u8; 256 * 2 * 4];
    for (row, stops) in [&ABOVE[..], &BELOW[..]].into_iter().enumerate() {
        for i in 0..256 {
            let d = i as f32 / 255.0 * MOST;
            let at = stops.iter().rposition(|(from, _)| *from <= d).unwrap_or(0).min(stops.len() - 2);
            let ((from, a), (to, b)) = (stops[at], stops[at + 1]);
            let f = ((d - from) / (to - from)).clamp(0.0, 1.0);
            for c in 0..3 {
                let part = |v: u32| (v >> (16 - 8 * c) & 255) as f32;
                out[(row * 256 + i) * 4 + c] = (part(a) + (part(b) - part(a)) * f).round() as u8;
            }
        }
    }
    out
}

impl Card {
    /// The film on the first card of the PC (`soft`: worked out by the
    /// processor in its place, for a test on a PC without one).
    pub(super) fn new(scene: &Scene, soft: bool) -> Result<Card> {
        // Compiled beside each other: together they take most of the time.
        let compile = compiler()?;
        let entries: [(&str, PCSTR); 10] = [
            ("solid_vs", s!("vs_5_0")),
            ("face_vs", s!("vs_5_0")),
            ("screen_vs", s!("vs_5_0")),
            ("sprite_vs", s!("vs_5_0")),
            ("mask_ps", s!("ps_5_0")),
            ("side_ps", s!("ps_5_0")),
            ("face_ps", s!("ps_5_0")),
            ("sprite_ps", s!("ps_5_0")),
            ("glow_ps", s!("ps_5_0")),
            ("final_ps", s!("ps_5_0")),
        ];
        let codes: Vec<Result<Vec<u8>>> = std::thread::scope(|scope| {
            let works: Vec<_> = entries
                .iter()
                .map(|(entry, target)| {
                    let (entry, target) = (*entry, target.0 as usize);
                    scope.spawn(move || compiled(compile, entry, PCSTR(target as *const u8)))
                })
                .collect();
            works.into_iter().map(|w| w.join().unwrap_or_else(|_| Err(Error::empty()))).collect()
        });
        let codes: Vec<Vec<u8>> = codes.into_iter().collect::<Result<_>>()?;

        let (mut device, mut context) = (None, None);
        let driver = if soft { D3D_DRIVER_TYPE_WARP } else { D3D_DRIVER_TYPE_HARDWARE };
        // SAFETY: Direct3D's calls on objects made here, with descriptions
        // and bytes that live over each call.
        unsafe {
            D3D11CreateDevice(None, driver, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, Some(&[D3D_FEATURE_LEVEL_11_0]), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context))?;
            let (device, context): (ID3D11Device, ID3D11DeviceContext) = (device.ok_or_else(Error::empty)?, context.ok_or_else(Error::empty)?);
            let vs = |i: usize| made(|out| device.CreateVertexShader(&codes[i], None, out));
            let ps = |i: usize| made(|out| device.CreatePixelShader(&codes[i], None, out));
            let element = |name: PCSTR, format, offset, each| D3D11_INPUT_ELEMENT_DESC {
                SemanticName: name,
                Format: format,
                AlignedByteOffset: offset,
                InputSlotClass: if each { D3D11_INPUT_PER_INSTANCE_DATA } else { D3D11_INPUT_PER_VERTEX_DATA },
                InstanceDataStepRate: u32::from(each),
                ..Default::default()
            };
            let solid_layout = made(|out| device.CreateInputLayout(&[element(s!("PLACE"), DXGI_FORMAT_R32G32B32_FLOAT, 0, false), element(s!("NORMAL"), DXGI_FORMAT_R32G32B32A32_FLOAT, 12, false)], &codes[0], out))?;
            let sprite_layout = made(|out| device.CreateInputLayout(&[element(s!("BOX"), DXGI_FORMAT_R32G32B32A32_FLOAT, 0, true), element(s!("INK"), DXGI_FORMAT_R32G32B32A32_FLOAT, 16, true)], &codes[3], out))?;
            let clamp = D3D11_TEXTURE_ADDRESS_CLAMP;
            let sampler = made(|out| device.CreateSamplerState(&D3D11_SAMPLER_DESC { Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR, AddressU: clamp, AddressV: clamp, AddressW: clamp, MaxLOD: f32::MAX, ..Default::default() }, out))?;
            let raster = made(|out| device.CreateRasterizerState(&D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, DepthClipEnable: true.into(), MultisampleEnable: true.into(), ..Default::default() }, out))?;
            let depth = |on: bool, stencil: Option<(D3D11_COMPARISON_FUNC, D3D11_STENCIL_OP)>| {
                let (func, op) = stencil.unwrap_or((D3D11_COMPARISON_ALWAYS, D3D11_STENCIL_OP_KEEP));
                let face = D3D11_DEPTH_STENCILOP_DESC { StencilFailOp: D3D11_STENCIL_OP_KEEP, StencilDepthFailOp: op, StencilPassOp: op, StencilFunc: func };
                let desc = D3D11_DEPTH_STENCIL_DESC {
                    DepthEnable: on.into(),
                    DepthWriteMask: if on { D3D11_DEPTH_WRITE_MASK_ALL } else { D3D11_DEPTH_WRITE_MASK_ZERO },
                    DepthFunc: D3D11_COMPARISON_LESS_EQUAL,
                    StencilEnable: stencil.is_some().into(),
                    StencilReadMask: 1,
                    StencilWriteMask: 1,
                    FrontFace: face,
                    BackFace: face,
                };
                made(|out| device.CreateDepthStencilState(&desc, out))
            };
            let blend = |on: bool, mask: u8| {
                let one = D3D11_RENDER_TARGET_BLEND_DESC {
                    BlendEnable: on.into(),
                    SrcBlend: D3D11_BLEND_ONE,
                    DestBlend: if on { D3D11_BLEND_ONE } else { D3D11_BLEND_ZERO },
                    BlendOp: D3D11_BLEND_OP_ADD,
                    SrcBlendAlpha: D3D11_BLEND_ONE,
                    DestBlendAlpha: if on { D3D11_BLEND_ONE } else { D3D11_BLEND_ZERO },
                    BlendOpAlpha: D3D11_BLEND_OP_ADD,
                    RenderTargetWriteMask: mask,
                };
                let mut desc = D3D11_BLEND_DESC::default();
                desc.RenderTarget[0] = one;
                made(|out| device.CreateBlendState(&desc, out))
            };
            let still = |format, levels, bind| Kind { format, levels, samples: 1, bind, usage: D3D11_USAGE_DEFAULT };
            let view = |t: &ID3D11Texture2D| made(|out| device.CreateShaderResourceView(t, None, out));
            let ramp = view(&texture(&device, [256, 2], &still(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, 1, READ), Some((&dusk(), 256 * 4)))?)?;
            // The fish's picture with its smaller sizes, or it would glitter.
            let art = texture(&device, [scene.side; 2], &still(DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, 0, READ | DRAW), None)?;
            context.UpdateSubresource(&art, 0, None, scene.picture.as_ptr().cast(), scene.side * 4, 0);
            let picture = view(&art)?;
            context.GenerateMips(&picture);
            let mut meshes = Vec::new();
            for p in &scene.pieces {
                let slopes: Vec<[i16; 2]> = p.solid.slopes.iter().map(|s| s.map(|v| ((v / 2.0).clamp(-1.0, 1.0) * 32767.0) as i16)).collect();
                let [w, h] = p.solid.cells.map(|c| c as u32);
                let sheet = texture(&device, [w, h], &still(DXGI_FORMAT_R16G16_SNORM, 1, READ), Some((raw(&slopes), w * 4)))?;
                let index = |list: &[u32]| buffer(&device, raw(list), D3D11_USAGE_IMMUTABLE, D3D11_BIND_INDEX_BUFFER);
                meshes.push(Mesh {
                    vertices: buffer(&device, raw(&p.solid.vertices), D3D11_USAGE_IMMUTABLE, D3D11_BIND_VERTEX_BUFFER)?,
                    sides: index(&p.solid.sides)?,
                    faces: index(&p.solid.faces)?,
                    counts: [p.solid.sides.len() as u32, p.solid.faces.len() as u32],
                    slopes: view(&sheet)?,
                    middle: p.middle,
                    kind: p.kind,
                    sheet: p.solid.sheet,
                });
            }
            Ok(Card {
                told: buffer(&device, raw(&[Told::default()]), D3D11_USAGE_DYNAMIC, D3D11_BIND_CONSTANT_BUFFER)?,
                sprites: buffer(&device, &[0; 24 * 32], D3D11_USAGE_DYNAMIC, D3D11_BIND_VERTEX_BUFFER)?,
                solid_vs: vs(0)?,
                face_vs: vs(1)?,
                screen_vs: vs(2)?,
                sprite_vs: vs(3)?,
                mask_ps: ps(4)?,
                side_ps: ps(5)?,
                face_ps: ps(6)?,
                sprite_ps: ps(7)?,
                glow_ps: ps(8)?,
                final_ps: ps(9)?,
                solid_layout,
                sprite_layout,
                sampler,
                raster,
                near: depth(true, None)?,
                // Every outline flips the pixels it goes round; what is left
                // odd is face, and is even again once it is drawn.
                mark: depth(false, Some((D3D11_COMPARISON_ALWAYS, D3D11_STENCIL_OP_INVERT)))?,
                marked: depth(true, Some((D3D11_COMPARISON_EQUAL, D3D11_STENCIL_OP_ZERO)))?,
                none: depth(false, None)?,
                replace: blend(false, 15)?,
                add: blend(true, 15)?,
                unseen: blend(false, 0)?,
                meshes,
                ramp,
                picture,
                art: scene.art,
                ink: scene.ink,
                screen: None,
                device,
                context,
            })
        }
    }

    fn fit(&mut self, size: [u32; 2]) -> Result<()> {
        if self.screen.as_ref().is_some_and(|s| s.size == size) {
            return Ok(());
        }
        self.screen = None;
        let d = &self.device;
        let [w, h] = size;
        let samples = 4;
        // The logo is drawn larger than the screen where there is room.
        let extra = (2560.0 * 1440.0 / (w * h) as f32).sqrt().clamp(1.0, 2.0);
        let large = [w, h].map(|v| (v as f32 * extra).round() as u32);
        let solid = texture(d, large, &Kind { format: DXGI_FORMAT_R8G8B8A8_UNORM, levels: 1, samples, bind: DRAW, usage: D3D11_USAGE_DEFAULT }, None)?;
        let deep = texture(d, large, &Kind { format: DXGI_FORMAT_D24_UNORM_S8_UINT, levels: 1, samples, bind: D3D11_BIND_DEPTH_STENCIL.0, usage: D3D11_USAGE_DEFAULT }, None)?;
        let last = texture(d, size, &Kind { format: DXGI_FORMAT_B8G8R8A8_UNORM, levels: 1, samples: 1, bind: DRAW, usage: D3D11_USAGE_DEFAULT }, None)?;
        let back = texture(d, size, &Kind { format: DXGI_FORMAT_B8G8R8A8_UNORM, levels: 1, samples: 1, bind: 0, usage: D3D11_USAGE_STAGING }, None)?;
        // SAFETY: views of the textures made just now.
        let (solid_draw, depth, last_draw) = unsafe {
            (
                made(|out| d.CreateRenderTargetView(&solid, None, out))?,
                made(|out| d.CreateDepthStencilView(&deep, None, out))?,
                made(|out| d.CreateRenderTargetView(&last, None, out))?,
            )
        };
        let halo = (0..4).map(|i| target(d, [(w >> (i + 2)).max(2), (h >> (i + 2)).max(2)], 1)).collect::<Result<Vec<_>>>()?;
        self.screen = Some(Screen { size, solid, solid_draw, depth, logo: target(d, large, 0)?, lights: target(d, [w.div_ceil(2), h.div_ceil(2)], 1)?, halo, last, last_draw, back });
        Ok(())
    }

    fn write<T: Copy>(&self, to: &ID3D11Buffer, items: &[T]) -> Result<()> {
        let mut at = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: our own dynamic buffer, at least as large as `items`.
        unsafe {
            self.context.Map(to, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut at))?;
            std::ptr::copy_nonoverlapping(items.as_ptr().cast::<u8>(), at.pData.cast(), size_of_val(items));
            self.context.Unmap(to, 0);
        }
        Ok(())
    }

    /// Draws into `view` from now on.
    fn aim(&self, view: &ID3D11RenderTargetView, depth: Option<&ID3D11DepthStencilView>, [w, h]: [u32; 2]) {
        // SAFETY: our own views; nothing read is still bound.
        unsafe {
            self.context.PSSetShaderResources(0, Some(&[None, None, None]));
            self.context.OMSetRenderTargets(Some(&[Some(view.clone())]), depth);
            self.context.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: w as f32, Height: h as f32, MaxDepth: 1.0, ..Default::default() }]));
        }
    }

    fn sprites(&self, list: &[[f32; 8]]) -> Result<()> {
        if list.is_empty() {
            return Ok(());
        }
        self.write(&self.sprites, list)?;
        // SAFETY: our own objects, bound for one draw.
        unsafe {
            let c = &self.context;
            c.IASetInputLayout(&self.sprite_layout);
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            c.IASetVertexBuffers(0, 1, Some(&Some(self.sprites.clone())), Some(&32), Some(&0));
            c.VSSetShader(&self.sprite_vs, None);
            c.PSSetShader(&self.sprite_ps, None);
            c.OMSetDepthStencilState(&self.none, 0);
            c.OMSetBlendState(&self.add, None, u32::MAX);
            c.DrawInstanced(4, list.len() as u32, 0, 0);
            c.OMSetBlendState(&self.replace, None, u32::MAX);
        }
        Ok(())
    }

    /// The film at one moment, `size` pixels large: blue, green, red and
    /// opacity, multiplied in, into `out`.
    pub(super) fn draw(&mut self, m: &Moment, size: [u32; 2], out: &mut Vec<u32>) -> Result<()> {
        self.fit(size)?;
        let Some(screen) = &self.screen else { return Err(Error::empty()) };
        let [w, h] = size.map(|v| v as f32);
        let shot = Shot::at(m.time, w, h);
        let time = m.time;
        let rest = smooth(SETTLED - 0.5, SETTLED + 0.1, time);
        let mix = |a: f32, b: f32, f: f32| a + (b - a) * f;
        let mut told = Told {
            camera: shot.camera,
            eye: [shot.eye[0], shot.eye[1], shot.eye[2], 0.0],
            deep: mix(1.7, 1.0, smooth(0.2, 1.0, shot.x)),
            level: m.fly,
            front: mix(-430.0, 560.0, smooth(-0.40, 0.60, time)),
            sweep: mix(-420.0, 460.0, smooth(SETTLED - 0.35, SETTLED + 0.4, time)),
            dusk: 1.0 - rest * 0.85,
            time,
            dawn: smooth(-0.3, 0.7, time),
            open: m.open,
            pillow: [mix(0.07, -0.006, rest), mix(0.08, 0.042, rest)],
            heart: [shot.middle[0] / w, shot.middle[1] / h],
            aspect: w / h,
            shine: mix(0.75, 0.0, m.fly),
            keep: m.keep,
            art: self.art,
            ink: [self.ink[0], self.ink[1], self.ink[2], 1.0],
            piece: [1.0, 1.0, 0.0, 0.0],
            ..Default::default()
        };
        let places: Vec<[f32; 4]> = self.meshes.iter().enumerate().map(|(i, mesh)| shot.landing(mesh.middle, m.landing.map(|l| l[i]), m.fly, w, h)).collect();
        // SAFETY: Direct3D's calls on our own objects, every one bound
        // before it is used.
        unsafe {
            let c = &self.context;
            c.RSSetState(&self.raster);
            c.VSSetConstantBuffers(0, Some(&[Some(self.told.clone())]));
            c.PSSetConstantBuffers(0, Some(&[Some(self.told.clone())]));
            c.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            c.OMSetBlendState(&self.replace, None, u32::MAX);

            // 1. The solids: their sides, then their faces.
            self.aim(&screen.solid_draw, Some(&screen.depth), screen.logo.size);
            c.ClearRenderTargetView(&screen.solid_draw, &[0.0; 4]);
            c.ClearDepthStencilView(&screen.depth, (D3D11_CLEAR_DEPTH.0 | D3D11_CLEAR_STENCIL.0) as u32, 1.0, 0);
            for (mesh, place) in self.meshes.iter().zip(&places) {
                told.piece = *place;
                told.kind = mesh.kind;
                told.sheet = mesh.sheet;
                self.write(&self.told, &[told])?;
                c.PSSetShaderResources(0, Some(&[Some(self.ramp.clone()), Some(mesh.slopes.clone()), Some(self.picture.clone())]));
                c.IASetInputLayout(&self.solid_layout);
                c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                c.IASetVertexBuffers(0, 1, Some(&Some(mesh.vertices.clone())), Some(&(size_of::<Vertex>() as u32)), Some(&0));
                c.VSSetShader(&self.solid_vs, None);
                c.PSSetShader(&self.side_ps, None);
                c.OMSetDepthStencilState(&self.near, 0);
                c.IASetIndexBuffer(&mesh.sides, DXGI_FORMAT_R32_UINT, 0);
                c.DrawIndexed(mesh.counts[0], 0, 0);
                c.PSSetShader(&self.mask_ps, None);
                c.OMSetDepthStencilState(&self.mark, 1);
                c.OMSetBlendState(&self.unseen, None, u32::MAX);
                c.IASetIndexBuffer(&mesh.faces, DXGI_FORMAT_R32_UINT, 0);
                c.DrawIndexed(mesh.counts[1], 0, 0);
                c.OMSetBlendState(&self.replace, None, u32::MAX);
                c.IASetInputLayout(None);
                c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
                c.VSSetShader(&self.face_vs, None);
                c.PSSetShader(&self.face_ps, None);
                c.OMSetDepthStencilState(&self.marked, 1);
                c.Draw(4, 0);
            }
            c.ResolveSubresource(&screen.logo.texture, 0, &screen.solid, 0, DXGI_FORMAT_R8G8B8A8_UNORM);
            c.GenerateMips(&screen.logo.read);

            // 2. The lights out of focus.
            self.aim(&screen.lights.draw, None, screen.lights.size);
            c.ClearRenderTargetView(&screen.lights.draw, &[0.0; 4]);
            if m.open > 0.0 {
                self.sprites(&shot.discs(time, told.dawn, told.heart, told.aspect))?;
            }

            // 3. The glow of the highlights.
            c.VSSetShader(&self.screen_vs, None);
            c.PSSetShader(&self.glow_ps, None);
            c.IASetInputLayout(None);
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.OMSetDepthStencilState(&self.none, 0);
            let pass = |to: &Target, from: &ID3D11ShaderResourceView, step: f32, mode: f32, told: &mut Told| -> Result<()> {
                self.aim(&to.draw, None, to.size);
                told.walk = [step / to.size[0] as f32, step / to.size[1] as f32, mode, 0.0];
                self.write(&self.told, &[*told])?;
                c.PSSetShaderResources(0, Some(&[Some(from.clone())]));
                c.Draw(3, 0);
                Ok(())
            };
            for i in 0..screen.halo.len() {
                let from = if i == 0 { &screen.logo.read } else { &screen.halo[i - 1].read };
                pass(&screen.halo[i], from, if i == 0 { 2.0 } else { 1.0 }, if i == 0 { 0.0 } else { 1.0 }, &mut told)?;
            }
            c.OMSetBlendState(&self.add, None, u32::MAX);
            for i in (1..screen.halo.len()).rev() {
                let from = &screen.halo[i];
                let step = screen.halo[i - 1].size[0] as f32 / from.size[0] as f32;
                pass(&screen.halo[i - 1], &from.read, step, 2.0, &mut told)?;
            }
            c.OMSetBlendState(&self.replace, None, u32::MAX);

            // 4. Everything together.
            self.aim(&screen.last_draw, None, size);
            self.write(&self.told, &[told])?;
            c.PSSetShader(&self.final_ps, None);
            c.PSSetShaderResources(0, Some(&[Some(screen.logo.read.clone()), Some(screen.lights.read.clone()), Some(screen.halo[0].read.clone())]));
            c.Draw(3, 0);

            // 5. Three stars on the metal.
            self.sprites(&shot.stars(time, m.fly, m.keep, places[0], w, h))?;

            // 6. Back to the window.
            c.CopyResource(&screen.back, &screen.last);
            let mut at = D3D11_MAPPED_SUBRESOURCE::default();
            c.Map(&screen.back, 0, D3D11_MAP_READ, 0, Some(&mut at))?;
            let across = size[0] as usize;
            out.clear();
            out.reserve(across * size[1] as usize);
            for y in 0..size[1] as usize {
                out.extend_from_slice(std::slice::from_raw_parts(at.pData.cast::<u8>().add(y * at.RowPitch as usize).cast::<u32>(), across));
            }
            c.Unmap(&screen.back, 0);
        }
        Ok(())
    }
}

/// A few lights far out of focus round the logo: their place from its middle
/// and radius in heights of the window, how far they slide as the camera
/// comes round (behind the logo with it, close to the lens against it), their
/// strength and colour.
const DISCS: [[f32; 6]; 9] = [
    [-0.74, 0.25, 0.046, 0.34, 0.17, 1.0],
    [-0.6, -0.3, 0.026, 0.3, 0.2, 2.0],
    [-0.52, 0.36, 0.017, 0.26, 0.2, 0.0],
    [0.62, 0.3, 0.03, 0.3, 0.2, 0.0],
    [0.77, 0.03, 0.042, 0.36, 0.16, 2.0],
    [0.57, -0.34, 0.021, 0.26, 0.2, 1.0],
    [0.18, -0.41, 0.015, 0.22, 0.18, 2.0],
    [-0.87, -0.12, 0.085, -0.22, 0.08, 2.0],
    [0.88, -0.25, 0.1, -0.26, 0.08, 1.0],
];
const DISC_INKS: [[f32; 3]; 3] = [[1.0, 0.45, 0.66], [0.66, 0.42, 1.0], [1.0, 0.60, 0.36]];
/// The stars: their place, their size and when they flash.
const STARS: [[f32; 4]; 3] = [[-117.0, 108.0, 1.0, 0.86], [-58.0, 104.0, 0.62, 0.96], [177.0, 98.0, 0.9, 1.08]];

/// How wide the fish is at first, in widths of the window, and its middle's height in the logo.
const FILLS: f32 = 1.12;
const FISH_MIDDLE: f32 = 34.0;

/// The camera at one moment.
struct Shot {
    camera: [f32; 16],
    eye: [f32; 3],
    /// How far it has come round, 0 to 1.
    x: f32,
    yaw: f32,
    /// The logo's middle on the screen (y upwards) and the pixels a unit takes.
    middle: [f32; 2],
    scale: f32,
}

impl Shot {
    /// The fish is wider than the window at first; the camera comes round from the left while the logo
    /// zooms into its place, then stands.
    fn at(time: f32, w: f32, h: f32) -> Shot {
        let mix = |a: f32, b: f32, f: f32| a + (b - a) * f;
        let x = ramp(0.0, SETTLED, time);
        let settle = mix(x * x * (3.0 - 2.0 * x), 1.0 - (1.0 - x).powi(3), 0.3);
        let yaw = mix(-0.66, REST_YAW, settle);
        let pitch = mix(-0.045, REST_PITCH, smooth(0.1, 1.0, x));
        let roll = mix(-0.075, 0.0, settle);
        let dist = mix(760.0, REST_DIST, settle);
        // 0: the camera looks at the logo; 1: straight ahead, as a picture is.
        let shift = smooth(0.35, 1.0, x);
        let rest = (w * 0.50 / WIDTH).min(h * 0.46 / HEIGHT);
        // (A moment to be seen, then off with a push, and softly in.)
        let y = ramp(0.08, SETTLED, time);
        let zoomed = mix(y * y * (3.0 - 2.0 * y), 1.0 - (1.0 - y).powi(4), 0.55);
        let scale = rest * ((w * FILLS / FISH_W / rest).max(1.0).ln() * (1.0 - zoomed)).exp();
        // The fish's own middle is the window's while it fills it.
        let middle = [w * 0.5, mix(h * 0.5 - FISH_MIDDLE * scale, h * 0.56, zoomed)];

        let eye = [dist * yaw.sin() * pitch.cos(), dist * pitch.sin(), dist * yaw.cos() * pitch.cos()];
        let (sy, cy) = (yaw * (1.0 - shift)).sin_cos();
        let (sp, cp) = (pitch * (1.0 - shift)).sin_cos();
        let (sr, cr) = roll.sin_cos();
        let right = [cy * cr - sy * sp * sr, cp * sr, -sy * cr - cy * sp * sr];
        let up = [-sy * sp * cr - cy * sr, cp * cr, -cy * sp * cr + sy * sr];
        let back = [sy * cp, sp, cy * cp];
        let dot = |v: [f32; 3]| v[0] * eye[0] + v[1] * eye[1] + v[2] * eye[2];
        let depth = dot(back);
        let (move_x, move_y) = (-dot(right), -dot(up));
        let (zoom_x, zoom_y) = (2.0 * scale * depth / w, 2.0 * scale * depth / h);
        let off_x = 2.0 * (middle[0] - scale * move_x) / w - 1.0;
        let off_y = 2.0 * (middle[1] - scale * move_y) / h - 1.0;
        // (Direct3D's depth goes from 0 to 1.)
        let (near, far) = ((depth - 700.0).max(20.0), depth + 900.0);
        let za = far / (far - near);
        let zb = -far * near / (far - near);
        let mut camera = [0.0; 16];
        for i in 0..3 {
            camera[i * 4] = zoom_x * right[i] - off_x * back[i];
            camera[i * 4 + 1] = zoom_y * up[i] - off_y * back[i];
            camera[i * 4 + 2] = -za * back[i];
            camera[i * 4 + 3] = -back[i];
        }
        camera[12] = zoom_x * move_x + off_x * depth;
        camera[13] = zoom_y * move_y + off_y * depth;
        camera[14] = za * depth + zb;
        camera[15] = depth;
        Shot { camera, eye, x, yaw, middle, scale }
    }

    /// Where a point of the logo is on the screen, -1 to 1.
    fn project(&self, [x, y, z]: [f32; 3]) -> [f32; 2] {
        let c = &self.camera;
        let part = |i: usize| c[i] * x + c[i + 4] * y + c[i + 8] * z + c[i + 12];
        [part(0) / part(3), part(1) / part(3)]
    }

    /// A solid's own size and place on the screen on its way to `landing`:
    /// what its places there are multiplied by, and what is added.
    fn landing(&self, middle: [f32; 2], landing: Option<Landing>, fly: f32, w: f32, h: f32) -> [f32; 4] {
        let Some(l) = landing.filter(|_| fly > 0.0) else { return [1.0, 1.0, 0.0, 0.0] };
        let from = self.project([middle[0], middle[1], 0.0]);
        let to = [2.0 * l.middle[0] / w - 1.0, 1.0 - 2.0 * l.middle[1] / h];
        let k = l.scale.map(|s| ((s / self.scale).ln() * fly).exp());
        let at = [0, 1].map(|i| from[i] + (to[i] - from[i]) * fly - k[i] * from[i]);
        [k[0], k[1], at[0], at[1]]
    }

    fn discs(&self, time: f32, dawn: f32, heart: [f32; 2], aspect: f32) -> Vec<[f32; 8]> {
        DISCS
            .iter()
            .map(|&[px, py, size, slide, strength, ink]| {
                let pulse = (0.86 + 0.14 * (time * 1.4 + px * 31.0).sin()) * dawn * strength;
                let [r, g, b] = DISC_INKS[ink as usize].map(|c| c * pulse);
                [
                    (heart[0] + (px + (self.yaw - REST_YAW) * slide) / aspect) * 2.0 - 1.0,
                    (heart[1] + py + (time * 0.6 + px * 9.0).sin() * 0.006) * 2.0 - 1.0,
                    size * 2.0 / aspect,
                    size * 2.0,
                    r,
                    g,
                    b,
                    0.9,
                ]
            })
            .collect()
    }

    fn stars(&self, time: f32, fly: f32, keep: f32, place: [f32; 4], w: f32, h: f32) -> Vec<[f32; 8]> {
        STARS
            .iter()
            .filter_map(|&[px, py, size, when]| {
                let since = time - when;
                let flash = smooth(0.0, 0.1, since) * (0.34 + 0.66 * (-(since - 0.1).max(0.0) * 4.2).exp()) * (1.0 - smooth(0.4, 1.0, fly)) * keep;
                (flash > 0.01).then(|| {
                    let at = self.project([px, py, 1.0]);
                    let reach = self.scale * 120.0 * size * (0.7 + 0.5 * flash);
                    [at[0] * place[0] + place[2], at[1] * place[1] + place[3], reach * 2.0 / w, reach * 2.0 / h, flash, flash * 0.92, flash * 0.90, -1.0]
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// At rest the logo's face is the flat picture, and at the end of its way
    /// each solid stands exactly on its place on the page.
    #[test]
    fn the_camera_ends_on_the_picture_and_the_solids_on_the_page() {
        let (w, h) = (1260.0, 760.0);
        let shot = Shot::at(SETTLED, w, h);
        for p in [[0.0, 0.0], [150.0, 80.0], [-190.0, -110.0]] {
            let at = shot.project([p[0], p[1], 0.0]);
            let want = [2.0 * (shot.middle[0] + p[0] * shot.scale) / w - 1.0, 2.0 * (shot.middle[1] + p[1] * shot.scale) / h - 1.0];
            assert!((at[0] - want[0]).abs() < 1e-3 && (at[1] - want[1]).abs() < 1e-3, "{at:?} {want:?}");
        }
        let l = Landing { middle: [700.0, 300.0], scale: [0.7, 0.75] };
        let middle = [0.0, 35.0];
        let k = shot.landing(middle, Some(l), 1.0, w, h);
        let at = shot.project([100.0, 55.0, 0.0]);
        let on = [(at[0] * k[0] + k[2] + 1.0) / 2.0 * w, (1.0 - at[1] * k[1] - k[3]) / 2.0 * h];
        assert!((on[0] - (700.0 + 100.0 * 0.7)).abs() < 0.05 && (on[1] - (300.0 - 20.0 * 0.75)).abs() < 0.05, "{on:?}");
        assert_eq!(shot.landing(middle, None, 0.5, w, h), [1.0, 1.0, 0.0, 0.0]);
    }

    /// The numbers told to the card lie as the shader reads them.
    #[test]
    fn what_is_told_is_as_long_as_the_shader_reads() {
        assert_eq!(size_of::<Told>(), 64 + 16 * 11);
        assert_eq!(size_of::<Vertex>(), 28);
    }
}
