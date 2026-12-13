//! What our audio threads are given when they start (2026-12-12, the
//! crackling sound): the Opus decoding threads of `MUD_APU_ASYNC`
//! (`super::super::apu`) and, with `MUD_AUDIO_PRIORITY`, the XMA decoder.
//!
//! - **Denormal floats flushed** ([`flush_denormals`]). The title's own
//!   threads start with flush-to-zero set: its thread start (title+0x2215ea0)
//!   calls title+0x43a42e0, which ORs 0x8900 into MXCSR. Ours start with
//!   Windows' 0x1f80, neither flush-to-zero nor denormals-are-zero, so the
//!   quiet tails of decoded sound and of filter states (below 1.2e-38, far
//!   below hearing) run many times slower on x86, and what we write into the
//!   title's buffers may hand denormals to its mixer, which has no
//!   denormals-are-zero either. Larp's `console_float_mode` (nvidia/larp,
//!   larp-hle `placement.rs`, `LARP_DENORMALS`) sets both bits; so does this.
//! - **Off the slow cores** (`mudskipper_gpu::keep_off_slow_cores`), where
//!   the processor has two kinds.
//! - **MMCSS's "Pro Audio" class at "time critical"** ([`pro_audio`]), as
//!   Windows' own audio engine runs and as larp's XMA decoder does
//!   (`LARP_AUDIO_PRIORITY`, larp-hle `audio.rs` `raise_for_audio`).

/// MXCSR's flush-to-zero (results) and denormals-are-zero (inputs) bits.
#[cfg(target_arch = "x86_64")]
const FTZ_DAZ: u32 = 0x8000 | 0x0040;

/// Sets flush-to-zero and denormals-are-zero in the calling thread's MXCSR.
pub(crate) fn flush_denormals() {
    #[cfg(target_arch = "x86_64")]
    {
        let mut csr = 0u32;
        // SAFETY: reads and writes this thread's SSE control word; only the
        // two denormal bits change.
        unsafe {
            std::arch::asm!("stmxcsr [{}]", in(reg) &raw mut csr, options(nostack));
            csr |= FTZ_DAZ;
            std::arch::asm!("ldmxcsr [{}]", in(reg) &raw const csr, options(nostack));
        }
    }
}

/// The calling thread's MXCSR (tests).
#[cfg(all(test, target_arch = "x86_64"))]
fn mxcsr() -> u32 {
    let mut csr = 0u32;
    // SAFETY: reads this thread's SSE control word.
    unsafe { std::arch::asm!("stmxcsr [{}]", in(reg) &raw mut csr, options(nostack)) };
    csr
}

/// An audio worker of ours starts: denormals flushed and, where the
/// processor has two kinds of cores, the fast ones. What it got, for its
/// start line: whether it was kept off the slow cores.
pub(crate) fn audio_worker() -> bool {
    flush_denormals();
    #[cfg(windows)]
    {
        mudskipper_gpu::keep_off_slow_cores()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// A convolution worker of ours starts (`MUD_DSP_ASYNC`, `super::super::dsp`):
/// denormals flushed, at "time critical" as the title's mixer that hands it
/// blocks, and placed with the title's audio threads
/// (`mudskipper_gpu::keep_with_title_audio`: with `MUD_AUDIO_FAST` the fast
/// cores standing for the console's 8-13, else off the slow cores). Whether
/// it was moved.
#[cfg(windows)]
pub(crate) fn beside_title_audio() -> bool {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
    flush_denormals();
    // SAFETY: this thread's own pseudo handle.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
    mudskipper_gpu::keep_with_title_audio()
}

/// The calling thread at "time critical" and in MMCSS's "Pro Audio" class:
/// whether each was granted. The class lasts as long as the thread.
#[cfg(windows)]
pub(crate) fn pro_audio() -> (bool, bool) {
    use windows_sys::Win32::System::Threading::{
        AvSetMmThreadCharacteristicsW, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
    };
    // SAFETY: this thread's own pseudo handle.
    let critical = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) } != 0;
    let class: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
    let mut index = 0u32;
    // SAFETY: a NUL-terminated class name and a word to fill in; the
    // registration ends with the thread.
    let mmcss = !unsafe { AvSetMmThreadCharacteristicsW(class.as_ptr(), &mut index) }.is_null();
    (critical, mmcss)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both denormal bits are set on the calling thread, the rest of its
    /// control word kept; a denormal product is then 0.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn an_audio_worker_flushes_denormals() {
        std::thread::spawn(|| {
            let before = mxcsr();
            assert_eq!(before & FTZ_DAZ, 0, "Windows' threads start without them");
            audio_worker();
            assert_eq!(mxcsr(), before | FTZ_DAZ);
            let tiny = std::hint::black_box(1.0e-30f32);
            assert_eq!(std::hint::black_box(tiny * 1.0e-10), 0.0, "flushed");
            // Denormals-are-zero: a denormal input reads as 0.
            let denormal = std::hint::black_box(f32::from_bits(1));
            assert_eq!(std::hint::black_box(denormal * 2.0f32.powi(100)), 0.0);
        })
        .join()
        .unwrap();
    }
}
