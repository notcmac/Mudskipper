//! sc-gpu-20 (F0040), `CMAC_AMD_TWIN_BARRIER_BATCH` (AMD cards only, off by default): the
//! layer's legacy transitions around a depth texture's twin that stand next to each other, with
//! no command between them, recorded as one `ResourceBarrier` call in place of one call each.
//!
//! Today [read in code: `crate::host` `HostList::twin_copy`, `record_twin_copy`, `twin_out`,
//! `own_use`] every one of those transitions is its own call:
//! - a stencil twin's copy in or out (`twin.through`, not drawn): the twin's `own_use` into
//!   COPY_DEST / COPY_SOURCE, then the through buffer COMMON -> COPY_DEST (adjacent: one call);
//!   the copies into the buffer; the buffer COPY_DEST -> COPY_SOURCE (alone); the copies out of
//!   it; the buffer COPY_SOURCE -> COMMON, then the twin's `own_use` back to UNORDERED_ACCESS
//!   (adjacent: one call). Five calls become three.
//! - a drawn copy out (`CMAC_AMD_TWIN_STENCILREF`): the plane's and the twin's `own_use` into
//!   PIXEL_SHADER_RESOURCE ahead of the pass and both back to UNORDERED_ACCESS behind it. Four
//!   calls become two.
//!
//! The enhanced barriers of the depth texture (`crate::barriers::depth_written`) stay their own
//! calls, and nothing is turned into an enhanced barrier. Each merged call holds transitions of
//! different resources in the order they were made, which D3D12 runs as the separate calls ran.
//!
//! How: the hooks in `crate::host` open a batch on the list ([`open`]) around those spans; while
//! one is open on that list, [`put`] holds a transition and [`put_now`] records what is held with
//! its own in one call; the batch's end records what is still held. With the switch off (unset,
//! or any card but AMD's), and outside a batch, [`put`] and [`put_now`] are the one-barrier
//! `ResourceBarrier` call of before (one extra atomic load), and [`open`] does nothing: the same
//! calls in the same order.
//!
//! Every 5 s with the layer's `barriers ours over` line, while on:
//! `twin barriers: calls N -> M, a frame over F frames (B batches)` and the black box's
//! `twin_barrier_batch` (797). Meta: step 0's `speed.CMAC_AMD_TWIN_BARRIER_BATCH` (the plan's
//! `amd.twin_barrier_batch`).

use crate::amd_speed::{self, Switch};
use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_BARRIER, ID3D12GraphicsCommandList};
use windows::core::Interface;

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_TWIN_BARRIER_BATCH";

/// `twin_barrier_batch`: p0 the window's transitions put through a batch (the calls they were),
/// a frame ×10 (low 32) | the calls made for them, a frame ×10 (high 32); p1 the window's
/// batches with a transition, a frame ×10; p2 the window's frames; p3 0. aux 0.
pub const BB_TWIN_BARRIER_BATCH: u16 = 797;

static BATCH: Switch = Switch::new(SWITCH);

/// Whether the switch is on (asked and an AMD card): one atomic load once the host is made.
#[inline]
pub(crate) fn on() -> bool {
    BATCH.on()
}

/// The transitions of one open batch, and what was put and recorded for it. Generic for the
/// tests (`B` a barrier, `emit` the call).
struct Held<B> {
    list: usize,
    barriers: Vec<B>,
    put: u64,
    calls: u64,
}

impl<B> Held<B> {
    fn new(list: usize) -> Self {
        Self { list, barriers: Vec::new(), put: 0, calls: 0 }
    }

    /// Holds `b`; with `now`, records every held transition (`b` last) in one call.
    fn put(&mut self, b: B, now: bool, emit: &mut dyn FnMut(&[B])) {
        self.put += 1;
        self.barriers.push(b);
        if now {
            self.flush(emit);
        }
    }

    /// Records what is held, in one call; nothing when nothing is held.
    fn flush(&mut self, emit: &mut dyn FnMut(&[B])) {
        if !self.barriers.is_empty() {
            self.calls += 1;
            emit(&self.barriers);
            self.barriers.clear();
        }
    }
}

thread_local! {
    /// This thread's open batch: at most one, on one list.
    static OPEN: RefCell<Option<Held<D3D12_RESOURCE_BARRIER>>> = const { RefCell::new(None) };
}

static PUT: AtomicU64 = AtomicU64::new(0);
static CALLS: AtomicU64 = AtomicU64::new(0);
static BATCHES: AtomicU64 = AtomicU64::new(0);

/// A batch open on a list, until dropped ([`open`]); what it still holds is recorded then.
pub(crate) struct Batch<'a> {
    list: Option<&'a crate::rec::Rec>,
}

/// Opens a batch on `list` when `want` and the switch is on, and no batch is open on this thread;
/// else a batch that does nothing. Records nothing and does not count as a command on `list`.
#[allow(dead_code)] // until the registry applies the hooks (research/speed-plan/exec/hooks/barrier-tally.md)
pub(crate) fn open(list: &crate::rec::Rec, want: bool) -> Batch<'_> {
    if !(want && on()) {
        return Batch { list: None };
    }
    let key = list.raw().as_raw() as usize;
    let opened = OPEN.with(|open| {
        let mut open = open.borrow_mut();
        if open.is_some() {
            return false;
        }
        *open = Some(Held::new(key));
        true
    });
    Batch { list: opened.then_some(list) }
}

impl Drop for Batch<'_> {
    fn drop(&mut self) {
        let Some(list) = self.list else { return };
        let held = OPEN.with(|open| open.borrow_mut().take());
        let Some(mut held) = held else { return };
        // What was put since the last put recorded what the list held back (each put derefs the
        // list), so the plain list records the rest.
        held.flush(&mut |b| record(list.raw(), b));
        if held.put != 0 {
            PUT.fetch_add(held.put, Relaxed);
            CALLS.fetch_add(held.calls, Relaxed);
            BATCHES.fetch_add(1, Relaxed);
        }
    }
}

fn record(list: &ID3D12GraphicsCommandList, barriers: &[D3D12_RESOURCE_BARRIER]) {
    // SAFETY: an open list and live resources (the caller's, as for its own call).
    unsafe { list.ResourceBarrier(barriers) };
}

/// Where a transition goes: held in this thread's open batch, or recorded now (no batch open on
/// `list`, or the switch off). Pure.
const fn held_here(on: bool, open_list: Option<usize>, list: usize) -> bool {
    on && matches!(open_list, Some(l) if l == list)
}

fn put_in(list: &ID3D12GraphicsCommandList, barrier: D3D12_RESOURCE_BARRIER, now: bool) {
    if !on() {
        return record(list, &[barrier]);
    }
    let key = list.as_raw() as usize;
    let mut barrier = Some(barrier);
    OPEN.with(|open| {
        let mut open = open.borrow_mut();
        if let Some(held) = open.as_mut().filter(|h| held_here(true, Some(h.list), key))
            && let Some(b) = barrier.take()
        {
            held.put(b, now, &mut |b| record(list, b));
        }
    });
    if let Some(b) = barrier {
        record(list, &[b]);
    }
}

/// A transition of the layer's own about to be recorded on `list` (`HostList::own_use`, and the
/// through buffer's COPY_SOURCE -> COMMON): held while a batch is open on it, else recorded as
/// one call, as before.
#[allow(dead_code)] // until the registry applies the hooks
pub(crate) fn put(list: &ID3D12GraphicsCommandList, barrier: D3D12_RESOURCE_BARRIER) {
    put_in(list, barrier, false);
}

/// A transition ahead of a command (the through buffer's COMMON -> COPY_DEST, COPY_DEST ->
/// COPY_SOURCE): recorded now, with what a batch open on `list` holds ahead of it in the one call.
#[allow(dead_code)] // until the registry applies the hooks
pub(crate) fn put_now(list: &ID3D12GraphicsCommandList, barrier: D3D12_RESOURCE_BARRIER) {
    put_in(list, barrier, true);
}

fn x10(n: u64, frames: u64) -> u64 {
    let f = frames.max(1);
    (n * 10 + f / 2) / f
}

/// The log line for one window's counts, a frame.
pub(crate) fn line(put: u64, calls: u64, batches: u64, frames: u64) -> String {
    let a = |n: u64| x10(n, frames) as f64 / 10.0;
    format!(
        "twin barriers: calls {:.1} -> {:.1}, a frame over {frames} frames ({:.1} batches; adjacent legacy \
         transitions of a twin's copies and plane pass in one ResourceBarrier; {SWITCH})",
        a(put),
        a(calls),
        a(batches),
    )
}

/// `twin_barrier_batch` (797)'s four words.
pub(crate) fn words(put: u64, calls: u64, batches: u64, frames: u64) -> [u64; 4] {
    use mudskipper_blackbox::payload::pack_u32x2;
    [pack_u32x2(x10(put, frames), x10(calls, frames)), x10(batches, frames), frames, 0]
}

/// The 5 s window (`frames`, not 0): the line and the event, while on.
pub(crate) fn window(frames: u64) {
    if !on() {
        return;
    }
    let (put, calls, batches) = (PUT.swap(0, Relaxed), CALLS.swap(0, Relaxed), BATCHES.swap(0, Relaxed));
    tracing::info!("{}", line(put, calls, batches, frames));
    if mudskipper_blackbox::running() {
        amd_speed::event(BB_TWIN_BARRIER_BATCH, 0, words(put, calls, batches, frames));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One step of the hooked code: a transition through [`put`] or [`put_now`].
    #[derive(Clone, Copy)]
    enum Step {
        Put(&'static str),
        Now(&'static str),
    }
    use Step::{Now, Put};

    /// The calls a span of steps records: with `batched` through an open batch, else as today
    /// (one call a transition, which [`put_in`] does when off or outside a batch).
    fn calls(steps: &[Step], batched: bool) -> Vec<Vec<&'static str>> {
        let mut out: Vec<Vec<&'static str>> = Vec::new();
        let mut emit = |b: &[&'static str]| out.push(b.to_vec());
        if !batched {
            for s in steps {
                let (Put(b) | Now(b)) = *s;
                emit(&[b]);
            }
            return out;
        }
        let mut held = Held::new(1);
        for s in steps {
            match *s {
                Put(b) => held.put(b, false, &mut emit),
                Now(b) => held.put(b, true, &mut emit),
            }
        }
        held.flush(&mut emit);
        assert_eq!(held.put as usize, steps.len());
        assert_eq!(held.calls as usize, out.len());
        out
    }

    /// The hooked twin copy of a stencil twin (in: COPY_DEST; out: COPY_SOURCE).
    const STENCIL_COPY: [Step; 5] = [
        Put("twin -> COPY_DEST"),
        Now("through COMMON -> COPY_DEST"),
        // copies into the buffer
        Now("through COPY_DEST -> COPY_SOURCE"),
        // copies out of the buffer
        Put("through COPY_SOURCE -> COMMON"),
        Put("twin -> UNORDERED_ACCESS"),
    ];

    #[test]
    fn a_stencil_copy_is_three_calls_in_the_same_order() {
        let today = calls(&STENCIL_COPY, false);
        assert_eq!(today.len(), 5);
        let batched = calls(&STENCIL_COPY, true);
        assert_eq!(
            batched,
            [
                vec!["twin -> COPY_DEST", "through COMMON -> COPY_DEST"],
                vec!["through COPY_DEST -> COPY_SOURCE"],
                vec!["through COPY_SOURCE -> COMMON", "twin -> UNORDERED_ACCESS"],
            ]
        );
        // Every transition, in the order of today's calls.
        assert_eq!(batched.concat(), today.concat());
    }

    #[test]
    fn a_drawn_pass_is_two_calls_one_a_side() {
        // Each side is its own batch: the pass is recorded between them.
        let ahead = [Put("plane -> PIXEL_SHADER_RESOURCE"), Put("twin -> PIXEL_SHADER_RESOURCE")];
        let behind = [Put("plane -> UNORDERED_ACCESS"), Put("twin -> UNORDERED_ACCESS")];
        for side in [&ahead, &behind] {
            assert_eq!(calls(side, false).len(), 2);
            let batched = calls(side, true);
            assert_eq!(batched.len(), 1);
            assert_eq!(batched.concat(), calls(side, false).concat());
        }
    }

    #[test]
    fn an_empty_batch_records_nothing() {
        assert!(calls(&[], true).is_empty());
    }

    #[test]
    fn held_only_on_the_open_list_with_the_switch_on() {
        assert!(held_here(true, Some(7), 7));
        assert!(!held_here(true, Some(7), 8));
        assert!(!held_here(true, None, 7));
        assert!(!held_here(false, Some(7), 7));
    }

    /// Off another card (or unset), the switch is off whatever is asked: no batch opens, so every
    /// transition is its own call as before, and nothing is counted.
    #[test]
    fn off_amd_it_is_off_and_holds_nothing() {
        assert!(!amd_speed::on_for(true, false));
        amd_speed::test_card(false, || {
            assert!(!on());
            OPEN.with(|o| assert!(o.borrow().is_none()));
            assert!(!held_here(on(), Some(1), 1));
        });
    }

    #[test]
    fn a_window_line_and_words() {
        assert!(amd_speed::plan_code(BB_TWIN_BARRIER_BATCH));
        assert_eq!(words(250, 150, 50, 100), [25 | 15 << 32, 5, 100, 0]);
        let l = line(250, 150, 50, 100);
        assert!(l.starts_with("twin barriers: calls 2.5 -> 1.5, a frame over 100 frames (0.5 batches;"), "{l}");
    }
}
