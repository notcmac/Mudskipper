//! Values that change with time (movements), as the title keeps them packed (`title+0x4f3c8c0`): one for each track, at a
//! moment between two of its keys.
//!
//! A track's keys go by 64. Of each such part it says what the first is, and of eight keys at a time in how many bits it
//! has, for each, how much the step to the next one differs from the step before. So a key is a sum of sums.
//!
//! The title works out every step of the eight, for each eight, and adds them up. Only the sum is asked for, and how
//! often a difference is in it is known without the steps: here the differences are added up as they are and weighed
//! once, at the end.

use std::arch::x86_64::*;

/// Bits before what the parts have.
const HEAD: u32 = 0x80;

/// What a track begins with.
#[repr(C)]
struct Track {
    /// Words from here to the next.
    long: u32,
    /// Bits that say where a part's keys begin, and bits of its first.
    begin_bits: u8,
    first_bits: u8,
    /// Rows of eight words at its end, which are the keys.
    rows: u16,
    scale: f32,
    low: f32,
}

/// The `bits` bits from bit `at` of `words` on.
///
/// # Safety
/// They are there, and as far as eight bytes from their first word go. The processor has BMI1 and BMI2.
#[inline]
#[target_feature(enable = "bmi1,bmi2")]
unsafe fn bits_at(words: *const u32, at: u32, bits: u32) -> u32 {
    // SAFETY: by contract.
    let two = unsafe { words.add(at as usize >> 5).cast::<u64>().read_unaligned() };
    _bzhi_u32((two >> (at & 31)) as u32, bits)
}

#[inline]
#[target_feature(enable = "avx2")]
fn sum(v: __m256i) -> i32 {
    let v = _mm_add_epi32(_mm256_castsi256_si128(v), _mm256_extracti128_si256::<1>(v));
    let v = _mm_add_epi32(v, _mm_shuffle_epi32::<0b1110>(v));
    _mm_cvtsi128_si32(_mm_add_epi32(v, _mm_shuffle_epi32::<1>(v)))
}

/// The values of `count` tracks at `part` of the way from the key `key` to the next. `names` has where each goes: which
/// of `places`, which say where in `out` four begin, and which of the four. What goes to the four 16 before `leave_out`
/// is not worked out.
///
/// # Safety
/// As the title calls its own. The processor has AVX2, FMA, BMI1 and BMI2.
#[target_feature(enable = "avx2,fma,bmi1,bmi2")]
pub(crate) unsafe extern "win64" fn at_time(
    count: i32,
    mut track: *const u32,
    names: *const u16,
    key: u32,
    part: f32,
    out: *mut f32,
    places: *const u16,
    keys: i32,
    leave_out: i32,
) {
    let one = _mm256_set1_epi32(1);
    let zero = _mm256_setzero_si256();
    let (nth, eights) = (key >> 6, (key & 63) >> 3);
    let parts = (keys as u32).wrapping_add(63) >> 6;
    // How often each difference of the last eight is in the sum up to the key; of the eights before it.
    let within = (key & 7) as i32;
    let lanes = _mm256_setr_epi32(0, 1, 2, 3, 4, 5, 6, 7);
    let often = _mm256_max_epi32(_mm256_sub_epi32(_mm256_set1_epi32(within), lanes), zero);
    let of_eight = _mm256_sub_epi32(_mm256_set1_epi32(8), lanes);
    // (In the step from the key to the next are those up to it.)
    let up_to = _mm256_cmpgt_epi32(_mm256_set1_epi32(within + 1), lanes);
    for n in 0..count as u32 as usize {
        // SAFETY: by contract, all of it.
        unsafe {
            let Track { long, begin_bits, first_bits, rows, scale, low } = track.cast::<Track>().read();
            let name = usize::from(names.add(n).read());
            let place = places.add(name >> 2).read();
            if leave_out.wrapping_sub(16) as u32 != u32::from(place) {
                let (begin_bits, first_bits) = (u32::from(begin_bits), u32::from(first_bits));
                let at = HEAD + begin_bits * nth;
                let begin = bits_at(track, at, begin_bits);
                let first = bits_at(track, HEAD + begin_bits * parts + first_bits * nth, first_bits);
                let (mut value, mut step) = (first as i32, 0);
                let ends = bits_at(track, at + begin_bits, begin_bits);
                if ends != begin || nth == parts.wrapping_sub(1) {
                    let row = track.add(long as usize).cast::<__m256i>().sub(usize::from(rows));
                    let mut from = begin;
                    let mut wide = HEAD + (begin_bits + first_bits) * parts + nth * 8 + begin;
                    // The differences so far, and what those were before each eight, added up.
                    let (mut all, mut before) = (zero, zero);
                    let mut eight = 0;
                    let last = loop {
                        // As many noughts as it has bits, and a one.
                        let two = track.add(wide as usize >> 5).cast::<u64>().read_unaligned();
                        let bits = _tzcnt_u32((two >> (wide & 31)) as u32);
                        wide += bits + 1;
                        let at = row.add(from as usize >> 5);
                        let down = _mm_cvtsi32_si128((from & 31) as i32);
                        let up = _mm_cvtsi32_si128(32 - (from & 31) as i32);
                        let unused = _mm_cvtsi32_si128(32 - bits as i32);
                        from += bits;
                        let packed = _mm256_or_si256(
                            _mm256_srl_epi32(_mm256_loadu_si256(at), down),
                            _mm256_sll_epi32(_mm256_loadu_si256(at.add(1)), up),
                        );
                        let packed = _mm256_and_si256(packed, _mm256_srl_epi32(_mm256_set1_epi32(-1), unused));
                        // (The lowest bit says whether it is below nought.)
                        let differs = _mm256_xor_si256(
                            _mm256_srli_epi32::<1>(packed),
                            _mm256_sub_epi32(zero, _mm256_and_si256(packed, one)),
                        );
                        if eight == eights {
                            break differs;
                        }
                        before = _mm256_add_epi32(before, all);
                        all = _mm256_add_epi32(all, differs);
                        eight += 1;
                    };
                    let whole = _mm256_mullo_epi32(all, _mm256_add_epi32(of_eight, _mm256_set1_epi32(within)));
                    let sums = _mm256_add_epi32(
                        _mm256_add_epi32(_mm256_slli_epi32::<3>(before), whole),
                        _mm256_mullo_epi32(last, often),
                    );
                    value = value.wrapping_add(sum(sums));
                    step = sum(_mm256_add_epi32(all, _mm256_and_si256(last, up_to)));
                }
                let (here, next) = (value as f32, value.wrapping_add(step) as f32);
                let between = part.mul_add(next - here, here);
                out.add(usize::from(place) + (name & 3)).write(scale.mul_add(between, low));
            }
            track = track.add(long as usize);
        }
    }
}
