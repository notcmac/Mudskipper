//! sc-everything-12 (2026-12-26, the AMD speed plan's registry lane): the title cheats' peeks
//! without a system call where none is needed. Under `CMAC_AMD_PEEK_DIRECT` on an AMD card
//! (vendor 0x1002; off by default, always off on another card):
//! - the image's fixed globals read on every update (the player's ped and vehicle, the clock's
//!   hour and minute) are loaded straight from the mapped image, once the first read of each went
//!   through the kernel and the global lies inside the image;
//! - every other peek (heap pointers, places) still goes through `ReadProcessMemory`, into eight
//!   bytes on the stack rather than a new `Vec`.
//!
//! The values read are the same; only the way they are read changes. Off, `super::peek` keeps
//! today's path and nothing here runs. Counts (`CMAC_AMD_W0_COUNTERS`) go to the registry lane's
//! counters in cmac-gpu, which log `title peeks: direct D, syscalls S a frame` and record
//! black-box event 972 (`amd.peek_direct`).

use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering::Relaxed};

use cmac_gpu::amd_speed::registry as lane;

/// The switch, one atomic load a call once the host device is made.
pub(super) static PEEK_DIRECT: cmac_gpu::amd_speed::Switch = cmac_gpu::amd_speed::Switch::new(lane::PEEK_DIRECT);

/// The fixed globals loaded directly: offset in the image and width in bytes. The ped and vehicle
/// are `super::PLAYER_PED` / `super::PLAYER_VEHICLE`; the clock is the time lock's
/// `CLOCK_HOUR` / `CLOCK_MINUTE` (`crate::time_lock`).
pub(super) const GLOBALS: [(usize, usize); 4] = [(super::PLAYER_PED, 8), (super::PLAYER_VEHICLE, 8), (0xab5_cdd0, 4), (0xab5_cdd4, 4)];

const UNTRIED: u8 = 0;
const PROVEN: u8 = 1;
const REFUSED: u8 = 2;

/// Each global's state: untried, proven (read by the kernel once, inside the image: loaded
/// directly from then on) or refused (never loaded directly).
static STATE: [AtomicU8; GLOBALS.len()] = [const { AtomicU8::new(UNTRIED) }; GLOBALS.len()];
/// The image base the states belong to.
static STATE_BASE: AtomicUsize = AtomicUsize::new(0);

/// Which of [`GLOBALS`] `off` (from the image base) and `n` bytes are, if one of them exactly: the
/// same offset, the same width, and aligned to it. Pure.
pub(super) fn slot(off: usize, n: usize) -> Option<usize> {
    GLOBALS.iter().position(|&(at, width)| at == off && width == n && off.is_multiple_of(n))
}

/// How one peek is read. Pure: `on` the switch, `state` the global's (None: not one of them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Way {
    /// Today's path: `super::read`'s `Vec`.
    Old,
    /// `ReadProcessMemory` into the stack.
    Stack,
    /// The first read of a global: through the kernel, then proven or refused.
    Prove,
    /// A volatile load from the image.
    Direct,
}

pub(super) const fn way(on: bool, state: Option<u8>) -> Way {
    match (on, state) {
        (false, _) => Way::Old,
        (true, None) | (true, Some(REFUSED)) => Way::Stack,
        (true, Some(PROVEN)) => Way::Direct,
        (true, Some(_)) => Way::Prove,
    }
}

/// `n` (1 to 8) bytes at `at` through the kernel, into the stack, little-endian.
pub(super) fn stack_peek(at: usize, n: usize) -> Option<u64> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let n = n.min(8);
    let mut v = [0u8; 8];
    let mut done = 0usize;
    // SAFETY: the kernel copies at most `n` (<= 8) bytes into `v`, and fails where there is
    // nothing to read.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, v.as_mut_ptr().cast(), n, &mut done) };
    lane::PEEK_SYSCALLS.add(1);
    (ok != 0 && done == n).then_some(u64::from_le_bytes(v))
}

/// A volatile, aligned load of a proven global (4 or 8 bytes).
///
/// # Safety
/// `at` must be a proven global: inside the mapped image, read by the kernel once, aligned to `n`.
unsafe fn load(at: usize, n: usize) -> u64 {
    // SAFETY: by the caller; a mapped image stays mapped for the process's life.
    unsafe {
        match n {
            8 => (at as *const u64).read_volatile(),
            _ => u64::from((at as *const u32).read_volatile()),
        }
    }
}

/// `super::peek` under the switch.
pub(super) fn peek(at: usize, n: usize) -> Option<u64> {
    let found = crate::runtime::main_image().and_then(|base| Some((base, slot(at.checked_sub(base)?, n)?)));
    let Some((base, i)) = found else { return stack_peek(at, n) };
    if STATE_BASE.load(Relaxed) != base {
        // A new image (only the first time in practice): every global untried again.
        for s in &STATE {
            s.store(UNTRIED, Relaxed);
        }
        STATE_BASE.store(base, Relaxed);
    }
    match way(true, Some(STATE[i].load(Relaxed))) {
        Way::Direct => {
            lane::PEEK_DIRECT_LOADS.add(1);
            // SAFETY: proven below: inside the image, read by the kernel, aligned.
            Some(unsafe { load(at, n) })
        }
        Way::Prove => {
            let v = stack_peek(at, n);
            let inside = GLOBALS[i].0 + n <= crate::runtime::image_size(base);
            let state = if v.is_some() && inside { PROVEN } else { REFUSED };
            STATE[i].store(state, Relaxed);
            tracing::info!(
                at = format_args!("+{:#x}", GLOBALS[i].0),
                bytes = n,
                direct = state == PROVEN,
                "amd.peek_direct: {}: the title cheats' fixed global is {}",
                lane::PEEK_DIRECT,
                if state == PROVEN { "loaded from the image from now on" } else { "still read through the kernel" }
            );
            v
        }
        Way::Stack | Way::Old => stack_peek(at, n),
    }
}

/// How many of [`GLOBALS`] are loaded directly now.
pub(super) fn proven() -> u64 {
    STATE.iter().filter(|s| s.load(Relaxed) == PROVEN).count() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_or_another_card_keeps_todays_read() {
        // Not an AMD card, asked or not: off, so `super::peek` is today's path.
        for asked in [false, true] {
            let on = cmac_gpu::amd_speed::on_for(asked, false);
            for state in [None, Some(UNTRIED), Some(PROVEN), Some(REFUSED)] {
                assert_eq!(way(on, state), Way::Old);
            }
        }
        // Unset in the tests: the switch is off on any card.
        assert!(std::env::var_os(lane::PEEK_DIRECT).is_none());
        assert!(!PEEK_DIRECT.on());
        // Today's path and the stack read give the same value.
        let word: u64 = 0x1122_3344_5566_7788;
        let at = std::ptr::addr_of!(word) as usize;
        assert_eq!(super::super::peek(at, 8), Some(word));
        assert_eq!(super::super::peek(at, 4), Some(0x5566_7788));
        assert_eq!(super::super::peek(at, 1), Some(0x88));
        for n in [1, 2, 4, 8] {
            assert_eq!(stack_peek(at, n), super::super::peek(at, n), "{n}");
        }
        assert_eq!(super::super::peek(0, 8), None);
        assert_eq!(stack_peek(0, 8), None);
        // Nothing counted while the counters are off.
        assert_eq!(lane::PEEK_SYSCALLS.get(), 0);
        assert_eq!(lane::PEEK_DIRECT_LOADS.get(), 0);
        assert_eq!(proven(), 0);
    }

    #[test]
    fn only_the_fixed_globals_are_loaded_directly() {
        assert_eq!(way(true, None), Way::Stack);
        assert_eq!(way(true, Some(UNTRIED)), Way::Prove);
        assert_eq!(way(true, Some(PROVEN)), Way::Direct);
        assert_eq!(way(true, Some(REFUSED)), Way::Stack);
        assert_eq!(slot(super::super::PLAYER_PED, 8), Some(0));
        assert_eq!(slot(super::super::PLAYER_VEHICLE, 8), Some(1));
        assert_eq!(slot(0xab5_cdd0, 4), Some(2));
        assert_eq!(slot(0xab5_cdd4, 4), Some(3));
        // Another width or offset: through the kernel.
        assert_eq!(slot(super::super::PLAYER_PED, 4), None);
        assert_eq!(slot(0xab5_cdd0, 8), None);
        assert_eq!(slot(super::super::PLAYER_PED + 8, 8), None);
        for (at, n) in GLOBALS {
            assert_eq!(at % n, 0);
        }
        // The load reads what the kernel reads.
        let word: u64 = 0x0102_0304_0a0b_0c0d;
        let at = std::ptr::addr_of!(word) as usize;
        assert_eq!(Some(unsafe { load(at, 8) }), stack_peek(at, 8));
        assert_eq!(Some(unsafe { load(at, 4) }), stack_peek(at, 4));
    }
}
