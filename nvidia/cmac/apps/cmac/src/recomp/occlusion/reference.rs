//! A plain reference of the four occlusion routines, one lane and one sample at a time, and the randomised
//! tests of both forms against it (ours, 2026-12-22; the source has no such reference).
//!
//! Written from the title's routines as LARP More Better v0.8.1 (commit 82a3657, GPL-3.0-or-later) documents
//! them in `crates/larp-recomp/src/occlusion.rs`: its comments on the title's code (the order of the fused
//! multiply-adds, which comparisons take "not a number" as true, `vrcpps` with two Newton-Raphson steps, the
//! layout of the graph, the lists and the picture of depth) and its AVX2 form, which it says follows the
//! title's instructions one for one. GPL-3.0-or-later like the file it describes.
//!
//! No vector code here but one instruction: the processor's approximate reciprocal (`rcpps`), whose bits are
//! the processor's own and which no arithmetic gives. A fused multiply-add is `f32::mul_add`, x86's minimum
//! and maximum (the second operand for a tie or for no number) are written out, and the rest is `f32`
//! arithmetic in the order the source gives.
//!
//! Compared bit for bit, with one allowance: two values that are both no number count as equal and are
//! counted (which NaN an operation gives is the processor's choice by the order of its operands, and the C
//! library's `fmaf` need not make the same); a NaN against a number is a difference.
//!
//! What these tests say: both forms give what this reading of the source's description gives. Whether that is
//! what the title's routine gives is `retail.rs`'s to say, which puts this reference beside the title's own.

use super::tests::{GRAPH_BYTES, Rng, init_graph, write_matrix};
use super::*;

pub(super) type V4 = [f32; 4];

/// Where the four samples of a pixel lie in it.
const SUB_X: V4 = [0.0, 0.5, 0.0, 0.5];
const SUB_Y: V4 = [0.0, 0.0, 0.5, 0.5];
/// The lane each lane is taken from in the differences round a triangle: 0-1, 1-2, 2-0.
const NEXT: [usize; 4] = [1, 2, 0, 3];

/// The processor's approximate reciprocal, the one thing here that is not plain arithmetic.
fn rcp(x: f32) -> f32 {
    // SAFETY: SSE, which every x86-64 processor has.
    unsafe { _mm_cvtss_f32(_mm_rcp_ps(_mm_set1_ps(x))) }
}

/// The title's reciprocal: the approximate one and two Newton-Raphson steps, each a fused pair.
fn rcp_nr2(x: f32) -> f32 {
    let r0 = rcp(x);
    let e0 = r0.mul_add(x, -1.0);
    let r1 = (-e0).mul_add(r0, r0);
    let e1 = x.mul_add(r1, -1.0);
    (-e1).mul_add(r1, r1)
}

/// x86's `minps`: the second operand unless the first is less (so for a tie and for no number).
fn min_ps(a: f32, b: f32) -> f32 {
    if a < b { a } else { b }
}

/// x86's `maxps`: the second operand unless the first is greater.
fn max_ps(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

/// x86's `cvttps2dq` for one lane: towards zero, and the smallest integer for what does not fit.
fn cvtt(x: f32) -> i32 {
    if x >= -2_147_483_648.0 && x < 2_147_483_648.0 { x as i32 } else { i32::MIN }
}

/// Four floats at `p`.
///
/// # Safety
/// Sixteen readable bytes at `p`.
unsafe fn quad(p: *const u8) -> V4 {
    // SAFETY: by the caller.
    unsafe { p.cast::<V4>().read_unaligned() }
}

/// One vertex through the graph's matrix (the title's `+0x4dea0f0`): x, y and w over w, z times the graph's
/// scale.
///
/// # Safety
/// `matrix` is the graph's (`GRAPH_MATRIX_OFF`).
unsafe fn transform(matrix: *const u8, v: V4) -> V4 {
    // SAFETY: four rows of the matrix and the scale behind them, by the caller.
    let (rows, z_scale) = unsafe {
        (
            [quad(matrix), quad(matrix.add(0x10)), quad(matrix.add(0x20)), quad(matrix.add(0x30))],
            matrix.add(0x6c).cast::<f32>().read_unaligned(),
        )
    };
    let p: V4 = std::array::from_fn(|l| v[2].mul_add(rows[2][l], v[1].mul_add(rows[1][l], v[0].mul_add(rows[0][l], rows[3][l]))));
    let inv_w = rcp_nr2(p[3]);
    [inv_w * p[0], inv_w * p[1], p[2] * z_scale, inv_w * p[3]]
}

/// Whether a triangle of at most two pixels covers a sample (the title's `+0x4de9f00`): the sixteen samples of
/// the 2x1 pixels at its box's corner and the three rows under them.
fn covered(c: V4, a: V4, b: V4, bbox: V4) -> bool {
    // The title's own test of the box first, as the source gives it: lanes 2 and 3 less lanes 0 and 1.
    if !(bbox[2] - bbox[0] <= 2.0) || !(bbox[3] - bbox[1] <= 2.0) {
        return true;
    }
    let (bx, by) = (bbox[0], bbox[2]);
    let mut off = [[0.0f32; 4]; 3];
    let mut edge = [[0.0f32; 2]; 3];
    for k in 0..3 {
        for l in 0..4 {
            off[k][l] = (-SUB_X[l]).mul_add(b[k], a[k] * SUB_Y[l]);
        }
        let base = (-b[k]).mul_add(bx, by.mul_add(a[k], c[k]));
        for pixel in 0..2 {
            edge[k][pixel] = (-b[k]).mul_add(pixel as f32, base);
        }
    }
    let mut t = [[0.0f32; 4]; 3];
    for row in 0..4 {
        for k in 0..3 {
            for l in 0..4 {
                t[k][l] = match row {
                    0 => -off[k][l],
                    1 => -a[k] - off[k][l],
                    _ => t[k][l] + -a[k],
                };
            }
        }
        for pixel in 0..2 {
            for l in 0..4 {
                if (0..3).all(|k| t[k][l] < edge[k][pixel]) {
                    return true;
                }
            }
        }
    }
    false
}

/// The title's triangle routine (`+0x4de98b0`): sets a triangle up, drops what cannot be seen, writes its
/// 64-byte record and names it in the lists of the tiles it may touch. 1 if it was kept.
///
/// # Safety
/// As the title's: `graph` is a whole graph and `tri_out_base` has room for the record at `local_tri_idx`.
pub(super) unsafe fn setup(
    graph: *mut u8,
    v0: V4,
    v1: V4,
    v2: V4,
    tri_out_base: *mut u8,
    local_tri_idx: i32,
    base_tri_idx: i32,
) -> u64 {
    let xs = [v0[0], v1[0], v2[0], 0.0];
    let ys = [v0[1], v1[1], v2[1], 0.0];
    let dx: V4 = std::array::from_fn(|l| xs[l] - xs[NEXT[l]]);
    let dy: V4 = std::array::from_fn(|l| ys[l] - ys[NEXT[l]]);
    let area = dx[0].mul_add(dy[2], -(dy[0] * dx[2]));
    // Facing away or no area. (No number goes on, as in the title; it is dropped further down.)
    if area <= 0.0 {
        return 0;
    }
    // SAFETY: the graph's flags, by the caller.
    let flags = unsafe { graph.add(GRAPH_FLAGS_OFF).cast::<u32>().read_unaligned() };
    let floor_min: V4 = std::array::from_fn(|l| min_ps(min_ps(v0[l], v1[l]), v2[l]).floor());
    let vmax: V4 = std::array::from_fn(|l| max_ps(max_ps(v0[l], v1[l]), v2[l]));
    let size = max_ps(vmax[0] - floor_min[0], vmax[1] - floor_min[1]);
    let is_small = 4.0 >= size;
    let is_tiny = 2.0 >= size;
    if is_tiny {
        if flags & 1 != 0 {
            // SAFETY: the graph's threshold, by the caller.
            let z_thresh = unsafe { graph.add(GRAPH_Z_THRESH_OFF).cast::<f32>().read_unaligned() };
            if v0[2] > z_thresh && v1[2] > z_thresh && v2[2] > z_thresh {
                return 0;
            }
        }
        if flags & 2 != 0 {
            // All three corners in one pixel.
            let pixel = |v: V4, l: usize| (v[l] + 0.5).trunc();
            if (0..2).all(|l| pixel(v0, l) == pixel(v1, l)) && (0..2).all(|l| pixel(v2, l) == pixel(v1, l)) {
                return 0;
            }
        }
    }

    let inv_z = [rcp_nr2(v0[2]), rcp_nr2(v1[2]), rcp_nr2(v2[2])];
    let dz0 = inv_z[0] - inv_z[1];
    let dz2 = inv_z[2] - inv_z[0];
    let num_x = dy[0].mul_add(dz2, -(dy[2] * dz0));
    let num_y = dx[2].mul_add(dz0, -(dz2 * dx[0]));
    let inv_area = rcp_nr2(area);
    let dz_dx = inv_area * num_x;
    let dz_dy = inv_area * num_y;
    let z_base = dz_dy.mul_add(v0[1], dz_dx.mul_add(v0[0], inv_z[0]));
    let edge_c: V4 = std::array::from_fn(|l| (-ys[l]).mul_add(dx[l], dy[l] * xs[l]));

    let tri_c = [edge_c[0], edge_c[1], edge_c[2], z_base];
    let tri_a = [dx[0], dx[1], dx[2], -dz_dy];
    let tri_b = [dy[0], dy[1], dy[2], dz_dx];
    let tri_bbox = [floor_min[0], vmax[0], floor_min[1], vmax[1]];

    if is_tiny && flags & 4 != 0 && !covered(tri_c, tri_a, tri_b, tri_bbox) {
        return 0;
    }

    // The twelve tiles: the box first, then each edge at the tile's corner that lies furthest inside it.
    let area_ok = -area < area;
    let mut lhs: V4 = std::array::from_fn(|l| {
        let corner_x = if tri_b[l] < 0.0 { 32.0 } else { 0.0 };
        let corner_y = if !(tri_a[l] < 0.0) { 24.0 } else { 0.0 };
        tri_b[l].mul_add(corner_x, -(tri_a[l] * corner_y))
    });
    let mut hit = [false; 12];
    for row in 0..3 {
        if row > 0 {
            lhs = std::array::from_fn(|l| lhs[l] - tri_a[l] * 24.0);
        }
        let row_ok = floor_min[1] < 24.0 * (row + 1) as f32 && 24.0 * (row as f32) < vmax[1];
        for col in 0..4 {
            let x = 32.0 * col as f32;
            let col_ok = x < vmax[0] && floor_min[0] < x + 32.0;
            let inside = (0..3).all(|k| lhs[k] < (-x).mul_add(tri_b[k], tri_c[k]));
            hit[row * 4 + col] = area_ok && row_ok && col_ok && inside;
        }
    }
    if !hit.contains(&true) {
        return 0;
    }

    let tri_id = local_tri_idx.wrapping_add(base_tri_idx) as u16;
    let counts_off = if is_small { GRAPH_COUNTS_SMALL_OFF } else { GRAPH_COUNTS_LARGE_OFF };
    // SAFETY: the record's place and the graph's lists and counts, by the caller. The id goes to all twelve
    // lists, and only the lists of the tiles hit move on (the small ones down from the top, the large ones up).
    unsafe {
        let dst = tri_out_base.offset((local_tri_idx as isize) << 6).cast::<V4>();
        dst.write_unaligned(tri_c);
        dst.add(1).write_unaligned(tri_a);
        dst.add(2).write_unaligned(tri_b);
        dst.add(3).write_unaligned(tri_bbox);
        let counts = graph.add(counts_off).cast::<i32>();
        for t in 0..12 {
            let slot = counts.add(t).read_unaligned() as isize;
            let list = graph.add(GRAPH_TILE_LISTS_OFF + t * GRAPH_TILE_STRIDE).cast::<u16>();
            list.offset(slot).write_unaligned(tri_id);
        }
        for t in 0..12 {
            if hit[t] {
                let count = counts.add(t).read_unaligned();
                counts.add(t).write_unaligned(count.wrapping_add(if is_small { -1 } else { 1 }));
            }
        }
    }
    1
}

/// The title's mesh routine (`+0x4de9760`) for a mesh that is not clipped: every vertex transformed, then
/// each three indices a triangle, until the graph holds 0x700.
///
/// # Safety
/// As the title's: a whole graph, `vert_count` vertices, `index_count` indices (at least three are read) that
/// each name one of the vertices.
pub(super) unsafe fn mesh(graph: *mut u8, verts_in: *const V4, indices: *const u8, index_count: i32, vert_count: i32) {
    // SAFETY: the graph's count of triangles, by the caller.
    let base_tri_idx = unsafe { graph.add(GRAPH_TRI_COUNT_OFF).cast::<i32>().read_unaligned() };
    if base_tri_idx > 0x6fd {
        return;
    }
    // SAFETY: inside the graph's records: the count is under 0x700.
    let tri_out_base = unsafe { graph.add(GRAPH_TRI_BUFFER_OFF).offset((base_tri_idx as isize) << 6) };
    let verts: Vec<V4> = (0..vert_count.max(0) as usize)
        // SAFETY: the vertices and the graph's matrix, by the caller.
        .map(|i| unsafe { transform(graph.add(GRAPH_MATRIX_OFF), verts_in.add(i).read_unaligned()) })
        .collect();
    if index_count <= 0 {
        return;
    }
    let limit = index_count as u32 as usize;
    let mut at = 3;
    let mut emitted = 0i32;
    loop {
        // SAFETY: three indices, by the caller.
        let [i0, i1, i2] = unsafe { [indices.add(at - 3).read(), indices.add(at - 2).read(), indices.add(at - 1).read()] };
        let (v0, v1, v2) = (verts[i0 as usize], verts[i1 as usize], verts[i2 as usize]);
        // SAFETY: the graph, and room for the record: fewer than 0x700 so far.
        let added = unsafe { setup(graph, v0, v1, v2, tri_out_base, emitted, base_tri_idx) };
        emitted = emitted.wrapping_add(added as i32);
        if at >= limit {
            break;
        }
        at += 3;
        if emitted.wrapping_add(base_tri_idx) >= MAX_BATCH_TRIS {
            break;
        }
    }
    // SAFETY: the graph's count, by the caller.
    unsafe {
        let count = graph.add(GRAPH_TRI_COUNT_OFF).cast::<i32>();
        count.write_unaligned(count.read_unaligned().wrapping_add(emitted));
    }
}

/// Keeps the nearer of what `at` holds and `depth` (1/z, so the greater), or of what it holds and zero where
/// the sample is not `inside`.
///
/// # Safety
/// `at` is a sample of the tile's picture.
unsafe fn keep(at: *mut f32, inside: bool, depth: f32) {
    // SAFETY: by the caller.
    unsafe { at.write(max_ps(at.read(), if inside { depth } else { 0.0 })) };
}

/// The title's small rasteriser (`+0x52836e0`): each triangle into the block of 4x4 pixels at its box's
/// corner, which is held inside the tile.
///
/// # Safety
/// As the title's: `tri_count` indices of 64-byte records at `tri_data`, a tile's picture of 3072 floats.
pub(super) unsafe fn raster_small(tri_indices: *const u16, tri_count: u32, tri_data: *const u8, depth_tile: *mut f32, origin: &V4) {
    let tile = [origin[0], origin[0], origin[1], origin[1]];
    let tile_max = [origin[0] + 28.0, origin[0] + 28.0, origin[1] + 20.0, origin[1] + 20.0];
    for i in 0..tri_count as usize {
        // SAFETY: the index and its record, by the caller.
        let (c, a, b, bbox) = unsafe {
            let tp = tri_data.add((tri_indices.add(i).read_unaligned() as usize) << 6);
            (quad(tp), quad(tp.add(0x10)), quad(tp.add(0x20)), quad(tp.add(0x30)))
        };
        let clamped: V4 = std::array::from_fn(|l| min_ps(max_ps(bbox[l], tile[l]), tile_max[l]));
        let x_off = cvtt(clamped[0] - tile[0]) as isize;
        let y_off = cvtt(clamped[2] - tile[2]).wrapping_shl(5) as isize;
        // SAFETY: the block lies inside the tile: its corner was held inside it above.
        let block = unsafe { depth_tile.offset((x_off << 2) + (y_off << 2)) };
        let (bx, by) = (clamped[0], clamped[2]);

        // The three edges and the depth (lane 3) at the block's four pixels across, and what the four samples
        // of a pixel add.
        let mut off = [[0.0f32; 4]; 4];
        let mut at_pixel = [[0.0f32; 4]; 4];
        for k in 0..4 {
            for l in 0..4 {
                off[k][l] = (-SUB_X[l]).mul_add(b[k], SUB_Y[l] * a[k]);
            }
            let base = (-b[k]).mul_add(bx, by.mul_add(a[k], c[k]));
            for pixel in 0..4 {
                at_pixel[k][pixel] = (-b[k]).mul_add(pixel as f32, base);
            }
        }
        let mut t = [[0.0f32; 4]; 4];
        for row in 0..4 {
            for k in 0..4 {
                for l in 0..4 {
                    t[k][l] = match row {
                        0 => -off[k][l],
                        1 => -a[k] - off[k][l],
                        _ => t[k][l] + -a[k],
                    };
                }
            }
            for pixel in 0..4 {
                for l in 0..4 {
                    let inside = (0..3).all(|k| t[k][l] < at_pixel[k][pixel]);
                    // The first row adds the sample's share, the others take the stepped one away.
                    let depth = if row == 0 { at_pixel[3][pixel] + off[3][l] } else { at_pixel[3][pixel] - t[3][l] };
                    // SAFETY: a sample of the block.
                    unsafe { keep(block.add(row * 128 + pixel * 4 + l), inside, depth) };
                }
            }
        }
    }
}

/// The title's large rasteriser (`+0x5283bf0`): each triangle into those of the tile's 4x4 parts of 8x6 pixels
/// that its box and its three edges reach.
///
/// # Safety
/// As the title's: `tri_count` indices of 64-byte records at `tri_data`, a tile's picture of 3072 floats.
pub(super) unsafe fn raster_large(tri_indices: *const u16, tri_count: i32, tri_data: *const u8, depth_tile: *mut f32, origin: &V4) {
    let (tx, ty) = (origin[0], origin[1]);
    for i in 0..tri_count.max(0) as usize {
        // SAFETY: the index and its record, by the caller.
        let (c, a, b, bbox) = unsafe {
            let tp = tri_data.add((tri_indices.add(i).read_unaligned() as usize) << 6);
            (quad(tp), quad(tp.add(0x10)), quad(tp.add(0x20)), quad(tp.add(0x30)))
        };
        let [min_x, max_x, min_y, max_y] = bbox;

        // Each edge at the part's corner that lies furthest inside it, for the first row of parts.
        let corner: V4 = std::array::from_fn(|l| {
            let corner_x = if b[l] < -b[l] { 8.0 } else { 0.0 };
            let corner_y = if !(a[l] < -a[l]) { 6.0 } else { 0.0 };
            let e = b[l] * tx;
            let e = (-a[l]).mul_add(ty, e);
            let e = (-a[l]).mul_add(corner_y, e);
            b[l].mul_add(corner_x, e)
        });
        let mut active = [false; 16];
        for sy in 0..4 {
            let row_ok = min_y < ty + 6.0 * (sy + 1) as f32 && ty + 6.0 * (sy as f32) < max_y;
            for sx in 0..4 {
                let x = 8.0 * sx as f32;
                let col_ok = min_x < tx + (x + 8.0) && tx + x < max_x;
                let inside = (0..3).all(|k| (6.0 * a[k]).mul_add(-(sy as f32), corner[k]) < x.mul_add(-b[k], c[k]));
                active[sy * 4 + sx] = row_ok && col_ok && inside;
            }
        }
        if !active.contains(&true) {
            continue;
        }

        // The edges and the depth (lane 3) at the four samples of the tile's first pixel.
        let mut first = [[0.0f32; 4]; 4];
        for k in 0..4 {
            for l in 0..4 {
                let sub_x_base = tx + SUB_X[l];
                let sub_y_neg = -SUB_Y[l] - ty;
                first[k][l] = sub_y_neg.mul_add(a[k], sub_x_base * b[k]);
            }
        }
        for sub in (0..16).filter(|&sub| active[sub]) {
            let (sx, sy) = (sub & 3, sub >> 2);
            let mut at_pixel = [[0.0f32; 8]; 4];
            for k in 0..4 {
                let base = (-((sx * 8) as f32)).mul_add(b[k], a[k].mul_add((sy * 6) as f32, c[k]));
                for pixel in 0..8 {
                    at_pixel[k][pixel] = (-b[k]).mul_add(pixel as f32, base);
                }
            }
            let mut cur = first;
            for row in 0..6 {
                for pixel in 0..8 {
                    for l in 0..4 {
                        let inside = (0..3).all(|k| cur[k][l] < at_pixel[k][pixel]);
                        // SAFETY: a sample of this part of the tile.
                        unsafe {
                            keep(
                                depth_tile.add(sy * 768 + sx * 32 + row * 128 + pixel * 4 + l),
                                inside,
                                at_pixel[3][pixel] - cur[3][l],
                            )
                        };
                    }
                }
                for k in 0..4 {
                    for l in 0..4 {
                        cur[k][l] += -a[k];
                    }
                }
            }
        }
    }
}

// ----------------------------------------------------------------------------------------------------------
// The two forms, called as the title calls them.
// ----------------------------------------------------------------------------------------------------------

/// One of the two forms of the routines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Form {
    Avx2,
    Avx512,
}

/// The forms this processor runs.
pub(super) fn forms() -> Vec<Form> {
    let mut forms = Vec::new();
    if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") {
        forms.push(Form::Avx2);
    }
    if std::arch::is_x86_feature_detected!("avx512f") {
        forms.push(Form::Avx512);
    }
    forms
}

impl Form {
    /// # Safety
    /// As the routine's, and the form is one of [`forms`].
    pub(super) unsafe fn setup(self, graph: *mut u8, v0: &V4, v1: &V4, v2: &V4, out: *mut u8, local: i32, base: i32) -> u64 {
        // SAFETY: by the caller.
        unsafe {
            match self {
                Form::Avx2 => entry_setup_and_bin_triangle_avx2(graph, v0, v1, v2, out, local, base),
                Form::Avx512 => entry_setup_and_bin_triangle_avx512(graph, v0, v1, v2, out, local, base),
            }
        }
    }

    /// # Safety
    /// As the routine's (a mesh that is not clipped), and the form is one of [`forms`].
    pub(super) unsafe fn mesh(self, graph: *mut u8, verts: *const V4, indices: *const u8, index_count: i32, vert_count: i32) {
        // SAFETY: by the caller.
        unsafe {
            match self {
                Form::Avx2 => occ_transform_and_bin_mesh_avx2(graph, verts, indices, index_count, vert_count, 0),
                Form::Avx512 => occ_transform_and_bin_mesh_avx512(graph, verts, indices, index_count, vert_count, 0),
            }
        }
    }

    /// # Safety
    /// As the routine's, and the form is one of [`forms`].
    pub(super) unsafe fn raster_small(self, ids: *const u16, count: u32, tris: *const u8, depth: *mut f32, origin: &V4) {
        // SAFETY: by the caller.
        unsafe {
            match self {
                Form::Avx2 => occ_rasterize_small_avx2(ids, count, tris, depth, origin),
                Form::Avx512 => occ_rasterize_small_avx512(ids, count, tris, depth, origin),
            }
        }
    }

    /// # Safety
    /// As the routine's, and the form is one of [`forms`].
    pub(super) unsafe fn raster_large(self, ids: *const u16, count: i32, tris: *const u8, depth: *mut f32, origin: &V4) {
        // SAFETY: by the caller.
        unsafe {
            match self {
                Form::Avx2 => occ_rasterize_large_avx2(ids, count, tris, depth, origin),
                Form::Avx512 => occ_rasterize_large_avx512(ids, count, tris, depth, origin),
            }
        }
    }
}

// ----------------------------------------------------------------------------------------------------------
// Comparing.
// ----------------------------------------------------------------------------------------------------------

/// Whether two graphs are the same: every byte, but that two floats of the triangles' records which are both
/// no number count as the same and are counted in `nans`. The first difference otherwise.
pub(super) fn same_graph(got: &[u8], expected: &[u8], nans: &mut usize) -> Result<(), String> {
    assert_eq!(got.len(), expected.len());
    if got == expected {
        return Ok(());
    }
    for (i, (g, e)) in got.chunks_exact(4).zip(expected.chunks_exact(4)).enumerate() {
        if g == e {
            continue;
        }
        let (g, e) = (u32::from_le_bytes(g.try_into().unwrap()), u32::from_le_bytes(e.try_into().unwrap()));
        if i * 4 >= GRAPH_TRI_BUFFER_OFF && f32::from_bits(g).is_nan() && f32::from_bits(e).is_nan() {
            *nans += 1;
            continue;
        }
        return Err(format!("graph+{:#x}: {g:#010x}, expected {e:#010x}", i * 4));
    }
    Ok(())
}

/// The same for floats: a tile's picture of depth, or triangles' records.
pub(super) fn same_floats(got: &[f32], expected: &[f32], nans: &mut usize) -> Result<(), String> {
    assert_eq!(got.len(), expected.len());
    for (i, (g, e)) in got.iter().zip(expected).enumerate() {
        if g.to_bits() == e.to_bits() {
            continue;
        }
        if g.is_nan() && e.is_nan() {
            *nans += 1;
            continue;
        }
        return Err(format!("float {i}: {g} ({:#010x}), expected {e} ({:#010x})", g.to_bits(), e.to_bits()));
    }
    Ok(())
}

/// A tile's picture of depth with floats before and behind it that nothing may write.
///
/// The picture begins at an address that is a multiple of 32 and not of 64. The title's large rasteriser
/// reads and writes the picture with aligned moves of 32 bytes (`vmovaps ymm, [r9+r14]`, title+0x528449e and
/// on; read in the game's file, 2026-12-22), so the game gives its pictures that much and no test here may
/// give the title's routine less. Ours must ask for no more than the game gives: also the AVX-512 form, whose
/// registers are 64 bytes wide, is run on a picture that is not at a multiple of 64.
pub(super) struct Depth {
    floats: Vec<f32>,
    /// Where the guard before the picture begins in `floats`.
    from: usize,
}

impl Depth {
    const GUARD: usize = 512;
    const MARK: f32 = -6.0e18;
    const LEN: usize = Self::GUARD + 3072 + Self::GUARD;

    pub(super) fn new() -> Self {
        // Sixteen floats more than needed: one of the sixteen places puts the picture 32 past a multiple of 64.
        let floats = vec![Self::MARK; Self::LEN + 16];
        let from = (0..16)
            .find(|&i| (floats.as_ptr() as usize + (i + Self::GUARD) * 4) % 64 == 32)
            .expect("floats lie at multiples of four");
        Self { floats, from }
    }

    pub(super) fn tile(&mut self) -> &mut [f32] {
        &mut self.floats[self.from + Self::GUARD..self.from + Self::GUARD + 3072]
    }

    pub(super) fn ptr(&mut self) -> *mut f32 {
        self.tile().as_mut_ptr()
    }

    /// With the guards.
    pub(super) fn all(&self) -> &[f32] {
        &self.floats[self.from..self.from + Self::LEN]
    }

    pub(super) fn copy_from(&mut self, other: &Depth) {
        let from = self.from;
        self.floats[from..from + Self::LEN].copy_from_slice(other.all());
    }
}

/// The picture lies where [`Depth`] says: at a multiple of 32, not of 64, with its guards round it.
#[test]
fn a_picture_lies_32_past_a_multiple_of_64() {
    for _ in 0..8 {
        let mut depth = Depth::new();
        assert_eq!(depth.ptr() as usize % 64, 32);
        assert_eq!(depth.tile().len(), 3072);
        assert_eq!(depth.all().len(), Depth::LEN);
        assert_eq!(depth.all().as_ptr() as usize + Depth::GUARD * 4, depth.ptr() as usize);
    }
}

/// What a tile's picture starts as in round `round`: zeros mostly, and on some rounds negative zeros, numbers
/// under zero and NaNs, or depths already there (the source's stress rounds).
fn start_depth(depth: &mut Depth, round: usize, rng: &mut Rng) {
    for (j, d) in depth.tile().iter_mut().enumerate() {
        *d = match round % 10 {
            0 => -0.0,
            1 if j % 17 == 0 => f32::NAN,
            1 if j % 7 == 0 => -1.5,
            2 => rng.f32_range(0.0, 1.0),
            3 if j % 5 == 0 => f32::INFINITY,
            _ => 0.0,
        };
    }
}

/// Twelve small counts, summed: it falls when a small triangle is listed.
fn small_sum(graph: &[u8]) -> i64 {
    (0..12)
        .map(|t| i32::from_le_bytes(graph[GRAPH_COUNTS_SMALL_OFF + t * 4..][..4].try_into().unwrap()) as i64)
        .sum()
}

/// A triangle of kind `kind` (of 16) somewhere on or round the 128x72 picture.
fn triangle(rng: &mut Rng, kind: usize) -> (V4, V4, V4) {
    let z = |rng: &mut Rng| rng.f32_range(0.05, 50.0);
    let mut tri = match kind {
        // At most two pixels: the same-pixel and the coverage tests.
        0 | 1 => {
            let (x, y) = (rng.f32_range(-2.0, 128.0), rng.f32_range(-2.0, 72.0));
            (
                [x, y, rng.f32_range(0.1, 100.0), 1.0],
                [x + rng.f32_range(0.0, 1.9), y + rng.f32_range(-0.5, 1.9), rng.f32_range(0.1, 100.0), 1.0],
                [x + rng.f32_range(-0.5, 1.9), y + rng.f32_range(0.0, 1.9), rng.f32_range(0.1, 100.0), 1.0],
            )
        }
        // Round four pixels: where small ends and large begins.
        2 | 3 => {
            let (x, y) = (rng.f32_range(-4.0, 130.0), rng.f32_range(-4.0, 74.0));
            (
                [x, y, rng.f32_range(0.2, 20.0), 1.0],
                [x + rng.f32_range(0.0, 4.5), y + rng.f32_range(-1.0, 4.5), rng.f32_range(0.2, 20.0), 1.0],
                [x + rng.f32_range(-1.0, 4.5), y + rng.f32_range(0.0, 4.5), rng.f32_range(0.2, 20.0), 1.0],
            )
        }
        // No area: three corners in a line.
        4 => {
            let (x, y) = (rng.f32_range(0.0, 120.0), rng.f32_range(0.0, 70.0));
            ([x, y, 2.0, 1.0], [x + 5.0, y + 5.0, 2.0, 1.0], [x + 10.0, y + 10.0, 2.0, 1.0])
        }
        // Zeros of both signs, no numbers, infinities, the tiles' borders (the source's stress values).
        5 => {
            let specials = [0.0f32, -0.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 32.0, 24.0, -5.0, 128.0];
            let mut pick = || specials[(rng.next_u32() as usize) % specials.len()];
            ([pick(), pick(), pick(), 1.0], [pick(), pick(), pick(), 1.0], [pick(), pick(), pick(), 1.0])
        }
        // Corners on whole and half pixels, on the borders of the tiles and of their parts.
        6 | 7 => {
            let mut on_grid = |most: u32, step: f32| (rng.next_u32() % (most + 1)) as f32 * step;
            let (step_x, step_y) = if kind == 6 { (8.0, 6.0) } else { (0.5, 0.5) };
            let (most_x, most_y) = if kind == 6 { (16, 12) } else { (256, 144) };
            let mut corner = || [on_grid(most_x, step_x), on_grid(most_y, step_y), 0.0, 1.0];
            let (mut v0, mut v1, mut v2) = (corner(), corner(), corner());
            (v0[2], v1[2], v2[2]) = (z(rng), z(rng), z(rng));
            (v0, v1, v2)
        }
        // At most two pixels with corners on quarter pixels: ties of the same-pixel test and of the samples.
        8 => {
            let mut quarter = |most: u32| (rng.next_u32() % most) as f32 * 0.25;
            let (x, y) = (quarter(512), quarter(288));
            let mut near = |x: f32, y: f32| [x + quarter(8), y + quarter(8), 0.0, 1.0];
            let (mut v0, mut v1, mut v2) = ([x, y, 0.0, 1.0], near(x, y), near(x, y));
            (v0[2], v1[2], v2[2]) = (z(rng), z(rng), z(rng));
            (v0, v1, v2)
        }
        // Over the whole picture and far past it.
        9 => (
            [rng.f32_range(-400.0, 0.0), rng.f32_range(-300.0, 0.0), z(rng), 1.0],
            [rng.f32_range(-100.0, 500.0), rng.f32_range(72.0, 400.0), z(rng), 1.0],
            [rng.f32_range(128.0, 600.0), rng.f32_range(-300.0, 72.0), z(rng), 1.0],
        ),
        // Behind the eye or at it: z of zero and under.
        10 => (
            [rng.f32_range(-20.0, 148.0), rng.f32_range(-20.0, 92.0), rng.f32_range(-2.0, 2.0), 1.0],
            [rng.f32_range(-20.0, 148.0), rng.f32_range(-20.0, 92.0), 0.0, 1.0],
            [rng.f32_range(-20.0, 148.0), rng.f32_range(-20.0, 92.0), rng.f32_range(-2.0, 2.0), 1.0],
        ),
        // Anything on or round the picture.
        _ => (
            [rng.f32_range(-20.0, 148.0), rng.f32_range(-20.0, 92.0), z(rng), 1.0],
            [rng.f32_range(-20.0, 148.0), rng.f32_range(-20.0, 92.0), z(rng), 1.0],
            [rng.f32_range(-20.0, 148.0), rng.f32_range(-20.0, 92.0), z(rng), 1.0],
        ),
    };
    // Three in four face the eye (the routine drops the others at its first test).
    let area = (tri.0[0] - tri.1[0]) * (tri.2[1] - tri.0[1]) - (tri.0[1] - tri.1[1]) * (tri.2[0] - tri.0[0]);
    if area < 0.0 && rng.next_u32() % 4 != 0 {
        std::mem::swap(&mut tri.1, &mut tri.2);
    }
    tri
}

// ----------------------------------------------------------------------------------------------------------
// The randomised tests.
// ----------------------------------------------------------------------------------------------------------

/// Triangles through the triangle routine of both forms and the reference, 40 a graph as a mesh sends them
/// (a kept triangle takes the next record), every graph compared whole.
#[test]
fn triangles_are_set_up_and_listed_as_the_plain_reference_does() {
    const ROUNDS: usize = 1500;
    const A_ROUND: usize = 40;
    let forms = forms();
    assert!(!forms.is_empty(), "this processor runs neither form");
    let mut rng = Rng::new(0x0CC1_2026_1222_0001);
    let mut expected = vec![0u8; GRAPH_BYTES];
    let mut graphs = vec![vec![0u8; GRAPH_BYTES]; forms.len()];
    let (mut kept, mut small, mut nans) = (0usize, 0usize, 0usize);
    let mut kept_by_kind = [0usize; 16];
    for round in 0..ROUNDS {
        let flags = (round % 8) as u32;
        let z_thresh = if round % 5 == 0 { 0.5 } else { rng.f32_range(-5.0, 50.0) };
        let base = match round % 7 {
            0 => 0,
            1 => 0x700 - A_ROUND as i32,
            _ => (rng.next_u32() % 0x600) as i32,
        };
        init_graph(&mut expected, flags, z_thresh);
        graphs.iter_mut().for_each(|g| init_graph(g, flags, z_thresh));
        let mut local = 0i32;
        for n in 0..A_ROUND {
            let kind = (round * A_ROUND + n) % 16;
            let (v0, v1, v2) = triangle(&mut rng, kind);
            let was_small = small_sum(&expected);
            // SAFETY: a whole graph, and room for the record: `base + local` stays under 0x700.
            let r = unsafe {
                let out = expected.as_mut_ptr().add(GRAPH_TRI_BUFFER_OFF + (base as usize) * 64);
                setup(expected.as_mut_ptr(), v0, v1, v2, out, local, base)
            };
            for (form, graph) in forms.iter().zip(&mut graphs) {
                // SAFETY: as above, and a form this processor runs.
                let got = unsafe {
                    let out = graph.as_mut_ptr().add(GRAPH_TRI_BUFFER_OFF + (base as usize) * 64);
                    form.setup(graph.as_mut_ptr(), &v0, &v1, &v2, out, local, base)
                };
                assert_eq!(got, r, "{form:?}, round {round}, triangle {n} (kind {kind}): {v0:?} {v1:?} {v2:?}");
            }
            kept += r as usize;
            kept_by_kind[kind] += r as usize;
            small += usize::from(small_sum(&expected) != was_small);
            local += r as i32;
        }
        for (form, graph) in forms.iter().zip(&graphs) {
            if let Err(e) = same_graph(graph, &expected, &mut nans) {
                panic!("{form:?}, round {round} (flags {flags}, base {base:#x}): {e}");
            }
        }
    }
    eprintln!(
        "occlusion reference, triangles: {} through {forms:?}, {kept} kept ({small} small, {} large), kept by kind \
         {kept_by_kind:?}; {ROUNDS} graphs compared whole; floats equal only as no number: {nans}",
        ROUNDS * A_ROUND,
        kept - small,
    );
    // The test is of little worth if nearly all were dropped, or none: both ways are taken, by every kind
    // (but 4, which has no area but what rounding leaves it).
    assert!(kept > ROUNDS * A_ROUND / 5 && kept < ROUNDS * A_ROUND * 4 / 5, "{kept}");
    assert!(small > 2000 && kept - small > 2000, "{small} small of {kept}");
    assert!(kept_by_kind.iter().enumerate().all(|(kind, &n)| n > 0 || kind == 4), "{kept_by_kind:?}");
}

/// Meshes through the mesh routine of both forms and the reference (the source's mesh cases: the graph nearly
/// full and full, no indices, a count of indices that is no multiple of three, vertex counts that leave a
/// rest of the four-wide transform), and some with a matrix that puts vertices behind the eye.
#[test]
fn meshes_are_transformed_and_listed_as_the_plain_reference_does() {
    const MESHES: usize = 800;
    let forms = forms();
    assert!(!forms.is_empty(), "this processor runs neither form");
    let mut rng = Rng::new(0x0CC1_2026_1222_0002);
    let mut expected = vec![0u8; GRAPH_BYTES];
    let mut graphs = vec![vec![0u8; GRAPH_BYTES]; forms.len()];
    let (mut emitted, mut nans) = (0usize, 0usize);
    for case in 0..MESHES {
        let flags = (case % 8) as u32;
        let wild = case % 9 == 8;
        let mat = [
            [rng.f32_range(10.0, 40.0), rng.f32_range(-5.0, 5.0), 0.0, rng.f32_range(-0.02, 0.02)],
            [rng.f32_range(-5.0, 5.0), rng.f32_range(10.0, 30.0), 0.0, rng.f32_range(-0.02, 0.02)],
            [0.0, 0.0, rng.f32_range(0.5, 2.0), if wild { rng.f32_range(-1.0, 1.0) } else { rng.f32_range(0.05, 0.2) }],
            [
                rng.f32_range(10.0, 110.0),
                rng.f32_range(5.0, 65.0),
                rng.f32_range(1.0, 10.0),
                if wild { rng.f32_range(-2.0, 2.0) } else { rng.f32_range(1.0, 3.0) },
            ],
        ];
        let z_scale = rng.f32_range(0.5, 2.0);
        let base: i32 = match case {
            0 => 0x6fe,
            1 => 0x6fd,
            2 => 0x6f8,
            _ => (case % 16) as i32,
        };
        let vert_count: i32 = match case {
            3 => 0,
            4 => 1,
            5 => 3,
            6 => 5,
            7 => 256,
            _ => 3 + (rng.next_u32() % 90) as i32,
        };
        let verts: Vec<V4> = (0..vert_count.max(1))
            .map(|_| [rng.f32_range(-2.5, 2.5), rng.f32_range(-2.5, 2.5), rng.f32_range(0.2, 8.0), 1.0])
            .collect();
        let index_count: i32 = match case {
            3 => 0,
            4 => -3,
            5 => 2,
            _ => 3 * (1 + (rng.next_u32() % 45) as i32),
        };
        let indices: Vec<u8> = (0..index_count.max(3) + 3).map(|_| (rng.next_u32() % vert_count.max(1) as u32) as u8).collect();
        for graph in std::iter::once(&mut expected).chain(&mut graphs) {
            init_graph(graph, flags, 50.0);
            write_matrix(graph, mat, z_scale);
            graph[GRAPH_TRI_COUNT_OFF..GRAPH_TRI_COUNT_OFF + 4].copy_from_slice(&base.to_le_bytes());
        }
        // SAFETY: a whole graph, the vertices and indices made above, every index one of the vertices.
        unsafe { mesh(expected.as_mut_ptr(), verts.as_ptr(), indices.as_ptr(), index_count, vert_count) };
        for (form, graph) in forms.iter().zip(&mut graphs) {
            // SAFETY: as above, and a form this processor runs.
            unsafe { form.mesh(graph.as_mut_ptr(), verts.as_ptr(), indices.as_ptr(), index_count, vert_count) };
            if let Err(e) = same_graph(graph, &expected, &mut nans) {
                panic!("{form:?}, mesh {case} ({vert_count} vertices, {index_count} indices, base {base:#x}): {e}");
            }
        }
        let after = i32::from_le_bytes(expected[GRAPH_TRI_COUNT_OFF..GRAPH_TRI_COUNT_OFF + 4].try_into().unwrap());
        assert!((base..=0x700).contains(&after), "mesh {case}: {after:#x} triangles from {base:#x}");
        emitted += (after - base) as usize;
    }
    eprintln!(
        "occlusion reference, meshes: {MESHES} through {forms:?}, {emitted} triangles kept; floats equal only as \
         no number: {nans}"
    );
    assert!(emitted > MESHES * 4, "{emitted}");
}

/// Tiles through both rasterisers of both forms and the reference: triangles set up round each of the twelve
/// tiles, the small list to the small rasteriser and the large to the large (and crossed over on every
/// eighth tile), over pictures that start as zeros, negative zeros, NaNs, infinities and depths.
#[test]
fn tiles_are_drawn_as_the_plain_reference_draws_them() {
    const TILES: usize = 1800;
    const A_TILE: usize = 28;
    let forms = forms();
    assert!(!forms.is_empty(), "this processor runs neither form");
    let mut rng = Rng::new(0x0CC1_2026_1222_0003);
    let mut graph = vec![0u8; GRAPH_BYTES];
    let mut tris = vec![0u8; 64 * A_TILE];
    let (mut start, mut expected, mut got) = (Depth::new(), Depth::new(), Depth::new());
    let (mut small_drawn, mut large_drawn, mut written, mut nans) = (0usize, 0usize, 0usize, 0usize);
    for round in 0..TILES {
        let (tx, ty) = (((round % 4) * 32) as f32, (((round / 4) % 3) * 24) as f32);
        // Lanes 2 and 3 of the origin are not the routines' to read.
        let origin = [tx, ty, rng.f32_range(-1e6, 1e6), f32::NAN];
        init_graph(&mut graph, (round % 8) as u32, 100.0);
        tris.fill(0);
        let (mut small_ids, mut large_ids) = (Vec::new(), Vec::new());
        for k in 0..A_TILE {
            let small_made = k % 2 == 0;
            let span = if small_made { 3.9 } else { 30.0 };
            let (x, y) = (tx + rng.f32_range(-4.0, 34.0), ty + rng.f32_range(-4.0, 26.0));
            let v0 = [x, y, rng.f32_range(0.2, 20.0), 1.0];
            let v1 = [x + rng.f32_range(-2.0, span), y + rng.f32_range(0.2, span), rng.f32_range(0.2, 20.0), 1.0];
            let v2 = [x + rng.f32_range(0.2, span), y + rng.f32_range(-2.0, span), rng.f32_range(0.2, 20.0), 1.0];
            let was_small = small_sum(&graph);
            // SAFETY: a whole graph and room for `A_TILE` records.
            if unsafe { setup(graph.as_mut_ptr(), v0, v1, v2, tris.as_mut_ptr(), k as i32, 0) } != 0 {
                if small_sum(&graph) != was_small { small_ids.push(k as u16) } else { large_ids.push(k as u16) }
            }
        }
        if round % 8 == 7 {
            std::mem::swap(&mut small_ids, &mut large_ids);
        }
        start_depth(&mut start, round, &mut rng);
        expected.copy_from(&start);
        // SAFETY: the lists name records of `tris`; a tile's picture.
        unsafe {
            raster_large(large_ids.as_ptr(), large_ids.len() as i32, tris.as_ptr(), expected.ptr(), &origin);
            raster_small(small_ids.as_ptr(), small_ids.len() as u32, tris.as_ptr(), expected.ptr(), &origin);
        }
        for form in &forms {
            got.copy_from(&start);
            // SAFETY: as above, and a form this processor runs.
            unsafe {
                form.raster_large(large_ids.as_ptr(), large_ids.len() as i32, tris.as_ptr(), got.ptr(), &origin);
                form.raster_small(small_ids.as_ptr(), small_ids.len() as u32, tris.as_ptr(), got.ptr(), &origin);
            }
            if let Err(e) = same_floats(got.all(), expected.all(), &mut nans) {
                panic!("{form:?}, tile {round} at ({tx}, {ty}), {} small and {} large: {e}", small_ids.len(), large_ids.len());
            }
        }
        small_drawn += small_ids.len();
        large_drawn += large_ids.len();
        written += expected.all().iter().zip(start.all()).filter(|(now, was)| now.to_bits() != was.to_bits()).count();
    }
    eprintln!(
        "occlusion reference, tiles: {TILES} through {forms:?}, {small_drawn} triangles to the small rasteriser, \
         {large_drawn} to the large, {written} samples changed; floats equal only as no number: {nans}"
    );
    assert!(small_drawn > TILES * 2 && large_drawn > TILES * 2, "{small_drawn} small, {large_drawn} large");
    assert!(written > TILES * 100, "{written}");
}

/// Records of any bits at all through both rasterisers of both forms and the reference: no numbers,
/// infinities, denormals. Neither rasteriser may write outside its tile for any record.
#[test]
fn records_of_any_bits_are_drawn_as_the_plain_reference_draws_them() {
    const TILES: usize = 600;
    const A_TILE: usize = 16;
    let forms = forms();
    assert!(!forms.is_empty(), "this processor runs neither form");
    let mut rng = Rng::new(0x0CC1_2026_1222_0004);
    let mut tris = vec![0u8; 64 * A_TILE];
    let ids: Vec<u16> = (0..A_TILE as u16).collect();
    let (mut start, mut expected, mut got) = (Depth::new(), Depth::new(), Depth::new());
    let (mut written, mut nans) = (0usize, 0usize);
    let specials = [0u32, 0x8000_0000, 0x7fc0_0000, 0xffc0_0000, 0x7f80_0000, 0xff80_0000, 0x7fa0_0001, 0x0000_0001, 0x8000_0001];
    for round in 0..TILES {
        let (tx, ty) = (((round % 4) * 32) as f32, (((round / 4) % 3) * 24) as f32);
        let origin = [tx, ty, 0.0, 0.0];
        for word in tris.chunks_exact_mut(4) {
            let bits = match rng.next_u32() % 8 {
                // Any bits.
                0 | 1 => rng.next_u32(),
                // A special value.
                2 => specials[(rng.next_u32() as usize) % specials.len()],
                // A number of a size a record holds.
                _ => rng.f32_range(-150.0, 150.0).to_bits(),
            };
            word.copy_from_slice(&bits.to_le_bytes());
        }
        start_depth(&mut start, round, &mut rng);
        expected.copy_from(&start);
        // SAFETY: the list names the records of `tris`; a tile's picture.
        unsafe {
            raster_large(ids.as_ptr(), ids.len() as i32, tris.as_ptr(), expected.ptr(), &origin);
            raster_small(ids.as_ptr(), ids.len() as u32, tris.as_ptr(), expected.ptr(), &origin);
        }
        for form in &forms {
            got.copy_from(&start);
            // SAFETY: as above, and a form this processor runs.
            unsafe {
                form.raster_large(ids.as_ptr(), ids.len() as i32, tris.as_ptr(), got.ptr(), &origin);
                form.raster_small(ids.as_ptr(), ids.len() as u32, tris.as_ptr(), got.ptr(), &origin);
            }
            if let Err(e) = same_floats(got.all(), expected.all(), &mut nans) {
                panic!("{form:?}, tile {round} at ({tx}, {ty}): {e}");
            }
        }
        written += expected.all().iter().zip(start.all()).filter(|(now, was)| now.to_bits() != was.to_bits()).count();
    }
    eprintln!(
        "occlusion reference, records of any bits: {TILES} tiles of {A_TILE} through {forms:?}, {written} samples \
         changed; floats equal only as no number: {nans}"
    );
    assert!(written > TILES * 10, "{written}");
}

/// No triangles: nothing is read and nothing written, by either form.
#[test]
fn an_empty_list_draws_nothing() {
    let mut depth = Depth::new();
    start_depth(&mut depth, 2, &mut Rng::new(7));
    let was = depth.all().to_vec();
    for form in forms() {
        // SAFETY: nothing is read for a count of zero or under; a form this processor runs.
        unsafe {
            form.raster_small(std::ptr::null(), 0, std::ptr::null(), depth.ptr(), &[0.0; 4]);
            form.raster_large(std::ptr::null(), 0, std::ptr::null(), depth.ptr(), &[0.0; 4]);
            form.raster_large(std::ptr::null(), -5, std::ptr::null(), depth.ptr(), &[0.0; 4]);
        }
        assert!(depth.all().iter().zip(&was).all(|(a, b)| a.to_bits() == b.to_bits()), "{form:?}");
    }
}

// ----------------------------------------------------------------------------------------------------------
// For `crate::recomp`'s test of the placed routines.
// ----------------------------------------------------------------------------------------------------------

/// What [`through_the_titles_addresses`] found.
pub(in crate::recomp) struct Through {
    pub triangle_as_the_reference: bool,
    pub rasterisers_as_the_reference: bool,
    pub mesh_as_the_reference: bool,
    /// How many triangles a clipped mesh added to the graph's count: what the title's own clipped path gave.
    pub clipped_mesh_added: i32,
}

/// Calls the four routines as the title does, at the addresses they have in the image at `base` (so through
/// the jumps placed there), and compares with the plain reference.
pub(in crate::recomp) fn through_the_titles_addresses(base: usize) -> Through {
    type Setup = unsafe extern "win64" fn(*mut u8, *const V4, *const V4, *const V4, *mut u8, i32, i32) -> u64;
    type Mesh = unsafe extern "win64" fn(*mut u8, *const V4, *const u8, i32, i32, u8);
    type Small = unsafe extern "win64" fn(*const u16, u32, *const u8, *mut f32, *const V4);
    type Large = unsafe extern "win64" fn(*const u16, i32, *const u8, *mut f32, *const V4);
    // SAFETY: the starts of the four routines in the image, where jumps to routines of ours with these
    // signatures were placed.
    let (title_setup, title_mesh, title_small, title_large) = unsafe {
        (
            std::mem::transmute::<usize, Setup>(base + OCC_SETUP_AND_BIN_TRIANGLE_RVA),
            std::mem::transmute::<usize, Mesh>(base + OCC_TRANSFORM_AND_BIN_MESH_RVA),
            std::mem::transmute::<usize, Small>(base + OCC_RASTERIZE_SMALL_RVA),
            std::mem::transmute::<usize, Large>(base + OCC_RASTERIZE_LARGE_RVA),
        )
    };
    let mut rng = Rng::new(0x0CC1_2026_1222_0005);
    let mut nans = 0;

    // Triangles, then the first tile's two lists drawn.
    let (mut expected, mut graph) = (vec![0u8; GRAPH_BYTES], vec![0u8; GRAPH_BYTES]);
    init_graph(&mut expected, 7, 100.0);
    init_graph(&mut graph, 7, 100.0);
    let (mut small_ids, mut large_ids) = (Vec::new(), Vec::new());
    let mut triangle_as_the_reference = true;
    let mut local = 0i32;
    for k in 0..64 {
        let span = if k % 2 == 0 { 3.9 } else { 30.0 };
        let (x, y) = (rng.f32_range(-4.0, 34.0), rng.f32_range(-4.0, 26.0));
        let v0 = [x, y, rng.f32_range(0.2, 20.0), 1.0];
        let v1 = [x + rng.f32_range(-2.0, span), y + rng.f32_range(0.2, span), rng.f32_range(0.2, 20.0), 1.0];
        let v2 = [x + rng.f32_range(0.2, span), y + rng.f32_range(-2.0, span), rng.f32_range(0.2, 20.0), 1.0];
        let was_small = small_sum(&expected);
        // SAFETY: whole graphs, with room for 64 records.
        let (r, got) = unsafe {
            (
                setup(expected.as_mut_ptr(), v0, v1, v2, expected.as_mut_ptr().add(GRAPH_TRI_BUFFER_OFF), local, 0),
                title_setup(graph.as_mut_ptr(), &v0, &v1, &v2, graph.as_mut_ptr().add(GRAPH_TRI_BUFFER_OFF), local, 0),
            )
        };
        triangle_as_the_reference &= r == got;
        if r != 0 {
            if small_sum(&expected) != was_small { small_ids.push(local as u16) } else { large_ids.push(local as u16) }
            local += 1;
        }
    }
    triangle_as_the_reference &= same_graph(&graph, &expected, &mut nans).is_ok() && local > 8;
    let (mut depth_expected, mut depth) = (Depth::new(), Depth::new());
    depth_expected.tile().fill(0.0);
    depth.tile().fill(0.0);
    let origin = [0.0f32; 4];
    // SAFETY: the lists name records of the graphs; tiles' pictures.
    unsafe {
        let tris = expected.as_ptr().add(GRAPH_TRI_BUFFER_OFF);
        raster_large(large_ids.as_ptr(), large_ids.len() as i32, tris, depth_expected.ptr(), &origin);
        raster_small(small_ids.as_ptr(), small_ids.len() as u32, tris, depth_expected.ptr(), &origin);
        let tris = graph.as_ptr().add(GRAPH_TRI_BUFFER_OFF);
        title_large(large_ids.as_ptr(), large_ids.len() as i32, tris, depth.ptr(), &origin);
        title_small(small_ids.as_ptr(), small_ids.len() as u32, tris, depth.ptr(), &origin);
    }
    let rasterisers_as_the_reference = same_floats(depth.all(), depth_expected.all(), &mut nans).is_ok()
        && !small_ids.is_empty()
        && !large_ids.is_empty()
        && depth_expected.tile().iter().filter(|d| **d > 0.0).count() > 100;

    // A mesh, and the same mesh with the clip flag.
    let mat = [[30.0, 0.0, 0.0, 0.0], [0.0, 22.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.1], [64.0, 36.0, 2.0, 1.5]];
    let verts: Vec<V4> =
        (0..37).map(|_| [rng.f32_range(-2.0, 2.0), rng.f32_range(-2.0, 2.0), rng.f32_range(0.5, 6.0), 1.0]).collect();
    let indices: Vec<u8> = (0..96).map(|_| (rng.next_u32() % 37) as u8).collect();
    for g in [&mut expected, &mut graph] {
        init_graph(g, 7, 100.0);
        write_matrix(g, mat, 1.0);
    }
    // SAFETY: whole graphs, 37 vertices, 96 indices that each name one of them.
    unsafe {
        mesh(expected.as_mut_ptr(), verts.as_ptr(), indices.as_ptr(), 96, 37);
        title_mesh(graph.as_mut_ptr(), verts.as_ptr(), indices.as_ptr(), 96, 37, 0);
    }
    let count = |g: &[u8]| i32::from_le_bytes(g[GRAPH_TRI_COUNT_OFF..GRAPH_TRI_COUNT_OFF + 4].try_into().unwrap());
    let mesh_as_the_reference = same_graph(&graph, &expected, &mut nans).is_ok() && count(&expected) > 4;
    let before = count(&graph);
    // SAFETY: as above; with the clip flag the routine of ours calls the image's clipped path, which the test
    // put there.
    unsafe { title_mesh(graph.as_mut_ptr(), verts.as_ptr(), indices.as_ptr(), 96, 37, 1) };
    Through {
        triangle_as_the_reference,
        rasterisers_as_the_reference,
        mesh_as_the_reference,
        clipped_mesh_added: count(&graph) - before,
    }
}
