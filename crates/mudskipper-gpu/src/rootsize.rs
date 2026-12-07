//! Root shader resource views brought up to date for the size the title's
//! engine gave them, not to their buffer's end (`MUD_ROOT_SIZES=1`, read
//! once; off by default). Ported from larp (`larp-gpu` `rootsize.rs`, the
//! setters in `apps/larp` `pieces.rs`, GPL-3.0-or-later), engine exchange
//! §3.7.
//!
//! The title binds a root view by address alone, so a view is taken as all
//! that is left of its buffer (`crate::draw` `root_view`, `root_srv_table`),
//! and all of that is brought up to date for every draw. The engine knows
//! the size: its setters (`gctx_set_root_srv`, `cctx_set_root_srv`) store it
//! beside the address before the bind. With the switch the front end
//! detours them (`apps/mudskipper` `rootsize.rs`) and passes on what each
//! stored ([`learned`]).
//!
//! **Carried, not looked up** (as larp): what a setter stored is kept for
//! the thread that ran it and for its kind (compute or graphics), and the
//! next root view bind of that kind on that thread takes it if it binds that
//! very address, in the same frame or the next ([`bound`]); it is then used
//! up. An address-to-size map gave sizes to binds the setters never saw
//! (larp: the structure builder's binds matched an address another view of
//! another size once had).
//!
//! The size is used only where the view is read as a shader resource view:
//! that many bytes are brought up to date, and the view itself still runs to
//! the copy's end. Constant buffers (taken as 64 KiB), unordered access
//! views and views without a size are brought up to date as before.
//!
//! What it assumes: a shader reads no further than the engine's size. If one
//! does, the bytes there stay what they were at an earlier refresh. (A cut
//! at 1 MiB once left mesh streams stale here; the engine's sizes larp saw
//! reach 0.58 MB.)

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

static HOOKED: AtomicBool = AtomicBool::new(false);
/// Binds that took a size, and setters' sizes stored over before a bind
/// took them (for the log).
static TAKEN: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// What the setters of each kind (graphics, compute) last stored on
    /// this thread and no bind has taken yet: (address, size, frame);
    /// address 0 for none.
    static SET: [Cell<(u64, u64, u64)>; 2] = const { [Cell::new((0, 0, 0)), Cell::new((0, 0, 0))] };
}

/// Whether the setters are to be detoured (`MUD_ROOT_SIZES=1`).
pub fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_ROOT_SIZES").is_some_and(|v| v == "1"))
}

/// Both setters are detoured: binds take the sizes they store from here on.
pub fn hooked() {
    HOOKED.store(true, Relaxed);
}

/// A setter of the compute kind (`compute`) or the graphics one stored
/// `address` for a bind to come on this thread, with the view's `size` in
/// bytes.
pub fn learned(compute: bool, address: u64, size: u64) {
    if address == 0 {
        return;
    }
    let frame = crate::frame::current();
    SET.with(|set| set[usize::from(compute)].set((address, size, frame)));
}

/// What a bind of `address` takes from `stored` (as [`SET`] holds it) in
/// `frame`: the size, if it is that address's, from this frame or the
/// last, and not 0.
fn take(stored: (u64, u64, u64), address: u64, frame: u64) -> Option<u64> {
    let (at, size, when) = stored;
    (address != 0 && at == address && frame.saturating_sub(when) <= 1 && size > 0).then_some(size)
}

/// The title bound a root view of the compute kind (`compute`) or the
/// graphics one at `address` on this thread: the size the engine's setter
/// of that kind stored for it, if one did and no bind took it yet (it is
/// used up now). 0 without one, or without the detours.
pub(crate) fn bound(compute: bool, address: u64) -> u64 {
    if !HOOKED.load(Relaxed) {
        return 0;
    }
    let frame = crate::frame::current();
    let size = SET.with(|set| {
        let entry = &set[usize::from(compute)];
        let size = take(entry.get(), address, frame);
        if size.is_some() {
            entry.set((0, 0, 0));
        }
        size
    });
    match size {
        Some(size) => {
            if TAKEN.fetch_add(1, Relaxed) == 0 {
                tracing::info!(size, "root views: the first bind with the engine's size (MUD_ROOT_SIZES)");
            }
            size
        }
        None => 0,
    }
}

/// The bytes of a root shader resource view at an address with `left`
/// bytes of its buffer's copy from there on to bring up to date, bound with
/// the engine's `size` (0: none).
pub(crate) fn span(size: u64, left: u64) -> u64 {
    if size == 0 { left } else { size.min(left) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bind_takes_the_size_of_its_own_address_from_this_frame_or_the_last() {
        assert_eq!(take((0x1000, 256, 10), 0x1000, 10), Some(256));
        assert_eq!(take((0x1000, 256, 10), 0x1000, 11), Some(256));
        assert_eq!(take((0x1000, 256, 10), 0x1000, 12), None, "two frames old");
        assert_eq!(take((0x1000, 256, 10), 0x2000, 10), None, "another address");
        assert_eq!(take((0x1000, 0, 10), 0x1000, 10), None, "no size");
        assert_eq!(take((0, 0, 0), 0, 0), None, "nothing stored");
    }

    #[test]
    fn a_view_is_brought_up_to_date_for_its_size_within_its_buffer() {
        assert_eq!(span(0, 4096), 4096);
        assert_eq!(span(256, 4096), 256);
        assert_eq!(span(8192, 4096), 4096);
    }
}
