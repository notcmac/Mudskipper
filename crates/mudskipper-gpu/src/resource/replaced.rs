//! `MUD_TEX_FREE_REPLACED` (on by default since 2026-12-13 (the user's fast
//! drive with the memory set: no collapse; the user: make what we have right
//! now default); `0` or `off` turns it off; 2026-12-13, B1 of the memory
//! plan): a host copy of a placed texture whose title memory another texture
//! was given goes about four frames after its last use, not at the stale-copy
//! look (`MUD_DEDUPE_STALE`, found every ten seconds and let go 2 s unused).
//!
//! When the host makes a copy of a placed texture ([`copy_made`], from
//! `super::hosted_with`), the other placed textures at the same address are
//! looked up in the table of placed textures (one shard, a range of one
//! address: no walk over the textures) and those with a copy are queued, with
//! the moment the new copy was made. Each sweep ([`pass`], from
//! `super::let_go_idle`, on the submitting thread) looks at the queue:
//!
//! - one used in a frame after the new copy was made is in use beside it
//!   (two views of one memory): it leaves the queue and stays;
//! - one unused for [`IDLE_FRAMES`] frames and [`IDLE_MS`] ms that no list
//!   and no slot holds (the copy's own count and the texture's, looked at
//!   under its lock, as `super::let_go_idle` and `super::dedupe_stale` do)
//!   goes: `crate::host::retire` keeps it until every submission begun
//!   before has finished, so no frame in flight loses it;
//! - one a list or a slot holds waits (old copies only slots keep go by
//!   `MUD_UNPIN_OLD_COPIES`), and after [`QUEUED_MS`] in the queue it is left
//!   to the stale-copy look.
//!
//! A copy let go here and asked for again within [`BACK_MS`] marks its title
//! texture spared for [`SPARED_MS`]: it is not queued again meanwhile (two
//! views of one memory used a few frames apart would otherwise be made
//! again over and over). As with the stale-copy look, a view of the old
//! description written again makes the copy again from title memory, as the
//! console would read it there.
//!
//! Why: in the fast drive of 2026-12-13 (play-1797176300) stale copies of
//! memory the title had given another texture held 1.8 GB at the census of
//! 15:41:12; dead memory is the stream rate times the delay (250 MB/s times
//! 10-12 s). The line ([`line`], once a second while anything happened, every
//! ten seconds otherwise) says what went, what waits, what was kept and what
//! came back.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::{Resource, keep_recent};

/// The switch's name.
const NAME: &str = "MUD_TEX_FREE_REPLACED";

/// A queued copy goes after this many frames unused...
const IDLE_FRAMES: u64 = 4;
/// ...and this many milliseconds (a tenth of a second, `crate::host::moment`'s
/// step).
const IDLE_MS: u64 = 100;
/// A queued copy still held after this long is left to the stale-copy look.
const QUEUED_MS: u64 = 10_000;
/// A copy asked for again within this long of its let-go came back...
const BACK_MS: u64 = 10_000;
/// ...and its title texture is not queued again for this long.
const SPARED_MS: u64 = 300_000;
/// At most so many copies queued (the oldest dropped past it).
const QUEUED_MOST: usize = 1 << 16;

/// Whether the switch is on: unless `0` or `off` (read once; `MUD_AB` can
/// pick it).
pub(crate) fn on() -> bool {
    if let Some(on) = crate::ab::pick(NAME) {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = on_of(std::env::var(NAME).ok().as_deref());
        if on {
            tracing::info!(
                "copies of placed textures whose memory another texture was given let go about {IDLE_FRAMES} frames after their \
                 last use, held by nothing (MUD_TEX_FREE_REPLACED)"
            );
        }
        on
    })
}

/// [`on`] for the variable's text: on unless `0` or `off` (on by default
/// since 2026-12-13 (the user's fast drive with the memory set: no collapse;
/// the user: make what we have right now default); on only for `1` before).
fn on_of(value: Option<&str>) -> bool {
    crate::switch::on_unless_off(value)
}

/// A queued copy: when its replacement was made (`crate::host::moment`) and
/// when it was queued (ms).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Queued {
    made: u64,
    at_ms: u64,
    /// Found held by a list or a slot when due (counted once).
    held: bool,
}

#[derive(Default)]
struct State {
    /// The queue, by title texture.
    queued: HashMap<usize, Queued>,
    /// Title textures whose copy went here, and when (ms).
    freed_at: HashMap<usize, u64>,
    /// Title textures not queued until then (ms).
    spared: HashMap<usize, u64>,
}

static STATE: std::sync::LazyLock<Mutex<State>> = std::sync::LazyLock::new(Mutex::default);

/// Since the start: 0-1 let go and their bytes; 2 queued; 3 kept, in use
/// beside the new copy; 4 found held by a list or a slot when due; 5 left to
/// the stale-copy look; 6-7 made again within [`BACK_MS`] and their bytes;
/// 8 not queued, spared; 9 made again later than [`BACK_MS`].
static COUNTS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

/// [`COUNTS`] at the last line, and when it was (ms).
static LINED: Mutex<([u64; 10], u64)> = Mutex::new(([0; 10], 0));

/// Copies made whose address's shard of the table of placed textures was
/// busy ([`copy_made`]): looked up at the next [`pass`], on a thread that
/// holds no shard (the maker's caller may hold one).
static PENDING: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());

/// A copy of placed texture `this` (title memory at `address`) was just made:
/// the other placed textures at that address with a copy are queued.
pub(super) fn copy_made(this: usize, address: u64) {
    if !on() {
        return;
    }
    let shard = &super::PLACED_TEXTURES[super::placed_shard(address)];
    let map = match shard.try_lock() {
        Ok(map) => map,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
            if pending.len() < QUEUED_MOST {
                pending.push((this, address));
            }
            return;
        }
    };
    queue_others(this, address, map);
}

/// [`copy_made`] with the shard of `address` held (`map`): the others there
/// with a copy queued.
fn queue_others(
    this: usize,
    address: u64,
    map: std::sync::MutexGuard<'_, std::collections::BTreeMap<(u64, [u32; 14]), usize>>,
) {
    let others: Vec<usize> =
        map.range((address, [0u32; 14])..=(address, [u32::MAX; 14])).map(|(_, &at)| at).filter(|&at| at != this).collect();
    drop(map);
    if others.is_empty() {
        return;
    }
    // (Those with a copy now: a lock another thread holds counts as one.)
    let others: Vec<usize> = others
        .into_iter()
        .filter(|&at| {
            // SAFETY: placed textures are kept for the run (never released).
            let r = unsafe { &*(at as *const Resource) };
            super::fills(&r.desc) && r.host.made.try_lock().map_or(true, |m| m.is_some())
        })
        .collect();
    if others.is_empty() {
        return;
    }
    let made = crate::host::moment();
    let now = crate::host::now_ms();
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    for at in others {
        if s.spared.get(&at).is_some_and(|&until| now < until) {
            COUNTS[8].fetch_add(1, Relaxed);
            continue;
        }
        let entry = s.queued.entry(at).or_insert(Queued { made, at_ms: now, held: false });
        entry.made = entry.made.max(made);
        COUNTS[2].fetch_add(1, Relaxed);
    }
    if s.queued.len() > QUEUED_MOST {
        let mut by_age: Vec<(u64, usize)> = s.queued.iter().map(|(&at, q)| (q.at_ms, at)).collect();
        by_age.sort_unstable();
        let over = s.queued.len() - QUEUED_MOST;
        for &(_, at) in &by_age[..over] {
            s.queued.remove(&at);
        }
        COUNTS[5].fetch_add(over as u64, Relaxed);
    }
}

/// Title texture `at` was given a copy again after a let-go (`bytes`): one
/// let go here within [`BACK_MS`] is counted and spared ([`SPARED_MS`]).
pub(super) fn made_again(at: usize, bytes: u64) {
    if COUNTS[0].load(Relaxed) == 0 {
        return;
    }
    let now = crate::host::now_ms();
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(went) = s.freed_at.remove(&at) else { return };
    if now.saturating_sub(went) < BACK_MS {
        COUNTS[6].fetch_add(1, Relaxed);
        COUNTS[7].fetch_add(bytes, Relaxed);
        s.spared.insert(at, now + SPARED_MS);
    } else {
        COUNTS[9].fetch_add(1, Relaxed);
    }
}

/// What the sweep does with a queued copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    /// Unused long enough: let go if nothing holds it.
    Due,
    /// Used too lately: looked at again at the next sweep.
    Wait,
    /// Used in a frame after its replacement was made: in use beside it.
    Live,
    /// In the queue for [`QUEUED_MS`]: left to the stale-copy look.
    Expired,
}

/// [`Verdict`] of a copy last used at `used`, its replacement made at `made`
/// (both `crate::host::moment`: the frame in the high half, tenths of a
/// second in the low), queued `queued_ms` ago, at `now` (a moment). Pure.
fn verdict(used: u64, made: u64, now: u64, queued_ms: u64) -> Verdict {
    if used >> 32 > made >> 32 {
        return Verdict::Live;
    }
    let frames = (now >> 32).saturating_sub(used >> 32);
    let ms = (now & 0xffff_ffff).saturating_sub(used & 0xffff_ffff) * 100;
    if frames >= IDLE_FRAMES && ms >= IDLE_MS {
        Verdict::Due
    } else if queued_ms >= QUEUED_MS {
        Verdict::Expired
    } else {
        Verdict::Wait
    }
}

/// How often [`tick`] looks at the queue (ms).
const TICK_MS: u64 = 100;

/// Before a submission starts, from the submitting thread (`crate::host`'s
/// sweep, which itself runs once a second): [`pass`] every [`TICK_MS`], over
/// the copies not found held yet (those a list or a slot held when due are
/// looked at again by the sweep's own [`pass`], once a second). With the
/// sweep alone a copy would wait up to a second past its four frames: some
/// 250 MB at the fast drive's stream rate.
pub(crate) fn tick() {
    // (Not with `MUD_SWEEP=0` or `MUD_TEXTURE_SWEEP=0`, which keep every copy.)
    static SWEEPS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let sweeps = *SWEEPS.get_or_init(|| {
        ["MUD_SWEEP", "MUD_TEXTURE_SWEEP"].iter().all(|name| std::env::var_os(name).is_none_or(|v| v != "0"))
    });
    if !sweeps || !on() {
        return;
    }
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    let last = LAST.load(Relaxed);
    if now < last + TICK_MS || LAST.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    pass_over(false);
}

/// The sweep's turn: the queued copies due and held by nothing go.
pub(super) fn pass() {
    if on() {
        pass_over(true);
    }
}

/// [`pass`]; `all`: those found held before too.
fn pass_over(all: bool) {
    // Those whose shard was busy at their making, looked up now.
    let pending = std::mem::take(&mut *PENDING.lock().unwrap_or_else(|e| e.into_inner()));
    for (this, address) in pending {
        let map = super::PLACED_TEXTURES[super::placed_shard(address)].lock().unwrap_or_else(|e| e.into_inner());
        queue_others(this, address, map);
    }
    let entries: Vec<(usize, Queued)> = {
        let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let now = crate::host::now_ms();
        if all {
            s.spared.retain(|_, until| now < *until);
            s.freed_at.retain(|_, went| now.saturating_sub(*went) < BACK_MS);
            s.queued.drain().collect()
        } else {
            let taken: Vec<(usize, Queued)> = s.queued.iter().filter(|(_, q)| !q.held).map(|(&at, &q)| (at, q)).collect();
            for (at, _) in &taken {
                s.queued.remove(at);
            }
            taken
        }
    };
    if entries.is_empty() {
        line();
        return;
    }
    let now_ms = crate::host::now_ms();
    // (`MUD_SWEEP_KEEP_RECENT`: copies made again soon after a let-go stay
    // while nothing presses, as with the stale-copy look.)
    let keep = keep_recent::on() && !keep_recent::pressed();
    let mut waiting: Vec<(usize, Queued)> = Vec::new();
    let mut freed: Vec<usize> = Vec::new();
    super::in_parts_of(&super::TEXTURES, &super::TEXTURES_WANTED, super::table_parts(), &entries, |e| e.0, |&(at, q)| {
        // SAFETY: in the table, under its lock (a texture leaves it before it
        // is freed; placed textures are kept for the run).
        let r = unsafe { &*(at as *const Resource) };
        if !super::fills(&r.desc) || crate::texture::host_wrote(at) {
            return true;
        }
        let queued_ms = now_ms.saturating_sub(q.at_ms);
        match verdict(r.host.used.load(Relaxed), q.made, crate::host::moment(), queued_ms) {
            Verdict::Live => {
                COUNTS[3].fetch_add(1, Relaxed);
                return true;
            }
            Verdict::Expired => {
                COUNTS[5].fetch_add(1, Relaxed);
                return true;
            }
            Verdict::Wait => {
                waiting.push((at, q));
                return true;
            }
            Verdict::Due => {}
        }
        if keep && keep_recent::keeps(at, r.host.used.load(Relaxed)) {
            return true;
        }
        let gone = {
            let mut made = r.host.made.lock().unwrap_or_else(|e| e.into_inner());
            // (Looked at again under the lock: a use since, a list or a slot.)
            let due = verdict(r.host.used.load(Relaxed), q.made, crate::host::moment(), queued_ms) == Verdict::Due;
            let free = made
                .as_ref()
                .is_some_and(|(host, _)| std::sync::Arc::strong_count(host) == 1 && crate::host::references(&host.texture) == 1);
            if due && free {
                // Under the lock, as in `let_go_idle`: the next use must not
                // find the staging state of the copy let go.
                crate::texture::unstage(at as super::This);
                r.host.wanted.store(u32::MAX, Relaxed);
                made.take()
            } else {
                if due && made.is_some() {
                    if queued_ms >= QUEUED_MS {
                        COUNTS[5].fetch_add(1, Relaxed);
                    } else {
                        if !q.held {
                            COUNTS[4].fetch_add(1, Relaxed);
                        }
                        waiting.push((at, Queued { held: true, ..q }));
                    }
                }
                None
            }
        };
        if let Some((host, _)) = gone {
            r.host.gone.store(true, Relaxed);
            keep_recent::let_go(at, host.bytes, keep_recent::Walk::Stale, false);
            super::KINDS[2].fetch_add(1, Relaxed);
            super::KINDS[3].fetch_add(host.bytes, Relaxed);
            COUNTS[0].fetch_add(1, Relaxed);
            COUNTS[1].fetch_add(host.bytes, Relaxed);
            freed.push(at);
            crate::host::retire(host);
        }
        true
    });
    {
        let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
        for at in freed {
            s.freed_at.insert(at, now_ms);
        }
        // (A copy queued again meanwhile keeps the later replacement.)
        for (at, q) in waiting {
            let entry = s.queued.entry(at).or_insert(q);
            entry.made = entry.made.max(q.made);
            entry.at_ms = entry.at_ms.min(q.at_ms);
            entry.held |= q.held;
        }
    }
    line();
}

/// The line, once a second while anything happened, every ten seconds
/// otherwise.
fn line() {
    let now = crate::host::now_ms();
    let counts: [u64; 10] = std::array::from_fn(|i| COUNTS[i].load(Relaxed));
    let (before, last) = {
        let mut lined = LINED.lock().unwrap_or_else(|e| e.into_inner());
        let quiet = counts[..4] == lined.0[..4] && counts[5..] == lined.0[5..];
        if now < lined.1 + if quiet { 10_000 } else { 1_000 } {
            return;
        }
        let was = *lined;
        *lined = (counts, now);
        was
    };
    let waiting = STATE.lock().unwrap_or_else(|e| e.into_inner()).queued.len();
    let text = line_of(&counts, &before, now.saturating_sub(last), waiting);
    tracing::info!("{text}");
    crate::overlay::recording_line(&text);
}

/// [`line`]'s text: `counts` now, `before` at the last line `ms` ago. Pure.
fn line_of(counts: &[u64; 10], before: &[u64; 10], ms: u64, waiting: usize) -> String {
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let d = |i: usize| counts[i].saturating_sub(before[i]);
    format!(
        "copies replaced at their address (MUD_TEX_FREE_REPLACED): in the last {:.1} s let go {} ({:.0} MB freed), queued {}, \
         kept in use beside the new copy {}, found held by a list or a slot when due {}, left to the stale-copy look {}; waiting \
         now {waiting}; since the start let go {} ({:.0} MB), made again within {} s {} ({:.0} MB; their textures spared {} s, \
         {} not queued since), made again later {}",
        ms as f64 / 1e3,
        d(0),
        mb(d(1)),
        d(2),
        d(3),
        d(4),
        d(5),
        counts[0],
        mb(counts[1]),
        BACK_MS / 1000,
        counts[6],
        mb(counts[7]),
        SPARED_MS / 1000,
        counts[8],
        counts[9],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn moment(frame: u64, tenths: u64) -> u64 {
        (frame << 32) | tenths
    }

    /// On by default since 2026-12-13 (the user's fast drive with the memory
    /// set: no collapse; the user: make what we have right now default).
    #[test]
    fn on_unless_zero_or_off() {
        assert!(on_of(None), "on by default");
        assert!(!on_of(Some("0")) && !on_of(Some(" 0 ")));
        assert!(!on_of(Some("off")));
        assert!(on_of(Some("1")) && on_of(Some(" 1 ")));
    }

    #[test]
    fn a_replaced_copy_goes_after_four_frames_unused() {
        let made = moment(100, 50);
        // Last used in the frame its replacement was made, or before.
        assert_eq!(verdict(moment(100, 50), made, moment(101, 51), 10), Verdict::Wait, "one frame: waits");
        assert_eq!(verdict(moment(100, 50), made, moment(103, 52), 10), Verdict::Wait, "three frames: waits");
        assert_eq!(verdict(moment(100, 50), made, moment(104, 51), 10), Verdict::Due, "four frames and 100 ms: due");
        assert_eq!(verdict(moment(98, 49), made, moment(104, 50), 10), Verdict::Due);
        // Many frames within a tenth of a second (a fast title): not yet.
        assert_eq!(verdict(moment(100, 50), made, moment(110, 50), 10), Verdict::Wait, "under 100 ms: waits");
    }

    #[test]
    fn a_copy_used_after_its_replacement_stays() {
        let made = moment(100, 50);
        assert_eq!(verdict(moment(101, 50), made, moment(110, 60), 10), Verdict::Live, "used in a later frame: in use beside it");
        assert_eq!(verdict(moment(101, 50), made, moment(101, 50), 20_000), Verdict::Live, "whatever its time in the queue");
    }

    #[test]
    fn a_copy_queued_too_long_is_left_to_the_stale_look() {
        let made = moment(100, 50);
        // (Used lately again and again in the frame of its replacement: only
        // possible with a frame counter that stands; the queue gives up.)
        assert_eq!(verdict(moment(100, 50), made, moment(100, 200), QUEUED_MS), Verdict::Expired);
        assert_eq!(verdict(moment(100, 50), made, moment(100, 200), QUEUED_MS - 1), Verdict::Wait);
        // Due wins over expiry: it goes.
        assert_eq!(verdict(moment(100, 50), made, moment(200, 200), QUEUED_MS), Verdict::Due);
    }

    #[test]
    fn the_line_says_what_went_in_the_last_second_and_since_the_start() {
        let before = [0u64; 10];
        let mut counts = [0u64; 10];
        counts[0] = 12;
        counts[1] = 48 << 20;
        counts[2] = 20;
        counts[3] = 3;
        counts[6] = 1;
        counts[7] = 4 << 20;
        let text = line_of(&counts, &before, 1000, 5);
        assert!(text.contains("in the last 1.0 s let go 12 (48 MB freed), queued 20, kept in use beside the new copy 3"), "{text}");
        assert!(text.contains("waiting now 5"), "{text}");
        assert!(text.contains("made again within 10 s 1 (4 MB"), "{text}");
    }
}
