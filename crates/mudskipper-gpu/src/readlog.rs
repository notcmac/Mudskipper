//! Diagnostics (`MUD_READBACK_LOG=1`; off): the title's small read-backs (a
//! row of at most 96 bytes: its exposure metering's 5x1 and 1x1 float
//! targets) as they land in title memory, per destination: the first 16,
//! every one with a value not finite (the first 64 of those), and every
//! 600th. Whether a launch's black shade begins with a read-back the title
//! takes for its exposure or light state at world entry (one launch of four
//! lit, the others black for good, 2026-12-11).

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Whether the read-backs are logged (`MUD_READBACK_LOG`).
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_READBACK_LOG"))
}

/// Landings so far, by destination.
static SEEN: Mutex<Option<HashMap<usize, u64>>> = Mutex::new(None);

/// A read-back of `bytes` bytes (one row) lands at title memory `at`, from
/// `from` (the read-back buffer's mapping).
pub(crate) fn landed(at: usize, from: *const u8, bytes: usize) {
    if bytes == 0 || bytes > 96 {
        return;
    }
    let mut values = [0f32; 24];
    // SAFETY: the caller's mapping holds `bytes` bytes at `from`.
    unsafe { std::ptr::copy_nonoverlapping(from, values.as_mut_ptr().cast::<u8>(), bytes & !3) };
    let values = &values[..bytes / 4];
    let n = {
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        let n = seen.get_or_insert_with(Default::default).entry(at).or_insert(0);
        *n += 1;
        *n
    };
    let odd = values.iter().any(|v| !v.is_finite());
    static ODD: AtomicU64 = AtomicU64::new(0);
    if n <= 16 || n.is_multiple_of(600) || (odd && ODD.fetch_add(1, Relaxed) < 64) {
        tracing::info!(
            frame = crate::frame::current(),
            to = format_args!("{at:#x}"),
            bytes,
            n,
            not_finite = odd,
            values = ?values,
            "a small read-back lands in title memory (MUD_READBACK_LOG)"
        );
    }
}
