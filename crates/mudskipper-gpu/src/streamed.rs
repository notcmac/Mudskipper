//! Streamed resources' physical chunks (`MUD_STREAMED_FINAL`): written
//! once by the loader, final from their placement to their release. The
//! mechanism is `crate::finals` (class [`Class::Streamed`]); this module
//! holds what the title's streaming pager says. Ported from larp (cnf-amd
//! 2026.12.05-amd-4.2, `larp-gpu/src/streamed.rs`, GPL-3.0-or-later), with
//! the title's own pager kept: larp's giving up of loaded textures' pages
//! and its pieces (its pager's) are not here.
//!
//! **What the title says.** Every streamed resource is placed by its
//! store's place function on the streaming thread, and every place
//! function ends with `xmem_pager_writeback_ranges_if_unaliased_q(map)`:
//! the walk of the map's physical chunks that writes their cache lines back
//! on the console when the pager's two windows are one. No place function
//! writes a physical chunk, and no code of the title's was found that
//! writes one afterwards (larp's reading and its check). A chunk goes back
//! to the pager through `xmem_stream_free_single_chunk_q(address, size,
//! is_physical)`, or, below 0x801 bytes and for a map with a page count,
//! through `xmem_resource_map_release_q`, which walks the map's chunks. A
//! freed range can be handed out again at once.
//!
//! **What is done with it.** `apps/mudskipper` `hooks.rs` detours the
//! three functions, keeping each as it was, and tells this module of each
//! placed physical chunk ([`placed`]) and each released one
//! ([`released`]), before the release runs. A placed chunk's range is
//! final with a new generation; a placement over a final range replaces it,
//! a release ends it, and so does a write of ours (`crate::finals::written`,
//! also through window A, [`alias`]). The three functions that write a
//! vertex-buffer editor copy in the pager's windows end what is final under
//! the copy before and after they run ([`filling`]): its memory is final
//! only if a placement says so again.
//!
//! **Where the GPU reads a chunk.** The map names a chunk by its address in
//! the pager's CPU window (window A); the title gives the GPU an address
//! `x - A + B` in its GPU window (window B) for `A <= x < A + size`. The
//! ranges are kept at the addresses the GPU is given ([`Windows::bound`]),
//! which host copies are keyed by.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use crate::finals::{Class, Ended};

/// `MUD_STREAMED_FINAL=1`: streamed resources' physical chunks are final
/// from their placement to their release. Off by default.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("MUD_STREAMED_FINAL").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!(
                "streamed chunks final (MUD_STREAMED_FINAL=1): a streamed resource's chunks are copied once from \
                 their placement to their release"
            );
        }
        on
    })
}

/// The pager's windows, as the title's globals hold them at a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Windows {
    /// Window A's base (`xmem_pager_cpu_window_A`).
    pub cpu: usize,
    /// The bytes of each window (`xmem_pager_window_size`).
    pub size: usize,
    /// Window B's base (`xmem_pager_gpu_window_B`).
    pub gpu: usize,
}

impl Windows {
    /// The address the GPU is given for title address `at`: moved from
    /// window A to window B; else itself.
    pub fn bound(&self, at: usize) -> usize {
        if at >= self.cpu && at - self.cpu < self.size { at - self.cpu + self.gpu } else { at }
    }
}

/// The windows last told: our own writes into window A are found in the
/// registry through them ([`alias`]).
static WINDOWS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

fn windows() -> Option<Windows> {
    let w = Windows { cpu: WINDOWS[0].load(Relaxed), size: WINDOWS[1].load(Relaxed), gpu: WINDOWS[2].load(Relaxed) };
    (w.size != 0).then_some(w)
}

fn note_windows(w: Windows) {
    if WINDOWS[1].load(Relaxed) == w.size && WINDOWS[0].load(Relaxed) == w.cpu && WINDOWS[2].load(Relaxed) == w.gpu {
        return;
    }
    WINDOWS[0].store(w.cpu, Relaxed);
    WINDOWS[2].store(w.gpu, Relaxed);
    WINDOWS[1].store(w.size, Relaxed);
    tracing::info!(
        cpu = format_args!("{:#x}", w.cpu),
        gpu = format_args!("{:#x}", w.gpu),
        size = format_args!("{:#x}", w.size),
        "streamed chunks: the pager's windows (a chunk's range is kept at its window-B address, which the GPU is given)"
    );
}

/// The window-B address of title address `at` if it lies in window A (a
/// write of ours there meets a chunk's final range at that address).
pub(crate) fn alias(at: usize) -> Option<usize> {
    let w = windows()?;
    let bound = w.bound(at);
    (bound != at).then_some(bound)
}

/// The title placed a resource whose physical chunks are `chunks`
/// (address in window A as its map names it, bytes): each is final from
/// now on, with a new generation, in place of any final range it overlaps.
pub fn placed(windows: Windows, chunks: &[(usize, usize)]) {
    if !on() {
        return;
    }
    note_windows(windows);
    for &(title, size) in chunks {
        if title == 0 || size == 0 {
            continue;
        }
        let start = windows.bound(title);
        let Some(end) = start.checked_add(size) else { continue };
        crate::finals::make(Class::Streamed, start, end, title, "a placement");
    }
    crate::finals::line();
}

/// Which of the title's releases a [`released`] is.
#[derive(Clone, Copy, Debug)]
pub enum Release {
    /// `xmem_stream_free_single_chunk_q` of a physical chunk.
    Chunk,
    /// A physical chunk of a map `xmem_resource_map_release_q` releases
    /// other than through that function.
    InMap,
}

/// The title gives the physical chunk at `title` (window A), `size` bytes,
/// back to the pager: what is final there stops being so. Called before
/// the title's function runs, so before the range can be handed out again.
pub fn released(windows: Windows, title: usize, size: usize, how: Release) {
    if !on() {
        return;
    }
    note_windows(windows);
    let start = windows.bound(title);
    crate::finals::end(
        start,
        start.saturating_add(size.max(1)),
        match how {
            Release::Chunk => Ended::Released,
            Release::InMap => Ended::ReleasedInMap,
        },
    );
}

/// The title writes (before and after the write) the `len` bytes at
/// `memory` of a vertex-buffer editor copy, in the pager's windows: what is
/// final there stops being so, and the write watch sees the bytes.
pub fn filling(windows: Windows, memory: usize, len: usize) {
    if !on() || memory == 0 || len == 0 {
        return;
    }
    note_windows(windows);
    let start = windows.bound(memory);
    crate::finals::end(start, start.saturating_add(len), Ended::Written);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_a_addresses_move_to_window_b() {
        let w = Windows { cpu: 0x1000_0000, size: 0x100_0000, gpu: 0x8000_0000 };
        assert_eq!(w.bound(0x1000_0000), 0x8000_0000);
        assert_eq!(w.bound(0x10FF_FFFF), 0x80FF_FFFF);
        // Outside window A: as it is.
        assert_eq!(w.bound(0x1100_0000), 0x1100_0000);
        assert_eq!(w.bound(0x0FFF_FFFF), 0x0FFF_FFFF);
        // One window: nothing moves.
        let one = Windows { cpu: 0x1000_0000, size: 0x100_0000, gpu: 0x1000_0000 };
        assert_eq!(one.bound(0x1000_0010), 0x1000_0010);
    }

    #[test]
    fn a_write_through_window_a_ends_the_range_at_window_b() {
        // The registry is global: addresses of this test's own.
        let w = Windows { cpu: 0x7100_0000_0000, size: 0x10_0000, gpu: 0x7100_4000_0000 };
        note_windows(w);
        assert_eq!(alias(w.cpu + 0x10), Some(w.gpu + 0x10));
        assert_eq!(alias(w.gpu + 0x10), None);
        crate::finals::make(Class::Streamed, w.gpu, w.gpu + 0x1000, w.cpu, "a test");
        assert!(crate::finals::touches(w.gpu, w.gpu + 0x1000));
        crate::finals::written(w.cpu + 0x20, 4, false);
        let held = crate::finals::Held::default();
        // Nothing final there now: the copy is told to go as before.
        assert!(crate::finals::refresh(&held, w.gpu, w.gpu + 0x1000, |_, _| {}).is_none_or(|(_, copied)| copied == 0));
        assert!(!held.holds_all(w.gpu, w.gpu + 0x1000));
    }
}
