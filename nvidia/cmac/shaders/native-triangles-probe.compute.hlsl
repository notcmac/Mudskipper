// 2026-12-22. The self test of the native ray tracing triangles (`crates/cmac-gpu/src/rt/native.rs`):
// one ray a lane into a small scene, and what the driver says the hit triangle's corners are. The same
// include as the six programs that use it, waves of 32 as theirs. Compiled into
// `target/shader-replace/native-triangles/0000000000000098.compute.dxil`.
#include "replace/rt_native_triangles.hlsli"

RaytracingAccelerationStructure scene : register(t0, space0);
ByteAddressBuffer rays : register(t1, space0);
RWByteAddressBuffer answers : register(u0, space0);

[WaveSize(32)]
[numthreads(32, 1, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    RayDesc ray;
    ray.Origin = asfloat(rays.Load3(16u * id.x));
    ray.TMin = 0.0;
    ray.Direction = float3(0.0, 0.0, 1.0);
    ray.TMax = 1000.0;
    RayQuery<RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES> rq;
    rq.TraceRayInline(scene, RAY_FLAG_NONE, 0xffu, ray);
    while (rq.Proceed())
    {
    }
    NativeTriangle tri = native_none();
    uint3 what = 4294967295u;
    if (rq.CommittedStatus() == COMMITTED_TRIANGLE_HIT)
    {
        what = uint3(rq.CommittedInstanceIndex(), rq.CommittedGeometryIndex(), rq.CommittedPrimitiveIndex());
        tri = native_committed(rq.RayFlags());
    }
    uint at = 64u * id.x;
    answers.Store4(at, uint4(tri.hit ? 1u : 0u, what));
    answers.Store4(at + 16u, uint4(tri.v0, tri.v1, tri.v2, tri.v3));
    answers.Store4(at + 32u, uint4(tri.v4, tri.v5, tri.v6, tri.v7));
    answers.Store(at + 48u, tri.v8);
}
