//! Readback objects by event (`MUD_READBACK_EVENTS=1`, read once; off by
//! default). Ported from larp (cnf-amd 2026.12.05-amd-4.2,
//! `larp-gpu/src/copyback/readbacks.rs`, GPL-3.0-or-later), without its
//! diagnostics check.
//!
//! The title's readback rings: the buffers it creates with the readback
//! mark (bit 2 of the GPU's kind, `(mem_flags >> 3) & 2`) and the
//! unordered-access bind, in the write-combined heap or a coherent heap.
//! The GPU writes them (shaders, copies into the ring's write slot); the
//! title reads a member two or three frames later through a read lock
//! (`tex_lock` of mode 1).
//!
//! Without the switch they are mirrored as any title buffer: refreshed from
//! title memory, and what shaders write snapshotted, compared and written
//! back. With it each is the GPU's from its creation to its release (taken
//! at `crate::wcheap::registering`, its host copy `gpu_only`): the ranges
//! the lists of a submission declare written in it are copied behind the
//! submission into a read-back buffer of its own (`crate::host` `rbobj`)
//! and land at the title's address once it has run ([`land`]), as the
//! layer's own write. A read lock waits for nothing; it is counted by what
//! it finds ([`locked`]).
//!
//! The CPU writes one kind of them (the vfx triangle collection's members,
//! larp's reading of the title): at every lock's close title memory is
//! compared with what the layer last left there, and where it differs the
//! whole object goes up to its copy ahead of the next submission
//! ([`closing`], `crate::wcheap`).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use windows::Win32::Graphics::Direct3D12::*;

/// Whether readback objects are taken (`MUD_READBACK_EVENTS=1`).
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("MUD_READBACK_EVENTS").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!("readback objects by event: the GPU's, copied back behind the submissions that write them (MUD_READBACK_EVENTS)");
        }
        on
    })
}

/// A readback object.
pub(crate) struct Readback {
    pub(crate) start: usize,
    pub(crate) len: usize,
    /// In a coherent heap (else the write-combined heap).
    coherent: bool,
    /// False once released: copies in the air are not written.
    alive: AtomicBool,
    /// Read-back buffers with the submission that last used each.
    buffers: Mutex<Vec<(ID3D12Resource, u64)>>,
    /// Copies sent and not landed.
    in_air: AtomicU64,
    /// Copies landed.
    landed: AtomicU64,
    /// Odd while the layer writes its title memory (a landing).
    seq: AtomicU64,
    /// The hash of its title memory as the layer last left it (its creation,
    /// a landing, or a CPU write found and sent up); `None` if unreadable.
    hash: Mutex<Option<[u8; 32]>>,
    /// With [`at_lock`]: copies that ran and wait for the title's next lock
    /// to land, oldest first.
    pending: Mutex<Vec<Pending>>,
}

/// A copy that ran and waits for a lock ([`at_lock`]): its read-back
/// buffer (kept from being taken again meanwhile: [`HELD_BUFFER`]) and the
/// range, as offsets in the object.
struct Pending {
    buffer: ID3D12Resource,
    from: usize,
    to: usize,
}

/// A read-back buffer's "last used by" while a copy waits in it for a lock:
/// no finished submission is ever this late, so [`Readback::buffer`] does
/// not take it.
const HELD_BUFFER: u64 = u64::MAX;

/// At most so many copies of one object wait for a lock ([`Readback::hold`]);
/// fewer than the read-back buffers an object keeps (four), so one is free.
const PENDING_MOST: usize = 3;

/// `MUD_READBACK_AT_LOCK=1` (off by default; read once; with
/// `MUD_READBACK_EVENTS`): a readback object's copies land in title memory
/// when the title takes its next lock on it, not as soon as their
/// submission has run; a copy a later one covers before any lock is never
/// landed (nobody could have read it).
///
/// Why: the title reads its readback objects through a read lock
/// (`tex_lock` of mode 1, larp's reading; `crate::wcheap::locked`), which is
/// where this lands them, ahead of the title's read; every other landing
/// was work nobody read, done on the relay thread ahead of telling the title
/// its fences: in play-1797088305 some 750 copies (16 MB) a second landed,
/// each mapped, copied and its whole object hashed, among the relay's
/// "read-backs themselves" of 1.2-1.4 ms a frame. The READBACKS line counts
/// those landed at a lock and those never landed.
///
/// What it risks: a read of the object's memory that is not under a lock
/// (none seen so far: the title's code reads them after `tex_lock`) finds
/// the copy before; and a lock lands on the title's thread (a map, the
/// copy, a hash of the object: microseconds).
pub(crate) fn at_lock() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("MUD_READBACK_AT_LOCK").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!(
                "readback objects' copies land at the title's next lock on them, and one a later copy covers first never \
                 lands (MUD_READBACK_AT_LOCK)"
            );
        }
        on
    })
}

/// Whether a waiting copy of `old` (offsets in the object) is covered by
/// the newer `new`: then nobody can read it any more. Pure.
fn covers(new: (usize, usize), old: (usize, usize)) -> bool {
    new.0 <= old.0 && old.1 <= new.1
}

impl Readback {
    /// With [`at_lock`]: the copy of `[from, to)` in `buffer` (its
    /// submission has run) waits for the title's next lock; the waiting
    /// copies it covers are let go unlanded.
    fn hold(&self, buffer: ID3D12Resource, from: usize, to: usize) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let mut kept = Vec::with_capacity(pending.len() + 1);
        for p in pending.drain(..) {
            if covers((from, to), (p.from, p.to)) {
                add(SUPERSEDED, 1);
                add(SUPERSEDED_BYTES, (p.to - p.from) as u64);
                self.mark_buffer(&p.buffer, 0);
            } else {
                kept.push(p);
            }
        }
        self.mark_buffer(&buffer, HELD_BUFFER);
        kept.push(Pending { buffer, from, to });
        // At most so many wait (an object never locked, written in ranges
        // that do not cover each other, would hold a buffer for each): the
        // oldest lands now, as without the switch.
        while kept.len() > PENDING_MOST {
            let p = kept.remove(0);
            if land_one(self, &p.buffer, p.from, p.to) {
                add(EAGER, 1);
            }
            self.mark_buffer(&p.buffer, 0);
        }
        *pending = kept;
        add(HELD, 1);
    }

    /// The copies waiting for a lock ([`at_lock`]) land now, oldest first
    /// (the title has just taken a lock on it).
    fn land_pending(&self) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if pending.is_empty() {
            return;
        }
        for p in pending.drain(..) {
            if self.alive() && land_one(self, &p.buffer, p.from, p.to) {
                add(AT_LOCK, 1);
                add(AT_LOCK_BYTES, (p.to - p.from) as u64);
            }
            self.mark_buffer(&p.buffer, 0);
        }
    }

    /// Notes `buffer`, one of its read-back buffers, as last used by `used`
    /// (0: free; [`HELD_BUFFER`]: a copy waits in it).
    fn mark_buffer(&self, buffer: &ID3D12Resource, used: u64) {
        let mut buffers = self.buffers.lock().unwrap_or_else(|e| e.into_inner());
        use windows::core::Interface;
        if let Some(b) = buffers.iter_mut().find(|(b, _)| b.as_raw() == buffer.as_raw()) {
            b.1 = used;
        }
    }

    /// Lets go of the copies waiting for a lock (released, or let go under
    /// a creation over it): their buffers go with it.
    fn drop_pending(&self) {
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    /// A read-back buffer of its size that no submission still in the air
    /// uses (`finished`: the newest finished submission), noted as used by
    /// `number`; `make` makes one when none is free (at most four kept).
    pub(crate) fn buffer(
        &self,
        number: u64,
        finished: u64,
        make: impl FnOnce(u64) -> Option<ID3D12Resource>,
    ) -> Option<ID3D12Resource> {
        const MOST: usize = 4;
        let mut buffers = self.buffers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(b) = buffers.iter_mut().find(|(_, used)| *used <= finished) {
            b.1 = number;
            return Some(b.0.clone());
        }
        let buffer = make(self.len as u64)?;
        crate::host::name(&buffer, || format!("readback object {:#x}+{:#x}, copied back", self.start, self.len));
        add(BUFFERS, 1);
        add(BUFFER_BYTES, self.len as u64);
        if buffers.len() < MOST {
            buffers.push((buffer.clone(), number));
        }
        Some(buffer)
    }

    /// Whether it is still the title's object (not released).
    pub(crate) fn alive(&self) -> bool {
        self.alive.load(Relaxed)
    }
}

/// By start; they do not overlap.
static OBJECTS: RwLock<BTreeMap<usize, Arc<Readback>>> = RwLock::new(BTreeMap::new());
/// Whether any was made (one relaxed load at every lock and list otherwise).
static ANY: AtomicBool = AtomicBool::new(false);

fn objects() -> std::sync::RwLockReadGuard<'static, BTreeMap<usize, Arc<Readback>>> {
    OBJECTS.read().unwrap_or_else(|e| e.into_inner())
}

/// Whether any readback object was ever made.
pub(crate) fn any() -> bool {
    ANY.load(Relaxed)
}

// ----- Counts (since the start) -----

const MADE: usize = 0; // + heap (0 write-combined, 1 coherent)
const MADE_BYTES: usize = 2; // + heap
const RELEASED: usize = 4;
const OVER: usize = 5;
const COPIES: usize = 6;
const COPY_BYTES: usize = 7;
const NO_BUFFER: usize = 8;
const NO_LIST: usize = 9;
const BUFFERS: usize = 10;
const BUFFER_BYTES: usize = 11;
const LANDED: usize = 12;
const LANDED_BYTES: usize = 13;
const GONE: usize = 14;
const NOT_MAPPED: usize = 15;
/// Read locks: every copy sent had landed; a copy in the air; no copy ever
/// landed.
const READ_CURRENT: usize = 16;
const READ_IN_AIR: usize = 17;
const READ_NEVER: usize = 18;
const WRITE_LOCKS: usize = 19;
/// At a lock's close: as the layer left it; a CPU write (sent up whole) and
/// its bytes; not judged (a landing under way, not readable).
const CLOSES: usize = 20;
const CLOSE_UNCHANGED: usize = 21;
const CPU_WRITES: usize = 22;
const CPU_WRITE_BYTES: usize = 23;
const CLOSE_NOT_JUDGED: usize = 24;
/// With [`at_lock`]: copies that waited for a lock; of them landed at one
/// (and bytes), and let go unlanded, a later copy covering them (and bytes).
const HELD: usize = 25;
const AT_LOCK: usize = 26;
const AT_LOCK_BYTES: usize = 27;
const SUPERSEDED: usize = 28;
const SUPERSEDED_BYTES: usize = 29;
/// Landed at once for too many waiting ([`PENDING_MOST`]).
const EAGER: usize = 30;
const N: usize = 31;

static EVER: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];

fn add(i: usize, n: u64) {
    EVER[i].fetch_add(n, Relaxed);
}

/// Copies made, and those that found no read-back buffer or no list
/// (`crate::host` `rbobj`).
pub(crate) fn sent(copies: u64, bytes: u64) {
    add(COPIES, copies);
    add(COPY_BYTES, bytes);
}

pub(crate) fn no_buffer() {
    add(NO_BUFFER, 1);
}

pub(crate) fn no_list(copies: u64) {
    add(NO_LIST, copies);
}

// ----- Naming -----

/// The title's creation of `[start, start + len)`, a readback object, was
/// taken as the GPU's (`crate::wcheap::registering`). Another one still
/// standing over its bytes (its release not seen) is let go (counted).
pub(crate) fn created(start: usize, len: usize, coherent: bool) {
    let rb = Arc::new(Readback {
        start,
        len,
        coherent,
        alive: AtomicBool::new(true),
        buffers: Mutex::default(),
        in_air: AtomicU64::new(0),
        landed: AtomicU64::new(0),
        seq: AtomicU64::new(0),
        hash: Mutex::new(None),
        pending: Mutex::default(),
    });
    // What the layer leaves there to begin with is what the creation left: a
    // lock closed before any landing is judged against it.
    *rb.hash.lock().unwrap_or_else(|e| e.into_inner()) = title_hash(&rb);
    let end = start + len;
    let mut map = OBJECTS.write().unwrap_or_else(|e| e.into_inner());
    let over: Vec<usize> = map.range(..end).rev().take_while(|(s, r)| *s + r.len > start).map(|(s, _)| *s).collect();
    for s in over {
        if let Some(old) = map.remove(&s) {
            old.alive.store(false, Relaxed);
            old.drop_pending();
            add(OVER, 1);
        }
    }
    map.insert(start, rb);
    ANY.store(true, Relaxed);
    drop(map);
    add(MADE + usize::from(coherent), 1);
    add(MADE_BYTES + usize::from(coherent), len as u64);
}

/// The readback object that starts at `start`.
pub(crate) fn at(start: usize) -> Option<Arc<Readback>> {
    if !ANY.load(Relaxed) {
        return None;
    }
    objects().get(&start).cloned()
}

/// The readback object over exactly `[start, start + len)`.
pub(crate) fn of(start: usize, len: usize) -> Option<Arc<Readback>> {
    at(start).filter(|r| r.len == len)
}

/// The readback object at `start` is released (or its creation failed): its
/// name goes and copies still in the air are not written. Whether one was
/// there.
pub(crate) fn released(start: usize) -> bool {
    if !ANY.load(Relaxed) {
        return false;
    }
    let Some(rb) = OBJECTS.write().unwrap_or_else(|e| e.into_inner()).remove(&start) else { return false };
    rb.alive.store(false, Relaxed);
    rb.drop_pending();
    add(RELEASED, 1);
    true
}

// ----- The copies -----

/// A copy recorded behind a submission (`crate::host` `rbobj`), landed once
/// it has run.
pub(crate) struct Back {
    pub(crate) rb: Arc<Readback>,
    /// Holds the card buffer until the copy has run.
    pub(crate) shadow: Arc<crate::shadow::Shadow>,
    pub(crate) buffer: ID3D12Resource,
    /// The range copied, as offsets in the object.
    pub(crate) from: usize,
    pub(crate) to: usize,
}

impl Back {
    /// The copy is in the air from now on.
    pub(crate) fn sent(&self) {
        self.rb.in_air.fetch_add(1, Relaxed);
    }
}

/// The hash of the object's title memory now; `None` if not readable.
fn title_hash(rb: &Readback) -> Option<[u8; 32]> {
    thread_local! {
        static SCRATCH: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    SCRATCH.with(|s| {
        let mut s = s.borrow_mut();
        s.resize(rb.len, 0);
        crate::host::read_into(rb.start as *const u8, &mut s).then(|| *blake3::hash(&s).as_bytes())
    })
}

/// The copies of a submission that has run: each range written at the
/// title's address as the layer's own write.
pub(crate) fn land(backs: Vec<Back>) {
    // (`MUD_READBACK_AT_LOCK`: they wait for the title's next lock.)
    let wait = at_lock();
    for back in backs {
        let rb = &back.rb;
        let _ = rb.in_air.fetch_update(Relaxed, Relaxed, |n| n.checked_sub(1));
        if !rb.alive() {
            add(GONE, 1);
            continue;
        }
        if wait {
            rb.hold(back.buffer.clone(), back.from, back.to);
            continue;
        }
        land_one(rb, &back.buffer, back.from, back.to);
    }
    line();
}

/// The copy of `[from, to)` (offsets in the object) in `buffer`, whose
/// submission has run, written at the title's address as the layer's own
/// write. Whether it was.
fn land_one(rb: &Readback, buffer: &ID3D12Resource, from: usize, to: usize) -> bool {
    let len = to - from;
    let mut data = std::ptr::null_mut();
    let read = D3D12_RANGE { Begin: from, End: to };
    // SAFETY: our read-back buffer, written by the submission that has
    // run; the range lies inside it.
    if unsafe { buffer.Map(0, Some(&read), Some(&mut data)) }.is_err() || data.is_null() {
        add(NOT_MAPPED, 1);
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!("a readback object's read-back buffer could not be mapped: not written (said once)"));
        return false;
    }
    let at = rb.start + from;
    rb.seq.fetch_add(1, Relaxed);
    {
        let _ours = crate::watch::our_write_guard(at, len);
        // SAFETY: the mapped range read above; the title's object, alive.
        crate::host::copy_mapped(at as *mut u8, unsafe { data.cast::<u8>().add(from) }, len, true);
    }
    // SAFETY: mapped above; nothing written.
    unsafe { buffer.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 })) };
    // The whole object as the layer leaves it: what a lock's close
    // compares title memory with.
    *rb.hash.lock().unwrap_or_else(|e| e.into_inner()) = title_hash(rb);
    rb.seq.fetch_add(1, Relaxed);
    rb.landed.fetch_add(1, Relaxed);
    add(LANDED, 1);
    add(LANDED_BYTES, len as u64);
    true
}

// ----- The title's locks -----

/// `tex_lock` returned true on the readback object `rb`; `read`: mode 1. A
/// read finds title memory as it is, the newest copy landed, and is counted
/// by what that is; nothing waits.
pub(crate) fn locked(rb: &Readback, read: bool) {
    // (`MUD_READBACK_AT_LOCK`: what waits lands now, before the title has
    // the pointer's bytes, for any lock: a write lock's bytes go on top.)
    if at_lock() {
        rb.land_pending();
    }
    if !read {
        add(WRITE_LOCKS, 1);
        return;
    }
    let in_air = rb.in_air.load(Relaxed) > 0;
    let landed = rb.landed.load(Relaxed) > 0;
    add(
        match (landed, in_air) {
            (false, _) => READ_NEVER,
            (true, true) => READ_IN_AIR,
            (true, false) => READ_CURRENT,
        },
        1,
    );
}

/// `tex_unlock` is about to run on a lock of the readback object `rb`:
/// whether title memory differs from what the layer last left there (a CPU
/// write, which the caller sends up whole ahead of the next submission).
pub(crate) fn closing(rb: &Readback) -> bool {
    add(CLOSES, 1);
    let seq = rb.seq.load(Relaxed);
    // (`is_multiple_of`, as CI's clippy asks, 2026-12-06.)
    let now = if seq.is_multiple_of(2) { title_hash(rb) } else { None };
    let Some(now) = now.filter(|_| rb.seq.load(Relaxed) == seq) else {
        add(CLOSE_NOT_JUDGED, 1);
        return false;
    };
    let mut hash = rb.hash.lock().unwrap_or_else(|e| e.into_inner());
    if *hash == Some(now) {
        add(CLOSE_UNCHANGED, 1);
        return false;
    }
    // What goes up is what the layer leaves on the card from now on.
    *hash = Some(now);
    drop(hash);
    add(CPU_WRITES, 1);
    add(CPU_WRITE_BYTES, rb.len as u64);
    line();
    true
}

// ----- The recording's line -----

/// The recorder's READBACKS line every ten seconds while recording (called
/// from the objects' events).
fn line() {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    static LAST: AtomicU64 = AtomicU64::new(0);
    static BEFORE: Mutex<[u64; N]> = Mutex::new([0; N]);
    let secs = START.get_or_init(std::time::Instant::now).elapsed().as_secs();
    let last = LAST.load(Relaxed);
    if secs < last + 10 || LAST.compare_exchange(last, secs, Relaxed, Relaxed).is_err() {
        return;
    }
    let ever: [u64; N] = std::array::from_fn(|i| EVER[i].load(Relaxed));
    let d: [u64; N] = {
        let mut before = BEFORE.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::array::from_fn(|i| ever[i] - before[i]);
        *before = ever;
        d
    };
    let mut now = [(0u64, 0u64); 2];
    for rb in objects().values() {
        let h = &mut now[usize::from(rb.coherent)];
        h.0 += 1;
        h.1 += rb.len as u64;
    }
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let text = format!(
        "READBACKS (MUD_READBACK_EVENTS) over the last {}s: objects now {} coherent ({:.2} MB), {} write-combined ({:.2} MB), \
         released {}, let go under a creation over them {}; copied back {} ({:.2} MB), not copied: no read-back buffer {}, \
         no list {}; read-back buffers made {} ({:.2} MB); landed {} ({:.2} MB), not written: released {}, not mapped {}; \
         read locks: every copy landed {}, a copy in the air {}, none landed yet {}; locks that may write {}; at a lock's \
         close {}: as left {}, a CPU write sent up whole {} ({:.2} MB), not judged {}; waiting for a lock \
         (MUD_READBACK_AT_LOCK {}): {} copies, landed at a lock {} ({:.2} MB), never landed as a later copy covered them {} \
         ({:.2} MB), landed at once as too many waited {}",
        secs - last,
        now[1].0,
        mb(now[1].1),
        now[0].0,
        mb(now[0].1),
        d[RELEASED],
        d[OVER],
        d[COPIES],
        mb(d[COPY_BYTES]),
        d[NO_BUFFER],
        d[NO_LIST],
        d[BUFFERS],
        mb(d[BUFFER_BYTES]),
        d[LANDED],
        mb(d[LANDED_BYTES]),
        d[GONE],
        d[NOT_MAPPED],
        d[READ_CURRENT],
        d[READ_IN_AIR],
        d[READ_NEVER],
        d[WRITE_LOCKS],
        d[CLOSES],
        d[CLOSE_UNCHANGED],
        d[CPU_WRITES],
        mb(d[CPU_WRITE_BYTES]),
        d[CLOSE_NOT_JUDGED],
        if at_lock() { "on" } else { "off" },
        d[HELD],
        d[AT_LOCK],
        mb(d[AT_LOCK_BYTES]),
        d[SUPERSEDED],
        mb(d[SUPERSEDED_BYTES]),
        d[EAGER],
    );
    tracing::info!("{text}");
    crate::overlay::recording_line(&text);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (Addresses of their own: the registry is the process's.)
    #[test]
    fn objects_are_named_found_and_let_go() {
        let bytes = vec![7u8; 0x300];
        let start = bytes.as_ptr() as usize;
        created(start, 0x100, false);
        assert!(of(start, 0x100).is_some());
        assert!(of(start, 0x80).is_none());
        // A creation over it lets the old one go.
        let old = at(start).unwrap();
        created(start + 0x80, 0x100, true);
        assert!(!old.alive());
        assert!(at(start).is_none());
        assert!(released(start + 0x80));
        assert!(!released(start + 0x80));
        assert!(at(start + 0x80).is_none());
        drop(bytes);
    }

    /// A lock's close finds a CPU write once: the bytes changed since the
    /// layer last left them, and then they are what it left.
    #[test]
    fn a_cpu_write_is_found_at_a_lock_close() {
        let mut bytes = vec![1u8; 0x200];
        let start = bytes.as_ptr() as usize;
        created(start, 0x200, false);
        let rb = at(start).unwrap();
        assert!(!closing(&rb));
        bytes[0x40] = 9;
        assert!(closing(&rb));
        assert!(!closing(&rb));
        // A read lock before any landing found nothing landed.
        locked(&rb, true);
        assert!(EVER[READ_NEVER].load(Relaxed) >= 1);
        assert!(released(start));
        drop(bytes);
    }

    /// `MUD_READBACK_AT_LOCK`: a waiting copy is let go unlanded only where
    /// a newer copy holds all of its bytes (nobody can read it any more);
    /// one the newer holds in part still lands, before the newer.
    #[test]
    fn a_waiting_copy_goes_unlanded_only_when_a_newer_one_covers_it() {
        assert!(covers((0, 256), (0, 256)), "the same range again");
        assert!(covers((0, 256), (64, 128)), "a part of it");
        assert!(!covers((64, 256), (0, 128)), "in part: the first bytes are only in the older copy");
        assert!(!covers((0, 64), (64, 128)), "beside it");
        assert!(!covers((64, 128), (0, 256)), "a smaller newer copy");
        // Fewer wait than an object keeps read-back buffers: one stays free.
        const { assert!(PENDING_MOST < 4) };
    }

    /// Nothing waiting: a lock lands nothing and the object is as it was.
    #[test]
    fn a_lock_with_nothing_waiting_changes_nothing() {
        let bytes = vec![3u8; 0x100];
        let start = bytes.as_ptr() as usize;
        created(start, 0x100, true);
        let rb = at(start).unwrap();
        let hash = *rb.hash.lock().unwrap();
        rb.land_pending();
        assert_eq!(*rb.hash.lock().unwrap(), hash);
        assert_eq!(rb.landed.load(Relaxed), 0);
        assert!(!closing(&rb));
        assert!(released(start));
        assert!(rb.pending.lock().unwrap().is_empty());
        drop(bytes);
    }
}
