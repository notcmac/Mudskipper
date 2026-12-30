//! How long a part of a curve through points (Catmull and Rom's) is (`title+0x51bcb40`): roads and paths are made of
//! them.
//!
//! The title walks the curve in as many pieces as it says and works each out when the last is done. Here eight are
//! worked out at once, an axis to a register. Every rounding is the title's: the same operations on the same numbers in
//! the same order, and what it adds up from piece to piece is added up one by one here too.

use std::arch::x86_64::*;

/// As the title has it: the curve goes from the second of the points to the third.
#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub(crate) struct Curve {
    pub points: [[f32; 4]; 4],
    pub other: [f32; 4],
    pub pieces: i32,
}

const _: () = assert!(std::mem::offset_of!(Curve, pieces) == 0x50);

/// `((a t + b) t + c) t + d`, half of which is the place at `t`: of all axes at one `t`, or of one axis at eight.
#[derive(Clone, Copy)]
struct Cubic<V> {
    a: V,
    b: V,
    c: V,
    d: V,
}

impl Cubic<__m128> {
    #[inline]
    #[target_feature(enable = "avx2,fma")]
    fn through([p0, p1, p2, p3]: [__m128; 4]) -> Self {
        let less_three = _mm_set1_ps(-3.0);
        let far = _mm_fnmadd_ps(p2, _mm_set1_ps(4.0), p3);
        let end = _mm_sub_ps(_mm_fmadd_ps(p2, less_three, p3), p0);
        Self {
            a: _mm_fnmadd_ps(p1, less_three, end),
            b: _mm_fmadd_ps(p0, _mm_set1_ps(2.0), _mm_fmsub_ps(p1, _mm_set1_ps(-5.0), far)),
            c: _mm_sub_ps(p2, p0),
            d: _mm_add_ps(p1, p1),
        }
    }

    #[inline]
    #[target_feature(enable = "avx2,fma")]
    fn at(&self, t: __m128) -> __m128 {
        let two = _mm_fmadd_ps(t, _mm_fmadd_ps(t, self.a, self.b), self.c);
        _mm_mul_ps(_mm_fmadd_ps(t, two, self.d), _mm_set1_ps(0.5))
    }

    #[inline]
    #[target_feature(enable = "avx2,fma")]
    fn axis<const LANE: i32>(&self) -> Cubic<__m256> {
        Cubic { a: all::<LANE>(self.a), b: all::<LANE>(self.b), c: all::<LANE>(self.c), d: all::<LANE>(self.d) }
    }
}

impl Cubic<__m256> {
    #[inline]
    #[target_feature(enable = "avx2,fma")]
    fn at(&self, t: __m256) -> __m256 {
        let two = _mm256_fmadd_ps(t, _mm256_fmadd_ps(t, self.a, self.b), self.c);
        _mm256_mul_ps(_mm256_fmadd_ps(t, two, self.d), _mm256_set1_ps(0.5))
    }
}

/// One of the four numbers, in all eight lanes.
#[inline]
#[target_feature(enable = "avx2,fma")]
fn all<const LANE: i32>(v: __m128) -> __m256 {
    _mm256_broadcastss_ps(_mm_permute_ps::<LANE>(v))
}

/// `before - these`, where `before` is each lane's neighbour: the last one of the eight before for the first. And
/// `these` turned so that they are what the next eight begin with.
#[inline]
#[target_feature(enable = "avx2,fma")]
fn way(these: __m256, before: __m256) -> (__m256, __m256) {
    let turned = _mm256_permutevar8x32_ps(these, _mm256_setr_epi32(7, 0, 1, 2, 3, 4, 5, 6));
    (_mm256_sub_ps(_mm256_blend_ps::<1>(turned, before), these), turned)
}

/// The root of `square` as near as the title takes it: nought for what is too small to have one over it.
macro_rules! root {
    ($square:expr, $all:ident, $rsqrt:ident, $mul:ident, $fmadd:ident, $fmsub:ident, $cmp:ident, $and:ident) => {{
        let (square, less_half) = ($square, $all(-0.5));
        let near = $rsqrt(square);
        let off = $mul($mul(near, near), square);
        let over = $fmadd($fmsub(less_half, off, less_half), near, near);
        $and($cmp::<_CMP_LE_OS>($all(f32::MIN_POSITIVE), square), $mul(over, square))
    }};
}

/// Whether the first three of `v` are the same number.
#[inline]
#[target_feature(enable = "avx2,fma")]
fn one_number(v: __m128) -> bool {
    let v = _mm_castps_si128(v);
    let same = _mm_cmpeq_epi32(v, _mm_shuffle_epi32::<0>(v));
    _mm_movemask_ps(_mm_castsi128_ps(same)) & 7 == 7
}

/// The length of the curve between two places on it: the sum of its pieces', in all four numbers at `out`.
///
/// # Safety
/// As the title calls its own. The processor has AVX2 and FMA.
#[target_feature(enable = "avx2,fma")]
pub(crate) unsafe extern "win64" fn length(
    curve: *const Curve,
    out: *mut [f32; 4],
    from: *const [f32; 4],
    to: *const [f32; 4],
) {
    // SAFETY: by contract.
    let (points, pieces, from, to) = unsafe {
        let point = |n: usize| _mm_loadu_ps((*curve).points[n].as_ptr());
        let ends = (_mm_loadu_ps(from.cast()), _mm_loadu_ps(to.cast()));
        ([point(0), point(1), point(2), point(3)], (*curve).pieces, ends.0, ends.1)
    };
    let mut sum = 0.0;
    if pieces > 0 {
        let cubic = Cubic::through(points);
        let count = _mm_set1_ps(pieces as f32);
        let near = _mm_rcp_ps(count);
        let less = _mm_fmsub_ps(_mm_fmsub_ps(near, count, _mm_set1_ps(1.0)), near, near);
        let step = _mm_mul_ps(less, _mm_sub_ps(from, to));
        let mut last = cubic.at(from);
        if one_number(from) && one_number(to) {
            let (x, y, z) = (cubic.axis::<0x00>(), cubic.axis::<0x55>(), cubic.axis::<0xAA>());
            let mut before = (all::<0x00>(last), all::<0x55>(last), all::<0xAA>(last));
            let (mut t, step) = (_mm_cvtss_f32(from), _mm_cvtss_f32(step));
            let mut left = pieces as usize;
            while left > 0 {
                // (`t` goes on by steps too, one by one.)
                let mut ts = [0.0; 8];
                for lane in &mut ts {
                    t += step;
                    *lane = t;
                }
                // SAFETY: eight numbers of ours.
                let ts = unsafe { _mm256_loadu_ps(ts.as_ptr()) };
                let (dx, dy, dz);
                (dx, before.0) = way(x.at(ts), before.0);
                (dy, before.1) = way(y.at(ts), before.1);
                (dz, before.2) = way(z.at(ts), before.2);
                let square = _mm256_add_ps(_mm256_mul_ps(dx, dx), _mm256_mul_ps(dy, dy));
                let square = _mm256_add_ps(square, _mm256_mul_ps(dz, dz));
                let roots = root!(
                    square,
                    _mm256_set1_ps,
                    _mm256_rsqrt_ps,
                    _mm256_mul_ps,
                    _mm256_fmadd_ps,
                    _mm256_fmsub_ps,
                    _mm256_cmp_ps,
                    _mm256_and_ps
                );
                let mut long = [0f32; 8];
                // SAFETY: eight numbers of ours.
                unsafe { _mm256_storeu_ps(long.as_mut_ptr(), roots) };
                let here = left.min(8);
                left -= here;
                for long in &long[..here] {
                    sum += long;
                }
            }
        } else {
            // (Nobody was seen to ask for a place of its own on each axis.)
            let mut t = from;
            for _ in 0..pieces {
                t = _mm_add_ps(t, step);
                let here = cubic.at(t);
                let way = _mm_sub_ps(last, here);
                let square = _mm_blend_ps::<8>(_mm_mul_ps(way, way), _mm_setzero_ps());
                let square = _mm_hadd_ps(square, square);
                let square = _mm_hadd_ps(square, square);
                sum += _mm_cvtss_f32(root!(
                    square,
                    _mm_set1_ps,
                    _mm_rsqrt_ps,
                    _mm_mul_ps,
                    _mm_fmadd_ps,
                    _mm_fmsub_ps,
                    _mm_cmp_ps,
                    _mm_and_ps
                ));
                last = here;
            }
        }
    }
    // SAFETY: by contract.
    unsafe { _mm_storeu_ps(out.cast(), _mm_set1_ps(sum)) };
}
