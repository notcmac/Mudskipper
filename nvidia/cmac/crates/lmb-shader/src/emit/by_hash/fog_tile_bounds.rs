// From LARP More Better v0.8.1 (82a3657), crates/larp-shader/src/emit/by_hash/fog_tile_bounds.rs, GPL-3.0-or-later.
// The entries of the fog tile-list bounds check in by_hash::CODE.
// The active lanes hold an unpacked tile coordinate in v0 (x), v5 (y).
&[
    0x7DA8_000C, // v_cmpx_gt_u32 s12, v0 (x < width)
    0x7DA8_0A0D, // v_cmpx_gt_u32 s13, v5 (y < height)
    0xBF88_0016, // s_cbranch_execz 0x7b4 (exit before the atomic and store)
]
