//! The RAM copies of streamed pages let go (`MUD_TEX_RAM_RELEASE`,
//! `mudskipper_hle`'s dstorage `release`, which decides and does it): which
//! pages of the pager's arena have no memory behind them while the title
//! still has them, and the hooks that bring one back.
//!
//! A page let go is decommitted; the title's page map (`super::set`'s bits,
//! what `crate::texture::mapped_bytes` and the texture copies go by) still
//! has it. Whoever touches it (the title, our copies through
//! `crate::safecopy`) faults, and [`fault`] has it filled again, before the
//! access is made again ([`crate::watch`]'s handler asks first); a kernel
//! write into it is filled first ([`ensure_present`], from
//! `crate::watch::writing`). The pager's commit or decommit of the page ends
//! it ([`committed_changed`]).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use super::PAGE;

/// A bit per page of the arena: let go (decommitted, the title has it).
static RELEASED: OnceLock<Box<[AtomicU64]>> = OnceLock::new();
/// Whether a page was ever let go: the hot paths' way out.
static ANY: AtomicBool = AtomicBool::new(false);

/// `mudskipper_hle`'s: fills page `page` again (committed, its bytes back,
/// its bit cleared; true when the access may be made again), and forgets
/// what it knows of `[at, at + len)` (the pager committed or decommitted it).
struct Hooks {
    refill: fn(usize) -> bool,
    forget: fn(usize, usize),
}

static HOOKS: OnceLock<Hooks> = OnceLock::new();

/// Sets the hooks, once (`mudskipper_hle`'s dstorage `release`).
pub fn set_hooks(refill: fn(usize) -> bool, forget: fn(usize, usize)) {
    let _ = HOOKS.set(Hooks { refill, forget });
}

/// The bit of page `page`, if it lies in the arena.
fn bit(page: usize) -> Option<(&'static AtomicU64, u64)> {
    let (base, len) = super::range()?;
    let bits = RELEASED.get_or_init(|| (0..(len / PAGE).div_ceil(64)).map(|_| AtomicU64::new(0)).collect());
    let i = page.checked_sub(base).filter(|&o| o < len)? / PAGE;
    Some((bits.get(i / 64)?, 1 << (i % 64)))
}

/// Marks page `page` (its first byte) let go or back; false outside the
/// arena.
pub fn mark(page: usize, released: bool) -> bool {
    let Some((word, bit)) = bit(page) else { return false };
    if released {
        ANY.store(true, Relaxed);
        word.fetch_or(bit, Relaxed);
    } else {
        word.fetch_and(!bit, Relaxed);
    }
    true
}

/// Whether page `page` is let go.
pub fn released(page: usize) -> bool {
    ANY.load(Relaxed) && bit(page).is_some_and(|(word, bit)| word.load(Relaxed) & bit != 0)
}

/// An access violation at `at`: if its page is let go, it is filled again
/// and the access may be made again (true). One load while none ever was.
pub(crate) fn fault(at: usize) -> bool {
    if !ANY.load(Relaxed) {
        return false;
    }
    let page = at - at % PAGE;
    released(page) && HOOKS.get().is_some_and(|h| (h.refill)(page))
}

/// Pages of `[at, at + len)` let go are filled first, and one being filled
/// is waited for: before a kernel write (which fails where we would fault),
/// and before every access of ours (`crate::safecopy`, DirectStorage's
/// writes), so that none meets a page half filled. One load while no page
/// was ever let go.
pub fn ensure_present(at: usize, len: usize) {
    if !ANY.load(Relaxed) || len == 0 {
        return;
    }
    let Some(h) = HOOKS.get() else { return };
    let mut page = at - at % PAGE;
    while page < at.saturating_add(len) {
        if released(page) {
            (h.refill)(page);
        }
        page += PAGE;
    }
}

/// The pager committed or decommitted `[at, at + len)` (`super::set`): no
/// page of it is let go any more, and what was known of it goes.
pub(crate) fn committed_changed(at: usize, len: usize) {
    if !ANY.load(Relaxed) {
        return;
    }
    let mut page = at - at % PAGE;
    while page < at.saturating_add(len) {
        mark(page, false);
        page += PAGE;
    }
    if let Some(h) = HOOKS.get() {
        (h.forget)(at, len);
    }
}

/// Whether every 64 KiB block of `[at, at + len)` is guarded (read-only for
/// `crate::watch`, a title write faults and is noted).
pub fn guarded(at: usize, len: usize) -> bool {
    crate::watch::protected(at, len)
}

/// Runs `f` with the guards' lock held alone (`crate::watch`): no block is
/// guarded or opened meanwhile, a write fault on a guarded block waits.
pub fn with_guards_held<R>(f: impl FnOnce() -> R) -> R {
    crate::watch::with_guards_held(f)
}

/// Whether a window of title memory outside buffers (`crate::shadow`) lies
/// over any of `[at, at + len)`.
pub fn windowed(at: usize, len: usize) -> bool {
    crate::shadow::follow::covered(at, len)
}
