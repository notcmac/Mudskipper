//! The host's command allocators, shared by the lists a thread records one
//! after another in a frame.
//!
//! D3D12's rules: an allocator backs any number of lists, but only one of
//! them may be recording at a time; it may be reset only once the card
//! runs no list recorded from it; a list may be reset onto any allocator of
//! its type once it is closed, its earlier submission still running or
//! not. Its memory grows with what is recorded and is reused, not given
//! back, at its reset.
//!
//! So an allocator is taken by a thread for the frame (`crate::queue`'s
//! presents) it is taken in, and every list that thread opens in that frame
//! records from it while no other list is recording from it (a second list
//! the thread has open at the same time takes a second allocator). Each
//! list opened on it holds a [`Lease`] until its recording is done with:
//! the list is opened again (its submission has finished by then), given
//! back once its flight has landed, or dropped. When the frame has moved on
//! and every lease is back, the allocator is reset and returned to the
//! thread that created it (or dropped if that thread has ended). Keeping
//! reset allocators affine to their thread prevents a thread that records
//! dozens of lists a frame from rotating its allocators into lighter
//! threads' pools and inflating every pool's command-buffer high-water
//! mark. The lists the card may still run hold their
//! leases, and only those: that is what keeps an allocator from being reset
//! under them, whichever thread recorded, submitted or landed them.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Weak};

use windows::Win32::Graphics::Direct3D12::*;

/// The kinds of allocator: for direct lists, for the copy queue's, and for
/// compute lists (`crate::queues::compute_lists`; none are made without them).
pub(crate) const DIRECT: usize = 0;
pub(crate) const COPY: usize = 1;
pub(crate) const COMPUTE: usize = 2;
const KINDS: [D3D12_COMMAND_LIST_TYPE; 3] =
    [D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_LIST_TYPE_COPY, D3D12_COMMAND_LIST_TYPE_COMPUTE];

/// The kind of a direct list, or of a compute list.
pub(crate) const fn kind(compute: bool) -> usize {
    if compute { COMPUTE } else { DIRECT }
}

/// One thread's reset-and-free allocators, by kind (LIFO for hot reuse).
struct Home<T> {
    by_kind: Mutex<[Vec<T>; 3]>,
}

impl<T> Home<T> {
    fn new() -> Self {
        Self { by_kind: Mutex::new([Vec::new(), Vec::new(), Vec::new()]) }
    }

    fn push(&self, kind: usize, item: T, free_count: &AtomicUsize) {
        self.by_kind.lock().unwrap_or_else(|e| e.into_inner())[kind].push(item);
        free_count.fetch_add(1, Relaxed);
    }

    fn pop(&self, kind: usize, free_count: &AtomicUsize) -> Option<T> {
        let item = self.by_kind.lock().unwrap_or_else(|e| e.into_inner())[kind].pop();
        if item.is_some() {
            free_count.fetch_sub(1, Relaxed);
        }
        item
    }

    fn drain_all(&self, free_count: &AtomicUsize) -> Vec<T> {
        let mut by_kind = self.by_kind.lock().unwrap_or_else(|e| e.into_inner());
        let mut drained = Vec::with_capacity(by_kind.iter().map(Vec::len).sum());
        for q in &mut *by_kind {
            free_count.fetch_sub(q.len(), Relaxed);
            drained.append(q);
        }
        drained
    }
}

/// Reset allocators currently held across all threads' [`Home`] pools.
static FREE_COUNT: AtomicUsize = AtomicUsize::new(0);

/// Every thread's [`Home`] pool, for [`relieve`]. Taken before a pool's own lock, never while one is
/// held.
static HOMES: Mutex<Vec<Weak<Home<Arc<Pooled>>>>> = Mutex::new(Vec::new());

/// One allocator and what it is used for.
struct Pooled {
    allocator: ID3D12CommandAllocator,
    kind: usize,
    home: Weak<Home<Arc<Pooled>>>,
    state: Mutex<State>,
    /// When it was made, for [`trim_after`] (2026-12-07).
    born: std::time::Instant,
}

/// Unless `CMAC_ALLOCATOR_TRIM=0`: how long an allocator lives before it is let go at its
/// next reset instead of kept (`CMAC_ALLOCATOR_TRIM_S`, 30 s by default, 5 to 3600). A
/// reset keeps an allocator's high-water memory; one made again starts small.
/// SmokinDoinkV1's allocator trim (plan C12, 2026-12-07), the twin of Mudskipper's
/// `MUD_ALLOCATOR_TRIM`. On by default since 2026-12-22; the times on the owner's card
/// are not measured.
fn trim_after() -> Option<std::time::Duration> {
    static AGE: std::sync::OnceLock<Option<std::time::Duration>> = std::sync::OnceLock::new();
    *AGE.get_or_init(|| {
        trim_age(std::env::var("CMAC_ALLOCATOR_TRIM").ok().as_deref(), std::env::var("CMAC_ALLOCATOR_TRIM_S").ok().as_deref())
    })
}

fn trim_age(on: Option<&str>, seconds: Option<&str>) -> Option<std::time::Duration> {
    let off = on.is_some_and(|v| ["0", "off", "false", "no"].iter().any(|off| v.trim().eq_ignore_ascii_case(off)));
    let s = (!off).then(|| seconds.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(30).clamp(5, 3600))?;
    tracing::info!(seconds = s, "command allocators let go after this long (CMAC_ALLOCATOR_TRIM)");
    Some(std::time::Duration::from_secs(s))
}

// SAFETY: D3D12 allocators may be used from any thread; every use of this
// one (a list opened on it, its reset) is claimed under `state` first, so
// two threads never use it at once.
unsafe impl Send for Pooled {}
// SAFETY: as above.
unsafe impl Sync for Pooled {}

#[derive(Default)]
struct State {
    /// Leases out: lists recorded from it since its reset whose recording
    /// is not done with.
    leases: u32,
    /// One of those lists is recording.
    recording: bool,
    /// In a thread's allocators for the frame ([`Taken`]): lists may still
    /// be opened on it.
    taken: bool,
    /// The last frame a list was opened on it, for the counts.
    frame: u64,
}

impl Drop for Pooled {
    fn drop(&mut self) {
        COUNTS[ALIVE].fetch_sub(1, Relaxed);
    }
}

/// What a list holds of the allocator it was opened on, until its recording
/// is done with: dropped, it gives the allocator back.
pub(crate) struct Lease {
    pooled: Arc<Pooled>,
    /// The list is recording (opened and not closed yet).
    recording: AtomicBool,
}

impl Lease {
    /// The list was closed: the allocator may take another list.
    pub(crate) fn closed(&self) {
        if self.recording.swap(false, Relaxed) {
            lock(&self.pooled).recording = false;
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut state = lock(&self.pooled);
        if *self.recording.get_mut() {
            state.recording = false;
        }
        state.leases -= 1;
        if state.leases == 0 && !state.taken {
            drop(state);
            free(self.pooled.clone());
        }
    }
}

fn lock(pooled: &Pooled) -> std::sync::MutexGuard<'_, State> {
    pooled.state.lock().unwrap_or_else(|e| e.into_inner())
}

/// Resets an allocator no lease and no thread holds and returns it to its
/// owning thread's [`Home`] pool, or drops it if that thread has ended.
/// (Nothing else can reach it: no thread takes it, no list is on it.)
fn free(pooled: Arc<Pooled>) {
    let Some(home) = pooled.home.upgrade() else {
        return;
    };
    // SAFETY: every list recorded from it since its reset gave its lease
    // back: none is recording, and none the card may still run.
    if let Err(e) = unsafe { pooled.allocator.Reset() } {
        crate::host::fail(format_args!("a command allocator did not reset ({e})"));
    }
    COUNTS[RESET].fetch_add(1, Relaxed);
    // Old enough with CMAC_ALLOCATOR_TRIM: let go (its memory with it), a
    // new one is made when one is wanted (2026-12-07).
    if trim_after().is_some_and(|age| pooled.born.elapsed() >= age) {
        return;
    }
    let kind = pooled.kind;
    home.push(kind, pooled, &FREE_COUNT);
}

/// A thread's allocators for the frame, by kind, and its affine free pool.
struct Taken {
    frame: u64,
    by_kind: [Vec<Arc<Pooled>>; 3],
    home: Option<Arc<Home<Arc<Pooled>>>>,
}

fn drain_preserving_capacity<T>(items: &mut Vec<T>, mut consume: impl FnMut(T)) {
    for item in items.drain(..) {
        consume(item);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    use super::{COMPUTE, COPY, DIRECT, Home, KINDS, drain_preserving_capacity, kind};
    use windows::Win32::Graphics::Direct3D12 as d3d;

    /// An allocator of another type than its list's removes nothing by itself, but the list does not open: each
    /// place is the type its name says.
    #[test]
    fn each_kind_is_the_type_its_name_says() {
        assert_eq!(KINDS[DIRECT], d3d::D3D12_COMMAND_LIST_TYPE_DIRECT);
        assert_eq!(KINDS[COPY], d3d::D3D12_COMMAND_LIST_TYPE_COPY);
        assert_eq!(KINDS[COMPUTE], d3d::D3D12_COMMAND_LIST_TYPE_COMPUTE);
        assert_eq!([kind(false), kind(true)], [DIRECT, COMPUTE]);
    }

    /// A compute list never gets a direct list's allocator, nor the other way round.
    #[test]
    fn home_keeps_the_kinds_apart() {
        let free_count = AtomicUsize::new(0);
        let home = Home::new();
        home.push(DIRECT, "direct", &free_count);
        assert_eq!(home.pop(COMPUTE, &free_count), None);
        home.push(COMPUTE, "compute", &free_count);
        assert_eq!(home.pop(DIRECT, &free_count), Some("direct"));
        assert_eq!(home.pop(DIRECT, &free_count), None);
        assert_eq!(home.drain_all(&free_count), ["compute"]);
        assert_eq!(free_count.load(Relaxed), 0);
    }

    #[test]
    fn draining_allocators_keeps_the_per_kind_vector_allocation() {
        let mut allocators = Vec::with_capacity(8);
        allocators.extend([1, 2, 3]);
        let allocation = allocators.as_ptr();
        let capacity = allocators.capacity();
        let mut released = Vec::new();

        drain_preserving_capacity(&mut allocators, |allocator| released.push(allocator));

        assert_eq!(released, [1, 2, 3]);
        assert!(allocators.is_empty());
        assert_eq!(allocators.as_ptr(), allocation);
        assert_eq!(allocators.capacity(), capacity);
    }

    #[test]
    fn home_keeps_allocators_affine_per_thread_and_tracks_free_count() {
        let free_count = AtomicUsize::new(0);
        let heavy = Arc::new(Home::new());
        let light = Arc::new(Home::new());

        heavy.push(DIRECT, "heavy-1", &free_count);
        heavy.push(DIRECT, "heavy-2", &free_count);
        light.push(DIRECT, "light-1", &free_count);
        light.push(COPY, "light-copy", &free_count);
        assert_eq!(free_count.load(Relaxed), 4);

        assert_eq!(light.pop(DIRECT, &free_count), Some("light-1"));
        assert_eq!(light.pop(DIRECT, &free_count), None);
        assert_eq!(heavy.pop(DIRECT, &free_count), Some("heavy-2"));
        assert_eq!(heavy.pop(DIRECT, &free_count), Some("heavy-1"));
        assert_eq!(light.pop(COPY, &free_count), Some("light-copy"));
        assert_eq!(free_count.load(Relaxed), 0);
    }

    #[test]
    fn dropping_home_drains_buffered_items_and_invalidates_weak_return() {
        let free_count = AtomicUsize::new(0);
        let home = Arc::new(Home::new());
        let weak = Arc::downgrade(&home);

        home.push(DIRECT, 10u32, &free_count);
        home.push(COPY, 20u32, &free_count);
        assert_eq!(free_count.load(Relaxed), 2);

        let drained = home.drain_all(&free_count);
        assert_eq!(drained, [10, 20]);
        assert_eq!(free_count.load(Relaxed), 0);

        drop(home);
        assert!(weak.upgrade().is_none());
    }
}

impl Taken {
    /// The frame moved on (or the thread ends): its allocators take no
    /// more lists, and those with no lease out are reset.
    fn let_go(&mut self) {
        for kind in &mut self.by_kind {
            drain_preserving_capacity(kind, |pooled| {
                let mut state = lock(&pooled);
                state.taken = false;
                if state.leases == 0 {
                    drop(state);
                    free(pooled);
                }
            });
        }
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        self.let_go();
        if let Some(home) = self.home.take() {
            drop(home.drain_all(&FREE_COUNT));
        }
    }
}

thread_local! {
    static TAKEN: RefCell<Taken> = const {
        RefCell::new(Taken { frame: 0, by_kind: [Vec::new(), Vec::new(), Vec::new()], home: None })
    };
}

/// Opens a list on an allocator of `kind` of this thread's (`with` resets a
/// list onto it, or makes one on it): the lease it holds, and what `with`
/// gave.
fn open_with<T>(
    kind: usize,
    mut with: impl FnMut(&ID3D12CommandAllocator) -> windows::core::Result<T>,
) -> windows::core::Result<(Lease, T)> {
    let frame = crate::queue::presented();
    let pooled = TAKEN
        .try_with(|taken| -> windows::core::Result<Arc<Pooled>> {
            let mut taken = taken.borrow_mut();
            if taken.frame != frame {
                taken.let_go();
                taken.frame = frame;
            }
            let found = taken.by_kind[kind].iter().find(|p| claim(p, frame)).cloned();
            match found {
                Some(p) => Ok(p),
                None => {
                    let home = taken
                        .home
                        .get_or_insert_with(|| {
                            let home = Arc::new(Home::new());
                            let mut homes = HOMES.lock().unwrap_or_else(|e| e.into_inner());
                            homes.retain(|h| h.strong_count() > 0);
                            homes.push(Arc::downgrade(&home));
                            home
                        })
                        .clone();
                    let p = take(kind, true, Some(&home))?;
                    claim(&p, frame);
                    taken.by_kind[kind].push(p.clone());
                    Ok(p)
                }
            }
        })
        .unwrap_or_else(|_| {
            // The thread is ending: one allocator for this list alone.
            let p = take(kind, false, None)?;
            claim(&p, frame);
            Ok(p)
        })?;
    let lease = Lease { pooled, recording: AtomicBool::new(true) };
    COUNTS[LISTS].fetch_add(1, Relaxed);
    // Tried again while the host is short of memory.
    let made = crate::host::again_on_oom(|| with(&lease.pooled.allocator))?;
    Ok((lease, made))
}

/// Claims `pooled` for a list to record on, if none is recording on it.
fn claim(pooled: &Pooled, frame: u64) -> bool {
    let mut state = lock(pooled);
    if state.recording {
        return false;
    }
    state.recording = true;
    state.leases += 1;
    if state.frame != frame {
        state.frame = frame;
        COUNTS[USED].fetch_add(1, Relaxed);
    }
    true
}

/// A reset allocator of `kind`, kept in this thread's [`Home`] pool or made,
/// taken by a thread (`taken`) or by one list alone.
fn take(kind: usize, taken: bool, home: Option<&Arc<Home<Arc<Pooled>>>>) -> windows::core::Result<Arc<Pooled>> {
    let kept = home.and_then(|h| h.pop(kind, &FREE_COUNT));
    let pooled = match kept {
        Some(p) => p,
        None => {
            let Some(host) = crate::host::host() else {
                return Err(windows::core::Error::empty());
            };
            crate::made::at(["command allocator", "copy command allocator", "compute command allocator"][kind], 0);
            // SAFETY: plain object creation. Tried again while the host is short of memory.
            let allocator: ID3D12CommandAllocator =
                crate::host::again_on_oom(|| unsafe { host.device.CreateCommandAllocator(KINDS[kind]) })?;
            COUNTS[ALIVE].fetch_add(1, Relaxed);
            // Upstream #5573's thread-affine `home` beside this tree's
            // `born` (CMAC_ALLOCATOR_TRIM), merged by hand (2026-12-10).
            Arc::new(Pooled {
                allocator,
                kind,
                home: home.map(Arc::downgrade).unwrap_or_default(),
                state: Mutex::default(),
                born: std::time::Instant::now(),
            })
        }
    };
    lock(&pooled).taken = taken;
    Ok(pooled)
}

/// Opens the closed list `list`, of `kind`, for recording on one of this
/// thread's allocators: the lease it holds until its recording is done
/// with. The list's earlier submission need not have finished.
pub(crate) fn open(kind: usize, list: &ID3D12GraphicsCommandList) -> windows::core::Result<Lease> {
    // SAFETY: a closed list of ours, onto an allocator of its type no other
    // list is recording on.
    open_with(kind, |allocator| unsafe { list.Reset(allocator, None) }).map(|(lease, ())| lease)
}

/// A new list of `kind`, open for recording on one of this thread's
/// allocators, and its lease.
pub(crate) fn create(kind: usize, device: &ID3D12Device) -> windows::core::Result<(Lease, ID3D12GraphicsCommandList)> {
    // SAFETY: plain object creation, on an allocator of its type no other
    // list is recording on.
    open_with(kind, |allocator| unsafe { device.CreateCommandList(0, KINDS[kind], allocator, None) })
}

/// A new list of `kind`, closed, on no allocator ([`open`] opens it).
pub(crate) fn closed_list(kind: usize, device: &ID3D12Device) -> windows::core::Result<ID3D12GraphicsCommandList> {
    use windows::core::Interface;
    let device = device.cast::<ID3D12Device4>()?;
    // SAFETY: plain object creation. Tried again while the host is short of memory.
    crate::host::again_on_oom(|| unsafe { device.CreateCommandList1(0, KINDS[kind], D3D12_COMMAND_LIST_FLAG_NONE) })
}

/// The host is short of memory (`crate::host::relieve`): the allocators
/// kept reset for reuse go, with the memory their recordings grew to (a
/// reset keeps it). Only those: no list is on them and no thread holds
/// them. How many went. ([`HOMES`] and then each pool's lock are taken
/// only here and never while another of this file's locks is held, so this
/// may be called with any lock of the layer held.)
///
/// They are dropped after the locks are let go.
pub(crate) fn relieve() -> usize {
    let homes: Vec<Arc<Home<Arc<Pooled>>>> = {
        let mut homes = HOMES.lock().unwrap_or_else(|e| e.into_inner());
        homes.retain(|h| h.strong_count() > 0);
        homes.iter().filter_map(Weak::upgrade).collect()
    };
    let kept: Vec<Arc<Pooled>> = homes.iter().flat_map(|home| home.drain_all(&FREE_COUNT)).collect();
    kept.len()
}

const USED: usize = 0;
const RESET: usize = 1;
const LISTS: usize = 2;
const SKIPPED: usize = 3;
const ALIVE: usize = 4;
/// Since the last report: allocators a list was opened on in a frame
/// (counted once a frame each), allocator resets, lists opened on them,
/// host lists a submission did not send as they held nothing
/// ([`skipped`]); and allocators alive.
static COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// A submission did not send a host list: it was given back with nothing
/// recorded since (a title list submitted again with no reset).
pub(crate) fn skipped() {
    COUNTS[SKIPPED].fetch_add(1, Relaxed);
}

/// Since the last report (diagnostics): untouched host lists skipped without
/// submission (`crate::host::HostList::untouched`: no draw, dispatch, copy,
/// clear, texture state, barrier, or bottom-of-pipe write).
#[cfg(feature = "diagnostics")]
static UNTOUCHED: AtomicU64 = AtomicU64::new(0);

/// An untouched host list with no work was skipped without submission (diagnostics).
#[cfg(feature = "diagnostics")]
pub(crate) fn skipped_untouched() {
    UNTOUCHED.fetch_add(1, Relaxed);
}

/// The report's line, per frame (every build, beside the host objects
/// made).
pub(crate) fn log(frames: f64) {
    let [used, reset, lists, skipped] = [USED, RESET, LISTS, SKIPPED].map(|i| COUNTS[i].swap(0, Relaxed));
    let free = FREE_COUNT.load(Relaxed);
    #[cfg(feature = "diagnostics")]
    let untouched = format!(
        "; host lists skipped as untouched (no work or barriers) {:.1}",
        UNTOUCHED.swap(0, Relaxed) as f64 / frames
    );
    #[cfg(not(feature = "diagnostics"))]
    let untouched = "";
    tracing::debug!(
        "command allocators a frame: {:.1} recorded into, {:.1} lists opened on them ({:.1} an allocator), {:.1} reset; \
         {} alive, {free} of them reset and free; host lists not sent as they held nothing {:.1}{untouched}",
        used as f64 / frames,
        lists as f64 / frames,
        lists as f64 / used.max(1) as f64,
        reset as f64 / frames,
        COUNTS[ALIVE].load(Relaxed),
        skipped as f64 / frames,
    );
}

#[cfg(test)]
mod trim_tests {
    /// `CMAC_ALLOCATOR_TRIM=1` alone gives 30 s; the age is kept to 5..3600;
    /// anything else is off (2026-12-07).
    #[test]
    fn the_trim_is_asked_for() {
        use std::time::Duration;
        assert_eq!(super::trim_age(None, None), Some(Duration::from_secs(30)), "unset is on");
        assert_eq!(super::trim_age(Some("off"), None), None);
        assert_eq!(super::trim_age(Some("0"), Some("10")), None);
        assert_eq!(super::trim_age(Some("1"), None), Some(Duration::from_secs(30)));
        assert_eq!(super::trim_age(Some(" 1 "), Some("2")), Some(Duration::from_secs(5)));
        assert_eq!(super::trim_age(Some("1"), Some("99999")), Some(Duration::from_secs(3600)));
    }
}