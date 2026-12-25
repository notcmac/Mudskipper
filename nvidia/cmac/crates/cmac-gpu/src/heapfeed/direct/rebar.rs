//! The title's graphics heap written straight into the card's memory, on by
//! itself: the switches, and the small writes gathered before they go over.
//!
//! From LARP More Better (GPL-3.0-or-later), v0.8.1, `82a3657`,
//! `crates/larp-gpu/src/heapfeed.rs` (`LARP_REBAR_FED_HEAP`,
//! `LARP_HEAPFEED_COALESCE`, `LARP_HEAPFEED_SHARD_INFLIGHT`,
//! `LARP_HEAPFEED_FAST`), built on vodka v0.9.0's writes in place ([`super`]),
//! 2026-12-22.
//!
//! Ours:
//! - A range that a list on the card reads goes up as the queued copy
//!   ([`super::names`]); More Better writes over it.
//! - Small writes wait with their stripe, under its lock, and not with their
//!   thread: which of two writes of the same bytes is the newer one is then the
//!   lock's business, with no table of who owns which page. They are on the
//!   card before the cut of the submission that is to see them returns.

use std::sync::OnceLock;

/// `CMAC_REBAR_FED_HEAP` (on; `0` or another off word: the heap is fed as
/// vodka's `CMAC_HEAP_DIRECT` says, by itself through the copy queue).
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| cmac_core::switch::on_unless_off("CMAC_REBAR_FED_HEAP"))
}

/// `CMAC_HEAPFEED_COALESCE` (on): writes under [`SMALL`] bytes are gathered.
pub(super) fn coalesce() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| on() && cmac_core::switch::on_unless_off("CMAC_HEAPFEED_COALESCE"))
}

/// `CMAC_HEAPFEED_SHARD_INFLIGHT` (on): the writers under way are counted on
/// [`LANES`] cache lines, a thread always on the same one; off, on one line.
fn shard_inflight() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| cmac_core::switch::on_unless_off("CMAC_HEAPFEED_SHARD_INFLIGHT"))
}

/// `CMAC_HEAPFEED_FAST` (on, x86-64): no `SFENCE` as a writer leaves. The
/// subtract that takes it off its count is a locked instruction, which writes
/// the processor's write-combining buffers out by itself (Intel SDM volume 3,
/// "Write Combining"; AMD APM volume 2, "Write-Combining Buffer Flushing").
pub(super) fn fast() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    cfg!(target_arch = "x86_64") && *ON.get_or_init(|| on() && cmac_core::switch::on_unless_off("CMAC_HEAPFEED_FAST"))
}

/// `CMAC_HEAP_SAME` (on): of what is announced, only what the card does not hold
/// goes over ([`crate::same`], ours, 2026-12-25). Read once, said once.
pub(super) fn same() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = on() && cmac_core::switch::on_unless_off("CMAC_HEAP_SAME");
        tracing::info!(
            on,
            join = same_join(),
            "of the title's graphics heap only what the card does not hold goes over (CMAC_HEAP_SAME)"
        );
        on
    })
}

/// `CMAC_HEAP_SAME_JOIN`: unchanged bytes between two runs that are sent rather
/// than have a copy of its own for each, in KiB (0 to 64).
pub(super) fn same_join() -> usize {
    static JOIN: OnceLock<usize> = OnceLock::new();
    *JOIN.get_or_init(|| {
        let asked = std::env::var("CMAC_HEAP_SAME_JOIN").ok().and_then(|v| v.trim().parse::<usize>().ok());
        asked.unwrap_or(4).min(64) << 10
    })
}

/// The switches in force, for the log.
pub(super) fn words() -> String {
    let word = |on: bool| if on { "on" } else { "off" };
    format!(
        "small writes gathered (CMAC_HEAPFEED_COALESCE) {}, writers counted apart (CMAC_HEAPFEED_SHARD_INFLIGHT) {}, no second fence \
         (CMAC_HEAPFEED_FAST) {}",
        word(coalesce()),
        word(shard_inflight()),
        word(fast())
    )
}

/// The counts of writers there are.
pub(super) const LANES: usize = 16;
const _: () = assert!(LANES >= super::super::SHARDS_MADE);

/// The lane of this thread, whose shard is `shard`.
pub(super) fn lane(shard: usize) -> usize {
    use std::cell::Cell;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    thread_local! {
        static LANE: Cell<usize> = const { Cell::new(usize::MAX) };
    }
    if !on() {
        return shard;
    }
    if !shard_inflight() {
        return 0;
    }
    LANE.with(|lane| {
        if lane.get() == usize::MAX {
            lane.set(NEXT.fetch_add(1, Relaxed) % LANES);
        }
        lane.get()
    })
}

/// Writes of fewer bytes than this are gathered.
pub(super) const SMALL: usize = 256;
/// The bytes and the runs a stripe gathers at most.
const BYTES: usize = 4 << 10;
const RUNS: usize = 32;

/// Bytes gathered for `at..at + len` of the heap, at `from` of the buffer.
struct Run {
    at: usize,
    from: usize,
    len: usize,
}

/// The small writes of one stripe not yet in the card's memory, oldest first.
/// All of them were decided in place since the newest cut.
#[derive(Default)]
pub(super) struct Small {
    runs: Vec<Run>,
    /// [`BYTES`] once there was one.
    data: Vec<u8>,
    used: usize,
}

impl Small {
    pub(super) fn any(&self) -> bool {
        !self.runs.is_empty()
    }

    /// Whether one of them holds a byte of `[from, to)`.
    pub(super) fn meets(&self, from: usize, to: usize) -> bool {
        self.runs.iter().any(|run| run.at < to && from < run.at + run.len)
    }

    /// `write` puts the bytes of heap offsets `[from, to)` where it is told,
    /// in the buffer; they count if `taken` says so. Where there is no room,
    /// those gathered so far go to the heap, mapped at `map`, first.
    pub(super) fn keep<R>(
        &mut self,
        (from, to): (usize, usize),
        map: usize,
        write: impl FnOnce(*mut u8) -> R,
        taken: impl FnOnce(&R) -> bool,
    ) -> R {
        let len = to - from;
        debug_assert!(len < SMALL);
        let mut joins = self.runs.last().is_some_and(|run| run.at + run.len == from);
        if self.used + len > BYTES || !joins && self.runs.len() == RUNS {
            self.land(map);
            joins = false;
        }
        self.data.resize(BYTES, 0);
        let put = write(self.data[self.used..self.used + len].as_mut_ptr());
        if taken(&put) {
            match self.runs.last_mut().filter(|_| joins) {
                Some(run) => run.len += len,
                None => self.runs.push(Run { at: from, from: self.used, len }),
            }
            self.used += len;
        }
        put
    }

    /// Into the heap, mapped at `map`, in the order they came. The caller
    /// drains them before it lets the stripe go.
    pub(super) fn land(&mut self, map: usize) {
        for run in self.runs.drain(..) {
            let bytes = &self.data[run.from..run.from + run.len];
            // SAFETY: the run lies in the heap, which is mapped whole for
            // good, and only the stripe's holder writes it.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), (map + run.at) as *mut u8, run.len) };
        }
        self.used = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::{BYTES, RUNS, Small};

    fn keep(small: &mut Small, heap: &mut [u8], at: usize, bytes: &[u8], taken: bool) {
        let write = |to: *mut u8| {
            // SAFETY: room for the bytes, by `Small::keep`.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), to, bytes.len()) };
            taken
        };
        let put = small.keep((at, at + bytes.len()), heap.as_mut_ptr() as usize, write, |&taken| taken);
        assert_eq!(put, taken);
    }

    #[test]
    fn small_writes_land_in_order_and_only_those_taken() {
        let (mut small, mut heap) = (Small::default(), vec![0u8; 1024]);
        keep(&mut small, &mut heap, 0, &[1; 8], true);
        keep(&mut small, &mut heap, 8, &[2; 8], true);
        keep(&mut small, &mut heap, 100, &[3; 8], true);
        keep(&mut small, &mut heap, 4, &[4; 8], true);
        keep(&mut small, &mut heap, 200, &[5; 8], false);
        assert_eq!(small.runs.len(), 3, "the second goes on where the first ends");
        assert!(small.meets(15, 16) && !small.meets(16, 100) && !small.meets(200, 208));
        assert_eq!(heap[0], 0);
        small.land(heap.as_mut_ptr() as usize);
        assert_eq!(heap[..16], [1, 1, 1, 1, 4, 4, 4, 4, 4, 4, 4, 4, 2, 2, 2, 2]);
        assert_eq!((heap[100], heap[107], heap[200]), (3, 3, 0));
        assert!(!small.any());
    }

    #[test]
    fn a_full_stripe_lands_what_it_has() {
        let (mut small, mut heap) = (Small::default(), vec![0u8; 2 * BYTES]);
        for i in 0..=RUNS {
            keep(&mut small, &mut heap, i * 32, &[i as u8 + 1; 8], true);
        }
        assert_eq!(small.runs.len(), 1);
        assert_eq!((heap[0], heap[(RUNS - 1) * 32], heap[RUNS * 32]), (1, RUNS as u8, 0));
        small.land(heap.as_mut_ptr() as usize);
        for i in 0..BYTES / 128 + 1 {
            keep(&mut small, &mut heap, i * 128, &[9; 128], true);
        }
        assert_eq!((small.runs.len(), small.used), (1, 128));
        assert!(heap[..BYTES].iter().all(|&b| b == 9));
    }
}
