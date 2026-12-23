// 2026-12-22. The three corners of a committed hit's triangle from the NVIDIA driver, in place of our
// copy of the positions (`crates/cmac-gpu/src/rt/native.rs`).
//
// From LARP More Better v0.8.1 (larp-more-better, commit 82a3657, GPL-3.0-or-later),
// `crates/larp-shader/src/emit/rayquery.rs` `nvapi_op98_triangle_positions`. The driver takes the
// place of this buffer while the pipeline is made (NVAPI's shader extension slot u127 space99): one
// count is a message, its record holds the operation (98: the committed triangle's positions, in the
// bottom level's space, after the geometry's transform) and the query's flags, and the next nine
// counts are the answer's bits: x, y, z of the corners in index order. The message's number has to
// be used as it came. No memory is behind the buffer.
#ifndef CMAC_RT_NATIVE_TRIANGLES
#define CMAC_RT_NATIVE_TRIANGLES

struct NativeExtension
{
    uint opcode;     // byte 0
    uint unused0[18];
    uint source;     // byte 76
    uint unused1[44];
};
RWStructuredBuffer<NativeExtension> native_extension : register(u127, space99);

// The corners' bits: v0 to v2 the first corner's x, y, z, v3 to v5 the second's, v6 to v8 the third's.
struct NativeTriangle
{
    bool hit;
    uint v0, v1, v2, v3, v4, v5, v6, v7, v8;
};

NativeTriangle native_none()
{
    NativeTriangle t;
    t.hit = false;
    t.v0 = t.v1 = t.v2 = t.v3 = t.v4 = t.v5 = t.v6 = t.v7 = t.v8 = 0u;
    return t;
}

// The committed hit's triangle of the query whose `RayFlags()` are `flags`, where it has one.
NativeTriangle native_committed(uint flags)
{
    NativeTriangle t;
    t.hit = true;
    uint message = native_extension.IncrementCounter();
    native_extension[message].opcode = 98u;
    native_extension[message].source = flags;
    t.v0 = native_extension.IncrementCounter();
    t.v1 = native_extension.IncrementCounter();
    t.v2 = native_extension.IncrementCounter();
    t.v3 = native_extension.IncrementCounter();
    t.v4 = native_extension.IncrementCounter();
    t.v5 = native_extension.IncrementCounter();
    t.v6 = native_extension.IncrementCounter();
    t.v7 = native_extension.IncrementCounter();
    t.v8 = native_extension.IncrementCounter();
    return t;
}

#endif
