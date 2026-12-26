//! Host copies of the title's textures beside the statements that fill
//! them (`crate::texevents`, `crate::mips`): what the host GPU writes into
//! them by a copy or resolve ([`host_written`]), the copy that brings a
//! view the title placed in another format up to date with the texture the
//! host writes in its memory ([`alias`]), and the detiling the statements
//! use ([`detile_into`]).
//!
//! A texture the title fills gets its bytes only at a statement of the
//! title's or a copy on the card; until the first, its host copy holds
//! zeros. Nothing reads title memory at a use. Diagnostics count a use of
//! such a texture that neither has reached ([`used`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
// From vodka (skuza-oss/vodka, GPL-3.0-or-later) fb9c548: the formats
// [`typeless_family`] groups (2026-12-10).
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::host::{HostList, host};
use crate::object::This;

macro_rules! once {
    ($($arg:tt)*) => {{
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!($($arg)*));
    }};
}

/// One part of a [`Through`]: its layout in the written texture's format,
/// then in the read one's.
type AliasPart = (
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
);

/// The buffer a texture the host writes is copied through into the texture
/// of a view the title placed in its memory in another format
/// ([`alias`]): every level of every layer as each of the two formats lays
/// it out for a copy (the same bytes: the texels are as wide), the written
/// texture's layout first.
struct Through {
    buffer: ID3D12Resource,
    written: D3D12_RESOURCE_DESC,
    read: D3D12_RESOURCE_DESC,
    parts: Vec<AliasPart>,
}

/// Levels times layers of a texture of `d` (a volume's slices are one part).
fn alias_parts(d: &D3D12_RESOURCE_DESC) -> u32 {
    let layers = if d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D {
        1
    } else {
        u32::from(d.DepthOrArraySize)
    };
    u32::from(d.MipLevels) * layers
}

/// Whether the cached [`Through`] descriptions still match the current
/// source (`written`) and view (`read`) textures.
fn through_fits(
    cached_written: &D3D12_RESOURCE_DESC,
    cached_read: &D3D12_RESOURCE_DESC,
    written: &D3D12_RESOURCE_DESC,
    read: &D3D12_RESOURCE_DESC,
) -> bool {
    cached_written == written && cached_read == read
}

/// Since the start: alias layouts rebuilt because the textures they were made
/// for changed ([`through_fits`]).
static THROUGH_STALE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The most levels times layers [`alias`] copies (a cube of nine levels).
const ALIAS_PARTS: u32 = 54;

// SAFETY: a device-local buffer only lists record copies with.
unsafe impl Send for Through {}
// SAFETY: as above.
unsafe impl Sync for Through {}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) fb9c548: whether
/// [`alias`] copies texture to texture with one `CopyResource` where the
/// two textures have the same shape and formats of one typeless family, in
/// place of two copies through a buffer (`CMAC_ALIAS_DIRECT`, on unless
/// `0`/`off`/`false`/`no`, as vodka). The texels are copied bit for bit
/// either way (2026-12-10).
fn alias_direct() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("CMAC_ALIAS_DIRECT")
            .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
            .unwrap_or(true)
    })
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) fb9c548: the typeless
/// family of `f` among the formats a copy may cast between (one family, one
/// texel layout), `None` for one not listed (2026-12-10).
fn typeless_family(f: DXGI_FORMAT) -> Option<u8> {
    match f {
        DXGI_FORMAT_R32G32B32A32_TYPELESS
        | DXGI_FORMAT_R32G32B32A32_FLOAT
        | DXGI_FORMAT_R32G32B32A32_UINT
        | DXGI_FORMAT_R32G32B32A32_SINT => Some(1),
        DXGI_FORMAT_R32G32B32_TYPELESS
        | DXGI_FORMAT_R32G32B32_FLOAT
        | DXGI_FORMAT_R32G32B32_UINT
        | DXGI_FORMAT_R32G32B32_SINT => Some(2),
        DXGI_FORMAT_R16G16B16A16_TYPELESS
        | DXGI_FORMAT_R16G16B16A16_FLOAT
        | DXGI_FORMAT_R16G16B16A16_UNORM
        | DXGI_FORMAT_R16G16B16A16_UINT
        | DXGI_FORMAT_R16G16B16A16_SNORM
        | DXGI_FORMAT_R16G16B16A16_SINT => Some(3),
        DXGI_FORMAT_R32G32_TYPELESS | DXGI_FORMAT_R32G32_FLOAT | DXGI_FORMAT_R32G32_UINT | DXGI_FORMAT_R32G32_SINT => {
            Some(4)
        }
        DXGI_FORMAT_R10G10B10A2_TYPELESS | DXGI_FORMAT_R10G10B10A2_UNORM | DXGI_FORMAT_R10G10B10A2_UINT => Some(5),
        DXGI_FORMAT_R8G8B8A8_TYPELESS
        | DXGI_FORMAT_R8G8B8A8_UNORM
        | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB
        | DXGI_FORMAT_R8G8B8A8_UINT
        | DXGI_FORMAT_R8G8B8A8_SNORM
        | DXGI_FORMAT_R8G8B8A8_SINT => Some(6),
        DXGI_FORMAT_R16G16_TYPELESS
        | DXGI_FORMAT_R16G16_FLOAT
        | DXGI_FORMAT_R16G16_UNORM
        | DXGI_FORMAT_R16G16_UINT
        | DXGI_FORMAT_R16G16_SNORM
        | DXGI_FORMAT_R16G16_SINT => Some(7),
        DXGI_FORMAT_R32_TYPELESS
        | DXGI_FORMAT_D32_FLOAT
        | DXGI_FORMAT_R32_FLOAT
        | DXGI_FORMAT_R32_UINT
        | DXGI_FORMAT_R32_SINT => Some(8),
        DXGI_FORMAT_R8G8_TYPELESS
        | DXGI_FORMAT_R8G8_UNORM
        | DXGI_FORMAT_R8G8_UINT
        | DXGI_FORMAT_R8G8_SNORM
        | DXGI_FORMAT_R8G8_SINT => Some(9),
        DXGI_FORMAT_R16_TYPELESS
        | DXGI_FORMAT_R16_FLOAT
        | DXGI_FORMAT_D16_UNORM
        | DXGI_FORMAT_R16_UNORM
        | DXGI_FORMAT_R16_UINT
        | DXGI_FORMAT_R16_SNORM
        | DXGI_FORMAT_R16_SINT => Some(10),
        DXGI_FORMAT_R8_TYPELESS
        | DXGI_FORMAT_R8_UNORM
        | DXGI_FORMAT_R8_UINT
        | DXGI_FORMAT_R8_SNORM
        | DXGI_FORMAT_R8_SINT => Some(11),
        DXGI_FORMAT_B8G8R8A8_TYPELESS | DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => Some(12),
        DXGI_FORMAT_BC1_TYPELESS | DXGI_FORMAT_BC1_UNORM | DXGI_FORMAT_BC1_UNORM_SRGB => Some(13),
        DXGI_FORMAT_BC2_TYPELESS | DXGI_FORMAT_BC2_UNORM | DXGI_FORMAT_BC2_UNORM_SRGB => Some(14),
        DXGI_FORMAT_BC3_TYPELESS | DXGI_FORMAT_BC3_UNORM | DXGI_FORMAT_BC3_UNORM_SRGB => Some(15),
        DXGI_FORMAT_BC4_TYPELESS | DXGI_FORMAT_BC4_UNORM | DXGI_FORMAT_BC4_SNORM => Some(16),
        DXGI_FORMAT_BC5_TYPELESS | DXGI_FORMAT_BC5_UNORM | DXGI_FORMAT_BC5_SNORM => Some(17),
        DXGI_FORMAT_BC6H_TYPELESS | DXGI_FORMAT_BC6H_UF16 | DXGI_FORMAT_BC6H_SF16 => Some(18),
        DXGI_FORMAT_BC7_TYPELESS | DXGI_FORMAT_BC7_UNORM | DXGI_FORMAT_BC7_UNORM_SRGB => Some(19),
        _ => None,
    }
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) fb9c548: whether one
/// `CopyResource` copies `a` into `b`: one shape, sample count and layout,
/// and one format or formats of one family. Ours: no depth texture on
/// either side (those keep the copies through a buffer, whose rules for a
/// depth texture are known to hold here) (2026-12-10).
fn direct_copy_compatible(a: &D3D12_RESOURCE_DESC, b: &D3D12_RESOURCE_DESC) -> bool {
    a.Dimension == b.Dimension
        && a.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER
        && a.Width == b.Width
        && a.Height == b.Height
        && a.DepthOrArraySize == b.DepthOrArraySize
        && a.MipLevels == b.MipLevels
        && a.SampleDesc.Count == b.SampleDesc.Count
        && a.SampleDesc.Quality == b.SampleDesc.Quality
        && a.Layout == b.Layout
        && ((a.Flags | b.Flags) & D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL).0 == 0
        && (a.Format == b.Format || typeless_family(a.Format).is_some_and(|fa| typeless_family(b.Format) == Some(fa)))
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) fb9c548: how [`alias`]
/// copies a placed view's texture: by one `CopyResource`, or through a
/// buffer (2026-12-10).
///
/// 2026-12-11 (round 3 upstream sync): upstream #1998 (egemego, 5345a1c9)
/// keeps with a cached layout the two descriptions it was made for and makes
/// it again when the textures at that place change ([`through_fits`]). The
/// one-copy plan keeps them too, so the same check finds it stale: a
/// `CopyResource` between textures that no longer share a shape is not
/// recorded.
enum AliasPlan {
    Direct { written: D3D12_RESOURCE_DESC, read: D3D12_RESOURCE_DESC },
    Through(Through),
}

impl AliasPlan {
    /// The source's (written) and the view's (read) descriptions the plan
    /// was made for.
    fn made_for(&self) -> (&D3D12_RESOURCE_DESC, &D3D12_RESOURCE_DESC) {
        match self {
            Self::Direct { written, read } => (written, read),
            Self::Through(through) => (&through.written, &through.read),
        }
    }

    /// Whether the plan still holds for these textures (upstream #1998's
    /// `Through::fits`, for both kinds; 2026-12-11).
    fn fits(&self, written: &D3D12_RESOURCE_DESC, read: &D3D12_RESOURCE_DESC) -> bool {
        let (made_written, made_read) = self.made_for();
        through_fits(made_written, made_read, written, read)
    }

    /// The copies the plan makes: one, or one a part each way.
    fn parts(&self) -> usize {
        match self {
            Self::Direct { .. } => 1,
            Self::Through(through) => through.parts.len(),
        }
    }
}

/// The copy plans of [`alias`], by the placed view's texture. (From vodka
/// (skuza-oss/vodka, GPL-3.0-or-later) fb9c548: plans in place of buffers
/// only, 2026-12-10.)
static THROUGH: Mutex<Option<HashMap<usize, Arc<AliasPlan>>>> = Mutex::new(None);

/// Brings `placed`, the texture of a view the title placed in the memory
/// of `source` in another format (`crate::resource::alias_of`), up to date
/// with what the host wrote to `source`: the texels of every level and
/// layer are copied as they are, through a buffer (the host copies between
/// two formats of one texel width in no other way). Recorded the first time
/// the list reads the view and again whenever the list used `source` in
/// another way since (wrote it). False if the copy cannot be made: the view
/// shows what `placed`'s own host copy holds.
pub(crate) fn alias(list: &HostList, placed: This, source: This) -> bool {
    let (Some(to), Some(from)) = (
        crate::resource::host_resource(placed),
        crate::resource::host_resource(source),
    ) else {
        return false;
    };
    let Some(host) = host() else { return false };
    // SAFETY: live textures.
    let (of_from, of_to) = unsafe { (from.GetDesc(), to.GetDesc()) };
    let plan = 'plan: {
        let mut map = THROUGH.lock().unwrap_or_else(|e| e.into_inner());
        let map = map.get_or_insert_with(HashMap::new);
        let stale = match map.get(&(placed as usize)) {
            Some(through) if through.fits(&of_from, &of_to) => None,
            Some(_) => map.remove(&(placed as usize)),
            None => None,
        };
        if let Some(stale) = stale {
            let n = THROUGH_STALE.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            if n <= 8 || n.is_power_of_two() {
                tracing::debug!(
                    times = n,
                    view = ?placed,
                    texture = ?source,
                    parts = stale.parts(),
                    made_for = ?(stale.made_for().0.Format.0, stale.made_for().1.Format.0),
                    formats_now = ?(of_from.Format.0, of_to.Format.0),
                    parts_now = ?(alias_parts(&of_from), alias_parts(&of_to)),
                    "alias copies: cached layouts no longer match source/view textures; rebuilding"
                );
            }
        }
        match map.get(&(placed as usize)) {
            Some(plan) => plan.clone(),
            None => {
                // From vodka (skuza-oss/vodka, GPL-3.0-or-later) fb9c548:
                // one `CopyResource` where it copies the same bits
                // (`CMAC_ALIAS_DIRECT`) (2026-12-10).
                if alias_direct() && direct_copy_compatible(&of_from, &of_to) {
                    tracing::debug!(
                        view = ?placed,
                        texture = ?source,
                        width = of_from.Width,
                        height = of_from.Height,
                        written_as = of_from.Format.0,
                        read_as = of_to.Format.0,
                        "alias copies: copied texture to texture in one copy (CMAC_ALIAS_DIRECT)"
                    );
                    let plan = Arc::new(AliasPlan::Direct { written: of_from, read: of_to });
                    map.insert(placed as usize, plan.clone());
                    break 'plan plan;
                }
                let parts = alias_parts(&of_from);
                if parts == 0 || parts > ALIAS_PARTS || parts != alias_parts(&of_to) {
                    return false;
                }
                let mut rows = [(); 2]
                    .map(|()| vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); parts as usize]);
                let mut bytes = [0u64; 2];
                // SAFETY: plain queries; the out pointers are ours and
                // hold `parts` layouts each.
                unsafe {
                    host.device.GetCopyableFootprints(
                        &of_from,
                        0,
                        parts,
                        0,
                        Some(rows[0].as_mut_ptr()),
                        None,
                        None,
                        Some(&mut bytes[0]),
                    );
                    host.device.GetCopyableFootprints(
                        &of_to,
                        0,
                        parts,
                        0,
                        Some(rows[1].as_mut_ptr()),
                        None,
                        None,
                        Some(&mut bytes[1]),
                    );
                }
                let alike = rows[0].iter().zip(&rows[1]).all(|(a, b)| {
                    let (fa, fb) = (a.Footprint, b.Footprint);
                    a.Offset == b.Offset
                        && (fa.Width, fa.Height, fa.Depth, fa.RowPitch)
                            == (fb.Width, fb.Height, fb.Depth, fb.RowPitch)
                });
                if bytes[0] == 0 || bytes[0] != bytes[1] || !alike {
                    return false;
                }
                let Some(buffer) = host.uav_buffer(crate::hostmem::Pool::Textures, bytes[0]) else {
                    return false;
                };
                crate::host::name(&buffer, || {
                    format!(
                        "alias copy {}x{} f{} to f{}",
                        of_from.Width, of_from.Height, of_from.Format.0, of_to.Format.0
                    )
                });
                tracing::debug!(
                    view = ?placed,
                    texture = ?source,
                    width = of_from.Width,
                    height = of_from.Height,
                    parts,
                    written_as = of_from.Format.0,
                    read_as = of_to.Format.0,
                    "alias copies: a view placed in the memory of a texture the host writes, in another format, is read from that texture by a copy on the host"
                );
                let [of_written, of_read] = rows;
                let plan = Arc::new(AliasPlan::Through(Through {
                    buffer,
                    written: of_from,
                    read: of_to,
                    parts: of_written.into_iter().zip(of_read).collect(),
                }));
                map.insert(placed as usize, plan.clone());
                plan
            }
        }
    };
    alias_copy(list, placed, source, from, to, &plan)
}

/// Whether [`alias_writes`] brackets the alias copies (`CMAC_ALIAS_BARRIERS`, on unless
/// `0`/`off`; vodka 0.8.0 ships them on).
fn alias_barriers() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        !matches!(std::env::var("CMAC_ALIAS_BARRIERS").as_deref().map(str::trim), Ok("0" | "off" | "false"))
    })
}

/// From vodka 0.8.0 (skuza-oss/vodka, GPL-3.0-or-later, 613d1d9), adapted from
/// recompdev/tequila 49973e7 (GPL-3.0), ka1qux/clancy-larp adae0edb and nerofrizzy 86cb4e1;
/// 2026-12-19. Even the first alias copy can follow a shader read of the view's texture in
/// another list of the same `ExecuteCommandLists` batch, and its write can stay in a cache the
/// next shader read does not see (NVIDIA's and AMD's L2): blocks of stale texels, the
/// "blocky" squares. Orders reads before the write (WAR) and publishes the write to later
/// shader reads (RAW), all subresources, in the common layout, so the view's layout is as it was.
fn alias_writes(mut record: impl FnMut(D3D12_TEXTURE_BARRIER), write: impl FnOnce()) {
    let barrier = |before, after, src, dst| D3D12_TEXTURE_BARRIER {
        SyncBefore: before,
        SyncAfter: after,
        AccessBefore: src,
        AccessAfter: dst,
        LayoutBefore: D3D12_BARRIER_LAYOUT_COMMON,
        LayoutAfter: D3D12_BARRIER_LAYOUT_COMMON,
        Subresources: D3D12_BARRIER_SUBRESOURCE_RANGE { IndexOrFirstMipLevel: u32::MAX, ..Default::default() },
        Flags: D3D12_TEXTURE_BARRIER_FLAG_NONE,
        ..Default::default()
    };
    let shader = D3D12_BARRIER_SYNC_ALL_SHADING;
    let read = D3D12_BARRIER_ACCESS_SHADER_RESOURCE;
    let copy = D3D12_BARRIER_SYNC_COPY;
    let dest = D3D12_BARRIER_ACCESS_COPY_DEST;
    record(barrier(shader, copy, read, dest));
    write();
    record(barrier(copy, shader, dest, read));
}

/// [`alias_writes`] around `write` into `to` in `list` while [`alias_barriers`], else `write`.
fn alias_written(list: &HostList, to: &ID3D12Resource, write: impl FnOnce()) {
    if !alias_barriers() {
        write();
        return;
    }
    let record = |mut barrier: D3D12_TEXTURE_BARRIER| {
        // SAFETY: the barrier borrows the live destination through the call; its
        // ManuallyDrop field never releases the pointer.
        barrier.pResource = unsafe { std::mem::transmute_copy(to) };
        let group = D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_TEXTURE,
            NumBarriers: 1,
            Anonymous: D3D12_BARRIER_GROUP_0 { pTextureBarriers: &barrier },
        };
        // SAFETY: an open list; the group and the barrier live for the call.
        unsafe { list.list.list7().Barrier(&[group]) };
    };
    alias_writes(record, write);
}

/// [`alias`]'s copy by `plan`, once there is one. (From vodka
/// (skuza-oss/vodka, GPL-3.0-or-later) fb9c548: split out of [`alias`] so
/// the one-copy plan records its copy, 2026-12-10.)
fn alias_copy(
    list: &HostList,
    placed: This,
    source: This,
    from: &ID3D12Resource,
    to: &ID3D12Resource,
    plan: &AliasPlan,
) -> bool {
    const COPY_DEST: u32 = 0x400;
    const COPY_SOURCE: u32 = 0x800;
    let first = list.first_use(placed as usize);
    // Copied at the list's first use of the view and again after a write
    // of the source in the list (its last use is then another than this
    // read). The copy stands where the title reads the view: the source in
    // a layout shaders read it in, which holds a copy's read
    // (`crate::barriers`); the view's own texture is one the title does
    // not track, in the common layout, which holds the copy's write.
    let written = crate::resource::host_side(source).is_some_and(|(copy, _)| list.uses(source, &copy, COPY_SOURCE));
    if !first && !written {
        return true;
    }
    crate::list::uses(list, placed, COPY_DEST);
    // (Speed plan sc-gpu-08 step 1, CMAC_AMD_TERMINAL_KEEP on AMD: an alias view's copy source
    // keeps its terminal entries widened. Off: one load.)
    crate::amd_speed::barrier_tally::terminal_keep::layer_reads(from);
    if crate::rtstate::on() {
        use windows::core::Interface;
        crate::rtstate::layer_use(from.as_raw() as usize, COPY_SOURCE);
        crate::rtstate::layer_use(to.as_raw() as usize, COPY_DEST);
    }
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) fb9c548: one copy of
    // the whole texture, in the same states the copies through the buffer
    // need (the source readable by a copy, the view's texture in the
    // common layout) (2026-12-10).
    let through = match plan {
        AliasPlan::Direct { .. } => {
            crate::formatviews::add(crate::formatviews::N::Copies, 1);
            #[cfg(feature = "diagnostics")]
            list.note_op(|| format!("alias copy of {source:?} into {placed:?} in one copy"));
            // SAFETY: an open list and live textures of one shape and
            // format family (`direct_copy_compatible`).
            alias_written(list, to, || unsafe { list.list.CopyResource(to, from) });
            return true;
        }
        AliasPlan::Through(through) => through,
    };
    let part = |texture: &ID3D12Resource, index: usize| D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: a borrowed pointer the location never releases.
        pResource: unsafe { std::mem::transmute_copy(texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: index as u32,
        },
    };
    crate::formatviews::add(crate::formatviews::N::Copies, 1);
    #[cfg(feature = "diagnostics")]
    list.note_op(|| format!("alias copy of {source:?} into {placed:?}"));
    let buffer = &through.buffer;
    let rows = |row: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT| D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: as above.
        pResource: unsafe { std::mem::transmute_copy(buffer) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: *row,
        },
    };
    let (common, read, written) = (
        D3D12_RESOURCE_STATE_COMMON,
        D3D12_RESOURCE_STATE_COPY_SOURCE,
        D3D12_RESOURCE_STATE_COPY_DEST,
    );
    // The timing run's slowest programs: what this copy moves.
    #[cfg(feature = "diagnostics")]
    if crate::host::timing_run()
        && let Some(key) = crate::copystat::where_wanted("alias copy")
    {
        let side = |t: &ID3D12Resource| {
            // SAFETY: a live resource.
            let d = unsafe { t.GetDesc() };
            format!(
                "{}x{}x{} mips {} f{} {}",
                d.Width,
                d.Height,
                d.DepthOrArraySize,
                d.MipLevels,
                d.Format.0,
                crate::host::heap_kind(t)
            )
        };
        // SAFETY: a live buffer.
        let bytes = unsafe { buffer.GetDesc() }.Width;
        crate::copystat::where_note(
            key,
            format!(
                "from {source:?} ({}) through a buffer of {bytes:#x} bytes ({}) into {placed:?} ({}): two texture copies \
                 of {} parts, {}",
                side(from),
                crate::host::heap_kind(buffer),
                side(to),
                through.parts.len(),
                if first { "the list's first read of the view" } else { "the source was used another way since the last copy" }
            ),
        );
    }
    // SAFETY: an open list and live resources; the buffer is as big as
    // the footprints and rests in the common state between copies.
    unsafe {
        list.list
            .ResourceBarrier(&[crate::host::transition(buffer, common, written)]);
        for (index, (of_written, _)) in through.parts.iter().enumerate() {
            list.list
                .CopyTextureRegion(&rows(of_written), 0, 0, 0, &part(from, index), None);
        }
        list.list
            .ResourceBarrier(&[crate::host::transition(buffer, written, read)]);
    }
    // SAFETY: the buffer is readable now and each footprint is its part's.
    alias_written(list, to, || unsafe {
        for (index, (_, of_read)) in through.parts.iter().enumerate() {
            list.list
                .CopyTextureRegion(&part(to, index), 0, 0, 0, &rows(of_read), None);
        }
    });
    // SAFETY: the buffer back to the common state before its next use.
    unsafe {
        list.list
            .ResourceBarrier(&[crate::host::transition(buffer, read, common)]);
    }
    list.keep(buffer);
    true
}

/// A host copy or resolve writes `resource`: its contents are on the host,
/// not in title memory, which stays as it was (a flag on the resource,
/// `crate::resource::host_wrote`).
pub(crate) fn host_written(resource: This) {
    let new = crate::resource::note_host_written(resource);
    // Diagnostics: where its title memory is, for placed views
    // the title reads that memory through ([`placed_in_host_written`]).
    if new && let Some((at, desc)) = crate::resource::texture_memory(resource) {
        // SAFETY: 56 bytes in the description's layout.
        let words = unsafe { std::ptr::from_ref(&desc).cast::<[u32; 14]>().read_unaligned() };
        let bytes = crate::resource::placed_bytes(&words).unwrap_or(0);
        if !at.is_null() && bytes > 0 {
            HOST_WRITTEN_AT
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(at as u64, (bytes, words[4], words[6], words[7], words[8], resource as usize));
        }
    }
}

/// The title memory of textures the host copied into, by address: bytes
/// and description words 4, 6, 7 and 8 (width, height, layers and levels,
/// format).
static HOST_WRITTEN_AT: Mutex<std::collections::BTreeMap<u64, (u64, u32, u32, u32, u32, usize)>> =
    Mutex::new(std::collections::BTreeMap::new());

/// A texture the title placed at `address` (description words `desc`) was
/// made: says so (the first 200) if it lies in the memory of a texture the host
/// copied into ([`host_written`]). Its own host copy is not where the copy
/// wrote: the copied texels are on the card in the other texture, and only
/// [`alias`] brings them to this view.
pub(crate) fn placed_in_host_written(address: u64, desc: &[u32; 14]) {
    let hit = {
        let map = HOST_WRITTEN_AT.lock().unwrap_or_else(|e| e.into_inner());
        map.range(..=address)
            .next_back()
            .filter(|(at, d)| address < **at + d.0)
            .map(|(at, d)| (*at, *d))
    };
    if let Some((at, (bytes, width, height, layers_levels, format, _))) = hit {
        static SAID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        if SAID.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 200 {
            tracing::debug!(
                view_address = format_args!("{address:#x}"),
                view_offset = address - at,
                view_width = desc[4],
                view_height = desc[6],
                view_layers_levels = format_args!("{:#x}", desc[7]),
                view_format = desc[8],
                copied_address = format_args!("{at:#x}"),
                copied_bytes = bytes,
                copied_width = width,
                copied_height = height,
                copied_layers_levels = format_args!("{layers_levels:#x}"),
                copied_format = format,
                "placed textures: a view lies in the memory of a texture the host copied into: its own host copy holds none of what the copy wrote (the first 200)"
            );
        }
    }
}

/// Whether the host GPU wrote `resource` by a copy or resolve
/// ([`host_written`]): its host copy cannot be made again from title
/// memory. `resource` is a live resource.
pub(crate) fn host_wrote(resource: usize) -> bool {
    crate::resource::host_wrote(resource as This)
}

/// The title released a resource.
pub(crate) fn forget(resource: usize) {
    // Its memory may be given to other textures now (one run: most of the
    // lines of `placed_in_host_written` were views in memory a released
    // texture had held).
    HOST_WRITTEN_AT.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, d| d.5 != resource);
    let mut through = THROUGH.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(through) = through.as_mut() {
        through.remove(&resource);
    }
}

/// Diagnostics, since the last line and since the start: uses of a texture
/// the title fills whose host copy no statement fed and no list wrote
/// ([`used`]).
#[cfg(feature = "diagnostics")]
static UNFED: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// Diagnostics: a use of title texture `resource`, one the title fills
/// ([`title_written`]): a table's read, a copy's source, the upscaler's
/// input (not the making of a slot). A host copy the title's events feed is
/// counted by them (`crate::texevents::serves`, with its check); one no
/// statement fed and no list wrote holds zeros, and is counted here and
/// named once per description (the first 64): what it is, how it came to
/// be and whether the title's events reach it
/// (`crate::resource::describe_at`). A kind named here in the world is a
/// kind of texture with no statement.
#[cfg(feature = "diagnostics")]
pub(crate) fn used(resource: This) {
    if crate::texevents::serves(resource) || crate::resource::host_wrote(resource) {
        return;
    }
    for n in &UNFED {
        n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let Some((memory, desc)) = crate::resource::texture_memory(resource) else { return };
    let (width, height, slices, levels, format) = desc.brief();
    let shape = format!("{width}x{height}x{slices}, {levels} levels, format {format}");
    {
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        if seen.len() >= 64 || seen.contains(&shape) {
            return;
        }
        seen.push(shape.clone());
    }
    tracing::debug!(
        frame = crate::frame::current(),
        address = format_args!("{:#x}", memory as usize),
        texture = %crate::resource::describe_at(memory as u64, Some(resource)),
        "a texture used before any statement of the title's or copy on the card reached it, of a description not \
         named yet: {shape}"
    );
}

/// Diagnostics: the line of [`used`], per frame since the last.
#[cfg(feature = "diagnostics")]
pub(crate) fn unfed_line(frames: f64) {
    use std::sync::atomic::Ordering::Relaxed;
    tracing::debug!(
        "  textures used before any statement of the title's or copy on the card reached them (a table's read, a \
         copy's source, the upscaler's input; their host copies hold zeros) per frame: {:.2}, since the start {}",
        UNFED[0].swap(0, Relaxed) as f64 / frames,
        UNFED[1].load(Relaxed),
    );
}

/// Whether a host texture's contents are the title's to state (it fills
/// them itself): a texture the host GPU does not render to or write.
#[cfg(feature = "diagnostics")]
pub(crate) fn title_written(texture: &ID3D12Resource) -> bool {
    const TARGET_DEPTH_UNORDERED: i32 = 0x7;
    // SAFETY: a live resource.
    unsafe { texture.GetDesc() }.Flags.0 & TARGET_DEPTH_UNORDERED == 0
}

/// One subresource to detile into upload memory: the title's level and
/// array slice, and where its rows go (the footprint's offset is from
/// `data`) with their count.
pub(crate) struct Part {
    pub(crate) mip: u32,
    pub(crate) slice: u32,
    pub(crate) footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    pub(crate) rows: u32,
}

/// Detiles the subresources `parts` of a texture laid out as `layout` from
/// `tiled` (its memory from the start, at least as far as the levels named
/// reach) into upload memory at `data`. False if one could not be detiled
/// (said once).
pub(crate) fn detile_into(layout: &cmac_formats::texture::Layout, tiled: &[u8], data: *mut u8, parts: &[Part]) -> bool {
    let _zone = cmac_tracy::zone!("texture: detile");
    for p in parts {
        let f = p.footprint.Footprint;
        let pitch = f.RowPitch as usize;
        let len = pitch * p.rows as usize * f.Depth as usize;
        // SAFETY: the caller's upload memory holds every part's footprint.
        let linear = unsafe { std::slice::from_raw_parts_mut(data.add(p.footprint.Offset as usize), len) };
        if let Err(e) = layout.detile(tiled, p.mip, p.slice, linear, pitch, pitch * p.rows as usize) {
            once!(?e, mip = p.mip, slice = p.slice, desc = ?layout.desc, "texture of a title event not detiled");
            return false;
        }
    }
    true
}

/// Whether `[at, at + len)` is committed memory (streamed textures may be
/// unmapped until their pages arrive).
pub(crate) fn committed(at: *const u8, len: usize) -> bool {
    if len == 0 {
        return true;
    }
    let (there, of) = readable(at as usize, len, true);
    there == of
}

// The two questions above and below are not put to `VirtualQuery`, which
// answers with the length of the run of pages in the same state, found by
// walking the page tables to the run's end: 8.8 ms for one question in the
// title's 1.1 GB block (round 6). Asked three or more times for each of
// 3,000 textures a frame, the walks took 208-264 ms a frame, and
// the submitting thread's write-watch askings waited behind them (one run:
// 8-22 askings a frame of 6-21 ms each, 46-172 ms).

/// Of the kernel's pages that hold `[at, at + len)` (`len > 0`): how many
/// can be read, and how many there are; with `all`, it stops at the first
/// that cannot. One question to the kernel for up to 256 pages at once
/// (`QueryWorkingSetEx`: the state of each page asked about, no walk); a
/// page not in the working set may still be there (never touched, or
/// trimmed), and a one-byte read through the kernel says.
/// A page that is committed and may not be read counts as not there, which
/// is what the callers ask for: they read or write the memory next.
fn readable(at: usize, len: usize, all: bool) -> (usize, usize) {
    use windows_sys::Win32::System::ProcessStatus::{K32QueryWorkingSetEx, PSAPI_WORKING_SET_EX_INFORMATION};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    const KERNEL_PAGE: usize = 4096;
    let (first, last) = (at / KERNEL_PAGE, at.saturating_add(len - 1) / KERNEL_PAGE);
    let of = last - first + 1;
    let mut there = 0;
    // SAFETY: plain data.
    let mut info: [PSAPI_WORKING_SET_EX_INFORMATION; 256] = unsafe { std::mem::zeroed() };
    let mut page = first;
    while page <= last {
        let n = (last - page + 1).min(info.len());
        for (i, entry) in info[..n].iter_mut().enumerate() {
            entry.VirtualAddress = ((page + i) * KERNEL_PAGE) as *mut _;
        }
        // SAFETY: `n` entries of the size given; our own process.
        let asked = unsafe {
            K32QueryWorkingSetEx(
                GetCurrentProcess(),
                info.as_mut_ptr().cast(),
                (n * size_of::<PSAPI_WORKING_SET_EX_INFORMATION>()) as u32,
            )
        } != 0;
        for (i, entry) in info[..n].iter().enumerate() {
            // Bit 0 of the answer: the page is in the working set.
            // SAFETY: plain data the query filled in.
            let valid = asked && unsafe { entry.VirtualAttributes.Flags } & 1 != 0;
            let mut byte = [0u8];
            if valid || crate::host::read_into(((page + i) * KERNEL_PAGE) as *const u8, &mut byte) {
                there += 1;
            } else if all {
                return (there, of);
            }
        }
        page += n;
    }
    (there, of)
}

/// How many bytes of `[at, at + len)` are committed memory: all of a
/// texture that is there, some of one streaming in (its smaller mips lie
/// at the start of its memory, and their pages are mapped first), none of
/// one not there. With neither the first nor the last page committed the
/// answer is none without a look at the pages between (two queries).
/// (Every build: `CMAC_FILLED_LEVELS`, `crate::texevents`; from vodka
/// (skuza-oss/vodka, GPL-3.0-or-later) 840466e, 2026-12-10.)
pub(crate) fn mapped_bytes(at: *const u8, len: usize) -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{K32QueryWorkingSetEx, PSAPI_WORKING_SET_EX_INFORMATION};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    if len == 0 {
        return 0;
    }
    let start = at as usize;
    let end = start.saturating_add(len);
    if !committed(at, 1) && !committed((end - 1) as *const u8, 1) {
        return 0;
    }
    // By 64 KiB block, one page asked of each: the title's memory is
    // mapped in blocks of that size (the console's page), and the
    // answer is a measure of how much of a texture has arrived, not a
    // promise that every byte can be read. By page, a texture half there
    // cost a failed kernel read for each of its missing pages at each
    // asking: 1,663 textures "uploaded in part", asked every frame, took
    // 90-160 ms a frame.
    const BLOCK: usize = 64 << 10;
    const KERNEL_PAGE: usize = 4096;
    let last_byte = start.saturating_add(len - 1);
    let (first, last) = (start / BLOCK, last_byte / BLOCK);
    // SAFETY: plain data.
    let mut info: [PSAPI_WORKING_SET_EX_INFORMATION; 256] = unsafe { std::mem::zeroed() };
    let mut there = 0u64;
    let mut block = first;
    while block <= last {
        let n = (last - block + 1).min(info.len());
        for (i, entry) in info[..n].iter_mut().enumerate() {
            let lo = ((block + i) * BLOCK).max(start);
            entry.VirtualAddress = (lo & !(KERNEL_PAGE - 1)) as *mut _;
        }
        // SAFETY: `n` entries of the size given; our own process.
        let asked = unsafe {
            K32QueryWorkingSetEx(
                GetCurrentProcess(),
                info.as_mut_ptr().cast(),
                (n * size_of::<PSAPI_WORKING_SET_EX_INFORMATION>()) as u32,
            )
        } != 0;
        for (i, entry) in info[..n].iter().enumerate() {
            let base = (block + i) * BLOCK;
            let lo = base.max(start);
            let hi = base.saturating_add(BLOCK).min(end);
            let probe = (lo & !(KERNEL_PAGE - 1)) as *const u8;
            // SAFETY: plain data the query filled in.
            let valid = asked && unsafe { entry.VirtualAttributes.Flags } & 1 != 0;
            let mut byte = [0u8];
            if valid || crate::host::read_into(probe, &mut byte) {
                there += (hi - lo) as u64;
            }
        }
        block += n;
    }
    there
}

// (2026-12-11, round 3 upstream sync: upstream #1998's tests, egemego, 5345a1c9,
// at the end of the file, where clippy wants a test module.)
#[cfg(test)]
mod alias_layout_tests {
    use super::{alias_parts, through_fits};
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    fn texture(
        format: DXGI_FORMAT,
        levels: u16,
        layers: u16,
        width: u64,
        height: u32,
    ) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: width,
            Height: height,
            DepthOrArraySize: layers,
            MipLevels: levels,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            ..Default::default()
        }
    }

    #[test]
    fn alias_layouts_rebuild_when_source_or_view_changes() {
        let written = texture(DXGI_FORMAT_R32_UINT, 3, 1, 256, 256);
        let read = texture(DXGI_FORMAT_R9G9B9E5_SHAREDEXP, 3, 1, 256, 256);
        assert!(through_fits(&written, &read, &written, &read));

        // Different format of the same texel width at the same address.
        let other_fmt = texture(DXGI_FORMAT_R16G16_FLOAT, 3, 1, 256, 256);
        assert!(!through_fits(&written, &read, &other_fmt, &read));

        // Different mip count on either side.
        let fewer_written = texture(DXGI_FORMAT_R32_UINT, 2, 1, 256, 256);
        assert!(!through_fits(&written, &read, &fewer_written, &read));
        let fewer_read = texture(DXGI_FORMAT_R9G9B9E5_SHAREDEXP, 1, 1, 256, 256);
        assert!(!through_fits(&written, &read, &written, &fewer_read));

        // Different dimensions with the same format and mip count.
        let resized = texture(DXGI_FORMAT_R32_UINT, 3, 1, 128, 256);
        assert!(!through_fits(&written, &read, &resized, &read));

        // Different resource dimension, sample desc, or texture layout.
        let mut as_3d = written;
        as_3d.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE3D;
        assert!(!through_fits(&written, &read, &as_3d, &read));
        let mut msaa = written;
        msaa.SampleDesc.Count = 4;
        assert!(!through_fits(&written, &read, &msaa, &read));
        let mut row_major = read;
        row_major.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
        assert!(!through_fits(&written, &read, &written, &row_major));
    }

    #[test]
    fn alias_layouts_reject_same_part_count_with_different_mip_layer_split() {
        // Both shapes have alias_parts() == 4 and identical mip-0 dimensions,
        // but 2 layers x 2 mips has 128x128 subresources while 4 layers x 1 mip
        // has four 256x256 slices.
        let written_2x2 = texture(DXGI_FORMAT_R32_UINT, 2, 2, 256, 256);
        let read_2x2 = texture(DXGI_FORMAT_R9G9B9E5_SHAREDEXP, 2, 2, 256, 256);
        let written_4x1 = texture(DXGI_FORMAT_R32_UINT, 1, 4, 256, 256);
        let read_4x1 = texture(DXGI_FORMAT_R9G9B9E5_SHAREDEXP, 1, 4, 256, 256);

        assert_eq!(alias_parts(&written_2x2), 4);
        assert_eq!(alias_parts(&written_4x1), 4);
        assert_eq!(alias_parts(&read_2x2), 4);
        assert_eq!(alias_parts(&read_4x1), 4);

        assert!(through_fits(&written_2x2, &read_2x2, &written_2x2, &read_2x2));
        assert!(!through_fits(&written_2x2, &read_2x2, &written_4x1, &read_4x1));
        assert!(!through_fits(&written_2x2, &read_2x2, &written_4x1, &read_2x2));
        assert!(!through_fits(&written_2x2, &read_2x2, &written_2x2, &read_4x1));
    }
}

#[cfg(test)]
mod alias_barrier_tests {
    use super::*;

    // vodka 0.8.0's test of the format-alias barriers (613d1d9).
    #[test]
    fn alias_writes_emit_war_and_raw_on_all_subresources_in_common() {
        use std::cell::Cell;
        // One direct copy or several staged subresources, bracketed once.
        for parts in [1, 6] {
            let writes = Cell::new(0);
            let mut events = Vec::new();
            alias_writes(
                |b| {
                    assert_eq!([b.LayoutBefore, b.LayoutAfter], [D3D12_BARRIER_LAYOUT_COMMON; 2]);
                    assert_eq!(b.Subresources.IndexOrFirstMipLevel, u32::MAX);
                    assert_eq!(b.Flags, D3D12_TEXTURE_BARRIER_FLAG_NONE);
                    events.push((writes.get(), b.SyncBefore, b.SyncAfter, b.AccessBefore, b.AccessAfter));
                },
                || {
                    for _ in 0..parts {
                        writes.set(writes.get() + 1);
                    }
                },
            );
            let shader = D3D12_BARRIER_SYNC_ALL_SHADING;
            let copy = D3D12_BARRIER_SYNC_COPY;
            let read = D3D12_BARRIER_ACCESS_SHADER_RESOURCE;
            let dest = D3D12_BARRIER_ACCESS_COPY_DEST;
            assert_eq!(events, [(0, shader, copy, read, dest), (parts, copy, shader, dest, read)]);
        }
    }
}