//! sc-barriers-17 (PLAN.md F0055): the pieces' lock (`crate::pieces` `STATE`) measured, and the
//! address lookups moved off it to a read lock (`CMAC_AMD_PIECES_RWLOCK`, AMD cards only, off by
//! default).
//!
//! Today [read in code] every lookup of a piece by its address takes `STATE`, the one mutex of the
//! pieces' table: `pieces::system`, `readable`, `readable_unwritten` (the fills, the constant
//! views, rectangles, the ray-tracing headers, packed indices, maps) and `ConstantRead::find` /
//! `copy` (twice per streamed constant view), all on the recording threads. The same lock is held
//! by every making (settle, the placement search, the upload's queueing), every release and the
//! submission's `take`. So recording threads wait for each other and for the makings, though they
//! only read.
//!
//! **Measured first** (the plan's gate, `CMAC_AMD_W0_COUNTERS` on an AMD card): every `STATE` take
//! that finds the lock held is timed ([`lock`]); the lookups' own waits are counted apart, so the
//! thin-hitch flight's log says what the switch can take away: the line
//! `pieces STATE waits N, U µs (...); read-lock waits R, ...` at most once a second, and the
//! black box's `pieces_lock` (771).
//!
//! **With the switch on**, a mirror of the address index ([`Index`]: address -> id, length, system
//! copy, bytes used, written) behind an `RwLock` answers those lookups with a read lock; recording
//! threads no longer wait for each other or for a making's placement search. The mirror changes
//! only under `STATE`, at the same three places the table does (a piece made, a piece released, a
//! piece written by a program), each under the write lock for one map operation, so it is always
//! the table's index. Safety kept:
//! - `ConstantRead::copy` copies while holding the read lock, after the same id and written
//!   recheck (the generation recheck stays). A release (the pager's `pieces::released` before it
//!   hands memory to another user, `ended`, `unmade`, a making over the same object) removes the
//!   piece from the mirror under the write lock, so it waits for a copy in progress exactly as it
//!   waited for `STATE` before. A decommit was never held off by `STATE` (`copy_known` faults
//!   safely), and is not now.
//! - The mirror is decided once, at a making with the host made, and filled from the table there
//!   under `STATE`; until then (and with the switch off, and on every other card) the lookups take
//!   `STATE` exactly as before.
//!
//! The same pieces, addresses, bytes and commands: only which lock a lookup takes changes.
//!
//! The black box: code 771 `pieces_lock`. aux = [`AUX_ON`] (the switch on) | [`AUX_COUNTED`] (the
//! plan's counters); p0 = pack_u32x2(STATE waits, their µs), p1 = pack_u32x2(the lookups' STATE
//! waits, their µs), p2 = pack_u32x2(read-lock waits, their µs), p3 = pack_u32x2(write-lock waits,
//! the longest wait of any kind µs). Once a second while counted, plus one when the mirror goes on.
//!
//! Off (and on every other card, so NVIDIA keeps the one mutex): one atomic load per `STATE` take
//! ([`super::super::w0::on`]) and one per lookup or table change ([`enabled`]); no mirror, no
//! clock read, no line, no event.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard, TryLockError};
use std::time::Instant;

/// This item's black-box code (the lane's 764-771): `pieces_lock`.
pub const CODE: u16 = 771;

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_PIECES_RWLOCK";

/// aux bit: the switch is on (the lookups take the read lock).
pub const AUX_ON: u16 = 1;
/// aux bit: the plan's counters counted these waits.
pub const AUX_COUNTED: u16 = 2;

static ON: super::super::Switch = super::super::Switch::new(SWITCH);

/// The mirror's state: decided once (at a making with the host made).
static DECIDED: OnceLock<bool> = OnceLock::new();
/// The lookups read the mirror (set under `STATE`, after the mirror is filled).
static ENABLED: AtomicBool = AtomicBool::new(false);

/// Whether the lookups and table changes go through the mirror. Off until decided on.
#[inline]
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

/// Whether the mirror goes on (pure): asked for, on an AMD card, decided only once the card is
/// final (the host made).
pub const fn decide(host_made: bool, switch_on: bool) -> Option<bool> {
    if host_made { Some(switch_on) } else { None }
}

/// Hook (`pieces::make`, under `STATE`): decides the mirror once, with the host made; when it goes
/// on, `fill` puts every live piece in it first. Returns whether it is on. Off: one atomic load.
pub fn decide_with(fill: impl FnOnce(&mut BTreeMap<u64, View>)) -> bool {
    if let Some(&on) = DECIDED.get() {
        return on;
    }
    let Some(on) = decide(crate::host::host_if_initialized().is_some(), ON.on()) else {
        return false;
    };
    if on {
        let n = {
            let mut map = INDEX.write();
            fill(&mut map);
            map.len()
        };
        ENABLED.store(true, Ordering::Release);
        tracing::info!(
            pieces = n,
            "pieces: the address lookups take a read lock, the pieces' lock only for changes ({n} live pieces mirrored) \
             ({SWITCH}; sc-barriers-17)"
        );
        if mudskipper_blackbox::running() {
            let aux = AUX_ON | if super::super::w0::on() { AUX_COUNTED } else { 0 };
            super::super::event(CODE, aux, [0, 0, 0, (n as u64).min(u64::from(u32::MAX))]);
        }
    }
    let _ = DECIDED.set(on);
    on
}

/// What a lookup needs of a piece.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    /// Which making it is (the generation recheck).
    pub id: u64,
    /// Its bytes in its buffer (on 256).
    pub len: u64,
    /// The system copy and the bytes it uses.
    pub system: usize,
    pub used: usize,
    /// A program was declared to write it.
    pub written: bool,
}

/// The mirror of the pieces' address index, behind a read-write lock.
pub struct Index {
    map: RwLock<BTreeMap<u64, View>>,
}

/// A piece's least length a lookup covers (`pieces::UNIT`).
const UNIT: u64 = 256;

impl Index {
    pub const fn new() -> Self {
        Self { map: RwLock::new(BTreeMap::new()) }
    }

    fn read(&self) -> RwLockReadGuard<'_, BTreeMap<u64, View>> {
        match self.map.try_read() {
            Ok(g) => g,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => {
                let began = counting().then(Instant::now);
                let g = self.map.read().unwrap_or_else(|e| e.into_inner());
                if let Some(t) = began {
                    COUNTS.waited(Wait::Read, t.elapsed().as_nanos() as u64);
                }
                g
            }
        }
    }

    fn write(&self) -> RwLockWriteGuard<'_, BTreeMap<u64, View>> {
        match self.map.try_write() {
            Ok(g) => g,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => {
                let began = counting().then(Instant::now);
                let g = self.map.write().unwrap_or_else(|e| e.into_inner());
                if let Some(t) = began {
                    COUNTS.waited(Wait::Write, t.elapsed().as_nanos() as u64);
                }
                g
            }
        }
    }

    pub fn insert(&self, address: u64, view: View) {
        self.write().insert(address, view);
    }

    pub fn remove(&self, address: u64) {
        self.write().remove(&address);
    }

    pub fn mark_written(&self, address: u64) {
        if let Some(v) = self.write().get_mut(&address) {
            v.written = true;
        }
    }

    /// `f` with the piece holding `address` (its address and view), under the read lock; the same
    /// answer as `pieces::State::at`.
    pub fn with_at<R>(&self, address: u64, f: impl FnOnce(Option<(u64, &View)>) -> R) -> R {
        let g = self.read();
        f(at(&g, address))
    }

    /// `f` with the piece made at exactly `base`, under the read lock (held through `f`: a release
    /// waits for it).
    pub fn with_get<R>(&self, base: u64, f: impl FnOnce(Option<&View>) -> R) -> R {
        let g = self.read();
        f(g.get(&base))
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.read().len()
    }
}

impl Default for Index {
    fn default() -> Self {
        Self::new()
    }
}

/// The piece holding `address` in `map` (as `pieces::State::at`: the last piece at or under it,
/// if `address` is inside its length, at least 256).
pub fn at(map: &BTreeMap<u64, View>, address: u64) -> Option<(u64, &View)> {
    map.range(..=address).next_back().filter(|(a, v)| address < **a + v.len.max(UNIT)).map(|(a, v)| (*a, v))
}

/// The mirror.
pub static INDEX: Index = Index::new();

/// Hook (`pieces::make`, under `STATE`, after the table's insert).
#[inline]
pub fn inserted(address: u64, view: impl FnOnce() -> View) {
    if enabled() {
        INDEX.insert(address, view());
    }
}

/// Hook (`pieces::State::release`, under `STATE`, after the table's remove).
#[inline]
pub fn removed(address: u64) {
    if enabled() {
        INDEX.remove(address);
    }
}

/// Hook (`pieces::gpu_written`, under `STATE`, after the table's flag).
#[inline]
pub fn written(address: u64) {
    if enabled() {
        INDEX.mark_written(address);
    }
}

// ---- the plan's counters (CMAC_AMD_W0_COUNTERS) ----

/// Whether waits are timed: the plan's counters on an AMD card.
#[inline]
fn counting() -> bool {
    super::super::w0::on()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wait {
    /// A `STATE` take by anything but the address lookups.
    State = 0,
    /// A `STATE` take by an address lookup (what the switch takes off `STATE`).
    Lookup = 1,
    /// A read-lock take of the mirror.
    Read = 2,
    /// A write-lock take of the mirror.
    Write = 3,
}

/// Waits since the last line; a type so the tests keep their own.
pub(crate) struct Counts {
    n: [AtomicU64; 4],
    ns: [AtomicU64; 4],
    max_ns: AtomicU64,
    /// `host::now_ms` at the last line, + 1; 0 before the first.
    said_ms: AtomicU64,
}

/// A second's waits, as [`Counts::take_if_due`] gives them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Taken {
    /// Waits by [`Wait`], and their µs.
    pub n: [u64; 4],
    pub us: [u64; 4],
    pub max_us: u64,
    /// ms since the last line; 0 for the first.
    pub interval_ms: u64,
}

impl Counts {
    pub(crate) const fn new() -> Self {
        Self {
            n: [const { AtomicU64::new(0) }; 4],
            ns: [const { AtomicU64::new(0) }; 4],
            max_ns: AtomicU64::new(0),
            said_ms: AtomicU64::new(0),
        }
    }

    fn waited(&self, wait: Wait, ns: u64) {
        self.n[wait as usize].fetch_add(1, Relaxed);
        self.ns[wait as usize].fetch_add(ns, Relaxed);
        self.max_ns.fetch_max(ns, Relaxed);
    }

    /// The waits, reset, when a second has passed since the last take at `now_ms` and any was
    /// counted.
    fn take_if_due(&self, now_ms: u64) -> Option<Taken> {
        let said = self.said_ms.load(Relaxed);
        if said != 0 && now_ms + 1 < said + 1000 {
            return None;
        }
        if self.n.iter().map(|a| a.load(Relaxed)).sum::<u64>() == 0 {
            return None;
        }
        if self.said_ms.compare_exchange(said, now_ms + 1, Relaxed, Relaxed).is_err() {
            return None;
        }
        Some(Taken {
            n: std::array::from_fn(|i| self.n[i].swap(0, Relaxed)),
            us: std::array::from_fn(|i| self.ns[i].swap(0, Relaxed) / 1000),
            max_us: self.max_ns.swap(0, Relaxed) / 1000,
            interval_ms: if said == 0 { 0 } else { (now_ms + 1).saturating_sub(said) },
        })
    }
}

static COUNTS: Counts = Counts::new();

/// `mutex` taken (`pieces::state`): with the plan's counters on, a take that finds it held is
/// timed, as a lookup's (`lookup`) or not. Off: one atomic load, then the plain lock as before.
#[inline]
pub fn lock<T>(mutex: &Mutex<T>, lookup: bool) -> MutexGuard<'_, T> {
    if !counting() {
        return mutex.lock().unwrap_or_else(|e| e.into_inner());
    }
    lock_counted(mutex, if lookup { Wait::Lookup } else { Wait::State }, &COUNTS)
}

fn lock_counted<'a, T>(mutex: &'a Mutex<T>, wait: Wait, counts: &Counts) -> MutexGuard<'a, T> {
    match mutex.try_lock() {
        Ok(g) => g,
        Err(TryLockError::Poisoned(e)) => e.into_inner(),
        Err(TryLockError::WouldBlock) => {
            let began = Instant::now();
            let g = mutex.lock().unwrap_or_else(|e| e.into_inner());
            counts.waited(wait, began.elapsed().as_nanos() as u64);
            g
        }
    }
}

/// The black box's aux and four words.
pub fn words(on: bool, t: &Taken) -> (u16, [u64; 4]) {
    let pack = mudskipper_blackbox::payload::pack_u32x2;
    let c = |v: u64| v.min(u64::from(u32::MAX));
    (
        AUX_COUNTED | if on { AUX_ON } else { 0 },
        [
            pack(c(t.n[0] + t.n[1]), c(t.us[0] + t.us[1])),
            pack(c(t.n[1]), c(t.us[1])),
            pack(c(t.n[2]), c(t.us[2])),
            pack(c(t.n[3]), c(t.max_us)),
        ],
    )
}

/// The line's text (the plan row's "pieces STATE waits N, µs; read-lock waits R").
pub fn line(on: bool, t: &Taken) -> String {
    format!(
        "pieces STATE waits {}, {} µs (by the address lookups {}, {} µs); read-lock waits {}, {} µs; write-lock waits \
         {}, {} µs; longest {} µs; over {} ms (read lock {}; {SWITCH}, CMAC_AMD_W0_COUNTERS; sc-barriers-17)",
        t.n[0] + t.n[1],
        t.us[0] + t.us[1],
        t.n[1],
        t.us[1],
        t.n[2],
        t.us[2],
        t.n[3],
        t.us[3],
        t.max_us,
        t.interval_ms,
        if on { "on" } else { "off" },
    )
}

/// Hook (`pieces::take` and `pieces::make`, with `STATE` let go): the line and the black box's
/// `pieces_lock` (771), at most once a second, when any wait was counted. Off: one atomic load.
pub fn say() {
    if !counting() {
        return;
    }
    let Some(t) = COUNTS.take_if_due(crate::host::now_ms()) else { return };
    let on = enabled();
    tracing::info!(state_waits = t.n[0] + t.n[1], read_waits = t.n[2], max_us = t.max_us, "{}", line(on, &t));
    if mudskipper_blackbox::running() {
        let (aux, p) = words(on, &t);
        super::super::event(CODE, aux, p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::mpsc;

    fn view(id: u64, len: u64, system: usize) -> View {
        View { id, len, system, used: len as usize, written: false }
    }

    #[test]
    fn off_or_on_another_card_the_mirror_stays_off() {
        assert!(!crate::amd_speed::test_card(false, || ON.on()));
        assert!(!crate::amd_speed::on_for(true, false));
        assert!(!crate::amd_speed::on_for(false, true));
        // Not decided before the host is made; decided as the switch says after.
        assert_eq!(decide(false, true), None);
        assert_eq!(decide(true, false), Some(false));
        assert_eq!(decide(true, true), Some(true));
        // Off: the table's changes do not touch the mirror (it was never filled).
        assert!(!enabled());
        inserted(0x1000, || panic!("a view made with the mirror off"));
        removed(0x1000);
        written(0x1000);
        assert_eq!(INDEX.len(), 0);
        assert!(SWITCH.starts_with(crate::amd_speed::PREFIX));
    }

    #[test]
    fn the_lookup_is_the_tables() {
        let index = Index::new();
        index.insert(0x1000, view(1, 512, 0x10_0000));
        index.insert(0x1200, view(2, 0, 0x20_0000)); // a zero length still covers 256 bytes
        index.insert(0x2000, view(3, 256, 0x30_0000));
        let found = |a: u64| index.with_at(a, |v| v.map(|(b, v)| (b, v.id)));
        assert_eq!(found(0xFFF), None);
        assert_eq!(found(0x1000), Some((0x1000, 1)));
        assert_eq!(found(0x11FF), Some((0x1000, 1)));
        assert_eq!(found(0x1200), Some((0x1200, 2)));
        assert_eq!(found(0x12FF), Some((0x1200, 2)));
        assert_eq!(found(0x1300), None);
        assert_eq!(found(0x20FF), Some((0x2000, 3)));
        assert_eq!(found(0x2100), None);
        index.mark_written(0x2000);
        assert!(index.with_get(0x2000, |v| v.unwrap().written));
        index.remove(0x1000);
        assert_eq!(found(0x1000), None);
        assert_eq!(index.with_get(0x1000, |v| v.copied()), None);
    }

    #[test]
    fn a_release_waits_for_a_copy_in_progress() {
        // The copy holds the read lock through its recheck and copy; the release's remove waits.
        let index = Arc::new(Index::new());
        index.insert(0x1000, view(7, 256, 0x10_0000));
        let (copying_tx, copying_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let copier = {
            let index = index.clone();
            std::thread::spawn(move || {
                index.with_get(0x1000, |v| {
                    assert_eq!(v.map(|v| v.id), Some(7));
                    copying_tx.send(()).unwrap();
                    done_rx.recv().unwrap();
                })
            })
        };
        copying_rx.recv().unwrap();
        // Another reader is not held off.
        assert_eq!(index.with_at(0x1080, |v| v.map(|(a, _)| a)), Some(0x1000));
        // The release cannot remove while the copy reads.
        assert!(index.map.try_write().is_err());
        done_tx.send(()).unwrap();
        copier.join().unwrap();
        index.remove(0x1000);
        assert_eq!(index.with_get(0x1000, |v| v.copied()), None);
    }

    #[test]
    fn off_the_lock_is_the_plain_lock_and_nothing_is_counted() {
        let counts = Counts::new();
        assert_eq!(counts.take_if_due(5_000), None);
        // Another card: the counters are off, so `lock` takes the plain lock.
        let m = Mutex::new(3u32);
        assert_eq!(crate::amd_speed::test_card(false, || *lock(&m, true)), 3);
        assert_eq!(COUNTS.n.iter().map(|a| a.load(Relaxed)).sum::<u64>(), 0);
    }

    #[test]
    fn a_held_lock_is_counted_once_a_second() {
        let counts = Counts::new();
        let m = Mutex::new(0u32);
        // Uncontended: not counted.
        drop(lock_counted(&m, Wait::State, &counts));
        assert_eq!(counts.take_if_due(10_000), None);
        // A wait (as `lock_counted` records one that found the lock held).
        counts.waited(Wait::Lookup, 2_500);
        let t = counts.take_if_due(10_000).unwrap();
        assert_eq!((t.us[1], t.max_us), (2, 2));
        assert_eq!(t.n, [0, 1, 0, 0]);
        assert_eq!(t.interval_ms, 0);
        counts.waited(Wait::Read, 4_000);
        assert_eq!(counts.take_if_due(10_500), None, "not a second yet");
        let t = counts.take_if_due(11_000).unwrap();
        assert_eq!((t.n, t.us[2], t.interval_ms), ([0, 0, 1, 0], 4, 1000));
    }

    #[test]
    fn words_and_line() {
        let t = Taken { n: [3, 2, 5, 1], us: [40, 30, 12, 7], max_us: 25, interval_ms: 1000 };
        let (aux, p) = words(true, &t);
        let un = mudskipper_blackbox::payload::unpack_u32x2;
        assert_eq!(aux, AUX_ON | AUX_COUNTED);
        assert_eq!(un(p[0]), [5, 70]);
        assert_eq!(un(p[1]), [2, 30]);
        assert_eq!(un(p[2]), [5, 12]);
        assert_eq!(un(p[3]), [1, 25]);
        assert_eq!(words(false, &t).0, AUX_COUNTED);
        assert_eq!(
            line(false, &t),
            "pieces STATE waits 5, 70 µs (by the address lookups 2, 30 µs); read-lock waits 5, 12 µs; write-lock waits \
             1, 7 µs; longest 25 µs; over 1000 ms (read lock off; CMAC_AMD_PIECES_RWLOCK, CMAC_AMD_W0_COUNTERS; \
             sc-barriers-17)"
        );
        assert!(crate::amd_speed::plan_code(CODE));
        assert_eq!(
            mudskipper_blackbox::schema::reserved_events::speed_plan_lane(CODE),
            Some("speed plan: pieces-host")
        );
    }
}
