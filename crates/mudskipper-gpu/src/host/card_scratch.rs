//! Chunks of the card's own memory that the CPU writes directly, for lists'
//! argument clamp tables (`crate::live::CLAMP_TABLES_ON_CARD`,
//! `MUD_CLAMP_TABLES_ON_CARD`; docs/render-cost-plan.md 7.3): a clamp
//! pass's first read is its table's count and job, which it waits for
//! between two full waits, and from here the card reads it without a trip
//! across the bus. Chunks are handed out front to back like the list's
//! upload scratch ([`HostList::scratch`]) and shared between lists through a
//! pool of their own; the CPU never reads them (write-combined memory).

use std::sync::Mutex;

use super::{Chunk, HostList, Spare, host, name};

/// A chunk: some twenty tables of the wide shape.
const CHUNK: u64 = 256 << 10;
/// The most bytes of chunks kept while no list holds them.
const SPARE_MOST: u64 = 32 << 20;

/// Chunks no list holds.
static SPARE: Mutex<Spare<Chunk>> = Mutex::new(Spare::new());

/// A chunk: one kept ([`SPARE`]) or a new one; `None` where the card has no
/// memory the CPU writes directly.
fn take() -> Option<Chunk> {
    if let Some(chunk) = SPARE.lock().unwrap_or_else(|e| e.into_inner()).take(CHUNK) {
        return Some(chunk);
    }
    let (buffer, data) = host()?.gpu_upload_buffer(CHUNK)?;
    name(&buffer, || "list clamp tables (card)".into());
    Some(Chunk { buffer, data: data as usize })
}

/// A list is done with `chunks`: kept for the next list, or freed past
/// [`SPARE_MOST`].
pub(super) fn give_back(chunks: Vec<(Chunk, u64)>) {
    let mut freed = Vec::new();
    {
        let mut spare = SPARE.lock().unwrap_or_else(|e| e.into_inner());
        for (chunk, size) in chunks {
            if let Some(chunk) = spare.give(chunk, size, SPARE_MOST) {
                freed.push(chunk);
            }
        }
    }
    // Freed outside the lock.
    drop(freed);
}

impl HostList {
    /// `len` bytes of the card's own memory that the CPU writes directly,
    /// for an argument clamp table: the GPU address and the CPU pointer,
    /// 256-byte aligned, until the list is reset. `None` where the card has
    /// no such memory or `len` passes a chunk: callers take
    /// [`HostList::scratch`].
    pub(crate) fn card_scratch(&self, len: u64) -> Option<(u64, *mut u8)> {
        let len = len.max(1).next_multiple_of(256);
        if len > CHUNK {
            return None;
        }
        let mut s = self.card_scratch.lock().unwrap_or_else(|e| e.into_inner());
        while s.current < s.chunks.len() && s.used + len > s.chunks[s.current].1 {
            (s.current, s.used) = (s.current + 1, 0);
        }
        if s.current == s.chunks.len() {
            let chunk = take()?;
            s.chunks.push((chunk, CHUNK));
            s.used = 0;
        }
        let at = s.used;
        s.used += len;
        let chunk = &s.chunks[s.current].0;
        // SAFETY: a live buffer.
        Some((unsafe { chunk.buffer.GetGPUVirtualAddress() } + at, (chunk.data + at as usize) as *mut u8))
    }
}
