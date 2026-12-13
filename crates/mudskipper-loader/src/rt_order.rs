//! The order of the title's ray-tracing instances: told
//! (`MUD_RT_ORDER_PROBE`) and made stable (`MUD_RT_STABLE_ORDER`); each off
//! unless `1` (the decompile plan's R0.4 / R1.4, chapter 7 P1, 2026-12-12).
//!
//! What the title does (the title's executable 1.0.2.1, image offsets):
//!
//! - Per frame `rt_scene_fill` (+0x16ef290) calls `rt_scene_gather`
//!   (+0x3261fd0, its only caller) for each RT scene, the scene in `rcx`.
//!   The gather walks the scene's two entity lists, first the "current
//!   interior" one (count +0xac, entries at `[+0xb0]`) then the main one
//!   (count +0x9c, entries at `[+0xa0]`), and stops at the first entry
//!   whose entity is null. An entry is 24 bytes: the entity (+0), a flags
//!   qword (+8: LOD, level mask, ...), the mask and ID dword (+0x10) and one
//!   more (+0x14), pushed in that order by `rt_scene_add_entity` (+0x22c3e0,
//!   which returns nothing: no index of an entry is kept anywhere).
//! - Every array the instances come from (records, palette indices, per
//!   level counts, the instance rings, the instance fixup's input) is made
//!   in that one walk, in the lists' order. The lists are refilled every
//!   frame from the visibility scan's render-phase list and a hash set's
//!   iteration, so their order may change from frame to frame with the
//!   same entities: the top levels' instances then come in another order,
//!   every frame, standing still.
//!
//! The hook: the gather's entry (`push r15; push r14; push r13`, compared
//! with a longer window first) calls ours with the scene.
//! - `MUD_RT_ORDER_PROBE=1`: each gather hashes both lists as the title
//!   made them, in order (the sequence) and without it (a sum of each
//!   entry's hash: the multiset), and compares them with the scene's last
//!   gather; a line a second says, for the main scene and for all, how many
//!   gathers had another set of entries, the same set in another order, or
//!   both the same.
//! - `MUD_RT_STABLE_ORDER=1`: each list's entries before its first null
//!   entity are sorted in place by the entity's address, then the flags and
//!   the dwords (a sort with no allocation, on the title's thread): the same
//!   entities give the same order every frame. The decompile plan's risk,
//!   that the scan's order is a priority when caps drop instances, does not
//!   arise while no cap is reached (`MUD_RT_CAPS_LOG` said so). With the
//!   probe on as well, the line says the sort's time.
//!
//! Another build of the title, and nothing is hooked, and it says so.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};

use crate::frame_rate::Patched;
use crate::resolution::Site;

/// The gather's first instructions (the title's executable 1.0.2.1): the
/// eight pushes, `sub rsp, 6f8h` and the first saves of xmm15..xmm12.
pub const GATHER: Site = Site {
    at: 0x326_1fd0,
    what: "rt_scene_gather's entry (+0x3261fd0)",
    bytes: &[
        0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0xf8, 0x06, 0x00, 0x00, 0xc5,
        0x78, 0x29, 0xbc, 0x24, 0xe0, 0x06, 0x00, 0x00,
    ],
};

/// The bytes the hook moves into its thunk: `push r15; push r14; push r13`.
pub const PROLOGUE: usize = 6;

/// The walk's start, where it reads the two counts: `mov ebp, [rsi+0ach] ;
/// mov r15d, [rsi+9ch] ; add r15d, ebp`.
pub const COUNTS: Site = Site {
    at: 0x326_25eb,
    what: "the gather's two counts (+0x32625eb)",
    bytes: &[0x8b, 0xae, 0xac, 0x00, 0x00, 0x00, 0x44, 0x8b, 0xbe, 0x9c, 0x00, 0x00, 0x00, 0x41, 0x01, 0xef],
};

/// The walk's step: an index under +0xac reads `[rsi+0b0h]`, else
/// `[rsi+0a0h]` (`shl eax, 4` of the comparison), the entry 24 bytes
/// (`lea r14, [rdx+rdx*2]`, `mov rcx, [rdi+r14*8]`) and a null entity ends
/// the walk (`test rcx, rcx`).
pub const STEP: Site = Site {
    at: 0x326_26df,
    what: "the gather's step over the lists (+0x32626df)",
    bytes: &[
        0x41, 0x39, 0xed, 0x89, 0xe9, 0x44, 0x89, 0xea, 0x0f, 0x92, 0xc0, 0x41, 0x0f, 0x42, 0xca, 0xc1, 0xe0, 0x04, 0x29, 0xca,
        0x48, 0x8b, 0xbc, 0x06, 0xa0, 0x00, 0x00, 0x00, 0x4c, 0x8d, 0x34, 0x52, 0x4a, 0x8b, 0x0c, 0xf7, 0x48, 0x89, 0x8c, 0x24,
        0xa0, 0x00, 0x00, 0x00, 0x48, 0x85, 0xc9,
    ],
};

/// The scene's lists in the walk's order: (count, capacity, entries).
pub const LISTS: [(usize, usize, usize); 2] = [(0xac, 0xa8, 0xb0), (0x9c, 0x98, 0xa0)];

/// The RT scenes (image offsets): the array, a scene's bytes, and the main
/// scene's pointer.
pub const SCENES: usize = 0x840_a500;
pub const SCENE_BYTES: usize = 0x460;
pub const MAIN_SCENE: usize = 0x852_7dc8;

/// A list longer than this is taken to be no list (read wrong).
const MOST_ENTRIES: u32 = 1 << 20;

/// An entry, as the title lays it out: entity, flags, the two dwords.
pub type Entry = [u64; 3];

static BASE: AtomicUsize = AtomicUsize::new(0);
static PROBE: AtomicBool = AtomicBool::new(false);
static SORT: AtomicBool = AtomicBool::new(false);

/// What a gather's lists hash to: the sequence (`order`), and as
/// multisets (sums of each entry's own hash, so the order does not count)
/// of the entities alone, the entities with their flags, and whole entries;
/// and the bits set in any and in every entry's flags and dwords.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hashes {
    pub order: u64,
    pub entities: u64,
    pub flags: u64,
    pub full: u64,
    pub any_flags: u64,
    pub every_flags: u64,
    pub any_words: u64,
    pub every_words: u64,
}

/// [`Hashes`] of `lists` (each the entries the walk reads). Pure.
pub fn hashes(lists: &[&[Entry]]) -> Hashes {
    let mut h = Hashes { order: 0xcbf2_9ce4_8422_2325, every_flags: u64::MAX, every_words: u64::MAX, ..Hashes::default() };
    for (i, list) in lists.iter().enumerate() {
        // (Which list an entry is in counts: the interior's come first.)
        let l = i as u64 + 1;
        h.order = mix(h.order ^ l);
        for e in *list {
            let entity = mix(e[0] ^ l);
            let flags = mix(entity ^ mix(e[1]));
            let full = mix(flags ^ mix(e[2] ^ 0x5bd1_e995));
            h.order = mix(h.order ^ full);
            h.entities = h.entities.wrapping_add(entity);
            h.flags = h.flags.wrapping_add(flags);
            h.full = h.full.wrapping_add(full);
            h.any_flags |= e[1];
            h.every_flags &= e[1];
            h.any_words |= e[2];
            h.every_words &= e[2];
        }
    }
    h
}

/// What changed between a scene's gathers `was` and `now`: the entities
/// (0), their flags (1), the dwords (2), the order alone (3), nothing (4);
/// and the bits of the flags and of the dwords that changed in any or in
/// every entry. Pure.
pub fn change(was: &Hashes, now: &Hashes) -> (usize, u64, u64) {
    let kind = if was.entities != now.entities {
        0
    } else if was.flags != now.flags {
        1
    } else if was.full != now.full {
        2
    } else if was.order != now.order {
        3
    } else {
        4
    };
    let flags = (was.any_flags ^ now.any_flags) | (was.every_flags ^ now.every_flags);
    let words = (was.any_words ^ now.any_words) | (was.every_words ^ now.every_words);
    (kind, flags, words)
}

/// A 64-bit finaliser (splitmix64's).
fn mix(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// The entries the walk reads of `list`: those before the first null entity.
pub fn walked(list: &[Entry]) -> usize {
    list.iter().position(|e| e[0] == 0).unwrap_or(list.len())
}

/// Sorts the entries the walk reads in place, by entity, flags, then the
/// dwords; those after a null entity stay where they are (the walk never
/// reads them). No allocation.
pub fn stable_order(list: &mut [Entry]) {
    let n = walked(list);
    list[..n].sort_unstable();
}

/// A scene's last hashes (the title's order, and after our sort).
struct Scene {
    last: std::sync::Mutex<Option<(Hashes, u64)>>,
}

/// What a line says: gathers by what changed since the scene's last
/// ([`change`]'s kinds), the most entries, the sort's microseconds and its
/// most, gathers whose order after our sort changed with the same entries,
/// and the bits of the flags and dwords seen changing.
struct Counts {
    gathers: AtomicU64,
    kinds: [AtomicU64; 5],
    most: AtomicU64,
    sort_us: AtomicU64,
    sort_most_us: AtomicU64,
    sorted_moved: AtomicU64,
    flag_bits: AtomicU64,
    word_bits: AtomicU64,
}

impl Counts {
    const fn new() -> Counts {
        Counts {
            gathers: AtomicU64::new(0),
            kinds: [const { AtomicU64::new(0) }; 5],
            most: AtomicU64::new(0),
            sort_us: AtomicU64::new(0),
            sort_most_us: AtomicU64::new(0),
            sorted_moved: AtomicU64::new(0),
            flag_bits: AtomicU64::new(0),
            word_bits: AtomicU64::new(0),
        }
    }

    fn take(&self) -> [u64; 12] {
        let k = self.kinds.each_ref().map(|a| a.swap(0, Relaxed));
        [
            self.gathers.swap(0, Relaxed),
            k[0],
            k[1],
            k[2],
            k[3],
            k[4],
            self.most.swap(0, Relaxed),
            self.sort_us.swap(0, Relaxed),
            self.sort_most_us.swap(0, Relaxed),
            self.sorted_moved.swap(0, Relaxed),
            self.flag_bits.swap(0, Relaxed),
            self.word_bits.swap(0, Relaxed),
        ]
    }
}

/// Scenes told apart by their place in the array (the rest share the last).
const SLOTS: usize = 16;
static SCENES_SEEN: [Scene; SLOTS] = [const { Scene { last: std::sync::Mutex::new(None) } }; SLOTS];
/// The main scene's counts, and every scene's.
static MAIN: Counts = Counts::new();
static ALL: Counts = Counts::new();

/// Milliseconds since the first gather, and the last line's.
fn now_ms() -> u64 {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    EPOCH.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}
static LAST_LINE: AtomicU64 = AtomicU64::new(0);

/// What a gather of the scene in `slot` saw against its last ([`change`];
/// `None` for its first), and whether the order after our sort (`sorted`,
/// its sequence hash; 0 without the sort) moved with the same entries.
fn note(slot: usize, now: Hashes, sorted: u64) -> Option<((usize, u64, u64), bool)> {
    let mut last = SCENES_SEEN[slot.min(SLOTS - 1)].last.lock().unwrap_or_else(|e| e.into_inner());
    let was = last.replace((now, sorted))?;
    let c = change(&was.0, &now);
    let same_entries = c.0 >= 3;
    Some((c, same_entries && sorted != 0 && was.1 != sorted))
}

/// A line a second ([`PROBE`]).
fn line_if_due() {
    let now = now_ms();
    let last = LAST_LINE.load(Relaxed);
    if now.saturating_sub(last) < 1000 || LAST_LINE.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let [mg, me, mf, mw, mo, ms, mmost, mus, mmax, mmoved, mflags, mwords] = MAIN.take();
    let [ag, ae, af, aw, ao, asame, amost, _, _, amoved, _, _] = ALL.take();
    let sort = if SORT.load(Relaxed) {
        format!(
            "; sorted (MUD_RT_STABLE_ORDER): {:.0} us a gather of the main scene (most {mmax}); after the sort the order moved with \
             the same entries {mmoved} (all scenes {amoved})",
            mus as f64 / mg.max(1) as f64,
        )
    } else {
        String::new()
    };
    tracing::info!(
        "RT order (MUD_RT_ORDER_PROBE): main scene {mg} gathers, as the title made the lists: other entities {me}, the same entities \
         with other flags {mf}, other dwords alone {mw}, the same entries in another order {mo}, the same {ms}; flag bits seen \
         changing {mflags:#018x}, dword bits {mwords:#018x}; entries at most {mmost}; all scenes {ag} gathers: other entities {ae}, \
         flags {af}, dwords {aw}, order {ao}, the same {asame}, entries at most {amost}{sort}"
    );
}

/// The hook's routine, on the title's thread at the gather's entry.
#[cfg(windows)]
unsafe extern "C" fn gather_entered(regs: *mut crate::callhook::Regs) {
    let (probe, sort) = (PROBE.load(Relaxed), SORT.load(Relaxed));
    // SAFETY: the thunk's saved registers: the gather's argument.
    let scene = unsafe { (*regs).rcx } as usize;
    let base = BASE.load(Relaxed);
    if scene == 0 || base == 0 || !(probe || sort) {
        return;
    }
    // The two lists as the walk reads them (a count past its capacity or
    // huge, or no entries: none).
    let mut lists: [&mut [Entry]; 2] = [&mut [], &mut []];
    for (list, &(count, cap, at)) in lists.iter_mut().zip(&LISTS) {
        // SAFETY: the scene the title hands its gather: its fields are
        // plain words at these offsets (the sites compared at the hook).
        let (n, capacity, entries) =
            unsafe { (((scene + count) as *const u32).read(), ((scene + cap) as *const u32).read(), ((scene + at) as *const u64).read()) };
        if n == 0 || n > capacity || n > MOST_ENTRIES || entries == 0 || !(entries as usize).is_multiple_of(8) {
            continue;
        }
        // SAFETY: the title's array of `n` 24-byte entries, which nothing
        // else touches while its gather runs (it runs next, on this thread).
        *list = unsafe { std::slice::from_raw_parts_mut(entries as *mut Entry, n as usize) };
    }
    let entries = (walked(lists[0]) + walked(lists[1])) as u64;
    // The title's own order first (the probe), then ours (the sort).
    let title = probe.then(|| {
        let [a, b] = &lists;
        hashes(&[&a[..walked(a)], &b[..walked(b)]])
    });
    let mut us = 0;
    if sort {
        let began = probe.then(std::time::Instant::now);
        for list in &mut lists {
            stable_order(list);
        }
        us = began.map_or(0, |b| b.elapsed().as_micros() as u64);
    }
    if let Some(title) = title {
        let sorted = if sort {
            let [a, b] = &lists;
            hashes(&[&a[..walked(a)], &b[..walked(b)]]).order
        } else {
            0
        };
        let slot = scene.checked_sub(base + SCENES).map_or(SLOTS - 1, |d| d / SCENE_BYTES);
        let seen = note(slot, title, sorted);
        // SAFETY: an image global, a pointer (read only).
        let main = unsafe { ((base + MAIN_SCENE) as *const usize).read() } == scene;
        for c in std::iter::once(&ALL).chain(main.then_some(&MAIN)) {
            c.gathers.fetch_add(1, Relaxed);
            c.most.fetch_max(entries, Relaxed);
            c.sort_us.fetch_add(us, Relaxed);
            c.sort_most_us.fetch_max(us, Relaxed);
            if let Some(((kind, flags, words), moved)) = seen {
                c.kinds[kind].fetch_add(1, Relaxed);
                c.sorted_moved.fetch_add(u64::from(moved), Relaxed);
                c.flag_bits.fetch_or(flags, Relaxed);
                c.word_bits.fetch_or(words, Relaxed);
            }
        }
    }
    if probe {
        line_if_due();
    }
}

/// Whether `name` is `1` (or `on`).
fn asked(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| matches!(v.trim(), "1" | "on"))
}

/// Hooks the gather's entry if `MUD_RT_ORDER_PROBE` or `MUD_RT_STABLE_ORDER`
/// asks.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread runs its
/// code yet.
#[cfg(windows)]
pub unsafe fn apply_asked(base: usize, size: usize) {
    // `MUD_RT_STABLE_ORDER`: off unless set to something other than `0` or
    // `off` (`1` turns it on). Mud's merge (a5094fe) made it on by default;
    // off by default again since 2026-12-12 at the user's word ("set those for
    // default values for those switches on amd side": `MUD_RT_STABLE_ORDER=0`).
    // (On by default again since 2026-12-13 at the user's word ("ok make those default"): with it off the RT shadows flickered and went dark; `0` or `off` turns it off.)
    let sort = std::env::var("MUD_RT_STABLE_ORDER").map_or(true, |v| !matches!(v.trim(), "0" | "off"));
    let probe = asked("MUD_RT_ORDER_PROBE");
    if !probe && !sort {
        return;
    }
    let mut done = Patched::Done;
    for site in [&GATHER, &COUNTS, &STEP] {
        // SAFETY: the caller's promise.
        let found = unsafe { crate::resolution::matches(base, size, site) };
        if found != Patched::Done {
            tracing::warn!(site = site.what, "RT order: not hooked, the title's bytes there are not the ones expected (another build?)");
            done = found;
            break;
        }
    }
    if done == Patched::Done {
        BASE.store(base, Relaxed);
        PROBE.store(probe, Relaxed);
        SORT.store(sort, Relaxed);
        // SAFETY: compared just now; nothing runs the image yet, and no code
        // jumps into the function's first instructions.
        if let Err(e) = unsafe { crate::callhook::hook_entry(base + GATHER.at, &GATHER.bytes[..PROLOGUE], gather_entered) } {
            tracing::warn!(%e, "RT order: hook not made");
            done = Patched::Failed("hook not made");
        }
    }
    if done == Patched::Done {
        tracing::warn!(
            probe,
            sort,
            "RT order: rt_scene_gather hooked at title+0x3261fd0: its entity lists' order told a second (MUD_RT_ORDER_PROBE) \
             and/or sorted by entity (MUD_RT_STABLE_ORDER)"
        );
    }
    println!("RT order (MUD_RT_ORDER_PROBE={probe}, MUD_RT_STABLE_ORDER={sort}): {done:?}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sites_hold_what_the_walk_reads() {
        // The two counts, then the entries' base by the list.
        assert_eq!(u32::from_le_bytes(COUNTS.bytes[2..6].try_into().unwrap()) as usize, LISTS[0].0);
        assert_eq!(u32::from_le_bytes(COUNTS.bytes[9..13].try_into().unwrap()) as usize, LISTS[1].0);
        // `mov rdi, [rsi+rax+0a0h]` with rax 16 for the first list.
        assert_eq!(u32::from_le_bytes(STEP.bytes[24..28].try_into().unwrap()) as usize, LISTS[1].2);
        assert_eq!(LISTS[1].2 + 16, LISTS[0].2);
        assert_eq!(&STEP.bytes[16..18], &[0xe0, 0x04], "shl eax, 4");
        assert_eq!(&STEP.bytes[28..32], &[0x4c, 0x8d, 0x34, 0x52], "lea r14, [rdx+rdx*2]: 24-byte entries");
        assert_eq!(&GATHER.bytes[..PROLOGUE], &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55]);
        assert_eq!(std::mem::size_of::<Entry>(), 24);
    }

    #[test]
    fn the_set_hash_ignores_the_order_and_the_order_hash_does_not() {
        let a: Vec<Entry> = vec![[0x100, 1, 2], [0x200, 3, 4], [0x300, 5, 6]];
        let b: Vec<Entry> = vec![[0x300, 5, 6], [0x100, 1, 2], [0x200, 3, 4]];
        let (ha, hb) = (hashes(&[&[], &a]), hashes(&[&[], &b]));
        assert_eq!((ha.entities, ha.flags, ha.full), (hb.entities, hb.flags, hb.full));
        assert_ne!(ha.order, hb.order);
        assert_eq!(change(&ha, &hb).0, 3, "the same entries in another order");
        // Another dword, other flags, another entity, or one in the other
        // list: told apart.
        let w: Vec<Entry> = vec![[0x100, 1, 2], [0x200, 3, 4], [0x300, 5, 7]];
        assert_eq!(change(&ha, &hashes(&[&[], &w])).0, 2);
        let f: Vec<Entry> = vec![[0x100, 1, 2], [0x200, 3 | 1 << 40, 4], [0x300, 5, 6]];
        let (kind, flags, words) = change(&ha, &hashes(&[&[], &f]));
        assert_eq!((kind, flags & 1 << 40, words), (1, 1 << 40, 0));
        let e: Vec<Entry> = vec![[0x100, 1, 2], [0x200, 3, 4], [0x400, 5, 6]];
        assert_eq!(change(&ha, &hashes(&[&[], &e])).0, 0);
        assert_eq!(change(&ha, &hashes(&[&a[..1], &a[1..]])).0, 0);
        assert_eq!(change(&ha, &ha).0, 4);
    }

    #[test]
    fn the_sort_orders_what_the_walk_reads_and_leaves_the_rest() {
        let mut list: Vec<Entry> = vec![[0x300, 0, 0], [0x100, 9, 0], [0x100, 2, 0], [0x200, 0, 0], [0, 0, 0], [0x50, 0, 0]];
        stable_order(&mut list);
        assert_eq!(list, vec![[0x100, 2, 0], [0x100, 9, 0], [0x200, 0, 0], [0x300, 0, 0], [0, 0, 0], [0x50, 0, 0]]);
        // Two orders of the same entries come out the same.
        let mut x: Vec<Entry> = vec![[3, 0, 0], [1, 0, 0], [2, 0, 0]];
        let mut y: Vec<Entry> = vec![[2, 0, 0], [3, 0, 0], [1, 0, 0]];
        stable_order(&mut x);
        stable_order(&mut y);
        assert_eq!(x, y);
        let mut empty: Vec<Entry> = Vec::new();
        stable_order(&mut empty);
        assert_eq!(walked(&[[0, 1, 1]]), 0);
    }

    #[test]
    fn changes_are_told_apart() {
        // A slot of its own (the tests share the statics).
        let slot = SLOTS - 2;
        let a = hashes(&[&[], &[[1, 0, 0], [2, 0, 0]]]);
        let b = hashes(&[&[], &[[2, 0, 0], [1, 0, 0]]]);
        assert_eq!(note(slot, a, 7), None, "the first look compares with nothing");
        assert_eq!(note(slot, a, 7).map(|n| (n.0.0, n.1)), Some((4, false)));
        assert_eq!(note(slot, b, 7).map(|n| (n.0.0, n.1)), Some((3, false)), "another order, the same after the sort");
        assert_eq!(note(slot, b, 8).map(|n| (n.0.0, n.1)), Some((4, true)), "the sorted order moved: told");
    }
}
