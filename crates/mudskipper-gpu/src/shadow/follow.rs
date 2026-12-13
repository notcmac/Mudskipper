//! Windows over the title's texture pool follow its page map
//! (`MUD_WINDOWS_FOLLOW_TITLE`; on by default since 2026-12-13 (the user's
//! fast drive with the memory set: no collapse; the user: make what we have
//! right now default); `0` or `off` turns it off; `MUD_AB` can pick it): the
//! windows' half of `MUD_TEX_FOLLOW_TITLE` (`crate::resource::follow`, whose
//! page map this reads), 2026-12-12.
//!
//! Copies of title memory outside buffers (windows, [`super::LOOSE`]) are
//! also made over the texture pool's windows (window A, the processor's view;
//! with the layer's pager, `MUD_PAGER`, its arena): the title's streamed
//! geometry and what its shaders read there as plain memory. They go only
//! when unused for 30 s (`MUD_WINDOWS_IDLE_S`), and they outlive the pages
//! they copy: the title unmaps (the pager decommits) a range when it lets go
//! of what lay there, and the copy holds bytes nothing will ask for again. In
//! the coordinator's walk of 2026-12-12 the pool's CPU window held 1,724 MB of
//! windows (389) besides 3,461 MB of textures, against 3,224 MB of pages the
//! title had mapped; drive C (play-1797030984) had 4,656 MB of windows.
//!
//! With the switch, every quarter second at most ([`pass`], on the sweep's
//! thread): a window that lies wholly in a page window and that only the
//! table of windows holds (no list not yet reset, no pass, no descriptor
//! slot: [`super::held_by_map_alone`], looked at again under the table's
//! write lock, as the sweep does) goes
//! - unused for 4 frames and [`GONE_IDLE_MS`] when none of its 1 MiB cells
//!   holds a page the title has mapped;
//! - unused for [`PARTLY_IDLE_MS`] when under half of them do: it comes back
//!   at its next ask over what is mapped then (with `MUD_WINDOW_KB=1024` or
//!   less, a window of the cells asked for alone: the shrink).
//!
//! It goes as the sweep's do: out of the table at once, its memory kept for
//! the quarantine first (`MUD_WINDOWS_QUARANTINE_S`, 15 s), so an address
//! taken before it went is never read after its memory is gone. A GPU read
//! that still needs it holds it (a list or a slot), and it stays.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::Shadow;

/// How long a window none of whose cells is mapped stays unused before it
/// goes (besides 4 frames).
const GONE_IDLE_MS: u64 = 250;
/// The same for one with under half of its cells mapped.
const PARTLY_IDLE_MS: u64 = 5_000;

/// Whether the switch is on now: `MUD_AB`'s phase, else
/// `MUD_WINDOWS_FOLLOW_TITLE` as set (on unless `0` or `off`, as
/// `crate::resource::follow::tracking` reads it).
pub(crate) fn on() -> bool {
    use crate::resource::follow::WINDOWS_NAME;
    if let Some(on) = crate::ab::pick(WINDOWS_NAME) {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        // (on by default since 2026-12-13 (the user's fast drive with the memory set: no collapse; the user: make what we have right now default); `0` or `off` turns it off.)
        let on = crate::resource::follow::default_on(std::env::var(WINDOWS_NAME).ok().as_deref());
        if on {
            tracing::info!(
                "windows over the title's texture pool follow its page map: one over pages it unmapped goes once no list and no slot \
                 holds it (MUD_WINDOWS_FOLLOW_TITLE)"
            );
        }
        on
    })
}

/// What [`ruling`] says of a window: its cells in a page window and those
/// with a page mapped; `None` outside the page windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ruling {
    /// None of its cells mapped.
    Gone,
    /// Under half of them.
    Partly,
}

/// The ruling for a window of `cells` cells, `mapped` of them with a page
/// mapped.
fn ruling(cells: u32, mapped: u32) -> Option<Ruling> {
    if cells == 0 {
        None
    } else if mapped == 0 {
        Some(Ruling::Gone)
    } else if mapped * 2 < cells {
        Some(Ruling::Partly)
    } else {
        None
    }
}

/// The ruling for `shadow`, and whether it is unused long enough for it.
fn due(shadow: &Shadow) -> Option<Ruling> {
    let (cells, mapped) = crate::resource::follow::cells_mapped(shadow.start as usize, shadow.len as usize)?;
    let r = ruling(cells, mapped)?;
    let ms = if r == Ruling::Gone { GONE_IDLE_MS } else { PARTLY_IDLE_MS };
    crate::host::long_ago(shadow.used.load(Ordering::Relaxed), ms, 4).then_some(r)
}

/// Since the start: windows let go with none of their cells mapped, their
/// bytes; with under half, their bytes.
static GONE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Every quarter second at most, on the sweep's thread
/// (`super::let_go_idle`): the windows over pages the title unmapped that
/// nothing but the table holds go.
pub(super) fn pass() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    if !on() {
        return;
    }
    let now = crate::host::now_ms();
    let last = LAST.load(Ordering::Relaxed);
    if now < last + 250 || LAST.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    // A look under the shared lock first: in steady state none is due.
    let chosen: Vec<((u64, u64), usize)> = {
        let map = super::LOOSE.read().unwrap_or_else(|e| e.into_inner());
        map.iter()
            .filter(|(key, s)| super::own_key(key, s) && due(s).is_some() && super::held_by_map_alone(&map, key, s))
            .map(|(&key, s)| (key, Arc::as_ptr(s) as usize))
            .collect()
    };
    if chosen.is_empty() {
        return;
    }
    let gone: Vec<(Arc<Shadow>, Ruling)> = {
        // Held from the look to the removal: `super::loose` hands a window
        // out under the same lock.
        let mut map = super::LOOSE.write().unwrap_or_else(|e| e.into_inner());
        let mut gone = Vec::new();
        for (key, at) in chosen {
            let Some(s) = map.get(&key) else { continue };
            if Arc::as_ptr(s) as usize != at || !super::held_by_map_alone(&map, &key, s) {
                continue;
            }
            let Some(r) = due(s) else { continue };
            let keys = if super::window_reuse() { super::keys_of(&map, s) } else { vec![key] };
            let mut removed = None;
            for k in keys {
                if let Some(s) = map.remove(&k) {
                    removed.get_or_insert(s);
                }
            }
            gone.extend(removed.map(|s| (s, r)));
        }
        if !gone.is_empty() {
            super::LOOSE_CHANGED.fetch_add(1, Ordering::SeqCst);
            super::LOOSE_GONE.fetch_add(1, Ordering::SeqCst);
        }
        gone
    };
    for (shadow, r) in gone {
        let i = if r == Ruling::Gone { 0 } else { 2 };
        GONE[i].fetch_add(1, Ordering::Relaxed);
        GONE[i + 1].fetch_add(shadow.len, Ordering::Relaxed);
        super::LET_GO[0].fetch_add(1, Ordering::Relaxed);
        super::LET_GO[1].fetch_add(shadow.len, Ordering::Relaxed);
        super::quarantine(shadow, "over pages the title unmapped (MUD_WINDOWS_FOLLOW_TITLE)");
    }
}

/// Whether a window (its own key) lies over any of `[at, at + len)`
/// (`crate::arena::release`: memory a window copies is not let go).
pub(crate) fn covered(at: usize, len: usize) -> bool {
    let end = at.saturating_add(len) as u64;
    let map = super::LOOSE.read().unwrap_or_else(|e| e.into_inner());
    // (Windows are 4 MiB at most on their grid, longer ones rare: a look
    // back that far, then any that ends past `at`.)
    let from = (at as u64).saturating_sub(64 << 20);
    map.range((from, 0)..(end, 0)).any(|(key, s)| super::own_key(key, s) && s.start + s.len > at as u64)
}

/// For the texture copies' line against the page map
/// (`crate::resource::follow::title_pool_line`): the windows over the page
/// windows now, those of them with no cell and with under half their cells
/// mapped; what went since the start.
pub(crate) fn line() -> String {
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    // [count, bytes] each: over the page windows, no cell mapped, under half.
    let mut now = [[0u64; 2]; 3];
    {
        let map = super::LOOSE.read().unwrap_or_else(|e| e.into_inner());
        for s in map.iter().filter(|(key, s)| super::own_key(key, s)).map(|(_, s)| s) {
            let Some((cells, mapped)) = crate::resource::follow::cells_mapped(s.start as usize, s.len as usize) else { continue };
            let mut add = |i: usize| {
                now[i][0] += 1;
                now[i][1] += s.len;
            };
            add(0);
            match ruling(cells, mapped) {
                Some(Ruling::Gone) => add(1),
                Some(Ruling::Partly) => add(2),
                None => {}
            }
        }
    }
    let g: [u64; 4] = std::array::from_fn(|i| GONE[i].load(Ordering::Relaxed));
    format!(
        "; windows over the page windows (MUD_WINDOWS_FOLLOW_TITLE {}): {} ({:.0} MB) now, {} ({:.0} MB) with no 1 MiB cell mapped, \
         {} ({:.0} MB) with under half; let go since the start with none {} ({:.0} MB), with under half {} ({:.0} MB)",
        if on() { "on" } else { "off" },
        now[0][0],
        mb(now[0][1]),
        now[1][0],
        mb(now[1][1]),
        now[2][0],
        mb(now[2][1]),
        g[0],
        mb(g[1]),
        g[2],
        mb(g[3]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_goes_by_its_mapped_cells() {
        assert_eq!(ruling(4, 0), Some(Ruling::Gone));
        assert_eq!(ruling(4, 1), Some(Ruling::Partly));
        assert_eq!(ruling(4, 2), None, "half mapped stays");
        assert_eq!(ruling(1, 1), None);
        assert_eq!(ruling(0, 0), None);
    }
}
