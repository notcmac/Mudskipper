//! Who holds the structure memory no level holds (part of
//! `MUD_RT_STRUCT_USAGE`, 2026-12-11).
//!
//! Drive C (release 22:09, a traffic drive) ended with 1,652 MB of structure
//! memory, 518 MB of it the levels alive; the usage part said 1,134 MB no
//! level holds, and the memory part placed it: slab leases 700.7 MB against
//! 377.6 MB of rehydrated levels alive in them (about 320 MB of leases of no
//! level), the positions' pool, work buffers 260 MB, heap pieces not given
//! out 110 MB, slabs' unused room 50 MB. Unused levels (named by no top
//! level for 10 s) were 72 MB in all, so evicting them would win little;
//! what matters is who keeps the memory of levels that are gone.
//!
//! A level's memory leaves the store when the title frees it, or when a
//! build, a rehydration or a move (`MUD_RT_SLAB_MOVE`, `MUD_RT_HOST_COMPACT`)
//! puts the level in other memory. Each such memory is noted here (a weak
//! reference: nothing here keeps it), with the time; the line says how much
//! of it is still held, by its age, and how much of that a top level's
//! table holds (the top levels alive and the store's table of bottom
//! levels); the rest are lists not yet recycled, the slab moves waiting and
//! the view heap slots. Beside it: the moves' new ranges, the slabs' unused
//! room, the positions' pool's chunks against what is in use, the heaps'
//! pieces not given out, the title blocks' mapped chunks against the levels
//! in them, and the work buffers held against idle ones.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, Weak};

use super::{MOVES, Mem, Store};
use crate::rt::sparse::{self, Class};

/// A level's memory that left the store, still to be watched.
struct Ended {
    mem: Weak<Mem>,
    at_ms: u64,
    len: u64,
    lease: bool,
}

/// What left the store since the diagnostic began, until let go.
static ENDED: Mutex<Vec<Ended>> = Mutex::new(Vec::new());

/// Noted at most: past it the oldest still held stay, the newest are not
/// noted (said in the line).
const ENDED_MOST: usize = 200_000;

/// Since the last line: memories not noted for [`ENDED_MOST`].
static DROPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// `old`'s memory left the store (not kept by the level now named there).
/// Only with `MUD_RT_STRUCT_USAGE` on.
pub(super) fn ended(old: &Arc<Mem>) {
    if !super::usage_on() {
        return;
    }
    let lease = matches!(&**old, Mem::Lease(_));
    let mut ended = ENDED.lock().unwrap_or_else(|e| e.into_inner());
    if ended.len() >= ENDED_MOST {
        DROPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return;
    }
    ended.push(Ended { mem: Arc::downgrade(old), at_ms: crate::host::now_ms(), len: old.len(), lease });
}

/// The age buckets of the line, in milliseconds: under 1 s, 1-5 s, 5-30 s,
/// 30 s and more.
const AGES: [u64; 3] = [1_000, 5_000, 30_000];

/// The bucket of an age. Pure.
fn bucket(age_ms: u64) -> usize {
    AGES.iter().position(|&a| age_ms < a).unwrap_or(AGES.len())
}

/// Bytes and counts of what is still held of [`ENDED`]: by age bucket
/// (leases and block memory apart), and of the leases the part a top
/// level's table holds (`in_tables`, memories by address).
#[derive(Default, Debug, PartialEq, Eq)]
struct Still {
    leases: [(u64, u64); 4],
    blocks: [(u64, u64); 4],
    leases_in_tables: u64,
}

/// Goes through [`ENDED`]: memories let go of are forgotten, the others
/// counted.
fn still(now_ms: u64, in_tables: &HashSet<usize>) -> Still {
    let mut s = Still::default();
    let mut ended = ENDED.lock().unwrap_or_else(|e| e.into_inner());
    ended.retain(|e| {
        if e.mem.strong_count() == 0 {
            return false;
        }
        let b = bucket(now_ms.saturating_sub(e.at_ms));
        let slot = if e.lease { &mut s.leases[b] } else { &mut s.blocks[b] };
        slot.0 += 1;
        slot.1 += e.len;
        if e.lease && in_tables.contains(&(e.mem.as_ptr() as usize)) {
            s.leases_in_tables += e.len;
        }
        true
    });
    s
}

/// The memories alive in the store (each once), leases and blocks apart, and
/// those a top level's table holds: of the top levels alive and of the
/// store's table.
fn store_side(store: &Store) -> (u64, u64, HashSet<usize>) {
    let mut seen: HashSet<usize> = HashSet::new();
    let (mut leases, mut blocks) = (0u64, 0u64);
    for st in store.map.values() {
        if seen.insert(Arc::as_ptr(&st.mem) as usize) {
            match &*st.mem {
                Mem::Lease(l) => leases += l.len(),
                Mem::Block { len, .. } => blocks += len,
            }
        }
    }
    let mut in_tables: HashSet<usize> = HashSet::new();
    let tables = store
        .map
        .values()
        .filter_map(|st| st.bottoms.clone())
        .chain(store.table.as_ref().map(|(_, _, t)| t.clone()));
    for table in tables {
        for b in &table.held {
            in_tables.insert(Arc::as_ptr(&b.mem) as usize);
        }
    }
    (leases, blocks, in_tables)
}

/// The holders' part of the builds' line ([`super::usage_text`]).
pub(super) fn text(store: &Store, mb: &dyn Fn(u64) -> f64) -> String {
    let (alive_leases, alive_blocks, in_tables) = store_side(store);
    let s = still(crate::host::now_ms(), &in_tables);
    let (moving, moving_bytes) = {
        let moves = MOVES.lock().unwrap_or_else(|e| e.into_inner());
        (moves.len(), moves.iter().map(|m| m.to.len()).sum::<u64>())
    };
    let t = sparse::totals();
    let [_, leased, _, slab_bytes] = t.slabs;
    let [_, pool_used, _] = t.pool;
    let positions_held = t.classes[Class::Positions as usize].held;
    let blocks_held = t.classes[Class::Structures as usize].held;
    let ended_leases: u64 = s.leases.iter().map(|b| b.1).sum();
    let ended_blocks: u64 = s.blocks.iter().map(|b| b.1).sum();
    let ages = |b: &[(u64, u64); 4]| {
        ["<1 s", "1-5 s", "5-30 s", "30 s+"]
            .iter()
            .zip(b)
            .map(|(name, (n, bytes))| format!("{name} {n} ({:.1} MB)", mb(*bytes)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let no_level = leased.saturating_sub(alive_leases);
    let rest = no_level.saturating_sub(ended_leases).saturating_sub(moving_bytes);
    let (work_all, work_idle) = crate::rt::work::pool_bytes();
    let dropped = DROPPED.swap(0, std::sync::atomic::Ordering::Relaxed);
    format!(
        "; who holds it: slab leases {:.1} MB, of levels alive {:.1} MB, of no level {:.1} MB: ended levels still held {:.1} MB \
         by age [{}] ({:.1} MB of them in a top level's table, the rest on lists, slab moves or view heap slots), the moves' \
         new ranges {moving} ({:.1} MB), the rest {:.1} MB; slabs' unused room {:.1} MB; positions' pool chunks {:.1} MB for \
         {:.1} MB in use; heap pieces not given out {:.1} MB; title block chunks {:.1} MB for levels of {:.1} MB, ended levels \
         still held there {:.1} MB by age [{}]; work buffers {:.1} MB, {:.1} MB of them idle{}",
        mb(leased),
        mb(alive_leases),
        mb(no_level),
        mb(ended_leases),
        ages(&s.leases),
        mb(s.leases_in_tables),
        mb(moving_bytes),
        mb(rest),
        mb(slab_bytes.saturating_sub(leased)),
        mb(positions_held),
        mb(pool_used),
        mb(t.heaps.saturating_sub(t.heaps_given)),
        mb(blocks_held),
        mb(alive_blocks),
        mb(ended_blocks),
        ages(&s.blocks),
        mb(work_all),
        mb(work_idle),
        if dropped > 0 { format!(" ({dropped} ended memories not noted: over {ENDED_MOST})") } else { String::new() },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages_fall_in_their_buckets() {
        assert_eq!(bucket(0), 0);
        assert_eq!(bucket(999), 0);
        assert_eq!(bucket(1_000), 1);
        assert_eq!(bucket(4_999), 1);
        assert_eq!(bucket(5_000), 2);
        assert_eq!(bucket(29_999), 2);
        assert_eq!(bucket(30_000), 3);
        assert_eq!(bucket(u64::MAX), 3);
    }
}
