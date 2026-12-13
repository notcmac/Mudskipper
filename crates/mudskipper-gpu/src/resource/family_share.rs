//! `MUD_TEX_FAMILY_SHARE` (on by default since 2026-12-13 (the user's fast
//! drive with the memory set: no collapse; the user: make what we have right
//! now default); `0` or `off` turns it off; A/B-able with `MUD_AB` naming
//! it): one host copy for a placed block texture the title views both in its
//! linear format and in its sRGB one.
//!
//! The title places views of the same memory, size and levels in BC1 UNORM
//! and in BC1 UNORM_SRGB (BC2, BC3 and BC7 likewise): the same blocks, read
//! without or with the sRGB curve. [`super::texture_at`] keys placed
//! textures by address and description, so each format was a resource of
//! its own with a host copy of its own: the texture census of drive C
//! (2026-12-11) counted 583 MB of BC1 and about 171 MB of BC7 held twice so.
//!
//! With the switch, such a description is keyed in its family's typeless
//! format ([`keyed`]): both formats find one resource, made in the typeless
//! format, so its host copy is typeless too (`super::host_desc` keeps the
//! format), and every view of it names its own typed format, as the title's
//! view does (`crate::descriptor::host`'s `fits` keeps a typed view of a
//! typeless texture): the same blocks, each view read as the title asked.
//! The card allows such copies and views: the device test below reads one
//! typeless copy (committed, placed in a heap, and reserved with tiles)
//! through both formats and finds the same texels as typed copies give.
//!
//! Only textures the title fills (no target, depth or unordered-access
//! flag), 2D, of one sample. A slot that showed one format and is written
//! with the other is another view still (`crate::descriptor::host`'s `kin`,
//! and the level moves', compare the title's own words): never the old
//! format shown for the new one. Kept apart from `super` (its file stays
//! under the size the asset policy allows).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// The switch.
pub(crate) const NAME: &str = "MUD_TEX_FAMILY_SHARE";

/// The block formats shared: typeless, linear, sRGB (BC1, BC2, BC3, BC7).
const FAMILIES: [(u32, u32, u32); 4] = [(70, 71, 72), (73, 74, 75), (76, 77, 78), (97, 98, 99)];

#[cfg(test)]
thread_local! {
    /// The switch as a test on this thread sets it ([`InTest`]).
    static IN_TEST: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// For tests: the switch set on this thread until dropped.
#[cfg(test)]
pub(crate) struct InTest;

#[cfg(test)]
impl InTest {
    pub(crate) fn set(on: bool) -> InTest {
        IN_TEST.with(|t| t.set(Some(on)));
        InTest
    }
}

#[cfg(test)]
impl Drop for InTest {
    fn drop(&mut self) {
        IN_TEST.with(|t| t.set(None));
    }
}

/// Whether it is on (`MUD_TEX_FAMILY_SHARE`; with `MUD_AB` naming it, on
/// and off phase by phase: resources made in one phase stay, the other
/// phase's descriptions find their own).
pub(crate) fn on() -> bool {
    #[cfg(test)]
    if let Some(on) = IN_TEST.with(std::cell::Cell::get) {
        return on;
    }
    static BIT: OnceLock<Result<bool, u32>> = OnceLock::new();
    let set = || on_of(std::env::var(NAME).ok().as_deref());
    match BIT.get_or_init(|| crate::ab::bit(NAME).map_or_else(|| Ok(set()), Err)) {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// [`on`] for the variable's text: on unless `0` or `off`. Mud's merge
/// (a5094fe) made it on by default; off by default again on 2026-12-12 at
/// the user's word; on by default since 2026-12-13 (the user's fast drive
/// with the memory set: no collapse; the user: make what we have right now
/// default).
fn on_of(value: Option<&str>) -> bool {
    crate::switch::on_unless_off(value)
}

/// The family of a placed texture of the description `desc` (as words) if
/// it is one shared: (typeless, linear, sRGB). Pure.
fn family_of(desc: &[u32; 14]) -> Option<(u32, u32, u32)> {
    const TEXTURE_2D: u32 = 3;
    // Target, depth, unordered access: textures the host writes.
    const HOST_WRITES: u32 = 0x7;
    let (dimension, format, samples, flags) = (desc[0], desc[8], desc[9], desc[12]);
    if dimension != TEXTURE_2D || samples > 1 || flags & HOST_WRITES != 0 {
        return None;
    }
    FAMILIES.iter().copied().find(|&(_, linear, srgb)| format == linear || format == srgb)
}

/// `desc` as the placed textures are keyed by it: in its family's typeless
/// format where shared, as given otherwise. Pure.
fn keyed_as(desc: &[u32; 14], share: bool) -> [u32; 14] {
    let mut key = *desc;
    if share && let Some((typeless, _, _)) = family_of(desc) {
        key[8] = typeless;
    }
    key
}

/// `desc` as [`super::texture_at`] keys it now ([`keyed_as`], with the
/// switch as it is now).
pub(crate) fn keyed(desc: &[u32; 14]) -> [u32; 14] {
    // (The switch looked at only for a shared format.)
    if family_of(desc).is_none() {
        return *desc;
    }
    keyed_as(desc, on())
}

/// The formats a shared resource was asked in, a bit each (linear 1, sRGB
/// 2), by resource, in shards by resource (the translating threads ask);
/// and since the start: shared resources made, those asked in both formats,
/// and the bytes those take in title memory.
static ASKED: [Mutex<Option<HashMap<usize, u8>>>; 16] = [const { Mutex::new(None) }; 16];
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Notes `bit` in a resource's `seen` formats: whether that made it both.
/// Pure.
fn note(seen: &mut u8, bit: u8) -> bool {
    let was = *seen;
    *seen |= bit;
    was != *seen && *seen == 3
}

/// [`super::texture_at`] found (or made) the shared `resource` for the
/// title's description `desc` (as asked, typed): counted. Not called on
/// the thread's quick path (a thread asks each description once there).
pub(crate) fn asked(resource: usize, desc: &[u32; 14]) {
    let Some((_, _, srgb)) = family_of(desc) else {
        return;
    };
    let bit = if desc[8] == srgb { 2 } else { 1 };
    let both = {
        let shard = (resource >> 6) % ASKED.len();
        let mut asked = ASKED[shard].lock().unwrap_or_else(|e| e.into_inner());
        let seen = asked.get_or_insert_with(HashMap::new).entry(resource).or_insert_with(|| {
            COUNTS[0].fetch_add(1, Relaxed);
            0
        });
        note(seen, bit)
    };
    if both {
        COUNTS[1].fetch_add(1, Relaxed);
        COUNTS[2].fetch_add(super::placed_bytes(desc).unwrap_or(0), Relaxed);
    }
}

/// Once a sweep: every 10 s, with the switch on, what it shared.
pub(crate) fn tick() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    if COUNTS[0].load(Relaxed) == 0 || !on() {
        return;
    }
    let now = crate::host::now_ms();
    if now.saturating_sub(LAST.load(Relaxed)) < 10_000 {
        return;
    }
    LAST.store(now, Relaxed);
    tracing::info!("{}", line());
}

/// What [`tick`] says.
fn line() -> String {
    let c: [u64; 3] = std::array::from_fn(|k| COUNTS[k].load(Relaxed));
    format!(
        "block textures in one typeless copy for both formats (MUD_TEX_FAMILY_SHARE), since the start: {} placed BC1/BC2/BC3/BC7 \
         textures kept typeless, {} of them viewed both linear and sRGB ({} MB of title memory: one host copy where there were two)",
        c[0],
        c[1],
        c[2] >> 20
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 256x256 BC7 texture of nine levels, as the title describes one.
    const BC7: [u32; 14] = [3, 0, 0, 0, 256, 0, 256, 0x9_0001, 98, 1, 0, 0x105, 0, 0];

    #[test]
    fn on_by_default_unless_zero_or_off() {
        // (on by default since 2026-12-13 (the user's fast drive with the memory set: no collapse; the user: make what we have right now default).)
        assert!(on_of(None) && on_of(Some("1")) && on_of(Some("")));
        assert!(!on_of(Some("0")) && !on_of(Some(" off ")));
    }

    #[test]
    fn linear_and_srgb_block_views_are_keyed_alike() {
        let mut srgb = BC7;
        srgb[8] = 99;
        assert_eq!(keyed_as(&BC7, true), keyed_as(&srgb, true));
        assert_eq!(keyed_as(&BC7, true)[8], 97);
        // Off: as given.
        assert_eq!(keyed_as(&BC7, false), BC7);
        assert_eq!(keyed_as(&srgb, false), srgb);
        for (typeless, linear, srgb) in FAMILIES {
            for format in [linear, srgb] {
                let mut d = BC7;
                d[8] = format;
                assert_eq!(keyed_as(&d, true)[8], typeless, "{format}");
                // Only the format changes.
                let mut back = keyed_as(&d, true);
                back[8] = format;
                assert_eq!(back, d);
            }
        }
    }

    #[test]
    fn only_block_textures_the_title_fills_are_shared() {
        // RGBA8 and its sRGB twin, BGRA8's, BC4, BC5, BC6H, a typeless one
        // (format, word 8); a target, depth, unordered access (flags, 12);
        // multisampled (9); a 3D texture, a buffer (dimension, 0).
        let cases = [28, 29, 87, 91, 80, 83, 95, 97].map(|f| (8, f)).into_iter().chain([(12, 1), (12, 2), (12, 4), (9, 4), (0, 4), (0, 1)]);
        for (word, value) in cases {
            let mut d = BC7;
            d[word] = value;
            assert_eq!(keyed_as(&d, true), d, "word {word} {value}");
        }
    }

    #[test]
    fn both_formats_are_counted_once() {
        let mut seen = 0;
        assert!(!note(&mut seen, 1));
        assert!(!note(&mut seen, 1));
        assert!(note(&mut seen, 2));
        assert!(!note(&mut seen, 2));
        assert!(!note(&mut seen, 1));
        let mut seen = 0;
        assert!(!note(&mut seen, 2));
        assert!(note(&mut seen, 1));
    }

    /// With the switch, a texture the title views in both BC7 formats is one
    /// resource, found by either description (as the level moves and the
    /// slot preparation look it up, `super::placed_known` and
    /// `super::texture_at_made`), one entry of the placed textures at its
    /// address (what `super::follow` walks), whose host copy is typeless;
    /// without it, two resources with typed copies, as before.
    #[test]
    fn both_formats_of_a_placed_texture_share_one_typeless_copy() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        if crate::host::host().is_none() || !super::super::held_only() {
            return;
        }
        let mut srgb = BC7;
        srgb[8] = 99;
        let len = (super::super::placed_bytes(&BC7).unwrap() as usize).next_multiple_of(64 << 10);
        // SAFETY: memory of our own that stays: one place shared, one not.
        let shared = unsafe { VirtualAlloc(std::ptr::null(), 2 * len, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as u64;
        let apart = shared + len as u64;
        let entries = |at: u64| {
            let map = super::super::PLACED_TEXTURES[super::super::placed_shard(at)].lock().unwrap();
            map.range((at, [0; 14])..=(at, [u32::MAX; 14])).count()
        };
        let format = |texture| {
            super::super::want_level(texture, 0);
            let copy = super::super::host_copy(texture).expect("a host copy");
            // SAFETY: a live texture.
            unsafe { copy.texture.GetDesc() }.Format.0
        };
        {
            let _on = InTest::set(true);
            let one = super::super::texture_at(shared, &srgb).unwrap();
            assert_eq!(super::super::texture_at(shared, &BC7), Some(one), "one resource for both formats");
            assert_eq!(super::super::placed_known(shared, &BC7), Some(one));
            assert_eq!(super::super::texture_at_made(shared, &srgb), Some(one));
            assert_eq!(entries(shared), 1);
            assert_eq!(format(one), 97, "the host copy is typeless");
        }
        let _off = InTest::set(false);
        let linear = super::super::texture_at(apart, &BC7).unwrap();
        let other = super::super::texture_at(apart, &srgb).unwrap();
        assert_ne!(linear, other);
        assert_eq!(entries(apart), 2);
        assert_eq!((format(linear), format(other)), (98, 99));
        // The shared one is not found with the switch off (an A/B phase
        // without it makes its own).
        assert_eq!(super::super::placed_known(shared, &BC7), None);
    }

    /// The card takes a typeless BC1, BC2, BC3 and BC7 texture (committed,
    /// placed in a heap, reserved with tiles mapped) and views of it in the
    /// linear and the sRGB format, and reads through them the very texels it
    /// reads through typed copies of the same blocks: the linear views alike,
    /// the sRGB views alike, the two unlike.
    #[test]
    fn typeless_block_copies_read_as_their_typed_twins_on_the_card() {
        let Some(host) = crate::host::host() else {
            eprintln!("skipping typeless block copies: no D3D12 device");
            return;
        };
        for (typeless, linear, srgb) in FAMILIES {
            let texels = card::read_through_views(&host.device, typeless, linear, srgb)
                .unwrap_or_else(|e| panic!("family {typeless}: {e}"));
            let [t_lin, t_srgb, lin, srg, p_lin, p_srgb, r_lin, r_srgb] = &texels[..] else {
                panic!("eight views read")
            };
            assert_eq!(t_lin, lin, "family {typeless}: the typeless copy read linear");
            assert_eq!(t_srgb, srg, "family {typeless}: the typeless copy read sRGB");
            assert_eq!(p_lin, lin, "family {typeless}: placed, linear");
            assert_eq!(p_srgb, srg, "family {typeless}: placed, sRGB");
            assert_eq!(r_lin, lin, "family {typeless}: reserved, linear");
            assert_eq!(r_srgb, srg, "family {typeless}: reserved, sRGB");
            assert_ne!(lin, srg, "family {typeless}: the sRGB view decodes otherwise");
            // SAFETY: plain query.
            assert!(unsafe { host.device.GetDeviceRemovedReason() }.is_ok());
        }
    }

    /// The card side of the device test: textures, views, one dispatch.
    mod card {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
        use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
        use windows::core::{Interface, Result, s};

        /// Texels a side; one level.
        const SIDE: u32 = 256;
        /// Texels read through each view: a thread each.
        const READ: usize = 64;

        const SHADER: &str = r#"
#define RS "DescriptorTable(SRV(t0, numDescriptors = 8)), UAV(u0)"
Texture2D<float4> views[8] : register(t0);
RWByteAddressBuffer words : register(u0);
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void main(uint3 id : SV_GroupThreadID) {
    int3 at = int3(id.x * 31 + 3, id.y * 29 + 5, 0);
    uint texel = id.y * 8 + id.x;
    [unroll] for (uint v = 0; v < 8; v++) {
        words.Store4((v * 64 + texel) * 16, asuint(views[v].Load(at)));
    }
}
"#;

        fn desc(format: u32, reserved: bool) -> D3D12_RESOURCE_DESC {
            D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(SIDE),
                Height: SIDE,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT(format as i32),
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: if reserved { D3D12_TEXTURE_LAYOUT_64KB_UNDEFINED_SWIZZLE } else { D3D12_TEXTURE_LAYOUT_UNKNOWN },
                ..Default::default()
            }
        }

        fn buffer(device: &ID3D12Device, kind: D3D12_HEAP_TYPE, bytes: u64, flags: D3D12_RESOURCE_FLAGS, state: D3D12_RESOURCE_STATES) -> Result<ID3D12Resource> {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: bytes,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_UNKNOWN,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: flags,
                ..Default::default()
            };
            let mut out: Option<ID3D12Resource> = None;
            // SAFETY: plain creation.
            unsafe {
                device.CreateCommittedResource(&D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() }, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut out)?;
            }
            out.ok_or_else(windows::core::Error::empty)
        }

        fn heap(device: &ID3D12Device, bytes: u64) -> Result<ID3D12Heap> {
            let mut out: Option<ID3D12Heap> = None;
            // SAFETY: plain creation.
            unsafe {
                device.CreateHeap(
                    &D3D12_HEAP_DESC {
                        SizeInBytes: bytes,
                        Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                        Alignment: 0,
                        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
                    },
                    &mut out,
                )?;
            }
            out.ok_or_else(windows::core::Error::empty)
        }

        /// What each of eight views reads at [`READ`] texels: the typeless
        /// committed copy as linear and as sRGB, a linear and an sRGB typed
        /// copy, the typeless placed copy and the typeless reserved copy each
        /// as linear and as sRGB. All filled with the same blocks.
        pub(super) fn read_through_views(device: &ID3D12Device, typeless: u32, linear: u32, srgb: u32) -> Result<Vec<Vec<[u32; 4]>>> {
            let code = crate::host::compile(SHADER, s!("main"), s!("cs_5_1"))?;
            // SAFETY: plain creation of objects of our own, used while they
            // live; one list run at a time and waited for.
            unsafe {
                let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })?;
                let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
                let root: ID3D12RootSignature = device.CreateRootSignature(0, &code)?;
                let pipeline: ID3D12PipelineState = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                    ..Default::default()
                })?;
                let made = |format: u32| -> Result<ID3D12Resource> {
                    let mut out: Option<ID3D12Resource> = None;
                    device.CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                        D3D12_HEAP_FLAG_NONE,
                        &desc(format, false),
                        D3D12_RESOURCE_STATE_COPY_DEST,
                        None,
                        &mut out,
                    )?;
                    out.ok_or_else(windows::core::Error::empty)
                };
                let committed = made(typeless)?;
                let typed = [made(linear)?, made(srgb)?];
                // Placed in a heap of its own.
                let info = device.GetResourceAllocationInfo(0, &[desc(typeless, false)]);
                let placed_heap = heap(device, info.SizeInBytes)?;
                let mut placed: Option<ID3D12Resource> = None;
                device.CreatePlacedResource(&placed_heap, 0, &desc(typeless, false), D3D12_RESOURCE_STATE_COPY_DEST, None, &mut placed)?;
                let placed = placed.ok_or_else(windows::core::Error::empty)?;
                // Reserved, every tile mapped in order.
                let mut reserved: Option<ID3D12Resource> = None;
                device.CreateReservedResource(&desc(typeless, true), D3D12_RESOURCE_STATE_COPY_DEST, None, &mut reserved)?;
                let reserved = reserved.ok_or_else(windows::core::Error::empty)?;
                let mut tiles = 0u32;
                device.GetResourceTiling(&reserved, Some(&raw mut tiles), None, None, None, 0, std::ptr::null_mut());
                let tile_heap = heap(device, u64::from(tiles) * 65_536)?;
                let at = D3D12_TILED_RESOURCE_COORDINATE::default();
                let size = D3D12_TILE_REGION_SIZE { NumTiles: tiles, ..Default::default() };
                let (flags, start, count) = ([D3D12_TILE_RANGE_FLAG_NONE], [0u32], [tiles]);
                queue.UpdateTileMappings(
                    &reserved,
                    1,
                    Some(&raw const at),
                    Some(&raw const size),
                    &tile_heap,
                    1,
                    Some(flags.as_ptr()),
                    Some(start.as_ptr()),
                    Some(count.as_ptr()),
                    D3D12_TILE_MAPPING_FLAG_NONE,
                );
                // The blocks: the same bytes for all.
                let mut layout = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
                let (mut rows, mut row, mut total) = (0u32, 0u64, 0u64);
                device.GetCopyableFootprints(&desc(typeless, false), 0, 1, 0, Some(&raw mut layout), Some(&raw mut rows), Some(&raw mut row), Some(&raw mut total));
                let upload = buffer(device, D3D12_HEAP_TYPE_UPLOAD, total, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ)?;
                let mut data = std::ptr::null_mut();
                upload.Map(0, None, Some(&mut data))?;
                let mut seed = 0x9E37_79B9_7F4A_7C15u64 ^ u64::from(typeless);
                for i in 0..total as usize {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    data.cast::<u8>().add(i).write(seed as u8);
                }
                upload.Unmap(0, None);
                let words = buffer(device, D3D12_HEAP_TYPE_DEFAULT, 8 * READ as u64 * 16, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)?;
                let back = buffer(device, D3D12_HEAP_TYPE_READBACK, 8 * READ as u64 * 16, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST)?;
                // The views, in [`read_through_views`]' order.
                let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 8,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })?;
                let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
                let first = views.GetCPUDescriptorHandleForHeapStart();
                let shown: [(&ID3D12Resource, u32); 8] = [
                    (&committed, linear),
                    (&committed, srgb),
                    (&typed[0], linear),
                    (&typed[1], srgb),
                    (&placed, linear),
                    (&placed, srgb),
                    (&reserved, linear),
                    (&reserved, srgb),
                ];
                for (i, (texture, format)) in shown.iter().enumerate() {
                    let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                        Format: DXGI_FORMAT(*format as i32),
                        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
                    };
                    device.CreateShaderResourceView(*texture, Some(&view), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: first.ptr + i * step });
                }
                let textures = [&committed, &typed[0], &typed[1], &placed, &reserved];
                for texture in textures {
                    let to = D3D12_TEXTURE_COPY_LOCATION {
                        pResource: std::mem::transmute_copy(texture),
                        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                    };
                    let from = D3D12_TEXTURE_COPY_LOCATION {
                        pResource: std::mem::transmute_copy(&upload),
                        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: layout },
                    };
                    list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
                }
                let barriers: Vec<_> = textures
                    .iter()
                    .map(|t| crate::host::transition(t, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE))
                    .collect();
                list.ResourceBarrier(&barriers);
                list.SetDescriptorHeaps(&[Some(views.clone())]);
                list.SetComputeRootSignature(&root);
                list.SetPipelineState(&pipeline);
                list.SetComputeRootDescriptorTable(0, views.GetGPUDescriptorHandleForHeapStart());
                list.SetComputeRootUnorderedAccessView(1, words.GetGPUVirtualAddress());
                list.Dispatch(1, 1, 1);
                list.ResourceBarrier(&[crate::host::transition(&words, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                list.CopyResource(&back, &words);
                list.Close()?;
                queue.ExecuteCommandLists(&[Some(list.cast()?)]);
                let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
                queue.Signal(&fence, 1)?;
                let event = CreateEventW(None, false, false, None)?;
                fence.SetEventOnCompletion(1, event)?;
                let waited = WaitForSingleObject(event, 10_000);
                let _ = CloseHandle(event);
                if waited.0 != 0 {
                    return Err(windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL));
                }
                device.GetDeviceRemovedReason()?;
                let mut data = std::ptr::null_mut();
                back.Map(0, None, Some(&mut data))?;
                let read = std::slice::from_raw_parts(data.cast::<[u32; 4]>(), 8 * READ).to_vec();
                back.Unmap(0, None);
                Ok(read.chunks(READ).map(<[[u32; 4]]>::to_vec).collect())
            }
        }
    }
}
