//! NVIDIA only: a NaN or an infinity in a colour a pixel program writes, or in a
//! float image store, becomes 0 (`MUD_NV_NAN_SCRUB=1`).
//!
//! Ported on 2026-12-05 from the Darner tree (`nvidia_support_and_lighting`,
//! `crates/darner-shader/src/emit/lower.rs`: `nan_scrub`, `Lower::scrub_nan`,
//! `scrub_nan_value` and their two call sites), which took it from rorodev6's
//! victory-nvidia-megafork; GPL-3.0-or-later. Darner's note: one such value
//! reaching the title's bloom, blur or the upscaler spreads into black patches
//! that stay in its history (black blobs on NVIDIA). Not what the console
//! does, so it is a switch. Darner's launcher sets it on in every run.
//!
//! Only the launcher's NVIDIA settings (`mudskipper_gpu::maker`) or a hand
//! set it; an AMD card's translations do not change, and the shader cache keys
//! on it only while it is on ([`super::exact_changes_key`]).

use super::super::bitcode::{Bin, V, pred};
use super::Lower;

/// Whether the scrub is asked for (`MUD_NV_NAN_SCRUB=1`).
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("MUD_NV_NAN_SCRUB").is_ok_and(|v| v.trim() == "1"))
}

impl Lower<'_> {
    /// `f`, or 0 where it is NaN or an infinity, with [`on`]; `f` without.
    /// Tested on its bits, so the host's compiler (NVIDIA's fast math) cannot
    /// fold the test away.
    pub(super) fn nv_scrub_nan(&mut self, f: V) -> V {
        if !on() {
            return f;
        }
        let c = self.cur;
        let bits = self.as_int(f);
        let mask = self.s.m.i32(0x7FFF_FFFF);
        let abs = self.s.m.bin(c, Bin::And, bits, mask);
        let inf = self.s.m.i32(0x7F80_0000);
        let bad = self.s.m.cmp(c, pred::IUGE, abs, inf);
        let zero = self.s.m.f32(0);
        self.s.m.select(c, bad, zero, f)
    }
}
