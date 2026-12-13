//! Who holds our locks for long, and what the holder does meanwhile
//! (`MUD_LOCK_HOLDS=1`; off by default; `MUD_AB` can pick it; a diagnostic
//! in every build, 2026-12-12).
//!
//! Why: in the user's drive D (play-1797040901) the line's thread froze 8
//! times in two minutes for 0.15-0.6 s, about every 12 s: four times inside
//! the card steps' planning, where it takes `crate::host`'s line lock
//! (`host::line()`) and copies a list (228-383 ms), and four times waiting
//! for a lock its sampler (`MUD_LINE_WAITS`) could not name (140-560 ms);
//! twice a list took 1.7-2.0 s to translate with 672-1,999 calls. Nothing in
//! the logs said who held the lock or what the long calls were doing.
//!
//! What it watches:
//! - **The line lock and the submission lock** (`host::line()`,
//!   `Host::submitted`), taken through [`lock`]: where each is taken (file
//!   and line), how long it is held, and how long a thread waited to take it
//!   and who held it then.
//! - **The list translators' calls** ([`call`]): each call of a list being
//!   translated.
//!
//! A thread of ours (on the slow cores where there are some) looks every
//! millisecond at each holder or call under way for more than 2 ms, as the
//! system has it (`crate::linewaits`' look: running, ready, waiting for a
//! lock, an event or the card's fence, in a D3D12 kernel call such as
//! `MakeResident` or paging, in a kernel memory call, in a page fault,
//! asleep). A hold, wait or call of 20 ms or more is said in a line of its
//! own, with that split (the first 300 of the run), and every 5 s a line
//! sums them by place.

use std::cell::Cell;
use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::panic::Location;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use crate::linewaits::{CAUSES, NAMES};

/// Whether it is on now.
pub(crate) fn on() -> bool {
    static BIT: OnceLock<Result<bool, u32>> = OnceLock::new();
    match BIT.get_or_init(|| match crate::ab::bit("MUD_LOCK_HOLDS") {
        Some(bit) => Err(bit),
        None => Ok(crate::switch::on("MUD_LOCK_HOLDS")),
    }) {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// From how long a hold, a wait or a call is said.
const SLOW: Duration = Duration::from_millis(20);
/// From how long the looking thread looks at it.
const LOOK_AFTER_US: u64 = 2_000;
/// Lines said one by one over the run, at most.
const MOST_LINES: u64 = 300;

/// A lock this module watches: its name, and who holds it now (the place it
/// was taken, the thread's id; 0: nobody, or not known).
pub(crate) struct Watched {
    name: &'static str,
    holder_at: AtomicUsize,
    holder: AtomicU32,
}

impl Watched {
    const fn new(name: &'static str) -> Watched {
        Watched { name, holder_at: AtomicUsize::new(0), holder: AtomicU32::new(0) }
    }
}

/// `crate::host`'s line lock (`host::line()`).
pub(crate) static LINE_LOCK: Watched = Watched::new("the line lock (host::line())");
/// The host's submission lock (`Host::submitted`).
pub(crate) static SUBMIT_LOCK: Watched = Watched::new("the submission lock (Host::submitted)");
/// Every host list's lock of its steps (`HostList::deferred`; 2026-12-12,
/// run 2: the relay waited 1.4-2.0 s on one while holding the line lock).
/// One watch for all lists: its holds and waits are each list's own, but
/// "held meanwhile by" names the last list's holder, which may be another
/// list's.
pub(crate) static DEFERRED_LOCK: Watched = Watched::new("a host list's steps lock (HostList::deferred)");

/// A place of the code: a lock's name and where it was taken, or a call's
/// name.
#[derive(Clone, Copy)]
enum What {
    Held(&'static Watched, &'static Location<'static>),
    Call(&'static str),
}

impl What {
    fn words(&self) -> String {
        match self {
            What::Held(w, at) => format!("{} held at {}:{}", w.name, short(at.file()), at.line()),
            What::Call(op) => format!("a list call {op} translated"),
        }
    }
}

/// A path's last two parts.
fn short(path: &str) -> &str {
    let mut cut = path.len();
    for _ in 0..2 {
        match path[..cut].rfind(['/', '\\']) {
            Some(at) => cut = at,
            None => return path,
        }
    }
    &path[cut + 1..]
}

/// What is under way: a thread's handle, its id, when it began
/// (microseconds since [`origin`]; 0: free), what it is, and the time by
/// cause the looking thread found.
struct Slot {
    began: AtomicU64,
    thread: AtomicUsize,
    id: AtomicU32,
    what: Mutex<Option<What>>,
    us: [AtomicU64; CAUSES],
}

const SLOTS: usize = 64;

static SLOT: [Slot; SLOTS] = [const {
    Slot {
        began: AtomicU64::new(0),
        thread: AtomicUsize::new(0),
        id: AtomicU32::new(0),
        what: Mutex::new(None),
        us: [const { AtomicU64::new(0) }; CAUSES],
    }
}; SLOTS];

/// The time all of this counts from.
fn origin() -> Instant {
    static AT: OnceLock<Instant> = OnceLock::new();
    *AT.get_or_init(Instant::now)
}

fn micros_now() -> u64 {
    (origin().elapsed().as_micros() as u64).max(1)
}

thread_local! {
    /// The calling thread's handle of ours (0: not opened yet) and its id.
    static ME: Cell<(usize, u32)> = const { Cell::new((0, 0)) };
}

/// The calling thread's handle (opened once, kept) and id.
fn me() -> (usize, u32) {
    let (handle, id) = ME.get();
    if handle != 0 {
        return (handle, id);
    }
    use windows_sys::Win32::System::Threading::{
        GetCurrentThreadId, OpenThread, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION,
    };
    // SAFETY: our own thread; the handle stays open for the thread's life
    // (and after: a few per run).
    let id = unsafe { GetCurrentThreadId() };
    // SAFETY: as above.
    let handle = unsafe { OpenThread(THREAD_QUERY_INFORMATION | THREAD_GET_CONTEXT, 0, id) } as usize;
    if let Some(name) = std::thread::current().name() {
        NAMES_OF.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(id, name.to_owned());
    }
    ME.set((handle, id));
    (handle, id)
}

/// Threads' names by id, as they first took part.
static NAMES_OF: Mutex<Option<HashMap<u32, String>>> = Mutex::new(None);

fn name_of(id: u32) -> String {
    NAMES_OF.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|n| n.get(&id).cloned()).unwrap_or_else(|| format!("thread {id}"))
}

/// Something under way, watched until dropped ([`begin`]).
pub(crate) struct Mark {
    slot: Option<usize>,
    began: Instant,
    what: What,
}

/// `what` begins on the calling thread: a slot taken for the looking
/// thread (none free: only timed).
fn begin(what: What) -> Mark {
    start_looking();
    let (handle, id) = me();
    let now = micros_now();
    let slot = (0..SLOTS).find(|&i| SLOT[i].began.compare_exchange(0, u64::MAX, Relaxed, Relaxed).is_ok());
    if let Some(i) = slot {
        let s = &SLOT[i];
        for us in &s.us {
            us.store(0, Relaxed);
        }
        s.thread.store(handle, Relaxed);
        s.id.store(id, Relaxed);
        *s.what.lock().unwrap_or_else(|e| e.into_inner()) = Some(what);
        s.began.store(now, Relaxed);
    }
    Mark { slot, began: Instant::now(), what }
}

impl Drop for Mark {
    fn drop(&mut self) {
        let took = self.began.elapsed();
        let us: [u64; CAUSES] = match self.slot {
            Some(i) => {
                let s = &SLOT[i];
                let split = std::array::from_fn(|k| s.us[k].swap(0, Relaxed));
                s.began.store(0, Relaxed);
                split
            }
            None => [0; CAUSES],
        };
        if took >= SLOW {
            note(Kind::Took, self.what, took, &us, None);
        }
    }
}

/// What a line says.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A hold or a call took long.
    Took,
    /// A thread waited long to take a lock.
    Waited,
}

/// Since the last summary, by place: how many, their milliseconds, the
/// longest.
static SUMS: Mutex<Option<HashMap<String, (u64, f64, f64)>>> = Mutex::new(None);
static LINES: AtomicU64 = AtomicU64::new(0);

/// A long hold, wait or call: said (the first [`MOST_LINES`]) and summed.
fn note(kind: Kind, what: What, took: Duration, us: &[u64; CAUSES], holder: Option<String>) {
    let ms = took.as_secs_f64() * 1000.0;
    let place = match kind {
        Kind::Took => what.words(),
        Kind::Waited => format!("a wait for {}", what.words()),
    };
    {
        let mut sums = SUMS.lock().unwrap_or_else(|e| e.into_inner());
        let e = sums.get_or_insert_with(HashMap::new).entry(place.clone()).or_insert((0, 0.0, 0.0));
        e.0 += 1;
        e.1 += ms;
        e.2 = e.2.max(ms);
    }
    if LINES.fetch_add(1, Relaxed) < MOST_LINES {
        let (_, id) = me();
        tracing::warn!(
            "{place}: {ms:.1} ms on {}{}{} (MUD_LOCK_HOLDS)",
            name_of(id),
            holder.map(|h| format!(", held meanwhile by {h}")).unwrap_or_default(),
            split_words(us),
        );
    }
    summary();
}

/// The looking thread's split of a hold or call (`us` by cause).
fn split_words(us: &[u64; CAUSES]) -> String {
    let all: u64 = us.iter().sum();
    if all == 0 {
        return String::new();
    }
    let parts: Vec<String> =
        us.iter().enumerate().filter(|(_, u)| **u >= 500).map(|(k, u)| format!("{} {:.1}", NAMES[k], *u as f64 / 1000.0)).collect();
    format!("; as the system had it (ms): {}", parts.join(", "))
}

/// Every 5 s: the places summed.
fn summary() {
    static SAID: Mutex<Option<Instant>> = Mutex::new(None);
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.is_some_and(|at| at.elapsed().as_secs() < 5) {
        return;
    }
    *said = Some(Instant::now());
    let sums = SUMS.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    if sums.is_empty() {
        return;
    }
    let mut rows: Vec<(String, (u64, f64, f64))> = sums.into_iter().collect();
    rows.sort_by(|a, b| b.1.1.total_cmp(&a.1.1));
    let rows: Vec<String> = rows.iter().take(12).map(|(p, (n, ms, most))| format!("{p}: {n} times, {ms:.0} ms, the longest {most:.0}")).collect();
    tracing::info!("long lock holds, waits and list calls since the last line, by place (MUD_LOCK_HOLDS): {}", rows.join("; "));
}

/// The looking thread, once ([`looks`]).
fn start_looking() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let _ = origin();
        let spawned = std::thread::Builder::new().name("mudskipper-lock-holds".into()).spawn(|| {
            use windows_sys::Win32::System::Threading::{
                GetCurrentThread, SetThreadAffinityMask, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
            };
            let slow = crate::cores::slow_mask();
            // SAFETY: the calling thread's own pseudo handle.
            unsafe {
                if slow != 0 {
                    SetThreadAffinityMask(GetCurrentThread(), slow);
                }
                SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
            }
            let numbers = crate::linewaits::Numbers::read();
            tracing::info!("long lock holds, waits and list calls are looked at (MUD_LOCK_HOLDS)");
            looks(&numbers);
        });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "no thread to look at lock holders (MUD_LOCK_HOLDS)");
        }
    });
}

fn looks(numbers: &crate::linewaits::Numbers) -> ! {
    let mut last = micros_now();
    loop {
        std::thread::sleep(Duration::from_millis(1));
        let now = micros_now();
        let since = now.saturating_sub(last).min(5_000);
        last = now;
        for s in &SLOT {
            let began = s.began.load(Relaxed);
            if began == 0 || began == u64::MAX || now.saturating_sub(began) < LOOK_AFTER_US {
                continue;
            }
            let thread = s.thread.load(Relaxed);
            if thread == 0 {
                continue;
            }
            if let Some(cause) = crate::linewaits::look(thread as *mut std::ffi::c_void, numbers, false) {
                s.us[cause as usize].fetch_add(since, Relaxed);
            }
        }
    }
}

/// A lock taken through [`lock`]: the guard, and its hold watched.
pub(crate) struct Held<'a, T> {
    guard: Option<MutexGuard<'a, T>>,
    mark: Option<Mark>,
    which: &'static Watched,
    at: &'static Location<'static>,
}

impl<T> Deref for Held<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.guard.as_deref().expect("held")
    }
}

impl<T> DerefMut for Held<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.guard.as_deref_mut().expect("held")
    }
}

impl<T> Drop for Held<'_, T> {
    fn drop(&mut self) {
        // (The lock let go first, then the hold said.)
        drop(self.guard.take());
        if self.mark.is_some() {
            self.which.holder.store(0, Relaxed);
            self.which.holder_at.store(0, Relaxed);
        }
        drop(self.mark.take());
    }
}

impl<'a, T> Held<'a, T> {
    /// `Condvar::wait` with the lock: the hold ends while it waits, and a
    /// new one begins at the same place once it has the lock again.
    pub(crate) fn wait(mut self, cv: &Condvar) -> Held<'a, T> {
        let guard = self.guard.take().expect("held");
        let watched = self.mark.is_some();
        if watched {
            self.which.holder.store(0, Relaxed);
            self.which.holder_at.store(0, Relaxed);
        }
        drop(self.mark.take());
        let guard = cv.wait(guard).unwrap_or_else(|e| e.into_inner());
        let mark = (watched && on()).then(|| {
            let (_, id) = me();
            self.which.holder.store(id, Relaxed);
            self.which.holder_at.store(self.at as *const Location<'static> as usize, Relaxed);
            begin(What::Held(self.which, self.at))
        });
        Held { guard: Some(guard), mark, which: self.which, at: self.at }
    }
}

/// Takes `mutex` (poison ignored, as everywhere here), the lock `which`,
/// at the caller's place: with the switch on, the wait for it and the hold
/// watched.
#[track_caller]
pub(crate) fn lock<'a, T>(mutex: &'a Mutex<T>, which: &'static Watched) -> Held<'a, T> {
    let at = Location::caller();
    if !on() {
        return Held { guard: Some(mutex.lock().unwrap_or_else(|e| e.into_inner())), mark: None, which, at };
    }
    let asked = Instant::now();
    let (holder, holder_at) = (which.holder.load(Relaxed), which.holder_at.load(Relaxed));
    let guard = mutex.lock().unwrap_or_else(|e| e.into_inner());
    let waited = asked.elapsed();
    if waited >= SLOW {
        let by = (holder != 0).then(|| {
            // SAFETY: a `Location` of the run (they are static), or 0.
            let place = (holder_at != 0).then(|| unsafe { &*(holder_at as *const Location<'static>) });
            format!("{} (taken at {})", name_of(holder), place.map_or("?".to_owned(), |p| format!("{}:{}", short(p.file()), p.line())))
        });
        note(Kind::Waited, What::Held(which, at), waited, &[0; CAUSES], by);
    }
    let (_, id) = me();
    which.holder.store(id, Relaxed);
    which.holder_at.store(at as *const Location<'static> as usize, Relaxed);
    Held { guard: Some(guard), mark: Some(begin(What::Held(which, at))), which, at }
}

/// A list call `op` being translated, watched until dropped (nothing with
/// the switch off).
pub(crate) fn call(op: &'static str) -> Option<Mark> {
    on().then(|| begin(What::Call(op)))
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_LOCK: Watched = Watched::new("a test lock");

    #[test]
    fn a_path_keeps_its_last_two_parts() {
        assert_eq!(short(r"crates\mudskipper-gpu\src\host.rs"), r"src\host.rs");
        assert_eq!(short("crates/mudskipper-gpu/src/host/card_steps.rs"), "host/card_steps.rs");
        assert_eq!(short("host.rs"), "host.rs");
    }

    #[test]
    fn a_held_lock_derefs_waits_and_lets_go() {
        let m = Mutex::new(5u64);
        let cv = Condvar::new();
        {
            let mut held = lock(&m, &TEST_LOCK);
            *held += 1;
            assert_eq!(*held, 6);
            // A wait that times out at once: the lock let go and taken again.
            let g = held.guard.take().unwrap();
            let (g, _) = cv.wait_timeout(g, Duration::from_millis(1)).unwrap();
            held.guard = Some(g);
            assert_eq!(*held, 6);
        }
        assert_eq!(*m.lock().unwrap(), 6, "let go");
        assert_eq!(TEST_LOCK.holder.load(Relaxed), 0);
    }

    #[test]
    fn a_mark_takes_a_slot_and_gives_it_back() {
        let free_before = SLOT.iter().filter(|s| s.began.load(Relaxed) == 0).count();
        let mark = begin(What::Call("TEST"));
        assert!(mark.slot.is_some());
        assert_eq!(SLOT.iter().filter(|s| s.began.load(Relaxed) == 0).count(), free_before - 1);
        drop(mark);
        assert_eq!(SLOT.iter().filter(|s| s.began.load(Relaxed) == 0).count(), free_before);
    }

    #[test]
    fn the_split_names_causes_of_half_a_millisecond_or_more() {
        let mut us = [0u64; CAUSES];
        assert_eq!(split_words(&us), "");
        us[0] = 2_000;
        us[7] = 290_000;
        us[3] = 100;
        let words = split_words(&us);
        assert!(words.contains("running 2.0") && words.contains("D3D12's kernel calls 290.0"), "{words}");
        assert!(!words.contains("woken"), "{words}");
    }
}
