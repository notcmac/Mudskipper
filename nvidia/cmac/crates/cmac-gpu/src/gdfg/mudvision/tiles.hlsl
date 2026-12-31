// Mud-Vision's tiles of N+1 (`CMAC_AMD_MUDVISION_TILES`, slide.rs; joined after slide.hlsl, same root signature and
// constants as the slide): a Mud-Vision copy of GDFG's `tiles` (gdfg.hlsl:112-128; GDFG's own pass is not touched) over
// N+1's motion (t3) and depth (t4) as mode 0 reads them (`mv_next_motion`, `mv_next_near`). One thread and one texel
// of u0 for each MV_TILE_PX x MV_TILE_PX tile of the picture (out_size): of 8 x 8 points spread over it, xy the largest
// motion (by render texels; GDFG compares shares), zw the motion of the farthest surface (the background's, GDFG's
// BACKFILL vb). Backward (N+1 to N), in shares of the picture, as mode 0's starts.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void mv_tiles(uint3 id : SV_DispatchThreadID) {
    float2 grid = ceil(out_size / MV_TILE_PX);
    if (any(float2(id.xy) >= grid)) return;
    float best = -1.0, far = 3.4e38;
    float2 bv = float2(0.0, 0.0), fv = float2(0.0, 0.0);
    float2 tsz = MV_TILE_PX / out_size;
    [loop] for (int y = 0; y < 8; y++)
        [loop] for (int x = 0; x < 8; x++) {
            float2 pu = (float2(id.xy) + (float2(x, y) + 0.5) / 8.0) * tsz;
            float2 m = mv_next_motion(pu);
            float2 mt = m * render_size;
            float l = dot(mt, mt);
            if (l > best) { best = l; bv = m; }
            float nk = mv_next_near(pu);
            if (nk < far) { far = nk; fv = m; }
        }
    MvOut[id.xy] = float4(bv, fv);
}
