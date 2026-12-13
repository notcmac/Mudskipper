//! The builds' three compute passes (`plan-dxr-port.md`, phase 5;
//! ported from larp `larp-gpu\src\rt.rs` `DECODE`, `POSITIONS`,
//! `INSTANCES`, GPL-3.0-or-later), compiled with FXC for `cs_5_1` as larp
//! does, each with its root signature in its source:
//!
//! - [`DECODE`]: the console's packed index format 53 into R16 indices;
//! - [`CLAMP`]: the plain index formats copied as they are; both make a
//!   triangle naming a vertex past its geometry's empty, as the build reads
//!   vertices by the indices with no end (run R27's page fault);
//! - [`POSITIONS`]: the console's quantised vertex format 16 into float3;
//! - [`INSTANCES`]: each instance's bottom level named by its title address
//!   rewritten to the host structure's card address, found by a binary
//!   search in a table of (name, card address) sorted by name; an instance
//!   whose bottom level has no host structure gets mask 0 and no structure,
//!   in its place (instance indices do not move). With the positions' pool
//!   on it also writes the top level's instance array (phase 6): a dword an
//!   instance, the pool offset of its bottom level's copy of positions, or
//!   [`NONE`];
//! - [`TRIANGLES`] (phase 6): a bottom level's copy of its triangles'
//!   positions in the pool, which the replacements that declare positions
//!   read (`super::replace::View::positions`).
//!
//! Each has a CPU twin ([`decode_cpu`], [`positions_cpu`], [`instances_cpu`],
//! [`triangles_cpu`]) that the tests hold the card's output against.

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{PCSTR, s};

/// The console's packed index buffer (format 53) as R16 indices, one pair of
/// triangles a thread (six indices, three whole dwords at 12 bytes a pair:
/// no two threads write one dword). The last pair of an odd count has a
/// second triangle of 0 0 0, past the build's index count. At `bias` bytes
/// into t0: a 12-byte header (dword 0 bits 16:0 the block records, dword 1
/// the triangle dwords), the 16-byte block records, a dword a triangle
/// (corners in bits 6:0, 13:7, 20:14, block in 31:21), then the 16-bit
/// indices; a block's base in indices is its record's dword 0 bit 14 << 16 |
/// dword 1 bits 15:0. A triangle past the triangle dwords is 0 0 0. `swap`:
/// corners 0 and 2 change places. So is one naming a block past the
/// records, or (`vertices` not 0) a vertex at or past `vertices`: the build
/// reads vertices by the indices with no end, and such a triangle read the
/// card's memory past the title's vertex buffer (2026-12-10, run R27's
/// page fault: the vertex 0xFFFF of a stride of 128 bytes, 0x7FFF80 past
/// a 4 KiB buffer's copy). A triangle of 0 0 0 is empty: no ray hits it.
pub(crate) const DECODE: &str = r#"
#define RS "RootConstants(num32BitConstants=4, b0), SRV(t0), UAV(u0)"
cbuffer C : register(b0) { uint triangles; uint swap; uint bias; uint vertices; };
ByteAddressBuffer ib : register(t0);
RWByteAddressBuffer outb : register(u0);
uint u16at(uint o) {
    uint a = bias + o;
    uint w = ib.Load(a & ~3u);
    return (w >> ((a & 2u) * 8u)) & 0xFFFFu;
}
uint3 corners(uint t, uint first, uint words, uint blocks) {
    if (t >= triangles || t >= words) return uint3(0u, 0u, 0u);
    uint tri = ib.Load(bias + first + 4u * t);
    if ((tri >> 21) >= blocks) return uint3(0u, 0u, 0u);
    uint2 rec = ib.Load2(bias + 12u + 16u * (tri >> 21));
    uint base = (((rec.x >> 14) & 1u) << 16) | (rec.y & 0xFFFFu);
    uint at = first + 4u * words;
    uint c0 = tri & 0x7Fu;
    uint c1 = (tri >> 7) & 0x7Fu;
    uint c2 = (tri >> 14) & 0x7Fu;
    if (swap != 0u) { uint c = c0; c0 = c2; c2 = c; }
    uint3 c = uint3(u16at(at + 2u * (base + c0)), u16at(at + 2u * (base + c1)), u16at(at + 2u * (base + c2)));
    if (vertices != 0u && max(c.x, max(c.y, c.z)) >= vertices) return uint3(0u, 0u, 0u);
    return c;
}
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint p = id.x;
    if (2u * p >= triangles) return;
    uint blocks = ib.Load(bias) & 0x1FFFFu;
    uint words = ib.Load(bias + 4u);
    uint first = 12u + 16u * blocks;
    uint3 a = corners(2u * p, first, words, blocks);
    uint3 b = corners(2u * p + 1u, first, words, blocks);
    outb.Store3(12u * p, uint3(a.x | (a.y << 16), a.z | (b.x << 16), b.y | (b.z << 16)));
}
"#;

/// The title's plain index buffers (R16, `size` 2; R32, 4) copied as the
/// build reads them, each triangle naming a vertex at or past `vertices`
/// (not 0) made 0 0 0, an empty triangle no ray hits ([`DECODE`] says why).
/// R16: a pair of triangles a thread, as [`DECODE`] writes them (the last
/// pair of an odd count with a second of 0 0 0); R32: a triangle a thread.
/// At `bias` bytes into t0. `size` bits 7:0 the bytes of an index; its bit
/// 8 (`MUD_RT_SWAP_PLAIN`, a test): corners 0 and 2 change places, as
/// [`DECODE`]'s `swap`.
pub(crate) const CLAMP: &str = r#"
#define RS "RootConstants(num32BitConstants=4, b0), SRV(t0), UAV(u0)"
cbuffer C : register(b0) { uint triangles; uint size; uint bias; uint vertices; };
ByteAddressBuffer ib : register(t0);
RWByteAddressBuffer outb : register(u0);
uint index_of(uint k) {
    if ((size & 0xFFu) == 2u) {
        uint a = bias + 2u * k;
        return (ib.Load(a & ~3u) >> ((a & 2u) * 8u)) & 0xFFFFu;
    }
    return ib.Load(bias + 4u * k);
}
uint3 triangle_of(uint t) {
    if (t >= triangles) return uint3(0u, 0u, 0u);
    uint3 c = uint3(index_of(3u * t), index_of(3u * t + 1u), index_of(3u * t + 2u));
    if (vertices != 0u && max(c.x, max(c.y, c.z)) >= vertices) return uint3(0u, 0u, 0u);
    return (size & 0x100u) != 0u ? c.zyx : c;
}
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint p = id.x;
    if ((size & 0xFFu) == 2u) {
        if (2u * p >= triangles) return;
        uint3 a = triangle_of(2u * p);
        uint3 b = triangle_of(2u * p + 1u);
        outb.Store3(12u * p, uint3(a.x | (a.y << 16), a.z | (b.x << 16), b.y | (b.z << 16)));
    } else {
        if (p >= triangles) return;
        outb.Store3(12u * p, triangle_of(p));
    }
}
"#;

/// The bytes [`CLAMP`] writes for `triangles` triangles of `size`-byte
/// indices, on 256.
pub(crate) fn clamped_bytes(triangles: u32, size: u32) -> u64 {
    if size == 4 { (u64::from(triangles) * 12).next_multiple_of(256) } else { decoded_bytes(triangles) }
}

/// The console's vertex format 16, a quantised position of 8 bytes, as its
/// builder decodes it, written as R32G32B32_FLOAT, one vertex a thread.
/// `HEADER` (32) bytes before the vertices (at `bias` bytes into t0): the
/// offset (3 floats) and a mode dword, then the scale (3 floats). A vertex
/// is two dwords d0, d1 at the stride's step: a = d0 bits 31:8, b = d1 bits
/// 15:0 << 8 | d0 bits 7:0, c = d1 bits 31:16, as unsigned integers; p =
/// (a, b, c) * scale + offset per component. The mode orders p's components
/// as x, y, z: 0 (p2, p1, p0), 1 (p1, p2, p0), any other (p0, p1, p2).
///
/// `guard` not 0 ([`pos_guard`], `MUD_RT_POS_GUARD`, 2026-12-13; ported
/// from vodka's `POSITIONS` in crates/larp-gpu/src/rt.rs, LarpCity #2004,
/// GPL-3.0): a vertex any of whose coordinates is no number, infinite or
/// past 1e10 (0x501502F9) in size is written as three quiet NaNs, which
/// D3D12 takes as an inactive triangle.
pub(crate) const POSITIONS: &str = r#"
#define RS "RootConstants(num32BitConstants=4, b0), SRV(t0), UAV(u0)"
cbuffer C : register(b0) { uint vertices; uint stride; uint bias; uint guard; };
ByteAddressBuffer vb : register(t0);
RWByteAddressBuffer outb : register(u0);
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint v = id.x;
    if (v >= vertices) return;
    uint4 head = vb.Load4(bias);
    float3 offset = asfloat(head.xyz);
    float3 scale = asfloat(vb.Load3(bias + 16u));
    uint2 d = vb.Load2(bias + 32u + stride * v);
    float3 q = float3(float(d.x >> 8), float(((d.y & 0xFFFFu) << 8) | (d.x & 0xFFu)), float(d.y >> 16));
    float3 p = q * scale + offset;
    float3 o = head.w == 0u ? p.zyx : (head.w == 1u ? p.yzx : p);
    uint3 u = asuint(o);
    uint3 m = u & 0x7FFFFFFFu;
    if (guard != 0u && (m.x > 0x501502F9u || m.y > 0x501502F9u || m.z > 0x501502F9u)) {
        u = uint3(0x7FC00000u, 0x7FC00000u, 0x7FC00000u);
    }
    outb.Store3(12u * v, u);
}
"#;

/// `MUD_RT_POS_GUARD=1` (a test, off by default, 2026-12-13; ported from
/// vodka's `POSITIONS` pass, crates/larp-gpu/src/rt.rs, LarpCity #2004,
/// GPL-3.0): the console's quantised positions (format 16) are decoded with
/// [`POSITIONS`]' guard: a vertex any of whose coordinates is no number,
/// infinite or past 1e10 in size is written as three quiet NaNs, an inactive
/// triangle no ray hits. Without it such a vertex (a header or a scale read
/// from bytes that are not the title's) makes a triangle that can reach
/// across the world. Read once, said once when on.
pub(crate) fn pos_guard() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        // (on by default since 2026-12-13 (the user tested them together and said: make those defaults); `0` or `off` turns it off.)
        let on = std::env::var("MUD_RT_POS_GUARD").map_or(true, |v| !matches!(v.trim(), "0" | "off"));
        if on {
            tracing::warn!("host ray tracing: quantised positions that are no number, infinite or past 1e10 make inactive triangles (MUD_RT_POS_GUARD)");
        }
        on
    })
}

/// The title's instance descriptions (64 bytes, the bottom level's title
/// address at +56) with that address replaced by its host structure's,
/// found in the table of (name, card address) pairs (16 bytes each) sorted
/// by name, and the flags byte (+55) cut to the four D3D12 instance flags
/// (the title's can hold 0xC0, which is no D3D12 flag). An instance whose
/// structure is not in the table gets mask 0 and no structure.
///
/// With `arrays` bit 0 set, beside the table a dword an entry (t2): the
/// pool offset of the entry's copy of positions, or [`NONE`]; instance i's
/// goes to dword i of the instance array (u1), [`NONE`] for an instance
/// that names no bottom level or one the table lacks (larp's `INSTANCES`).
/// With its bit 1 set (`MUD_RT_FLIP_WINDING`, a test), each instance's
/// D3D12 front-counter-clockwise flag is turned over; with its bit 2
/// (`MUD_RT_CULL_ALL`, a test), each one's cull-disable flag is cleared.
pub(crate) const INSTANCES: &str = r#"
#define RS "RootConstants(num32BitConstants=4, b0), SRV(t0), SRV(t1), UAV(u0), SRV(t2), UAV(u1)"
cbuffer C : register(b0) { uint count; uint entries; uint bias; uint arrays; };
ByteAddressBuffer src : register(t0);
ByteAddressBuffer table : register(t1);
RWByteAddressBuffer outb : register(u0);
ByteAddressBuffer copies : register(t2);
RWByteAddressBuffer arrayb : register(u1);
bool before(uint2 a, uint2 b) { return a.y < b.y || (a.y == b.y && a.x < b.x); }
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint i = id.x;
    if (i >= count) return;
    uint at = bias + 64u * i;
    uint4 d0 = src.Load4(at);
    uint4 d1 = src.Load4(at + 16u);
    uint4 d2 = src.Load4(at + 32u);
    uint4 d3 = src.Load4(at + 48u);
    d3.y &= 0x0FFFFFFFu;
    if ((arrays & 2u) != 0u) d3.y ^= 0x02000000u;
    if ((arrays & 4u) != 0u) d3.y &= 0xFEFFFFFFu;
    uint2 blas = d3.zw;
    uint copy = 4294967295u;
    if (blas.x != 0u || blas.y != 0u) {
        uint lo = 0u;
        uint hi = entries;
        while (lo < hi) {
            uint mid = (lo + hi) / 2u;
            if (before(table.Load2(16u * mid), blas)) lo = mid + 1u; else hi = mid;
        }
        bool found = false;
        if (lo < entries) {
            uint2 k = table.Load2(16u * lo);
            found = k.x == blas.x && k.y == blas.y;
        }
        if (found) {
            d3.zw = table.Load2(16u * lo + 8u);
            if ((arrays & 1u) != 0u) copy = copies.Load(4u * lo);
        } else {
            d3.x &= 0x00FFFFFFu;
            d3.zw = uint2(0u, 0u);
        }
    }
    outb.Store4(64u * i, d0);
    outb.Store4(64u * i + 16u, d1);
    outb.Store4(64u * i + 32u, d2);
    outb.Store4(64u * i + 48u, d3);
    if ((arrays & 1u) != 0u) arrayb.Store(4u * i, copy);
}
"#;

/// An instance array's dword for an instance whose bottom level has no copy
/// of positions (larp's `NONE`).
pub(crate) const NONE: u32 = u32::MAX;

/// A bottom level's copy of its triangles' positions in the pool, one
/// geometry a dispatch, from the inputs its build reads (larp's
/// `TRIANGLES`): vertices at `vbias` bytes into t0 (stride, count, the DXGI
/// format the build takes: the decoded format 16 is R32G32B32_FLOAT),
/// indices at `ibias` into t1 (2 or 4 bytes; 0: none, the vertices in
/// threes), the Transform3x4 at `tbias` into t2 (when `transform`), into u0
/// from the copy's start. A vertex is decoded as D3D12 reads it: UNORM n /
/// (2^b - 1), SNORM max(n / (2^(b-1) - 1), -1), a two-component format's z
/// 0. An index past the vertices reads the last vertex. Thread 0 writes the
/// geometry's dword of the header (the first geometry's the count, the
/// last's the total); the threads step by `threads`.
///
/// A copy: dword 0 the geometries G, dwords 1 to G the first triangle of
/// each, dword G + 1 the triangles; from byte 4 (G + 2) 36 bytes a triangle,
/// its three vertices' float3 in the order of its indices, after the
/// geometry's transform (the bottom level's space).
pub(crate) const TRIANGLES: &str = r#"
#define RS "RootConstants(num32BitConstants=16, b0), SRV(t0), SRV(t1), SRV(t2), UAV(u0)"
cbuffer C : register(b0) {
    uint triangles; uint first; uint geometry; uint geometries;
    uint format; uint stride; uint vertices; uint vbias;
    uint index_size; uint ibias; uint transform; uint tbias;
    uint threads; uint unused0; uint unused1; uint unused2;
};
ByteAddressBuffer vb : register(t0);
ByteAddressBuffer ib : register(t1);
ByteAddressBuffer tf : register(t2);
RWByteAddressBuffer outb : register(u0);
uint byte_at(uint a) { return (vb.Load(a & ~3u) >> ((a & 3u) * 8u)) & 0xFFu; }
uint half_at(uint a) { return (vb.Load(a & ~3u) >> ((a & 2u) * 8u)) & 0xFFFFu; }
float unorm16(uint h) { return float(h) / 65535.0; }
float snorm16(uint h) { return max(float(asint(h << 16u) >> 16) / 32767.0, -1.0); }
float unorm8(uint b) { return float(b) / 255.0; }
float snorm8(uint b) { return max(float(asint(b << 24u) >> 24) / 127.0, -1.0); }
float3 vertex(uint v) {
    uint a = vbias + stride * min(v, max(vertices, 1u) - 1u);
    if (format == 6u) return asfloat(vb.Load3(a));
    if (format == 10u) return f16tof32(uint3(half_at(a), half_at(a + 2u), half_at(a + 4u)));
    if (format == 34u) return float3(f16tof32(uint2(half_at(a), half_at(a + 2u))), 0.0);
    if (format == 13u) return float3(snorm16(half_at(a)), snorm16(half_at(a + 2u)), snorm16(half_at(a + 4u)));
    if (format == 37u) return float3(snorm16(half_at(a)), snorm16(half_at(a + 2u)), 0.0);
    if (format == 11u) return float3(unorm16(half_at(a)), unorm16(half_at(a + 2u)), unorm16(half_at(a + 4u)));
    if (format == 35u) return float3(unorm16(half_at(a)), unorm16(half_at(a + 2u)), 0.0);
    if (format == 24u) {
        uint w = vb.Load(a);
        return float3(float(w & 0x3FFu), float((w >> 10) & 0x3FFu), float((w >> 20) & 0x3FFu)) / 1023.0;
    }
    if (format == 28u) return float3(unorm8(byte_at(a)), unorm8(byte_at(a + 1u)), unorm8(byte_at(a + 2u)));
    if (format == 31u) return float3(snorm8(byte_at(a)), snorm8(byte_at(a + 1u)), snorm8(byte_at(a + 2u)));
    if (format == 49u) return float3(unorm8(byte_at(a)), unorm8(byte_at(a + 1u)), 0.0);
    if (format == 51u) return float3(snorm8(byte_at(a)), snorm8(byte_at(a + 1u)), 0.0);
    return float3(0.0, 0.0, 0.0);
}
uint index_of(uint k) {
    if (index_size == 0u) return k;
    if (index_size == 2u) {
        uint a = ibias + 2u * k;
        return (ib.Load(a & ~3u) >> ((a & 2u) * 8u)) & 0xFFFFu;
    }
    return ib.Load(ibias + 4u * k);
}
float3 placed(float3 p) {
    if (transform == 0u) return p;
    float4 r0 = asfloat(tf.Load4(tbias));
    float4 r1 = asfloat(tf.Load4(tbias + 16u));
    float4 r2 = asfloat(tf.Load4(tbias + 32u));
    return float3(dot(r0.xyz, p) + r0.w, dot(r1.xyz, p) + r1.w, dot(r2.xyz, p) + r2.w);
}
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (id.x == 0u) {
        if (geometry == 0u) outb.Store(0u, geometries);
        outb.Store(4u + 4u * geometry, first);
        if (geometry + 1u == geometries) outb.Store(8u + 4u * geometry, first + triangles);
    }
    uint area = 4u * (geometries + 2u);
    for (uint t = id.x; t < triangles; t += threads) {
        float3 p0 = placed(vertex(index_of(3u * t)));
        float3 p1 = placed(vertex(index_of(3u * t + 1u)));
        float3 p2 = placed(vertex(index_of(3u * t + 2u)));
        uint at = area + 36u * (first + t);
        outb.Store3(at, asuint(p0));
        outb.Store3(at + 12u, asuint(p1));
        outb.Store3(at + 24u, asuint(p2));
    }
}
"#;

/// [`TRIANGLES`] for a whole bottom level in one dispatch
/// (`MUD_RT_COPY_ONE`): the geometries' descriptions in a table (t3, 48
/// bytes each: triangles, first, format, stride, vertices, vbias,
/// index_size, ibias, transform, tbias and two unused), their vertices,
/// indices and transforms at their biases into one window each (t0, t1,
/// t2: the lowest of their addresses), the copy into u0. A thread finds its
/// triangle's geometry by a binary search of the firsts; the threads below
/// the geometries' count write the header, as [`TRIANGLES`]'s dispatches
/// do one a geometry. The same copy, byte for byte.
pub(crate) const TRIANGLES_ONE: &str = r#"
#define RS "RootConstants(num32BitConstants=4, b0), SRV(t0), SRV(t1), SRV(t2), SRV(t3), UAV(u0)"
cbuffer C : register(b0) { uint geometries; uint total; uint threads; uint unused0; };
ByteAddressBuffer vb : register(t0);
ByteAddressBuffer ib : register(t1);
ByteAddressBuffer tf : register(t2);
ByteAddressBuffer table : register(t3);
RWByteAddressBuffer outb : register(u0);
struct G { uint triangles; uint first; uint format; uint stride; uint vertices; uint vbias; uint index_size; uint ibias; uint transform; uint tbias; };
G geometry_at(uint g) {
    uint4 a = table.Load4(48u * g);
    uint4 b = table.Load4(48u * g + 16u);
    uint4 c = table.Load4(48u * g + 32u);
    G r;
    r.triangles = a.x; r.first = a.y; r.format = a.z; r.stride = a.w;
    r.vertices = b.x; r.vbias = b.y; r.index_size = b.z; r.ibias = b.w;
    r.transform = c.x; r.tbias = c.y;
    return r;
}
uint byte_at(uint a) { return (vb.Load(a & ~3u) >> ((a & 3u) * 8u)) & 0xFFu; }
uint half_at(uint a) { return (vb.Load(a & ~3u) >> ((a & 2u) * 8u)) & 0xFFFFu; }
float unorm16(uint h) { return float(h) / 65535.0; }
float snorm16(uint h) { return max(float(asint(h << 16u) >> 16) / 32767.0, -1.0); }
float unorm8(uint b) { return float(b) / 255.0; }
float snorm8(uint b) { return max(float(asint(b << 24u) >> 24) / 127.0, -1.0); }
float3 vertex(G g, uint v) {
    uint a = g.vbias + g.stride * min(v, max(g.vertices, 1u) - 1u);
    uint format = g.format;
    if (format == 6u) return asfloat(vb.Load3(a));
    if (format == 10u) return f16tof32(uint3(half_at(a), half_at(a + 2u), half_at(a + 4u)));
    if (format == 34u) return float3(f16tof32(uint2(half_at(a), half_at(a + 2u))), 0.0);
    if (format == 13u) return float3(snorm16(half_at(a)), snorm16(half_at(a + 2u)), snorm16(half_at(a + 4u)));
    if (format == 37u) return float3(snorm16(half_at(a)), snorm16(half_at(a + 2u)), 0.0);
    if (format == 11u) return float3(unorm16(half_at(a)), unorm16(half_at(a + 2u)), unorm16(half_at(a + 4u)));
    if (format == 35u) return float3(unorm16(half_at(a)), unorm16(half_at(a + 2u)), 0.0);
    if (format == 24u) {
        uint w = vb.Load(a);
        return float3(float(w & 0x3FFu), float((w >> 10) & 0x3FFu), float((w >> 20) & 0x3FFu)) / 1023.0;
    }
    if (format == 28u) return float3(unorm8(byte_at(a)), unorm8(byte_at(a + 1u)), unorm8(byte_at(a + 2u)));
    if (format == 31u) return float3(snorm8(byte_at(a)), snorm8(byte_at(a + 1u)), snorm8(byte_at(a + 2u)));
    if (format == 49u) return float3(unorm8(byte_at(a)), unorm8(byte_at(a + 1u)), 0.0);
    if (format == 51u) return float3(snorm8(byte_at(a)), snorm8(byte_at(a + 1u)), 0.0);
    return float3(0.0, 0.0, 0.0);
}
uint index_of(G g, uint k) {
    if (g.index_size == 0u) return k;
    if (g.index_size == 2u) {
        uint a = g.ibias + 2u * k;
        return (ib.Load(a & ~3u) >> ((a & 2u) * 8u)) & 0xFFFFu;
    }
    return ib.Load(g.ibias + 4u * k);
}
float3 placed(G g, float3 p) {
    if (g.transform == 0u) return p;
    float4 r0 = asfloat(tf.Load4(g.tbias));
    float4 r1 = asfloat(tf.Load4(g.tbias + 16u));
    float4 r2 = asfloat(tf.Load4(g.tbias + 32u));
    return float3(dot(r0.xyz, p) + r0.w, dot(r1.xyz, p) + r1.w, dot(r2.xyz, p) + r2.w);
}
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    for (uint h = id.x; h < geometries; h += threads) {
        outb.Store(4u + 4u * h, table.Load(48u * h + 4u));
    }
    if (id.x == 0u) {
        outb.Store(0u, geometries);
        outb.Store(4u + 4u * geometries, total);
    }
    uint area = 4u * (geometries + 2u);
    for (uint t = id.x; t < total; t += threads) {
        // The last geometry that begins at or before the triangle.
        uint lo = 0u;
        uint hi = geometries;
        while (hi - lo > 1u) {
            uint mid = (lo + hi) / 2u;
            if (table.Load(48u * mid + 4u) <= t) lo = mid; else hi = mid;
        }
        G g = geometry_at(lo);
        uint k = t - g.first;
        float3 p0 = placed(g, vertex(g, index_of(g, 3u * k)));
        float3 p1 = placed(g, vertex(g, index_of(g, 3u * k + 1u)));
        float3 p2 = placed(g, vertex(g, index_of(g, 3u * k + 2u)));
        uint at = area + 36u * t;
        outb.Store3(at, asuint(p0));
        outb.Store3(at + 12u, asuint(p1));
        outb.Store3(at + 24u, asuint(p2));
    }
}
"#;

/// The bytes of a geometry's description in [`TRIANGLES_ONE`]'s table.
pub(crate) const ONE_RECORD: u64 = 48;

/// The bytes [`DECODE`] writes for `triangles` triangles, on 256: 12 a pair.
pub(crate) fn decoded_bytes(triangles: u32) -> u64 {
    (u64::from(triangles.div_ceil(2)) * 12).next_multiple_of(256)
}

/// The bytes [`POSITIONS`] writes for `vertices` vertices, on 256.
pub(crate) fn positions_bytes(vertices: u32) -> u64 {
    (u64::from(vertices) * 12).next_multiple_of(256)
}

/// A pass of ours: its root signature (root parameters in the order of its
/// source's: the constants, then the views) and pipeline.
pub(crate) struct Pass {
    pub(crate) root: ID3D12RootSignature,
    pub(crate) pso: ID3D12PipelineState,
}

/// The passes.
pub(crate) struct Passes {
    pub(crate) decode: Pass,
    /// [`CLAMP`].
    pub(crate) clamp: Pass,
    pub(crate) positions: Pass,
    pub(crate) instances: Pass,
    pub(crate) triangles: Pass,
    /// [`TRIANGLES_ONE`] (`MUD_RT_COPY_ONE`).
    pub(crate) triangles_one: Pass,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Passes {}
// SAFETY: as above.
unsafe impl Sync for Passes {}

impl Passes {
    /// The four, made on `device`; `None` (said) where one does not
    /// compile or has no pipeline.
    pub(crate) fn new(device: &ID3D12Device) -> Option<Passes> {
        Some(Passes {
            decode: pass(device, "packed indices", DECODE)?,
            clamp: pass(device, "plain indices", CLAMP)?,
            positions: pass(device, "quantised positions", POSITIONS)?,
            instances: pass(device, "instances", INSTANCES)?,
            triangles: pass(device, "triangle positions", TRIANGLES)?,
            triangles_one: pass(device, "triangle positions, a bottom level at once", TRIANGLES_ONE)?,
        })
    }
}

impl Pass {
    /// Sets the pass's root signature and pipeline on `list`.
    pub(crate) fn bind(&self, list: &ID3D12GraphicsCommandList4) {
        // SAFETY: an open list; the objects live as long as the passes.
        unsafe {
            list.SetComputeRootSignature(&self.root);
            list.SetPipelineState(&self.pso);
        }
    }
}

/// `source` compiled with FXC for `cs_5_1`, its root signature from the
/// source's attribute.
fn pass(device: &ID3D12Device, what: &str, source: &str) -> Option<Pass> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the call; the out pointers
    // are ours.
    let compiled = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            PCSTR::null(),
            None,
            None,
            s!("main"),
            s!("cs_5_1"),
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    let blob_bytes = |b: &ID3DBlob| {
        // SAFETY: the blob's own bytes, alive while it is.
        unsafe { std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize()) }.to_vec()
    };
    if compiled.is_err() {
        let text = errors.map(|e| String::from_utf8_lossy(&blob_bytes(&e)).into_owned());
        tracing::warn!(what, errors = text.unwrap_or_default(), "host ray tracing: a pass of ours does not compile");
        return None;
    }
    let bytes = blob_bytes(&code?);
    // SAFETY: the compiled bytes hold the root signature; the root signature
    // outlives the pipeline's creation.
    let made = unsafe {
        device.CreateRootSignature::<ID3D12RootSignature>(0, &bytes).and_then(|root| {
            let pso = device.CreateComputePipelineState::<ID3D12PipelineState>(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() },
                ..Default::default()
            })?;
            Ok(Pass { root, pso })
        })
    };
    match made {
        Ok(pass) => Some(pass),
        Err(e) => {
            tracing::warn!(what, error = %e, "host ray tracing: a pass of ours has no pipeline");
            None
        }
    }
}

#[cfg(test)]
/// [`DECODE`] on the CPU: the R16 indices it writes (in pairs of
/// triangles, a second of 0 0 0 after an odd count) from the packed buffer
/// at `bias` bytes into `buffer`. A read past `buffer` reads 0.
pub(crate) fn decode_cpu(buffer: &[u8], bias: usize, triangles: u32, swap: bool, vertices: u32) -> Vec<u16> {
    let load = |a: usize| -> u32 {
        let mut w = [0u8; 4];
        for (k, b) in w.iter_mut().enumerate() {
            *b = buffer.get(a + k).copied().unwrap_or(0);
        }
        u32::from_le_bytes(w)
    };
    let u16at = |o: usize| -> u32 {
        let a = bias + o;
        (load(a & !3) >> ((a & 2) * 8)) & 0xFFFF
    };
    let blocks = (load(bias) & 0x1FFFF) as usize;
    let words = load(bias + 4);
    let first = 12 + 16 * blocks;
    let corners = |t: u32| -> [u32; 3] {
        if t >= triangles || t >= words {
            return [0; 3];
        }
        let tri = load(bias + first + 4 * t as usize);
        if (tri >> 21) as usize >= blocks {
            return [0; 3];
        }
        let rec = bias + 12 + 16 * (tri >> 21) as usize;
        let (x, y) = (load(rec), load(rec + 4));
        let base = (((x >> 14) & 1) << 16) | (y & 0xFFFF);
        let at = first + 4 * words as usize;
        let mut c = [tri & 0x7F, (tri >> 7) & 0x7F, (tri >> 14) & 0x7F];
        if swap {
            c.swap(0, 2);
        }
        let c = c.map(|c| u16at(at + 2 * (base + c) as usize));
        if vertices != 0 && c.iter().any(|&i| i >= vertices) { [0; 3] } else { c }
    };
    let mut out = Vec::new();
    for p in 0..triangles.div_ceil(2) {
        out.extend(corners(2 * p).into_iter().chain(corners(2 * p + 1)).map(|i| i as u16));
    }
    out
}

#[cfg(test)]
/// [`CLAMP`] on the CPU: the indices it writes for `triangles` triangles of
/// `indices` bounded at `vertices` (not 0), in pairs of triangles with
/// `pairs` (R16, a second of 0 0 0 after an odd count); corners 0 and 2
/// swapped with `swap`.
pub(crate) fn clamp_cpu(indices: &[u32], triangles: u32, vertices: u32, pairs: bool, swap: bool) -> Vec<u32> {
    let triangle = |t: u32| -> [u32; 3] {
        if t >= triangles {
            return [0; 3];
        }
        let c: [u32; 3] = std::array::from_fn(|k| indices.get(3 * t as usize + k).copied().unwrap_or(0));
        if vertices != 0 && c.iter().any(|&i| i >= vertices) {
            [0; 3]
        } else if swap {
            [c[2], c[1], c[0]]
        } else {
            c
        }
    };
    let n = if pairs { triangles.div_ceil(2) * 2 } else { triangles };
    (0..n).flat_map(triangle).collect()
}

#[cfg(test)]
/// [`POSITIONS`] on the CPU: one vertex (dwords `d0`, `d1`) with its
/// geometry's header (8 dwords).
pub(crate) fn positions_cpu(header: &[u32; 8], d0: u32, d1: u32) -> [f32; 3] {
    let q = [d0 >> 8, ((d1 & 0xFFFF) << 8) | (d0 & 0xFF), d1 >> 16];
    let p: [f32; 3] = std::array::from_fn(|i| q[i] as f32 * f32::from_bits(header[4 + i]) + f32::from_bits(header[i]));
    match header[3] {
        0 => [p[2], p[1], p[0]],
        1 => [p[1], p[2], p[0]],
        _ => p,
    }
}

#[cfg(test)]
/// [`POSITIONS`]' guard on the CPU (`MUD_RT_POS_GUARD`, 2026-12-13): the
/// bits written for a decoded vertex `p`, three quiet NaNs where a
/// coordinate is no number, infinite or past 1e10 in size.
pub(crate) fn position_guarded_cpu(p: [f32; 3]) -> [u32; 3] {
    let u = p.map(f32::to_bits);
    if u.iter().any(|&b| b & 0x7FFF_FFFF > 0x5015_02F9) { [0x7FC0_0000; 3] } else { u }
}

#[cfg(test)]
/// [`INSTANCES`] on the CPU: the instances as the pass writes them, from
/// the title's and the table of (name, card address) sorted by name, how
/// many named a structure the table does not have, and the instance array
/// from `copies` (a pool offset an entry of the table); `bits` as the
/// pass's: 2 each front-counter-clockwise flag turned over, 4 each
/// cull-disable flag cleared.
pub(crate) fn instances_cpu(instances: &[[u32; 16]], table: &[(u64, u64)], copies: &[u32], bits: u32) -> (Vec<[u32; 16]>, u64, Vec<u32>) {
    let mut misses = 0;
    let mut array = Vec::new();
    let out = instances
        .iter()
        .map(|d| {
            let mut d = *d;
            d[13] &= 0x0FFF_FFFF;
            if bits & 2 != 0 {
                d[13] ^= 0x0200_0000;
            }
            if bits & 4 != 0 {
                d[13] &= 0xFEFF_FFFF;
            }
            let blas = u64::from(d[14]) | u64::from(d[15]) << 32;
            let mut copy = NONE;
            if blas != 0 {
                match table.binary_search_by_key(&blas, |e| e.0) {
                    Ok(k) => {
                        d[14] = table[k].1 as u32;
                        d[15] = (table[k].1 >> 32) as u32;
                        copy = copies.get(k).copied().unwrap_or(NONE);
                    }
                    Err(_) => {
                        d[12] &= 0x00FF_FFFF;
                        d[14] = 0;
                        d[15] = 0;
                        misses += 1;
                    }
                }
            }
            array.push(copy);
            d
        })
        .collect();
    (out, misses, array)
}

/// The bytes of a copy of positions of `triangles` triangles in
/// `geometries` geometries ([`TRIANGLES`]).
pub(crate) fn copy_bytes(geometries: usize, triangles: u64) -> u64 {
    4 * (geometries as u64 + 2) + 36 * triangles
}

#[cfg(test)]
/// [`TRIANGLES`] on the CPU, for float3 vertices: the copy of geometries of
/// (positions, indices (empty: in threes), transform).
pub(crate) fn triangles_cpu(geometries: &[(&[[f32; 3]], &[u32], Option<[f32; 12]>)]) -> Vec<u32> {
    let mut out = vec![geometries.len() as u32];
    let mut first = 0u32;
    let mut points = Vec::new();
    for (vertices, indices, transform) in geometries {
        out.push(first);
        let count = if indices.is_empty() { vertices.len() / 3 } else { indices.len() / 3 } as u32;
        for k in 0..3 * count as usize {
            let i = if indices.is_empty() { k } else { indices[k] as usize };
            let p = vertices[i.min(vertices.len() - 1)];
            let p = match transform {
                Some(t) => std::array::from_fn(|r| t[4 * r] * p[0] + t[4 * r + 1] * p[1] + t[4 * r + 2] * p[2] + t[4 * r + 3]),
                None => p,
            };
            points.extend(p.map(f32::to_bits));
        }
        first += count;
    }
    out.push(first);
    out.extend(points);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt::testing::{Card, readback_bytes};

    #[test]
    fn the_cpu_decode_reads_blocks_corners_and_swaps() {
        // One block at base 2, two triangles: corners (0, 1, 2) and (2, 1, 3).
        let mut w: Vec<u32> = vec![1, 2, 0];
        w.extend([0, 2, 0, 0]);
        w.push(1 << 7 | 2 << 14);
        w.push(2 | 1 << 7 | 3 << 14);
        let indices: [u16; 6] = [90, 91, 10, 11, 12, 13];
        let mut bytes: Vec<u8> = w.iter().flat_map(|d| d.to_le_bytes()).collect();
        bytes.extend(indices.iter().flat_map(|i| i.to_le_bytes()));
        assert_eq!(decode_cpu(&bytes, 0, 2, false, 0), vec![10, 11, 12, 12, 11, 13]);
        assert_eq!(decode_cpu(&bytes, 0, 2, true, 0), vec![12, 11, 10, 13, 11, 12]);
        // A vertex at or past the count: that triangle empty.
        assert_eq!(decode_cpu(&bytes, 0, 2, false, 13), vec![10, 11, 12, 0, 0, 0]);
        // Three triangles, two words: the third is 0 0 0, and so is the
        // pair's padding.
        assert_eq!(decode_cpu(&bytes, 0, 3, false, 0), vec![10, 11, 12, 12, 11, 13, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn the_cpu_positions_order_by_mode() {
        let mut header = [0u32; 8];
        header[..3].copy_from_slice(&[1.0f32, 2.0, 3.0].map(f32::to_bits));
        header[4..7].copy_from_slice(&[0.5f32, 0.25, 2.0].map(f32::to_bits));
        header[3] = 2;
        // a = 0x10, b = 0x0302 << 8 | 0x04, c = 0x0005.
        let (d0, d1) = (0x10 << 8 | 0x04, 0x0005 << 16 | 0x0302);
        let p = positions_cpu(&header, d0, d1);
        assert_eq!(p, [16.0 * 0.5 + 1.0, (0x0302 << 8 | 4) as f32 * 0.25 + 2.0, 5.0 * 2.0 + 3.0]);
        header[3] = 0;
        assert_eq!(positions_cpu(&header, d0, d1), [p[2], p[1], p[0]]);
        header[3] = 1;
        assert_eq!(positions_cpu(&header, d0, d1), [p[1], p[2], p[0]]);
    }

    /// `MUD_RT_POS_GUARD` (2026-12-13, vodka's `POSITIONS`): what is no
    /// number, infinite or past 1e10 makes the vertex three quiet NaNs; 1e10
    /// itself and anything nearer stay.
    #[test]
    fn the_cpu_position_guard_drops_what_is_far_or_no_number() {
        assert_eq!(position_guarded_cpu([1.0, -2.0, 1.0e10]), [1.0f32, -2.0, 1.0e10].map(f32::to_bits));
        assert_eq!(position_guarded_cpu([-1.0e10, 0.0, -0.0]), [-1.0e10f32, 0.0, -0.0].map(f32::to_bits));
        for bad in [f32::NAN, f32::INFINITY, -f32::INFINITY, 1.1e10, -2.0e12, f32::MAX] {
            assert_eq!(position_guarded_cpu([0.0, bad, 0.0]), [0x7FC0_0000; 3], "{bad}");
        }
        // The quiet NaN is what D3D12 takes as an inactive triangle's.
        assert!(f32::from_bits(0x7FC0_0000).is_nan());
    }

    /// The passes on the card against their CPU twins, on synthetic data.
    #[test]
    fn the_passes_match_the_cpu() {
        let Some(card) = Card::new() else { return };
        let passes = Passes::new(&card.device).expect("the passes compile and make pipelines");

        // DECODE: 1,001 triangles over three blocks, swapped, at a bias of 4.
        let triangles = 1001u32;
        let blocks = 3u32;
        let mut w: Vec<u32> = vec![0xABC0_0000 | blocks, triangles - 7, 0];
        let bases = [0u32, 300, 0x1_0010];
        for b in bases {
            w.extend([((b >> 16) & 1) << 14, b & 0xFFFF, 0, 0]);
        }
        let mut seed = 0x1234_5678u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for _ in 0..triangles - 7 {
            let r = next();
            w.push((r & 0x7F) | ((r >> 7) & 0x7F) << 7 | ((r >> 14) & 0x7F) << 14 | (r % blocks) << 21);
        }
        let index_count = (bases[2] + 128) as usize;
        let mut bytes = vec![0u8; 4];
        bytes.extend(w.iter().flat_map(|d| d.to_le_bytes()));
        bytes.extend((0..index_count).flat_map(|i| (i as u16 ^ 0x5A5A).to_le_bytes()));
        let bias = 4usize;
        // (Bounded at a vertex count some indices pass: those triangles empty.)
        let vertices = 0x5A5A ^ 40_000;
        let want = decode_cpu(&bytes, bias, triangles, true, vertices);
        assert!(want.chunks(3).any(|t| t == [0, 0, 0]) && want.chunks(3).any(|t| t != [0, 0, 0]));
        let source = card.upload(&bytes);
        let out = card.uav(decoded_bytes(triangles));
        let got = card.run(|list| {
            passes.decode.bind(list);
            // SAFETY: an open list, live buffers.
            unsafe {
                let c = [triangles, 1, bias as u32, vertices];
                list.SetComputeRoot32BitConstants(0, 4, c.as_ptr().cast(), 0);
                list.SetComputeRootShaderResourceView(1, source.GetGPUVirtualAddress());
                list.SetComputeRootUnorderedAccessView(2, out.GetGPUVirtualAddress());
                list.Dispatch(triangles.div_ceil(2).div_ceil(64), 1, 1);
            }
        });
        assert!(got);
        let back = readback_bytes(&card, &out, want.len() as u64 * 2);
        let decoded: Vec<u16> = back.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(decoded, want, "the decode on the card is the CPU's");

        // CLAMP: 301 triangles of R32 and of R16 indices, some past 1,000
        // vertices (the strip cut 0xFFFF among them), at a bias of 4 and 2,
        // and with corners 0 and 2 swapped (`MUD_RT_SWAP_PLAIN`).
        let triangles = 301u32;
        let vertices = 1000u32;
        let indices: Vec<u32> =
            (0..3 * triangles).map(|i| if i % 7 == 3 { 0xFFFF } else { (i * 37) % (vertices + 50) }).collect();
        for (size, bias, swap) in [(4u32, 4usize, false), (2, 2, true), (4, 8, true)] {
            let mut bytes = vec![0u8; bias];
            for &i in &indices {
                if size == 4 {
                    bytes.extend(i.to_le_bytes());
                } else {
                    bytes.extend((i as u16).to_le_bytes());
                }
            }
            let want = clamp_cpu(&indices, triangles, vertices, size == 2, swap);
            assert!(want.chunks(3).any(|t| t == [0, 0, 0]) && want.chunks(3).any(|t| t != [0, 0, 0]));
            let source = card.upload(&bytes);
            let out = card.uav(clamped_bytes(triangles, size));
            let threads = if size == 2 { triangles.div_ceil(2) } else { triangles };
            let got = card.run(|list| {
                passes.clamp.bind(list);
                // SAFETY: an open list, live buffers.
                unsafe {
                    let c = [triangles, size | (u32::from(swap) << 8), bias as u32, vertices];
                    list.SetComputeRoot32BitConstants(0, 4, c.as_ptr().cast(), 0);
                    list.SetComputeRootShaderResourceView(1, source.GetGPUVirtualAddress());
                    list.SetComputeRootUnorderedAccessView(2, out.GetGPUVirtualAddress());
                    list.Dispatch(threads.div_ceil(64), 1, 1);
                }
            });
            assert!(got);
            let back = readback_bytes(&card, &out, want.len() as u64 * u64::from(size));
            let clamped: Vec<u32> = if size == 4 {
                back.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
            } else {
                back.chunks_exact(2).map(|c| u32::from(u16::from_le_bytes([c[0], c[1]]))).collect()
            };
            assert_eq!(clamped, want, "the clamp of {size}-byte indices on the card is the CPU's");
        }

        // POSITIONS: 300 vertices of stride 16, mode 1.
        let vertices = 300u32;
        let stride = 16u32;
        let mut header = [0u32; 8];
        header[..3].copy_from_slice(&[-10.5f32, 3.25, 1000.0].map(f32::to_bits));
        header[3] = 1;
        header[4..7].copy_from_slice(&[0.001f32, 0.0005, 0.002].map(f32::to_bits));
        let mut bytes: Vec<u8> = vec![0; 8];
        bytes.extend(header.iter().flat_map(|d| d.to_le_bytes()));
        let mut want = Vec::new();
        for _ in 0..vertices {
            let (d0, d1) = (next(), next());
            want.push(positions_cpu(&header, d0, d1));
            let mut v = vec![0u8; stride as usize];
            v[..4].copy_from_slice(&d0.to_le_bytes());
            v[4..8].copy_from_slice(&d1.to_le_bytes());
            bytes.extend(v);
        }
        let source = card.upload(&bytes);
        let out = card.uav(positions_bytes(vertices));
        assert!(card.run(|list| {
            passes.positions.bind(list);
            // SAFETY: an open list, live buffers.
            unsafe {
                let c = [vertices, stride, 8, 0];
                list.SetComputeRoot32BitConstants(0, 4, c.as_ptr().cast(), 0);
                list.SetComputeRootShaderResourceView(1, source.GetGPUVirtualAddress());
                list.SetComputeRootUnorderedAccessView(2, out.GetGPUVirtualAddress());
                list.Dispatch(vertices.div_ceil(64), 1, 1);
            }
        }));
        let back = readback_bytes(&card, &out, u64::from(vertices) * 12);
        for (v, (got, want)) in back.chunks_exact(12).zip(&want).enumerate() {
            let got: [f32; 3] = std::array::from_fn(|k| f32::from_le_bytes(got[4 * k..4 * k + 4].try_into().unwrap()));
            for k in 0..3 {
                let tolerance = want[k].abs().max(1.0) * 1e-6;
                assert!((got[k] - want[k]).abs() <= tolerance, "vertex {v}: {got:?} against {want:?}");
            }
        }
        // Guarded (`MUD_RT_POS_GUARD`, 2026-12-13): a scale that takes every
        // other vertex past 1e10 makes those three quiet NaNs, the others
        // stay as unguarded.
        header[4] = 1.0e3f32.to_bits();
        let mut bytes: Vec<u8> = vec![0; 8];
        bytes.extend(header.iter().flat_map(|d| d.to_le_bytes()));
        let mut want = Vec::new();
        for v in 0..vertices {
            // (a = d0 bits 31:8: 0xFFFFFF times 1e3 is past 1e10; 0x10 not.)
            let (d0, d1) = (if v % 2 == 0 { 0xFFFF_FF00 } else { 0x0000_1000 }, next());
            want.push(position_guarded_cpu(positions_cpu(&header, d0, d1)));
            let mut b = vec![0u8; stride as usize];
            b[..4].copy_from_slice(&d0.to_le_bytes());
            b[4..8].copy_from_slice(&d1.to_le_bytes());
            bytes.extend(b);
        }
        let source = card.upload(&bytes);
        let out = card.uav(positions_bytes(vertices));
        assert!(card.run(|list| {
            passes.positions.bind(list);
            // SAFETY: an open list, live buffers.
            unsafe {
                let c = [vertices, stride, 8, 1];
                list.SetComputeRoot32BitConstants(0, 4, c.as_ptr().cast(), 0);
                list.SetComputeRootShaderResourceView(1, source.GetGPUVirtualAddress());
                list.SetComputeRootUnorderedAccessView(2, out.GetGPUVirtualAddress());
                list.Dispatch(vertices.div_ceil(64), 1, 1);
            }
        }));
        let back = readback_bytes(&card, &out, u64::from(vertices) * 12);
        for (v, (got, want)) in back.chunks_exact(12).zip(&want).enumerate() {
            let got: [u32; 3] = std::array::from_fn(|k| u32::from_le_bytes(got[4 * k..4 * k + 4].try_into().unwrap()));
            if v % 2 == 0 {
                assert_eq!(got, [0x7FC0_0000; 3], "vertex {v} guarded on the card");
                assert_eq!(*want, [0x7FC0_0000; 3], "vertex {v} guarded on the CPU");
            } else {
                for k in 0..3 {
                    let (g, w) = (f32::from_bits(got[k]), f32::from_bits(want[k]));
                    assert!((g - w).abs() <= w.abs().max(1.0) * 1e-6, "vertex {v}: {got:?} against {want:?}");
                }
            }
        }

        // INSTANCES: 200 instances, of which every fifth names a structure
        // the table lacks and every seventh none; a bias of 8; the winding
        // flags turned over (`MUD_RT_FLIP_WINDING`), the cull-disable flags
        // cleared (`MUD_RT_CULL_ALL`).
        let table: Vec<(u64, u64)> = (0..50u64).map(|k| (0x7_0000_0000 + k * 0x1_0000, 0x40_0000_0000 + k * 0x100)).collect();
        let mut instances = Vec::new();
        for i in 0..200u32 {
            let mut d: [u32; 16] = std::array::from_fn(|k| next() ^ k as u32);
            let name = if i % 7 == 0 {
                0
            } else if i % 5 == 0 {
                0x9_0000_0000 + u64::from(i)
            } else {
                table[(i % 50) as usize].0
            };
            d[14] = name as u32;
            d[15] = (name >> 32) as u32;
            instances.push(d);
        }
        let copies: Vec<u32> = (0..table.len() as u32).map(|k| if k % 3 == 0 { NONE } else { 0x1000 + 64 * k }).collect();
        let (want, misses, want_array) = instances_cpu(&instances, &table, &copies, 2 | 4);
        assert!(misses > 0);
        let mut bytes = vec![0u8; 8];
        bytes.extend(instances.iter().flatten().flat_map(|d| d.to_le_bytes()));
        let mut table_bytes: Vec<u8> = table.iter().flat_map(|e| [e.0.to_le_bytes(), e.1.to_le_bytes()]).flatten().collect();
        table_bytes.resize(table_bytes.len().max(16), 0);
        let copies_bytes: Vec<u8> = copies.iter().flat_map(|c| c.to_le_bytes()).collect();
        let source = card.upload(&bytes);
        let table_buffer = card.upload(&table_bytes);
        let copies_buffer = card.upload(&copies_bytes);
        let out = card.uav(200 * 64);
        let array = card.uav(200 * 4);
        assert!(card.run(|list| {
            passes.instances.bind(list);
            // SAFETY: an open list, live buffers.
            unsafe {
                let c = [200u32, table.len() as u32, 8, 7];
                list.SetComputeRoot32BitConstants(0, 4, c.as_ptr().cast(), 0);
                list.SetComputeRootShaderResourceView(1, source.GetGPUVirtualAddress());
                list.SetComputeRootShaderResourceView(2, table_buffer.GetGPUVirtualAddress());
                list.SetComputeRootUnorderedAccessView(3, out.GetGPUVirtualAddress());
                list.SetComputeRootShaderResourceView(4, copies_buffer.GetGPUVirtualAddress());
                list.SetComputeRootUnorderedAccessView(5, array.GetGPUVirtualAddress());
                list.Dispatch(200u32.div_ceil(64), 1, 1);
            }
        }));
        let back = readback_bytes(&card, &out, 200 * 64);
        let got: Vec<[u32; 16]> = back
            .chunks_exact(64)
            .map(|c| std::array::from_fn(|k| u32::from_le_bytes(c[4 * k..4 * k + 4].try_into().unwrap())))
            .collect();
        assert_eq!(got, want, "the rewritten instances on the card are the CPU's");
        let back = readback_bytes(&card, &array, 200 * 4);
        let got: Vec<u32> = back.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        assert_eq!(got, want_array, "the instance array on the card is the CPU's");

        // TRIANGLES: two geometries, indexed R16 with a transform and in
        // threes without, at biases of 4 and 8 into their buffers.
        let a: Vec<[f32; 3]> = (0..40).map(|k| [k as f32, (k * 2) as f32 - 7.5, 0.25 * k as f32]).collect();
        let a_indices: Vec<u32> = (0..60).map(|k| (k * 7 + 3) % 40).collect();
        let a_transform = [2.0f32, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, -3.0, 0.0, 0.0, 0.5, 10.0];
        let b: Vec<[f32; 3]> = (0..9).map(|k| [-(k as f32), 1.0, k as f32 * 3.0]).collect();
        let want = triangles_cpu(&[(&a, &a_indices, Some(a_transform)), (&b, &[], None)]);
        let floats = |v: &[[f32; 3]]| -> Vec<u8> { v.iter().flatten().flat_map(|f| f.to_le_bytes()).collect() };
        let mut a_bytes = vec![0u8; 4];
        a_bytes.extend(floats(&a));
        let mut index_bytes = vec![0u8; 8];
        index_bytes.extend(a_indices.iter().flat_map(|&i| (i as u16).to_le_bytes()));
        let transform_bytes: Vec<u8> = a_transform.iter().flat_map(|f| f.to_le_bytes()).collect();
        let a_buffer = card.upload(&a_bytes);
        let index_buffer = card.upload(&index_bytes);
        let transform_buffer = card.upload(&transform_bytes);
        let b_buffer = card.upload(&floats(&b));
        let copy = card.uav(copy_bytes(2, 23));
        assert!(card.run(|list| {
            passes.triangles.bind(list);
            // SAFETY: an open list, live buffers.
            unsafe {
                let geometries: [(u64, u32, u32, u64, u32, u32, u64, u32, u32); 2] = [
                    (a_buffer.GetGPUVirtualAddress(), 4, 40, index_buffer.GetGPUVirtualAddress(), 2, 8, transform_buffer.GetGPUVirtualAddress(), 1, 20),
                    (b_buffer.GetGPUVirtualAddress(), 0, 9, b_buffer.GetGPUVirtualAddress(), 0, 0, b_buffer.GetGPUVirtualAddress(), 0, 3),
                ];
                let mut first = 0;
                for (g, &(vb, vbias, vertices, ib, index_size, ibias, tf, transform, triangles)) in geometries.iter().enumerate() {
                    let c = [triangles, first, g as u32, 2, 6, 12, vertices, vbias, index_size, ibias, transform, 0, 64, 0, 0, 0];
                    list.SetComputeRoot32BitConstants(0, 16, c.as_ptr().cast(), 0);
                    list.SetComputeRootShaderResourceView(1, vb);
                    list.SetComputeRootShaderResourceView(2, ib);
                    list.SetComputeRootShaderResourceView(3, tf);
                    list.SetComputeRootUnorderedAccessView(4, copy.GetGPUVirtualAddress());
                    list.Dispatch(1, 1, 1);
                    first += triangles;
                }
            }
        }));
        let back = readback_bytes(&card, &copy, want.len() as u64 * 4);
        let got: Vec<u32> = back.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        assert_eq!(got[..4], want[..4], "the copy's header");
        for (k, (g, w)) in got.iter().zip(&want).enumerate().skip(4) {
            let (g, w) = (f32::from_bits(*g), f32::from_bits(*w));
            assert!((g - w).abs() <= w.abs().max(1.0) * 1e-6, "dword {k}: {g} against {w}");
        }
        eprintln!("decode, positions, instances (and their array) and triangles on the card match the CPU ({misses} instances given mask 0)");
    }

    /// [`TRIANGLES_ONE`] (`MUD_RT_COPY_ONE`): the copy of a bottom level of
    /// three geometries (one indexed R16 with a transform, one in threes, one
    /// empty) in one dispatch is the CPU's, as one dispatch a geometry
    /// writes it, from a table [`crate::rt::builds::one_table`] makes.
    #[test]
    fn one_dispatch_copies_a_bottom_level_as_the_cpu_does() {
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R16_UINT, DXGI_FORMAT_R32G32B32_FLOAT, DXGI_FORMAT_UNKNOWN};
        let Some(card) = Card::new() else { return };
        let passes = Passes::new(&card.device).expect("the passes compile and make pipelines");
        let a: Vec<[f32; 3]> = (0..40).map(|k| [k as f32, (k * 2) as f32 - 7.5, 0.25 * k as f32]).collect();
        let a_indices: Vec<u32> = (0..60).map(|k| (k * 7 + 3) % 40).collect();
        let a_transform = [2.0f32, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, -3.0, 0.0, 0.0, 0.5, 10.0];
        let b: Vec<[f32; 3]> = (0..9).map(|k| [-(k as f32), 1.0, k as f32 * 3.0]).collect();
        let want = triangles_cpu(&[(&a, &a_indices, Some(a_transform)), (&[], &[], None), (&b, &[], None)]);
        let floats = |v: &[[f32; 3]]| -> Vec<u8> { v.iter().flatten().flat_map(|f| f.to_le_bytes()).collect() };
        // One upload buffer holds them all, at offsets not on 16.
        let mut bytes = vec![0u8; 4];
        let a_at = bytes.len() as u64;
        bytes.extend(floats(&a));
        bytes.resize(bytes.len() + 8, 0);
        let i_at = bytes.len() as u64;
        bytes.extend(a_indices.iter().flat_map(|&i| (i as u16).to_le_bytes()));
        bytes.resize(bytes.len().next_multiple_of(16), 0);
        let t_at = bytes.len() as u64;
        bytes.extend(a_transform.iter().flat_map(|f| f.to_le_bytes()));
        bytes.resize(bytes.len() + 12, 0);
        let b_at = bytes.len() as u64;
        bytes.extend(floats(&b));
        let buffer = card.upload(&bytes);
        // SAFETY: a live buffer.
        let base = unsafe { buffer.GetGPUVirtualAddress() };
        let geometry = |vb: u64, vertices: u32, ib: u64, indices: u32, transform: u64| D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Flags: D3D12_RAYTRACING_GEOMETRY_FLAG_NONE,
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                    Transform3x4: transform,
                    IndexFormat: if ib != 0 { DXGI_FORMAT_R16_UINT } else { DXGI_FORMAT_UNKNOWN },
                    VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                    IndexCount: indices,
                    VertexCount: vertices,
                    IndexBuffer: ib,
                    VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE { StartAddress: vb, StrideInBytes: 12 },
                },
            },
        };
        let geometries = [
            geometry(base + a_at, 40, base + i_at, 60, base + t_at),
            geometry(base + b_at, 0, 0, 0, 0),
            geometry(base + b_at, 9, 0, 0, 0),
        ];
        let one = crate::rt::builds::one_table(&geometries).expect("one table for buffers close together");
        assert_eq!((one.geometries, one.total), (3, 23));
        let table = card.upload(&one.table);
        let copy = card.uav(copy_bytes(3, 23));
        assert!(card.run(|list| {
            passes.triangles_one.bind(list);
            // SAFETY: an open list, live buffers.
            unsafe {
                let c = [one.geometries, one.total, 64, 0];
                list.SetComputeRoot32BitConstants(0, 4, c.as_ptr().cast(), 0);
                list.SetComputeRootShaderResourceView(1, one.windows[0]);
                list.SetComputeRootShaderResourceView(2, one.windows[1]);
                list.SetComputeRootShaderResourceView(3, one.windows[2]);
                list.SetComputeRootShaderResourceView(4, table.GetGPUVirtualAddress());
                list.SetComputeRootUnorderedAccessView(5, copy.GetGPUVirtualAddress());
                list.Dispatch(1, 1, 1);
            }
        }));
        let back = readback_bytes(&card, &copy, want.len() as u64 * 4);
        let got: Vec<u32> = back.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        assert_eq!(got[..5], want[..5], "the copy's header");
        for (k, (g, w)) in got.iter().zip(&want).enumerate().skip(5) {
            let (g, w) = (f32::from_bits(*g), f32::from_bits(*w));
            assert!((g - w).abs() <= w.abs().max(1.0) * 1e-6, "dword {k}: {g} against {w}");
        }
        // Buffers too far apart for one window, or a geometry with no
        // vertex buffer: one dispatch a geometry, as before.
        let far = [geometry(base + a_at, 40, 0, 0, 0), geometry(base + a_at + (3u64 << 30), 9, 0, 0, 0)];
        assert!(crate::rt::builds::one_table(&far).is_none());
        assert!(crate::rt::builds::one_table(&[geometry(0, 3, 0, 0, 0)]).is_none());
    }
}
