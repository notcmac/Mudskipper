//! The title's descriptions of its ray-tracing structures, read in title
//! memory and put in the host's D3D12 form (`plan-dxr-port.md`,
//! phase 5; ported from larp `larp-gpu\src\rt.rs` `header`, `describe`,
//! `geometry`, GPL-3.0-or-later).
//!
//! The title passes the standard D3D12 descriptions, laid out as on PC: the
//! inputs (24 bytes: type, flags, count, layout, pointer), a geometry (56
//! bytes: type, flags, transform, index format, vertex format, index count,
//! vertex count, index buffer, vertex buffer, stride), a build (48 bytes:
//! destination, inputs, source, scratch) and the console's batched build
//! (80 bytes: a build, then its post-build count and pointer). The layouts
//! are asserted below against `windows`' own D3D12 types.
//!
//! Two of the console's formats are not D3D12's: the packed index format 53
//! and the quantised vertex format 16. Each is decoded by a pass of ours
//! (`super::passes`) into R16 indices and float3 positions before the build
//! reads them, and the title is told the sizes of what the host builds
//! (three R16 indices a triangle, a float3 a vertex).
//!
//! A geometry the host cannot build is refused, with its reason
//! ([`Refusal`]); the whole structure is then not built (its instances get
//! mask 0).

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// The title's 24-byte inputs, as D3D12 lays them out.
pub(crate) const INPUTS_BYTES: u64 = 24;
/// A geometry description.
pub(crate) const GEOMETRY_BYTES: u64 = 56;
/// A build description (`D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC`),
/// as a rehydrate's descriptions are.
pub(crate) const BUILD_BYTES: u64 = 48;
/// The console's batched build description
/// (`D3D12XBOX_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_BATCHED_DESC2`): a
/// build, the post-build descriptions' count at +0x30 and pointer at +0x38.
pub(crate) const BATCHED_BYTES: u64 = 80;
/// An instance description.
pub(crate) const INSTANCE_BYTES: u64 = 64;

const _: () = assert!(size_of::<D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS>() as u64 == INPUTS_BYTES);
const _: () = assert!(size_of::<D3D12_RAYTRACING_GEOMETRY_DESC>() as u64 == GEOMETRY_BYTES);
const _: () = assert!(size_of::<D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC>() as u64 == BUILD_BYTES);
const _: () = assert!(size_of::<D3D12_RAYTRACING_INSTANCE_DESC>() as u64 == INSTANCE_BYTES);
const _: () = assert!(size_of::<D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC>() == 16);
const _: () = assert!(std::mem::offset_of!(D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC, Inputs) == 8);
const _: () = assert!(std::mem::offset_of!(D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC, ScratchAccelerationStructureData) == 40);

/// Where the post-build descriptions' count and pointer lie in a batched
/// description.
pub(crate) const POSTBUILD_COUNT_AT: u64 = 0x30;
pub(crate) const POSTBUILD_AT: u64 = 0x38;

/// The build flag that makes a build an update of the structure at its
/// source (`PERFORM_UPDATE`).
pub(crate) const PERFORM_UPDATE: u32 = 0x20;
pub(crate) const ALLOW_UPDATE: u32 = 0x1;
pub(crate) const ALLOW_COMPACTION: u32 = 0x2;

/// The console's packed index format.
pub(crate) const PACKED_INDICES: u32 = 53;
/// The console's quantised position format.
pub(crate) const QUANTISED: u32 = 16;
/// Bytes of the quantised format's header before the vertex buffer: the
/// offset (3 floats) and a mode dword, then the scale (3 floats).
pub(crate) const HEADER: u64 = 32;

/// Geometries of one bottom level the host builds at most.
pub(crate) const MOST_GEOMETRIES: u32 = 1 << 16;
/// Thread groups one dispatch of a pass may have (D3D12's limit in x).
pub(crate) const MOST_GROUPS: u32 = 65535;

/// Why a structure gets no host structure. Most of the first eight are
/// found in the description itself (the title's own builder then answers
/// the prebuild, so the title still sizes its memory); the others
/// only at the build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// A vertex format the host does not build from.
    VertexFormat,
    /// An index format other than none, R16, R32 and the packed format.
    IndexFormat,
    /// A stride that is not a multiple of the vertex format's component, or
    /// a buffer whose host address is not on its element's size.
    Alignment,
    /// A vertex, index or instance buffer with no host copy.
    NoCopy,
    /// Boxes (procedural geometry).
    Procedural,
    /// Descriptions through an array of pointers.
    Layout,
    /// A description that cannot be read.
    Unreadable,
    /// The quantised format's header is not readable title memory.
    Header,
    /// More than a pass dispatches in one go (vertices, triangles,
    /// instances).
    TooLarge,
    /// The host's size is larger than the range the title gave the
    /// structure, or its destination is in no block of ours.
    Room,
    /// No card memory for the build's buffers.
    Memory,
    /// An update or copy whose source has no host structure (it was refused
    /// or never built), or a copy of a kind the host does not make.
    NoSource,
    /// `MUD_RT_RANGES=1`: its destination lies in the title's structure
    /// arena at no range the arena handed out (larp's `C_UNPLACED`).
    Unplaced,
    /// `MUD_RT_RANGES=1`: the bytes it writes are more than the range the
    /// title's arena handed out at its destination (larp's `C_LARGER`): they
    /// would be written over the structures beside it.
    Range,
    /// `MUD_RT_RANGES=1`: a compacting copy whose compacted size the card has
    /// not written yet (the build's list has not run), so the title sized its
    /// destination from a size it read before ours was there.
    Unsized,
}

impl Refusal {
    pub(crate) const ALL: [Refusal; 15] = [
        Refusal::VertexFormat,
        Refusal::IndexFormat,
        Refusal::Alignment,
        Refusal::NoCopy,
        Refusal::Procedural,
        Refusal::Layout,
        Refusal::Unreadable,
        Refusal::Header,
        Refusal::TooLarge,
        Refusal::Room,
        Refusal::Memory,
        Refusal::NoSource,
        Refusal::Unplaced,
        Refusal::Range,
        Refusal::Unsized,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Refusal::VertexFormat => "unknown vertex format",
            Refusal::IndexFormat => "unknown index format",
            Refusal::Alignment => "alignment",
            Refusal::NoCopy => "no host copy",
            Refusal::Procedural => "procedural geometry",
            Refusal::Layout => "array-of-pointers layout",
            Refusal::Unreadable => "unreadable description",
            Refusal::Header => "quantised positions' header unreadable",
            Refusal::TooLarge => "too large for one pass",
            Refusal::Room => "larger than the range the title gave it",
            Refusal::Memory => "no card memory",
            Refusal::NoSource => "no host structure at the source",
            Refusal::Unplaced => "at no range the title's arena handed out",
            Refusal::Range => "larger than the arena range the title handed out",
            Refusal::Unsized => "a compaction before its compacted size was written",
        }
    }

    pub(crate) fn index(self) -> usize {
        Refusal::ALL.iter().position(|r| *r == self).unwrap_or(0)
    }
}

/// Reads a `T` of title memory at `at`; `None` for a null address or a page
/// that is not readable.
pub(crate) fn read<T: Copy + Default>(at: u64) -> Option<T> {
    if at == 0 {
        return None;
    }
    let mut v = T::default();
    // SAFETY: `v` is plain data of that many bytes.
    let bytes = unsafe { std::slice::from_raw_parts_mut((&raw mut v).cast::<u8>(), size_of::<T>()) };
    read_bytes(at, bytes).then_some(v)
}

/// What a builder call's descriptions held in title memory when the title
/// made the call, by the reads made of them (address and length): read
/// again from here when its builds are recorded later, where our threads
/// translate the title's list up to the call (`MUD_RT_BUILDS_IN_STREAM`,
/// `super::builds`). The title may write other descriptions in those bytes
/// once the call returns, as the console's builder has read them by then.
#[derive(Default)]
pub(crate) struct Snapshot(std::collections::HashMap<(u64, usize), Vec<u8>>);

impl Snapshot {
    /// Bytes kept.
    pub(crate) fn bytes(&self) -> usize {
        self.0.values().map(Vec::len).sum()
    }
}

thread_local! {
    /// The reads being kept on this thread ([`capture`]).
    static CAPTURING: std::cell::RefCell<Option<Snapshot>> = const { std::cell::RefCell::new(None) };
    /// The reads answered from a call's snapshot on this thread ([`with_snapshot`]).
    static ANSWERING: std::cell::RefCell<Option<std::sync::Arc<Snapshot>>> = const { std::cell::RefCell::new(None) };
}

/// `out.len()` bytes of title memory at `at`: from the snapshot being
/// answered from where it has that read, else read now (and kept where one
/// is being captured). Whether they were there.
fn read_bytes(at: u64, out: &mut [u8]) -> bool {
    let answered = ANSWERING.with_borrow(|a| {
        a.as_ref().and_then(|s| s.0.get(&(at, out.len()))).map(|bytes| out.copy_from_slice(bytes)).is_some()
    });
    if answered {
        return true;
    }
    let there = crate::host::read_into(at as *const u8, out);
    if there {
        CAPTURING.with_borrow_mut(|c| {
            if let Some(c) = c {
                c.0.insert((at, out.len()), out.to_vec());
            }
        });
    }
    there
}

/// The reads of title memory `f` makes on this thread, kept ([`Snapshot`]).
pub(crate) fn capture(f: impl FnOnce()) -> Snapshot {
    let before = CAPTURING.replace(Some(Snapshot::default()));
    f();
    CAPTURING.replace(before).unwrap_or_default()
}

/// `f` with its reads of title memory on this thread answered from
/// `snapshot` where it has them.
pub(crate) fn with_snapshot<R>(snapshot: &std::sync::Arc<Snapshot>, f: impl FnOnce() -> R) -> R {
    let before = ANSWERING.replace(Some(snapshot.clone()));
    let r = f();
    ANSWERING.set(before);
    r
}

/// Reads what the build of the structure whose inputs are at `inputs` reads
/// of title memory (its inputs, each geometry and what the geometry names
/// on the CPU), for [`capture`]: the buffers it would read on the card are
/// not looked for. Bottom levels past [`MOST_GEOMETRIES`] read no further.
pub(crate) fn touch(inputs: u64) {
    struct Anywhere;
    impl Sources for Anywhere {
        fn host(&mut self, _at: u64, _len: u64) -> Option<u64> {
            // (On 256: every alignment the build asks of a source.)
            Some(1 << 40)
        }
    }
    let Ok(h) = header(inputs) else { return };
    if h.top || h.count > MOST_GEOMETRIES {
        return;
    }
    for i in 0..u64::from(h.count) {
        let _ = geometry(h.descs + i * GEOMETRY_BYTES, &mut Anywhere);
    }
}

/// Where the build finds the title's buffers: the host card address of
/// `len` bytes of title memory at `at`, if they have a host copy. The
/// title's side notes each copy it hands out, to bring it up to date on the
/// list the build is recorded on (`super::builds`); the tests' side names
/// buffers of their own.
pub(crate) trait Sources {
    fn host(&mut self, at: u64, len: u64) -> Option<u64>;
}

/// The component bytes of a vertex format the host builds from (DXR tier
/// 1.1's), `None` for others; the quantised format 16 is decoded to floats.
pub(crate) fn component(format: u32) -> Option<u64> {
    match format {
        6 | 16 | 24 => Some(4),
        10 | 34 | 13 | 37 | 11 | 35 => Some(2),
        28 | 31 | 49 | 51 => Some(1),
        _ => None,
    }
}

/// The bytes of one vertex of a format [`component`] takes.
pub(crate) fn vertex_bytes(format: u32) -> u64 {
    match format {
        6 => 12,
        16 | 10 | 13 | 11 => 8,
        34 | 37 | 35 | 24 | 28 | 31 => 4,
        _ => 2,
    }
}

/// The inputs at `at` as the host takes them: the level, the D3D12 build
/// flags (the title's bits above them dropped), the count and the title
/// address of the instance or geometry descriptions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Header {
    pub(crate) top: bool,
    pub(crate) flags: u32,
    pub(crate) count: u32,
    pub(crate) descs: u64,
}

/// The qword at dwords `at` and `at + 1` of `raw` (in it), the first the
/// low half, as title memory holds it.
pub(crate) fn qword(raw: &[u32], at: usize) -> u64 {
    u64::from(raw[at]) | u64::from(raw[at + 1]) << 32
}

pub(crate) fn header(at: u64) -> Result<Header, Refusal> {
    // (Its 24 bytes in one read: each read of title memory is a call of its
    // own, and a build's descriptions were read field by field, 2026-12-10.)
    let raw = read::<[u32; INPUTS_BYTES as usize / 4]>(at).ok_or(Refusal::Unreadable)?;
    let (kind, flags, count, layout, descs) = (raw[0], raw[1], raw[2], raw[3], qword(&raw, 4));
    if count > 0 && layout != D3D12_ELEMENTS_LAYOUT_ARRAY.0 as u32 {
        return Err(Refusal::Layout);
    }
    let top = kind == D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL.0 as u32;
    Ok(Header { top, flags: flags & 0x3F, count, descs })
}

/// A geometry description in host form, from its 56 bytes alone, with the
/// title's side of it.
pub(crate) struct Described {
    pub(crate) desc: D3D12_RAYTRACING_GEOMETRY_DESC,
    pub(crate) index_format: u32,
    pub(crate) vertex_format: u32,
    /// The transform field: an address, 0 for none.
    pub(crate) transform: u64,
    pub(crate) indices: u32,
    pub(crate) vertices: u32,
    /// Index and vertex buffers' title addresses.
    pub(crate) ib: u64,
    pub(crate) vb: u64,
    /// The stride's low 15 bits.
    pub(crate) stride: u64,
    /// Bit 15 of the stride: a packed buffer's corners 0 and 2 change places
    /// where it is clear ([`packed_swap`]).
    pub(crate) swap: bool,
}

/// The geometry description at `g` in host form, reading no buffer: what
/// the prebuild sizes and the build takes ([`geometry`] sets its
/// addresses). Every address the build will have (a transform where the
/// field is not 0, indices where there is an index format, vertices where
/// there are vertices) is `stand_in` here, the others 0: D3D12's prebuild
/// looks at whether an address is null and at nothing behind it.
pub(crate) fn describe(g: u64, stand_in: u64) -> Result<Described, Refusal> {
    // (Its 56 bytes in one read, as [`header`]'s.)
    let raw = read::<[u32; GEOMETRY_BYTES as usize / 4]>(g).ok_or(Refusal::Unreadable)?;
    if raw[0] != D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES.0 as u32 {
        return Err(Refusal::Procedural);
    }
    let flags = raw[1];
    let transform = qword(&raw, 2);
    let (index_format, vertex_format) = (raw[4], raw[5]);
    let (indices, vertices) = (raw[6], raw[7]);
    let (ib, vb) = (qword(&raw, 8), qword(&raw, 10));
    let stride_word = qword(&raw, 12);
    let stride = stride_word & 0x7FFF;
    let swap = stride_word & 0x8000 != 0;
    let comp = component(vertex_format).ok_or(Refusal::VertexFormat)?;
    if vertices > 0 && !stride.is_multiple_of(comp) {
        return Err(Refusal::Alignment);
    }
    let (vertex_host, stride_host) =
        if vertex_format == QUANTISED { (DXGI_FORMAT_R32G32B32_FLOAT, 12) } else { (DXGI_FORMAT(vertex_format as i32), stride) };
    let (index_host, count_host) = match index_format {
        0 => (DXGI_FORMAT_UNKNOWN, indices),
        // (Whole triangles: the build reads the copy of them, `Decode`.)
        57 | 42 => (DXGI_FORMAT(index_format as i32), indices / 3 * 3),
        PACKED_INDICES => (DXGI_FORMAT_R16_UINT, indices / 3 * 3),
        _ => return Err(Refusal::IndexFormat),
    };
    let present = |yes: bool| if yes { stand_in } else { 0 };
    let desc = D3D12_RAYTRACING_GEOMETRY_DESC {
        Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
        Flags: D3D12_RAYTRACING_GEOMETRY_FLAGS(flags as i32 & 3),
        Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
            Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                Transform3x4: present(transform != 0),
                IndexFormat: index_host,
                VertexFormat: vertex_host,
                IndexCount: count_host,
                VertexCount: vertices,
                IndexBuffer: present(index_format != 0),
                VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE { StartAddress: present(vertices > 0), StrideInBytes: stride_host },
            },
        },
    };
    Ok(Described { desc, index_format, vertex_format, transform, indices, vertices, ib, vb, stride, swap })
}

/// What [`geometry`] counts of the geometries it reads, for the recorder's
/// line (2026-12-10, the dark ring: which packed ones have the stride's
/// bit 15, which plain ones have it with no swap made, how quantised
/// positions are ordered).
#[derive(Clone, Copy)]
enum Kind {
    Unindexed,
    UnindexedBit15,
    Plain,
    PlainBit15,
    Packed,
    PackedBit15,
    OrderZyx,
    OrderYzx,
    OrderXyz,
    Opaque,
    Plain32,
}

/// The counts of each [`Kind`], by its number.
static KINDS: [std::sync::atomic::AtomicU64; 11] = [const { std::sync::atomic::AtomicU64::new(0) }; 11];

/// Counts one geometry of kind `k`.
fn count_kind(k: Kind) {
    KINDS[k as usize].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// [`KINDS`] for the recorder's line, taken; empty with none counted.
pub(crate) fn geometry_kinds_text() -> String {
    let n = KINDS.each_ref().map(|a| a.swap(0, std::sync::atomic::Ordering::Relaxed));
    if n.iter().all(|&v| v == 0) {
        return String::new();
    }
    format!(
        "; geometries read: unindexed {} (stride bit 15 {}), 16/32-bit indices {} (32-bit {}; stride bit 15, no swap made, {}), packed {} (stride bit 15 {}); \
         quantised positions ordered zyx {}, yzx {}, xyz {}; opaque {}",
        n[0], n[1], n[2], n[10], n[3], n[4], n[5], n[6], n[7], n[8], n[9]
    )
}

/// `MUD_RT_SWAP_INVERT` (on unless `0`; 2026-12-10, the fix of the dark
/// band around the player): the packed format's corner swap is the other
/// way from larp's reading of the stride's bit 15: corners 0 and 2 change
/// places where the bit is clear, not where it is set ([`packed_swap`]).
/// That is most of the title's geometry: Test 10 read 4,650-7,284 packed
/// geometries a line, 25-378 of them with the bit set.
///
/// With larp's reading the packed triangles faced the other way from the
/// console's. The distant shadow (a1b20bc47e3c9597) culls back faces and
/// traces from the light to the point, stopping just short of it, so it hit
/// the ground it ends on: a dark band from where it takes over from the
/// cascades to where its size test drops the ground's pieces. Test 11 (every
/// instance's winding flag turned over) removed the band but left noise in
/// reflections, whose triangle copies it did not turn over; Test 12 (this
/// alone: the indices, so the structures, the copies and the barycentrics
/// agree) removed it. `0`: larp's reading, as before.
pub(crate) fn swap_invert() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        // (Off by default since 2026-12-13: larp's, vodka's and the NVIDIA
        // engine's reading, which the user tested with the other ports and
        // approved; `1` turns the inverted reading back on.)
        let on = std::env::var_os("MUD_RT_SWAP_INVERT").is_some_and(|v| v == "1");
        if !on {
            tracing::warn!(
                "host ray tracing: the packed index format's corners swapped where the stride's bit 15 is set, larp's reading (MUD_RT_SWAP_INVERT=0)"
            );
        }
        on
    })
}

/// Whether a packed geometry's triangles have corners 0 and 2 swapped in the
/// copy the build reads, for the stride's bit 15 `bit15`: where it is clear,
/// with `invert` ([`swap_invert`], the console's builder as run Test 12
/// showed it); where it is set without (larp's reading). Pure.
pub(crate) fn packed_swap(bit15: bool, invert: bool) -> bool {
    bit15 != invert
}

/// `MUD_RT_SWAP_PLAIN=1` (a test, off by default, 2026-12-10, the dark
/// band's return on a bridge in run Test 13b): a geometry of 16- or 32-bit
/// indices has corners 0 and 2 of each triangle swapped in its copy
/// (`super::passes::CLAMP`) by the packed format's rule ([`packed_swap`]:
/// where the stride's bit 15 is clear, with [`swap_invert`] on as by
/// default), as if the console's builder turned every triangle it is given
/// the same way and not the packed ones alone. No geometry of these formats
/// had the bit in runs Test 10 to 13b, so with the default all of them
/// (196-307 a line, 4-6%) are swapped. Off: as larp, as they are.
pub(crate) fn swap_plain() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("MUD_RT_SWAP_PLAIN");
        if on {
            tracing::warn!("host ray tracing: 16- and 32-bit index buffers have corners 0 and 2 swapped by the packed format's rule (MUD_RT_SWAP_PLAIN)");
        }
        on
    })
}

/// The bytes of a packed index buffer (format 53) at `ib` its decode may
/// read: a 12-byte header (dword 0 bits 16:0 the block records, dword 1 the
/// triangle dwords), the 16-byte block records, a dword a triangle, then
/// the 16-bit indices up to the furthest block's base and 128 corners past
/// it. 0 where the header is not readable.
pub(crate) fn packed_len(ib: u64) -> u64 {
    let Some([d0, d1]) = read::<[u32; 2]>(ib) else { return 0 };
    let blocks = u64::from(d0 & 0x1FFFF);
    let triangles = 12 + 16 * blocks;
    let indices = triangles + 4 * u64::from(d1);
    let mut furthest = 0u64;
    let mut records = vec![0u8; (blocks.min(4096) * 16) as usize];
    if !records.is_empty() && read_bytes(ib + 12, &mut records) && blocks <= 4096 {
        for r in records.chunks_exact(16) {
            let x = u32::from_le_bytes([r[0], r[1], r[2], r[3]]);
            let y = u32::from_le_bytes([r[4], r[5], r[6], r[7]]);
            furthest = furthest.max(u64::from(((x << 2) & 0x1_0000) | (y & 0xFFFF)));
        }
    } else {
        furthest = 0x1FFFF;
    }
    indices + 2 * furthest + 256 + 4
}

/// A source the passes read through a root view: its card address on 16
/// bytes, and the bytes from there to the data.
pub(crate) fn split(gpu: u64) -> (u64, u32) {
    (gpu & !15, (gpu & 15) as u32)
}

/// A geometry's index buffer to copy for its build, each triangle naming a
/// vertex at or past `vertices` made empty (`super::passes::DECODE`,
/// `super::passes::CLAMP`): its source, triangles, its indices' bytes (0
/// the console's packed format, which is decoded; 2 or 4 a plain format's,
/// copied as they are), whether corners 0 and 2 change places (packed:
/// [`packed_swap`]; plain ones with `MUD_RT_SWAP_PLAIN`), and
/// the geometry's vertices. The build reads vertices by the indices with no
/// end: an index past the vertices read the card's memory past the title's
/// vertex buffer (2026-12-10, run R27's page fault).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Decode {
    pub(crate) source: (u64, u32),
    pub(crate) triangles: u32,
    pub(crate) size: u32,
    pub(crate) swap: bool,
    pub(crate) vertices: u32,
}

impl Decode {
    /// The bytes of the copy the build reads.
    pub(crate) fn bytes(&self) -> u64 {
        if self.size == 0 {
            super::passes::decoded_bytes(self.triangles)
        } else {
            super::passes::clamped_bytes(self.triangles, self.size)
        }
    }
}

/// Quantised positions to decode for a geometry: the source of the header
/// (the vertices follow it), the vertices and their stride.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Quantised {
    pub(crate) source: (u64, u32),
    pub(crate) vertices: u32,
    pub(crate) stride: u32,
}

/// A geometry as the build takes it: its host description (vertex and index
/// addresses set, but those a pass writes, and the transform, which is put
/// in the list's upload memory), what the passes decode for it and its
/// transform's 48 bytes as the title holds them now.
pub(crate) struct Geometry {
    pub(crate) desc: D3D12_RAYTRACING_GEOMETRY_DESC,
    pub(crate) decode: Option<Decode>,
    pub(crate) positions: Option<Quantised>,
    pub(crate) transform: Option<[u32; 12]>,
}

/// The geometry description at `g` with its buffers found in `sources`.
pub(crate) fn geometry(g: u64, sources: &mut dyn Sources) -> Result<Geometry, Refusal> {
    let Described { mut desc, index_format, vertex_format, transform, indices, vertices, ib, vb, stride, swap } = describe(g, 0)?;
    let comp = component(vertex_format).ok_or(Refusal::VertexFormat)?;
    count_kind(match (index_format, swap) {
        (0, false) => Kind::Unindexed,
        (0, true) => Kind::UnindexedBit15,
        (57 | 42, false) => Kind::Plain,
        (57 | 42, true) => Kind::PlainBit15,
        (_, false) => Kind::Packed,
        (_, true) => Kind::PackedBit15,
    });
    if desc.Flags.0 & 1 != 0 {
        count_kind(Kind::Opaque);
    }
    if index_format == 42 {
        count_kind(Kind::Plain32);
    }
    // The title writes a transform where it makes the record that holds it,
    // before the call, and not again while the record is in use: its bytes
    // now are what the build reads.
    let transform = if transform != 0 { Some(read::<[u32; 12]>(transform).ok_or(Refusal::Unreadable)?) } else { None };
    let mut positions = None;
    let vertex_gpu = if vertices > 0 {
        let len = u64::from(vertices - 1) * stride + vertex_bytes(vertex_format);
        if vertex_format == QUANTISED {
            if u64::from(vertices).div_ceil(64) > u64::from(MOST_GROUPS) {
                return Err(Refusal::TooLarge);
            }
            let at = vb.checked_sub(HEADER).ok_or(Refusal::Header)?;
            let head = read::<[u32; 8]>(at).ok_or(Refusal::Header)?;
            count_kind(match head[3] {
                0 => Kind::OrderZyx,
                1 => Kind::OrderYzx,
                _ => Kind::OrderXyz,
            });
            let gpu = sources.host(at, HEADER + len).ok_or(Refusal::NoCopy)?;
            // (`is_multiple_of`, as CI's clippy asks, 2026-12-06.)
            if !(gpu + HEADER).is_multiple_of(comp) {
                return Err(Refusal::Alignment);
            }
            positions = Some(Quantised { source: split(gpu), vertices, stride: stride as u32 });
            0
        } else {
            let gpu = sources.host(vb, len).ok_or(Refusal::NoCopy)?;
            if gpu % comp != 0 {
                return Err(Refusal::Alignment);
            }
            gpu
        }
    } else {
        0
    };
    let (index_gpu, decode) = match index_format {
        0 => (0, None),
        57 | 42 => {
            let size = if index_format == 57 { 2 } else { 4 };
            let triangles = indices / 3;
            if u64::from(triangles).div_ceil(64) > u64::from(MOST_GROUPS) {
                return Err(Refusal::TooLarge);
            }
            let gpu = sources.host(ib, u64::from(indices) * size).ok_or(Refusal::NoCopy)?;
            if gpu % size != 0 {
                return Err(Refusal::Alignment);
            }
            // (The build reads a copy, bounded at the vertices: `Decode`.)
            (0, Some(Decode { source: split(gpu), triangles, size: size as u32, swap: swap_plain() && packed_swap(swap, swap_invert()), vertices }))
        }
        // The packed format (`describe` takes no other).
        _ => {
            let triangles = indices / 3;
            if u64::from(triangles.div_ceil(2)).div_ceil(64) > u64::from(MOST_GROUPS) {
                return Err(Refusal::TooLarge);
            }
            let len = packed_len(ib);
            if len == 0 {
                return Err(Refusal::Unreadable);
            }
            let gpu = sources.host(ib, len).ok_or(Refusal::NoCopy)?;
            if gpu % 4 != 0 {
                return Err(Refusal::Alignment);
            }
            (0, Some(Decode { source: split(gpu), triangles, size: 0, swap: packed_swap(swap, swap_invert()), vertices }))
        }
    };
    // SAFETY: a triangle description (`describe` makes only those).
    unsafe {
        let t = &mut desc.Anonymous.Triangles;
        t.Transform3x4 = 0;
        t.IndexBuffer = index_gpu;
        t.VertexBuffer.StartAddress = vertex_gpu;
    }
    Ok(Geometry { desc, decode, positions, transform })
}

/// D3D12 inputs of a structure: `count` instances at `instances` for a top
/// level, `geometries` for a bottom level.
pub(crate) fn host_inputs(
    top: bool,
    flags: u32,
    count: u32,
    geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC],
    instances: u64,
) -> D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
        Type: if top {
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL
        } else {
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL
        },
        Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(flags as i32),
        NumDescs: if top { count } else { geometries.len() as u32 },
        DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
        Anonymous: if top {
            D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { InstanceDescs: instances }
        } else {
            D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { pGeometryDescs: geometries.as_ptr() }
        },
    }
}

/// The geometry descriptions of the inputs `h` in host form for a prebuild
/// (no buffer read), or why the structure is not built.
pub(crate) fn described(h: &Header, stand_in: u64) -> Result<Vec<D3D12_RAYTRACING_GEOMETRY_DESC>, Refusal> {
    let mut geometries = Vec::new();
    if !h.top {
        for i in 0..u64::from(h.count.min(MOST_GEOMETRIES)) {
            geometries.push(describe(h.descs + i * GEOMETRY_BYTES, stand_in)?.desc);
        }
    }
    Ok(geometries)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn descriptions_read_later_are_what_they_were_at_the_call() {
        let mut words: Box<[u32; 4]> = Box::new([7, 8, 9, 10]);
        let at = words.as_ptr() as u64;
        let kept = capture(|| {
            assert_eq!(read::<u32>(at + 4), Some(8));
            assert_eq!(read::<u64>(at + 8), Some(9 | 10 << 32));
        });
        assert_eq!(kept.bytes(), 12);
        // The title writes others there once the call is back.
        words[1] = 80;
        words[2] = 90;
        let kept = std::sync::Arc::new(kept);
        with_snapshot(&kept, || {
            assert_eq!(read::<u32>(at + 4), Some(8));
            assert_eq!(read::<u64>(at + 8), Some(9 | 10 << 32));
            // A read it does not have: made now.
            assert_eq!(read::<u32>(at), Some(7));
        });
        assert_eq!(read::<u32>(at + 4), Some(80), "outside it: title memory as it is");
    }

    /// A geometry description's 56 bytes.
    #[derive(Clone, Copy, Default)]
    #[repr(C)]
    pub(crate) struct Raw {
        pub(crate) kind: u32,
        pub(crate) flags: u32,
        pub(crate) transform: u64,
        pub(crate) index_format: u32,
        pub(crate) vertex_format: u32,
        pub(crate) indices: u32,
        pub(crate) vertices: u32,
        pub(crate) ib: u64,
        pub(crate) vb: u64,
        pub(crate) stride: u64,
    }
    const _: () = assert!(size_of::<Raw>() == 56);

    /// The 24 bytes of inputs.
    #[derive(Clone, Copy, Default)]
    #[repr(C)]
    pub(crate) struct RawInputs {
        pub(crate) kind: u32,
        pub(crate) flags: u32,
        pub(crate) count: u32,
        pub(crate) layout: u32,
        pub(crate) descs: u64,
    }
    const _: () = assert!(size_of::<RawInputs>() == 24);

    /// Title ranges with host copies: (title start, bytes, card address).
    #[derive(Default)]
    pub(crate) struct Ranges(pub(crate) Vec<(u64, u64, u64)>);

    impl Sources for Ranges {
        fn host(&mut self, at: u64, len: u64) -> Option<u64> {
            self.0.iter().find(|r| at >= r.0 && at + len <= r.0 + r.1).map(|r| r.2 + (at - r.0))
        }
    }

    #[test]
    fn a_layout_other_than_an_array_is_refused_and_flags_are_cut() {
        let mut i = RawInputs { kind: 1, flags: 0x1 | 0x20 | 0x100, count: 2, layout: 0, descs: 0x1000 };
        let at = (&raw const i) as u64;
        assert_eq!(header(at), Ok(Header { top: false, flags: 0x21, count: 2, descs: 0x1000 }));
        i.layout = 1;
        assert_eq!(header((&raw const i) as u64), Err(Refusal::Layout));
        // No descriptions: no layout to refuse.
        i.count = 0;
        assert!(header((&raw const i) as u64).is_ok());
        assert_eq!(header(0), Err(Refusal::Unreadable));
    }

    #[test]
    fn geometries_are_refused_by_reason() {
        let vertices = [0f32; 9];
        let indices = [0u16, 1, 2];
        let vb = vertices.as_ptr() as u64;
        let ib = indices.as_ptr() as u64;
        let mut sources = Ranges(vec![(vb, 36, 0x10_0000), (ib, 6, 0x20_0000)]);
        let good = Raw { vertex_format: 6, index_format: 57, indices: 3, vertices: 3, ib, vb, stride: 12, ..Default::default() };
        let at = |r: &Raw| r as *const Raw as u64;
        let g = geometry(at(&good), &mut sources).expect("a plain triangle");
        // SAFETY: triangles.
        let t = unsafe { g.desc.Anonymous.Triangles };
        // The indices through a bounded copy of them (its address set by
        // the build).
        assert_eq!((t.VertexBuffer.StartAddress, t.IndexBuffer, t.IndexCount), (0x10_0000, 0, 3));
        assert_eq!(
            g.decode,
            Some(Decode { source: (0x20_0000, 0), triangles: 1, size: 2, swap: false, vertices: 3 }),
            "copied, bounded at its three vertices"
        );
        let refused = |r: Raw, sources: &mut Ranges| geometry(at(&r), sources).err();
        assert_eq!(refused(Raw { kind: 1, ..good }, &mut sources), Some(Refusal::Procedural));
        assert_eq!(refused(Raw { vertex_format: 2, ..good }, &mut sources), Some(Refusal::VertexFormat));
        assert_eq!(refused(Raw { index_format: 20, ..good }, &mut sources), Some(Refusal::IndexFormat));
        assert_eq!(refused(Raw { stride: 13, ..good }, &mut sources), Some(Refusal::Alignment));
        // A copy at an odd card address: the host's vertices would be off
        // their component.
        let mut odd = Ranges(vec![(vb, 36, 0x10_0002), (ib, 6, 0x20_0000)]);
        assert_eq!(refused(good, &mut odd), Some(Refusal::Alignment));
        assert_eq!(refused(good, &mut Ranges(vec![(ib, 6, 0x20_0000)])), Some(Refusal::NoCopy));
        // A packed buffer whose header is not readable.
        assert_eq!(refused(Raw { index_format: 53, ib: 8, ..good }, &mut sources), Some(Refusal::Unreadable));
        // The quantised format without a readable header.
        assert_eq!(refused(Raw { vertex_format: 16, stride: 8, vb: 16, ..good }, &mut sources), Some(Refusal::Header));
    }

    #[test]
    fn the_prebuild_is_told_the_hosts_formats() {
        let packed = Raw { vertex_format: 16, index_format: 53, indices: 10, vertices: 4, stride: 8 | 0x8000, vb: 0x40, ib: 0x80, ..Default::default() };
        let d = describe(&raw const packed as u64, 7).unwrap();
        // SAFETY: triangles.
        let t = unsafe { d.desc.Anonymous.Triangles };
        assert_eq!(t.VertexFormat, DXGI_FORMAT_R32G32B32_FLOAT);
        assert_eq!(t.VertexBuffer.StrideInBytes, 12);
        assert_eq!(t.IndexFormat, DXGI_FORMAT_R16_UINT);
        assert_eq!(t.IndexCount, 9, "three indices a whole triangle");
        assert_eq!((t.IndexBuffer, t.VertexBuffer.StartAddress, t.Transform3x4), (7, 7, 0));
        assert!(d.swap);
        assert_eq!(d.stride, 8);
    }

    /// The packed format's corners 0 and 2 change places where the stride's
    /// bit 15 is clear (the default, run Test 12), where it is set with
    /// `MUD_RT_SWAP_INVERT=0` (larp's reading).
    #[test]
    fn packed_corners_swap_where_bit_15_is_clear() {
        assert!(packed_swap(false, true));
        assert!(!packed_swap(true, true));
        assert!(packed_swap(true, false));
        assert!(!packed_swap(false, false));
        if std::env::var_os("MUD_RT_SWAP_INVERT").is_none() {
            assert!(!swap_invert(), "off by default since 2026-12-13");
        }
    }

    #[test]
    fn a_packed_buffers_length_reaches_its_furthest_block() {
        // Two blocks, the second's base 0x1_0005 (bit 14 of its first dword
        // is bit 16 of the base), 3 triangle dwords.
        let mut words = vec![2u32, 3, 0];
        words.extend([0, 0, 0, 0]);
        words.extend([1 << 14, 5, 0, 0]);
        let ib = words.as_ptr() as u64;
        assert_eq!(packed_len(ib), 12 + 32 + 12 + 2 * 0x1_0005 + 256 + 4);
    }
}
