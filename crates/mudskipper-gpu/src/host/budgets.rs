//! The lists' indirect-work budgets in the card's own memory
//! (`MUD_INDIRECT_CARD_BUDGET`) as 256-byte slots of buffers they share
//! ([`slots`]); kept out of `host.rs` for that file's size.

use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

/// A budget's bytes (the clamp's words, five used).
const SLOT: u64 = 256;
/// A shared buffer's bytes: the least a buffer of its own takes on the card.
const BUFFER: u64 = 64 << 10;

/// `MUD_BUDGET_SLOTS` (on by default since 2026-12-11; `0`: off; `MUD_AB` can
/// pick it, for the lists made from then on): a list's budget in the card's own memory is a 256-byte
/// slot of a 64 KiB buffer lists share, not a buffer of its own. A buffer of
/// its own takes 64 KiB of the card's memory however small: 96 MB for the
/// lists' 256-byte budgets in the run of 2026-12-11 08:00 (play-1796976288,
/// the ledger's "card buffers made at host.rs"). Each list moves the whole
/// buffer from the common state and back to it as before, so lists that
/// share one run one after the other: not with the compute queue beside the
/// drawing queue (`MUD_COMPUTE_QUEUE=2`), where they may run at once.
/// Run VR1 (play-1796978711, release, the user's mode): those buffers 1 MB
/// against 142-155 in VR0 (play-1796978530).
pub(super) fn slots() -> bool {
    if super::cq::stage() >= 2 {
        return false;
    }
    if let Some(on) = crate::ab::pick("MUD_BUDGET_SLOTS") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| slots_of(std::env::var("MUD_BUDGET_SLOTS").ok().as_deref()))
}

/// [`slots`] as set: on unless `0`.
fn slots_of(value: Option<&str>) -> bool {
    value.is_none_or(|v| v.trim() != "0")
}

/// A shared buffer and its free slots.
struct Shared {
    buffer: ID3D12Resource,
    free: Vec<u16>,
}

/// The shared buffers, by number.
struct Pool(Vec<Shared>);
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pool {}

static POOL: Mutex<Pool> = Mutex::new(Pool(Vec::new()));

/// A list's budget in the card's own memory: a buffer and the offset of its
/// words in it; a slot goes back to its buffer once everything running when
/// the list let it go has run (`crate::host::retire`).
pub(super) struct Budget {
    pub(super) buffer: ID3D12Resource,
    pub(super) offset: u64,
    slot: Option<(usize, u16)>,
}

impl Budget {
    /// A buffer of its own.
    pub(super) fn own(buffer: ID3D12Resource) -> Budget {
        Budget { buffer, offset: 0, slot: None }
    }

    /// A slot of a shared buffer; `make` makes a buffer of the bytes given
    /// when every one has all its slots taken.
    pub(super) fn slot(make: impl FnOnce(u64) -> Option<ID3D12Resource>) -> Option<Budget> {
        let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
        let at = match pool.0.iter().position(|s| !s.free.is_empty()) {
            Some(at) => at,
            None => {
                let buffer = make(BUFFER)?;
                pool.0.push(Shared { buffer, free: (0..(BUFFER / SLOT) as u16).rev().collect() });
                pool.0.len() - 1
            }
        };
        let shared = &mut pool.0[at];
        let slot = shared.free.pop()?;
        Some(Budget { buffer: shared.buffer.clone(), offset: u64::from(slot) * SLOT, slot: Some((at, slot)) })
    }
}

impl Drop for Budget {
    fn drop(&mut self) {
        if let Some((at, slot)) = self.slot.take() {
            crate::host::retire(Back(at, slot));
        }
    }
}

/// A slot on its way back ([`Budget`]'s drop).
struct Back(usize, u16);

impl Drop for Back {
    fn drop(&mut self) {
        let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(shared) = pool.0.get_mut(self.0) {
            shared.free.push(self.1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `MUD_BUDGET_SLOTS`: on unless `0`.
    #[test]
    fn budgets_share_buffers_unless_told_not_to() {
        assert!(slots_of(None) && !slots_of(Some("0")) && !slots_of(Some(" 0 ")) && slots_of(Some("1")));
    }
}
