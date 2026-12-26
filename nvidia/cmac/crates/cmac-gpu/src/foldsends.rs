//! `CMAC_FOLD_SENDS`: the lists of the layer's own that go to the graphics
//! queue ahead of a graphics-queue title submission (uploads into texture
//! objects, the mip handles' copies, the texture events' uploads, readback
//! objects' bytes up, card copies brought up to date) are held while the
//! submission is prepared and go as its first lists, in the title's
//! ExecuteCommandLists, instead of one call each.
//!
//! From wizardslop (wizard369op/wizardslop, CMACSLOP 0.5.0, GPL-3.0-or-later)
//! ca05808, `crates/cmac-gpu/src/foldsends.rs` and its hooks in `host.rs` and
//! `cardzones.rs`, ported 2026-12-10. Ours on top: a loaded mip handle is told
//! sent ([`mips_sent`]) only once the held list with its upload is on the queue.
//!
//! On unless set to `0` (the old path: one call per list sent ahead).
//! Measured there on 8 Dec in two interleaved rounds (player config, FSR on):
//! ExecuteCommandLists calls a frame 16 to 10.9, the card's time between
//! lists down 0.5-0.65 ms a frame, the median frame down 0.42 and 0.62 ms.
//!
//! Why: each call to a queue costs the card a stretch where it runs
//! nothing, even where the queue had the lists long before
//! (`CMAC_CARD_TIMES` there: ~37 us a call, against ~3 us between two lists
//! of one call), and each graphics submission was one call for its sends and
//! one for its lists.
//!
//! Order. Held lists keep their order among themselves and run ahead of
//! the submission's lists, as they did. What the submission puts on the
//! graphics queue between a held list's making and its send:
//! - waits (the copy queue's fence, `Host::behind_copies`; the compute
//!   queue's, `Host::order`): a held list now stands behind them too, which
//!   is more waiting, never less; every value waited for is signalled by
//!   work already sent;
//! - the signal behind the sends (`Host::sends_signal`, for the compute
//!   submissions after them): owed, and given as the value behind the
//!   group of the submission's lists that holds them;
//! - the card clock's signals (`Host::card_sent`): the submission's own
//!   covers them.
//!
//! Any other work this thread sends the graphics queue while lists are held
//! (tile mappings, fetches of card copies, the layer's own runs) first sends
//! what is held in a call of its own ([`Holder::flush`]), so the queue's
//! order is unchanged for it; an owed signal stays owed, and the value
//! behind the submission's group is behind those lists too.
//!
//! Other threads (ours, 2026-12-10): a title thread's read of a loaded mip
//! handle's level (`crate::mips::level_image`, `Host::read_now`) goes to the
//! graphics queue from its own thread, which holds nothing, so it would run
//! ahead of a held upload of that handle. Such a handle is told sent
//! (`crate::mips::sent`) only once the list is on the queue ([`mips_sent`],
//! [`held_sent`]): until then the reader takes the level from its upload
//! memory, as it did before the drain.

use std::cell::RefCell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::ID3D12CommandList;

fn parse(value: Option<&str>) -> bool {
    value.map(str::trim) != Some("0")
}

/// `CMAC_FOLD_SENDS`, read once.
#[inline]
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = parse(std::env::var("CMAC_FOLD_SENDS").ok().as_deref());
        tracing::info!(
            on,
            "perf: the layer's sends ahead of a submission go in its own call (CMAC_FOLD_SENDS)"
        );
        on
    })
}

/// The lists held on one thread while it prepares a submission.
#[derive(Debug)]
pub(crate) struct Holder<T> {
    open: bool,
    lists: Vec<T>,
    /// How many of `lists`, at their front, are uploads ([`Holder::hold_first`]).
    first: usize,
    /// The signal behind the sends was asked for while lists were held.
    owed: bool,
}

impl<T> Default for Holder<T> {
    fn default() -> Self {
        Self {
            open: false,
            lists: Vec::new(),
            first: 0,
            owed: false,
        }
    }
}

impl<T> Holder<T> {
    /// Opens for a submission. What an earlier one left (nothing, unless
    /// its send was skipped) comes back, to go out first, with whether its
    /// signal was owed.
    pub(crate) fn open(&mut self) -> (Vec<T>, bool) {
        let left = self.close();
        self.open = true;
        left
    }

    pub(crate) fn holding(&self) -> bool {
        self.open
    }

    /// Holds `list` if open; else gives it back, to be sent now.
    pub(crate) fn hold(&mut self, list: T) -> Option<T> {
        if self.open {
            self.lists.push(list);
            None
        } else {
            Some(list)
        }
    }

    /// As [`Holder::hold`], ahead of every list but those held so before it:
    /// the submission's uploads, which any other held list may read whichever
    /// was made first (`Host::uploads_ahead`, 2026-12-22).
    pub(crate) fn hold_first(&mut self, list: T) -> Option<T> {
        if self.open {
            self.lists.insert(self.first, list);
            self.first += 1;
            None
        } else {
            Some(list)
        }
    }

    /// The signal behind the sends: owed if lists are held (true: the
    /// caller does not signal now), else to be signalled now (false).
    pub(crate) fn owe_signal(&mut self) -> bool {
        if self.open && !self.lists.is_empty() {
            self.owed = true;
            true
        } else {
            false
        }
    }

    /// What is held, staying open (an owed signal stays owed): for work
    /// sent to the queue apart from the submission's call.
    pub(crate) fn flush(&mut self) -> Vec<T> {
        self.first = 0;
        std::mem::take(&mut self.lists)
    }

    /// What is held, for the submission's call, and whether the signal is
    /// owed; closed.
    pub(crate) fn close(&mut self) -> (Vec<T>, bool) {
        self.open = false;
        self.first = 0;
        (
            std::mem::take(&mut self.lists),
            std::mem::take(&mut self.owed),
        )
    }
}

thread_local! {
    static HELD: RefCell<Holder<ID3D12CommandList>> = RefCell::new(Holder::default());
    /// Loaded mip handles whose upload is in a held list, to be told sent
    /// once it is on the queue ([`mips_sent`]; ours, 2026-12-10).
    static MIPS_HELD: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
    /// The number of the send of changed ranges to card copies whose list is
    /// held, to be published once it goes to the queue (`crate::host`,
    /// `QUEUE_ORDER`; 2026-12-22).
    static CARD_HELD: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// Opens this thread's holder for a graphics submission ([`Holder::open`]).
pub(crate) fn open() -> (Vec<ID3D12CommandList>, bool) {
    let out = HELD.with(|h| h.borrow_mut().open());
    if !out.0.is_empty() {
        COUNTS[n::FLUSH_LEFT].fetch_add(1, Relaxed);
        COUNTS[n::FLUSHED].fetch_add(out.0.len() as u64, Relaxed);
    }
    out
}

/// Whether this thread holds the layer's sends ahead.
pub(crate) fn holding() -> bool {
    HELD.with(|h| h.borrow().holding())
}

/// [`Holder::hold`] on this thread.
pub(crate) fn hold(list: ID3D12CommandList) -> Option<ID3D12CommandList> {
    let held = HELD.with(|h| h.borrow_mut().hold(list));
    if held.is_none() {
        COUNTS[n::HELD].fetch_add(1, Relaxed);
    }
    held
}

/// [`Holder::hold_first`] on this thread.
pub(crate) fn hold_first(list: ID3D12CommandList) -> Option<ID3D12CommandList> {
    let held = HELD.with(|h| h.borrow_mut().hold_first(list));
    if held.is_none() {
        COUNTS[n::HELD].fetch_add(1, Relaxed);
    }
    held
}

/// [`Holder::owe_signal`] on this thread.
pub(crate) fn owe_signal() -> bool {
    HELD.with(|h| h.borrow_mut().owe_signal())
}

/// [`Holder::flush`] on this thread; `why` counts it (`n::FLUSH_*`) when
/// something was held.
pub(crate) fn flush(why: usize) -> Vec<ID3D12CommandList> {
    let out = HELD.with(|h| h.borrow_mut().flush());
    if !out.is_empty() {
        COUNTS[why].fetch_add(1, Relaxed);
        COUNTS[n::FLUSHED].fetch_add(out.len() as u64, Relaxed);
        // (sc-cpu-01, CMAC_AMD_TILES_FIRST / CMAC_AMD_W0_COUNTERS on AMD: the tile splits counted.)
        crate::amd_speed::pieces_host::tiles_first::flushed(why == n::FLUSH_TILES);
    }
    out
}

/// [`Holder::close`] on this thread, for the submission's call.
pub(crate) fn close() -> (Vec<ID3D12CommandList>, bool) {
    let out = HELD.with(|h| h.borrow_mut().close());
    if !out.0.is_empty() {
        COUNTS[n::SUBMISSIONS].fetch_add(1, Relaxed);
        COUNTS[n::FOLDED].fetch_add(out.0.len() as u64, Relaxed);
    }
    out
}

/// `crate::mips::sent` for loaded handle `handle`, whose upload was just
/// sent ahead: now if this thread holds nothing, else once the held lists
/// are on the queue ([`held_sent`]). Ours, 2026-12-10 (see the module's
/// notes: a reader on another thread must not find the level on the card
/// before its upload runs).
pub(crate) fn mips_sent(handle: u64) {
    if holding() {
        MIPS_HELD.with(|m| m.borrow_mut().push(handle));
    } else {
        crate::mips::sent(handle);
    }
}

/// The list of send `number` of changed ranges to card copies is held
/// (`Host::card_before`, 2026-12-22).
pub(crate) fn card_held(number: u64) {
    CARD_HELD.with(|c| c.set(Some(number)));
}

/// The number of the held send of changed ranges, for whoever puts the held
/// lists on the queue now: published under the order's lock, before them.
pub(crate) fn take_card() -> Option<u64> {
    CARD_HELD.with(std::cell::Cell::take)
}

/// After this thread's held lists went to the queue (a flush or the
/// submission's call): the loaded handles whose uploads they carried are
/// told sent ([`mips_sent`]; ours, 2026-12-10).
pub(crate) fn held_sent() {
    let handles = MIPS_HELD.with(|m| std::mem::take(&mut *m.borrow_mut()));
    for handle in handles {
        crate::mips::sent(handle);
    }
}

/// Counters, written with the periodic lines when the switch is on.
pub(crate) mod n {
    /// Lists held.
    pub(crate) const HELD: usize = 0;
    /// Submissions whose call took held lists, and those lists.
    pub(crate) const SUBMISSIONS: usize = 1;
    pub(crate) const FOLDED: usize = 2;
    /// Held lists sent apart first, and why: tile mappings, a fetch of card
    /// copies, the layer's own run, a holder opened with lists left.
    pub(crate) const FLUSHED: usize = 3;
    pub(crate) const FLUSH_TILES: usize = 4;
    pub(crate) const FLUSH_FETCH: usize = 5;
    pub(crate) const FLUSH_OWN: usize = 6;
    pub(crate) const FLUSH_LEFT: usize = 7;
    pub(crate) const COUNT: usize = 8;
}

static COUNTS: [AtomicU64; n::COUNT] = [const { AtomicU64::new(0) }; n::COUNT];

/// The counts since the last line, with the periodic lines (`crate::host`).
pub(crate) fn report() {
    if !on() {
        return;
    }
    static LAST: std::sync::Mutex<[u64; n::COUNT]> = std::sync::Mutex::new([0; n::COUNT]);
    let now: [u64; n::COUNT] = std::array::from_fn(|i| COUNTS[i].load(Relaxed));
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let d: [u64; n::COUNT] = std::array::from_fn(|i| now[i] - last[i]);
    *last = now;
    tracing::info!(
        "fold sends: lists held {}, of them in their submission's call {} (over {} submissions), sent apart first {} \
         (for tile mappings {}, fetches {}, own runs {}, left {})",
        d[n::HELD],
        d[n::FOLDED],
        d[n::SUBMISSIONS],
        d[n::FLUSHED],
        d[n::FLUSH_TILES],
        d[n::FLUSH_FETCH],
        d[n::FLUSH_OWN],
        d[n::FLUSH_LEFT],
    );
}

/// Its tests, from wizardslop ca05808 (ported 2026-12-10).
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses() {
        assert!(parse(None), "on unless set to 0");
        assert!(parse(Some("")));
        assert!(parse(Some("1")));
        assert!(parse(Some("on")));
        assert!(!parse(Some("0")));
        assert!(!parse(Some(" 0 ")));
    }

    #[test]
    fn closed_holder_gives_lists_back() {
        let mut h = Holder::<u32>::default();
        assert!(!h.holding());
        assert_eq!(h.hold(7), Some(7));
        assert!(!h.owe_signal(), "nothing held: the signal is made now");
        assert_eq!(h.close(), (vec![], false));
    }

    #[test]
    fn held_lists_keep_their_order_and_go_with_the_submission() {
        let mut h = Holder::<u32>::default();
        assert_eq!(h.open(), (vec![], false));
        assert!(h.holding());
        assert!(!h.owe_signal(), "nothing held yet: the signal is made now");
        assert_eq!(h.hold(1), None);
        assert_eq!(h.hold(2), None);
        assert!(h.owe_signal());
        assert_eq!(h.hold(3), None);
        assert_eq!(h.close(), (vec![1, 2, 3], true));
        assert!(!h.holding());
        assert_eq!(h.hold(4), Some(4), "closed: sent at once");
    }

    #[test]
    fn a_flush_sends_what_is_held_and_stays_open() {
        let mut h = Holder::<u32>::default();
        h.open();
        h.hold(1);
        assert!(h.owe_signal());
        assert_eq!(h.flush(), vec![1]);
        assert!(h.holding());
        assert_eq!(h.flush(), Vec::<u32>::new());
        h.hold(2);
        assert_eq!(
            h.close(),
            (vec![2], true),
            "the signal stays owed to the submission's call"
        );
    }

    #[test]
    fn uploads_go_ahead_of_every_other_held_list_in_their_own_order() {
        let mut h = Holder::<u32>::default();
        assert_eq!(h.hold_first(9), Some(9), "closed: the caller keeps it");
        h.open();
        h.hold(10);
        h.hold_first(1);
        h.hold(11);
        h.hold_first(2);
        assert_eq!(h.flush(), vec![1, 2, 10, 11]);
        // After a send of its own the next upload is first again.
        h.hold(12);
        h.hold_first(3);
        assert!(h.owe_signal());
        assert_eq!(h.close(), (vec![3, 12], true));
        h.open();
        h.hold(13);
        h.hold_first(4);
        assert_eq!(h.close(), (vec![4, 13], false));
    }

    #[test]
    fn opening_returns_what_was_left() {
        let mut h = Holder::<u32>::default();
        h.open();
        h.hold(1);
        h.owe_signal();
        assert_eq!(h.open(), (vec![1], true));
        assert!(h.holding());
        assert_eq!(h.close(), (vec![], false));
    }
}
