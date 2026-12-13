//! `MUD_SLOT_CAUSES=1` (diagnostic; off unless set; release builds too):
//! the decompile plan's R0.6 (chapter 10 P1). Every write of a view heap
//! slot whose record was a texture's view is put in a class by what the
//! title did (chapter 10, "streaming swaps"):
//!
//! - **null**: the title's own null view copied in (`CopyDescriptorsSimple`
//!   from one of the five null shader views it made at device init, read once
//!   from image +0x75e7540..+0x75e7560, or a view of no resource): nothing of
//!   the texture is resident (`FUN_14555eb70`), black on the console too;
//! - **clamp**: the same memory and resource, only the level range changed
//!   (`FUN_144ecc510`: a lowering in place);
//! - **move**: the same resource description at a new address (a raise or a
//!   move at retire, `FUN_1443c4bf0`, once its DirectStorage batch is done);
//! - **new**: any other view;
//! - **freed**: the free list's link written into the slot's first word
//!   (`FUN_140108670`), seen when the slot is next read: only that word
//!   changed, to an index under the free list's count or to 0xFFFFFFFF.
//!
//! Each 5 s, per class: writes a second, how many slots showed their new
//! texture at once, kept showing the previous one, or showed a null view or
//! the stand-in (then, or later while they waited), and the wait from the
//! write to the new texture shown (mean and 99th percentile, ms). For moves,
//! also the time from the last DirectStorage batch done before them to their
//! write (a lower bound of their batch's: the title retires every batch it
//! finds done at its end of frame). For freed slots, how many a draw read.
//! The first 8 writes of each class that went null or to the stand-in are said one by one
//! (slot, class, the views, a title default's name if the slot is one:
//! `MUD_DEFAULT_SLOTS`). Kept apart from `super` (its file stays under the
//! size the asset policy allows).

use super::*;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// What a write of a slot that held a texture's view did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cause {
    Null = 0,
    Clamp = 1,
    Move = 2,
    New = 3,
    Freed = 4,
}

const NAMES: [&str; 5] = ["null", "clamp", "move", "new", "freed"];

/// `MUD_SLOT_CAUSES`, read once.
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_SLOT_CAUSES"))
}

/// The word of a shader view's description (its 10 first words) that holds
/// the level clamp, by its dimension (1D, 3D and cubes 6; 2D 7; 1D arrays
/// and cube arrays 8; 2D arrays 9); none for buffers and multisampled views.
fn clamp_word(dimension: u32) -> Option<usize> {
    match dimension {
        2 | 8 | 9 => Some(6),
        4 => Some(7),
        3 | 10 => Some(8),
        5 => Some(9),
        _ => None,
    }
}

/// Whether two shader view descriptions (their first 10 words) differ, and
/// only in the level range: the most detailed level (word 4), the levels
/// (5) and the clamp. Pure.
fn words_but_levels(a: &[u32], b: &[u32]) -> bool {
    if a.len() != b.len() || a.len() < 6 || a[..4] != b[..4] || a == b {
        return false;
    }
    let Some(clamp) = clamp_word(a[1]) else {
        return false;
    };
    (4..a.len()).all(|k| k == 4 || k == 5 || k == clamp || a[k] == b[k])
}

/// Whether views `a` and `b` are of the same resource at the same memory
/// (placed: the same address and resource words; objects: the same one)
/// and differ only in their level range. Pure.
pub(super) fn levels_only(a: &View, b: &View) -> bool {
    match (a, b) {
        (View::Placed(false, ra, da), View::Placed(false, rb, db)) => {
            ra[0] != 1
                && ra[0] == rb[0]
                && ra[2..13] == rb[2..13]
                && da[10..] == db[10..]
                && placed_address(da) != 0
                && words_but_levels(&da[..10], &db[..10])
        }
        (View::Shader(x, Some(da)), View::Shader(y, Some(db))) => {
            x == y && *x != 0 && words_but_levels(da, db)
        }
        _ => false,
    }
}

/// The class of a write of a slot that held `old` (a texture's view) with
/// `new` (`None`: no view of ours), `null_source`: copied from one of the
/// title's null views. Pure.
pub(super) fn classify(old: &View, new: Option<&View>, null_source: bool) -> Cause {
    if null_source || matches!(new, Some(View::Shader(0, _))) {
        return Cause::Null;
    }
    let Some(new) = new else {
        return Cause::New;
    };
    if levels_only(old, new) {
        return Cause::Clamp;
    }
    match (old, new) {
        (View::Placed(false, a, from), View::Placed(false, b, to))
            if a[0] != 1
                && a[0] == b[0]
                && a[2..13] == b[2..13]
                && from[..2] == to[..2]
                && placed_address(from) != placed_address(to)
                && placed_address(to) != 0 =>
        {
            Cause::Move
        }
        _ => Cause::New,
    }
}

/// Whether the record `words` a slot holds now, where it was made from the
/// record `shown`, is that record with only its first word changed to a link
/// of the title's free list of slots (an index under `count`, or 0xFFFFFFFF
/// for none; with no count known, an index under 2^20). Pure.
pub(super) fn freed_link(words: [u32; 3], shown: u64, count: Option<u32>) -> bool {
    let [tag, i, generation] = words;
    shown != 0
        && tag != VIEW_TAG
        && (u64::from(generation) << 32 | u64::from(i)) == shown
        && (tag == u32::MAX || tag < count.unwrap_or(1 << 20))
}

/// The value at `p` percent of `samples`, sorted here. Pure but for the sort.
fn percentile(samples: &mut [u32], p: usize) -> u32 {
    if samples.is_empty() {
        return 0;
    }
    samples.sort_unstable();
    samples[((samples.len() - 1) * p / 100).min(samples.len() - 1)]
}

/// A class's counts over a window.
#[derive(Default)]
struct Class {
    writes: u64,
    at_once: u64,
    kept: u64,
    null: u64,
    standin: u64,
    /// Null or the stand-in later, while the slot waited.
    later: u64,
    /// Written again before their texture was shown.
    again: u64,
    /// Freed: read by a draw.
    drawn: u64,
    /// Writes of slots a table read lately: the draw that reads such a
    /// slot makes it, so what it shows meanwhile is not counted (in the
    /// walk of 2026-12-11 23:39, 25,000 to 40,000 "new" a second).
    tabled: u64,
    /// Writes of a slot freed and taken again (its record a free-list link).
    recycled: u64,
    /// From the write to the texture shown, ms (at most 2^16 a window).
    waits: Vec<u32>,
}

/// A write whose texture is not shown yet.
struct Pending {
    cause: Cause,
    key: u64,
    at: u64,
    /// The outcome at the write was counted.
    told: bool,
    /// It showed a null view or the stand-in.
    blank: bool,
}

#[derive(Default)]
struct State {
    since: u64,
    classes: [Class; 5],
    pending: std::collections::HashMap<(usize, u32), Pending>,
    /// Moves: ms from the last batch done to the write.
    after_batch: Vec<u32>,
    /// Nulls copied from a null view's handle (the others: views of no
    /// resource).
    null_by_handle: u64,
    /// Slots said one by one, by class.
    said: [u32; 5],
}

static STATE: std::sync::LazyLock<Mutex<State>> = std::sync::LazyLock::new(Mutex::default);

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// When a DirectStorage status entry was last written (ms; 0: none yet).
static BATCH_DONE: AtomicU64 = AtomicU64::new(0);

/// A DirectStorage status entry was written: a batch is done.
pub(crate) fn batch_done() {
    if on() {
        BATCH_DONE.store(crate::host::now_ms().max(1), Relaxed);
    }
}

/// `n` little-endian bytes of title memory at `at` as a number, if there.
fn read_le(at: usize, n: usize) -> Option<u64> {
    let mut bytes = [0u8; 8];
    (at != 0 && n <= 8 && crate::host::read_there(at as *const u8, &mut bytes[..n]) == n)
        .then(|| u64::from_le_bytes(bytes))
}

/// The handles of the title's five null shader views (1D, 2D, cube, 3D,
/// buffer), from image +0x75e7540; zeros until the title has made them all.
fn null_sources() -> [u64; 5] {
    static KNOWN: std::sync::OnceLock<[u64; 5]> = std::sync::OnceLock::new();
    if let Some(known) = KNOWN.get() {
        return *known;
    }
    let Some(base) = crate::titlecalls::image_base() else {
        return [0; 5];
    };
    let handles: [u64; 5] =
        std::array::from_fn(|k| read_le(base + 0x75e_7540 + 8 * k, 8).unwrap_or(0));
    if handles.iter().all(|&h| h != 0) && KNOWN.set(handles).is_ok() {
        tracing::info!(
            handles = ?handles.map(|h| format!("{h:#x}")),
            "the title's null shader views (1D, 2D, cube, 3D, buffer), from image +0x75e7540 (MUD_SLOT_CAUSES)"
        );
    }
    handles
}

/// The title's free list's count of slots (image +0xa94393c plus
/// +0xa943940), once read.
pub(super) fn free_count() -> Option<u32> {
    static KNOWN: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    if let Some(&n) = KNOWN.get() {
        return Some(n);
    }
    let base = crate::titlecalls::image_base()?;
    let n = read_le(base + 0xa94_393c, 4)?.wrapping_add(read_le(base + 0xa94_3940, 4)?) as u32;
    (n != 0 && n < 1 << 22).then(|| *KNOWN.get_or_init(|| n))
}

/// A view, in short, for the lines.
fn brief(view: Option<&View>) -> String {
    match view {
        Some(View::Placed(false, r, d)) => format!(
            "placed {:#x} format {} dim {} {}x{} levels {}..+{}",
            placed_address(d),
            d[0],
            d[1],
            r[4],
            r[6],
            d[4],
            d[5] as i32
        ),
        Some(View::Shader(0, _)) => "null view".to_owned(),
        Some(View::Shader(r, d)) => format!(
            "object {r:#x} format {:?} dim {:?}",
            d.map(|d| d[0]),
            d.map(|d| d[1])
        ),
        Some(other) => format!("{other:?}").chars().take(60).collect(),
        None => "no view of ours".to_owned(),
    }
}

impl HostHeap {
    /// The title wrote slot `index` (its record at `handle`), which held the
    /// record `before`, copying it from `source` (0: a view made there):
    /// classed if `before` was a texture's view and the record changed.
    /// Called before the slot is made ([`HostHeap::cause_outcome`] after).
    pub(crate) fn cause_noted(
        &self,
        index: u32,
        handle: u64,
        before: [u32; 3],
        source: u64,
    ) -> Option<(Cause, u64)> {
        let [tag, i, generation] = before;
        // (A slot freed since its view was written holds the free list's
        // link in its first word, the record's words after it: classed
        // against that view all the same.)
        let linked = tag == u32::MAX || tag < free_count().unwrap_or(1 << 20);
        if self.sampler || (tag != VIEW_TAG && !linked) {
            return None;
        }
        let old = view_at(i, generation).filter(is_texture_view)?;
        // SAFETY: a descriptor slot of the title's heap.
        let now = unsafe { (handle as *const [u32; 3]).read_unaligned() };
        if now == before {
            return None;
        }
        let key = record_key(handle);
        let new = (key != 0)
            .then(|| view_at(key as u32, (key >> 32) as u32))
            .flatten();
        let by_handle = source != 0 && null_sources().contains(&source);
        // (A slot given to a buffer's view now: no texture of its shows black.)
        if !by_handle && new.as_ref().is_some_and(|v| !is_texture_view(v) && !matches!(v, View::Shader(0, _))) {
            return None;
        }
        // (A slot freed and taken again, the free list's link still in its
        // first word: another texture, whatever its description; the
        // title's first residency of a streamed one makes its texture so,
        // before its bytes land, in the slot the last one freed: walk of
        // 2026-12-12 00:37, "moves" no mover told.)
        let recycled = tag != VIEW_TAG;
        let cause = match classify(&old, new.as_ref(), by_handle) {
            Cause::Clamp | Cause::Move if recycled => Cause::New,
            cause => cause,
        };
        let ms = crate::host::now_ms();
        let own = std::ptr::from_ref(self) as usize;
        let tabled = self.tabled_lately(index, crate::frame::current());
        let mut state = state();
        if state.since == 0 {
            state.since = ms;
        }
        state.null_by_handle += u64::from(by_handle);
        if tabled {
            state.classes[cause as usize].tabled += 1;
            if let Some(was) = state.pending.remove(&(own, index)) {
                state.classes[was.cause as usize].again += 1;
            }
            return None;
        }
        state.classes[cause as usize].writes += 1;
        state.classes[cause as usize].recycled += u64::from(recycled);
        if cause == Cause::Move {
            let batch = BATCH_DONE.load(Relaxed);
            if batch != 0 && state.after_batch.len() < 1 << 16 {
                state.after_batch.push(ms.saturating_sub(batch) as u32);
            }
        }
        let was = state.pending.insert(
            (own, index),
            Pending {
                cause,
                key,
                at: ms,
                told: false,
                blank: false,
            },
        );
        if let Some(was) = was {
            state.classes[was.cause as usize].again += 1;
        }
        Some((cause, key))
    }

    /// After slot `index` was made for the write [`HostHeap::cause_noted`]
    /// classed (`cause`, its record `key`): shown at once, kept showing the
    /// previous record, or null or the stand-in.
    pub(crate) fn cause_outcome(&self, index: u32, (cause, key): (Cause, u64)) {
        let made = self.made.get(index).unwrap_or(0);
        let standin = made == 0 && self.shows_standin(index);
        let own = std::ptr::from_ref(self) as usize;
        let mut state = state();
        let state = &mut *state;
        let class = &mut state.classes[cause as usize];
        let pending = state
            .pending
            .get_mut(&(own, index))
            .filter(|p| p.key == key);
        if made == key {
            class.at_once += 1;
            // (Shown now, unless `shown_now` took it already.)
            if pending.is_some() {
                state.pending.remove(&(own, index));
                if class.waits.len() < 1 << 16 {
                    class.waits.push(0);
                }
            }
            return;
        }
        if made != 0 {
            class.kept += 1;
            if let Some(p) = pending {
                p.told = true;
            }
            return;
        }
        if standin {
            class.standin += 1;
        } else {
            class.null += 1;
        }
        if let Some(p) = pending {
            p.told = true;
            p.blank = true;
        }
        if cause != Cause::Null && state.said[cause as usize] < 8 {
            state.said[cause as usize] += 1;
            tracing::warn!(
                slot = index,
                cause = NAMES[cause as usize],
                shows = if standin {
                    "the stand-in"
                } else {
                    "a null view"
                },
                new = brief(view_at(key as u32, (key >> 32) as u32).as_ref()).as_str(),
                title_default = super::default_slots::name(index).unwrap_or("-"),
                frame = crate::frame::current(),
                "a slot that held a texture's view was written and shows no texture now (MUD_SLOT_CAUSES)"
            );
        }
    }

    /// Whether slot `index` holds one of the gray stand-ins.
    fn shows_standin(&self, index: u32) -> bool {
        use windows::core::Interface;
        let raw = self
            .kept
            .get(index as usize)
            .map_or(std::ptr::null_mut(), |p| {
                p.load(std::sync::atomic::Ordering::Acquire)
            });
        !raw.is_null()
            && NEUTRALS
                .iter()
                .filter_map(|n| n.get().and_then(Option::as_ref))
                .any(|n| n.as_raw() == raw)
    }

    /// [`HostHeap::shown_now`]: slot `index` shows the texture of the record
    /// it is made from now: the wait of a write classed for it ends (and the
    /// level range a `MUD_LEVEL_VIEW_SWAP` clamp showed is the title's now).
    pub(super) fn cause_shown(&self, index: u32) {
        self.level_swap_shown(index);
        self.clamp_other_shown(index);
        self.level_move_shown(index);
        if !on() {
            return;
        }
        let made = self.made.get(index).unwrap_or(0);
        let own = std::ptr::from_ref(self) as usize;
        let mut state = state();
        if state
            .pending
            .get(&(own, index))
            .is_none_or(|p| p.key != made)
        {
            return;
        }
        if let Some(p) = state.pending.remove(&(own, index)) {
            let waits = &mut state.classes[p.cause as usize].waits;
            if waits.len() < 1 << 16 {
                waits.push(crate::host::now_ms().saturating_sub(p.at) as u32);
            }
        }
    }

    /// [`HostHeap::neutral_given`]: slot `index` was given the stand-in or a
    /// null view; a write classed for it that waits showed no texture.
    pub(super) fn cause_blanked(&self, index: u32) {
        if !on() {
            return;
        }
        let own = std::ptr::from_ref(self) as usize;
        let mut state = state();
        let state = &mut *state;
        if let Some(p) = state.pending.get_mut(&(own, index))
            && !p.blank
        {
            p.blank = true;
            if p.told {
                state.classes[p.cause as usize].later += 1;
            }
        }
    }

    /// [`HostHeap::mirror`] found a record that is no view of ours (`words`)
    /// in slot `index`, made from `shown`, and makes it null: a freed slot's
    /// link (or another record); `drawn`: a draw reads it.
    pub(super) fn cause_unviewed(&self, index: u32, words: [u32; 3], shown: u64, drawn: bool, kept: bool) {
        if !on() || self.sampler || !texture_shown(shown) {
            return;
        }
        let cause = if freed_link(words, shown, free_count()) {
            Cause::Freed
        } else {
            Cause::New
        };
        let own = std::ptr::from_ref(self) as usize;
        let mut state = state();
        if state.since == 0 {
            state.since = crate::host::now_ms();
        }
        if let Some(was) = state.pending.remove(&(own, index)) {
            state.classes[was.cause as usize].again += 1;
        }
        let class = &mut state.classes[cause as usize];
        class.writes += 1;
        if kept {
            class.kept += 1;
        } else {
            class.null += 1;
        }
        class.drawn += u64::from(drawn);
    }
}

/// Once a frame (`crate::frame`): the looks and lines of `MUD_SLOT_CAUSES`,
/// `MUD_DEFAULT_SLOTS`, `MUD_LEVEL_VIEW_SWAP` and `MUD_LEVEL_SWAP_HOLD`
/// (one load each with them off).
pub(crate) fn level_tick() {
    tick();
    super::default_slots::tick();
    super::level_swap::tick();
    super::clamp_other::tick();
    super::swap_hold::tick();
    super::level_move::tick();
    super::level_pre::tick();
    super::slot_freelist::tick();
}

/// Every 5 s, the line of the classes, which then start again (the writes
/// still waiting stay; one waiting over a minute is dropped).
fn tick() {
    if !on() {
        return;
    }
    let now = crate::host::now_ms();
    let mut state = state();
    if state.since == 0 || now.saturating_sub(state.since) < 5_000 {
        return;
    }
    let seconds = now.saturating_sub(state.since) as f64 / 1000.0;
    let mut waiting = [0u64; 5];
    let mut oldest = 0;
    let mut dropped = 0;
    state.pending.retain(|_, p| {
        let age = now.saturating_sub(p.at);
        if age > 60_000 {
            dropped += 1;
            return false;
        }
        waiting[p.cause as usize] += 1;
        oldest = oldest.max(age);
        true
    });
    let mut parts = Vec::new();
    for (k, class) in state.classes.iter_mut().enumerate() {
        let n = class.waits.len();
        let mean = if n == 0 {
            0.0
        } else {
            class.waits.iter().map(|&w| u64::from(w)).sum::<u64>() as f64 / n as f64
        };
        let p99 = percentile(&mut class.waits, 99);
        let mut part = format!(
            "{} {:.1}/s ({}): at once {}, kept the previous {}, null {}, stand-in {}, null or stand-in later {}; \
             shown after {n} waits of {mean:.0} ms on average, 99% within {p99} ms; written again before shown {}; waiting {}",
            NAMES[k],
            class.writes as f64 / seconds,
            class.writes,
            class.at_once,
            class.kept,
            class.null,
            class.standin,
            class.later,
            class.again,
            waiting[k],
        );
        if k == Cause::Freed as usize || class.drawn != 0 {
            part.push_str(&format!(", read by a draw {}", class.drawn));
        }
        if class.tabled != 0 {
            part.push_str(&format!(" (and {} of slots tables read lately, which their draws make)", class.tabled));
        }
        if class.recycled != 0 {
            part.push_str(&format!(", {} of them in a slot freed and taken again (another texture)", class.recycled));
        }
        parts.push(part);
        *class = Class::default();
    }
    let n = state.after_batch.len();
    let mean = if n == 0 {
        0.0
    } else {
        state.after_batch.iter().map(|&w| u64::from(w)).sum::<u64>() as f64 / n as f64
    };
    let p99 = percentile(&mut state.after_batch, 99);
    let nulls = std::mem::take(&mut state.null_by_handle);
    state.after_batch.clear();
    state.since = now;
    drop(state);
    let handles_known = null_sources().iter().all(|&h| h != 0);
    tracing::info!(
        seconds = format_args!("{seconds:.1}"),
        moves_after_last_batch_done = format_args!("{n} moves, {mean:.0} ms on average, 99% within {p99} ms"),
        nulls_from_the_titles_null_views = nulls,
        null_views_known = handles_known,
        free_list_count = ?free_count(),
        oldest_waiting_ms = oldest,
        dropped_after_a_minute = dropped,
        "slot rewrites by cause (MUD_SLOT_CAUSES): {}",
        parts.join("; ")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A placed 2D view at `address`, levels from `first`.
    fn placed(address: u64, first: u32, width: u32) -> View {
        let mut resource = [0u32; 14];
        resource[0] = 3;
        resource[4] = width;
        resource[6] = width;
        resource[7] = 1 | 10 << 16;
        resource[8] = 71;
        let mut desc = [0u32; 16];
        desc[0] = 71;
        desc[1] = 4;
        desc[2] = 5768;
        desc[4] = first;
        desc[5] = 10 - first;
        desc[10] = address as u32;
        desc[11] = (address >> 32) as u32;
        View::Placed(false, resource, desc)
    }

    #[test]
    fn a_level_change_in_place_is_a_clamp() {
        let (a, b) = (placed(0x1_0000, 2, 1024), placed(0x1_0000, 4, 1024));
        assert!(levels_only(&a, &b));
        assert_eq!(classify(&a, Some(&b), false), Cause::Clamp);
        // The same view again is no clamp.
        assert!(!levels_only(&a, &a));
    }

    #[test]
    fn the_same_resource_elsewhere_is_a_move() {
        let (a, b) = (placed(0x1_0000, 4, 1024), placed(0x9_0000, 2, 1024));
        assert_eq!(classify(&a, Some(&b), false), Cause::Move);
        // Another size is new; another format at the same place too.
        assert_eq!(
            classify(&a, Some(&placed(0x9_0000, 2, 512)), false),
            Cause::New
        );
        let View::Placed(_, r, mut d) = placed(0x1_0000, 4, 1024) else {
            unreachable!()
        };
        d[0] = 98;
        assert_eq!(
            classify(&a, Some(&View::Placed(false, r, d)), false),
            Cause::New
        );
    }

    /// A block texture viewed linear and sRGB (one host copy with
    /// `MUD_TEX_FAMILY_SHARE`): the classes are of what the title wrote, its
    /// own words. The other format of the same memory is new, never a clamp;
    /// a move or a clamp in the sRGB format is one as in the linear.
    #[test]
    fn the_other_format_of_a_shared_copy_is_new() {
        let srgb = |view: View| {
            let View::Placed(_, mut r, mut d) = view else { unreachable!() };
            (r[8], d[0]) = (72, 72);
            View::Placed(false, r, d)
        };
        let a = placed(0x1_0000, 2, 1024);
        assert!(!levels_only(&a, &srgb(placed(0x1_0000, 4, 1024))));
        assert_eq!(classify(&a, Some(&srgb(placed(0x1_0000, 2, 1024))), false), Cause::New);
        assert_eq!(classify(&a, Some(&srgb(placed(0x9_0000, 2, 1024))), false), Cause::New);
        let s = srgb(a.clone());
        assert_eq!(classify(&s, Some(&srgb(placed(0x1_0000, 4, 1024))), false), Cause::Clamp);
        assert_eq!(classify(&s, Some(&srgb(placed(0x9_0000, 2, 1024))), false), Cause::Move);
    }

    #[test]
    fn the_titles_null_view_is_null() {
        let a = placed(0x1_0000, 4, 1024);
        assert_eq!(
            classify(&a, Some(&View::Shader(0, None)), false),
            Cause::Null
        );
        assert_eq!(classify(&a, None, true), Cause::Null);
        assert_eq!(
            classify(&a, Some(&placed(0x1_0000, 2, 1024)), true),
            Cause::Null
        );
        assert_eq!(classify(&a, None, false), Cause::New);
    }

    #[test]
    fn a_free_list_link_changes_the_first_word_alone() {
        let shown = 7u64 << 32 | 1234;
        assert!(freed_link([55, 1234, 7], shown, Some(100)));
        assert!(freed_link([u32::MAX, 1234, 7], shown, Some(100)));
        // An index past the count, another record, or nothing made: not one.
        assert!(!freed_link([500, 1234, 7], shown, Some(100)));
        assert!(!freed_link([55, 1235, 7], shown, Some(100)));
        assert!(!freed_link([55, 1234, 7], 0, Some(100)));
        assert!(!freed_link([VIEW_TAG, 1234, 7], shown, Some(100)));
    }

    #[test]
    fn percentiles_are_of_the_sorted_samples() {
        let mut samples: Vec<u32> = (1..=100).rev().collect();
        assert_eq!(percentile(&mut samples, 99), 99);
        assert_eq!(percentile(&mut samples, 50), 50);
        assert_eq!(percentile(&mut [], 99), 0);
    }
}
