//! The vehicles' two-layer GPU buffer pool ("standard_vehicle_2lyr_compute"): its list walks capped
//! (`CMAC_VEH_FREELIST_GUARD`, on unless `0`), build 1.0.2.1 only.
//!
//! The fault, as LARP More Better saw it (its runs play-20261205-154606 and play-20261206-183355
//! froze for good): a title job thread walked the pool's free list in `sub_142626830` (first fit) at
//! full CPU for 22 s with the same registers, holding the title lock at title+0x76B8E70, until the
//! title's 30 s watchdog ended the process. The walk's only ways out are "found" and the sentinel, so
//! the free list held a loop that missed the sentinel. Its twin `sub_142626930` (last fit, backward)
//! and the backward walk of the address list in the free path `sub_140AD5100` have the same shape.
//!
//! - `CMAC_VEH_FREELIST_GUARD` (on by default; `0` turns it off): the three functions are detoured.
//!   Before the title's own walk, the same walk is made here, at most once over each node (the pool's
//!   node count, `dword_14908F01C`). If it ends as the title's would, the title's function runs as it
//!   was. If it comes back to a node, or would read a node past the table, the title's function is
//!   not run: the allocs return 0, the title's own "no room" (their callers `sub_140BC0530` /
//!   `sub_140BC0670` try once more and leave the vehicle's record without that buffer, `+12` / `+14`
//!   zero, which `sub_140BC0750` and `sub_14082C970` take as "nothing to draw with"), and the free
//!   returns without freeing (its callers ignore its result; the block stays taken). A warning says
//!   so with the loop's nodes, the first time and then at 2, 4, 8, ... times; the node table and the
//!   pool's globals go to `stalls.log` in `CMAC_DATA_DIR`, once a run. The same holds for the links
//!   the title uses at the node its walk stopped on (the block an alloc found, the next block of a
//!   free that merges both neighbours): each must name a node of the table. And for the free's search
//!   for an unused free-block node: if it would find none and stop on the head (an `int3` at
//!   title+0xAD52AB) or past the table, the free is not run. The guard also says when an alloc is
//!   asked for an owner node that is still linked (see below): the first 20 times a run with the
//!   thread, the owner's record (`+12`/`+14` sizes, `+24` reference count, `+36` handle count) and the
//!   title's frames on the stack, then their count at powers of two; a dump of its own the first time.
//! - `CMAC_VEH_REALLOC_FREE` (implies the guard; unset, it follows the guard, so on by default): an
//!   alloc for an owner node that is still linked frees it first (through the guarded free), and
//!   returns "no room" if that free is refused.
//!
//! Why the second switch: `sub_140BC0380` grows a record's block in three steps, each under the lock
//! on its own: an unlocked size check, the free (`sub_140BC04D0`, which does nothing when the record's
//! size word is already 0), then the alloc (`sub_140BC0530`, which zeroes that word and links the
//! owner node in again without asking whether it is still linked). Two job threads on the same record
//! can run them as A free, B free (nothing), A alloc, B alloc: the owner node is then linked twice in
//! the address list. A model of the title's alloc and free (this module's tests) never corrupts the
//! lists without such a double alloc, and with them it reaches free-list loops and endless free
//! walks; with the free-first rule it stays sound.
//!
//! What closes that race itself is not here: `hooks::range_allocator` (issue #395, 2026-12-06) runs
//! `sub_140BC0380` whole under the pool's lock, as More Better's own `range_allocator` does, so the
//! model's grows never interleave (`grows_under_the_lock_keep_the_lists_sound` below). The guard is
//! the check that it worked and the backstop for any other path; `vehlock.rs` (`CMAC_VEH_LOCK`) makes
//! the three detours run one at a time. With the race closed, a "still linked" line or a refused walk
//! in a log is news: it names a path nobody has found yet.
//!
//! Every writer of the lists holds the title lock (title+0x76B8E70) and so do the callers of all
//! three functions, so the walk made here reads the lists as the title's own will.
//!
//! Before anything is written, the first bytes of all three functions are compared with the ones the
//! detours were written for, and the pool's globals must lie inside the image. One place that differs
//! leaves all three as they were and says which (`Outcome::Differs`): the title's code is untouched
//! then, and so it is with both switches off, where nothing is even read.
//!
//! Credits. Ported from LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit 82a3657,
//! GPL-3.0-or-later), `apps/larp/src/vehfree.rs` with its tests, and its addresses
//! (`crates/larp-game/src/hooks.rs` `VehFreeList`); its defaults (both on) are kept. CMAC's own here:
//! the comparison of all three places before the first write (there each detour compared its own, so
//! one or two could go in alone), the table kept in this file, the log lines as values the tests
//! read, and the tests on a stand-in image. Ported 2026-12-22.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use cmac_game::hooks::Function;

/// The build the table is for: retail 1.0.2.1.
const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// The vehicles' GPU buffer pool in one build: its two allocs and its free, and where its globals
/// are (offsets in the image).
#[derive(Debug, Clone, Copy)]
struct VehFreeList {
    /// `sub_142626830(owner, size) -> found`.
    first_fit: Function,
    /// `sub_142626930(owner, size) -> found`.
    last_fit: Function,
    /// `sub_140AD5100(owner)`.
    free: Function,
    /// The node count (u32), the node table's pointer, and three node indices (u16 each).
    count: usize,
    table: usize,
    first_free: usize,
    head: usize,
    sentinel: usize,
    /// The globals as one block, for the dump.
    header: usize,
    header_len: usize,
    /// The records' pointer and their count (u32).
    records: usize,
    record_count: usize,
}

/// Build 1.0.2.1 (More Better's `VehFreeList` for the same image, `larp-game` `hooks.rs:2362`).
const SITES: VehFreeList = VehFreeList {
    // push rsi; sub rsp, 20h.
    first_fit: Function { rva: 0x262_6830, entry: &[0x56, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] },
    last_fit: Function { rva: 0x262_6930, entry: &[0x56, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] },
    // push r15; push r14; push r13.
    free: Function { rva: 0xAD_5100, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
    count: 0x908_F01C,
    table: 0x908_F020,
    first_free: 0x908_F02E,
    head: 0x908_F030,
    sentinel: 0x908_F032,
    header: 0x908_F018,
    header_len: 0x30,
    records: 0x908_EFF0,
    record_count: 0x908_F040,
};

/// The three functions by name, in the order they are placed: the free first (the allocs call it).
fn sites(v: &VehFreeList) -> [(&'static str, Function); 3] {
    [
        ("free sub_140AD5100", v.free),
        ("first fit sub_142626830", v.first_fit),
        ("last fit sub_142626930", v.last_fit),
    ]
}

/// Bytes of one node.
const NODE: usize = 20;
/// A link that names no node.
const NONE: u16 = 0xFFFF;
/// Nodes the log line names, at most.
const NAMED: usize = 16;

/// One node of the table: `{u16 addr_next, u16 addr_prev, u16 free_next,
/// u16 free_prev, u32 offset, u32 size, u16, u16}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Node {
    addr_next: u16,
    addr_prev: u16,
    free_next: u16,
    free_prev: u16,
    offset: u32,
    size: u32,
    tail: u32,
}

impl Node {
    fn read(bytes: &[u8]) -> Self {
        let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
        let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        Self {
            addr_next: u16_at(0),
            addr_prev: u16_at(2),
            free_next: u16_at(4),
            free_prev: u16_at(6),
            offset: u32_at(8),
            size: u32_at(12),
            tail: u32_at(16),
        }
    }

    /// Not in either list: what `sub_140AD5100` returns early on (size 0,
    /// every link none), and what an unused node is.
    fn unlinked(&self) -> bool {
        self.size == 0 && [self.addr_next, self.addr_prev, self.free_next, self.free_prev] == [NONE; 4]
    }

    fn text(&self, index: u16) -> String {
        format!(
            "{index}: offset={} size={} addr={}<>{} free={}<>{}",
            self.offset,
            self.size,
            link(self.addr_prev),
            link(self.addr_next),
            link(self.free_prev),
            link(self.free_next)
        )
    }
}

fn link(at: u16) -> String {
    if at == NONE { "-".to_owned() } else { at.to_string() }
}

/// The pool as the title's globals give it, read under its lock.
#[derive(Debug, Clone, Copy)]
struct Pool<'a> {
    nodes: &'a [u8],
    first_free: u16,
    head: u16,
    sentinel: u16,
}

impl Pool<'_> {
    fn count(&self) -> usize {
        self.nodes.len() / NODE
    }

    fn node(&self, at: u16) -> Option<Node> {
        let at = usize::from(at);
        (at < self.count()).then(|| Node::read(&self.nodes[at * NODE..(at + 1) * NODE]))
    }

    /// A free-block node (`sub_140AD52D0`). `hooks::range_allocator` makes that function's head
    /// check a "from the head up" (`je` to `jbe` at title+0xAD52E2); for a node of the table that is
    /// the same answer as this one, the head and the sentinel being the table's last two.
    fn is_free(&self, at: u16) -> bool {
        at >= self.first_free && at != self.head && at != self.sentinel
    }
}

/// What a walk does at a node.
enum Step {
    /// The title's walk ends here.
    Stop,
    /// It goes on to this node.
    Next(u16),
}

/// How a walk the title is about to make would go.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Walk {
    /// It ends (or is not made).
    Ends,
    /// It comes back to a node: `path` from its start, the loop from
    /// `path[from]` on.
    Loops { path: Vec<u16>, from: usize },
    /// It would read node `index` (past the table, or not one a walk may
    /// end on) after `after` (`None`: the first read). Also a link the
    /// title uses at the node its walk stopped on (`after`) that names no
    /// node of the table.
    Off { index: u16, after: Option<u16> },
    /// The free's search for an unused free-block node finds none and stops
    /// on node `at`: the head (the title's `int3` at title+0xAD52AB), the
    /// sentinel, or past the table.
    NoSpare { at: u16 },
}

/// The walk from `start`, as `step` goes at each node, made at most once
/// over each node (no allocation unless it does not end): `Ok` with the
/// node it stops on.
fn walk(pool: &Pool, start: u16, step: impl Fn(&Node) -> Step) -> Result<(u16, Node), Walk> {
    let mut at = start;
    let mut prev = None;
    for _ in 0..=pool.count() {
        let Some(node) = pool.node(at) else {
            return Err(Walk::Off { index: at, after: prev });
        };
        match step(&node) {
            Step::Stop => return Ok((at, node)),
            Step::Next(next) => {
                prev = Some(at);
                at = next;
            }
        }
    }
    // More steps than nodes: it came back to one. Again, keeping the path.
    let mut seen = vec![usize::MAX; pool.count()];
    let mut path = Vec::new();
    let mut at = start;
    loop {
        let i = usize::from(at);
        if seen[i] != usize::MAX {
            return Err(Walk::Loops { from: seen[i], path });
        }
        seen[i] = path.len();
        path.push(at);
        match pool.node(at).map(|n| step(&n)) {
            Some(Step::Next(next)) if usize::from(next) < pool.count() => at = next,
            // Not reached: the first walk did not end.
            _ => return Err(Walk::Ends),
        }
    }
}

/// The links the title uses at node `at`, where its walk stopped, each
/// one a node of the table, or the first that is not. The title loads
/// them sign-extended and indexes with their low 32 bits, so 0xFFFF lands
/// about 80 GB past the table.
fn links_in(pool: &Pool, at: u16, links: &[u16]) -> Walk {
    match links.iter().find(|&&l| pool.node(l).is_none()) {
        Some(&index) => Walk::Off { index, after: Some(at) },
        None => Walk::Ends,
    }
}

/// `sub_142626830(owner, size)`'s walk: from the head's `free_next`, the
/// first block of `size` or more, or the sentinel. The loop compares the
/// sign-extended link with the zero-extended sentinel; the first test is
/// of 16 bits. On the block found the title links the owner in before it
/// (the block's `addr_prev`, 0x1426268A5) and, on an exact fit, takes the
/// block out of both lists (its `addr_next`, 0x1426268BF, and its free
/// links in `sub_1426268F0`).
fn first_fit(pool: &Pool, size: u32) -> Walk {
    let Some(head) = pool.node(pool.head) else {
        return Walk::Off { index: pool.head, after: None };
    };
    if head.free_next == pool.sentinel {
        return Walk::Ends;
    }
    let sentinel = u32::from(pool.sentinel);
    let found = walk(pool, head.free_next, |n| {
        if n.size >= size || n.free_next as i16 as i32 as u32 == sentinel {
            Step::Stop
        } else {
            Step::Next(n.free_next)
        }
    });
    match found {
        Ok((at, n)) if n.size == size => links_in(pool, at, &[n.addr_prev, n.addr_next, n.free_prev, n.free_next]),
        Ok((at, n)) if n.size > size => links_in(pool, at, &[n.addr_prev]),
        Ok(_) => Walk::Ends,
        Err(w) => w,
    }
}

/// `sub_142626930(owner, size)`'s walk: from the sentinel's `free_prev`
/// back to the head, the last block of `size` or more. On the block found
/// the title links the owner in after it (the block's `addr_next`,
/// 0x1426269A3) and, on an exact fit, takes the block out of both lists
/// (its `addr_prev`, 0x1426269B9, and its free links in `sub_1426268F0`).
fn last_fit(pool: &Pool, size: u32) -> Walk {
    let Some(sentinel) = pool.node(pool.sentinel) else {
        return Walk::Off { index: pool.sentinel, after: None };
    };
    if sentinel.free_prev == pool.head {
        return Walk::Ends;
    }
    let head = u32::from(pool.head);
    let found = walk(pool, sentinel.free_prev, |n| {
        if n.size >= size || n.free_prev as i16 as i32 as u32 == head {
            Step::Stop
        } else {
            Step::Next(n.free_prev)
        }
    });
    match found {
        Ok((at, n)) if n.size == size => links_in(pool, at, &[n.addr_next, n.addr_prev, n.free_prev, n.free_next]),
        Ok((at, n)) if n.size > size => links_in(pool, at, &[n.addr_next]),
        Ok(_) => Walk::Ends,
        Err(w) => w,
    }
}

/// The free-block node `sub_140AD5100` takes for the block it frees when
/// neither neighbour is free: the first of size 0 from the first
/// free-block node on (0x140AD51B0; the search does not skip the head or
/// the sentinel), else where the search ends.
fn spare(pool: &Pool) -> u16 {
    let first = usize::from(pool.first_free);
    (first..pool.count())
        .find(|&i| pool.node(i as u16).is_some_and(|n| n.size == 0))
        .unwrap_or(pool.count().max(first)) as u16
}

/// `sub_140AD5100(owner)`'s walk: none if the node is not linked or an
/// address neighbour is a free block (it merges instead; with both free,
/// the second merge, `sub_140AD52F0` at 0x140AD532D, takes the next
/// block's `addr_next` and `free_next`); else an unused free-block node
/// for the block ([`spare`]), then a walk from its `addr_prev` back past
/// owner nodes to the free block or the head the new block is linked in
/// after. The walk in the title reads the lists after the new block took
/// the owner's place; it goes the same way except that it stops at the
/// new block where this one would go on through the owner, so this one
/// ending means the title's does.
fn free_walk(pool: &Pool, owner: u16) -> Walk {
    let Some(node) = pool.node(owner) else {
        return Walk::Off { index: owner, after: None };
    };
    if node.unlinked() {
        return Walk::Ends;
    }
    for neighbour in [node.addr_prev, node.addr_next] {
        if pool.node(neighbour).is_none() {
            return Walk::Off { index: neighbour, after: Some(owner) };
        }
    }
    match (pool.is_free(node.addr_prev), pool.is_free(node.addr_next)) {
        (true, true) => {
            let next = pool.node(node.addr_next).expect("looked at above");
            return links_in(pool, node.addr_next, &[next.addr_next, next.free_next]);
        }
        (true, false) | (false, true) => return Walk::Ends,
        (false, false) => {}
    }
    let at = spare(pool);
    if pool.node(at).is_none() || at == pool.head || at == pool.sentinel {
        return Walk::NoSpare { at };
    }
    // The node the walk ends on, and the one before it.
    let mut end = (node.addr_prev, owner);
    if node.addr_prev < pool.first_free {
        let first_free = pool.first_free;
        let found = walk(pool, node.addr_prev, |n| {
            if n.addr_prev >= first_free { Step::Stop } else { Step::Next(n.addr_prev) }
        });
        match found {
            Ok((at, n)) => end = (n.addr_prev, at),
            Err(w) => return w,
        }
    }
    // It ends on a free block or the head, whose free_next is a node.
    let (at, after) = end;
    match pool.node(at) {
        Some(n) if at != pool.sentinel && pool.node(n.free_next).is_some() => Walk::Ends,
        _ => Walk::Off { index: at, after: Some(after) },
    }
}

/// Nodes two or more others name as their next in a list: `(node, by)`,
/// at most [`NAMED`]. In a sound pool there are none.
fn named_twice(pool: &Pool, next: impl Fn(&Node) -> u16) -> Vec<(u16, Vec<u16>)> {
    let mut by: Vec<Vec<u16>> = vec![Vec::new(); pool.count()];
    for i in 0..pool.count() {
        let n = pool.node(i as u16).unwrap();
        let to = next(&n);
        if !n.unlinked() && usize::from(to) < pool.count() {
            by[usize::from(to)].push(i as u16);
        }
    }
    by.into_iter()
        .enumerate()
        .filter(|(_, by)| by.len() > 1)
        .map(|(i, by)| (i as u16, by))
        .take(NAMED)
        .collect()
}

/// The log line's account of a walk that does not end.
fn describe(pool: &Pool, found: &Walk) -> String {
    match found {
        Walk::Ends => "it ends".to_owned(),
        Walk::Loops { path, from } => {
            let cycle = &path[*from..];
            let named: Vec<String> = cycle.iter().take(NAMED).map(|&i| pool.node(i).unwrap().text(i)).collect();
            format!(
                "it comes back to node {} after {} steps: a loop of {} nodes{} [{}]",
                cycle[0],
                path.len(),
                cycle.len(),
                if cycle.len() > NAMED { format!(", the first {NAMED}") } else { String::new() },
                named.join("; ")
            )
        }
        Walk::Off { index, after } => match after {
            Some(a) => format!(
                "it would read node {} (of {}) after node {}",
                link(*index),
                pool.count(),
                pool.node(*a).map_or_else(|| a.to_string(), |n| n.text(*a))
            ),
            None => format!("it would start at node {} (of {})", link(*index), pool.count()),
        },
        Walk::NoSpare { at } => format!(
            "no unused free-block node for the freed block: the title's search for one stops on node {} (of {}), {}",
            link(*at),
            pool.count(),
            if *at == pool.head {
                "the head, where the title stops on an int3 (title+0xAD52AB)"
            } else if *at == pool.sentinel {
                "the sentinel"
            } else {
                "past the table"
            }
        ),
    }
}

/// The node table and the pool's globals, as text for `stalls.log`.
/// Unused nodes are counted, not listed.
fn dump_text(why: &str, header_rva: usize, header: &[u8], pool: &Pool) -> String {
    let mut text = format!(
        "veh pool dump (CMAC_VEH_FREELIST_GUARD): {why}\n  globals at title+{header_rva:#x}: {}\n  \
         nodes={} first_free={} head={} sentinel={}\n",
        header.iter().map(|b| format!("{b:02x}")).collect::<String>(),
        pool.count(),
        pool.first_free,
        pool.head,
        pool.sentinel
    );
    for (what, list) in [("addr_next", named_twice(pool, |n| n.addr_next)), ("free_next", named_twice(pool, |n| n.free_next))] {
        for (node, by) in list {
            let _ = writeln!(text, "  node {node} is the {what} of {by:?}");
        }
    }
    let _ = writeln!(text, "  node addr_next addr_prev free_next free_prev offset size tail");
    let mut unused = 0;
    for i in 0..pool.count() {
        let n = pool.node(i as u16).unwrap();
        if n.unlinked() && n.offset == 0 && n.tail == 0 {
            unused += 1;
            continue;
        }
        let _ = writeln!(
            text,
            "  {i} {} {} {} {} {} {} {:#x}",
            link(n.addr_next),
            link(n.addr_prev),
            link(n.free_next),
            link(n.free_prev),
            n.offset,
            n.size,
            n.tail
        );
    }
    let _ = writeln!(text, "  ({unused} unused nodes not listed: size 0, every link none, offset 0)");
    text
}

/// Whether a switch is on: `1`, `on`, `true` or `yes` is on; `0`, `off`,
/// `false`, `no` or an empty value is off; unset or anything else is
/// `default`.
pub(crate) fn on(value: Option<&str>, default: bool) -> bool {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "on" | "true" | "yes") => true,
        Some("" | "0" | "off" | "false" | "no") => false,
        _ => default,
    }
}

/// The two switches' values (`CMAC_VEH_FREELIST_GUARD`,
/// `CMAC_VEH_REALLOC_FREE`) as `(guard, realloc_free)`: the guard is on by
/// default, and the free-first rule follows the guard unless it is set.
fn switches(guard: Option<&str>, realloc_free: Option<&str>) -> (bool, bool) {
    let guard = on(guard, true);
    (guard, on(realloc_free, guard))
}

/// Whether to say a count's line: the first, then at powers of two.
fn say(count: u64) -> bool {
    count.is_power_of_two()
}

/// "Still linked" lines said in full a run; after them, their count at
/// powers of two.
const LINKED_FULL: u64 = 20;
/// Title frames a "still linked" line names, at most.
const CHAIN: usize = 8;

/// What to say for the `count`th "still linked" alloc of a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    /// The line with the probe's detail.
    Full,
    /// Only the count.
    Count,
    /// Nothing.
    Quiet,
}

fn linked_line(count: u64) -> Line {
    if (1..=LINKED_FULL).contains(&count) {
        Line::Full
    } else if say(count) {
        Line::Count
    } else {
        Line::Quiet
    }
}

/// The record that owns node `owner`, of `records` (record `i` owns nodes
/// `i` and `i + records`): its index and whether the node is its second
/// buffer's.
fn record_of(owner: u16, records: u32) -> Option<(u32, bool)> {
    let owner = u32::from(owner);
    if owner < records {
        Some((owner, false))
    } else if owner < records.saturating_mul(2) {
        Some((owner - records, true))
    } else {
        None
    }
}

/// Bytes of one record.
const RECORD: usize = 48;

/// The fields of a record (`qword_14908EFF0`, 48 bytes each) the "still
/// linked" line gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Record {
    /// +0, +2: its two owner nodes.
    nodes: [u16; 2],
    /// +12, +14: its two buffers' sizes (`sub_140BC0530` zeroes the first
    /// before its alloc, `sub_140BC0670` the second).
    sizes: [u16; 2],
    /// +24: the reference count (u8).
    refs: u8,
    /// +36: entity handles in its list.
    handles: u32,
}

impl Record {
    fn read(b: &[u8; RECORD]) -> Self {
        let u16_at = |at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
        Self {
            nodes: [u16_at(0), u16_at(2)],
            sizes: [u16_at(12), u16_at(14)],
            refs: b[24],
            handles: u32::from_le_bytes(b[36..40].try_into().unwrap()),
        }
    }

    fn text(&self, index: u32, second: bool) -> String {
        format!(
            "record {index} ({} buffer): nodes {}/{} sizes {}/{} refs {} handles {}",
            if second { "second" } else { "first" },
            self.nodes[0],
            self.nodes[1],
            self.sizes[0],
            self.sizes[1],
            self.refs,
            self.handles
        )
    }
}

/// The calling thread, and the title's frames above us.
#[cfg(windows)]
mod host {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
        fn RtlCaptureStackBackTrace(skip: u32, count: u32, frames: *mut *mut c_void, hash: *mut u32) -> u16;
    }

    pub(super) fn thread() -> u32 {
        // SAFETY: no arguments.
        unsafe { GetCurrentThreadId() }
    }

    /// The return addresses on this thread's stack that lie in the title
    /// (`base`, `size` bytes), nearest first, as offsets in it.
    pub(super) fn title_chain(base: usize, size: usize) -> Vec<usize> {
        let mut frames = [std::ptr::null_mut(); 32];
        // SAFETY: room for the frames asked for.
        let n = unsafe { RtlCaptureStackBackTrace(0, frames.len() as u32, frames.as_mut_ptr(), std::ptr::null_mut()) };
        frames[..usize::from(n)]
            .iter()
            .map(|&f| f as usize)
            .filter(|&f| f >= base && f - base < size)
            .map(|f| f - base)
            .take(super::CHAIN)
            .collect()
    }
}

#[cfg(not(windows))]
mod host {
    pub(super) fn thread() -> u32 {
        0
    }

    pub(super) fn title_chain(_base: usize, _size: usize) -> Vec<usize> {
        Vec::new()
    }
}

fn chain_text(chain: &[usize]) -> String {
    if chain.is_empty() {
        return "none".to_owned();
    }
    chain.iter().map(|f| format!("title+{f:#x}")).collect::<Vec<_>>().join(" < ")
}

/// Where the pool's globals are in the image, and the switches.
struct Places {
    base: usize,
    image_size: usize,
    records: usize,
    record_count: usize,
    count: usize,
    table: usize,
    first_free: usize,
    head: usize,
    sentinel: usize,
    header: usize,
    header_len: usize,
    realloc_free: bool,
    /// Where `stalls.log` goes (`CMAC_DATA_DIR` as it was at the start); `None`: no dump.
    dump_dir: Option<PathBuf>,
}

static PLACES: OnceLock<Places> = OnceLock::new();
/// The three functions as they were.
static FIRST_FIT: AtomicUsize = AtomicUsize::new(0);
static LAST_FIT: AtomicUsize = AtomicUsize::new(0);
static FREE: AtomicUsize = AtomicUsize::new(0);
/// Walks refused, allocs for a linked owner, and the dumps written.
static REFUSED: AtomicU64 = AtomicU64::new(0);
static LINKED: AtomicU64 = AtomicU64::new(0);
static DUMPED_LOOP: AtomicBool = AtomicBool::new(false);
static DUMPED_LINKED: AtomicBool = AtomicBool::new(false);

/// Runs `f` with the pool as the title's globals give it now; `None` before
/// the title made it.
///
/// # Safety
/// Called under the pool's lock (title+0x76B8E70), by a caller of one of
/// the three functions.
unsafe fn with_pool<T>(p: &Places, f: impl FnOnce(&Pool, &[u8]) -> T) -> Option<T> {
    // SAFETY: the title's globals in its mapped image; the lock is held, so
    // nothing writes them meanwhile.
    unsafe {
        let count = ((p.base + p.count) as *const u32).read() as usize;
        let table = ((p.base + p.table) as *const usize).read();
        if table == 0 || count == 0 || count > usize::from(u16::MAX) {
            return None;
        }
        let pool = Pool {
            nodes: std::slice::from_raw_parts(table as *const u8, count * NODE),
            first_free: ((p.base + p.first_free) as *const u16).read(),
            head: ((p.base + p.head) as *const u16).read(),
            sentinel: ((p.base + p.sentinel) as *const u16).read(),
        };
        let header = std::slice::from_raw_parts((p.base + p.header) as *const u8, p.header_len);
        Some(f(&pool, header))
    }
}

/// The record that owns node `owner`, as the title's globals give it now;
/// `None` before the title made the records, or for a node no record owns.
///
/// # Safety
/// As [`with_pool`].
unsafe fn record(p: &Places, owner: u16) -> Option<(u32, bool, Record)> {
    // SAFETY: the title's globals in its mapped image; the record is in the
    // table the title made for `records` of them.
    unsafe {
        let records = ((p.base + p.record_count) as *const u32).read();
        let (index, second) = record_of(owner, records)?;
        let table = ((p.base + p.records) as *const usize).read();
        if table == 0 {
            return None;
        }
        let bytes = ((table + RECORD * index as usize) as *const [u8; RECORD]).read_unaligned();
        Some((index, second, Record::read(&bytes)))
    }
}

/// Appends `text` to `stalls.log` in the data folder, as cmac-gpu's stall
/// reports do (`cmac_gpu` `stall.rs`).
fn to_stalls_log(p: &Places, text: &str) {
    use std::io::Write;
    let Some(dir) = &p.dump_dir else {
        tracing::warn!("veh pool: no CMAC_DATA_DIR, so no dump");
        return;
    };
    let path = dir.join("stalls.log");
    match std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        Ok(mut file) => {
            let _ = file.write_all(text.as_bytes());
            tracing::warn!("veh pool: the node table and the pool's globals are in {}", path.display());
        }
        Err(e) => tracing::warn!("veh pool: no dump: {}: {e}", path.display()),
    }
}

/// A walk that would not end: said, dumped once, counted.
fn refused(what: &str, pool: &Pool, header: &[u8], p: &Places, found: &Walk) {
    let count = REFUSED.fetch_add(1, Ordering::Relaxed) + 1;
    let account = describe(pool, found);
    if say(count) {
        tracing::warn!(
            "veh pool: {what}: {account}; not run, the title gets its own \"no room\" (or the block stays taken) \
             (CMAC_VEH_FREELIST_GUARD; {count} walks refused this run)"
        );
    }
    if !DUMPED_LOOP.swap(true, Ordering::Relaxed) {
        to_stalls_log(p, &dump_text(&format!("{what}: {account}"), p.header, header, pool));
    }
}

/// The guarded free: `Ok` when the title's free ran (or had nothing to do),
/// `Err` when its walk would not have ended and it did not run.
///
/// # Safety
/// As [`with_pool`].
unsafe fn free_checked(p: &Places, owner: u64) -> Result<u64, ()> {
    // SAFETY: by contract.
    let refuse = unsafe {
        with_pool(p, |pool, header| {
            let found = free_walk(pool, owner as u16);
            let refuse = found != Walk::Ends;
            if refuse {
                refused(&format!("the free of owner node {} (sub_140AD5100)", owner as u16), pool, header, p, &found);
            }
            refuse
        })
    };
    if refuse == Some(true) {
        return Err(());
    }
    // SAFETY: the function as it was, with its own argument.
    let original: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(FREE.load(Ordering::Acquire)) };
    Ok(original(owner))
}

/// In place of `sub_140AD5100(owner)`.
extern "system" fn freed(owner: u64) -> u64 {
    let p = PLACES.get().expect("placed after the places");
    // SAFETY: the title's callers hold the lock.
    crate::vehlock::held(|| unsafe { free_checked(p, owner) }.unwrap_or(0))
}

/// An alloc (first or last fit): the owner's state looked at, then the
/// walk; the title's function runs if it would end.
fn alloc(original: &AtomicUsize, which: &str, owner: u64, size: u64, walk_of: fn(&Pool, u32) -> Walk) -> u64 {
    let p = PLACES.get().expect("placed after the places");
    let index = owner as u16;
    // SAFETY: the title's callers hold the lock.
    let linked = unsafe { with_pool(p, |pool, header| pool.node(index).filter(|n| !n.unlinked()).map(|n| (n, header.to_vec()))) }.flatten();
    if let Some((node, header)) = linked {
        let count = LINKED.fetch_add(1, Ordering::Relaxed) + 1;
        let line = linked_line(count);
        let probe = if line == Line::Full {
            // SAFETY: as above.
            let owner_record = unsafe { record(p, index) }
                .map_or_else(|| "no record".to_owned(), |(i, second, r)| r.text(i, second));
            format!(
                "; thread {}, {owner_record}, title chain {}",
                host::thread(),
                chain_text(&host::title_chain(p.base, p.image_size))
            )
        } else {
            String::new()
        };
        let what = format!(
            "an alloc ({which}) of {size} for owner node {} that is still linked, never freed ({count} this run{probe})",
            node.text(index)
        );
        let then = if p.realloc_free {
            "it is freed first (CMAC_VEH_REALLOC_FREE)"
        } else {
            "linking it again breaks the pool's lists (CMAC_VEH_REALLOC_FREE=1 frees it first)"
        };
        match line {
            Line::Full if count == LINKED_FULL => tracing::warn!(
                "veh pool: {what}: {then} (CMAC_VEH_FREELIST_GUARD; the next ones are counted, not said)"
            ),
            Line::Full => tracing::warn!("veh pool: {what}: {then} (CMAC_VEH_FREELIST_GUARD)"),
            Line::Count => tracing::warn!(
                "veh pool: {count} allocs for a still-linked owner node this run, the first {LINKED_FULL} said in \
                 full: {then} (CMAC_VEH_FREELIST_GUARD)"
            ),
            Line::Quiet => {}
        }
        if !DUMPED_LINKED.swap(true, Ordering::Relaxed) {
            // SAFETY: as above.
            unsafe { with_pool(p, |pool, _| to_stalls_log(p, &dump_text(&what, p.header, &header, pool))) };
        }
        if p.realloc_free {
            // SAFETY: as above.
            if unsafe { free_checked(p, owner) }.is_err() {
                return 0;
            }
        }
    }
    // SAFETY: as above.
    let refuse = unsafe {
        with_pool(p, |pool, header| {
            let found = walk_of(pool, size as u32);
            let refuse = found != Walk::Ends;
            if refuse {
                refused(&format!("the alloc ({which}) of {} for owner node {index}", size as u32), pool, header, p, &found);
            }
            refuse
        })
    };
    if refuse == Some(true) {
        return 0;
    }
    // SAFETY: the function as it was, with its own arguments.
    let original: extern "system" fn(u64, u64) -> u64 = unsafe { std::mem::transmute(original.load(Ordering::Acquire)) };
    original(owner, size)
}

/// In place of `sub_142626830(owner, size) -> found`.
extern "system" fn first_fit_alloc(owner: u64, size: u64) -> u64 {
    crate::vehlock::held(|| alloc(&FIRST_FIT, "first fit, sub_142626830", owner, size, first_fit))
}

/// In place of `sub_142626930(owner, size) -> found`.
extern "system" fn last_fit_alloc(owner: u64, size: u64) -> u64 {
    crate::vehlock::held(|| alloc(&LAST_FIT, "last fit, sub_142626930", owner, size, last_fit))
}

/// A place in the image that is not what the table names.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Mismatch {
    what: &'static str,
    rva: usize,
    wanted: &'static [u8],
    /// The bytes there; `None` where the place lies outside the image (nothing was read).
    found: Option<Vec<u8>>,
}

impl Mismatch {
    fn text(&self) -> String {
        let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ");
        match &self.found {
            Some(found) => format!("{} at title+{:#x} is {}, not {}", self.what, self.rva, hex(found), hex(self.wanted)),
            None => format!("{} at title+{:#x} lies outside the image", self.what, self.rva),
        }
    }
}

/// Every place of `v` in the image at `base` (`image_size` bytes) that is not what the detours were
/// written for: a function whose first bytes differ, or a place past the image's end. Reads only,
/// and only inside the image.
///
/// # Safety
/// `base` is a mapped image of `image_size` bytes.
unsafe fn compare(v: &VehFreeList, base: usize, image_size: usize) -> Vec<Mismatch> {
    let inside = |rva: usize, len: usize| rva.checked_add(len).is_some_and(|end| end <= image_size);
    let mut differ = Vec::new();
    for (what, f) in sites(v) {
        if !inside(f.rva, f.entry.len()) {
            differ.push(Mismatch { what, rva: f.rva, wanted: f.entry, found: None });
            continue;
        }
        // SAFETY: inside the mapped image, by the check above and the contract.
        let found = unsafe { std::slice::from_raw_parts((base + f.rva) as *const u8, f.entry.len()) };
        if found != f.entry {
            differ.push(Mismatch { what, rva: f.rva, wanted: f.entry, found: Some(found.to_vec()) });
        }
    }
    let globals = [
        (v.header, v.header_len),
        (v.count, 4),
        (v.table, 8),
        (v.first_free, 2),
        (v.head, 2),
        (v.sentinel, 2),
        (v.records, 8),
        (v.record_count, 4),
    ];
    if let Some(&(rva, _)) = globals.iter().find(|&&(rva, len)| !inside(rva, len)) {
        differ.push(Mismatch { what: "the pool's globals", rva, wanted: &[], found: None });
    }
    differ
}

/// What [`install`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    /// Both switches off: nothing read, nothing written.
    Off,
    /// A build there is no table for: nothing written.
    OtherBuild,
    /// Places of the image that are not what the table names: nothing written.
    Differs(Vec<Mismatch>),
    /// Asked a second time in one process: nothing written.
    Twice,
    /// The detours went in: how many of the three, what each of the others said, whether an alloc
    /// frees a still-linked owner first, and whether that rule alone turned the guard on.
    Placed { placed: usize, failed: Vec<String>, realloc_free: bool, implied: bool },
}

impl Outcome {
    /// The log lines, each with whether it is a warning.
    fn lines(&self) -> Vec<(bool, String)> {
        match self {
            Outcome::Off => vec![(
                false,
                "veh pool: CMAC_VEH_FREELIST_GUARD=0: the vehicle buffer pool's walks are not guarded, nothing placed".to_owned(),
            )],
            Outcome::OtherBuild => vec![(
                true,
                "hook: none for this build (vehicle buffer pool): no CMAC_VEH_FREELIST_GUARD, nothing placed".to_owned(),
            )],
            Outcome::Differs(list) => vec![(
                true,
                format!(
                    "veh pool: nothing placed, the title's code is as it was: {} (CMAC_VEH_FREELIST_GUARD; the vehicle \
                     buffer pool's walks are not guarded)",
                    list.iter().map(Mismatch::text).collect::<Vec<_>>().join("; ")
                ),
            )],
            Outcome::Twice => vec![(true, "veh pool: asked for a second time, nothing placed again".to_owned())],
            Outcome::Placed { placed, failed, realloc_free, implied } => {
                let mut lines = Vec::new();
                if *implied {
                    lines.push((
                        false,
                        "veh pool: CMAC_VEH_REALLOC_FREE frees through the guarded free: CMAC_VEH_FREELIST_GUARD is on too".to_owned(),
                    ));
                }
                lines.extend(failed.iter().map(|line| (true, line.clone())));
                lines.push((
                    *placed < 3,
                    format!(
                        "veh pool: walks of the vehicle buffer pool's lists are capped at its node count; a walk that would \
                         not end is not run and the title gets \"no room\" (CMAC_VEH_FREELIST_GUARD, on by default; {placed} \
                         of 3 functions detoured; allocs for a still-linked owner node {})",
                        if *realloc_free { "free it first (CMAC_VEH_REALLOC_FREE)" } else { "are said, not changed" }
                    ),
                ));
                lines
            }
        }
    }
}

/// [`install`] with its table, switches and dump folder given.
///
/// # Safety
/// As [`install`].
unsafe fn install_with(
    v: &VehFreeList,
    blake3_hex: &str,
    base: usize,
    image_size: usize,
    guard: Option<&str>,
    realloc_free: Option<&str>,
    dump_dir: Option<PathBuf>,
) -> Outcome {
    let (guard, realloc_free) = switches(guard, realloc_free);
    if !guard && !realloc_free {
        return Outcome::Off;
    }
    if !blake3_hex.eq_ignore_ascii_case(BUILD) {
        return Outcome::OtherBuild;
    }
    // All three before the first write: one that differs leaves the title as it was.
    // SAFETY: by contract.
    let differ = unsafe { compare(v, base, image_size) };
    if !differ.is_empty() {
        return Outcome::Differs(differ);
    }
    let places = Places {
        base,
        image_size,
        records: v.records,
        record_count: v.record_count,
        count: v.count,
        table: v.table,
        first_free: v.first_free,
        head: v.head,
        sentinel: v.sentinel,
        header: v.header,
        header_len: v.header_len,
        realloc_free,
        dump_dir,
    };
    if PLACES.set(places).is_err() {
        return Outcome::Twice;
    }
    let hooks: [(usize, &AtomicUsize); 3] = [
        (freed as *const () as usize, &FREE),
        (first_fit_alloc as *const () as usize, &FIRST_FIT),
        (last_fit_alloc as *const () as usize, &LAST_FIT),
    ];
    let mut failed = Vec::new();
    // The free first: the allocs call it.
    for ((name, f), (hook, original)) in sites(v).into_iter().zip(hooks) {
        // SAFETY: the table is for this exact image (its hash), mapped at `base`; the entry is
        // compared by the call (and was above); the hook has the function's signature; no title
        // code runs yet.
        if let Err(e) = unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            failed.push(format!("hook: vehicle buffer pool {name} at title+{:#x} not placed: {e}", f.rva));
        }
    }
    if FREE.load(Ordering::Acquire) == 0 {
        // The allocs' free-first calls the function itself.
        FREE.store(base + v.free.rva, Ordering::Release);
    }
    Outcome::Placed { placed: 3 - failed.len(), failed, realloc_free, implied: realloc_free && !guard }
}

/// Detours the pool's two allocs and its free in the image at `base`, if a switch is on, it is the
/// build the table is for and all three functions begin as the table says. Says what it did in the
/// log. Call before the title runs.
///
/// # Safety
/// `base` is the title's mapped image of `image_size` bytes, and no title thread runs yet.
pub unsafe fn install(blake3_hex: &str, base: usize, image_size: usize) {
    // SAFETY: by contract.
    let outcome = unsafe {
        install_with(
            &SITES,
            blake3_hex,
            base,
            image_size,
            std::env::var("CMAC_VEH_FREELIST_GUARD").ok().as_deref(),
            std::env::var("CMAC_VEH_REALLOC_FREE").ok().as_deref(),
            cmac_core::config::env_path("CMAC_DATA_DIR"),
        )
    };
    for (warning, line) in outcome.lines() {
        if warning {
            tracing::warn!("{line}");
        } else {
            tracing::info!("{line}");
        }
    }
    if matches!(outcome, Outcome::Placed { .. }) {
        // Said once here, not at the first alloc on a title thread.
        crate::vehlock::enabled();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pool's lists as the title keeps them, in memory: a model of
    /// `sub_145BA9270` (init), `sub_142626830` (alloc), `sub_140AD5100`
    /// with `sub_140AD52F0` (free, merge), from their disassembly.
    struct Model {
        nodes: Vec<Node>,
        first_free: u16,
        head: u16,
        sentinel: u16,
        /// What a write past the table lands on (the title's would land
        /// on whatever lies there).
        outside: Node,
    }

    const UNUSED: Node =
        Node { addr_next: NONE, addr_prev: NONE, free_next: NONE, free_prev: NONE, offset: 0, size: 0, tail: 0 };

    impl Model {
        fn new(records: u16, arena: u32) -> Self {
            let count = 4 * records + 3;
            let mut m = Self {
                nodes: vec![UNUSED; usize::from(count)],
                first_free: 2 * records,
                head: count - 2,
                sentinel: count - 1,
                outside: UNUSED,
            };
            let (h, s, b) = (m.head, m.sentinel, m.first_free);
            m.n(h).free_next = b;
            m.n(h).addr_next = b;
            m.n(s).free_prev = b;
            m.n(s).addr_prev = b;
            *m.n(b) = Node { addr_next: s, addr_prev: h, free_next: s, free_prev: h, offset: 0, size: arena, tail: 0 };
            m
        }

        fn n(&mut self, at: u16) -> &mut Node {
            match self.nodes.get_mut(usize::from(at)) {
                Some(n) => n,
                None => &mut self.outside,
            }
        }

        fn bytes(&self) -> Vec<u8> {
            let mut b = Vec::new();
            for n in &self.nodes {
                for v in [n.addr_next, n.addr_prev, n.free_next, n.free_prev] {
                    b.extend(v.to_le_bytes());
                }
                b.extend(n.offset.to_le_bytes());
                b.extend(n.size.to_le_bytes());
                b.extend(n.tail.to_le_bytes());
            }
            b
        }

        fn check<T>(&self, f: impl FnOnce(&Pool) -> T) -> T {
            let bytes = self.bytes();
            f(&Pool { nodes: &bytes, first_free: self.first_free, head: self.head, sentinel: self.sentinel })
        }

        fn unlink_free(&mut self, v: u16) {
            let (p, nx) = (self.n(v).free_prev, self.n(v).free_next);
            self.n(p).free_next = nx;
            self.n(nx).free_prev = p;
            let n = self.n(v);
            (n.addr_next, n.addr_prev, n.free_next, n.free_prev) = (NONE, NONE, NONE, NONE);
        }

        /// `sub_142626830`; `None` where the title would not come back.
        fn alloc(&mut self, a: u16, size: u32) -> Option<bool> {
            if self.check(|p| first_fit(p, size)) != Walk::Ends {
                return None;
            }
            let mut v = self.n(self.head).free_next;
            if v == self.sentinel {
                return Some(false);
            }
            while self.n(v).size < size {
                v = self.n(v).free_next;
                if v == self.sentinel {
                    return Some(false);
                }
            }
            let exact = self.n(v).size == size;
            self.n(a).size = size;
            self.n(v).size -= size;
            self.n(a).offset = self.n(v).offset;
            self.n(v).offset += size;
            let vp = self.n(v).addr_prev;
            self.n(a).addr_prev = vp;
            self.n(vp).addr_next = a;
            if exact {
                let vn = self.n(v).addr_next;
                self.n(a).addr_next = vn;
                self.n(vn).addr_prev = a;
                self.unlink_free(v);
            } else {
                self.n(a).addr_next = v;
                self.n(v).addr_prev = a;
            }
            Some(true)
        }

        fn is_free(&self, x: u16) -> bool {
            x >= self.first_free && x != self.head && x != self.sentinel
        }

        fn merge(&mut self, a1: u16, a2: u16) {
            let gone = if a1 < self.first_free {
                self.n(a2).size += self.n(a1).size;
                self.n(a2).offset = self.n(a1).offset;
                self.n(a1).size = 0;
                let p = self.n(a1).addr_prev;
                self.n(a2).addr_prev = p;
                self.n(p).addr_next = a2;
                a1
            } else {
                self.n(a1).size += self.n(a2).size;
                self.n(a2).size = 0;
                let nx = self.n(a2).addr_next;
                self.n(a1).addr_next = nx;
                self.n(nx).addr_prev = a1;
                if a2 >= self.first_free {
                    let f = self.n(a2).free_next;
                    self.n(a1).free_next = f;
                    self.n(f).free_prev = a1;
                }
                a2
            };
            let n = self.n(gone);
            (n.addr_next, n.addr_prev, n.free_next, n.free_prev) = (NONE, NONE, NONE, NONE);
        }

        /// `sub_140AD5100`; `None` where the title would not come back or
        /// would write past the table.
        fn free(&mut self, a: u16) -> Option<()> {
            if self.check(|p| free_walk(p, a)) != Walk::Ends {
                return None;
            }
            let n = *self.n(a);
            if n.unlinked() {
                return Some(());
            }
            let (prev, next) = (n.addr_prev, n.addr_next);
            if self.is_free(prev) {
                self.merge(prev, a);
                if self.is_free(next) {
                    self.merge(prev, next);
                }
                return Some(());
            }
            if self.is_free(next) {
                self.merge(a, next);
                return Some(());
            }
            let r = (self.first_free..self.sentinel).find(|&r| self.nodes[usize::from(r)].size == 0)?;
            if r == self.head {
                return None;
            }
            self.n(r).size = n.size;
            self.n(r).offset = n.offset;
            self.n(a).size = 0;
            self.n(r).addr_next = next;
            self.n(r).addr_prev = prev;
            self.n(a).addr_next = NONE;
            self.n(a).addr_prev = NONE;
            self.n(prev).addr_next = r;
            self.n(next).addr_prev = r;
            let mut i = prev;
            while i < self.first_free {
                i = self.n(i).addr_prev;
            }
            let f = self.n(i).free_next;
            self.n(r).free_prev = i;
            self.n(r).free_next = f;
            self.n(i).free_next = r;
            self.n(f).free_prev = r;
            Some(())
        }

        /// Every free block reachable from the head, the sentinel at the end.
        fn sound(&self) -> bool {
            self.check(|p| {
                let mut at = p.node(p.head).unwrap().free_next;
                for _ in 0..p.count() {
                    if at == p.sentinel {
                        return true;
                    }
                    match p.node(at) {
                        Some(n) => at = n.free_next,
                        None => return false,
                    }
                }
                false
            })
        }
    }

    /// A small deterministic generator (xorshift).
    struct Rand(u64);
    impl Rand {
        fn next(&mut self, below: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % below
        }
    }

    /// How a model run ended.
    #[derive(Debug)]
    enum End {
        /// Sound after every step.
        Sound,
        /// The lists broke (a free-list loop, a link past the table) and no
        /// walk was refused yet.
        Broken,
        /// The guard refused a walk: alloc (true) or free (false), and how.
        Refused(bool, Walk),
    }

    /// 400 random allocs and frees over 16 owner nodes; with `double`,
    /// sometimes an alloc for a node still linked (the race), and with
    /// `free_first`, the alloc frees such a node first. With `on_broken`
    /// it goes on after the lists broke, until a walk is refused.
    fn run(seed: u64, double: bool, free_first: bool, on_broken: bool) -> End {
        let mut m = Model::new(8, 2000);
        let mut r = Rand(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut broken = false;
        for _ in 0..400 {
            let o = r.next(16) as u16;
            let size = 1 + r.next(199) as u32;
            let linked = !m.nodes[usize::from(o)].unlinked();
            let mut free = linked;
            if linked && double && r.next(50) == 0 {
                if free_first && m.free(o).is_none() {
                    return End::Refused(false, m.check(|p| free_walk(p, o)));
                }
                free = false;
            }
            let came_back = if free { m.free(o) } else { m.alloc(o, size).map(|_| ()) };
            if came_back.is_none() {
                return End::Refused(!free, m.check(|p| if free { free_walk(p, o) } else { first_fit(p, size) }));
            }
            if !m.sound() {
                broken = true;
                if !on_broken {
                    return End::Broken;
                }
            }
        }
        if broken { End::Broken } else { End::Sound }
    }

    #[test]
    fn the_model_stays_sound_without_a_double_alloc() {
        for seed in 0..200 {
            let end = run(seed, false, false, false);
            assert!(matches!(end, End::Sound), "seed {seed}: {end:?}");
        }
    }

    #[test]
    fn a_double_alloc_breaks_the_lists_and_freeing_first_does_not() {
        let broken = (0..200).filter(|&seed| !matches!(run(seed, true, false, false), End::Sound)).count();
        assert!(broken > 100, "{broken} of 200 runs broke");
        for seed in 0..200 {
            let end = run(seed, true, true, false);
            assert!(matches!(end, End::Sound), "seed {seed}: {end:?}");
        }
    }

    /// Two threads grow owner node `o` with `sub_140BC0380`'s three
    /// steps each: the unlocked size check, the free (if too small), the
    /// alloc (if too small). Unlocked, the six steps interleave at random;
    /// `locked` (`hooks::range_allocator`), one thread's three run together.
    /// Between rounds a random owner is freed, so the pool keeps changing.
    /// `true` while the lists stay sound and no node is linked twice.
    fn grows(seed: u64, locked: bool) -> bool {
        let mut m = Model::new(8, 4000);
        let mut r = Rand(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        for _ in 0..300 {
            let o = r.next(16) as u16;
            let wants = [1 + r.next(199) as u32, 1 + r.next(199) as u32];
            let (mut step, mut grow) = ([0usize; 2], [false; 2]);
            while step != [3, 3] {
                let t = match (locked, step) {
                    (true, [s, _]) if s < 3 => 0,
                    (true, _) => 1,
                    (false, [3, _]) => 1,
                    (false, [_, 3]) => 0,
                    (false, _) => r.next(2) as usize,
                };
                let ok = match step[t] {
                    0 => {
                        grow[t] = m.nodes[usize::from(o)].size < wants[t];
                        true
                    }
                    1 if grow[t] => m.free(o).is_some(),
                    2 if grow[t] => m.alloc(o, wants[t]).is_some(),
                    _ => true,
                };
                step[t] += 1;
                if !ok || !m.sound() || !m.check(|p| named_twice(p, |n| n.addr_next)).is_empty() {
                    return false;
                }
            }
            if r.next(3) == 0 && m.free(r.next(16) as u16).is_none() {
                return false;
            }
        }
        true
    }

    #[test]
    fn grows_under_the_lock_keep_the_lists_sound() {
        let broken = (0..200).filter(|&seed| !grows(seed, false)).count();
        assert!(broken > 50, "{broken} of 200 unlocked runs broke");
        for seed in 0..200 {
            assert!(grows(seed, true), "seed {seed}: a locked run broke");
        }
    }

    #[test]
    fn the_guard_refuses_the_loops_a_double_alloc_makes() {
        let ends: Vec<End> = (0..200).map(|seed| run(seed, true, false, true)).collect();
        let alloc_loops = ends.iter().filter(|e| matches!(e, End::Refused(true, Walk::Loops { .. }))).count();
        let free_refused = ends.iter().filter(|e| matches!(e, End::Refused(false, _))).count();
        assert!(alloc_loops > 0, "no alloc walk loop in 200 runs: {ends:?}");
        assert!(free_refused > 0, "no free walk refused in 200 runs");
        // The loop named is one: its first node is where it came back to.
        for end in &ends {
            if let End::Refused(_, Walk::Loops { path, from }) = end {
                let last = *path.last().unwrap();
                assert!(path[*from..].contains(&last));
            }
        }
        // The forward and backward walks of a sound pool end, found or not.
        let mut sound = Model::new(4, 1000);
        sound.alloc(0, 100).unwrap();
        sound.alloc(1, 100).unwrap();
        assert_eq!(sound.check(|p| first_fit(p, 10)), Walk::Ends);
        assert_eq!(sound.check(|p| first_fit(p, 5000)), Walk::Ends);
        assert_eq!(sound.check(|p| last_fit(p, 5000)), Walk::Ends);
    }

    /// A table of free blocks linked 2 -> 3 -> 4 -> 2 (forward) and the
    /// same backward, head 5, sentinel 6, the head's links into the loop.
    fn looped() -> Model {
        let mut m = Model::new(1, 0);
        m.nodes = vec![UNUSED; 7];
        (m.first_free, m.head, m.sentinel) = (2, 5, 6);
        for (i, next, prev) in [(2u16, 3u16, 4u16), (3, 4, 2), (4, 2, 3)] {
            *m.n(i) = Node { addr_next: next, addr_prev: prev, free_next: next, free_prev: prev, offset: 0, size: 10, tail: 0 };
        }
        m.n(5).free_next = 2;
        m.n(6).free_prev = 4;
        m
    }

    #[test]
    fn both_fits_refuse_a_loop_and_name_its_nodes() {
        let m = looped();
        assert_eq!(m.check(|p| first_fit(p, 11)), Walk::Loops { path: vec![2, 3, 4], from: 0 });
        assert_eq!(m.check(|p| last_fit(p, 11)), Walk::Loops { path: vec![4, 3, 2], from: 0 });
        // Room in the loop: the title's walk stops at the first block.
        assert_eq!(m.check(|p| first_fit(p, 10)), Walk::Ends);
        let text = m.check(|p| describe(p, &first_fit(p, 11)));
        assert!(text.contains("a loop of 3 nodes"), "{text}");
        assert!(text.contains("2: offset=0 size=10 addr=4<>3 free=4<>3"), "{text}");
    }

    #[test]
    fn a_link_past_the_table_is_refused() {
        let mut m = looped();
        m.n(3).free_next = 40;
        assert_eq!(m.check(|p| first_fit(p, 11)), Walk::Off { index: 40, after: Some(3) });
        m.n(5).free_next = NONE;
        assert_eq!(m.check(|p| first_fit(p, 11)), Walk::Off { index: NONE, after: None });
    }

    #[test]
    fn the_free_walk_ends_at_a_free_block_or_the_head() {
        // Owners 0..7 (four records), arena 1000: 0, 1, 2 allocated in
        // address order, the rest free.
        let mut m = Model::new(4, 1000);
        for o in 0..3 {
            m.alloc(o, 100).unwrap();
        }
        // Owner 1: neighbours 0 and 2 are owners, so it walks to the head.
        assert_eq!(m.check(|p| free_walk(p, 1)), Walk::Ends);
        // Owner 2: next is the free block, so it merges and does not walk.
        assert_eq!(m.check(|p| free_walk(p, 2)), Walk::Ends);
        // Not linked: nothing to do.
        assert_eq!(m.check(|p| free_walk(p, 5)), Walk::Ends);
        m.free(1).unwrap();
        assert!(m.sound());
    }

    #[test]
    fn the_free_walk_refuses_a_loop_of_owners_and_an_end_on_the_sentinel() {
        let mut m = Model::new(4, 1000);
        for o in 0..3 {
            m.alloc(o, 100).unwrap();
        }
        // 1's walk goes 0 -> ...; make 0's addr_prev 1 (a loop of owners).
        m.n(0).addr_prev = 1;
        assert_eq!(m.check(|p| free_walk(p, 1)), Walk::Loops { path: vec![0, 1], from: 0 });
        m.n(0).addr_prev = m.sentinel;
        let sentinel = m.sentinel;
        assert_eq!(m.check(|p| free_walk(p, 1)), Walk::Off { index: sentinel, after: Some(0) });
        m.n(0).addr_prev = 70;
        assert_eq!(m.check(|p| free_walk(p, 1)), Walk::Off { index: 70, after: Some(0) });
        // A neighbour past the table.
        m.n(1).addr_next = 90;
        assert_eq!(m.check(|p| free_walk(p, 1)), Walk::Off { index: 90, after: Some(1) });
    }

    #[test]
    fn a_found_block_with_a_link_past_the_table_is_refused() {
        // Owners 0..7, free-block nodes 8..16, head 17, sentinel 18: one
        // free block, node 8, of 1000.
        let fresh = || Model::new(4, 1000);
        let m = fresh();
        for size in [10, 1000] {
            assert_eq!(m.check(|p| first_fit(p, size)), Walk::Ends);
            assert_eq!(m.check(|p| last_fit(p, size)), Walk::Ends);
        }
        // First fit links the owner in before the block: its addr_prev,
        // always.
        let mut m = fresh();
        m.n(8).addr_prev = NONE;
        assert_eq!(m.check(|p| first_fit(p, 10)), Walk::Off { index: NONE, after: Some(8) });
        assert_eq!(m.check(|p| first_fit(p, 1000)), Walk::Off { index: NONE, after: Some(8) });
        // Last fit takes it only on an exact fit.
        assert_eq!(m.check(|p| last_fit(p, 10)), Walk::Ends);
        assert_eq!(m.check(|p| last_fit(p, 1000)), Walk::Off { index: NONE, after: Some(8) });
        // Last fit links the owner in after the block: its addr_next,
        // always; first fit only on an exact fit.
        let mut m = fresh();
        m.n(8).addr_next = 40;
        assert_eq!(m.check(|p| last_fit(p, 10)), Walk::Off { index: 40, after: Some(8) });
        assert_eq!(m.check(|p| first_fit(p, 10)), Walk::Ends);
        assert_eq!(m.check(|p| first_fit(p, 1000)), Walk::Off { index: 40, after: Some(8) });
        // The free links: only an exact fit takes the block out.
        for free_link in [true, false] {
            let mut m = fresh();
            if free_link {
                m.n(8).free_prev = 0x8000;
            } else {
                m.n(8).free_next = 0x8000;
            }
            assert_eq!(m.check(|p| first_fit(p, 10)), Walk::Ends);
            assert_eq!(m.check(|p| last_fit(p, 10)), Walk::Ends);
            assert_eq!(m.check(|p| first_fit(p, 1000)), Walk::Off { index: 0x8000, after: Some(8) });
            assert_eq!(m.check(|p| last_fit(p, 1000)), Walk::Off { index: 0x8000, after: Some(8) });
        }
        // The log line names the block.
        let mut m = fresh();
        m.n(8).addr_prev = NONE;
        let text = m.check(|p| describe(p, &first_fit(p, 10)));
        assert!(text.contains("it would read node - (of 19) after node 8: offset=0 size=1000"), "{text}");
    }

    #[test]
    fn a_free_between_two_free_blocks_checks_the_next_ones_links() {
        // Owners 0, 1, 2 in address order, then 1 freed: head, 0, 9 (free),
        // 2, 8 (free), sentinel. Owner 2 has a free block on both sides.
        let mut m = Model::new(4, 1000);
        for o in 0..3 {
            m.alloc(o, 100).unwrap();
        }
        m.free(1).unwrap();
        assert!(m.sound());
        assert_eq!((m.nodes[2].addr_prev, m.nodes[2].addr_next), (9, 8));
        assert_eq!(m.check(|p| free_walk(p, 2)), Walk::Ends);
        let sound = m.nodes.clone();
        m.n(8).free_next = NONE;
        assert_eq!(m.check(|p| free_walk(p, 2)), Walk::Off { index: NONE, after: Some(8) });
        // Owner 0 merges with one block only: the next block's links are
        // not used.
        assert_eq!(m.check(|p| free_walk(p, 0)), Walk::Ends);
        m.nodes.clone_from(&sound);
        m.n(8).addr_next = 50;
        assert_eq!(m.check(|p| free_walk(p, 2)), Walk::Off { index: 50, after: Some(8) });
        m.nodes.clone_from(&sound);
        m.free(2).unwrap();
        assert!(m.sound());
    }

    #[test]
    fn a_free_with_no_unused_free_block_node_is_refused() {
        // Owners 0, 1, 2 in address order: owner 1 needs an unused
        // free-block node (9 now).
        let mut m = Model::new(4, 1000);
        for o in 0..3 {
            m.alloc(o, 100).unwrap();
        }
        assert_eq!(m.check(spare), 9);
        assert_eq!(m.check(|p| free_walk(p, 1)), Walk::Ends);
        // Every free-block node in use: the search stops on the head.
        for i in 9..17 {
            m.n(i).size = 1;
        }
        let (head, count) = (m.head, m.nodes.len() as u16);
        assert_eq!(m.check(|p| free_walk(p, 1)), Walk::NoSpare { at: head });
        let text = m.check(|p| describe(p, &free_walk(p, 1)));
        assert!(text.contains("stops on node 17 (of 19), the head, where the title stops on an int3"), "{text}");
        // Owners next to a free block merge and need none.
        assert_eq!(m.check(|p| free_walk(p, 2)), Walk::Ends);
        // Head and sentinel of a size too: past the table.
        m.n(head).size = 1;
        let sentinel = m.sentinel;
        m.n(sentinel).size = 1;
        assert_eq!(m.check(|p| free_walk(p, 1)), Walk::NoSpare { at: count });
        m.n(sentinel).size = 0;
        assert_eq!(m.check(|p| free_walk(p, 1)), Walk::NoSpare { at: sentinel });
    }

    #[test]
    fn the_still_linked_line_is_full_twenty_times_then_counted() {
        let full = (1..=1000).filter(|&c| linked_line(c) == Line::Full).count();
        assert_eq!(full, 20);
        assert_eq!(linked_line(0), Line::Quiet);
        assert_eq!(linked_line(1), Line::Full);
        assert_eq!(linked_line(20), Line::Full);
        assert_eq!(linked_line(21), Line::Quiet);
        assert_eq!(linked_line(31), Line::Quiet);
        assert_eq!(linked_line(32), Line::Count);
        assert_eq!(linked_line(64), Line::Count);
        assert_eq!(linked_line(100), Line::Quiet);
    }

    #[test]
    fn the_record_of_a_node() {
        assert_eq!(record_of(0, 1400), Some((0, false)));
        assert_eq!(record_of(0x459, 1400), Some((0x459, false)));
        assert_eq!(record_of(1400, 1400), Some((0, true)));
        assert_eq!(record_of(2799, 1400), Some((1399, true)));
        assert_eq!(record_of(2800, 1400), None);
        assert_eq!(record_of(5, 0), None);
        let mut bytes = [0u8; RECORD];
        bytes[0..2].copy_from_slice(&0x459u16.to_le_bytes());
        bytes[2..4].copy_from_slice(&(0x459u16 + 1400).to_le_bytes());
        bytes[12..14].copy_from_slice(&0x81u16.to_le_bytes());
        bytes[14..16].copy_from_slice(&7u16.to_le_bytes());
        bytes[24] = 2;
        bytes[36..40].copy_from_slice(&3u32.to_le_bytes());
        let r = Record::read(&bytes);
        assert_eq!(r, Record { nodes: [0x459, 0x459 + 1400], sizes: [0x81, 7], refs: 2, handles: 3 });
        assert_eq!(r.text(0x459, false), "record 1113 (first buffer): nodes 1113/2513 sizes 129/7 refs 2 handles 3");
        assert_eq!(chain_text(&[0xBC_0576, 0xBC_03B5]), "title+0xbc0576 < title+0xbc03b5");
        assert_eq!(chain_text(&[]), "none");
    }

    #[test]
    fn the_dump_lists_used_nodes_and_double_names() {
        let mut m = Model::new(4, 1000);
        m.alloc(0, 100).unwrap();
        m.alloc(1, 100).unwrap();
        m.alloc(0, 50).unwrap();
        let text = m.check(|p| dump_text("test", 0x908_F018, &[0xAB, 0x01], p));
        assert!(text.starts_with("veh pool dump (CMAC_VEH_FREELIST_GUARD): test\n  globals at title+0x908f018: ab01\n"), "{text}");
        assert!(text.contains("nodes=19 first_free=8 head=17 sentinel=18"), "{text}");
        assert!(text.contains("is the addr_next of"), "{text}");
        assert!(text.contains("unused nodes not listed"), "{text}");
        assert!(text.contains("\n  0 "), "{text}");
        // A sound pool names no node twice.
        let mut sound = Model::new(4, 1000);
        sound.alloc(0, 100).unwrap();
        assert!(sound.check(|p| named_twice(p, |n| n.addr_next)).is_empty());
        assert!(sound.check(|p| named_twice(p, |n| n.free_next)).is_empty());
    }

    #[test]
    fn switches_and_counts() {
        assert!(on(Some("1"), false));
        assert!(on(Some(" 1 "), false));
        assert!(on(Some("yes"), false));
        assert!(!on(None, false));
        assert!(on(None, true));
        assert!(!on(Some("0"), true));
        assert!(!on(Some("0 "), true));
        assert!(on(Some("2"), true));
        // Both on by default; 0 on the guard turns both off; the free-first
        // rule can be turned off alone, or on alone (it implies the guard).
        assert_eq!(switches(None, None), (true, true));
        assert_eq!(switches(Some("0"), None), (false, false));
        assert_eq!(switches(None, Some("0")), (true, false));
        assert_eq!(switches(Some("0"), Some("1")), (false, true));
        assert_eq!(switches(Some("1"), Some("1")), (true, true));
        assert!(say(1) && say(2) && say(4) && say(1024));
        assert!(!say(3) && !say(5) && !say(0));
    }

    // From here on CMAC's own tests (2026-12-22): the table, and the install on a stand-in image.

    /// The table names the pool `hooks::range_allocator` already knows (its node count, first
    /// free-block node, head and sentinel are that table's capacity, watermark and two heads), its
    /// three functions can be detoured, and none of them lies on a place that hook writes.
    #[test]
    fn the_table_is_of_the_pool_the_range_allocator_hook_knows() {
        let r = cmac_game::hooks::hooks(BUILD).and_then(|h| h.range_allocator).expect("the build's entry");
        assert_eq!((SITES.count, SITES.first_free, SITES.head, SITES.sentinel), (r.capacity, r.watermark, r.head_a, r.head_b));
        let header = SITES.header..SITES.header + SITES.header_len;
        for (at, len) in [(SITES.count, 4), (SITES.table, 8), (SITES.first_free, 2), (SITES.head, 2), (SITES.sentinel, 2), (SITES.record_count, 4)] {
            assert!(header.contains(&at) && at + len <= header.end, "{at:#x} is not in the dumped globals");
        }
        let theirs = [(r.slot_ensure.rva, r.slot_ensure.entry.len()), (r.is_free_node_head.rva, r.is_free_node_head.old.len())];
        let all = sites(&SITES);
        for (i, (name, f)) in all.iter().enumerate() {
            assert!((5..=19).contains(&f.entry.len()), "{name}");
            assert!(f.rip_relative.is_empty(), "{name}");
            for (rva, len) in theirs {
                assert!(f.rva + f.entry.len() <= rva || rva + len <= f.rva, "{name} lies on the range allocator hook's place at {rva:#x}");
            }
            for (other, g) in &all[i + 1..] {
                assert!(f.rva + f.entry.len() <= g.rva || g.rva + g.entry.len() <= f.rva, "{name} and {other} overlap");
            }
        }
        // The address ranges, as the notes list them for the merge.
        assert_eq!(all.map(|(_, f)| (f.rva, f.rva + f.entry.len())), [(0xAD_5100, 0xAD_5106), (0x262_6830, 0x262_6835), (0x262_6930, 0x262_6935)]);
    }

    /// The pool on the owner's game (test build 2's log of 2026-12-22, the range allocator hook's
    /// line: capacity 5603, watermark 2800, heads 5601 and 5602) is the model's for 1,400 records.
    #[test]
    fn the_model_has_the_shape_the_owners_log_shows() {
        let m = Model::new(1400, 1);
        assert_eq!((m.nodes.len(), m.first_free, m.head, m.sentinel), (5603, 2800, 5601, 5602));
        assert_eq!(record_of(2799, 1400), Some((1399, true)));
        // With the head and the sentinel the table's last two, the free-node check as the range
        // allocator hook leaves it ("from the head up is not free") answers as `is_free` for every
        // node of the table.
        m.check(|p| {
            for at in 0..p.count() as u16 {
                assert_eq!(p.is_free(at), at >= p.first_free && at < p.head, "node {at}");
            }
        });
    }

    #[test]
    fn the_log_lines() {
        assert_eq!(
            Outcome::Off.lines(),
            [(false, "veh pool: CMAC_VEH_FREELIST_GUARD=0: the vehicle buffer pool's walks are not guarded, nothing placed".to_owned())]
        );
        let lines = Outcome::OtherBuild.lines();
        assert!(lines.len() == 1 && lines[0].0 && lines[0].1.contains("none for this build") && lines[0].1.ends_with("nothing placed"), "{lines:?}");
        let placed = Outcome::Placed { placed: 3, failed: Vec::new(), realloc_free: true, implied: false }.lines();
        assert_eq!(placed.len(), 1);
        assert!(!placed[0].0);
        assert!(placed[0].1.contains("3 of 3 functions detoured; allocs for a still-linked owner node free it first (CMAC_VEH_REALLOC_FREE)"), "{placed:?}");
        let partly = Outcome::Placed { placed: 2, failed: vec!["hook: x not placed".to_owned()], realloc_free: false, implied: false }.lines();
        assert_eq!(partly.len(), 2);
        assert!(partly.iter().all(|(warning, _)| *warning), "{partly:?}");
        assert!(partly[1].1.contains("2 of 3 functions detoured; allocs for a still-linked owner node are said, not changed"), "{partly:?}");
        let implied = Outcome::Placed { placed: 3, failed: Vec::new(), realloc_free: true, implied: true }.lines();
        assert_eq!(implied.len(), 2);
        assert!(implied[0].1.contains("CMAC_VEH_FREELIST_GUARD is on too"), "{implied:?}");
        let differs = Outcome::Differs(vec![
            Mismatch { what: "free sub_140AD5100", rva: 0xAD_5100, wanted: &[0x41, 0x57], found: Some(vec![0xE9, 0x57]) },
            Mismatch { what: "the pool's globals", rva: 0x908_F018, wanted: &[], found: None },
        ])
        .lines();
        assert_eq!(
            differs,
            [(
                true,
                "veh pool: nothing placed, the title's code is as it was: free sub_140AD5100 at title+0xad5100 is e9 57, not 41 57; \
                 the pool's globals at title+0x908f018 lies outside the image (CMAC_VEH_FREELIST_GUARD; the vehicle buffer pool's \
                 walks are not guarded)"
                    .to_owned()
            )]
        );
    }

    /// A stand-in for the title's image: address space of the image's size up to the pool's globals,
    /// of which only the pages the guard reads or writes are there, with three small functions that
    /// begin as the title's three do.
    #[cfg(windows)]
    mod stand_in {
        use super::super::*;
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_NOACCESS, PAGE_READWRITE, VirtualAlloc, VirtualFree,
        };

        const PAGE: usize = 0x1000;
        /// What each stand-in function adds to its arguments.
        pub(super) const FREE_MARK: u32 = 0x3000_0000;
        pub(super) const FIRST_MARK: u32 = 0x1000_0000;
        pub(super) const LAST_MARK: u32 = 0x2000_0000;

        pub(super) struct Image {
            pub base: usize,
            pub size: usize,
        }

        fn page_of(rva: usize) -> usize {
            rva & !(PAGE - 1)
        }

        /// The pages that are there: (offset, bytes, whether code).
        fn pages() -> [(usize, usize, bool); 3] {
            let globals = page_of(SITES.records);
            let end = page_of(SITES.header + SITES.header_len - 1) + PAGE;
            [(page_of(SITES.free.rva), PAGE, true), (page_of(SITES.first_fit.rva), PAGE, true), (globals, end - globals, false)]
        }

        /// Where each function counts its runs (a u32 in its own page): free, first fit, last fit.
        fn counters() -> [usize; 3] {
            [page_of(SITES.free.rva) + 0xF00, page_of(SITES.first_fit.rva) + 0xF00, page_of(SITES.last_fit.rva) + 0xF04]
        }

        /// A function at `f` that begins with `f.entry`, counts its run at `counter`, and returns the
        /// low half of its first argument plus `mark`, and plus its second argument where it has two.
        fn body(f: &Function, counter: usize, two: bool, mark: u32, leave: &[u8]) -> Vec<u8> {
            let mut code = f.entry.to_vec();
            // inc dword [rip + counter].
            let next = f.rva + code.len() + 6;
            code.extend([0xFF, 0x05]);
            code.extend(((counter as i64 - next as i64) as i32).to_le_bytes());
            code.extend([0x89, 0xC8]); // mov eax, ecx
            if two {
                code.extend([0x01, 0xD0]); // add eax, edx
            }
            code.push(0x05); // add eax, mark
            code.extend(mark.to_le_bytes());
            code.extend(leave);
            code
        }

        impl Image {
            pub(super) fn new() -> Self {
                let size = (SITES.header + SITES.header_len).next_multiple_of(0x1_0000);
                assert_eq!(page_of(SITES.first_fit.rva), page_of(SITES.last_fit.rva));
                // SAFETY: address space of ours, and in it the pages named above.
                unsafe {
                    let base = VirtualAlloc(std::ptr::null(), size, MEM_RESERVE, PAGE_NOACCESS) as usize;
                    assert_ne!(base, 0, "no address space for the stand-in image");
                    for (at, bytes, code) in pages() {
                        let protect = if code { PAGE_EXECUTE_READWRITE } else { PAGE_READWRITE };
                        assert!(!VirtualAlloc((base + at) as *const _, bytes, MEM_COMMIT, protect).is_null());
                    }
                    let [free, first, last] = counters();
                    // add rsp, 20h; pop rsi; ret, and pop r13; pop r14; pop r15; ret.
                    let leave_alloc = [0x48, 0x83, 0xC4, 0x20, 0x5E, 0xC3];
                    let leave_free = [0x41, 0x5D, 0x41, 0x5E, 0x41, 0x5F, 0xC3];
                    for (f, code) in [
                        (SITES.free, body(&SITES.free, free, false, FREE_MARK, &leave_free)),
                        (SITES.first_fit, body(&SITES.first_fit, first, true, FIRST_MARK, &leave_alloc)),
                        (SITES.last_fit, body(&SITES.last_fit, last, true, LAST_MARK, &leave_alloc)),
                    ] {
                        std::ptr::copy_nonoverlapping(code.as_ptr(), (base + f.rva) as *mut u8, code.len());
                    }
                    Self { base, size }
                }
            }

            /// Every byte of the pages that are there.
            pub(super) fn bytes(&self) -> Vec<u8> {
                let mut all = Vec::new();
                for (at, bytes, _) in pages() {
                    // SAFETY: a page of ours, readable.
                    all.extend(unsafe { std::slice::from_raw_parts((self.base + at) as *const u8, bytes) });
                }
                all
            }

            /// How often the stand-in free, first fit and last fit ran.
            pub(super) fn runs(&self) -> [u32; 3] {
                // SAFETY: the counters in pages of ours.
                counters().map(|at| unsafe { ((self.base + at) as *const u32).read_volatile() })
            }

            /// # Safety
            /// `at` and the bytes after it lie in a page that is there.
            pub(super) unsafe fn write<T>(&self, at: usize, value: T) {
                // SAFETY: by contract.
                unsafe { ((self.base + at) as *mut T).write_unaligned(value) };
            }

            /// The pool's globals as the title's init leaves them for these nodes; `nodes` must stay
            /// where it is while the detours can run.
            pub(super) fn pool(&self, nodes: &[u8], first_free: u16, head: u16, sentinel: u16) {
                // SAFETY: the globals' page.
                unsafe {
                    self.write(SITES.count, (nodes.len() / NODE) as u32);
                    self.write(SITES.table, nodes.as_ptr() as usize);
                    self.write(SITES.first_free, first_free);
                    self.write(SITES.head, head);
                    self.write(SITES.sentinel, sentinel);
                }
            }

            pub(super) fn records(&self, records: &[u8]) {
                // SAFETY: the globals' page.
                unsafe {
                    self.write(SITES.records, records.as_ptr() as usize);
                    self.write(SITES.record_count, (records.len() / RECORD) as u32);
                }
            }

            pub(super) fn call_free(&self, owner: u64) -> u64 {
                // SAFETY: a function of ours with this signature, or the detour in its place.
                let f: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(self.base + SITES.free.rva) };
                f(owner)
            }

            pub(super) fn call_first_fit(&self, owner: u64, size: u64) -> u64 {
                // SAFETY: as above.
                let f: extern "system" fn(u64, u64) -> u64 = unsafe { std::mem::transmute(self.base + SITES.first_fit.rva) };
                f(owner, size)
            }

            pub(super) fn call_last_fit(&self, owner: u64, size: u64) -> u64 {
                // SAFETY: as above.
                let f: extern "system" fn(u64, u64) -> u64 = unsafe { std::mem::transmute(self.base + SITES.last_fit.rva) };
                f(owner, size)
            }
        }

        impl Drop for Image {
            fn drop(&mut self) {
                // SAFETY: the reservation made in `new`.
                unsafe { VirtualFree(self.base as *mut _, 0, MEM_RELEASE) };
            }
        }
    }

    #[cfg(windows)]
    use stand_in::{FIRST_MARK, FREE_MARK, Image, LAST_MARK};

    /// The install on a stand-in image of the build the table is for, with no dump folder.
    #[cfg(windows)]
    fn install_on(image: &Image, guard: Option<&str>, realloc_free: Option<&str>) -> Outcome {
        // SAFETY: the stand-in image, which no thread is running.
        unsafe { install_with(&SITES, BUILD, image.base, image.size, guard, realloc_free, None) }
    }

    /// Calls the stand-in function `site` (as [`sites`] counts them) with small arguments: what it
    /// returns when it is the stand-in's own still.
    #[cfg(windows)]
    fn call(image: &Image, site: usize) -> (u64, u32) {
        match site {
            0 => (image.call_free(9), 9 + FREE_MARK),
            1 => (image.call_first_fit(3, 4), 7 + FIRST_MARK),
            _ => (image.call_last_fit(1, 2), 3 + LAST_MARK),
        }
    }

    /// The places in [`Image::bytes`] of `f`'s first bytes, its page being at `page_at` there.
    #[cfg(windows)]
    fn entry_bytes(f: Function, page_at: usize) -> impl Iterator<Item = usize> {
        (0..f.entry.len()).map(move |i| page_at + (f.rva & 0xFFF) + i)
    }

    /// One byte of `site`'s first bytes is another one, each byte in turn: the install says which
    /// place differs and what it found, and writes nothing, neither there nor at the two that match.
    #[cfg(windows)]
    fn a_site_that_differs_leaves_the_image_untouched(site: usize) {
        let (name, f) = sites(&SITES)[site];
        for at in 0..f.entry.len() {
            let image = Image::new();
            // SAFETY: a byte of the function's entry, in a page that is there.
            unsafe { image.write(f.rva + at, f.entry[at] ^ 0xFF) };
            let before = image.bytes();
            let outcome = install_on(&image, None, None);
            let Outcome::Differs(list) = &outcome else {
                panic!("{name}, byte {at}: {outcome:?}");
            };
            let mut found = f.entry.to_vec();
            found[at] ^= 0xFF;
            assert_eq!(list, &[Mismatch { what: name, rva: f.rva, wanted: f.entry, found: Some(found) }]);
            assert_eq!(image.bytes(), before, "{name}, byte {at}: the image was written");
            assert_eq!(image.runs(), [0, 0, 0]);
            let lines = outcome.lines();
            assert_eq!(lines.len(), 1);
            assert!(lines[0].0, "not a warning: {lines:?}");
            assert!(lines[0].1.starts_with("veh pool: nothing placed, the title's code is as it was: "), "{lines:?}");
            assert!(lines[0].1.contains(&format!("{name} at title+{:#x} is ", f.rva)), "{lines:?}");
            // The two that match are the stand-in's own still (the third's first bytes are not code now).
            for other in (0..3).filter(|&other| other != site) {
                let (got, own) = call(&image, other);
                assert_eq!(got as u32, own, "{name}, byte {at}: function {other} is not the image's own");
            }
            assert_eq!(image.runs().iter().sum::<u32>(), 2);
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_free_that_differs_leaves_the_title_untouched() {
        a_site_that_differs_leaves_the_image_untouched(0);
    }

    #[cfg(windows)]
    #[test]
    fn a_first_fit_that_differs_leaves_the_title_untouched() {
        a_site_that_differs_leaves_the_image_untouched(1);
    }

    #[cfg(windows)]
    #[test]
    fn a_last_fit_that_differs_leaves_the_title_untouched() {
        a_site_that_differs_leaves_the_image_untouched(2);
    }

    #[cfg(windows)]
    #[test]
    fn every_place_that_differs_is_named_and_an_image_too_small_is_not_read() {
        let image = Image::new();
        // SAFETY: bytes of the functions' entries, in pages that are there.
        unsafe {
            image.write(SITES.free.rva, 0xE9u8);
            image.write(SITES.last_fit.rva + 4, 0x28u8);
        }
        let before = image.bytes();
        let Outcome::Differs(list) = install_on(&image, None, None) else {
            panic!("placed over code that differs");
        };
        assert_eq!(list.iter().map(|m| m.rva).collect::<Vec<_>>(), [SITES.free.rva, SITES.last_fit.rva]);
        assert_eq!(image.bytes(), before);

        // An image that ends before a place: that place is not read, and nothing is written.
        let whole = Image::new();
        let before = whole.bytes();
        for (size, outside) in [
            (0x1000, vec![SITES.free.rva, SITES.first_fit.rva, SITES.last_fit.rva, SITES.header]),
            (SITES.free.rva + 5, vec![SITES.free.rva, SITES.first_fit.rva, SITES.last_fit.rva, SITES.header]),
            (SITES.last_fit.rva + 5, vec![SITES.header]),
            (SITES.header + SITES.header_len - 1, vec![SITES.header]),
        ] {
            // SAFETY: the stand-in image, said to be shorter than it is.
            let outcome = unsafe { install_with(&SITES, BUILD, whole.base, size, None, None, None) };
            let Outcome::Differs(list) = outcome else {
                panic!("placed in an image of {size:#x} bytes");
            };
            assert_eq!(list.iter().map(|m| m.rva).collect::<Vec<_>>(), outside, "an image of {size:#x} bytes");
            assert!(list.iter().all(|m| m.found.is_none()));
            assert_eq!(whole.bytes(), before);
        }
    }

    /// The off value, and a build there is no table for: nothing is written. (The image holds the
    /// very bytes the detours want, so a detour placed by mistake would show.)
    #[cfg(windows)]
    #[test]
    fn the_off_value_and_another_build_touch_no_byte() {
        let image = Image::new();
        let before = image.bytes();
        for (guard, realloc_free) in [(Some("0"), None), (Some("off"), None), (Some(" 0 "), Some("0")), (Some("no"), Some("off")), (Some("false"), Some(""))] {
            assert_eq!(install_on(&image, guard, realloc_free), Outcome::Off, "{guard:?} {realloc_free:?}");
            assert_eq!(image.bytes(), before, "{guard:?} {realloc_free:?}: the image was written");
        }
        for other in ["", "b99f876b", "0000000000000000000000000000000000000000000000000000000000000000"] {
            // SAFETY: the stand-in image.
            let outcome = unsafe { install_with(&SITES, other, image.base, image.size, None, None, None) };
            assert_eq!(outcome, Outcome::OtherBuild, "{other:?}");
            assert_eq!(image.bytes(), before, "{other:?}: the image was written");
        }
        for site in 0..3 {
            let (got, own) = call(&image, site);
            assert_eq!(got as u32, own, "function {site} is not the image's own");
        }
        assert_eq!(image.runs(), [1, 1, 1]);
    }

    /// The whole of it on a stand-in image, once (the detours' state is the process's): all three
    /// go in over the bytes the table names and nowhere else; a sound pool's allocs and frees reach
    /// the title's functions with their own arguments; a walk that would not end does not reach
    /// them and gives 0; an alloc for a still-linked owner frees it first; the dump is written once.
    #[cfg(windows)]
    #[test]
    fn the_three_detours_guard_a_stand_in_image() {
        // Not freed: the detours' copies jump back into it for as long as the process lives.
        let image = std::mem::ManuallyDrop::new(Image::new());
        let dir = std::env::temp_dir().join(format!("cmac-vehfree-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _ = std::fs::remove_file(dir.join("stalls.log"));
        let before = image.bytes();
        // SAFETY: the stand-in image, which no thread is running.
        let outcome = unsafe { install_with(&SITES, BUILD, image.base, image.size, None, None, Some(dir.clone())) };
        assert_eq!(outcome, Outcome::Placed { placed: 3, failed: Vec::new(), realloc_free: true, implied: false });

        // Only the three entries changed: a jump of five bytes, and a trap over the free's sixth.
        let after = image.bytes();
        let changed: Vec<usize> = (0..after.len()).filter(|&i| after[i] != before[i]).collect();
        let allowed: Vec<usize> =
            entry_bytes(SITES.free, 0).chain(entry_bytes(SITES.first_fit, 0x1000)).chain(entry_bytes(SITES.last_fit, 0x1000)).collect();
        assert!(changed.iter().all(|i| allowed.contains(i)), "bytes changed outside the three entries: {changed:x?}");

        // A second time: the three begin with our jumps now, which is not the title's code, so
        // nothing is written over them.
        let found = |f: Function| after[entry_bytes(f, if f.rva == SITES.free.rva { 0 } else { 0x1000 }).next().unwrap()..][..f.entry.len()].to_vec();
        // SAFETY: as above.
        let again = unsafe { install_with(&SITES, BUILD, image.base, image.size, None, None, None) };
        assert_eq!(again, Outcome::Differs(sites(&SITES).map(|(what, f)| Mismatch { what, rva: f.rva, wanted: f.entry, found: Some(found(f)) }).to_vec()));
        assert_eq!(image.bytes(), after);
        for (page_at, f) in [(0, SITES.free), (0x1000, SITES.first_fit), (0x1000, SITES.last_fit)] {
            let at = page_at + (f.rva & 0xFFF);
            assert_eq!(after[at], 0xE9, "no jump at title+{:#x}", f.rva);
            assert!(after[at + 5..at + f.entry.len()].iter().all(|&b| b == 0xCC));
        }

        // Before the title made the pool: its functions run as they were.
        assert_eq!(image.call_first_fit(3, 10) as u32, 13 + FIRST_MARK);
        assert_eq!(image.call_last_fit(4, 10) as u32, 14 + LAST_MARK);
        assert_eq!(image.call_free(5) as u32, 5 + FREE_MARK);
        assert_eq!(image.runs(), [1, 1, 1]);

        // A sound pool: owners 0, 1, 2 hold 100 each of 1000 (four records).
        let mut sound = Model::new(4, 1000);
        for o in 0..3 {
            sound.alloc(o, 100).unwrap();
        }
        let nodes = sound.bytes();
        image.pool(&nodes, sound.first_free, sound.head, sound.sentinel);
        let mut records = vec![0u8; 4 * RECORD];
        records[12..14].copy_from_slice(&100u16.to_le_bytes());
        image.records(&records);
        assert_eq!(image.call_first_fit(5, 10) as u32, 15 + FIRST_MARK);
        assert_eq!(image.call_last_fit(5, 10) as u32, 15 + LAST_MARK);
        assert_eq!(image.call_free(1) as u32, 1 + FREE_MARK);
        assert_eq!(image.runs(), [2, 2, 2]);
        assert_eq!(REFUSED.load(Ordering::Relaxed), 0);
        assert_eq!(LINKED.load(Ordering::Relaxed), 0);
        assert!(!dir.join("stalls.log").exists());

        // An alloc for owner 0, which is still linked: freed first (the title's free runs), then
        // the alloc. Said, and dumped once.
        assert_eq!(image.call_first_fit(0, 50) as u32, 50 + FIRST_MARK);
        assert_eq!(image.runs(), [3, 3, 2]);
        assert_eq!(LINKED.load(Ordering::Relaxed), 1);
        let dump = std::fs::read_to_string(dir.join("stalls.log")).unwrap();
        assert!(dump.starts_with("veh pool dump (CMAC_VEH_FREELIST_GUARD): an alloc (first fit, sub_142626830) of 50 for owner node 0: offset=0 size=100"), "{dump}");
        assert!(dump.contains("record 0 (first buffer): nodes 0/0 sizes 100/0 refs 0 handles 0"), "{dump}");
        assert!(dump.contains("nodes=19 first_free=8 head=17 sentinel=18"), "{dump}");
        assert_eq!(REFUSED.load(Ordering::Relaxed), 0);

        // The free of an owner whose neighbour is past the table: not run, 0.
        let mut broken = Model::new(4, 1000);
        for o in 0..3 {
            broken.alloc(o, 100).unwrap();
        }
        broken.n(1).addr_next = 90;
        let nodes = broken.bytes();
        image.pool(&nodes, broken.first_free, broken.head, broken.sentinel);
        assert_eq!(image.call_free(1), 0);
        assert_eq!(image.runs(), [3, 3, 2]);
        assert_eq!(REFUSED.load(Ordering::Relaxed), 1);
        // And an alloc for that owner: its free-first is refused, so the alloc is not run either.
        assert_eq!(image.call_last_fit(1, 10), 0);
        assert_eq!(image.runs(), [3, 3, 2]);
        assert_eq!((REFUSED.load(Ordering::Relaxed), LINKED.load(Ordering::Relaxed)), (2, 2));

        // A free list that is a loop: neither fit is run, both give the title's "no room".
        let looped = looped();
        let nodes = looped.bytes();
        image.pool(&nodes, looped.first_free, looped.head, looped.sentinel);
        assert_eq!(image.call_first_fit(0, 11), 0);
        assert_eq!(image.call_last_fit(1, 11), 0);
        assert_eq!(image.runs(), [3, 3, 2]);
        assert_eq!(REFUSED.load(Ordering::Relaxed), 4);
        // With room in the loop the title's walk ends, and so it runs.
        assert_eq!(image.call_first_fit(0, 10) as u32, 10 + FIRST_MARK);
        assert_eq!(image.runs(), [3, 4, 2]);

        // The dumps: one for the still-linked owner, one for the first refused walk, no more.
        let dump = std::fs::read_to_string(dir.join("stalls.log")).unwrap();
        assert_eq!(dump.matches("veh pool dump (CMAC_VEH_FREELIST_GUARD)").count(), 2, "{dump}");
        assert!(dump.contains("the free of owner node 1 (sub_140AD5100): it would read node 90 (of 19) after node 1: "), "{dump}");
        let _ = std::fs::remove_dir_all(&dir);
        // The pool's nodes go away with this test: as before the title made it.
        // SAFETY: the globals' page.
        unsafe { image.write(SITES.table, 0usize) };
    }
}
