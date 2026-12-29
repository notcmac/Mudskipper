// The warp (L12). Skeleton: identity, N's HUD-less picture as it is.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void slide(uint3 id : SV_DispatchThreadID) {
    if (any(float2(id.xy) >= out_size)) return;
    MvOut[id.xy] = MvN[id.xy];
}
