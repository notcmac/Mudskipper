//! Diagnostics (`MUD_POOL_READ_FIRST=1`; off): the textures of the title's
//! render-target pool that a draw or dispatch reads through a table after
//! the title took them into use from the undefined layout, and before
//! anything wrote them.
//!
//! The host discards such a texture's subresources there
//! (`crate::poolheap::fresh`): on the card its contents are undefined from
//! then on, as D3D12 has it (on AMD a discard may reset the compression
//! metadata: it reads as a clear colour, black as a rule). The console's
//! card most likely leaves the bytes as they were. A title that reads a
//! texture it took from the undefined layout before writing it again
//! (one updated in turns, a face or a level at a time, and read every frame:
//! a near car's reflection probe, say) reads what it wrote before there, and
//! here what the discard left. Close cars black over all they show, and back
//! (2026-12-11).
//!
//! Taken from the undefined layout ([`fresh`]): textures in the pool's
//! memory (memory only the GPU uses). Written ([`state`]): moved to a state
//! that writes (render target, depth, unordered access, copy or resolve
//! destination). Read ([`read`]): a table's shader view of it, with the
//! program. The first 64 such reads are said, and a count every ten seconds.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::object::This;

/// Whether the reads are looked for (`MUD_POOL_READ_FIRST`).
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_POOL_READ_FIRST"))
}

/// A texture taken from the undefined layout: in which frame, and whether
/// it was written since, and whether a read before that was said.
struct Fresh {
    frame: u64,
    written: bool,
    said: bool,
}

static FRESH: Mutex<Option<HashMap<usize, Fresh>>> = Mutex::new(None);

/// Since the start: textures taken from the undefined layout, reads after
/// that before a write.
static COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// `D3D12_BARRIER_LAYOUT_UNDEFINED`.
const UNDEFINED: u32 = u32::MAX;

/// The title's barrier call `items`: the textures of the pool it takes from
/// the undefined layout are noted, not written yet.
pub(crate) fn fresh(items: &[crate::list::groups::Item]) {
    use crate::list::groups::Item;
    let frame = crate::frame::current();
    for item in items {
        let Item::Texture(t) = item else { continue };
        if t.layout_before != UNDEFINED || t.resource.is_null() || !crate::resource::is_resource(t.resource) {
            continue;
        }
        let Some(at) = crate::resource::address_of(t.resource) else { continue };
        if !crate::watch::gpu_only(at, at + 1) {
            continue;
        }
        COUNTS[0].fetch_add(1, Relaxed);
        let mut fresh = FRESH.lock().unwrap_or_else(|e| e.into_inner());
        let fresh = fresh.get_or_insert_with(Default::default);
        if fresh.len() > 1 << 16 {
            fresh.clear();
        }
        let said = fresh.get(&(t.resource as usize)).is_some_and(|f| f.said);
        fresh.insert(t.resource as usize, Fresh { frame, written: false, said });
    }
}

/// A list moves title texture `resource` to `state` (legacy state bits): a
/// state that writes counts as written.
pub(crate) fn state(resource: This, state: u32) {
    const WRITES: u32 = 0x4 | 0x8 | 0x10 | 0x400 | 0x1000;
    if state & WRITES == 0 || !on() {
        return;
    }
    if let Some(fresh) = FRESH.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
        && let Some(f) = fresh.get_mut(&(resource as usize))
    {
        f.written = true;
    }
}

/// A draw or dispatch reads title texture `resource` through a table's
/// shader view: said if it was taken from the undefined layout and not
/// written since (the first 64, each texture once until taken again).
pub(crate) fn read(resource: This) {
    if !on() {
        return;
    }
    let frames = {
        let mut fresh = FRESH.lock().unwrap_or_else(|e| e.into_inner());
        let Some(f) = fresh.as_mut().and_then(|f| f.get_mut(&(resource as usize))) else { return };
        if f.written {
            return;
        }
        COUNTS[1].fetch_add(1, Relaxed);
        if f.said {
            return;
        }
        f.said = true;
        crate::frame::current().saturating_sub(f.frame)
    };
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Relaxed) < 64 {
        let shape = crate::resource::texture_memory(resource).map(|(at, d)| (format!("{:#x}", at as usize), d.shape()));
        tracing::warn!(
            texture = ?resource,
            shape = ?shape,
            frames_since_taken = frames,
            program = format_args!("{:016x}", crate::descriptor::host::program_now()),
            "a pool texture is read before anything wrote it since the title took it from the undefined layout: here it reads what \
             the discard left, on the console what was there before (MUD_POOL_READ_FIRST)"
        );
    }
    static LINE: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    let was = LINE.load(Relaxed);
    if now.saturating_sub(was) >= 10_000 && LINE.compare_exchange(was, now, Relaxed, Relaxed).is_ok() {
        tracing::info!(
            taken = COUNTS[0].load(Relaxed),
            read_before_written = COUNTS[1].load(Relaxed),
            "pool textures taken from the undefined layout, and reads of them before a write, since the start (MUD_POOL_READ_FIRST)"
        );
    }
}
