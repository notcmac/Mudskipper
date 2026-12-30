//! How many others each of the title's jobs waits for (`title+0x4e53ad0`).
//!
//! There can be 4,352 jobs. A row of bits for each says which others wait for it. How many a job still waits for is a
//! number of seven bits, each bit in a row of its own, so one step takes one from as many jobs as a register has bits.
//! The title goes by 16 bytes and adds a number of all ones; here it is 32, and what is borrowed goes from bit to bit.

use std::arch::x86_64::*;

/// Bytes in a row.
pub(crate) const ROW: usize = 0x220;
/// The bits of the numbers, lowest first; behind them the row of who still waits at all.
const BITS: usize = 7;
const NUMBERS: usize = 0x310;
/// The byte that says that who waits has changed.
const CHANGED: usize = 0x1850;
/// Where the address of the rows of who waits for whom is.
pub(crate) const WAITING: usize = 0x1AA0;

/// Takes one from the number of every job that waited for `job`.
///
/// # Safety
/// As the title calls its own: `jobs` is its block, which nobody else has meanwhile. The processor has AVX2.
#[target_feature(enable = "avx2")]
pub(crate) unsafe extern "win64" fn done(jobs: *mut u8, job: i16) {
    // SAFETY: by contract, the title's own places. (A number below 0 would be a row far past the last, as for the title.)
    unsafe {
        let row = jobs.add(WAITING).cast::<*const u8>().read();
        let row = row.wrapping_add(job as u32 as usize * ROW);
        for at in (0..ROW).step_by(32) {
            let mut take = _mm256_loadu_si256(row.add(at).cast());
            let mut any = _mm256_setzero_si256();
            for bit in 0..BITS {
                let bits = jobs.add(NUMBERS + bit * ROW + at).cast::<__m256i>();
                let had = _mm256_loadu_si256(bits);
                let has = _mm256_xor_si256(had, take);
                take = _mm256_andnot_si256(had, take);
                any = _mm256_or_si256(any, has);
                _mm256_storeu_si256(bits, has);
            }
            _mm256_storeu_si256(jobs.add(NUMBERS + BITS * ROW + at).cast(), any);
        }
        jobs.add(CHANGED).write(1);
    }
}
