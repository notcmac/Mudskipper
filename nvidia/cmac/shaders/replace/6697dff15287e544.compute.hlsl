// 6697dff15287e544, compute: volumetric froxel light-march (VOL_TILE_STRIDE = 16u).
// From vodka (skuza-oss/vodka, GPL-3.0-or-later) c0014e1, v0.6.0 wave 5: OceanDrive's (SpaYco and contributors,
// GPL-3.0) volumetric froxel light-march for this program, ported 2026-12-11 (round 6).
#define VOL_TILE_STRIDE 16u
#include "volumetric_froxel_march.hlsli"
