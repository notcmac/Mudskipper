//! Denormal floats flushed on every thread that runs the title's code
//! (`MUD_DENORMALS`, added 2026-12-13; on by default since 2026-12-13 (the
//! user's stutter drive: 'yea i tested and its really good'; the user: make
//! them default); `0` or `off` turns it off). Ported from the
//! CMAC Engine's `console_float_mode` (nvidia/cmac/crates/cmac-hle/src/
//! modules/placement.rs, `CMAC_DENORMALS`; there from vodka b766927).
//!
//! The console's float mode, from the title itself: its thread start
//! (title+0x2215ea0, the routine every thread it makes starts in) and its
//! start-up on the main thread (title+0x221ef40) both call title+0x43a42e0,
//! which ORs 0x8900 into MXCSR: flush-to-zero (0x8000) with the underflow
//! and denormal exceptions masked (Windows' 0x1f80 masks them already).
//! Denormals-are-zero (0x40) the title never sets. So its own threads
//! already flush denormal results; what this adds is denormals-are-zero on
//! them (denormal inputs read as zero, as the CMAC Engine and vodka do), and
//! both bits on our threads that run the title's callbacks (its task
//! queues' work), which start with Windows' 0x1f80. Arithmetic on denormal
//! floats is many times slower on x86.
//!
//! Where it is set (with the switch on, as it is unset):the title's main thread before its
//! entry (`mudskipper_loader`), each thread the title makes, before its own
//! start routine (`mudskipper_hle`'s `CreateThread`), and our task-queue
//! threads (`mudskipper_hle`'s `xasync`). Our audio workers set both bits
//! whatever the switch (`mudskipper_hle`'s `audio::worker`).

/// MXCSR's flush-to-zero (results) and denormals-are-zero (inputs) bits.
pub const FTZ_DAZ: u32 = 0x8000 | 0x0040;

/// Whether a `MUD_DENORMALS` value turns it on: unset (or empty) on, `0` or
/// `off` (spaces around them ignored) off, any other value on. On by default
/// since 2026-12-13 (the user's stutter drive: 'yea i tested and its really
/// good'; the user: make them default); off unless set before. Pure.
pub fn on_for(value: Option<&str>) -> bool {
    value.is_none_or(|v| !matches!(v.trim(), "0" | "off"))
}

/// `MUD_DENORMALS`, read once.
pub fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| on_for(std::env::var("MUD_DENORMALS").ok().as_deref()))
}

/// Sets [`FTZ_DAZ`] in the calling thread's MXCSR, whatever the switch.
pub fn flush_denormals() {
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

/// A thread that runs the title's code begins: [`flush_denormals`] with
/// the switch on, nothing otherwise.
pub fn title_code_thread() {
    if on() {
        flush_denormals();
    }
}

/// The calling thread's MXCSR.
#[cfg(target_arch = "x86_64")]
pub fn mxcsr() -> u32 {
    let mut csr = 0u32;
    // SAFETY: reads this thread's SSE control word.
    unsafe { std::arch::asm!("stmxcsr [{}]", in(reg) &raw mut csr, options(nostack)) };
    csr
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On by default since 2026-12-13; `0` or `off` turns it off.
    #[test]
    fn the_switch_is_on_by_default_unless_zero_or_off() {
        assert!(on_for(None), "unset: on");
        assert!(on_for(Some("")) && on_for(Some("1")) && on_for(Some(" 1 ")) && on_for(Some("on")));
        assert!(!on_for(Some("0")) && !on_for(Some(" 0 ")) && !on_for(Some("off")) && !on_for(Some(" off ")));
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn denormals_are_flushed_on_the_thread() {
        std::thread::spawn(|| {
            let before = mxcsr();
            assert_eq!(before & FTZ_DAZ, 0, "Windows' threads start without them");
            let tiny = std::hint::black_box(f32::MIN_POSITIVE);
            assert!(std::hint::black_box(tiny) / std::hint::black_box(2.0f32) > 0.0);
            flush_denormals();
            // (Bits 0-5 are sticky exception flags the division above set.)
            assert_eq!(mxcsr() & !0x3f, (before | FTZ_DAZ) & !0x3f);
            let half = std::hint::black_box(tiny) / std::hint::black_box(2.0f32);
            assert_eq!(half, 0.0, "a denormal result is flushed to zero");
            // A denormal input reads as zero.
            let denormal = f32::from_bits(1);
            assert_eq!(std::hint::black_box(denormal) * std::hint::black_box(1.0f32), 0.0);
        })
        .join()
        .unwrap();
    }
}
